use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Instant, UNIX_EPOCH};

use grs_core::{
    apply_metadata_batch, read_all_tags, read_photo_metadata, sync_buddy_files_with_exiftool,
    BatchWriteReport, BuddySyncDirection, BuddySyncOptions, FieldPatch, HeadingRef,
    JpegWriteMode, MetadataPatch, MetadataWriteJob, PhotoFormat, PhotoRecord, RawTagEntry,
    RawWriteMode, ScanProgress, WritePolicy,
};
use grs_geo::{
    export_photos_csv, export_photos_gpx, export_photos_kml, filter_outliers,
    load_tracks as load_geo_tracks, simplify_track, sync_photos_to_tracks, Track, TrackSegment,
    TrackSyncOptions,
};
use grs_index::{CatalogFilter, FavoriteLocation, FileStat, NewFavoriteLocation, UndoEntry};
use grs_thumb::ThumbVariant;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::State;

use crate::state::AppState;

const TRACK_COLORS: &[&str] = &[
    "#38BDF8", "#10B981", "#F59E0B", "#FB7185", "#A3E635", "#22D3EE",
];

// ==========================================================================
// IPC DTOs (aligned 1:1 with ui/src/types/models.ts)
// ==========================================================================

#[derive(Debug, Clone, Serialize)]
pub struct ScanResultDto {
    pub root: String,
    pub recursive: bool,
    pub photos: Vec<PhotoRecord>,
    pub elapsed_ms: u64,
    pub unchanged_count: usize,
    pub parsed_count: usize,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct UiMetadataPatch {
    pub lat: FieldPatch<f64>,
    pub lon: FieldPatch<f64>,
    pub altitude_m: FieldPatch<f64>,
    pub heading_deg: FieldPatch<f64>,
    pub heading_ref: FieldPatch<HeadingRef>,
    pub dest_lat: FieldPatch<f64>,
    pub dest_lon: FieldPatch<f64>,
    pub sublocation: FieldPatch<String>,
    pub city: FieldPatch<String>,
    pub state: FieldPatch<String>,
    pub country: FieldPatch<String>,
    pub country_code: FieldPatch<String>,
    pub caption: FieldPatch<String>,
    pub title: FieldPatch<String>,
    pub rating: FieldPatch<i8>,
    pub keywords_replace: Option<Vec<String>>,
    pub keywords_add: Vec<String>,
    pub keywords_remove: Vec<String>,
    pub foreign_keys_add: Vec<String>,
    pub foreign_keys_replace: Option<Vec<String>>,
    pub date_shift_secs: Option<i64>,
    pub tz_offset: FieldPatch<String>,
}

impl From<UiMetadataPatch> for MetadataPatch {
    fn from(p: UiMetadataPatch) -> Self {
        Self {
            lat: p.lat,
            lon: p.lon,
            altitude_m: p.altitude_m,
            heading_deg: p.heading_deg,
            heading_ref: p.heading_ref,
            dest_lat: p.dest_lat,
            dest_lon: p.dest_lon,
            sublocation: p.sublocation,
            city: p.city,
            state: p.state,
            country: p.country,
            country_code: p.country_code,
            caption: p.caption,
            title: p.title,
            rating: p.rating,
            keywords_replace: p.keywords_replace,
            keywords_add: p.keywords_add,
            keywords_remove: p.keywords_remove,
            foreign_keys_replace: p.foreign_keys_replace,
            foreign_keys_add: p.foreign_keys_add,
            date_shift_secs: p.date_shift_secs,
            tz_offset: p.tz_offset,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct UiWriteJob {
    pub path: String,
    pub patch: UiMetadataPatch,
}

#[derive(Debug, Clone, Serialize)]
pub struct UiTrack {
    pub id: String,
    pub name: String,
    pub source_path: String,
    pub color: String,
    pub point_count: usize,
    pub segments: Vec<TrackSegment>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UiTrackSyncMatch {
    pub photo_path: String,
    pub lat: f64,
    pub lon: f64,
    pub altitude_m: Option<f64>,
    pub heading_deg: Option<f64>,
    pub time_diff_secs: f64,
    pub interpolated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct UiGeocodedPlace {
    pub name: String,
    pub admin1_name: Option<String>,
    pub country_name: String,
    pub country_code: String,
    pub timezone: Option<String>,
    pub elevation_m: Option<f64>,
    pub population: u64,
    pub lat: f64,
    pub lon: f64,
    pub distance_km: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UiBuddySyncOptions {
    pub match_prefix_len: Option<usize>,
    pub require_same_date: bool,
    pub direction: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UiBuddySyncReport {
    pub pairs_found: usize,
    pub synced_count: usize,
    pub skipped_count: usize,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportOutcome {
    pub exported: usize,
    pub output_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiFavoriteLocation {
    pub id: String,
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub altitude_m: Option<f64>,
    pub radius_m: f64,
    pub sublocation: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub country: Option<String>,
    pub country_code: Option<String>,
}

impl From<FavoriteLocation> for UiFavoriteLocation {
    fn from(f: FavoriteLocation) -> Self {
        Self {
            id: f.id.to_string(),
            name: f.name,
            lat: f.lat,
            lon: f.lon,
            altitude_m: f.altitude_m,
            radius_m: f.radius_m,
            sublocation: f.sublocation,
            city: f.city,
            state: f.state,
            country: f.country,
            country_code: f.country_code,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiMetadataTemplate {
    pub id: String,
    pub name: String,
    pub patch: serde_json::Value,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UiUndoBatchSummary {
    pub id: i64,
    pub label: String,
    pub created_at: String,
    pub count: usize,
    pub undone: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TelemetryMetricsDto {
    pub scan_ms: u64,
    pub scan_files_per_sec: u64,
    pub thumb_cache_hits_ram: u64,
    pub thumb_cache_hits_disk: u64,
    pub thumb_cache_misses: u64,
    pub thumb_cache_hit_rate_pct: f64,
    pub thumb_cache_entries: u64,
    pub thumb_cache_bytes: u64,
    pub last_save_files: usize,
    pub last_save_ms: u64,
    pub last_save_files_per_sec: u64,
    pub last_save_bytes: u64,
    pub geocoder_places_loaded: usize,
    pub geocoder_avg_us: f64,
    pub catalog_indexed_photos: usize,
    pub threads: usize,
    pub runtime: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct PrewarmOutcome {
    pub elapsed_ms: u64,
    pub count: usize,
}

// ==========================================================================
// Helper: Fast directory walker collecting FileStat for SQLite delta check
// ==========================================================================

fn collect_photo_file_stats(root: &Path, recursive: bool) -> Result<Vec<FileStat>, String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(err) if dir == root => {
                return Err(format!("Cannot read directory '{}': {err}", root.display()));
            }
            Err(_) => continue,
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                if recursive {
                    stack.push(path);
                }
                continue;
            }
            if !ft.is_file() || PhotoFormat::from_path(&path).is_none() {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let mtime_ns = meta
                .modified()
                .ok()
                .map(|st| match st.duration_since(UNIX_EPOCH) {
                    Ok(d) => i64::try_from(d.as_nanos()).unwrap_or(i64::MAX),
                    Err(e) => -i64::try_from(e.duration().as_nanos()).unwrap_or(i64::MAX),
                })
                .unwrap_or(0);
            out.push(FileStat::new(path, meta.len(), mtime_ns));
        }
    }

    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

// ==========================================================================
// Tauri Commands
// ==========================================================================

#[tauri::command]
pub async fn scan_folder(
    root: String,
    recursive: bool,
    on_progress: Channel<ScanProgress>,
    state: State<'_, Arc<AppState>>,
) -> Result<ScanResultDto, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let root_path = PathBuf::from(&root);
        if !root_path.is_dir() {
            return Err(format!("Folder does not exist: {root}"));
        }

        let disk_files = collect_photo_file_stats(&root_path, recursive)?;
        let total = disk_files.len();
        let _ = on_progress.send(ScanProgress {
            scanned: 0,
            total,
            current_file: "Comparing SQLite catalog delta...".to_string(),
        });

        let delta = app
            .catalog
            .plan_folder_delta(&root_path, recursive, &disk_files)
            .map_err(|e| e.to_string())?;

        if !delta.removed_paths.is_empty() {
            let _ = app.catalog.remove_paths(&delta.removed_paths);
        }

        // P0-6: When zero files need re-parsing, use single range-scan + parallel rayon parse!
        let cached_photos = if delta.to_parse.is_empty() {
            app.catalog
                .get_folder_photos(&root_path, recursive)
                .map_err(|e| e.to_string())?
        } else {
            app.catalog
                .get_photos_by_paths(&delta.unchanged_paths)
                .map_err(|e| e.to_string())?
        };

        let unchanged_count = cached_photos.len();
        let done_counter = AtomicUsize::new(unchanged_count);
        let parsed_photos: Vec<PhotoRecord> = delta
            .to_parse
            .par_iter()
            .filter_map(|path| {
                let rec = read_photo_metadata(path).ok();
                let n = done_counter.fetch_add(1, Ordering::Relaxed) + 1;
                if n % 24 == 0 || n == total {
                    let name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_string();
                    let _ = on_progress.send(ScanProgress {
                        scanned: n,
                        total,
                        current_file: name,
                    });
                }
                rec
            })
            .collect();

        let parsed_count = parsed_photos.len();
        if !parsed_photos.is_empty() {
            app.catalog
                .upsert_photos(&parsed_photos)
                .map_err(|e| e.to_string())?;
        }

        let mut all_photos = cached_photos;
        all_photos.extend(parsed_photos);
        all_photos.sort_by(|a, b| a.file_name.cmp(&b.file_name));

        let elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let fps = ((all_photos.len() as u64) * 1000)
            .checked_div(elapsed_ms)
            .unwrap_or((all_photos.len() as u64) * 1000);

        {
            let mut m = app.metrics.write();
            m.scan_ms = elapsed_ms;
            m.scan_files_per_sec = fps;
        }

        Ok(ScanResultDto {
            root: root_path.display().to_string(),
            recursive,
            photos: all_photos,
            elapsed_ms,
            unchanged_count,
            parsed_count,
        })
    })
    .await
    .map_err(|e| format!("Scan task failed: {e}"))?
}

/// Open explicitly selected or drag-and-dropped JPEG, PNG, MP4, MOV, RAW files (or folders).
#[tauri::command]
pub async fn open_files(
    paths: Vec<String>,
    on_progress: Channel<ScanProgress>,
    state: State<'_, Arc<AppState>>,
) -> Result<ScanResultDto, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let mut target_files: Vec<PathBuf> = Vec::new();
        let mut single_dir_root: Option<PathBuf> = None;

        if paths.len() == 1 {
            let p = PathBuf::from(&paths[0]);
            if p.is_dir() {
                single_dir_root = Some(p);
            }
        }

        for raw in &paths {
            let p = PathBuf::from(raw);
            if p.is_dir() {
                if let Ok(stats) = collect_photo_file_stats(&p, false) {
                    target_files.extend(stats.into_iter().map(|s| s.path));
                }
            } else if p.is_file() && PhotoFormat::from_path(&p).is_some() {
                target_files.push(p);
            }
        }

        target_files.sort();
        target_files.dedup();
        let total = target_files.len();
        let _ = on_progress.send(ScanProgress {
            scanned: 0,
            total,
            current_file: "Opening selected media...".to_string(),
        });

        let done_counter = AtomicUsize::new(0);
        let mut photos: Vec<PhotoRecord> = target_files
            .par_iter()
            .filter_map(|path| {
                let rec = read_photo_metadata(path).ok();
                let n = done_counter.fetch_add(1, Ordering::Relaxed) + 1;
                if n % 12 == 0 || n == total {
                    let name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_string();
                    let _ = on_progress.send(ScanProgress {
                        scanned: n,
                        total,
                        current_file: name,
                    });
                }
                rec
            })
            .collect();

        if !photos.is_empty() {
            app.catalog
                .upsert_photos(&photos)
                .map_err(|e| e.to_string())?;
        }
        photos.sort_by(|a, b| a.file_name.cmp(&b.file_name));

        let elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let fps = ((photos.len() as u64) * 1000)
            .checked_div(elapsed_ms)
            .unwrap_or((photos.len() as u64) * 1000);
        {
            let mut m = app.metrics.write();
            m.scan_ms = elapsed_ms;
            m.scan_files_per_sec = fps;
        }

        let root_label = if let Some(dir) = single_dir_root {
            dir.display().to_string()
        } else if let Some(first_parent) = target_files.first().and_then(|p| p.parent()) {
            first_parent.display().to_string()
        } else {
            format!("{} selected file(s)", photos.len())
        };

        Ok(ScanResultDto {
            root: root_label,
            recursive: false,
            parsed_count: photos.len(),
            unchanged_count: 0,
            photos,
            elapsed_ms,
        })
    })
    .await
    .map_err(|e| format!("Open files task failed: {e}"))?
}

#[tauri::command]
pub async fn get_photo_all_tags(path: String) -> Result<Vec<RawTagEntry>, String> {
    tokio::task::spawn_blocking(move || {
        read_all_tags(Path::new(&path)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Tag reader task failed: {e}"))?
}

fn record_to_restore_patch(rec: &PhotoRecord, after_patch: &MetadataPatch) -> MetadataPatch {
    MetadataPatch {
        lat: rec.geo.as_ref().map_or(FieldPatch::Clear, |g| FieldPatch::Set(g.lat)),
        lon: rec.geo.as_ref().map_or(FieldPatch::Clear, |g| FieldPatch::Set(g.lon)),
        altitude_m: rec
            .geo
            .as_ref()
            .and_then(|g| g.altitude_m)
            .map_or(FieldPatch::Clear, FieldPatch::Set),
        heading_deg: rec
            .geo
            .as_ref()
            .and_then(|g| g.heading_deg)
            .map_or(FieldPatch::Clear, FieldPatch::Set),
        heading_ref: rec
            .geo
            .as_ref()
            .and_then(|g| g.heading_ref)
            .map_or(FieldPatch::Clear, FieldPatch::Set),
        dest_lat: rec
            .geo
            .as_ref()
            .and_then(|g| g.dest_lat)
            .map_or(FieldPatch::Clear, FieldPatch::Set),
        dest_lon: rec
            .geo
            .as_ref()
            .and_then(|g| g.dest_lon)
            .map_or(FieldPatch::Clear, FieldPatch::Set),
        sublocation: rec
            .location
            .sublocation
            .clone()
            .map_or(FieldPatch::Clear, FieldPatch::Set),
        city: rec
            .location
            .city
            .clone()
            .map_or(FieldPatch::Clear, FieldPatch::Set),
        state: rec
            .location
            .state
            .clone()
            .map_or(FieldPatch::Clear, FieldPatch::Set),
        country: rec
            .location
            .country
            .clone()
            .map_or(FieldPatch::Clear, FieldPatch::Set),
        country_code: rec
            .location
            .country_code
            .clone()
            .map_or(FieldPatch::Clear, FieldPatch::Set),
        caption: rec
            .editorial
            .caption
            .clone()
            .map_or(FieldPatch::Clear, FieldPatch::Set),
        title: rec
            .editorial
            .title
            .clone()
            .map_or(FieldPatch::Clear, FieldPatch::Set),
        rating: rec
            .editorial
            .rating
            .map_or(FieldPatch::Clear, FieldPatch::Set),
        keywords_replace: Some(rec.editorial.keywords.clone()),
        foreign_keys_replace: Some(rec.editorial.foreign_keys.clone()),
        date_shift_secs: after_patch.date_shift_secs.map(|s| -s),
        tz_offset: rec.tz_offset.clone().map_or(FieldPatch::Clear, FieldPatch::Set),
        ..Default::default()
    }
}

#[tauri::command]
pub async fn save_metadata_batch(
    jobs: Vec<UiWriteJob>,
    policy: WritePolicy,
    on_progress: Channel<ScanProgress>,
    state: State<'_, Arc<AppState>>,
) -> Result<BatchWriteReport, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let total = jobs.len();
        let _ = on_progress.send(ScanProgress {
            scanned: 0,
            total,
            current_file: "Writing metadata...".to_string(),
        });

        let needs_exiftool = policy.raw_mode == RawWriteMode::ExifToolEmbedded
            || policy.jpeg_mode == JpegWriteMode::ExifToolFallback;
        let exiftool_arc = if needs_exiftool {
            Some(app.get_or_init_exiftool()?)
        } else {
            None
        };

        let core_jobs: Vec<MetadataWriteJob> = jobs
            .into_iter()
            .map(|j| MetadataWriteJob {
                path: PathBuf::from(j.path),
                patch: j.patch.into(),
            })
            .collect();

        // P1-9: Fetch all prior records in ONE batched SQLite query instead of N serial queries!
        let job_paths: Vec<PathBuf> = core_jobs.iter().map(|j| j.path.clone()).collect();
        let cached_prior = app
            .catalog
            .get_photos_by_paths(&job_paths)
            .unwrap_or_default();
        let prior_map: std::collections::HashMap<PathBuf, PhotoRecord> = cached_prior
            .into_iter()
            .map(|r| (r.path.clone(), r))
            .collect();

        let undo_entries: Vec<UndoEntry> = core_jobs
            .iter()
            .filter_map(|job| {
                let prev = prior_map
                    .get(&job.path)
                    .cloned()
                    .or_else(|| read_photo_metadata(&job.path).ok())?;
                Some(UndoEntry {
                    path: job.path.clone(),
                    before: record_to_restore_patch(&prev, &job.patch),
                    after: job.patch.clone(),
                })
            })
            .collect();

        let report = apply_metadata_batch(&core_jobs, &policy, exiftool_arc.as_deref());

        // Re-read successfully written photos into SQLite catalog so warm reopens stay exact
        let updated_records: Vec<PhotoRecord> = report
            .outcomes
            .par_iter()
            .filter(|o| o.error.is_none())
            .filter_map(|o| read_photo_metadata(&o.path).ok())
            .collect();

        if !updated_records.is_empty() {
            let _ = app.catalog.upsert_photos(&updated_records);
        }
        if report.succeeded > 0 && !undo_entries.is_empty() {
            let label = format!("Saved {} photo(s)", report.succeeded);
            let _ = app.catalog.push_undo_batch(&label, &undo_entries);
        }

        let _ = on_progress.send(ScanProgress {
            scanned: total,
            total,
            current_file: "Done".to_string(),
        });

        let fps = ((report.succeeded as u64) * 1000)
            .checked_div(report.wall_ms)
            .unwrap_or((report.succeeded as u64) * 1000);
        {
            let mut m = app.metrics.write();
            m.last_save_files = report.succeeded;
            m.last_save_ms = report.wall_ms;
            m.last_save_files_per_sec = fps;
            m.last_save_bytes = report.total_bytes_written;
        }

        Ok(report)
    })
    .await
    .map_err(|e| format!("Save batch task failed: {e}"))?
}

#[tauri::command]
pub async fn load_tracks(
    paths: Vec<String>,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<UiTrack>, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let path_bufs: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        let loaded = load_geo_tracks(&path_bufs).map_err(|e| e.to_string())?;

        let mut store = app.tracks.write();
        let mut out = Vec::with_capacity(loaded.len());

        for raw_track in loaded {
            let cleaned: Track = filter_outliers(&raw_track, 350.0);
            let point_count = cleaned.point_count();
            let id = format!(
                "trk-{}-{}",
                store.len() + 1,
                cleaned
                    .source_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .unwrap_or("track")
            );
            let color = TRACK_COLORS[store.len() % TRACK_COLORS.len()].to_string();
            let source_path = cleaned
                .source_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();

            // Keep full-resolution track for O(log N) timestamp sync,
            // simplify huge tracks (>6k pts) for 120 FPS WebGL map rendering.
            let display_track = if point_count > 6_000 {
                simplify_track(&cleaned, 4.0)
            } else {
                cleaned.clone()
            };

            store.insert(id.clone(), cleaned);
            out.push(UiTrack {
                id,
                name: display_track.name,
                source_path,
                color,
                point_count,
                segments: display_track.segments,
            });
        }

        Ok(out)
    })
    .await
    .map_err(|e| format!("Load tracks task failed: {e}"))?
}

#[tauri::command]
pub async fn preview_track_sync(
    photo_timestamps: Vec<(String, i64)>,
    track_ids: Vec<String>,
    options: TrackSyncOptions,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<UiTrackSyncMatch>, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let tracks: Vec<Track> = {
            let guard = app.tracks.read();
            if track_ids.is_empty() {
                guard.values().cloned().collect()
            } else {
                track_ids
                    .iter()
                    .filter_map(|id| guard.get(id).cloned())
                    .collect()
            }
        };

        if tracks.is_empty() {
            return Ok(Vec::new());
        }

        let pairs: Vec<(PathBuf, i64)> = photo_timestamps
            .into_iter()
            .map(|(p, ts)| (PathBuf::from(p), ts))
            .collect();

        let matches = sync_photos_to_tracks(&pairs, &tracks, &options);
        let ui_matches = matches
            .into_iter()
            .filter_map(|m| {
                if !m.matched {
                    return None;
                }
                let lat = m.lat?;
                let lon = m.lon?;
                Some(UiTrackSyncMatch {
                    photo_path: m.path.display().to_string(),
                    lat,
                    lon,
                    altitude_m: m.ele,
                    heading_deg: m.heading_deg,
                    time_diff_secs: m.time_diff_ms.unwrap_or(0) as f64 / 1000.0,
                    interpolated: m.interpolated,
                })
            })
            .collect();

        Ok(ui_matches)
    })
    .await
    .map_err(|e| format!("Track sync task failed: {e}"))?
}

#[tauri::command]
pub async fn reverse_geocode_batch(
    coords: Vec<(f64, f64)>,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<Option<UiGeocodedPlace>>, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let results = app.geocoder.reverse_geocode_batch(&coords);
        if !coords.is_empty() {
            let avg_us = started.elapsed().as_secs_f64() * 1_000_000.0 / (coords.len() as f64);
            app.metrics.write().geocoder_avg_us = avg_us;
        }

        let out = results
            .into_iter()
            .map(|opt| {
                opt.map(|p| UiGeocodedPlace {
                    name: p.name,
                    admin1_name: p.admin1_name,
                    country_name: p.country_name,
                    country_code: p.country_code,
                    timezone: if p.timezone.is_empty() {
                        None
                    } else {
                        Some(p.timezone)
                    },
                    elevation_m: p.elevation_m,
                    population: p.population,
                    lat: p.lat,
                    lon: p.lon,
                    distance_km: p.distance_km,
                })
            })
            .collect();
        Ok(out)
    })
    .await
    .map_err(|e| format!("Reverse geocode task failed: {e}"))?
}

#[tauri::command]
pub async fn lookup_elevation_batch(
    coords: Vec<(f64, f64)>,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<Option<f64>>, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let results = app
            .elevation
            .elevation_batch(&coords, Some(app.geocoder.as_ref()));
        Ok(results
            .into_iter()
            .map(|r| r.map(|v| v.elevation_m))
            .collect())
    })
    .await
    .map_err(|e| format!("Elevation lookup task failed: {e}"))?
}

