pub mod commands;
pub mod state;

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use grs_thumb::{ThumbEngine, ThumbVariant};
use tauri::http::{header, Response, StatusCode};
use tauri::UriSchemeResponder;
use tracing::{debug, warn};
use tracing_subscriber::EnvFilter;

use crate::state::AppState;

/// Cap individual HTTP 206 video range chunks to 4 MiB for crisp scrubbing without RAM spikes.
const MAX_MEDIA_RANGE_CHUNK: u64 = 4 * 1024 * 1024;

/// Decode a Tauri custom URI scheme request path (e.g. `http://thumb.localhost/C%3A%5C...`)
/// into a canonical local `PathBuf`, handling Windows drive-letter normalization and UTF-8/Cyrillic.
fn decode_protocol_path(uri_path: &str) -> Option<PathBuf> {
    let trimmed = uri_path.strip_prefix('/').unwrap_or(uri_path);
    if trimmed.is_empty() {
        return None;
    }
    let decoded = urlencoding::decode(trimmed).ok()?;
    let raw = decoded.as_ref();

    // On Windows, URL paths occasionally arrive as `/C:/foo/bar.jpg` after decode; strip leading `/`
    // when immediately followed by `<drive>:`.
    #[cfg(windows)]
    let normalized = {
        let bytes = raw.as_bytes();
        if bytes.len() >= 3 && bytes[0] == b'/' && bytes[2] == b':' && bytes[1].is_ascii_alphabetic()
        {
            &raw[1..]
        } else {
            raw
        }
    };

    #[cfg(not(windows))]
    let normalized = raw;

    if normalized.is_empty() {
        None
    } else {
        Some(PathBuf::from(normalized))
    }
}

/// Extract requested thumbnail variant from query string (`?s=medium` -> `Medium`, default `Grid`).
fn parse_thumb_variant(query: Option<&str>) -> ThumbVariant {
    if let Some(q) = query {
        for pair in q.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k == "s" && v.eq_ignore_ascii_case("medium") {
                    return ThumbVariant::Medium;
                }
            }
        }
    }
    ThumbVariant::Grid
}

/// Parse an HTTP `Range: bytes=start-end` header against a known `file_len`.
/// Returns `Some((start, end_inclusive))` when satisfiable, or `None` when invalid/unsatisfiable.
fn parse_byte_range(range_header: &str, file_len: u64) -> Option<(u64, u64)> {
    if file_len == 0 {
        return None;
    }
    let spec = range_header.trim().strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (start_str, end_str) = first.split_once('-')?;

    if start_str.is_empty() {
        // Suffix range `bytes=-N`
        let suffix: u64 = end_str.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = file_len.saturating_sub(suffix);
        return Some((start, file_len - 1));
    }

    let start: u64 = start_str.parse().ok()?;
    if start >= file_len {
        return None;
    }

    let end = if end_str.is_empty() {
        (start.saturating_add(MAX_MEDIA_RANGE_CHUNK - 1)).min(file_len - 1)
    } else {
        let parsed_end: u64 = end_str.parse().ok()?;
        if parsed_end < start {
            return None;
        }
        parsed_end
            .min(file_len - 1)
            .min(start.saturating_add(MAX_MEDIA_RANGE_CHUNK - 1))
    };

    Some((start, end))
}

fn media_mime_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        _ => "video/mp4",
    }
}

fn error_response(status: StatusCode, msg: &str) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(msg.as_bytes().to_vec())
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

