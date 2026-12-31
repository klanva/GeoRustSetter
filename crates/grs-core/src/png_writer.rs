use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::OnceLock;

use crate::error::{GrsError, GrsResult};
use crate::jpeg_writer::{
    build_fresh_tiff_exif, compute_new_exif_datetime, copy_large_buffered,
    patch_tiff_exif_preserving_offsets,
};
use crate::model::{FieldPatch, MetadataPatch, WritePolicy};
use crate::scanner::read_photo_metadata;
use crate::timestamps::{retry_on_sharing_violation, FileTimestamps};
use crate::xmp::{self, validate_patch_coords, XmpData};

const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const PNG_XMP_KEY: &[u8] = b"XML:com.adobe.xmp\0";

/// Summary returned by [`write_png_metadata`].
#[derive(Debug, Clone)]
pub struct PngWriteResult {
    pub bytes_written: u64,
}

/// Pure-Rust lossless PNG metadata writer.
///
/// Updates/inserts:
/// - `eXIf` chunk (valid TIFF/EXIF GPS + DateTime + Orientation/Dimensions, with valid CRC32)
/// - `iTXt` chunk (`XML:com.adobe.xmp`, preserving unknown XMP namespaces/elements)
///
/// Guarantees:
/// - `IHDR`, `PLTE`, `IDAT`, `IEND`, and all other non-EXIF/non-XMP chunks are copied
///   **byte-for-byte verbatim** (0% pixel re-encoding!).
/// - Atomic temp-file + persist replacement, with optional `preserve_mtime` and `create_backup`.
pub fn write_png_metadata(
    path: &Path,
    patch: &MetadataPatch,
    policy: &WritePolicy,
) -> GrsResult<PngWriteResult> {
    validate_patch_coords(patch)?;

    let mut src_file = File::open(path).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let orig_meta = src_file.metadata().map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let orig_timestamps = FileTimestamps::from_metadata(&orig_meta);

    let current_record = read_photo_metadata(path)?;

    // Scan PNG chunk directory (seeking over IDAT without allocating pixel bytes in RAM!)
    let mut reader = BufReader::with_capacity(64 * 1024, &mut src_file);
    let mut sig = [0u8; 8];
    reader
        .read_exact(&mut sig)
        .map_err(|_| GrsError::MalformedMetadata {
            path: path.display().to_string(),
            reason: "File too small to be a PNG".into(),
        })?;
    if &sig != PNG_SIG {
        return Err(GrsError::MalformedMetadata {
            path: path.display().to_string(),
            reason: "Invalid PNG signature".into(),
        });
    }

    struct ChunkSpan {
        chunk_type: [u8; 4],
        file_offset: u64,
        total_len: u64, // 4(len) + 4(type) + data_len + 4(crc)
        is_exif: bool,
        is_xmp_itxt: bool,
    }

    let mut spans: Vec<ChunkSpan> = Vec::with_capacity(32);
    let mut existing_exif: Option<Vec<u8>> = None;
    let mut existing_xmp: Option<Vec<u8>> = None;
    let mut ihdr_dims: Option<(u32, u32)> = None;

    loop {
        let chunk_start = reader.stream_position().map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let mut hdr = [0u8; 8];
        if let Err(e) = reader.read_exact(&mut hdr) {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                break;
            }
            return Err(GrsError::Io {
                path: path.display().to_string(),
                source: e,
            });
        }
        let data_len = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
        let chunk_type = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let total_len = 12u64 + data_len as u64;

        let mut is_exif = false;
        let mut is_xmp_itxt = false;

        if &chunk_type == b"IHDR" && data_len >= 8 {
            let mut ihdr_data = [0u8; 8];
            reader
                .read_exact(&mut ihdr_data)
                .map_err(|_| GrsError::MalformedMetadata {
                    path: path.display().to_string(),
                    reason: "Truncated PNG IHDR chunk".into(),
                })?;
            let w = u32::from_be_bytes([ihdr_data[0], ihdr_data[1], ihdr_data[2], ihdr_data[3]]);
            let h = u32::from_be_bytes([ihdr_data[4], ihdr_data[5], ihdr_data[6], ihdr_data[7]]);
            if w > 0 && h > 0 {
                ihdr_dims = Some((w, h));
            }
            let rem = (data_len - 8 + 4) as i64;
            reader
                .seek(SeekFrom::Current(rem))
                .map_err(|source| GrsError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
        } else if &chunk_type == b"eXIf" && data_len <= 1024 * 1024 {
            is_exif = true;
            let mut payload = vec![0u8; data_len];
            reader
                .read_exact(&mut payload)
                .map_err(|_| GrsError::MalformedMetadata {
                    path: path.display().to_string(),
                    reason: "Truncated PNG eXIf chunk".into(),
                })?;
            reader
                .seek(SeekFrom::Current(4))
                .map_err(|source| GrsError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
            if existing_exif.is_none() {
                existing_exif = Some(payload);
            }
        } else if &chunk_type == b"iTXt" && data_len <= 4 * 1024 * 1024 {
            let mut payload = vec![0u8; data_len];
            reader
                .read_exact(&mut payload)
                .map_err(|_| GrsError::MalformedMetadata {
                    path: path.display().to_string(),
                    reason: "Truncated PNG iTXt chunk".into(),
                })?;
            reader
                .seek(SeekFrom::Current(4))
                .map_err(|source| GrsError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
            if let Some(rest) = payload.strip_prefix(PNG_XMP_KEY) {
                is_xmp_itxt = true;
                if existing_xmp.is_none() && rest.len() >= 4 && rest[0] == 0 {
                    let after_flags = &rest[2..];
                    if let Some(lang_nul) = after_flags.iter().position(|&b| b == 0) {
                        let after_lang = &after_flags[lang_nul + 1..];
                        if let Some(tk_nul) = after_lang.iter().position(|&b| b == 0) {
                            let text = &after_lang[tk_nul + 1..];
                            if !text.is_empty() {
                                existing_xmp = Some(text.to_vec());
                            }
                        }
                    }
                }
            }
        } else {
            // Skip pixel IDAT or ancillary chunk via Seek (zero RAM copy!)
            reader
                .seek(SeekFrom::Current((data_len + 4) as i64))
                .map_err(|source| GrsError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
        }

        spans.push(ChunkSpan {
            chunk_type,
            file_offset: chunk_start,
            total_len,
            is_exif,
            is_xmp_itxt,
        });

        if &chunk_type == b"IEND" {
            break;
        }
    }
    drop(reader);

    if spans.is_empty() || &spans[0].chunk_type != b"IHDR" {
        return Err(GrsError::MalformedMetadata {
            path: path.display().to_string(),
            reason: "PNG missing IHDR chunk".into(),
        });
    }

    // Build updated XMP state (preserving unknown Lightroom/XMP namespaces/elements!)
    let mut xmp_data = existing_xmp
        .as_deref()
        .and_then(|raw| xmp::parse_xmp(raw).ok())
        .unwrap_or_else(|| XmpData::from_photo_record(&current_record));

    if xmp_data.lat.is_none() || xmp_data.lon.is_none() {
        if let Some(geo) = &current_record.geo {
            xmp_data.lat = Some(geo.lat);
            xmp_data.lon = Some(geo.lon);
            xmp_data.altitude_m = xmp_data.altitude_m.or(geo.altitude_m);
            xmp_data.heading_deg = xmp_data.heading_deg.or(geo.heading_deg);
            xmp_data.heading_ref = xmp_data.heading_ref.or(geo.heading_ref);
            xmp_data.dest_lat = xmp_data.dest_lat.or(geo.dest_lat);
            xmp_data.dest_lon = xmp_data.dest_lon.or(geo.dest_lon);
            xmp_data.gps_timestamp_utc = xmp_data
                .gps_timestamp_utc
                .clone()
                .or_else(|| geo.gps_timestamp_utc.clone());
        }
    }
    if xmp_data.date_created.is_none() {
        xmp_data.date_created = current_record
            .taken_at
            .as_deref()
            .map(|dt| xmp::exif_or_iso_to_xmp_date(dt, current_record.tz_offset.as_deref()));
    }
    xmp_data.apply_patch(patch, policy.auto_add_location_to_keywords)?;

    // Build updated eXIf chunk payload (raw TIFF bytes, no "Exif\0\0" prefix in PNG eXIf!)
    let new_geo = xmp_data.to_geo_point();
    let new_date =
        compute_new_exif_datetime(current_record.taken_at.as_deref(), patch.date_shift_secs);
    let new_tz = match &patch.tz_offset {
        FieldPatch::Unchanged => None,
        FieldPatch::Set(tz) => Some(Some(tz.clone())),
        FieldPatch::Clear => Some(None),
    };
    let touches_gps = !matches!(patch.lat, FieldPatch::Unchanged)
        || !matches!(patch.lon, FieldPatch::Unchanged)
        || !matches!(patch.altitude_m, FieldPatch::Unchanged)
        || !matches!(patch.heading_deg, FieldPatch::Unchanged)
        || !matches!(patch.heading_ref, FieldPatch::Unchanged)
        || !matches!(patch.dest_lat, FieldPatch::Unchanged)
        || !matches!(patch.dest_lon, FieldPatch::Unchanged);
    let touches_exif = touches_gps
        || patch.date_shift_secs.is_some()
        || !matches!(patch.tz_offset, FieldPatch::Unchanged);

    let new_exif_bytes: Option<Vec<u8>> = if touches_exif {
        if let Some(prev) = existing_exif.as_deref() {
            Some(patch_tiff_exif_preserving_offsets(
                prev,
                touches_gps,
                new_geo.as_ref(),
                new_date.as_deref(),
                new_tz.as_ref().map(|o| o.as_deref()),
                policy.copy_taken_to_all_dates,
                ihdr_dims,
            )?)
        } else {
            Some(build_fresh_tiff_exif(
                new_geo.as_ref(),
                new_date.as_deref(),
                new_tz.and_then(|o| o).as_deref(),
                policy.copy_taken_to_all_dates,
                ihdr_dims,
            ))
        }
    } else {
        existing_exif
    };

    // Build updated iTXt XMP chunk payload
    let xmp_xml = xmp::serialize_xmp(&xmp_data, 0)?;
    let mut itxt_payload = Vec::with_capacity(PNG_XMP_KEY.len() + 4 + xmp_xml.len());
    itxt_payload.extend_from_slice(PNG_XMP_KEY);
    // compression_flag=0 (uncompressed), compression_method=0, empty language tag '\0', empty translated keyword '\0'
    itxt_payload.extend_from_slice(&[0u8, 0u8, 0u8, 0u8]);
    itxt_payload.extend_from_slice(&xmp_xml);

    // Optional backup
    if policy.create_backup {
        let mut bak = path.as_os_str().to_os_string();
        bak.push("_original");
        let bak_path = Path::new(&bak);
        if !bak_path.exists() {
            std::fs::copy(path, bak_path).map_err(|source| GrsError::Io {
                path: bak_path.display().to_string(),
                source,
            })?;
            let _ = orig_timestamps.apply_to_path(
                bak_path,
                policy.preserve_ctime,
                policy.preserve_mtime,
            );
        }
    }

    // Stream updated PNG to atomic temp file:
    // IHDR -> new eXIf -> new iTXt (XMP) -> all remaining chunks (IDAT..IEND verbatim!)
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = tempfile::NamedTempFile::new_in(parent).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;

    let bytes_written = {
        let mut out = BufWriter::with_capacity(512 * 1024, tmp.as_file());
        out.write_all(PNG_SIG).map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let mut written = PNG_SIG.len() as u64;

        let mut inserted_metadata = false;
        for span in &spans {
            if span.is_exif || span.is_xmp_itxt {
                continue;
            }

            // Copy original chunk bytes verbatim from src_file
            src_file
                .seek(SeekFrom::Start(span.file_offset))
                .map_err(|source| GrsError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
            let mut limited = (&mut src_file).take(span.total_len);
            let copied = copy_large_buffered(&mut limited, &mut out).map_err(|source| {
                GrsError::Io {
                    path: path.display().to_string(),
                    source,
                }
            })?;
            written += copied;

            // Right after IHDR (before PLTE/IDAT per PNG eXIf spec), emit eXIf and iTXt XMP
            if !inserted_metadata && &span.chunk_type == b"IHDR" {
                if let Some(exif_bytes) = &new_exif_bytes {
                    written += write_png_chunk(&mut out, b"eXIf", exif_bytes, path)?;
                }
                if !xmp_data.is_empty() {
                    written += write_png_chunk(&mut out, b"iTXt", &itxt_payload, path)?;
                }
                inserted_metadata = true;
            }
        }

        out.flush().map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
        written
    };

    drop(src_file);

    // Apply BOTH CreationTime and LastWriteTime BEFORE MoveFileExW(REPLACE_EXISTING)
    let _ = orig_timestamps.apply_to_file(
        tmp.as_file(),
        policy.preserve_ctime,
        policy.preserve_mtime,
    );

    let mut pending_tmp = Some(tmp);
    retry_on_sharing_violation(|| {
        let t = pending_tmp.take().expect("tmp present");
        match t.persist(path) {
            Ok(_) => Ok(()),
            Err(e) => {
                let err = e.error;
                pending_tmp = Some(e.file);
                Err(err)
            }
        }
    })
    .map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;

    Ok(PngWriteResult { bytes_written })
}

fn write_png_chunk<W: Write>(
    out: &mut W,
    chunk_type: &[u8; 4],
    payload: &[u8],
    path: &Path,
) -> GrsResult<u64> {
    let len = payload.len() as u32;
    let crc = png_crc32(chunk_type, payload);
    out.write_all(&len.to_be_bytes())
        .and_then(|_| out.write_all(chunk_type))
        .and_then(|_| out.write_all(payload))
        .and_then(|_| out.write_all(&crc.to_be_bytes()))
        .map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
    Ok(12 + payload.len() as u64)
}

fn crc32_table() -> &'static [u32; 256] {
    static TABLE: OnceLock<[u32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0u32; 256];
        for (i, slot) in table.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                if (c & 1) != 0 {
                    c = 0xEDB8_8320 ^ (c >> 1);
                } else {
                    c >>= 1;
                }
            }
            *slot = c;
        }
        table
    })
}