#[tauri::command]
pub async fn sync_buddy_folder(
    folder: String,
    recursive: bool,
    options: UiBuddySyncOptions,
    state: State<'_, Arc<AppState>>,
) -> Result<UiBuddySyncReport, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let dir = PathBuf::from(&folder);
        let direction = match options.direction.as_str() {
            "raw_to_jpeg" => BuddySyncDirection::LeftToRight,
            "jpeg_to_raw" => BuddySyncDirection::RightToLeft,
            _ => BuddySyncDirection::FillMissingBothWays,
        };
        let core_opts = BuddySyncOptions {
            recursive,
            prefix_len: options.match_prefix_len,
            require_same_taken_date: options.require_same_date,
            direction,
            ..Default::default()
        };
        let report =
            sync_buddy_files_with_exiftool(&dir, &dir, &core_opts, None).map_err(|e| e.to_string())?;

        // Re-index updated files in SQLite catalog
        let updated_paths: Vec<PathBuf> = report
            .pairs
            .iter()
            .filter(|p| p.applied && p.error.is_none())
            .map(|p| p.target.clone())
            .collect();
        let records: Vec<PhotoRecord> = updated_paths
            .par_iter()
            .filter_map(|p| read_photo_metadata(p).ok())
            .collect();
        if !records.is_empty() {
            let _ = app.catalog.upsert_photos(&records);
        }

        let skipped = report.pairs_matched.saturating_sub(report.files_updated);
        Ok(UiBuddySyncReport {
            pairs_found: report.pairs_matched,
            synced_count: report.files_updated,
            skipped_count: skipped,
            elapsed_ms: report.elapsed_ms,
        })
    })
    .await
    .map_err(|e| format!("Buddy sync task failed: {e}"))?
}