fn jpeg_response(bytes: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/jpeg")
        .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(bytes)
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

/// Dispatch thumbnail/preview decoding onto the background `rayon` worker pool so WebView2's
/// `WebResourceRequested` UI thread is NEVER blocked.
fn handle_image_protocol_async(
    engine: ThumbEngine,
    uri_path: String,
    variant: ThumbVariant,
    responder: UriSchemeResponder,
) {
    rayon::spawn(move || {
        let Some(path) = decode_protocol_path(&uri_path) else {
            responder.respond(error_response(StatusCode::BAD_REQUEST, "Missing image path"));
            return;
        };

        match engine.get_or_generate(&path, variant) {
            Ok(bytes) => {
                debug!(path = %path.display(), ?variant, len = bytes.len(), "Served protocol image");
                responder.respond(jpeg_response(bytes.to_vec()));
            }
            Err(err) => {
                warn!(path = %path.display(), ?variant, error = %err, "Failed to serve protocol image");
                let status = if !path.exists() {
                    StatusCode::NOT_FOUND
                } else {
                    StatusCode::UNPROCESSABLE_ENTITY
                };
                responder.respond(error_response(status, &err.to_string()));
            }
        }
    });
}

/// Async HTTP 206 Partial Content byte-range streaming handler for local `.mp4`/`.mov` playback.
fn handle_media_protocol_async(
    uri_path: String,
    range_header: Option<String>,
    responder: UriSchemeResponder,
) {
    rayon::spawn(move || {
        let Some(path) = decode_protocol_path(&uri_path) else {
            responder.respond(error_response(StatusCode::BAD_REQUEST, "Missing media path"));
            return;
        };

        let mut file = match File::open(&path) {
            Ok(f) => f,
            Err(err) => {
                warn!(path = %path.display(), error = %err, "Failed to open media file");
                responder.respond(error_response(StatusCode::NOT_FOUND, &err.to_string()));
                return;
            }
        };

        let file_len = match file.metadata() {
            Ok(m) => m.len(),
            Err(err) => {
                responder.respond(error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &err.to_string(),
                ));
                return;
            }
        };

        let mime = media_mime_type(&path);

        if let Some(range_val) = range_header {
            let Some((start, end)) = parse_byte_range(&range_val, file_len) else {
                let resp = Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{file_len}"))
                    .header(header::ACCEPT_RANGES, "bytes")
                    .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                    .body(Vec::new())
                    .unwrap_or_else(|_| Response::new(Vec::new()));
                responder.respond(resp);
                return;
            };

            let len = (end - start + 1) as usize;
            let mut buf = vec![0u8; len];
            if let Err(err) = file
                .seek(SeekFrom::Start(start))
                .and_then(|_| file.read_exact(&mut buf))
            {
                responder.respond(error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &err.to_string(),
                ));
                return;
            }

            let resp = Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_TYPE, mime)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, len.to_string())
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{end}/{file_len}"),
                )
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .body(buf)
                .unwrap_or_else(|_| Response::new(Vec::new()));
            responder.respond(resp);
            return;
        }

        // Unranged request: cap initial chunk or return full small clip with Accept-Ranges: bytes
        if file_len > MAX_MEDIA_RANGE_CHUNK {
            let end = MAX_MEDIA_RANGE_CHUNK - 1;
            let len = MAX_MEDIA_RANGE_CHUNK as usize;
            let mut buf = vec![0u8; len];
            if let Err(err) = file.read_exact(&mut buf) {
                responder.respond(error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &err.to_string(),
                ));
                return;
            }
            let resp = Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_TYPE, mime)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, len.to_string())
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes 0-{end}/{file_len}"),
                )
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .body(buf)
                .unwrap_or_else(|_| Response::new(Vec::new()));
            responder.respond(resp);
            return;
        }

        let mut buf = Vec::with_capacity(file_len as usize);
        if let Err(err) = file.read_to_end(&mut buf) {
            responder.respond(error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &err.to_string(),
            ));
            return;
        }

        let resp = Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, buf.len().to_string())
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .body(buf)
            .unwrap_or_else(|_| Response::new(Vec::new()));
        responder.respond(resp);
    });
}

