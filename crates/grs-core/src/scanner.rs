use std::cell::RefCell;
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{DateTime, NaiveDateTime};
use nom_exif::{
    EntryValue, Exif, ExifDateTime, ExifTag, IfdIndex, IfdKind, MediaParser, MediaSource,
};
use rayon::prelude::*;
use walkdir::WalkDir;

use crate::cameras::lookup_crop_factor;
use crate::error::{GrsError, GrsResult};
use crate::iptc::{self, PHOTOSHOP_APP13_PREFIX};
use crate::model::{
    sidecar_xmp_path, CameraInfo, EditorialInfo, GeoPoint, HeadingRef, LocationInfo, PhotoFormat,
    PhotoRecord, RawTagEntry, ScanProgress,
};
use crate::timestamps::{metadata_ctime_ns, metadata_mtime_ns};
use crate::xmp::{self, JPEG_XMP_PREFIX};

thread_local! {
    static THREAD_EXIF_PARSER: RefCell<MediaParser> = RefCell::new(MediaParser::new());
}

const EXIF_APP1_PREFIX: &[u8] = b"Exif\0\0";
/// Maximum bytes ever read into memory for bounded TIFF/RAW header fallback parsing
/// (never reads multi-megabyte raw sensor strips).
const MAX_FALLBACK_HEADER_BYTES: usize = 512 * 1024;
/// Maximum embedded XMP packet size extracted from TIFF/PNG/WebP containers.
const MAX_EMBEDDED_XMP_BYTES: usize = 4 * 1024 * 1024;

/// Header-only extracted JPEG segments (reading stops immediately at `SOS` 0xFFDA).
#[derive(Debug, Default)]
pub(crate) struct JpegHeaderSegments {
    pub exif_app1: Option<Vec<u8>>,
    pub xmp_app1: Option<Vec<u8>>,
    pub iptc_app13: Option<Vec<u8>>,
    pub sof_dimensions: Option<(u32, u32)>,
    pub warning: Option<String>,
}

/// Read ONLY JPEG header markers up to `SOS` (`0xFFDA`) using seek-skipping so
/// megabytes of entropy scan data are never touched.
pub(crate) fn read_jpeg_headers(path: &Path) -> GrsResult<JpegHeaderSegments> {
    let file = File::open(path).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let mut reader = BufReader::with_capacity(16 * 1024, file);
    let mut out = JpegHeaderSegments::default();

    let mut soi = [0u8; 2];
    if let Err(e) = reader.read_exact(&mut soi) {
        out.warning = Some(format!("Truncated JPEG header: {e}"));
        return Ok(out);
    }
    if soi != [0xFF, 0xD8] {
        out.warning = Some("Invalid JPEG signature (missing SOI 0xFFD8)".into());
        return Ok(out);
    }

    loop {
        let mut b = [0u8; 1];
        if reader.read_exact(&mut b).is_err() {
            break;
        }
        if b[0] != 0xFF {
            out.warning
                .get_or_insert_with(|| "Malformed JPEG marker alignment before SOS".into());
            break;
        }

        let marker = loop {
            if reader.read_exact(&mut b).is_err() {
                return Ok(out);
            }
            if b[0] != 0xFF {
                break b[0];
            }
        };

        // Stop immediately at SOS (0xDA) or EOI (0xD9) — NEVER read scan bytes!
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }

        let mut len_buf = [0u8; 2];
        if reader.read_exact(&mut len_buf).is_err() {
            out.warning
                .get_or_insert_with(|| "Truncated JPEG segment length".into());
            break;
        }
        let seg_len = u16::from_be_bytes(len_buf) as usize;
        if seg_len < 2 {
            out.warning
                .get_or_insert_with(|| format!("Invalid JPEG segment length {seg_len}"));
            break;
        }
        let payload_len = seg_len - 2;

        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );

        if marker == 0xE1 {
            let mut payload = vec![0u8; payload_len];
            if reader.read_exact(&mut payload).is_err() {
                out.warning
                    .get_or_insert_with(|| "Truncated JPEG APP1 segment".into());
                break;
            }
            if out.exif_app1.is_none() && payload.starts_with(EXIF_APP1_PREFIX) {
                out.exif_app1 = Some(payload);
            } else if out.xmp_app1.is_none() && payload.starts_with(JPEG_XMP_PREFIX) {
                out.xmp_app1 = Some(payload[JPEG_XMP_PREFIX.len()..].to_vec());
            }
        } else if marker == 0xED && out.iptc_app13.is_none() {
            let mut payload = vec![0u8; payload_len];
            if reader.read_exact(&mut payload).is_err() {
                out.warning
                    .get_or_insert_with(|| "Truncated JPEG APP13 segment".into());
                break;
            }
            if payload.starts_with(PHOTOSHOP_APP13_PREFIX) {
                out.iptc_app13 = Some(payload);
            }
        } else if is_sof && out.sof_dimensions.is_none() && payload_len >= 5 {
            let mut sof = [0u8; 5];
            if reader.read_exact(&mut sof).is_err() {
                break;
            }
            let h = u16::from_be_bytes([sof[1], sof[2]]) as u32;
            let w = u16::from_be_bytes([sof[3], sof[4]]) as u32;
            if w > 0 && h > 0 {
                out.sof_dimensions = Some((w, h));
            }
            let remaining = (payload_len - 5) as i64;
            if remaining > 0 && reader.seek(SeekFrom::Current(remaining)).is_err() {
                break;
            }
        } else if reader.seek(SeekFrom::Current(payload_len as i64)).is_err() {
            break;
        }
    }

    Ok(out)
}

/// Read photo metadata using a pre-indexed sidecar set (zero failed `CreateFileW` probes on Windows).
pub fn read_photo_metadata_with_known_sidecars(
    path: &Path,
    known_sidecars: &HashSet<String>,
) -> GrsResult<PhotoRecord> {
    read_photo_metadata_impl(path, true, Some(known_sidecars))
}

/// Normalize a path key for case-insensitive sidecar lookup on Windows.
pub fn sidecar_lookup_key(path: &Path) -> String {
    #[cfg(windows)]
    {
        path.to_string_lossy().to_lowercase()
    }
    #[cfg(not(windows))]
    {
        path.to_string_lossy().into_owned()
    }
}

/// Fast header-only metadata reader for a single photo/video (JPEG, PNG, MP4, MOV, RAW, DNG, TIFF, HEIC, WebP).
///
/// Corrupted or 0-byte files do not panic; they return `Ok(PhotoRecord)` with `parse_warning` set.
/// Non-existent or unreadable paths return `Err(GrsError::Io)`.
pub fn read_photo_metadata(path: &Path) -> GrsResult<PhotoRecord> {
    read_photo_metadata_impl(path, true, None)
}

/// Read only embedded metadata without overlaying `<stem>.xmp` sidecar (used by same-directory buddy sync).
pub(crate) fn read_photo_metadata_embedded_only(path: &Path) -> GrsResult<PhotoRecord> {
    read_photo_metadata_impl(path, false, None)
}

/// Populate `PhotoRecord` fields directly from already-parsed JPEG header segments
/// (used by `jpeg_writer` so a single `File::open` and single header scan suffices!).
pub(crate) fn build_record_from_jpeg_parts(
    path: &Path,
    file_size: u64,
    mtime_ns: i64,
    exif_app1: Option<&[u8]>,
    iptc_app13: Option<&[u8]>,
    xmp_bytes: Option<&[u8]>,
    sof_dimensions: Option<(u32, u32)>,
) -> PhotoRecord {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut record = PhotoRecord {
        path: path.to_path_buf(),
        file_name,
        file_size,
        mtime_ns,
        ctime_ns: None,
        metadata_loaded: true,
        format: PhotoFormat::Jpeg,
        has_sidecar_xmp: false,
        sidecar_path: None,
        taken_at: None,
        taken_at_unix_ms: None,
        tz_offset: None,
        geo: None,
        location: LocationInfo::default(),
        camera: CameraInfo {
            orientation: 1,
            width: sof_dimensions.map(|(w, _)| w),
            height: sof_dimensions.map(|(_, h)| h),
            ..Default::default()
        },
        editorial: EditorialInfo::default(),
        parse_warning: None,
    };

    let mut warnings = Vec::new();
    if let Some(exif) = exif_app1 {
        parse_jpeg_exif_app1(exif, &mut record, &mut warnings);
    }
    if let Some(iptc_raw) = iptc_app13 {
        match iptc::parse_app13(iptc_raw) {
            Ok(iptc_data) => iptc_data.apply_to_photo_record(&mut record),
            Err(e) => warnings.push(format!("IPTC parse warning: {e}")),
        }
    }
    if let Some(xmp_raw) = xmp_bytes {
        match xmp::parse_xmp(xmp_raw) {
            Ok(xmp_data) => xmp_data.apply_to_photo_record(&mut record),
            Err(e) => warnings.push(format!("Embedded XMP parse warning: {e}")),
        }
    }

    finalize_record(&mut record, warnings);
    record
}