fn png_crc32(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let table = crc32_table();
    let mut c = 0xFFFF_FFFFu32;
    for &b in chunk_type.iter().chain(data.iter()) {
        c = table[((c ^ (b as u32)) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

/// Extract concatenated raw `IDAT` payloads from a PNG file (helper for pixel byte-identity tests).
pub fn extract_png_idat_bytes(path: &Path) -> GrsResult<Vec<u8>> {
    let mut file = File::open(path).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let mut sig = [0u8; 8];
    file.read_exact(&mut sig)
        .map_err(|_| GrsError::MalformedMetadata {
            path: path.display().to_string(),
            reason: "Not a valid PNG".into(),
        })?;
    if &sig != PNG_SIG {
        return Err(GrsError::MalformedMetadata {
            path: path.display().to_string(),
            reason: "Invalid PNG signature".into(),
        });
    }

    let mut idat = Vec::new();
    loop {
        let mut hdr = [0u8; 8];
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        let len = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
        let chunk_type = &hdr[4..8];
        if chunk_type == b"IDAT" {
            let start = idat.len();
            idat.resize(start + len, 0);
            file.read_exact(&mut idat[start..])
                .map_err(|source| GrsError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
            file.seek(SeekFrom::Current(4))
                .map_err(|source| GrsError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
        } else {
            file.seek(SeekFrom::Current((len + 4) as i64))
                .map_err(|source| GrsError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
        }
        if chunk_type == b"IEND" {
            break;
        }
    }
    Ok(idat)
}