#[tauri::command]
pub async fn export_photos(
    paths: Vec<String>,
    format: String,
    output_path: String,
    state: State<'_, Arc<AppState>>,
) -> Result<ExportOutcome, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let path_bufs: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        let mut records = app
            .catalog
            .get_photos_by_paths(&path_bufs)
            .map_err(|e| e.to_string())?;

        if records.is_empty() {
            records = path_bufs
                .par_iter()
                .filter_map(|p| read_photo_metadata(p).ok())
                .collect();
        }

        let file = File::create(&output_path)
            .map_err(|e| format!("Cannot create export file '{output_path}': {e}"))?;
        let writer = BufWriter::new(file);

        let exported = match format.to_ascii_lowercase().as_str() {
            "gpx" => export_photos_gpx(&records, writer, Some("GeoRustSetter Export"))
                .map_err(|e| e.to_string())?,
            "kml" => export_photos_kml(&records, writer, "GeoRustSetter Export")
                .map_err(|e| e.to_string())?,
            "csv" => export_photos_csv(&records, writer).map_err(|e| e.to_string())?,
            other => return Err(format!("Unsupported export format: {other}")),
        };

        Ok(ExportOutcome {
            exported,
            output_path,
        })
    })
    .await
    .map_err(|e| format!("Export task failed: {e}"))?
}