fn read_photo_metadata_impl(
    path: &Path,
    merge_sidecar: bool,
    known_sidecars: Option<&HashSet<String>>,
) -> GrsResult<PhotoRecord> {
    let meta = std::fs::metadata(path).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let file_size = meta.len();
    let mtime_ns = metadata_mtime_ns(&meta);
    let ctime_ns = metadata_ctime_ns(&meta);

    let format = PhotoFormat::from_path(path).unwrap_or(PhotoFormat::Other);
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut record = PhotoRecord {
        path: path.to_path_buf(),
        file_name,
        file_size,
        mtime_ns,
        ctime_ns,
        metadata_loaded: true,
        format,
        has_sidecar_xmp: false,
        sidecar_path: None,
        taken_at: None,
        taken_at_unix_ms: None,
        tz_offset: None,
        geo: None,
        location: LocationInfo::default(),
        camera: CameraInfo {
            orientation: 1,
            ..Default::default()
        },
        editorial: EditorialInfo::default(),
        parse_warning: None,
    };

    if file_size == 0 {
        record.parse_warning = Some("Empty file (0 bytes)".into());
        if merge_sidecar {
            merge_sidecar_if_present(path, known_sidecars, &mut record);
        }
        return Ok(record);
    }

    let mut warnings: Vec<String> = Vec::new();

    if format.is_jpeg() {
        // Single-open header-only JPEG path: extracts EXIF APP1 + XMP APP1 + IPTC APP13 + SOF
        match read_jpeg_headers(path) {
            Ok(hdr) => {
                if let Some(w) = hdr.warning {
                    warnings.push(w);
                }
                if let Some((w, h)) = hdr.sof_dimensions {
                    record.camera.width = Some(w);
                    record.camera.height = Some(h);
                }
                if let Some(exif_app1) = &hdr.exif_app1 {
                    parse_jpeg_exif_app1(exif_app1, &mut record, &mut warnings);
                }
                if let Some(iptc_app13) = &hdr.iptc_app13 {
                    match iptc::parse_app13(iptc_app13) {
                        Ok(iptc_data) => iptc_data.apply_to_photo_record(&mut record),
                        Err(e) => warnings.push(format!("IPTC parse warning: {e}")),
                    }
                }
                if let Some(xmp_bytes) = &hdr.xmp_app1 {
                    match xmp::parse_xmp(xmp_bytes) {
                        Ok(xmp_data) => xmp_data.apply_to_photo_record(&mut record),
                        Err(e) => warnings.push(format!("Embedded XMP parse warning: {e}")),
                    }
                }
            }
            Err(e) => warnings.push(format!("JPEG header error: {e}")),
        }
    } else if format.is_video() {
        populate_video_metadata(path, &mut record, &mut warnings);
    } else {
        // Non-JPEG image/RAW (PNG, DNG, TIFF, CR2/CR3, NEF, ARW, RAF, ORF, RW2, HEIC, WebP)
        let nom_ok = parse_exif_via_nom_file(path, &mut record);
        if !nom_ok {
            if let Err(fallback_err) = parse_exif_bounded_fallback(path, format, &mut record) {
                warnings.push(format!("EXIF parse warning: {fallback_err}"));
            }
        }
        if format.is_png() && (record.camera.width.is_none() || record.camera.height.is_none()) {
            if let Some((w, h)) = read_png_ihdr_dimensions(path) {
                record.camera.width = Some(w);
                record.camera.height = Some(h);
            }
        }
        if format == PhotoFormat::Webp
            && (record.camera.width.is_none() || record.camera.height.is_none())
        {
            if let Some((w, h)) = read_webp_dimensions(path) {
                record.camera.width = Some(w);
                record.camera.height = Some(h);
            }
        }
        // Extract embedded XMP in DNG/TIFF (tag 0x02BC XMLPacket), PNG (iTXt), or WebP (XMP chunk)
        if let Some(xmp_bytes) = read_non_jpeg_embedded_xmp(path, format) {
            match xmp::parse_xmp(&xmp_bytes) {
                Ok(xmp_data) => xmp_data.apply_to_photo_record(&mut record),
                Err(e) => warnings.push(format!("Embedded XMP parse warning: {e}")),
            }
        }
    }

    // Sidecar <stem>.xmp overrides embedded metadata per Adobe/GeoSetter specification
    if merge_sidecar {
        merge_sidecar_if_present(path, known_sidecars, &mut record);
    }

    finalize_record(&mut record, warnings);
    Ok(record)
}

fn finalize_record(record: &mut PhotoRecord, warnings: Vec<String>) {
    if record.camera.crop_factor.is_none() {
        let make = record.camera.make.as_deref().unwrap_or("");
        let model = record.camera.model.as_deref().unwrap_or("");
        if !make.is_empty() || !model.is_empty() {
            record.camera.crop_factor = lookup_crop_factor(make, model);
        }
    }

    if let Some(taken) = &record.taken_at {
        if record.tz_offset.is_none() {
            record.tz_offset = extract_tz_from_iso(taken);
        }
        if record.taken_at_unix_ms.is_none() {
            record.taken_at_unix_ms = parse_taken_at_unix_ms(taken, record.tz_offset.as_deref());
        } else if let Some(parsed_ms) = parse_taken_at_unix_ms(taken, record.tz_offset.as_deref()) {
            // Keep existing subsecond precision when seconds match.
            let prev_ms = record.taken_at_unix_ms.unwrap_or(parsed_ms);
            if prev_ms.div_euclid(1000) != parsed_ms.div_euclid(1000) {
                record.taken_at_unix_ms = Some(parsed_ms);
            }
        }
    }

    if !warnings.is_empty() {
        match &mut record.parse_warning {
            Some(existing) => {
                existing.push_str("; ");
                existing.push_str(&warnings.join("; "));
            }
            None => record.parse_warning = Some(warnings.join("; ")),
        }
    }
}

/// Scan a directory (optionally recursively) in parallel across all logical CPU cores via `rayon`.
///
/// Pre-indexes all `.xmp` sidecars during the single `WalkDir` pass so photos without sidecars
/// incur ZERO failed `CreateFileW` probes on Windows.
pub fn scan_directory(
    root: &Path,
    recursive: bool,
    on_progress: impl Fn(ScanProgress) + Sync,
) -> GrsResult<Vec<PhotoRecord>> {
    if !root.exists() {
        return Err(GrsError::Io {
            path: root.display().to_string(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "Directory does not exist"),
        });
    }

    let walker = if recursive {
        WalkDir::new(root)
    } else {
        WalkDir::new(root).max_depth(1)
    };

    let mut paths: Vec<PathBuf> = Vec::new();
    let mut known_sidecars: HashSet<String> = HashSet::new();

    for entry in walker.into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let p = entry.into_path();
        if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
            if ext.eq_ignore_ascii_case("xmp") {
                known_sidecars.insert(sidecar_lookup_key(&p));
                continue;
            }
        }
        if PhotoFormat::from_path(&p).is_some() {
            paths.push(p);
        }
    }

    let total = paths.len();
    let counter = AtomicUsize::new(0);

    let mut records: Vec<PhotoRecord> = paths
        .par_iter()
        .map(|path| {
            let rec = match read_photo_metadata_impl(path, true, Some(&known_sidecars)) {
                Ok(r) => r,
                Err(e) => PhotoRecord {
                    path: path.clone(),
                    file_name: path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    file_size: 0,
                    mtime_ns: 0,
                    ctime_ns: None,
                    metadata_loaded: true,
                    format: PhotoFormat::from_path(path).unwrap_or(PhotoFormat::Other),
                    has_sidecar_xmp: false,
                    sidecar_path: None,
                    taken_at: None,
                    taken_at_unix_ms: None,
                    tz_offset: None,
                    geo: None,
                    location: LocationInfo::default(),
                    camera: CameraInfo {
                        orientation: 1,
                        ..Default::default()
                    },
                    editorial: EditorialInfo::default(),
                    parse_warning: Some(e.to_string()),
                },
            };

            let done = counter.fetch_add(1, Ordering::Relaxed) + 1;
            on_progress(ScanProgress {
                scanned: done,
                total,
                current_file: rec.file_name.clone(),
            });
            rec
        })
        .collect();

    records.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(records)
}

