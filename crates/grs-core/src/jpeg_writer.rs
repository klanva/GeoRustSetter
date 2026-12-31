use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Duration, NaiveDateTime};

use crate::error::{GrsError, GrsResult};
use crate::iptc::{self, IptcData, PHOTOSHOP_APP13_PREFIX};
use crate::model::{FieldPatch, GeoPoint, HeadingRef, JpegWriteMode, MetadataPatch, WritePolicy};
use crate::scanner::build_record_from_jpeg_parts;
use crate::timestamps::{retry_on_sharing_violation, FileTimestamps};
use crate::xmp::{
    self, validate_patch_coords, XmpData, DEFAULT_EMBEDDED_XMP_PADDING, JPEG_XMP_PREFIX,
};

const EXIF_APP1_PREFIX: &[u8] = b"Exif\0\0";
const MAX_JPEG_SEGMENT_PAYLOAD: usize = 65533;
/// 512 KB reusable thread-local copy buffer for streaming `SOS..EOF` without 8KB syscall storms.
const COPY_BUF_SIZE: usize = 512 * 1024;

/// 12-byte magic footer appended to GeoRustSetter-extended TIFF tails so repeated saves
/// compact/reuse the GeoRustSetter tail cleanly while NEVER touching original `0..orig_tiff_len`
/// (which preserves MakerNotes and IFD1 thumbnail offsets permanently!).
///
/// Layout of tail footer (12 bytes):
/// - `[0..8]`: `b"GRSTAIL1"`
/// - `[8..12]`: `u32` (little-endian) `orig_tiff_len` (the immutable prefix length before any GRS tail)
const GRS_TIFF_TAIL_MAGIC: &[u8; 8] = b"GRSTAIL1";
const GRS_TIFF_TAIL_FOOTER_LEN: usize = 12;

thread_local! {
    static STREAM_COPY_BUF: RefCell<Vec<u8>> = RefCell::new(vec![0u8; COPY_BUF_SIZE]);
}

/// Summary returned by `write_jpeg_metadata`.
#[derive(Debug, Clone)]
pub struct JpegWriteResult {
    pub bytes_written: u64,
    pub used_in_place_xmp: bool,
}

#[derive(Debug, Clone)]
struct ParsedSegment {
    marker: u8,
    payload: Vec<u8>,
    /// File byte offset where `payload` begins (used for in-place XMP/header overwrite).
    payload_file_offset: u64,
}

struct ParsedJpegHeaders {
    segments: Vec<ParsedSegment>,
    sof_dimensions: Option<(u32, u32)>,
    /// File byte offset of the `0xFF 0xDA` (SOS) marker — everything from here to EOF
    /// is copied verbatim without touching a single pixel byte.
    sos_offset: u64,
}