// ==========================================================================
// Favorites, Templates, Undo History, Telemetry, Cache
// ==========================================================================

#[tauri::command]
pub async fn list_favorites(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<UiFavoriteLocation>, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let list = app.catalog.list_favorites().map_err(|e| e.to_string())?;
        Ok(list.into_iter().map(UiFavoriteLocation::from).collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn save_favorite(
    favorite: UiFavoriteLocation,
    state: State<'_, Arc<AppState>>,
) -> Result<UiFavoriteLocation, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        if let Ok(existing_id) = favorite.id.parse::<i64>() {
            let fav_row = FavoriteLocation {
                id: existing_id,
                name: favorite.name.clone(),
                lat: favorite.lat,
                lon: favorite.lon,
                altitude_m: favorite.altitude_m,
                radius_m: favorite.radius_m,
                sublocation: favorite.sublocation.clone(),
                city: favorite.city.clone(),
                state: favorite.state.clone(),
                country: favorite.country.clone(),
                country_code: favorite.country_code.clone(),
            };
            if app
                .catalog
                .update_favorite(&fav_row)
                .map_err(|e| e.to_string())?
            {
                return Ok(UiFavoriteLocation::from(fav_row));
            }
        }

        let created = app
            .catalog
            .create_favorite(&NewFavoriteLocation {
                name: favorite.name,
                lat: favorite.lat,
                lon: favorite.lon,
                altitude_m: favorite.altitude_m,
                radius_m: favorite.radius_m,
                sublocation: favorite.sublocation,
                city: favorite.city,
                state: favorite.state,
                country: favorite.country,
                country_code: favorite.country_code,
            })
            .map_err(|e| e.to_string())?;
        Ok(UiFavoriteLocation::from(created))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn delete_favorite(id: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let numeric = id
            .parse::<i64>()
            .map_err(|_| format!("Invalid favorite id: {id}"))?;
        app.catalog
            .delete_favorite(numeric)
            .map_err(|e| e.to_string())?;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn list_templates(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<UiMetadataTemplate>, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let list = app.catalog.list_templates().map_err(|e| e.to_string())?;
        list.into_iter()
            .map(|t| {
                let patch = serde_json::to_value(&t.patch).map_err(|e| e.to_string())?;
                Ok(UiMetadataTemplate {
                    id: t.id.to_string(),
                    name: t.name,
                    patch,
                    updated_at: t.updated_at,
                })
            })
            .collect()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn save_template(
    template: UiMetadataTemplate,
    state: State<'_, Arc<AppState>>,
) -> Result<UiMetadataTemplate, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let ui_patch: UiMetadataPatch =
            serde_json::from_value(template.patch).map_err(|e| e.to_string())?;
        let core_patch: MetadataPatch = ui_patch.into();

        if let Ok(existing_id) = template.id.parse::<i64>() {
            if let Some(updated) = app
                .catalog
                .update_template(existing_id, &template.name, &core_patch)
                .map_err(|e| e.to_string())?
            {
                let patch = serde_json::to_value(&updated.patch).map_err(|e| e.to_string())?;
                return Ok(UiMetadataTemplate {
                    id: updated.id.to_string(),
                    name: updated.name,
                    patch,
                    updated_at: updated.updated_at,
                });
            }
        }

        let created = app
            .catalog
            .create_template(&template.name, &core_patch)
            .map_err(|e| e.to_string())?;
        let patch = serde_json::to_value(&created.patch).map_err(|e| e.to_string())?;
        Ok(UiMetadataTemplate {
            id: created.id.to_string(),
            name: created.name,
            patch,
            updated_at: created.updated_at,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn delete_template(id: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let numeric = id
            .parse::<i64>()
            .map_err(|_| format!("Invalid template id: {id}"))?;
        app.catalog
            .delete_template(numeric)
            .map_err(|e| e.to_string())?;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn list_undo_history(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<UiUndoBatchSummary>, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let list = app
            .catalog
            .list_history(Some(50))
            .map_err(|e| e.to_string())?;
        Ok(list
            .into_iter()
            .map(|b| UiUndoBatchSummary {
                id: b.id,
                label: b.label,
                created_at: b.created_at,
                count: b.entries.len(),
                undone: b.undone,
            })
            .collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn undo_latest(
    policy: WritePolicy,
    state: State<'_, Arc<AppState>>,
) -> Result<Option<BatchWriteReport>, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let Some(batch) = app.catalog.undo_latest().map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        let needs_exiftool = policy.raw_mode == RawWriteMode::ExifToolEmbedded
            || policy.jpeg_mode == JpegWriteMode::ExifToolFallback;
        let exiftool_arc = if needs_exiftool {
            Some(app.get_or_init_exiftool()?)
        } else {
            None
        };
        let jobs: Vec<MetadataWriteJob> = batch
            .entries
            .into_iter()
            .map(|e| MetadataWriteJob {
                path: e.path,
                patch: e.before,
            })
            .collect();
        let report = apply_metadata_batch(&jobs, &policy, exiftool_arc.as_deref());
        let refreshed: Vec<PhotoRecord> = report
            .outcomes
            .par_iter()
            .filter(|o| o.error.is_none())
            .filter_map(|o| read_photo_metadata(&o.path).ok())
            .collect();
        if !refreshed.is_empty() {
            let _ = app.catalog.upsert_photos(&refreshed);
        }
        Ok(Some(report))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn redo_latest(
    policy: WritePolicy,
    state: State<'_, Arc<AppState>>,
) -> Result<Option<BatchWriteReport>, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let Some(batch) = app.catalog.redo_latest().map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        let needs_exiftool = policy.raw_mode == RawWriteMode::ExifToolEmbedded
            || policy.jpeg_mode == JpegWriteMode::ExifToolFallback;
        let exiftool_arc = if needs_exiftool {
            Some(app.get_or_init_exiftool()?)
        } else {
            None
        };
        let jobs: Vec<MetadataWriteJob> = batch
            .entries
            .into_iter()
            .map(|e| MetadataWriteJob {
                path: e.path,
                patch: e.after,
            })
            .collect();
        let report = apply_metadata_batch(&jobs, &policy, exiftool_arc.as_deref());
        let refreshed: Vec<PhotoRecord> = report
            .outcomes
            .par_iter()
            .filter(|o| o.error.is_none())
            .filter_map(|o| read_photo_metadata(&o.path).ok())
            .collect();
        if !refreshed.is_empty() {
            let _ = app.catalog.upsert_photos(&refreshed);
        }
        Ok(Some(report))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn query_catalog(
    filter: CatalogFilter,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<PhotoRecord>, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || app.catalog.query(&filter).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn get_telemetry(
    state: State<'_, Arc<AppState>>,
) -> Result<TelemetryMetricsDto, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let cache = app.thumbs.cache_stats();
        let total_lookups = cache.ram_hits + cache.disk_hits + cache.misses;
        let hit_rate = if total_lookups > 0 {
            ((cache.ram_hits + cache.disk_hits) as f64 / total_lookups as f64) * 100.0
        } else {
            100.0
        };

        let catalog_indexed_photos = app
            .catalog
            .count(&CatalogFilter::default())
            .unwrap_or(0);
        let m = app.metrics.read().clone();

        Ok(TelemetryMetricsDto {
            scan_ms: m.scan_ms,
            scan_files_per_sec: m.scan_files_per_sec,
            thumb_cache_hits_ram: cache.ram_hits,
            thumb_cache_hits_disk: cache.disk_hits,
            thumb_cache_misses: cache.misses,
            thumb_cache_hit_rate_pct: hit_rate,
            thumb_cache_entries: cache.disk_entries.max(cache.ram_entries as u64),
            thumb_cache_bytes: cache.disk_stored_bytes.max(cache.ram_bytes as u64),
            last_save_files: m.last_save_files,
            last_save_ms: m.last_save_ms,
            last_save_files_per_sec: m.last_save_files_per_sec,
            last_save_bytes: m.last_save_bytes,
            geocoder_places_loaded: app.geocoder.len(),
            geocoder_avg_us: m.geocoder_avg_us,
            catalog_indexed_photos,
            threads: rayon::current_num_threads(),
            runtime: "tauri",
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn clear_thumb_cache(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || app.thumbs.clear_cache().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn prewarm_thumbs(
    paths: Vec<String>,
    state: State<'_, Arc<AppState>>,
) -> Result<PrewarmOutcome, String> {
    let app = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let bufs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        let cancel = AtomicBool::new(false);
        let stats = app
            .thumbs
            .prewarm_batch(&bufs, ThumbVariant::Grid, &cancel, |_, _| {});
        Ok(PrewarmOutcome {
            elapsed_ms: stats.elapsed_ms,
            count: stats.succeeded(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}