/// On-demand full tag extractor for any focused photo/video (like GeoSetter's ImageInfo panel).
///
/// Extracts every available EXIF/GPS/IPTC/XMP/sidecar/QuickTime tag grouped into:
/// `"File"`, `"Image"`, `"Camera"`, `"Time"`, `"GPS"`, `"IPTC"`, `"XMP"`.
pub fn read_all_tags(path: &Path) -> GrsResult<Vec<RawTagEntry>> {
    let record = read_photo_metadata(path)?;
    let mut tags: Vec<RawTagEntry> = Vec::with_capacity(96);

    // 1. File group
    push_tag(&mut tags, "File", "FileName", &record.file_name);
    if let Some(parent) = path.parent() {
        push_tag(&mut tags, "File", "Directory", &parent.display().to_string());
    }
    push_tag(
        &mut tags,
        "File",
        "FileSize",
        &format!("{} bytes", record.file_size),
    );
    push_tag(&mut tags, "File", "Format", record.format.as_str());
    if record.has_sidecar_xmp {
        if let Some(sp) = &record.sidecar_path {
            push_tag(
                &mut tags,
                "File",
                "SidecarXMP",
                &sp.file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| sp.display().to_string()),
            );
        }
    }
    if let Some(warn) = &record.parse_warning {
        push_tag(&mut tags, "File", "Warning", warn);
    }

    // 2. Extract raw container tags
    if record.file_size > 0 {
        if record.format.is_jpeg() {
            if let Ok(hdr) = read_jpeg_headers(path) {
                if let Some(exif_app1) = &hdr.exif_app1 {
                    if let Some(exif) = parse_nom_exif_from_app1(exif_app1) {
                        collect_nom_exif_all_tags(&exif, &mut tags);
                    } else if let Some(tiff) = exif_app1.strip_prefix(EXIF_APP1_PREFIX) {
                        if let Ok((fields, _)) = exif::parse_exif(tiff) {
                            collect_kamadak_fields_all_tags(&fields, &mut tags);
                        }
                    }
                }
                if let Some(iptc_app13) = &hdr.iptc_app13 {
                    if let Ok(iptc_data) = iptc::parse_app13(iptc_app13) {
                        collect_iptc_tags(&iptc_data, &mut tags);
                    }
                }
                if let Some(xmp_bytes) = &hdr.xmp_app1 {
                    collect_raw_xmp_tags(xmp_bytes, false, &mut tags);
                }
            }
        } else if record.format.is_video() {
            if let Ok(mp4) = crate::mp4_writer::read_mp4_metadata(path) {
                if let Some(make) = &mp4.make {
                    push_tag(&mut tags, "Camera", "Make", make);
                }
                if let Some(model) = &mp4.model {
                    push_tag(&mut tags, "Camera", "Model", model);
                }
                if let Some(cd) = &mp4.creation_date {
                    push_tag(&mut tags, "Time", "CreateDate", cd);
                }
                if let Some(iso) = &mp4.iso6709 {
                    push_tag(&mut tags, "GPS", "GPSCoordinates", iso);
                }
                if let Some(xmp_bytes) = &mp4.xmp_bytes {
                    collect_raw_xmp_tags(xmp_bytes, false, &mut tags);
                }
            }
            if let Some(track) = parse_track_via_nom(path) {
                for (tag_k, val) in track.iter() {
                    let name = tag_k.name();
                    let group = classify_exif_group(IfdKind::Tiff, name);
                    if !has_tag(&tags, group, name) {
                        push_tag(&mut tags, group, name, &format_nom_entry_value(val));
                    }
                }
            }
        } else {
            let mut exif_collected = false;
            let nom_res = THREAD_EXIF_PARSER.with(|cell| {
                let mut parser = cell.borrow_mut();
                let ms = MediaSource::open(path).ok()?;
                let iter = parser.parse_exif(ms).ok()?;
                Some(Exif::from(iter))
            });
            if let Some(exif) = nom_res {
                collect_nom_exif_all_tags(&exif, &mut tags);
                exif_collected = true;
            }
            if !exif_collected {
                if let Ok(fields) = read_kamadak_fields_bounded(path) {
                    collect_kamadak_fields_all_tags(&fields, &mut tags);
                }
            }
            if let Some(xmp_bytes) = read_non_jpeg_embedded_xmp(path, record.format) {
                collect_raw_xmp_tags(&xmp_bytes, false, &mut tags);
            }
        }
    }

    // 3. Derived Image / Camera convenience fields if missing from raw EXIF
    if let (Some(w), Some(h)) = (record.camera.width, record.camera.height) {
        if !has_tag(&tags, "Image", "ImageSize") {
            push_tag(&mut tags, "Image", "ImageSize", &format!("{w}x{h}"));
        }
    }
    if let Some(crop) = record.camera.crop_factor {
        push_tag(&mut tags, "Camera", "CropFactor", &format!("{crop:.2}x"));
    }
    if let Some(fov) = record.camera.horizontal_fov_deg() {
        push_tag(&mut tags, "Camera", "HorizontalFOV", &format!("{fov:.1}°"));
    }

    // 4. Normalized GPS summary entries (always visible even when GPS came from XMP/MP4/sidecar)
    if let Some(geo) = &record.geo {
        if !has_tag(&tags, "GPS", "GPSPosition") {
            push_tag(
                &mut tags,
                "GPS",
                "GPSPosition",
                &format!("{:.6}, {:.6}", geo.lat, geo.lon),
            );
        }
        if let Some(alt) = geo.altitude_m {
            if !has_tag(&tags, "GPS", "GPSAltitudeMeters") {
                push_tag(&mut tags, "GPS", "GPSAltitudeMeters", &format!("{alt:.2} m"));
            }
        }
        if let Some(dir) = geo.heading_deg {
            if !has_tag(&tags, "GPS", "GPSImgDirectionDeg") {
                let r = geo
                    .heading_ref
                    .unwrap_or(HeadingRef::TrueNorth)
                    .as_exif_str();
                push_tag(
                    &mut tags,
                    "GPS",
                    "GPSImgDirectionDeg",
                    &format!("{dir:.1}° ({r})"),
                );
            }
        }
        if let (Some(dlat), Some(dlon)) = (geo.dest_lat, geo.dest_lon) {
            if !has_tag(&tags, "GPS", "GPSDestPosition") {
                push_tag(
                    &mut tags,
                    "GPS",
                    "GPSDestPosition",
                    &format!("{dlat:.6}, {dlon:.6}"),
                );
            }
        }
    }

    // 5. Sidecar XMP tags (if present)
    if let Some(sidecar) = &record.sidecar_path {
        if let Ok(bytes) = std::fs::read(sidecar) {
            collect_raw_xmp_tags(&bytes, true, &mut tags);
        }
    }

    Ok(tags)
}

fn push_tag(tags: &mut Vec<RawTagEntry>, group: &str, tag: &str, value: &str) {
    let v = value.trim();
    if !v.is_empty() {
        tags.push(RawTagEntry {
            group: group.to_string(),
            tag: tag.to_string(),
            value: v.to_string(),
        });
    }
}

fn has_tag(tags: &[RawTagEntry], group: &str, tag: &str) -> bool {
    tags.iter().any(|t| t.group == group && t.tag == tag)
}

// ============================================================================
// Bounded Header-Only Fallback, PNG IHDR, Video Track & Non-JPEG XMP Readers
// ============================================================================

/// Read EXIF via `kamadak-exif` using ONLY a bounded header prefix (<= 512 KB),
/// guaranteeing 30–80 MB RAW sensor strips are NEVER loaded into RAM.
fn read_kamadak_fields_bounded(path: &Path) -> Result<Vec<exif::Field>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut header = Vec::with_capacity(64 * 1024);
    file.take(MAX_FALLBACK_HEADER_BYTES as u64)
        .read_to_end(&mut header)
        .map_err(|e| e.to_string())?;

    if header.len() >= 8 && (&header[0..2] == b"II" || &header[0..2] == b"MM") {
        let (fields, _) = exif::parse_exif(&header).map_err(|e| e.to_string())?;
        return Ok(fields);
    }

    let mut cursor = std::io::Cursor::new(&header);
    let kexif = exif::Reader::new()
        .read_from_container(&mut cursor)
        .map_err(|e| e.to_string())?;
    Ok(kexif.fields().cloned().collect())
}

fn parse_exif_bounded_fallback(
    path: &Path,
    format: PhotoFormat,
    record: &mut PhotoRecord,
) -> Result<(), String> {
    match read_kamadak_fields_bounded(path) {
        Ok(fields) => {
            populate_record_from_kamadak_fields(&fields, record);
            Ok(())
        }
        Err(e) => {
            if matches!(format, PhotoFormat::Png | PhotoFormat::Webp) {
                Ok(())
            } else {
                Err(e)
            }
        }
    }
}

/// Extract PNG dimensions from the leading 24-byte `IHDR` chunk.
fn read_png_ihdr_dimensions(path: &Path) -> Option<(u32, u32)> {
    let mut file = File::open(path).ok()?;
    let mut buf = [0u8; 24];
    file.read_exact(&mut buf).ok()?;
    if &buf[0..8] != b"\x89PNG\r\n\x1a\n" || &buf[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([buf[16], buf[17], buf[18], buf[19]]);
    let h = u32::from_be_bytes([buf[20], buf[21], buf[22], buf[23]]);
    (w > 0 && h > 0).then_some((w, h))
}

/// Extract WebP canvas dimensions from `VP8X`, `VP8L`, or lossy `VP8 ` RIFF header chunks.
fn read_webp_dimensions(path: &Path) -> Option<(u32, u32)> {
    let mut file = File::open(path).ok()?;
    let mut buf = [0u8; 32];
    let n = file.read(&mut buf).ok()?;
    if n < 24 || &buf[0..4] != b"RIFF" || &buf[8..12] != b"WEBP" {
        return None;
    }
    let chunk = &buf[12..16];
    let (w, h) = match chunk {
        b"VP8X" if n >= 30 => {
            let w = 1 + u32::from_le_bytes([buf[24], buf[25], buf[26], 0]);
            let h = 1 + u32::from_le_bytes([buf[27], buf[28], buf[29], 0]);
            (w, h)
        }
        b"VP8L" if n >= 25 && buf[20] == 0x2F => {
            let b0 = buf[21] as u32;
            let b1 = buf[22] as u32;
            let b2 = buf[23] as u32;
            let b3 = buf[24] as u32;
            let w = 1 + (((b1 & 0x3F) << 8) | b0);
            let h = 1 + (((b3 & 0x0F) << 10) | (b2 << 2) | ((b1 & 0xC0) >> 6));
            (w, h)
        }
        b"VP8 " if n >= 30 && buf[23] == 0x9D && buf[24] == 0x01 && buf[25] == 0x2A => {
            let w = u16::from_le_bytes([buf[26], buf[27]]) as u32 & 0x3FFF;
            let h = u16::from_le_bytes([buf[28], buf[29]]) as u32 & 0x3FFF;
            (w, h)
        }
        _ => return None,
    };
    (w > 0 && h > 0).then_some((w, h))
}

fn format_shutter_rational(num: u32, den: u32) -> Option<String> {
    if num == 0 || den == 0 {
        return None;
    }
    if num >= den {
        let secs = num as f64 / den as f64;
        return Some(format_seconds_trimmed(secs));
    }
    let recip = den as f64 / num as f64;
    let denom = recip.round() as u32;
    if num == 1 || (recip - denom as f64).abs() < 0.05 {
        Some(format!("1/{denom}"))
    } else {
        Some(format_seconds_trimmed(num as f64 / den as f64))
    }
}

fn format_seconds_trimmed(secs: f64) -> String {
    let raw = if secs >= 1.0 {
        format!("{secs:.1}")
    } else {
        format!("{secs:.2}")
    };
    let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed}s")
}