/// Losslessly update EXIF GPS/DateTime, XMP APP1, and IPTC APP13 metadata in a JPEG file.
///
/// Guarantees:
/// - **Single-open hot path**: Opens the source file ONCE, parses headers ONCE, extracts EXIF/XMP/IPTC
///   directly from those segments, and streams `SOS..EOF` from the same `File` handle via a
///   `thread_local!` 512 KB copy buffer (eliminating redundant `File::open` and 8 KB `io::copy` syscalls).
/// - **Zero pixel re-encoding**: Entropy scan bytes (`SOS..EOI`) remain byte-for-byte identical.
/// - **MakerNotes & zero-bloat preservation**: Original `0..orig_tiff_len` bytes are NEVER shifted;
///   repeated saves reuse/compact the GeoRustSetter tail cleanly so EXIF APP1 never bloats toward 64 KB.
/// - **In-place fast path (`JpegWriteMode::InPlaceXmpIfFits`)**:
///   1. XMP-only change: patches XMP APP1 bytes in place without moving a single scan byte.
///   2. EXIF/IPTC+XMP change: when shrinking the existing 2048 B XMP padding absorbs the exact
///      EXIF + IPTC size delta (`new_header_len == old_sos_offset`), overwrites `0..sos_offset`
///      in place without copying 24–60 MP `SOS..EOF`!
/// - **Signed hemisphere/altitude compliance**: Southern (`lat < 0`) -> `'S'`, Western (`lon < 0`) -> `'W'`,
///   negative altitude (`alt < 0`) -> positive rational + `GPSAltitudeRef = 1`.
pub fn write_jpeg_metadata(
    path: &Path,
    patch: &MetadataPatch,
    policy: &WritePolicy,
) -> GrsResult<JpegWriteResult> {
    validate_patch_coords(patch)?;

    // Single File::open for metadata + header parse + later SOS..EOF streaming!
    let mut src_file = File::open(path).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let orig_meta = src_file.metadata().map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let file_size = orig_meta.len();
    let orig_timestamps = FileTimestamps::from_metadata(&orig_meta);
    let orig_mtime: Option<SystemTime> = orig_timestamps.modified;
    let mtime_ns = orig_mtime
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0);

    let headers = parse_jpeg_headers_from_file(&mut src_file, path)?;

    // Build current record directly from the already-parsed segments (ZERO second open/parse!)
    let exif_slice = headers
        .segments
        .iter()
        .find(|s| s.marker == 0xE1 && s.payload.starts_with(EXIF_APP1_PREFIX))
        .map(|s| s.payload.as_slice());
    let iptc_slice = headers
        .segments
        .iter()
        .find(|s| s.marker == 0xED && s.payload.starts_with(PHOTOSHOP_APP13_PREFIX))
        .map(|s| s.payload.as_slice());
    let xmp_slice = headers
        .segments
        .iter()
        .find(|s| s.marker == 0xE1 && s.payload.starts_with(JPEG_XMP_PREFIX))
        .map(|s| &s.payload[JPEG_XMP_PREFIX.len()..]);

    let current_record = build_record_from_jpeg_parts(
        path,
        file_size,
        mtime_ns,
        exif_slice,
        iptc_slice,
        xmp_slice,
        headers.sof_dimensions,
    );

    // Build updated XMP state starting from current embedded XMP (preserving unknown namespaces/elements!)
    let mut xmp_data = xmp_slice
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

    let needs_exif_update = patch_touches_exif(patch);
    let needs_iptc_update = policy.write_dual_iptc_xmp && patch_touches_iptc(patch);

    // Fast path 1: JpegWriteMode::InPlaceXmpIfFits (XMP-only change fits inside existing XMP APP1)
    if policy.jpeg_mode == JpegWriteMode::InPlaceXmpIfFits
        && !needs_exif_update
        && !needs_iptc_update
        && !policy.create_backup
    {
        if let Some(xmp_seg) = headers
            .segments
            .iter()
            .find(|s| s.marker == 0xE1 && s.payload.starts_with(JPEG_XMP_PREFIX))
        {
            let existing_xmp_len = xmp_seg.payload.len() - JPEG_XMP_PREFIX.len();
            if let Some(exact_xmp) = xmp::serialize_xmp_exact_len(&xmp_data, existing_xmp_len)? {
                drop(src_file);
                let mut file = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(path)
                    .map_err(|source| GrsError::Io {
                        path: path.display().to_string(),
                        source,
                    })?;
                let write_off = xmp_seg.payload_file_offset + JPEG_XMP_PREFIX.len() as u64;
                file.seek(SeekFrom::Start(write_off))
                    .map_err(|source| GrsError::Io {
                        path: path.display().to_string(),
                        source,
                    })?;
                file.write_all(&exact_xmp).map_err(|source| GrsError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
                file.flush().map_err(|source| GrsError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
                let _ = orig_timestamps.apply_to_file(
                    &file,
                    policy.preserve_ctime,
                    policy.preserve_mtime,
                );
                return Ok(JpegWriteResult {
                    bytes_written: exact_xmp.len() as u64,
                    used_in_place_xmp: true,
                });
            }
        }
    }

    // Build updated header segments
    let mut segments = headers.segments;
    let dims = current_record.camera.width.zip(current_record.camera.height);

    // 1. Update EXIF APP1 surgically (preserving MakerNotes and compacting GRS tail -> ZERO bloat!)
    if needs_exif_update {
        let new_geo = xmp_data.to_geo_point();
        let new_date =
            compute_new_exif_datetime(current_record.taken_at.as_deref(), patch.date_shift_secs);
        let new_tz = match &patch.tz_offset {
            FieldPatch::Unchanged => None,
            FieldPatch::Set(tz) => Some(Some(tz.clone())),
            FieldPatch::Clear => Some(None),
        };

        let existing_exif_idx = segments
            .iter()
            .position(|s| s.marker == 0xE1 && s.payload.starts_with(EXIF_APP1_PREFIX));

        let updated_tiff = if let Some(idx) = existing_exif_idx {
            let existing_tiff = &segments[idx].payload[EXIF_APP1_PREFIX.len()..];
            patch_tiff_exif_preserving_offsets(
                existing_tiff,
                patch_touches_gps(patch),
                new_geo.as_ref(),
                new_date.as_deref(),
                new_tz.as_ref().map(|o| o.as_deref()),
                policy.copy_taken_to_all_dates,
                dims,
            )?
        } else {
            build_fresh_tiff_exif(
                new_geo.as_ref(),
                new_date.as_deref(),
                new_tz.and_then(|o| o).as_deref(),
                policy.copy_taken_to_all_dates,
                dims,
            )
        };

        let mut new_exif_payload = Vec::with_capacity(EXIF_APP1_PREFIX.len() + updated_tiff.len());
        new_exif_payload.extend_from_slice(EXIF_APP1_PREFIX);
        new_exif_payload.extend_from_slice(&updated_tiff);

        if new_exif_payload.len() > MAX_JPEG_SEGMENT_PAYLOAD {
            return Err(GrsError::MalformedMetadata {
                path: path.display().to_string(),
                reason: format!(
                    "Patched EXIF segment exceeds 64KB JPEG APP1 limit ({} bytes)",
                    new_exif_payload.len()
                ),
            });
        }

        if let Some(idx) = existing_exif_idx {
            segments[idx].payload = new_exif_payload;
        } else {
            let insert_pos = first_non_app0_index(&segments);
            segments.insert(
                insert_pos,
                ParsedSegment {
                    marker: 0xE1,
                    payload: new_exif_payload,
                    payload_file_offset: 0,
                },
            );
        }
    }

    // 2. Update/insert IPTC APP13 segment when dual IPTC+XMP write is enabled
    if policy.write_dual_iptc_xmp {
        let iptc_data = IptcData::from_location_and_editorial(
            &xmp_data.location,
            &xmp_data.editorial,
            policy.iptc_utf8,
        );
        let existing_idx = segments
            .iter()
            .position(|s| s.marker == 0xED && s.payload.starts_with(PHOTOSHOP_APP13_PREFIX));

        if !iptc_data.is_empty() || existing_idx.is_some() {
            let existing_slice = existing_idx.map(|i| segments[i].payload.as_slice());
            let app13_payload =
                iptc::build_app13_payload(&iptc_data, existing_slice, policy.iptc_utf8);
            if app13_payload.len() <= MAX_JPEG_SEGMENT_PAYLOAD {
                if let Some(idx) = existing_idx {
                    if app13_payload.len() == PHOTOSHOP_APP13_PREFIX.len() {
                        segments.remove(idx);
                    } else {
                        segments[idx].payload = app13_payload;
                    }
                } else if app13_payload.len() > PHOTOSHOP_APP13_PREFIX.len() {
                    let insert_pos = after_exif_and_xmp_index(&segments);
                    segments.insert(
                        insert_pos,
                        ParsedSegment {
                            marker: 0xED,
                            payload: app13_payload,
                            payload_file_offset: 0,
                        },
                    );
                }
            }
        }
    }

    // Fast path 2: JpegWriteMode::InPlaceXmpIfFits with EXIF/IPTC changes!
    // If absorbing the EXIF+IPTC byte delta into XMP's padding makes total header length
    // EQUAL to `headers.sos_offset`, overwrite `0..sos_offset` directly in place with ZERO
    // multi-megabyte `SOS..EOF` scan copy!
    if policy.jpeg_mode == JpegWriteMode::InPlaceXmpIfFits && !policy.create_backup {
        let xmp_idx_opt = segments
            .iter()
            .position(|s| s.marker == 0xE1 && s.payload.starts_with(JPEG_XMP_PREFIX));

        // Total bytes of SOI (2) + all non-XMP segments
        let non_xmp_bytes: usize = 2 + segments
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != xmp_idx_opt)
            .map(|(_, s)| 4 + s.payload.len())
            .sum::<usize>();

        // Required XMP APP1 payload length so that `non_xmp_bytes + 4 + xmp_payload_len == sos_offset`
        let target_sos = headers.sos_offset as usize;
        if target_sos > non_xmp_bytes + 4 + JPEG_XMP_PREFIX.len() {
            let target_xmp_payload_len = target_sos - non_xmp_bytes - 4;
            if target_xmp_payload_len <= MAX_JPEG_SEGMENT_PAYLOAD {
                let target_xmp_body_len = target_xmp_payload_len - JPEG_XMP_PREFIX.len();
                if let Some(exact_xmp) =
                    xmp::serialize_xmp_exact_len(&xmp_data, target_xmp_body_len)?
                {
                    let mut xmp_payload =
                        Vec::with_capacity(JPEG_XMP_PREFIX.len() + exact_xmp.len());
                    xmp_payload.extend_from_slice(JPEG_XMP_PREFIX);
                    xmp_payload.extend_from_slice(&exact_xmp);

                    if let Some(idx) = xmp_idx_opt {
                        segments[idx].payload = xmp_payload;
                    } else {
                        let insert_pos = after_exif_or_app0_index(&segments);
                        segments.insert(
                            insert_pos,
                            ParsedSegment {
                                marker: 0xE1,
                                payload: xmp_payload,
                                payload_file_offset: 0,
                            },
                        );
                    }

                    let mut header_buf = Vec::with_capacity(target_sos);
                    header_buf.extend_from_slice(&[0xFF, 0xD8]);
                    for seg in &segments {
                        let seg_len = (seg.payload.len() + 2) as u16;
                        header_buf.extend_from_slice(&[0xFF, seg.marker]);
                        header_buf.extend_from_slice(&seg_len.to_be_bytes());
                        header_buf.extend_from_slice(&seg.payload);
                    }
                    debug_assert_eq!(header_buf.len(), target_sos);
                    if header_buf.len() == target_sos {
                        drop(src_file);
                        let mut file = OpenOptions::new()
                            .read(true)
                            .write(true)
                            .open(path)
                            .map_err(|source| GrsError::Io {
                                path: path.display().to_string(),
                                source,
                            })?;
                        file.seek(SeekFrom::Start(0))
                            .map_err(|source| GrsError::Io {
                                path: path.display().to_string(),
                                source,
                            })?;
                        file.write_all(&header_buf).map_err(|source| GrsError::Io {
                            path: path.display().to_string(),
                            source,
                        })?;
                        file.flush().map_err(|source| GrsError::Io {
                            path: path.display().to_string(),
                            source,
                        })?;
                        let _ = orig_timestamps.apply_to_file(
                            &file,
                            policy.preserve_ctime,
                            policy.preserve_mtime,
                        );
                        return Ok(JpegWriteResult {
                            bytes_written: header_buf.len() as u64,
                            used_in_place_xmp: true,
                        });
                    }
                }
            }
        }
    }

    // 3. Standard atomic splice path: update/insert XMP APP1 with 2048-byte padding
    let xmp_packet = xmp::serialize_xmp(&xmp_data, DEFAULT_EMBEDDED_XMP_PADDING)?;
    let mut xmp_payload = Vec::with_capacity(JPEG_XMP_PREFIX.len() + xmp_packet.len());
    xmp_payload.extend_from_slice(JPEG_XMP_PREFIX);
    xmp_payload.extend_from_slice(&xmp_packet);
    if xmp_payload.len() > MAX_JPEG_SEGMENT_PAYLOAD {
        let compact = xmp::serialize_xmp(&xmp_data, 0)?;
        xmp_payload.clear();
        xmp_payload.extend_from_slice(JPEG_XMP_PREFIX);
        xmp_payload.extend_from_slice(&compact);
    }
    if xmp_payload.len() <= MAX_JPEG_SEGMENT_PAYLOAD {
        if let Some(seg) = segments
            .iter_mut()
            .find(|s| s.marker == 0xE1 && s.payload.starts_with(JPEG_XMP_PREFIX))
        {
            seg.payload = xmp_payload;
        } else {
            let insert_pos = after_exif_or_app0_index(&segments);
            segments.insert(
                insert_pos,
                ParsedSegment {
                    marker: 0xE1,
                    payload: xmp_payload,
                    payload_file_offset: 0,
                },
            );
        }
    }

    // 4. Optional backup before replacement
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

    // 5. Write SOI + updated header segments + verbatim SOS..EOF into atomic temp file
    //    reusing the SAME `src_file` handle + thread-local 512 KB streaming buffer!
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = tempfile::NamedTempFile::new_in(parent).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;

    let bytes_written = {
        let mut out = BufWriter::with_capacity(COPY_BUF_SIZE, tmp.as_file());
        out.write_all(&[0xFF, 0xD8]).map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let mut written = 2u64;

        for seg in &segments {
            let seg_len = (seg.payload.len() + 2) as u16;
            out.write_all(&[0xFF, seg.marker])
                .map_err(|source| GrsError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
            out.write_all(&seg_len.to_be_bytes())
                .map_err(|source| GrsError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
            out.write_all(&seg.payload).map_err(|source| GrsError::Io {
                path: path.display().to_string(),
                source,
            })?;
            written += 4 + seg.payload.len() as u64;
        }

        // Reuse already-open `src_file`, seek directly to SOS, stream in 512 KB chunks
        src_file
            .seek(SeekFrom::Start(headers.sos_offset))
            .map_err(|source| GrsError::Io {
                path: path.display().to_string(),
                source,
            })?;
        let copied = copy_large_buffered(&mut src_file, &mut out).map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
        out.flush().map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
        written + copied
    };

    // Close source file handle BEFORE atomic replace (critical on Windows NTFS!)
    drop(src_file);

    // Apply BOTH CreationTime and LastWriteTime BEFORE MoveFileExW(REPLACE_EXISTING)
    // so Windows NTFS preserves the original creation timestamp!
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

    Ok(JpegWriteResult {
        bytes_written,
        used_in_place_xmp: false,
    })
}

pub(crate) fn copy_large_buffered<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
) -> std::io::Result<u64> {
    STREAM_COPY_BUF.with(|cell| {
        let mut buf = cell.borrow_mut();
        let mut total = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            writer.write_all(&buf[..n])?;
            total += n as u64;
        }
        Ok(total)
    })
}