/// Run the GeoRustSetter Tauri v2 desktop application.
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("grs_desktop=info,warn,nom_exif=error")),
        )
        .try_init();

    let app_state = Arc::new(AppState::initialize());
    let thumb_engine_grid = app_state.thumbs.clone();
    let thumb_engine_preview = app_state.thumbs.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(app_state)
        .register_asynchronous_uri_scheme_protocol("thumb", move |_ctx, request, responder| {
            let uri_path = request.uri().path().to_string();
            let variant = parse_thumb_variant(request.uri().query());
            handle_image_protocol_async(thumb_engine_grid.clone(), uri_path, variant, responder);
        })
        .register_asynchronous_uri_scheme_protocol("preview", move |_ctx, request, responder| {
            let uri_path = request.uri().path().to_string();
            handle_image_protocol_async(
                thumb_engine_preview.clone(),
                uri_path,
                ThumbVariant::Preview,
                responder,
            );
        })
        .register_asynchronous_uri_scheme_protocol("media", move |_ctx, request, responder| {
            let uri_path = request.uri().path().to_string();
            let range = request
                .headers()
                .get(header::RANGE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            handle_media_protocol_async(uri_path, range, responder);
        })
        .invoke_handler(tauri::generate_handler![
            commands::scan_folder,
            commands::open_files,
            commands::get_photo_all_tags,
            commands::save_metadata_batch,
            commands::load_tracks,
            commands::preview_track_sync,
            commands::reverse_geocode_batch,
            commands::lookup_elevation_batch,
            commands::sync_buddy_folder,
            commands::export_photos,
            commands::list_favorites,
            commands::save_favorite,
            commands::delete_favorite,
            commands::list_templates,
            commands::save_template,
            commands::delete_template,
            commands::list_undo_history,
            commands::undo_latest,
            commands::redo_latest,
            commands::query_catalog,
            commands::get_telemetry,
            commands::clear_thumb_cache,
            commands::prewarm_thumbs,
        ])
        .run(tauri::generate_context!())
        .expect("error while running GeoRustSetter desktop application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_windows_and_cyrillic_protocol_paths() {
        let p = decode_protocol_path("/C%3A%5CPhotos%5C%D0%A2%D0%B5%D1%81%D1%82%20%D0%A4%D0%BE%D1%82%D0%BE%5CIMG%201.jpg")
            .expect("valid decoded path");
        assert_eq!(p, PathBuf::from(r"C:\Photos\Тест Фото\IMG 1.jpg"));

        let leading_slash_drive = decode_protocol_path("/%2FC%3A/Work/photo.cr3").expect("drive");
        #[cfg(windows)]
        assert_eq!(leading_slash_drive, PathBuf::from("C:/Work/photo.cr3"));
        #[cfg(not(windows))]
        assert_eq!(leading_slash_drive, PathBuf::from("/C:/Work/photo.cr3"));

        assert!(decode_protocol_path("/").is_none());
    }

    #[test]
    fn parse_variant_query_flags() {
        assert_eq!(parse_thumb_variant(None), ThumbVariant::Grid);
        assert_eq!(parse_thumb_variant(Some("v=12345&s=grid")), ThumbVariant::Grid);
        assert_eq!(parse_thumb_variant(Some("v=12345&s=medium")), ThumbVariant::Medium);
    }

    #[test]
    fn parse_http_byte_ranges_for_media_protocol() {
        assert_eq!(parse_byte_range("bytes=0-1023", 10_000), Some((0, 1023)));
        assert_eq!(
            parse_byte_range("bytes=500-", 10_000),
            Some((500, 9_999))
        );
        assert_eq!(
            parse_byte_range("bytes=-500", 10_000),
            Some((9_500, 9_999))
        );
        // Huge open-ended range is clamped to MAX_MEDIA_RANGE_CHUNK
        assert_eq!(
            parse_byte_range("bytes=0-", 100_000_000),
            Some((0, MAX_MEDIA_RANGE_CHUNK - 1))
        );
        assert_eq!(parse_byte_range("bytes=20000-", 10_000), None);
        assert_eq!(parse_byte_range("bytes=500-200", 10_000), None);
    }
}