fn parse_track_via_nom(path: &Path) -> Option<nom_exif::TrackInfo> {
    THREAD_EXIF_PARSER.with(|cell| {
        let mut parser = cell.borrow_mut();
        let ms = MediaSource::open(path).ok()?;
        if ms.kind() != nom_exif::MediaKind::Track {
            return None;
        }
        parser.parse_track(ms).ok()
    })
}

fn populate_video_metadata(path: &Path, record: &mut PhotoRecord, warnings: &mut Vec<String>) {
    // 1. Try nom-exif TrackInfo (Apple/Android QuickTime/MP4 GPS, Make, Model, CreateDate, dimensions)
    if let Some(track) = parse_track_via_nom(path) {
        use nom_exif::TrackInfoTag;
        if let Some(v) = track.get(TrackInfoTag::Make).and_then(|v| v.as_str()) {
            let s = v.trim();
            if !s.is_empty() {
                record.camera.make = Some(s.to_string());
            }
        }
        if let Some(v) = track.get(TrackInfoTag::Model).and_then(|v| v.as_str()) {
            let s = v.trim();
            if !s.is_empty() {
                record.camera.model = Some(s.to_string());
            }
        }
        if let Some(v) = track
            .get(TrackInfoTag::Width)
            .and_then(|v| v.try_as_integer())
        {
            if v > 0 {
                record.camera.width = Some(v as u32);
            }
        }
        if let Some(v) = track
            .get(TrackInfoTag::Height)
            .and_then(|v| v.try_as_integer())
        {
            if v > 0 {
                record.camera.height = Some(v as u32);
            }
        }
        if let Some(ev) = track.get(TrackInfoTag::CreateDate) {
            if let Some(dt) = ev.as_datetime() {
                match dt {
                    ExifDateTime::Aware(aware) => {
                        record.taken_at = Some(aware.format("%Y:%m:%d %H:%M:%S").to_string());
                        record.tz_offset = Some(aware.offset().to_string());
                        record.taken_at_unix_ms = Some(aware.timestamp_millis());
                    }
                    ExifDateTime::Naive(naive) => {
                        record.taken_at = Some(naive.format("%Y:%m:%d %H:%M:%S").to_string());
                    }
                }
            } else if let Some(s) = ev.as_str() {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    record.taken_at = Some(trimmed.to_string());
                }
            }
        }
        if let Some(iso) = track
            .get(TrackInfoTag::GpsIso6709)
            .and_then(|v| v.as_str())
        {
            if let Some(g) = crate::mp4_writer::parse_iso6709_gps(iso) {
                record.geo = Some(g);
            }
        }
    }

    // 2. Direct seek-only MP4/MOV `moov` + `uuid(XMP)` box scanner
    match crate::mp4_writer::read_mp4_metadata(path) {
        Ok(mp4) => {
            if record.camera.make.is_none() {
                record.camera.make = mp4.make;
            }
            if record.camera.model.is_none() {
                record.camera.model = mp4.model;
            }
            if record.camera.width.is_none() {
                record.camera.width = mp4.width;
            }
            if record.camera.height.is_none() {
                record.camera.height = mp4.height;
            }
            if record.taken_at.is_none() {
                record.taken_at = mp4.creation_date;
            }
            if let Some(g) = mp4.geo {
                record.geo = Some(g);
            }
            if let Some(xmp_bytes) = mp4.xmp_bytes {
                match xmp::parse_xmp(&xmp_bytes) {
                    Ok(xmp_data) => xmp_data.apply_to_photo_record(record),
                    Err(e) => warnings.push(format!("Embedded MP4 XMP parse warning: {e}")),
                }
            }
        }
        Err(e) => warnings.push(format!("MP4 box scan warning: {e}")),
    }
}

/// Extract embedded XMP packets from TIFF/DNG/TIFF-RAW (`0x02BC XMLPacket`), PNG (`iTXt`),
/// or WebP (`XMP ` RIFF chunk) using strict seek-only I/O (never reading pixel/sensor payloads).
fn read_non_jpeg_embedded_xmp(path: &Path, format: PhotoFormat) -> Option<Vec<u8>> {
    match format {
        PhotoFormat::Png => read_png_embedded_xmp(path),
        PhotoFormat::Webp => read_webp_embedded_xmp(path),
        PhotoFormat::Tiff
        | PhotoFormat::Dng
        | PhotoFormat::Cr2
        | PhotoFormat::Nef
        | PhotoFormat::Arw
        | PhotoFormat::Orf
        | PhotoFormat::Rw2
        | PhotoFormat::Pef
        | PhotoFormat::Sr2 => read_tiff_embedded_xmp(path),
        _ => None,
    }
}

/// Seek-only TIFF IFD0 scan for tag `0x02BC` (`XMLPacket`).
fn read_tiff_embedded_xmp(path: &Path) -> Option<Vec<u8>> {
    let mut file = File::open(path).ok()?;
    let mut hdr = [0u8; 8];
    file.read_exact(&mut hdr).ok()?;
    let little = match &hdr[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let read_u16 = |b: &[u8]| -> u16 {
        if little {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        }
    };
    let read_u32 = |b: &[u8]| -> u32 {
        if little {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        }
    };

    let magic = read_u16(&hdr[2..4]);
    if !matches!(magic, 0x002A | 0x4F52 | 0x5352 | 0x0055) {
        return None;
    }

    let ifd0_off = read_u32(&hdr[4..8]) as u64;
    file.seek(SeekFrom::Start(ifd0_off)).ok()?;
    let mut cnt_buf = [0u8; 2];
    file.read_exact(&mut cnt_buf).ok()?;
    let count = read_u16(&cnt_buf) as usize;
    if count == 0 || count > 512 {
        return None;
    }

    let mut table = vec![0u8; count * 12];
    file.read_exact(&mut table).ok()?;

    for i in 0..count {
        let e = &table[i * 12..(i + 1) * 12];
        let tag = read_u16(&e[0..2]);
        if tag == 0x02BC {
            let typ = read_u16(&e[2..4]);
            let cnt = read_u32(&e[4..8]) as usize;
            if !matches!(typ, 1 | 2 | 7) || cnt == 0 || cnt > MAX_EMBEDDED_XMP_BYTES {
                return None;
            }
            let xmp_bytes = if cnt <= 4 {
                e[8..8 + cnt].to_vec()
            } else {
                let off = read_u32(&e[8..12]) as u64;
                file.seek(SeekFrom::Start(off)).ok()?;
                let mut buf = vec![0u8; cnt];
                file.read_exact(&mut buf).ok()?;
                buf
            };
            let trimmed = xmp_bytes
                .strip_suffix(&[0])
                .unwrap_or(&xmp_bytes)
                .to_vec();
            return Some(trimmed);
        }
    }
    None
}

/// Seek-only PNG chunk scanner for `iTXt` with keyword `XML:com.adobe.xmp`.
fn read_png_embedded_xmp(path: &Path) -> Option<Vec<u8>> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    const PNG_XMP_KEY: &[u8] = b"XML:com.adobe.xmp\0";

    let mut file = File::open(path).ok()?;
    let mut sig = [0u8; 8];
    file.read_exact(&mut sig).ok()?;
    if &sig != PNG_SIG {
        return None;
    }

    loop {
        let mut hdr = [0u8; 8];
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        let len = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
        let chunk_type = &hdr[4..8];

        if chunk_type == b"IEND" {
            break;
        }

        if chunk_type == b"iTXt" && len > PNG_XMP_KEY.len() + 4 && len <= MAX_EMBEDDED_XMP_BYTES {
            let mut payload = vec![0u8; len];
            file.read_exact(&mut payload).ok()?;
            file.seek(SeekFrom::Current(4)).ok()?;

            if let Some(rest) = payload.strip_prefix(PNG_XMP_KEY) {
                if rest.len() >= 4 && rest[0] == 0 {
                    let after_flags = &rest[2..];
                    if let Some(lang_nul) = after_flags.iter().position(|&b| b == 0) {
                        let after_lang = &after_flags[lang_nul + 1..];
                        if let Some(tk_nul) = after_lang.iter().position(|&b| b == 0) {
                            let text = &after_lang[tk_nul + 1..];
                            if !text.is_empty() {
                                return Some(text.to_vec());
                            }
                        }
                    }
                }
            }
        } else {
            let skip = (len as i64).checked_add(4)?;
            if file.seek(SeekFrom::Current(skip)).is_err() {
                break;
            }
        }
    }
    None
}