fn patch_touches_gps(patch: &MetadataPatch) -> bool {
    !matches!(patch.lat, FieldPatch::Unchanged)
        || !matches!(patch.lon, FieldPatch::Unchanged)
        || !matches!(patch.altitude_m, FieldPatch::Unchanged)
        || !matches!(patch.heading_deg, FieldPatch::Unchanged)
        || !matches!(patch.heading_ref, FieldPatch::Unchanged)
        || !matches!(patch.dest_lat, FieldPatch::Unchanged)
        || !matches!(patch.dest_lon, FieldPatch::Unchanged)
}

fn patch_touches_exif(patch: &MetadataPatch) -> bool {
    patch_touches_gps(patch)
        || patch.date_shift_secs.is_some()
        || !matches!(patch.tz_offset, FieldPatch::Unchanged)
}

fn patch_touches_iptc(patch: &MetadataPatch) -> bool {
    !matches!(patch.sublocation, FieldPatch::Unchanged)
        || !matches!(patch.city, FieldPatch::Unchanged)
        || !matches!(patch.state, FieldPatch::Unchanged)
        || !matches!(patch.country, FieldPatch::Unchanged)
        || !matches!(patch.country_code, FieldPatch::Unchanged)
        || !matches!(patch.caption, FieldPatch::Unchanged)
        || !matches!(patch.title, FieldPatch::Unchanged)
        || patch.keywords_replace.is_some()
        || !patch.keywords_add.is_empty()
        || !patch.keywords_remove.is_empty()
}