/// Seek-only WebP RIFF chunk scanner for `XMP ` chunk.
fn read_webp_embedded_xmp(path: &Path) -> Option<Vec<u8>> {
    let mut file = File::open(path).ok()?;
    let mut hdr = [0u8; 12];
    file.read_exact(&mut hdr).ok()?;
    if &hdr[0..4] != b"RIFF" || &hdr[8..12] != b"WEBP" {
        return None;
    }

    loop {
        let mut ch = [0u8; 8];
        if file.read_exact(&mut ch).is_err() {
            break;
        }
        let fourcc = &ch[0..4];
        let size = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]) as usize;
        let padded = size + (size % 2);

        if fourcc == b"XMP " && size > 0 && size <= MAX_EMBEDDED_XMP_BYTES {
            let mut buf = vec![0u8; size];
            file.read_exact(&mut buf).ok()?;
            return Some(buf);
        }

        if file.seek(SeekFrom::Current(padded as i64)).is_err() {
            break;
        }
    }
    None
}

fn parse_nom_exif_from_app1(exif_app1: &[u8]) -> Option<Exif> {
    if exif_app1.len() + 2 > u16::MAX as usize {
        return None;
    }
    let seg_len = (exif_app1.len() + 2) as u16;
    let mut mini_jpeg = Vec::with_capacity(2 + 2 + 2 + exif_app1.len() + 2);
    mini_jpeg.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xE1]);
    mini_jpeg.extend_from_slice(&seg_len.to_be_bytes());
    mini_jpeg.extend_from_slice(exif_app1);
    mini_jpeg.extend_from_slice(&[0xFF, 0xD9]);

    THREAD_EXIF_PARSER.with(|cell| {
        let mut parser = cell.borrow_mut();
        let ms = MediaSource::from_memory(mini_jpeg).ok()?;
        let iter = parser.parse_exif(ms).ok()?;
        Some(Exif::from(iter))
    })
}

fn parse_jpeg_exif_app1(exif_app1: &[u8], record: &mut PhotoRecord, warnings: &mut Vec<String>) {
    if let Some(exif) = parse_nom_exif_from_app1(exif_app1) {
        populate_record_from_nom_exif(&exif, record);
        return;
    }
    if let Some(tiff) = exif_app1.strip_prefix(EXIF_APP1_PREFIX) {
        match exif::parse_exif(tiff) {
            Ok((fields, _)) => populate_record_from_kamadak_fields(&fields, record),
            Err(e) => warnings.push(format!("EXIF fallback parse warning: {e}")),
        }
    }
}

fn parse_exif_via_nom_file(path: &Path, record: &mut PhotoRecord) -> bool {
    let parsed = THREAD_EXIF_PARSER.with(|cell| {
        let mut parser = cell.borrow_mut();
        let ms = MediaSource::open(path).ok()?;
        let iter = parser.parse_exif(ms).ok()?;
        Some(Exif::from(iter))
    });
    if let Some(exif) = parsed {
        populate_record_from_nom_exif(&exif, record);
        true
    } else {
        false
    }
}

fn populate_record_from_nom_exif(exif: &Exif, record: &mut PhotoRecord) {
    if let Some(v) = exif.get(ExifTag::Make).and_then(|v| v.as_str()) {
        let s = v.trim();
        if !s.is_empty() {
            record.camera.make = Some(s.to_string());
        }
    }
    if let Some(v) = exif.get(ExifTag::Model).and_then(|v| v.as_str()) {
        let s = v.trim();
        if !s.is_empty() {
            record.camera.model = Some(s.to_string());
        }
    }
    if let Some(v) = exif.get(ExifTag::LensModel).and_then(|v| v.as_str()) {
        let s = v.trim();
        if !s.is_empty() {
            record.camera.lens = Some(s.to_string());
        }
    }
    if let Some(v) = exif.get(ExifTag::FocalLength).and_then(|v| v.try_as_float()) {
        if v.is_finite() && v > 0.0 {
            record.camera.focal_length_mm = Some(v as f32);
        }
    }
    if let Some(v) = exif
        .get(ExifTag::FocalLengthIn35mmFilm)
        .and_then(|v| v.try_as_float())
    {
        if v.is_finite() && v > 0.0 {
            record.camera.focal_length_35mm = Some(v as f32);
        }
    }
    if let Some(v) = exif.get(ExifTag::FNumber).and_then(|v| v.try_as_float()) {
        if v.is_finite() && v > 0.0 {
            record.camera.aperture = Some(v as f32);
        }
    }
    if record.camera.aperture.is_none() {
        if let Some(apex) = exif
            .get(ExifTag::ApertureValue)
            .and_then(|v| v.try_as_float())
        {
            if apex.is_finite() && (-2.0..=16.0).contains(&apex) {
                let fnum = 2.0_f64.powf(apex / 2.0);
                if fnum.is_finite() && fnum > 0.0 {
                    record.camera.aperture = Some(fnum as f32);
                }
            }
        }
    }
    if let Some(v) = exif.get(ExifTag::ExposureTime) {
        if let Some(ur) = v.as_urational() {
            if let Some(s) = format_shutter_rational(ur.numerator(), ur.denominator()) {
                record.camera.shutter = Some(s);
            }
        }
    }
    if let Some(v) = exif.get(ExifTag::ISOSpeedRatings) {
        if let Some(iso) = v.try_as_integer() {
            if iso > 0 {
                record.camera.iso = Some(iso as u32);
            }
        } else if let Some(arr) = v.as_u16_slice() {
            if let Some(&first) = arr.first() {
                if first > 0 {
                    record.camera.iso = Some(first as u32);
                }
            }
        }
    }
    if record.camera.iso.is_none() {
        if let Some(iso) = exif
            .get(ExifTag::RecommendedExposureIndex)
            .and_then(|v| v.try_as_integer())
        {
            if iso > 0 {
                record.camera.iso = Some(iso as u32);
            }
        }
    }
    if let Some(v) = exif.get(ExifTag::Orientation).and_then(|v| v.try_as_integer()) {
        if (1..=8).contains(&v) {
            record.camera.orientation = v as u16;
        }
    }
    if record.camera.width.is_none() {
        record.camera.width = exif
            .get(ExifTag::ExifImageWidth)
            .or_else(|| exif.get(ExifTag::ImageWidth))
            .and_then(|v| v.try_as_integer())
            .and_then(|n| (n > 0).then_some(n as u32));
    }
    if record.camera.height.is_none() {
        record.camera.height = exif
            .get(ExifTag::ExifImageHeight)
            .or_else(|| exif.get(ExifTag::ImageHeight))
            .and_then(|v| v.try_as_integer())
            .and_then(|n| (n > 0).then_some(n as u32));
    }

    if let Some(desc) = exif.get(ExifTag::ImageDescription).and_then(|v| v.as_str()) {
        let trimmed = desc.trim();
        if !trimmed.is_empty() && record.editorial.caption.is_none() {
            record.editorial.caption = Some(trimmed.to_string());
        }
    }

    let tz = exif
        .get(ExifTag::OffsetTimeOriginal)
        .or_else(|| exif.get(ExifTag::OffsetTimeDigitized))
        .or_else(|| exif.get(ExifTag::OffsetTime))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if tz.is_some() {
        record.tz_offset = tz;
    }

    let subsec_ms: i64 = exif
        .get(ExifTag::SubSecTimeOriginal)
        .or_else(|| exif.get(ExifTag::SubSecTimeDigitized))
        .and_then(|v| v.as_str())
        .and_then(parse_subsec_millis)
        .unwrap_or(0);

    let dt_entry = exif
        .get(ExifTag::DateTimeOriginal)
        .or_else(|| exif.get(ExifTag::CreateDate))
        .or_else(|| exif.get(ExifTag::ModifyDate));
    if let Some(ev) = dt_entry {
        if let Some(dt) = ev.as_datetime() {
            match dt {
                ExifDateTime::Aware(aware) => {
                    record.taken_at = Some(aware.format("%Y:%m:%d %H:%M:%S").to_string());
                    if record.tz_offset.is_none() {
                        record.tz_offset = Some(aware.offset().to_string());
                    }
                    let base_ms = aware.timestamp_millis();
                    record.taken_at_unix_ms = Some(if base_ms.rem_euclid(1000) == 0 {
                        base_ms + subsec_ms
                    } else {
                        base_ms
                    });
                }
                ExifDateTime::Naive(naive) => {
                    record.taken_at = Some(naive.format("%Y:%m:%d %H:%M:%S").to_string());
                    if subsec_ms > 0 {
                        if let Some(ms) =
                            parse_taken_at_unix_ms(record.taken_at.as_deref().unwrap_or(""), record.tz_offset.as_deref())
                        {
                            record.taken_at_unix_ms = Some(ms + subsec_ms);
                        }
                    }
                }
            }
        } else if let Some(s) = ev.as_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                record.taken_at = Some(trimmed.to_string());
                if subsec_ms > 0 {
                    if let Some(ms) =
                        parse_taken_at_unix_ms(trimmed, record.tz_offset.as_deref())
                    {
                        record.taken_at_unix_ms = Some(ms + subsec_ms);
                    }
                }
            }
        }
    }

    let mut lat: Option<f64> = None;
    let mut lon: Option<f64> = None;
    let mut alt: Option<f64> = None;

    if let Some(gps) = exif.gps_info() {
        let has_lat = exif
            .get_by_code_in(IfdIndex::MAIN, IfdKind::Gps, ExifTag::GPSLatitude.code())
            .is_some();
        let has_lon = exif
            .get_by_code_in(IfdIndex::MAIN, IfdKind::Gps, ExifTag::GPSLongitude.code())
            .is_some();
        if has_lat && has_lon {
            lat = gps.latitude_decimal();
            lon = gps.longitude_decimal();
        }
        alt = gps.altitude_meters();
    }

    if alt.is_none() {
        if let Some(alt_val) = exif
            .get_by_code_in(IfdIndex::MAIN, IfdKind::Gps, ExifTag::GPSAltitude.code())
            .and_then(|v| v.try_as_float())
        {
            let ref_byte = exif
                .get_by_code_in(IfdIndex::MAIN, IfdKind::Gps, ExifTag::GPSAltitudeRef.code())
                .and_then(|v| v.try_as_integer())
                .unwrap_or(0);
            alt = Some(if ref_byte == 1 {
                -alt_val.abs()
            } else {
                alt_val
            });
        }
    }

    let heading_deg = exif
        .get_by_code_in(IfdIndex::MAIN, IfdKind::Gps, ExifTag::GPSImgDirection.code())
        .and_then(|v| v.try_as_float());
    let heading_ref = exif
        .get_by_code_in(
            IfdIndex::MAIN,
            IfdKind::Gps,
            ExifTag::GPSImgDirectionRef.code(),
        )
        .and_then(|v| v.as_str())
        .and_then(|s| match s.trim().to_ascii_uppercase().as_str() {
            "M" => Some(HeadingRef::MagneticNorth),
            "T" => Some(HeadingRef::TrueNorth),
            _ => None,
        });

    let dest_lat = extract_nom_dms(
        exif.get_by_code_in(
            IfdIndex::MAIN,
            IfdKind::Gps,
            ExifTag::GPSDestLatitude.code(),
        ),
        exif.get_by_code_in(
            IfdIndex::MAIN,
            IfdKind::Gps,
            ExifTag::GPSDestLatitudeRef.code(),
        ),
        'S',
    );
    let dest_lon = extract_nom_dms(
        exif.get_by_code_in(
            IfdIndex::MAIN,
            IfdKind::Gps,
            ExifTag::GPSDestLongitude.code(),
        ),
        exif.get_by_code_in(
            IfdIndex::MAIN,
            IfdKind::Gps,
            ExifTag::GPSDestLongitudeRef.code(),
        ),
        'W',
    );

    let gps_timestamp_utc = extract_nom_gps_timestamp(exif);

    if let (Some(lat_v), Some(lon_v)) = (lat, lon) {
        if lat_v.is_finite() && lon_v.is_finite() && lat_v.abs() <= 90.0 && lon_v.abs() <= 180.0 {
            record.geo = Some(GeoPoint {
                lat: lat_v,
                lon: lon_v,
                altitude_m: alt,
                heading_deg,
                heading_ref,
                dest_lat,
                dest_lon,
                gps_timestamp_utc,
            });
        }
    }
}

fn extract_nom_dms(
    dms_ev: Option<&EntryValue>,
    ref_ev: Option<&EntryValue>,
    neg_char: char,
) -> Option<f64> {
    let vals = dms_ev?;
    let abs = if let Some(arr) = vals.as_urational_slice() {
        if arr.len() < 3 {
            return None;
        }
        let d = arr[0].to_f64()?;
        let m = arr[1].to_f64()?;
        let s = arr[2].to_f64()?;
        d + m / 60.0 + s / 3600.0
    } else {
        let arr = vals.as_irational_slice()?;
        if arr.len() < 3 {
            return None;
        }
        let d = arr[0].to_f64()?;
        let m = arr[1].to_f64()?;
        let s = arr[2].to_f64()?;
        d.abs() + m.abs() / 60.0 + s.abs() / 3600.0
    };
    let sign = ref_ev
        .and_then(|v| v.as_str())
        .and_then(|s| s.trim().chars().next())
        .map(|c| {
            if c.eq_ignore_ascii_case(&neg_char) {
                -1.0
            } else {
                1.0
            }
        })
        .unwrap_or(1.0);
    Some(abs * sign)
}

fn extract_nom_gps_timestamp(exif: &Exif) -> Option<String> {
    let date = exif
        .get_by_code_in(IfdIndex::MAIN, IfdKind::Gps, ExifTag::GPSDateStamp.code())
        .and_then(|v| v.as_str())
        .map(|s| s.trim().replace(':', "-"));
    let time = exif
        .get_by_code_in(IfdIndex::MAIN, IfdKind::Gps, ExifTag::GPSTimeStamp.code())
        .and_then(|v| v.as_urational_slice())
        .and_then(|arr| {
            if arr.len() >= 3 {
                let h = arr[0].to_f64()? as u32;
                let m = arr[1].to_f64()? as u32;
                let s = arr[2].to_f64()? as u32;
                Some(format!("{h:02}:{m:02}:{s:02}Z"))
            } else {
                None
            }
        });
    match (date, time) {
        (Some(d), Some(t)) => Some(format!("{d}T{t}")),
        _ => None,
    }
}