fn parse_jpeg_headers_from_file(file: &mut File, path: &Path) -> GrsResult<ParsedJpegHeaders> {
    file.seek(SeekFrom::Start(0))
        .map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);

    let mut soi = [0u8; 2];
    reader
        .read_exact(&mut soi)
        .map_err(|_| GrsError::MalformedMetadata {
            path: path.display().to_string(),
            reason: "File too small to be a JPEG".into(),
        })?;
    if soi != [0xFF, 0xD8] {
        return Err(GrsError::MalformedMetadata {
            path: path.display().to_string(),
            reason: "Missing JPEG SOI (0xFFD8) header".into(),
        });
    }

    let mut segments = Vec::with_capacity(16);
    let mut sof_dimensions = None;

    loop {
        let marker_start = reader.stream_position().map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let mut b = [0u8; 1];
        reader
            .read_exact(&mut b)
            .map_err(|_| GrsError::MalformedMetadata {
                path: path.display().to_string(),
                reason: "Unexpected EOF before SOS marker".into(),
            })?;
        if b[0] != 0xFF {
            return Err(GrsError::MalformedMetadata {
                path: path.display().to_string(),
                reason: format!("Expected 0xFF marker prefix at offset {marker_start}"),
            });
        }
        let marker = loop {
            reader
                .read_exact(&mut b)
                .map_err(|_| GrsError::MalformedMetadata {
                    path: path.display().to_string(),
                    reason: "Unexpected EOF reading JPEG marker".into(),
                })?;
            if b[0] != 0xFF {
                break b[0];
            }
        };

        if marker == 0xDA || marker == 0xD9 {
            return Ok(ParsedJpegHeaders {
                segments,
                sof_dimensions,
                sos_offset: marker_start,
            });
        }

        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }

        let mut len_buf = [0u8; 2];
        reader
            .read_exact(&mut len_buf)
            .map_err(|_| GrsError::MalformedMetadata {
                path: path.display().to_string(),
                reason: "Unexpected EOF reading JPEG segment length".into(),
            })?;
        let seg_len = u16::from_be_bytes(len_buf) as usize;
        if seg_len < 2 {
            return Err(GrsError::MalformedMetadata {
                path: path.display().to_string(),
                reason: format!("Invalid JPEG segment length {seg_len}"),
            });
        }
        let payload_len = seg_len - 2;
        let payload_file_offset = reader.stream_position().map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let mut payload = vec![0u8; payload_len];
        reader
            .read_exact(&mut payload)
            .map_err(|_| GrsError::MalformedMetadata {
                path: path.display().to_string(),
                reason: "Truncated JPEG header segment payload".into(),
            })?;

        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof && sof_dimensions.is_none() && payload.len() >= 5 {
            let h = u16::from_be_bytes([payload[1], payload[2]]) as u32;
            let w = u16::from_be_bytes([payload[3], payload[4]]) as u32;
            if w > 0 && h > 0 {
                sof_dimensions = Some((w, h));
            }
        }

        segments.push(ParsedSegment {
            marker,
            payload,
            payload_file_offset,
        });
    }
}

fn first_non_app0_index(segments: &[ParsedSegment]) -> usize {
    segments
        .iter()
        .position(|s| s.marker != 0xE0)
        .unwrap_or(segments.len())
}

fn after_exif_or_app0_index(segments: &[ParsedSegment]) -> usize {
    if let Some(pos) = segments
        .iter()
        .position(|s| s.marker == 0xE1 && s.payload.starts_with(EXIF_APP1_PREFIX))
    {
        pos + 1
    } else {
        first_non_app0_index(segments)
    }
}

fn after_exif_and_xmp_index(segments: &[ParsedSegment]) -> usize {
    if let Some(pos) = segments.iter().rposition(|s| s.marker == 0xE1) {
        pos + 1
    } else {
        first_non_app0_index(segments)
    }
}

pub(crate) fn compute_new_exif_datetime(
    current_taken_at: Option<&str>,
    date_shift_secs: Option<i64>,
) -> Option<String> {
    let shift = date_shift_secs?;
    let raw = current_taken_at?.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        let shifted = dt + Duration::seconds(shift);
        return Some(shifted.format("%Y:%m:%d %H:%M:%S").to_string());
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(raw, "%Y:%m:%d %H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S"))
    {
        let shifted = naive + Duration::seconds(shift);
        return Some(shifted.format("%Y:%m:%d %H:%M:%S").to_string());
    }
    None
}

// ============================================================================
// Surgical Zero-Bloat TIFF / EXIF Patcher (Zero-Shift MakerNotes Preservation)
// ============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum TiffEndian {
    Little,
    Big,
}

impl TiffEndian {
    fn read_u16(self, b: &[u8]) -> u16 {
        match self {
            Self::Little => u16::from_le_bytes([b[0], b[1]]),
            Self::Big => u16::from_be_bytes([b[0], b[1]]),
        }
    }
    fn read_u32(self, b: &[u8]) -> u32 {
        match self {
            Self::Little => u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            Self::Big => u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
        }
    }
    fn write_u16(self, v: u16) -> [u8; 2] {
        match self {
            Self::Little => v.to_le_bytes(),
            Self::Big => v.to_be_bytes(),
        }
    }
    fn write_u32(self, v: u32) -> [u8; 4] {
        match self {
            Self::Little => v.to_le_bytes(),
            Self::Big => v.to_be_bytes(),
        }
    }
}

#[derive(Clone)]
struct RawIfdEntry {
    tag: u16,
    typ: u16,
    count: u32,
    val_or_off: [u8; 4],
}

impl RawIfdEntry {
    fn inline_short(tag: u16, v: u16, e: TiffEndian) -> Self {
        let b = e.write_u16(v);
        Self {
            tag,
            typ: 3,
            count: 1,
            val_or_off: [b[0], b[1], 0, 0],
        }
    }

    fn inline_long(tag: u16, v: u32, e: TiffEndian) -> Self {
        Self {
            tag,
            typ: 4,
            count: 1,
            val_or_off: e.write_u32(v),
        }
    }

    fn inline_byte(tag: u16, v: u8) -> Self {
        Self {
            tag,
            typ: 1,
            count: 1,
            val_or_off: [v, 0, 0, 0],
        }
    }

    fn inline_bytes4(tag: u16, bytes: [u8; 4]) -> Self {
        Self {
            tag,
            typ: 1,
            count: 4,
            val_or_off: bytes,
        }
    }

    fn inline_ascii2(tag: u16, ch: u8) -> Self {
        Self {
            tag,
            typ: 2,
            count: 2,
            val_or_off: [ch, 0, 0, 0],
        }
    }

    fn write_to(&self, out: &mut Vec<u8>, e: TiffEndian) {
        out.extend_from_slice(&e.write_u16(self.tag));
        out.extend_from_slice(&e.write_u16(self.typ));
        out.extend_from_slice(&e.write_u32(self.count));
        out.extend_from_slice(&self.val_or_off);
    }
}

fn tiff_type_size(typ: u16) -> usize {
    match typ {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 => 4,
        5 | 10 | 12 => 8,
        _ => 1,
    }
}

fn parse_ifd(buf: &[u8], offset: usize, e: TiffEndian) -> Option<(Vec<RawIfdEntry>, u32)> {
    if offset + 2 > buf.len() {
        return None;
    }
    let count = e.read_u16(&buf[offset..offset + 2]) as usize;
    let table_end = offset + 2 + count * 12;
    if table_end + 4 > buf.len() {
        return None;
    }
    let mut entries = Vec::with_capacity(count);
    for i in 0..count {
        let p = offset + 2 + i * 12;
        entries.push(RawIfdEntry {
            tag: e.read_u16(&buf[p..p + 2]),
            typ: e.read_u16(&buf[p + 2..p + 4]),
            count: e.read_u32(&buf[p + 4..p + 8]),
            val_or_off: [buf[p + 8], buf[p + 9], buf[p + 10], buf[p + 11]],
        });
    }
    let next_ifd = e.read_u32(&buf[table_end..table_end + 4]);
    Some((entries, next_ifd))
}

/// Detect whether `existing_tiff` ends with a GeoRustSetter tail footer, returning the immutable
/// original prefix length (`orig_len`). Everything in `0..orig_len` is untouched camera data
/// (MakerNotes, IFD1 thumbnail, etc.); everything in `orig_len..` is compacted on every rewrite!
fn detect_grs_tail_boundary(tiff: &[u8]) -> Option<usize> {
    if tiff.len() < GRS_TIFF_TAIL_FOOTER_LEN + 8 {
        return None;
    }
    let footer_start = tiff.len() - GRS_TIFF_TAIL_FOOTER_LEN;
    if &tiff[footer_start..footer_start + 8] != GRS_TIFF_TAIL_MAGIC {
        return None;
    }
    let orig_len = u32::from_le_bytes([
        tiff[footer_start + 8],
        tiff[footer_start + 9],
        tiff[footer_start + 10],
        tiff[footer_start + 11],
    ]) as usize;
    if orig_len >= 8 && orig_len <= footer_start {
        Some(orig_len)
    } else {
        None
    }
}

/// Relocate any out-of-line value payloads whose offset lies in `>= tail_boundary` into the
/// compacted `buf` before truncating away stale tail blocks!
fn preserve_tail_entry_values(
    entries: &mut [RawIfdEntry],
    source_tiff: &[u8],
    tail_boundary: usize,
    dest_buf: &mut Vec<u8>,
    e: TiffEndian,
    skip_tags: &[u16],
) {
    for ent in entries.iter_mut() {
        if skip_tags.contains(&ent.tag) {
            continue;
        }
        let byte_len = (ent.count as usize).saturating_mul(tiff_type_size(ent.typ));
        if byte_len <= 4 {
            continue;
        }
        let off = e.read_u32(&ent.val_or_off) as usize;
        if off >= tail_boundary && off + byte_len <= source_tiff.len() {
            align2(dest_buf);
            let new_off = dest_buf.len() as u32;
            dest_buf.extend_from_slice(&source_tiff[off..off + byte_len]);
            align2(dest_buf);
            ent.val_or_off = e.write_u32(new_off);
        }
    }
}

fn align2(buf: &mut Vec<u8>) {
    if buf.len() % 2 == 1 {
        buf.push(0);
    }
}

fn append_ascii_tag(buf: &mut Vec<u8>, tag: u16, text: &str, e: TiffEndian) -> RawIfdEntry {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    let count = bytes.len() as u32;
    if bytes.len() <= 4 {
        let mut inline = [0u8; 4];
        inline[..bytes.len()].copy_from_slice(&bytes);
        RawIfdEntry {
            tag,
            typ: 2,
            count,
            val_or_off: inline,
        }
    } else {
        align2(buf);
        let off = buf.len() as u32;
        buf.extend_from_slice(&bytes);
        align2(buf);
        RawIfdEntry {
            tag,
            typ: 2,
            count,
            val_or_off: e.write_u32(off),
        }
    }
}

fn upsert_ifd_entry(entries: &mut Vec<RawIfdEntry>, new_entry: RawIfdEntry) {
    if let Some(existing) = entries.iter_mut().find(|e| e.tag == new_entry.tag) {
        *existing = new_entry;
    } else {
        entries.push(new_entry);
    }
    entries.sort_by_key(|e| e.tag);
}

fn remove_ifd_entry(entries: &mut Vec<RawIfdEntry>, tag: u16) {
    entries.retain(|e| e.tag != tag);
}

fn append_ifd_table(
    buf: &mut Vec<u8>,
    entries: &mut [RawIfdEntry],
    next_ifd_offset: u32,
    e: TiffEndian,
) -> u32 {
    entries.sort_by_key(|ent| ent.tag);
    align2(buf);
    let start = buf.len() as u32;
    buf.extend_from_slice(&e.write_u16(entries.len() as u16));
    for ent in entries.iter() {
        ent.write_to(buf, e);
    }
    buf.extend_from_slice(&e.write_u32(next_ifd_offset));
    start
}

/// Convert absolute decimal degrees to unsigned EXIF DMS rationals `[(deg,1), (min,1), (sec*10000,10000)]`.
fn decimal_to_dms_rationals(decimal_deg: f64) -> [(u32, u32); 3] {
    let abs = decimal_deg.abs();
    let mut deg = abs.floor() as u32;
    let rem_min = (abs - deg as f64) * 60.0;
    let mut min = rem_min.floor() as u32;
    let sec = (rem_min - min as f64) * 60.0;
    let mut sec_10k = (sec * 10_000.0).round() as u32;
    if sec_10k >= 600_000 {
        sec_10k -= 600_000;
        min += 1;
    }
    if min >= 60 {
        min -= 60;
        deg += 1;
    }
    [(deg, 1), (min, 1), (sec_10k, 10_000)]
}

fn append_rationals(buf: &mut Vec<u8>, rats: &[(u32, u32)], e: TiffEndian) -> u32 {
    align2(buf);
    let off = buf.len() as u32;
    for &(n, d) in rats {
        buf.extend_from_slice(&e.write_u32(n));
        buf.extend_from_slice(&e.write_u32(d));
    }
    off
}