fn populate_record_from_kamadak_fields(fields: &[exif::Field], record: &mut PhotoRecord) {
    use exif::{In, Tag, Value};

    let get_primary = |tag: Tag| {
        fields
            .iter()
            .find(|f| f.tag == tag && f.ifd_num == In::PRIMARY)
            .or_else(|| fields.iter().find(|f| f.tag == tag))
    };

    let ascii_str = |f: &exif::Field| -> Option<String> {
        match &f.value {
            Value::Ascii(v) => v
                .first()
                .map(|bytes| String::from_utf8_lossy(bytes).trim().to_string())
                .filter(|s| !s.is_empty()),
            _ => None,
        }
    };

    if let Some(f) = get_primary(Tag::Make) {
        record.camera.make = ascii_str(f);
    }
    if let Some(f) = get_primary(Tag::Model) {
        record.camera.model = ascii_str(f);
    }
    if let Some(f) = get_primary(Tag::LensModel) {
        record.camera.lens = ascii_str(f);
    }
    if let Some(f) = get_primary(Tag::FocalLength) {
        if let Value::Rational(v) = &f.value {
            if let Some(r) = v.first() {
                if r.denom > 0 {
                    record.camera.focal_length_mm = Some(r.to_f64() as f32);
                }
            }
        }
    }
    if let Some(f) = get_primary(Tag::FocalLengthIn35mmFilm) {
        if let Some(v) = f.value.get_uint(0) {
            if v > 0 {
                record.camera.focal_length_35mm = Some(v as f32);
            }
        }
    }
    if let Some(f) = get_primary(Tag::FNumber) {
        if let Value::Rational(v) = &f.value {
            if let Some(r) = v.first() {
                if r.denom > 0 {
                    record.camera.aperture = Some(r.to_f64() as f32);
                }
            }
        }
    }
    if record.camera.aperture.is_none() {
        if let Some(f) = get_primary(Tag::ApertureValue) {
            if let Value::Rational(v) = &f.value {
                if let Some(r) = v.first() {
                    if r.denom > 0 {
                        let fnum = 2.0_f64.powf(r.to_f64() / 2.0);
                        if fnum.is_finite() && fnum > 0.0 {
                            record.camera.aperture = Some(fnum as f32);
                        }
                    }
                }
            }
        }
    }
    if let Some(f) = get_primary(Tag::ExposureTime) {
        if let Value::Rational(v) = &f.value {
            if let Some(r) = v.first() {
                if let Some(s) = format_shutter_rational(r.num, r.denom) {
                    record.camera.shutter = Some(s);
                }
            }
        }
    }
    if let Some(f) = get_primary(Tag::PhotographicSensitivity) {
        if let Some(v) = f.value.get_uint(0) {
            if v > 0 {
                record.camera.iso = Some(v);
            }
        }
    }
    if record.camera.iso.is_none() {
        if let Some(f) = get_primary(Tag::RecommendedExposureIndex) {
            if let Some(v) = f.value.get_uint(0) {
                if v > 0 {
                    record.camera.iso = Some(v);
                }
            }
        }
    }
    if let Some(f) = get_primary(Tag::Orientation) {
        if let Some(v) = f.value.get_uint(0) {
            if (1..=8).contains(&v) {
                record.camera.orientation = v as u16;
            }
        }
    }
    if record.camera.width.is_none() {
        record.camera.width = get_primary(Tag::PixelXDimension)
            .or_else(|| get_primary(Tag::ImageWidth))
            .and_then(|f| f.value.get_uint(0));
    }
    if record.camera.height.is_none() {
        record.camera.height = get_primary(Tag::PixelYDimension)
            .or_else(|| get_primary(Tag::ImageLength))
            .and_then(|f| f.value.get_uint(0));
    }
    if let Some(f) = get_primary(Tag::DateTimeOriginal)
        .or_else(|| get_primary(Tag::DateTimeDigitized))
        .or_else(|| get_primary(Tag::DateTime))
    {
        record.taken_at = ascii_str(f);
    }
    if let Some(f) = get_primary(Tag::OffsetTimeOriginal)
        .or_else(|| get_primary(Tag::OffsetTimeDigitized))
        .or_else(|| get_primary(Tag::OffsetTime))
    {
        record.tz_offset = ascii_str(f);
    }
    if let Some(f) = get_primary(Tag::ImageDescription) {
        if record.editorial.caption.is_none() {
            record.editorial.caption = ascii_str(f);
        }
    }

    let dms_field = |tag: Tag, ref_tag: Tag, neg_char: char| -> Option<f64> {
        let f = get_primary(tag)?;
        let abs = match &f.value {
            Value::Rational(v)
                if v.len() >= 3 && v[0].denom > 0 && v[1].denom > 0 && v[2].denom > 0 =>
            {
                v[0].to_f64() + v[1].to_f64() / 60.0 + v[2].to_f64() / 3600.0
            }
            _ => return None,
        };
        let sign = get_primary(ref_tag)
            .and_then(ascii_str)
            .and_then(|s| s.chars().next())
            .map(|c| {
                if c.eq_ignore_ascii_case(&neg_char) {
                    -1.0
                } else {
                    1.0
                }
            })
            .unwrap_or(1.0);
        Some(abs * sign)
    };

    if let (Some(lat), Some(lon)) = (
        dms_field(Tag::GPSLatitude, Tag::GPSLatitudeRef, 'S'),
        dms_field(Tag::GPSLongitude, Tag::GPSLongitudeRef, 'W'),
    ) {
        let altitude_m = get_primary(Tag::GPSAltitude).and_then(|f| {
            let mag = match &f.value {
                Value::Rational(v) if !v.is_empty() && v[0].denom > 0 => v[0].to_f64(),
                _ => return None,
            };
            let below = get_primary(Tag::GPSAltitudeRef)
                .and_then(|rf| rf.value.get_uint(0))
                .unwrap_or(0)
                == 1;
            Some(if below { -mag.abs() } else { mag })
        });
        let heading_deg = get_primary(Tag::GPSImgDirection).and_then(|f| match &f.value {
            Value::Rational(v) if !v.is_empty() && v[0].denom > 0 => Some(v[0].to_f64()),
            _ => None,
        });
        let heading_ref = get_primary(Tag::GPSImgDirectionRef)
            .and_then(ascii_str)
            .and_then(|s| match s.to_ascii_uppercase().as_str() {
                "M" => Some(HeadingRef::MagneticNorth),
                "T" => Some(HeadingRef::TrueNorth),
                _ => None,
            });
        let dest_lat = dms_field(Tag::GPSDestLatitude, Tag::GPSDestLatitudeRef, 'S');
        let dest_lon = dms_field(Tag::GPSDestLongitude, Tag::GPSDestLongitudeRef, 'W');

        record.geo = Some(GeoPoint {
            lat,
            lon,
            altitude_m,
            heading_deg,
            heading_ref,
            dest_lat,
            dest_lon,
            gps_timestamp_utc: None,
        });
    }
}

fn merge_sidecar_if_present(
    photo_path: &Path,
    known_sidecars: Option<&HashSet<String>>,
    record: &mut PhotoRecord,
) {
    let sidecar = sidecar_xmp_path(photo_path);
    if let Some(set) = known_sidecars {
        if !set.contains(&sidecar_lookup_key(&sidecar)) {
            return;
        }
    }

    match std::fs::read(&sidecar) {
        Ok(bytes) => {
            record.has_sidecar_xmp = true;
            record.sidecar_path = Some(sidecar);
            match xmp::parse_xmp(&bytes) {
                Ok(xmp_data) => xmp_data.apply_to_photo_record(record),
                Err(e) => {
                    let msg = format!("Sidecar XMP parse warning: {e}");
                    match &mut record.parse_warning {
                        Some(existing) => {
                            existing.push_str("; ");
                            existing.push_str(&msg);
                        }
                        None => record.parse_warning = Some(msg),
                    }
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            record.has_sidecar_xmp = true;
            record.sidecar_path = Some(sidecar);
            let msg = format!("Sidecar XMP read warning: {e}");
            match &mut record.parse_warning {
                Some(existing) => {
                    existing.push_str("; ");
                    existing.push_str(&msg);
                }
                None => record.parse_warning = Some(msg),
            }
        }
    }
}

fn parse_subsec_millis(raw: &str) -> Option<i64> {
    let digits: String = raw.trim().chars().take_while(|c| c.is_ascii_digit()).take(3).collect();
    if digits.is_empty() {
        return None;
    }
    let padded = format!("{digits:0<3}");
    padded.parse::<i64>().ok().filter(|&v| (0..1000).contains(&v))
}

fn extract_tz_from_iso(s: &str) -> Option<String> {
    let t = s.trim();
    if t.ends_with('Z') || t.ends_with('z') {
        return Some("+00:00".into());
    }
    if t.len() >= 24 && t.is_char_boundary(19) {
        // Strip optional fractional seconds `.123456` right after index 19.
        let mut tail = &t[19..];
        if let Some(rest) = tail.strip_prefix('.') {
            let skip = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
            tail = &rest[skip..];
        }
        if tail.starts_with('+') || tail.starts_with('-') {
            let bytes = tail.as_bytes();
            if bytes.len() == 5 && bytes[1..5].iter().all(|b| b.is_ascii_digit()) {
                // Normalize compact +0300 -> +03:00
                return Some(format!("{}:{}", &tail[..3], &tail[3..5]));
            }
            return Some(tail.to_string());
        }
    }
    None
}

pub(crate) fn parse_taken_at_unix_ms(taken_at: &str, tz_offset: Option<&str>) -> Option<i64> {
    let trimmed = taken_at.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. Direct RFC3339 (handles fractional seconds, `Z`, and `+HH:MM` offsets).
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.timestamp_millis());
    }

    // 2. Strip optional fractional seconds `.123456` cleanly while keeping any trailing TZ.
    let (core_without_frac, frac_ms) = split_fractional_seconds(trimmed);

    // 3. Direct timestamp with embedded timezone (colon `+03:00`, compact `+0300`, or trailing `Z`).
    for fmt in [
        "%Y:%m:%d %H:%M:%S%:z",
        "%Y:%m:%d %H:%M:%S%z",
        "%Y-%m-%dT%H:%M:%S%:z",
        "%Y-%m-%dT%H:%M:%S%z",
        "%Y-%m-%d %H:%M:%S%:z",
        "%Y-%m-%d %H:%M:%S%z",
    ] {
        if let Ok(dt) = DateTime::parse_from_str(&core_without_frac, fmt) {
            return Some(dt.timestamp_millis() + frac_ms);
        }
    }
    if let Some(no_z) = core_without_frac
        .strip_suffix('Z')
        .or_else(|| core_without_frac.strip_suffix('z'))
    {
        for fmt in [
            "%Y:%m:%d %H:%M:%S",
            "%Y-%m-%dT%H:%M:%S",
            "%Y-%m-%d %H:%M:%S",
        ] {
            if let Ok(naive) = NaiveDateTime::parse_from_str(no_z.trim(), fmt) {
                return Some(naive.and_utc().timestamp_millis() + frac_ms);
            }
        }
    }

    // 4. Separate `tz_offset` parameter (colon `+03:00` or compact `+0300`).
    if let Some(tz) = tz_offset {
        let tz_clean = tz.trim();
        let combined = format!("{core_without_frac} {tz_clean}");
        for fmt in [
            "%Y:%m:%d %H:%M:%S %:z",
            "%Y:%m:%d %H:%M:%S %z",
            "%Y-%m-%dT%H:%M:%S %:z",
            "%Y-%m-%dT%H:%M:%S %z",
            "%Y-%m-%d %H:%M:%S %:z",
            "%Y-%m-%d %H:%M:%S %z",
        ] {
            if let Ok(dt) = DateTime::parse_from_str(&combined, fmt) {
                return Some(dt.timestamp_millis() + frac_ms);
            }
        }
    }

    // 5. Naive local/UTC fallback.
    if let Ok(naive) = NaiveDateTime::parse_from_str(&core_without_frac, "%Y:%m:%d %H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(&core_without_frac, "%Y-%m-%dT%H:%M:%S"))
        .or_else(|_| NaiveDateTime::parse_from_str(&core_without_frac, "%Y-%m-%d %H:%M:%S"))
    {
        return Some(naive.and_utc().timestamp_millis() + frac_ms);
    }
    None
}

fn split_fractional_seconds(s: &str) -> (String, i64) {
    if s.len() > 20 && s.is_char_boundary(19) && s.as_bytes()[19] == b'.' {
        let after_dot = &s[20..];
        let digit_len = after_dot.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digit_len > 0 {
            let ms = parse_subsec_millis(&after_dot[..digit_len]).unwrap_or(0);
            let mut out = String::with_capacity(s.len() - digit_len - 1);
            out.push_str(&s[..19]);
            out.push_str(&after_dot[digit_len..]);
            return (out, ms);
        }
    }
    (s.to_string(), 0)
}

fn classify_exif_group(kind: IfdKind, tag_name: &str) -> &'static str {
    if kind == IfdKind::Gps || tag_name.starts_with("GPS") || tag_name.contains("Gps") {
        return "GPS";
    }
    if tag_name.contains("Date")
        || tag_name.contains("Time")
        || tag_name.contains("Offset")
        || tag_name.contains("SubSec")
    {
        return "Time";
    }
    if matches!(
        tag_name,
        "Make"
            | "Model"
            | "LensMake"
            | "LensModel"
            | "LensSpecification"
            | "LensSerialNumber"
            | "CameraSerialNumber"
            | "FocalLength"
            | "FocalLengthIn35mmFilm"
            | "FNumber"
            | "ExposureTime"
            | "ShutterSpeedValue"
            | "ApertureValue"
            | "MaxApertureValue"
            | "ExposureBiasValue"
            | "ExposureProgram"
            | "ExposureMode"
            | "ISOSpeedRatings"
            | "PhotographicSensitivity"
            | "RecommendedExposureIndex"
            | "MeteringMode"
            | "LightSource"
            | "Flash"
            | "WhiteBalanceMode"
            | "WhiteBalance"
            | "DigitalZoomRatio"
            | "SceneCaptureType"
            | "SubjectDistance"
            | "Contrast"
            | "Saturation"
            | "Sharpness"
    ) {
        return "Camera";
    }
    "Image"
}