/// Append a complete, spec-compliant GPS sub-IFD (sorted ascending by tag ID) to the end of `buf`,
/// returning its TIFF byte offset.
fn append_gps_ifd(buf: &mut Vec<u8>, geo: &GeoPoint, e: TiffEndian) -> u32 {
    let mut entries: Vec<RawIfdEntry> = Vec::with_capacity(14);

    // 0x0000 GPSVersionID = 2.3.0.0
    entries.push(RawIfdEntry::inline_bytes4(0x0000, [2, 3, 0, 0]));

    // 0x0001 GPSLatitudeRef ('N' / 'S') + 0x0002 GPSLatitude (3x RATIONAL, unsigned)
    let lat_ref = if geo.lat < 0.0 { b'S' } else { b'N' };
    entries.push(RawIfdEntry::inline_ascii2(0x0001, lat_ref));
    let lat_dms = decimal_to_dms_rationals(geo.lat);
    let lat_off = append_rationals(buf, &lat_dms, e);
    entries.push(RawIfdEntry {
        tag: 0x0002,
        typ: 5,
        count: 3,
        val_or_off: e.write_u32(lat_off),
    });

    // 0x0003 GPSLongitudeRef ('E' / 'W') + 0x0004 GPSLongitude (3x RATIONAL, unsigned)
    let lon_ref = if geo.lon < 0.0 { b'W' } else { b'E' };
    entries.push(RawIfdEntry::inline_ascii2(0x0003, lon_ref));
    let lon_dms = decimal_to_dms_rationals(geo.lon);
    let lon_off = append_rationals(buf, &lon_dms, e);
    entries.push(RawIfdEntry {
        tag: 0x0004,
        typ: 5,
        count: 3,
        val_or_off: e.write_u32(lon_off),
    });

    // 0x0005 GPSAltitudeRef (0=above, 1=below) + 0x0006 GPSAltitude (positive RATIONAL)
    if let Some(alt) = geo.altitude_m {
        if alt.is_finite() {
            let alt_ref = if alt < 0.0 { 1u8 } else { 0u8 };
            entries.push(RawIfdEntry::inline_byte(0x0005, alt_ref));
            let alt_mm = (alt.abs() * 1000.0).round().min(u32::MAX as f64) as u32;
            let alt_off = append_rationals(buf, &[(alt_mm, 1000)], e);
            entries.push(RawIfdEntry {
                tag: 0x0006,
                typ: 5,
                count: 1,
                val_or_off: e.write_u32(alt_off),
            });
        }
    }

    // 0x0007 GPSTimeStamp & 0x001D GPSDateStamp
    if let Some(ts) = &geo.gps_timestamp_utc {
        if let Ok(dt) = DateTime::parse_from_rfc3339(ts) {
            let utc = dt.to_utc();
            let h = chrono::Timelike::hour(&utc);
            let m = chrono::Timelike::minute(&utc);
            let s = chrono::Timelike::second(&utc);
            let t_off = append_rationals(buf, &[(h, 1), (m, 1), (s, 1)], e);
            entries.push(RawIfdEntry {
                tag: 0x0007,
                typ: 5,
                count: 3,
                val_or_off: e.write_u32(t_off),
            });
            let date_str = utc.format("%Y:%m:%d").to_string();
            entries.push(append_ascii_tag(buf, 0x001D, &date_str, e));
        }
    }

    // 0x0010 GPSImgDirectionRef ('T'/'M') + 0x0011 GPSImgDirection (RATIONAL)
    if let Some(dir) = geo.heading_deg {
        if dir.is_finite() {
            let norm = dir.rem_euclid(360.0);
            let ref_byte = match geo.heading_ref.unwrap_or(HeadingRef::TrueNorth) {
                HeadingRef::TrueNorth => b'T',
                HeadingRef::MagneticNorth => b'M',
            };
            entries.push(RawIfdEntry::inline_ascii2(0x0010, ref_byte));
            let dir_c = (norm * 100.0).round() as u32;
            let dir_off = append_rationals(buf, &[(dir_c, 100)], e);
            entries.push(RawIfdEntry {
                tag: 0x0011,
                typ: 5,
                count: 1,
                val_or_off: e.write_u32(dir_off),
            });
        }
    }

    // 0x0013..0x0016 GPSDestLatitude / GPSDestLongitude
    if let (Some(dlat), Some(dlon)) = (geo.dest_lat, geo.dest_lon) {
        if dlat.is_finite() && dlon.is_finite() {
            let dlat_ref = if dlat < 0.0 { b'S' } else { b'N' };
            entries.push(RawIfdEntry::inline_ascii2(0x0013, dlat_ref));
            let dlat_off = append_rationals(buf, &decimal_to_dms_rationals(dlat), e);
            entries.push(RawIfdEntry {
                tag: 0x0014,
                typ: 5,
                count: 3,
                val_or_off: e.write_u32(dlat_off),
            });

            let dlon_ref = if dlon < 0.0 { b'W' } else { b'E' };
            entries.push(RawIfdEntry::inline_ascii2(0x0015, dlon_ref));
            let dlon_off = append_rationals(buf, &decimal_to_dms_rationals(dlon), e);
            entries.push(RawIfdEntry {
                tag: 0x0016,
                typ: 5,
                count: 3,
                val_or_off: e.write_u32(dlon_off),
            });
        }
    }

    append_ifd_table(buf, &mut entries, 0, e)
}