fn collect_nom_exif_all_tags(exif: &Exif, out: &mut Vec<RawTagEntry>) {
    let mut entries: Vec<(String, String, String)> = Vec::new();
    for entry in exif.entries() {
        if entry.ifd() != IfdIndex::MAIN {
            continue;
        }
        let code = entry.tag().code();
        if code == ExifTag::MakerNote.code()
            || code == ExifTag::ExifOffset.code()
            || code == ExifTag::GPSInfo.code()
            || code == ExifTag::InteropOffset.code()
        {
            if code == ExifTag::MakerNote.code() {
                let len = entry.value().as_undefined().map(|b| b.len()).unwrap_or(0);
                entries.push((
                    "Camera".into(),
                    "MakerNote".into(),
                    format!("({len} bytes binary)"),
                ));
            }
            continue;
        }

        let tag_name = entry.tag().to_string();
        let group = classify_exif_group(entry.ifd_kind(), &tag_name);
        let value = format_nom_entry_value(entry.value());
        if !value.is_empty() {
            entries.push((group.to_string(), tag_name, value));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (group, tag, value) in entries {
        out.push(RawTagEntry { group, tag, value });
    }
}

fn format_nom_entry_value(v: &EntryValue) -> String {
    match v {
        EntryValue::Text(s) => s.trim().to_string(),
        EntryValue::URational(r) => {
            let (num, den) = (r.numerator(), r.denominator());
            if den == 1 {
                num.to_string()
            } else if let Some(f) = r.to_f64() {
                format!("{f:.4} ({num}/{den})")
            } else {
                format!("{num}/{den}")
            }
        }
        EntryValue::IRational(r) => {
            let (num, den) = (r.numerator(), r.denominator());
            if den == 1 {
                num.to_string()
            } else if let Some(f) = r.to_f64() {
                format!("{f:.4} ({num}/{den})")
            } else {
                format!("{num}/{den}")
            }
        }
        EntryValue::Undefined(bytes) => {
            if bytes.len() <= 32 && bytes.iter().all(|&b| b.is_ascii_graphic() || b == b' ') {
                String::from_utf8_lossy(bytes).trim().to_string()
            } else {
                format!("({} bytes binary)", bytes.len())
            }
        }
        EntryValue::URationalArray(arr) => arr
            .iter()
            .map(|r| format!("{}/{}", r.numerator(), r.denominator()))
            .collect::<Vec<_>>()
            .join(", "),
        EntryValue::U8Array(arr) => {
            if arr.len() <= 8 {
                arr.iter()
                    .map(|b| b.to_string())
                    .collect::<Vec<_>>()
                    .join(".")
            } else {
                format!("({} bytes)", arr.len())
            }
        }
        other => format!("{other}"),
    }
}

fn collect_kamadak_fields_all_tags(fields: &[exif::Field], out: &mut Vec<RawTagEntry>) {
    let mut entries: Vec<(String, String, String)> = Vec::new();
    for f in fields {
        if f.ifd_num != exif::In::PRIMARY {
            continue;
        }
        let tag_name = format!("{}", f.tag);
        let group = classify_exif_group(IfdKind::Tiff, &tag_name);
        let val = f.display_value().to_string();
        if !val.is_empty() {
            entries.push((group.to_string(), tag_name, val));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (group, tag, value) in entries {
        out.push(RawTagEntry { group, tag, value });
    }
}

fn collect_iptc_tags(data: &iptc::IptcData, out: &mut Vec<RawTagEntry>) {
    if data.is_utf8 {
        push_tag(out, "IPTC", "CodedCharacterSet", "UTF-8");
    }
    if let Some(v) = &data.title {
        push_tag(out, "IPTC", "ObjectName", v);
    }
    if let Some(v) = &data.caption {
        push_tag(out, "IPTC", "Caption-Abstract", v);
    }
    if !data.keywords.is_empty() {
        push_tag(out, "IPTC", "Keywords", &data.keywords.join(", "));
    }
    if let Some(v) = &data.sublocation {
        push_tag(out, "IPTC", "Sub-location", v);
    }
    if let Some(v) = &data.city {
        push_tag(out, "IPTC", "City", v);
    }
    if let Some(v) = &data.state {
        push_tag(out, "IPTC", "Province-State", v);
    }
    if let Some(v) = &data.country {
        push_tag(out, "IPTC", "Country-PrimaryLocationName", v);
    }
    if let Some(v) = &data.country_code {
        push_tag(out, "IPTC", "Country-PrimaryLocationCode", v);
    }
}

fn collect_raw_xmp_tags(xml_bytes: &[u8], is_sidecar: bool, out: &mut Vec<RawTagEntry>) {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let slice = xml_bytes
        .strip_prefix(&[0xEF, 0xBB, 0xBF])
        .unwrap_or(xml_bytes);
    let Ok(xml_str) = std::str::from_utf8(slice) else {
        return;
    };
    let mut reader = Reader::from_str(xml_str);
    reader.config_mut().trim_text(true);

    let suffix = if is_sidecar { " [sidecar]" } else { "" };
    let mut stack: Vec<String> = Vec::new();
    let mut list_items: Vec<String> = Vec::new();
    let mut in_li = false;
    let mut current_text = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let qname = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                for attr in e.attributes().flatten() {
                    let k = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
                    if k.starts_with("xmlns")
                        || k == "rdf:about"
                        || k == "xml:lang"
                        || k == "x:xmptk"
                    {
                        continue;
                    }
                    if let Ok(v) = attr.unescape_value() {
                        push_tag(out, "XMP", &format!("{k}{suffix}"), v.as_ref());
                    }
                }
                if qname == "rdf:li" {
                    in_li = true;
                    current_text.clear();
                } else if matches!(qname.as_str(), "rdf:Bag" | "rdf:Seq" | "rdf:Alt") {
                    list_items.clear();
                } else {
                    current_text.clear();
                }
                stack.push(qname);
            }
            Ok(Event::Empty(e)) => {
                for attr in e.attributes().flatten() {
                    let k = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
                    if k.starts_with("xmlns")
                        || k == "rdf:about"
                        || k == "xml:lang"
                        || k == "x:xmptk"
                    {
                        continue;
                    }
                    if let Ok(v) = attr.unescape_value() {
                        push_tag(out, "XMP", &format!("{k}{suffix}"), v.as_ref());
                    }
                }
            }
            Ok(Event::Text(e)) => {
                if let Ok(t) = e.unescape() {
                    current_text.push_str(t.as_ref());
                }
            }
            Ok(Event::End(_)) => {
                if let Some(qname) = stack.pop() {
                    if qname == "rdf:li" {
                        let t = current_text.trim().to_string();
                        if !t.is_empty() {
                            list_items.push(t);
                        }
                        in_li = false;
                        current_text.clear();
                    } else if matches!(qname.as_str(), "rdf:Bag" | "rdf:Seq" | "rdf:Alt") {
                        // parent element will emit list_items
                    } else if !matches!(
                        qname.as_str(),
                        "x:xmpmeta" | "rdf:RDF" | "rdf:Description"
                    ) {
                        if !list_items.is_empty() {
                            push_tag(
                                out,
                                "XMP",
                                &format!("{qname}{suffix}"),
                                &list_items.join(", "),
                            );
                            list_items.clear();
                        } else if !in_li {
                            let t = current_text.trim();
                            if !t.is_empty() {
                                push_tag(out, "XMP", &format!("{qname}{suffix}"), t);
                            }
                            current_text.clear();
                        }
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
}