/// Surgically patch an existing TIFF/EXIF payload WITHOUT moving ANY original byte in `0..orig_len`
/// AND compacting any prior GeoRustSetter tail so repeated saves NEVER bloat toward 64 KB!
pub(crate) fn patch_tiff_exif_preserving_offsets(
    existing_tiff: &[u8],
    update_gps: bool,
    new_geo: Option<&GeoPoint>,
    new_date: Option<&str>,
    new_tz: Option<Option<&str>>,
    copy_taken_to_all_dates: bool,
    dimensions: Option<(u32, u32)>,
) -> GrsResult<Vec<u8>> {
    if existing_tiff.len() < 8 {
        return Ok(build_fresh_tiff_exif(
            new_geo,
            new_date,
            new_tz.flatten(),
            copy_taken_to_all_dates,
            dimensions,
        ));
    }

    let endian = match &existing_tiff[0..2] {
        b"II" => TiffEndian::Little,
        b"MM" => TiffEndian::Big,
        _ => {
            return Ok(build_fresh_tiff_exif(
                new_geo,
                new_date,
                new_tz.flatten(),
                copy_taken_to_all_dates,
                dimensions,
            ));
        }
    };

    if endian.read_u16(&existing_tiff[2..4]) != 0x002A {
        return Ok(build_fresh_tiff_exif(
            new_geo,
            new_date,
            new_tz.flatten(),
            copy_taken_to_all_dates,
            dimensions,
        ));
    }

    let ifd0_offset = endian.read_u32(&existing_tiff[4..8]) as usize;
    let Some((mut ifd0_entries, ifd0_next)) = parse_ifd(existing_tiff, ifd0_offset, endian) else {
        return Ok(build_fresh_tiff_exif(
            new_geo,
            new_date,
            new_tz.flatten(),
            copy_taken_to_all_dates,
            dimensions,
        ));
    };

    // Compact any previous GeoRustSetter tail while preserving `0..orig_prefix_len` verbatim!
    let prev_tail_boundary = detect_grs_tail_boundary(existing_tiff);
    let orig_prefix_len = prev_tail_boundary.unwrap_or(existing_tiff.len());
    let mut buf = existing_tiff[..orig_prefix_len].to_vec();

    let mut ifd0_in_tail = ifd0_offset >= orig_prefix_len;

    // Preserve any previous tail-resident IFD0/ExifIFD/GPSIFD entries when compacting a prior tail
    if let Some(tail_bound) = prev_tail_boundary {
        preserve_tail_entry_values(
            &mut ifd0_entries,
            existing_tiff,
            tail_bound,
            &mut buf,
            endian,
            &[0x8769, 0x8825],
        );
    }

    // Relocate existing ExifIFD if it was in the compacted tail OR needs date/tz modifications
    let orig_exif_off = ifd0_entries
        .iter()
        .find(|e| e.tag == 0x8769)
        .map(|e| endian.read_u32(&e.val_or_off) as usize);
    let exif_was_in_tail = orig_exif_off.is_some_and(|off| off >= orig_prefix_len);

    // Relocate existing GPS IFD if it was in the compacted tail and we are NOT replacing GPS
    if !update_gps {
        if let Some(gps_ent) = ifd0_entries.iter().find(|e| e.tag == 0x8825) {
            let old_gps_off = endian.read_u32(&gps_ent.val_or_off) as usize;
            if let Some(tail_bound) = prev_tail_boundary {
                if old_gps_off >= tail_bound {
                    if let Some((mut gps_entries, gps_next)) =
                        parse_ifd(existing_tiff, old_gps_off, endian)
                    {
                        preserve_tail_entry_values(
                            &mut gps_entries,
                            existing_tiff,
                            tail_bound,
                            &mut buf,
                            endian,
                            &[],
                        );
                        let new_gps_off =
                            append_ifd_table(&mut buf, &mut gps_entries, gps_next, endian);
                        if !ifd0_in_tail {
                            if let Some(slot) =
                                find_entry_slot_offset(&buf, ifd0_offset, 0x8825, endian)
                            {
                                buf[slot + 8..slot + 12]
                                    .copy_from_slice(&endian.write_u32(new_gps_off));
                            }
                        }
                        upsert_ifd_entry(
                            &mut ifd0_entries,
                            RawIfdEntry::inline_long(0x8825, new_gps_off, endian),
                        );
                    }
                }
            }
        }
    }

    // A) Patch DateTime / TimeZone tags (or re-emit ExifIFD if it lived in the compacted tail)
    if new_date.is_some() || new_tz.is_some() || exif_was_in_tail {
        if let Some(dt_str) = new_date {
            if copy_taken_to_all_dates
                && !overwrite_ascii20_in_place(&mut buf, &ifd0_entries, 0x0132, dt_str, endian)
            {
                let ent = append_ascii_tag(&mut buf, 0x0132, dt_str, endian);
                upsert_ifd_entry(&mut ifd0_entries, ent);
                ifd0_in_tail = true;
            }
        }

        let (mut exif_entries, exif_next) = orig_exif_off
            .and_then(|off| parse_ifd(existing_tiff, off, endian))
            .unwrap_or_else(|| (Vec::new(), 0));

        if let Some(tail_bound) = prev_tail_boundary {
            preserve_tail_entry_values(
                &mut exif_entries,
                existing_tiff,
                tail_bound,
                &mut buf,
                endian,
                &[],
            );
        }

        let mut exif_table_changed = orig_exif_off.is_none() || exif_was_in_tail;

        if let Some(dt_str) = new_date {
            if !overwrite_ascii20_in_place(&mut buf, &exif_entries, 0x9003, dt_str, endian) {
                let ent = append_ascii_tag(&mut buf, 0x9003, dt_str, endian);
                upsert_ifd_entry(&mut exif_entries, ent);
                exif_table_changed = true;
            }
            if copy_taken_to_all_dates
                && !overwrite_ascii20_in_place(&mut buf, &exif_entries, 0x9004, dt_str, endian)
            {
                let ent = append_ascii_tag(&mut buf, 0x9004, dt_str, endian);
                upsert_ifd_entry(&mut exif_entries, ent);
                exif_table_changed = true;
            }
        }

        if let Some(tz_opt) = new_tz {
            match tz_opt {
                Some(tz_str) => {
                    for tag_id in [0x9010u16, 0x9011u16, 0x9012u16] {
                        let ent = append_ascii_tag(&mut buf, tag_id, tz_str, endian);
                        upsert_ifd_entry(&mut exif_entries, ent);
                    }
                    exif_table_changed = true;
                }
                None => {
                    for tag_id in [0x9010u16, 0x9011u16, 0x9012u16] {
                        remove_ifd_entry(&mut exif_entries, tag_id);
                    }
                    exif_table_changed = true;
                }
            }
        }

        if exif_table_changed && !exif_entries.is_empty() {
            let new_exif_off = append_ifd_table(&mut buf, &mut exif_entries, exif_next, endian);
            if !ifd0_in_tail {
                if let Some(orig_pos) = find_entry_slot_offset(&buf, ifd0_offset, 0x8769, endian) {
                    buf[orig_pos + 8..orig_pos + 12]
                        .copy_from_slice(&endian.write_u32(new_exif_off));
                } else {
                    ifd0_in_tail = true;
                }
            }
            upsert_ifd_entry(
                &mut ifd0_entries,
                RawIfdEntry::inline_long(0x8769, new_exif_off, endian),
            );
        }
    }

    // B) Patch GPS sub-IFD (0x8825)
    if update_gps {
        match new_geo {
            Some(geo) => {
                let gps_off = append_gps_ifd(&mut buf, geo, endian);
                if !ifd0_in_tail {
                    if let Some(orig_pos) =
                        find_entry_slot_offset(&buf, ifd0_offset, 0x8825, endian)
                    {
                        buf[orig_pos + 8..orig_pos + 12]
                            .copy_from_slice(&endian.write_u32(gps_off));
                    } else {
                        ifd0_in_tail = true;
                    }
                }
                upsert_ifd_entry(
                    &mut ifd0_entries,
                    RawIfdEntry::inline_long(0x8825, gps_off, endian),
                );
            }
            None => {
                if ifd0_entries.iter().any(|e| e.tag == 0x8825) {
                    remove_ifd_entry(&mut ifd0_entries, 0x8825);
                    ifd0_in_tail = true;
                }
            }
        }
    }

    // If IFD0 changed/relocated, append compacted IFD0 table at end and point TIFF header to it
    if ifd0_in_tail {
        let new_ifd0_off = append_ifd_table(&mut buf, &mut ifd0_entries, ifd0_next, endian);
        buf[4..8].copy_from_slice(&endian.write_u32(new_ifd0_off));
    }

    // Append 12-byte GeoRustSetter tail boundary marker when we extended beyond `orig_prefix_len`
    // so future saves compact/reuse this tail with ZERO byte growth!
    if buf.len() > orig_prefix_len {
        buf.extend_from_slice(GRS_TIFF_TAIL_MAGIC);
        buf.extend_from_slice(&(orig_prefix_len as u32).to_le_bytes());
    }

    Ok(buf)
}

fn find_entry_slot_offset(
    buf: &[u8],
    ifd_offset: usize,
    target_tag: u16,
    e: TiffEndian,
) -> Option<usize> {
    if ifd_offset + 2 > buf.len() {
        return None;
    }
    let count = e.read_u16(&buf[ifd_offset..ifd_offset + 2]) as usize;
    if ifd_offset + 2 + count * 12 > buf.len() {
        return None;
    }
    for i in 0..count {
        let p = ifd_offset + 2 + i * 12;
        if e.read_u16(&buf[p..p + 2]) == target_tag {
            return Some(p);
        }
    }
    None
}

fn overwrite_ascii20_in_place(
    buf: &mut [u8],
    entries: &[RawIfdEntry],
    tag: u16,
    dt_str: &str,
    e: TiffEndian,
) -> bool {
    if dt_str.len() != 19 {
        return false;
    }
    let Some(ent) = entries
        .iter()
        .find(|x| x.tag == tag && x.typ == 2 && x.count >= 20)
    else {
        return false;
    };
    let off = e.read_u32(&ent.val_or_off) as usize;
    if off + 20 > buf.len() {
        return false;
    }
    buf[off..off + 19].copy_from_slice(dt_str.as_bytes());
    buf[off + 19] = 0;
    true
}

/// Build a clean, EXIF 2.32-compliant TIFF/EXIF block from scratch for JPEGs/PNGs that lacked EXIF.
pub(crate) fn build_fresh_tiff_exif(
    geo: Option<&GeoPoint>,
    date: Option<&str>,
    tz: Option<&str>,
    copy_taken_to_all_dates: bool,
    dimensions: Option<(u32, u32)>,
) -> Vec<u8> {
    let e = TiffEndian::Little;
    let mut buf = Vec::with_capacity(512);
    buf.extend_from_slice(b"II");
    buf.extend_from_slice(&e.write_u16(0x002A));
    buf.extend_from_slice(&e.write_u32(8));

    let xres_off = append_rationals(&mut buf, &[(72, 1)], e);
    let yres_off = append_rationals(&mut buf, &[(72, 1)], e);

    let mut ifd0_entries = vec![
        RawIfdEntry::inline_short(0x0112, 1, e),
        RawIfdEntry {
            tag: 0x011A,
            typ: 5,
            count: 1,
            val_or_off: e.write_u32(xres_off),
        },
        RawIfdEntry {
            tag: 0x011B,
            typ: 5,
            count: 1,
            val_or_off: e.write_u32(yres_off),
        },
        RawIfdEntry::inline_short(0x0128, 2, e),
        RawIfdEntry::inline_short(0x0213, 1, e),
    ];

    if let Some(dt_str) = date {
        if copy_taken_to_all_dates {
            ifd0_entries.push(append_ascii_tag(&mut buf, 0x0132, dt_str, e));
        }
    }

    let mut exif_entries = vec![
        RawIfdEntry {
            tag: 0x9000,
            typ: 7,
            count: 4,
            val_or_off: *b"0232",
        },
        RawIfdEntry {
            tag: 0x9101,
            typ: 7,
            count: 4,
            val_or_off: [1, 2, 3, 0],
        },
        RawIfdEntry {
            tag: 0xA000,
            typ: 7,
            count: 4,
            val_or_off: *b"0100",
        },
        RawIfdEntry::inline_short(0xA001, 1, e),
    ];
    if let Some((w, h)) = dimensions {
        exif_entries.push(RawIfdEntry::inline_long(0xA002, w, e));
        exif_entries.push(RawIfdEntry::inline_long(0xA003, h, e));
    }
    if let Some(dt_str) = date {
        exif_entries.push(append_ascii_tag(&mut buf, 0x9003, dt_str, e));
        if copy_taken_to_all_dates {
            exif_entries.push(append_ascii_tag(&mut buf, 0x9004, dt_str, e));
        }
    }
    if let Some(tz_str) = tz {
        exif_entries.push(append_ascii_tag(&mut buf, 0x9010, tz_str, e));
        exif_entries.push(append_ascii_tag(&mut buf, 0x9011, tz_str, e));
        exif_entries.push(append_ascii_tag(&mut buf, 0x9012, tz_str, e));
    }
    let exif_off = append_ifd_table(&mut buf, &mut exif_entries, 0, e);
    ifd0_entries.push(RawIfdEntry::inline_long(0x8769, exif_off, e));

    if let Some(g) = geo {
        let gps_off = append_gps_ifd(&mut buf, g, e);
        ifd0_entries.push(RawIfdEntry::inline_long(0x8825, gps_off, e));
    }

    let ifd0_off = append_ifd_table(&mut buf, &mut ifd0_entries, 0, e);
    buf[4..8].copy_from_slice(&e.write_u32(ifd0_off));
    buf
}

/// Extract raw `SOS..EOF` slice from a JPEG file (helper for verification & testing).
pub fn extract_jpeg_entropy_slice(path: &Path) -> GrsResult<Vec<u8>> {
    let mut file = File::open(path).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let headers = parse_jpeg_headers_from_file(&mut file, path)?;
    file.seek(SeekFrom::Start(headers.sos_offset))
        .map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    Ok(bytes)
}

/// Extract raw EXIF APP1 payload length (helper for bloat regression verification).
pub fn read_jpeg_exif_app1_len(path: &Path) -> GrsResult<Option<usize>> {
    let mut file = File::open(path).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let headers = parse_jpeg_headers_from_file(&mut file, path)?;
    Ok(headers
        .segments
        .iter()
        .find(|s| s.marker == 0xE1 && s.payload.starts_with(EXIF_APP1_PREFIX))
        .map(|s| s.payload.len()))
}
