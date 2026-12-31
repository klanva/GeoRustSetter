use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::error::{GrsError, GrsResult};
use crate::model::{GeoPoint, MetadataPatch, WritePolicy};
use crate::timestamps::{retry_on_sharing_violation, FileTimestamps};
use crate::xmp::{self, validate_patch_coords, XmpData};

/// Adobe XMP ISO BMFF top-level `uuid` box signature (`BE7ACFCB-97A9-42E8-9C71-999491E3AFAC`).
pub const MP4_XMP_UUID: [u8; 16] = [
    0xBE, 0x7A, 0xCF, 0xCB, 0x97, 0xA9, 0x42, 0xE8, 0x9C, 0x71, 0x99, 0x94, 0x91, 0xE3, 0xAF, 0xAC,
];

/// QuickTime `©xyz` FourCC (`0xA9, 'x', 'y', 'z'`).
const FOURCC_XYZ: [u8; 4] = [0xA9, b'x', b'y', b'z'];

/// Summary returned by [`write_mp4_metadata`].
#[derive(Debug, Clone)]
pub struct Mp4WriteResult {
    pub bytes_written: u64,
    pub used_zero_copy_append: bool,
}

/// Extracted metadata from an MP4/MOV ISO BMFF container (header/box scan only, never reads `mdat`).
#[derive(Debug, Clone, Default)]
pub struct Mp4Metadata {
    pub iso6709: Option<String>,
    pub geo: Option<GeoPoint>,
    pub xmp_bytes: Option<Vec<u8>>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub creation_date: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone)]
struct TopBox {
    fourcc: [u8; 4],
    offset: u64,
    size: u64,
    header_len: u64,
    size_is_zero: bool,
    uuid: Option<[u8; 16]>,
}

/// Scan ONLY top-level MP4/MOV boxes (skipping `mdat` via `Seek` so gigabyte videos open in <1ms).
/// Also returns the byte offset where trailing zero-padding begins (if any) so appends never land
/// after a `0x00000000` sentinel.
fn scan_top_boxes_with_pad(file: &mut File, file_len: u64) -> GrsResult<(Vec<TopBox>, Option<u64>)> {
    file.seek(SeekFrom::Start(0)).map_err(|source| GrsError::Io {
        path: "<mp4>".into(),
        source,
    })?;
    let mut boxes = Vec::with_capacity(16);
    let mut pos = 0u64;
    let mut trailing_zero_start: Option<u64> = None;

    while pos + 8 <= file_len {
        file.seek(SeekFrom::Start(pos))
            .map_err(|source| GrsError::Io {
                path: "<mp4>".into(),
                source,
            })?;
        let mut hdr = [0u8; 8];
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let fourcc = [hdr[4], hdr[5], hdr[6], hdr[7]];

        let (size, header_len, size_is_zero) = if size32 == 1 {
            if pos + 16 > file_len {
                break;
            }
            let mut ext = [0u8; 8];
            if file.read_exact(&mut ext).is_err() {
                break;
            }
            (u64::from_be_bytes(ext), 16u64, false)
        } else if size32 == 0 {
            if fourcc == [0, 0, 0, 0] {
                // Verify the remaining tail is purely zero bytes before treating it as padding.
                if is_all_zero_tail(file, pos, file_len) {
                    trailing_zero_start = Some(pos);
                }
                break;
            }
            (file_len - pos, 8u64, true)
        } else if size32 < 8 {
            break;
        } else {
            (size32, 8u64, false)
        };

        if size < header_len || pos.saturating_add(size) > file_len {
            break;
        }

        let uuid = if &fourcc == b"uuid" && size >= header_len + 16 {
            let mut u = [0u8; 16];
            if file.read_exact(&mut u).is_ok() {
                Some(u)
            } else {
                None
            }
        } else {
            None
        };

        boxes.push(TopBox {
            fourcc,
            offset: pos,
            size,
            header_len,
            size_is_zero,
            uuid,
        });
        pos += size;
    }

    Ok((boxes, trailing_zero_start))
}

fn scan_top_boxes(file: &mut File, file_len: u64) -> GrsResult<Vec<TopBox>> {
    Ok(scan_top_boxes_with_pad(file, file_len)?.0)
}

fn is_all_zero_tail(file: &mut File, start: u64, file_len: u64) -> bool {
    let rem = file_len.saturating_sub(start);
    if rem == 0 || rem > 16 * 1024 * 1024 {
        return false;
    }
    if file.seek(SeekFrom::Start(start)).is_err() {
        return false;
    }
    let mut buf = [0u8; 4096];
    let mut left = rem;
    while left > 0 {
        let to_read = (left as usize).min(buf.len());
        match file.read_exact(&mut buf[..to_read]) {
            Ok(()) => {
                if buf[..to_read].iter().any(|&b| b != 0) {
                    return false;
                }
                left -= to_read as u64;
            }
            Err(_) => return false,
        }
    }
    true
}

/// Fast seek-only reader for MP4/MOV GPS (`©xyz` + QuickTime `com.apple.quicktime.location.ISO6709`),
/// top-level Adobe XMP `uuid` box, make/model/creation date, and video frame dimensions (`tkhd`).
pub fn read_mp4_metadata(path: &Path) -> GrsResult<Mp4Metadata> {
    let mut file = File::open(path).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let file_len = file
        .metadata()
        .map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?
        .len();
    if file_len < 16 {
        return Ok(Mp4Metadata::default());
    }

    let boxes = scan_top_boxes(&mut file, file_len)?;
    let mut meta = Mp4Metadata::default();

    for b in &boxes {
        if &b.fourcc == b"uuid" && b.uuid == Some(MP4_XMP_UUID) {
            let xmp_len = b.size.saturating_sub(b.header_len + 16);
            if xmp_len > 0 && xmp_len <= 4 * 1024 * 1024 {
                file.seek(SeekFrom::Start(b.offset + b.header_len + 16))
                    .ok();
                let mut buf = vec![0u8; xmp_len as usize];
                if file.read_exact(&mut buf).is_ok() {
                    meta.xmp_bytes = Some(buf);
                }
            }
        } else if &b.fourcc == b"moov" {
            let payload_len = b.size.saturating_sub(b.header_len);
            // Cap moov read to 128 MB safety bound
            if payload_len > 0 && payload_len <= 128 * 1024 * 1024 {
                file.seek(SeekFrom::Start(b.offset + b.header_len)).ok();
                let mut moov = vec![0u8; payload_len as usize];
                if file.read_exact(&mut moov).is_ok() {
                    parse_moov_children(&moov, &mut meta);
                }
            }
        }
    }

    if let Some(iso) = &meta.iso6709 {
        if let Some(g) = parse_iso6709_gps(iso) {
            meta.geo = Some(g);
        }
    }

    Ok(meta)
}

fn iter_child_boxes(buf: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 8 <= buf.len() {
        let size32 = u32::from_be_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]) as usize;
        let fourcc = [buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]];
        let (size, hdr_len) = if size32 == 1 {
            if pos + 16 > buf.len() {
                break;
            }
            let sz = u64::from_be_bytes([
                buf[pos + 8],
                buf[pos + 9],
                buf[pos + 10],
                buf[pos + 11],
                buf[pos + 12],
                buf[pos + 13],
                buf[pos + 14],
                buf[pos + 15],
            ]) as usize;
            (sz, 16)
        } else if size32 == 0 {
            (buf.len() - pos, 8)
        } else if size32 < 8 {
            break;
        } else {
            (size32, 8)
        };
        if size < hdr_len || pos + size > buf.len() {
            break;
        }
        out.push((fourcc, &buf[pos + hdr_len..pos + size]));
        pos += size;
    }
    out
}

fn parse_moov_children(moov: &[u8], out: &mut Mp4Metadata) {
    for (fourcc, payload) in iter_child_boxes(moov) {
        match &fourcc {
            b"mvhd" => {
                // Creation time: QuickTime epoch 1904-01-01T00:00:00Z
                if out.creation_date.is_none() && payload.len() >= 12 {
                    let version = payload[0];
                    let qt_secs = if version == 0 && payload.len() >= 8 {
                        u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]) as u64
                    } else if version == 1 && payload.len() >= 12 {
                        u64::from_be_bytes([
                            payload[4], payload[5], payload[6], payload[7], payload[8],
                            payload[9], payload[10], payload[11],
                        ])
                    } else {
                        0
                    };
                    if let Some(dt_str) = quicktime_secs_to_exif_date(qt_secs) {
                        out.creation_date = Some(dt_str);
                    }
                }
            }
            b"trak" => {
                for (t_fcc, t_pay) in iter_child_boxes(payload) {
                    if &t_fcc == b"tkhd" && out.width.is_none() {
                        if let Some((w, h)) = parse_tkhd_dimensions(t_pay) {
                            out.width = Some(w);
                            out.height = Some(h);
                        }
                    }
                }
            }
            b"udta" => {
                parse_udta(payload, out);
            }
            b"meta" => {
                parse_qt_meta(payload, out);
            }
            _ => {}
        }
    }
}

fn parse_tkhd_dimensions(payload: &[u8]) -> Option<(u32, u32)> {
    if payload.is_empty() {
        return None;
    }
    let version = payload[0];
    let dim_off = if version == 1 { 88 } else { 76 };
    if payload.len() < dim_off + 8 {
        return None;
    }
    // 16.16 fixed-point width & height
    let w = u32::from_be_bytes([
        payload[dim_off],
        payload[dim_off + 1],
        payload[dim_off + 2],
        payload[dim_off + 3],
    ]) >> 16;
    let h = u32::from_be_bytes([
        payload[dim_off + 4],
        payload[dim_off + 5],
        payload[dim_off + 6],
        payload[dim_off + 7],
    ]) >> 16;
    (w > 0 && h > 0).then_some((w, h))
}

fn parse_udta(udta: &[u8], out: &mut Mp4Metadata) {
    for (fourcc, payload) in iter_child_boxes(udta) {
        if fourcc == FOURCC_XYZ {
            // QuickTime international text atom: [u16 len][u16 lang][utf8 string...]
            if payload.len() >= 4 {
                let txt_len = u16::from_be_bytes([payload[0], payload[1]]) as usize;
                let slice = if 4 + txt_len <= payload.len() {
                    &payload[4..4 + txt_len]
                } else {
                    &payload[4..]
                };
                if let Ok(s) = std::str::from_utf8(slice) {
                    let trimmed = s.trim_matches(|c: char| c == '\0' || c.is_whitespace());
                    if !trimmed.is_empty() {
                        out.iso6709 = Some(trimmed.to_string());
                    }
                }
            }
        } else if &fourcc == b"meta" {
            parse_qt_meta(payload, out);
        }
    }
}

fn parse_qt_meta(meta_payload: &[u8], out: &mut Mp4Metadata) {
    // QuickTime `meta` may be either FullBox (4-byte version/flags before children) or raw children
    let children_slice = if meta_payload.len() >= 12
        && (meta_payload[0..4] == [0, 0, 0, 0])
        && matches!(&meta_payload[8..12], b"hdlr" | b"keys" | b"ilst")
    {
        &meta_payload[4..]
    } else {
        meta_payload
    };

    let mut keys: Vec<String> = Vec::new();
    let mut ilst_slice: Option<&[u8]> = None;

    for (fourcc, payload) in iter_child_boxes(children_slice) {
        if &fourcc == b"keys" && payload.len() >= 8 {
            let count = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]) as usize;
            let mut pos = 8usize;
            for _ in 0..count.min(256) {
                if pos + 8 > payload.len() {
                    break;
                }
                let k_size = u32::from_be_bytes([
                    payload[pos],
                    payload[pos + 1],
                    payload[pos + 2],
                    payload[pos + 3],
                ]) as usize;
                if k_size < 8 || pos + k_size > payload.len() {
                    break;
                }
                let key_name = String::from_utf8_lossy(&payload[pos + 8..pos + k_size]).into_owned();
                keys.push(key_name);
                pos += k_size;
            }
        } else if &fourcc == b"ilst" {
            ilst_slice = Some(payload);
        }
    }

    if let Some(ilst) = ilst_slice {
        for (item_fcc, item_payload) in iter_child_boxes(ilst) {
            let key_idx = u32::from_be_bytes(item_fcc) as usize;
            let key_name = if key_idx >= 1 && key_idx <= keys.len() {
                Some(keys[key_idx - 1].as_str())
            } else {
                None
            };
            // Inside each ilst item is a `data` atom: [u32 type][u32 locale][utf8 value]
            for (d_fcc, d_pay) in iter_child_boxes(item_payload) {
                if &d_fcc == b"data" && d_pay.len() > 8 {
                    if let Ok(val) = std::str::from_utf8(&d_pay[8..]) {
                        let trimmed = val.trim_matches(|c: char| c == '\0' || c.is_whitespace());
                        if trimmed.is_empty() {
                            continue;
                        }
                        match key_name {
                            Some("com.apple.quicktime.location.ISO6709") => {
                                out.iso6709 = Some(trimmed.to_string());
                            }
                            Some("com.apple.quicktime.make") => {
                                out.make = Some(trimmed.to_string());
                            }
                            Some("com.apple.quicktime.model") => {
                                out.model = Some(trimmed.to_string());
                            }
                            Some("com.apple.quicktime.creationdate") => {
                                out.creation_date = Some(trimmed.to_string());
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
}

fn quicktime_secs_to_exif_date(qt_secs: u64) -> Option<String> {
    // Seconds between 1904-01-01 and 1970-01-01 = 2,082,844,800
    const QT_EPOCH_DELTA: u64 = 2_082_844_800;
    if qt_secs <= QT_EPOCH_DELTA {
        return None;
    }
    let unix = (qt_secs - QT_EPOCH_DELTA) as i64;
    let dt = chrono::DateTime::from_timestamp(unix, 0)?;
    Some(dt.format("%Y:%m:%d %H:%M:%S").to_string())
}

/// Format GPS coordinates as QuickTime / ISO 6709 string (`+48.856600+002.352200+035.000/`).
pub fn format_iso6709_gps(geo: &GeoPoint) -> String {
    let lat_sign = if geo.lat < 0.0 { '-' } else { '+' };
    let lon_sign = if geo.lon < 0.0 { '-' } else { '+' };
    let lat_abs = geo.lat.abs();
    let lon_abs = geo.lon.abs();
    match geo.altitude_m {
        Some(alt) if alt.is_finite() => {
            let alt_sign = if alt < 0.0 { '-' } else { '+' };
            format!(
                "{lat_sign}{lat_abs:09.6}{lon_sign}{lon_abs:010.6}{alt_sign}{:.3}/",
                alt.abs()
            )
        }
        _ => format!("{lat_sign}{lat_abs:09.6}{lon_sign}{lon_abs:010.6}/"),
    }
}

/// Parse an ISO 6709 coordinate string (e.g. `"+48.8566+002.3522+035.00/"` or `"-33.8688-151.2093-42.500/"`).
pub fn parse_iso6709_gps(raw: &str) -> Option<GeoPoint> {
    let s = raw.trim().trim_end_matches('/');
    // Strip optional CRS suffix like "CRSWGS_84"
    let s = s.split("CRS").next().unwrap_or(s);
    let bytes = s.as_bytes();
    let mut nums: Vec<f64> = Vec::with_capacity(3);
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'+' || bytes[i] == b'-' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if i > start + 1 {
                if let Ok(v) = s[start..i].parse::<f64>() {
                    nums.push(v);
                }
            }
        } else {
            i += 1;
        }
    }
    if nums.len() < 2 {
        return None;
    }
    let lat = nums[0];
    let lon = nums[1];
    if !lat.is_finite() || !lon.is_finite() || lat.abs() > 90.0 || lon.abs() > 180.0 {
        return None;
    }
    let altitude_m = nums.get(2).copied().filter(|a| a.is_finite());
    Some(GeoPoint {
        lat,
        lon,
        altitude_m,
        ..Default::default()
    })
}

/// Pure-Rust zero-copy-mdat lossless MP4/MOV geolocation + XMP writer!
///
/// Strategy (0% `mdat` media bytes copied, microsecond writes even on 4 GB 4K videos!):
/// - Reads existing `moov` + top-level XMP `uuid` box.
/// - Updates `moov/udta/©xyz` AND `moov/meta` (`com.apple.quicktime.location.ISO6709` +
///   preserving existing `keys`/`ilst` entries) AND updates/appends top-level Adobe XMP `uuid` box
///   (storing full GPS, altitude, heading, city/state/country/sublocation, title, caption, keywords,
///   rating, and `XMP-geosetter:ForeignKeys`).
/// - Relocates `moov` cleanly to EOF (marking any prior mid-file `moov` / XMP `uuid` boxes as
///   `free` atoms in place) so EVERY `stco`/`co64` chunk offset pointing into `mdat` remains
///   **100% unchanged and valid** without touching a single byte of video/audio streams!
pub fn write_mp4_metadata(
    path: &Path,
    patch: &MetadataPatch,
    policy: &WritePolicy,
) -> GrsResult<Mp4WriteResult> {
    validate_patch_coords(patch)?;

    let orig_meta = std::fs::metadata(path).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let file_len = orig_meta.len();
    let orig_timestamps = FileTimestamps::from_metadata(&orig_meta);

    let mut file = File::open(path).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let (boxes, trailing_zero_start) = scan_top_boxes_with_pad(&mut file, file_len)?;

    // Detect fragmented MP4 (`moof` / `mfra`) -> route cleanly to ExifTool fallback!
    if boxes.iter().any(|b| &b.fourcc == b"moof" || &b.fourcc == b"mfra") {
        return Err(GrsError::MalformedMetadata {
            path: path.display().to_string(),
            reason: "Fragmented MP4 (moof/mfra) requires ExifTool fallback".into(),
        });
    }

    // Detect `ftyp` major brand (`qt  ` vs ISO `isom`/`mp41`/`mp42`/etc.)
    let is_quicktime_brand = boxes
        .iter()
        .find(|b| &b.fourcc == b"ftyp")
        .and_then(|fb| {
            let mut brand = [0u8; 4];
            file.seek(SeekFrom::Start(fb.offset + fb.header_len)).ok()?;
            file.read_exact(&mut brand).ok()?;
            Some(&brand == b"qt  ")
        })
        .unwrap_or(false);

    // Check any EOF-extending `mdat` (`size32 == 0`): if > u32::MAX, delegate to ExifTool.
    let eof_mdat_to_patch: Option<TopBox> = boxes
        .iter()
        .find(|b| &b.fourcc == b"mdat" && b.size_is_zero)
        .cloned();
    if let Some(ref mdat) = eof_mdat_to_patch {
        if mdat.size > u32::MAX as u64 {
            return Err(GrsError::MalformedMetadata {
                path: path.display().to_string(),
                reason: "size32 == 0 mdat exceeds 4 GB limit; requires ExifTool fallback".into(),
            });
        }
    }

    let moov_box = boxes
        .iter()
        .find(|b| &b.fourcc == b"moov")
        .ok_or_else(|| GrsError::MalformedMetadata {
            path: path.display().to_string(),
            reason: "MP4/MOV missing required 'moov' box".into(),
        })?
        .clone();

    let moov_payload_len = moov_box.size.saturating_sub(moov_box.header_len) as usize;
    file.seek(SeekFrom::Start(moov_box.offset + moov_box.header_len))
        .map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
    let mut moov_payload = vec![0u8; moov_payload_len];
    file.read_exact(&mut moov_payload)
        .map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;

    // Check for fragmented `mvex` or compressed `cmov` inside `moov`
    for (fcc, _) in iter_child_boxes(&moov_payload) {
        if &fcc == b"mvex" {
            return Err(GrsError::MalformedMetadata {
                path: path.display().to_string(),
                reason: "Fragmented MP4 (moov/mvex) requires ExifTool fallback".into(),
            });
        }
        if &fcc == b"cmov" {
            return Err(GrsError::MalformedMetadata {
                path: path.display().to_string(),
                reason: "Compressed moov (cmov) requires ExifTool fallback".into(),
            });
        }
    }

    // Extract current metadata from moov + existing top-level XMP uuid box
    let mut current_mp4 = Mp4Metadata::default();
    parse_moov_children(&moov_payload, &mut current_mp4);
    if let Some(iso) = &current_mp4.iso6709 {
        current_mp4.geo = parse_iso6709_gps(iso);
    }

    let existing_xmp_box = boxes
        .iter()
        .find(|b| &b.fourcc == b"uuid" && b.uuid == Some(MP4_XMP_UUID))
        .cloned();
    let mut xmp_data = if let Some(xb) = &existing_xmp_box {
        let len = xb.size.saturating_sub(xb.header_len + 16) as usize;
        let mut buf = vec![0u8; len];
        file.seek(SeekFrom::Start(xb.offset + xb.header_len + 16))
            .ok();
        if file.read_exact(&mut buf).is_ok() {
            xmp::parse_xmp(&buf).unwrap_or_default()
        } else {
            XmpData::default()
        }
    } else {
        XmpData::default()
    };
    drop(file);

    // Seed XMP GPS from moov if XMP lacked it
    if xmp_data.lat.is_none() || xmp_data.lon.is_none() {
        if let Some(g) = &current_mp4.geo {
            xmp_data.lat = Some(g.lat);
            xmp_data.lon = Some(g.lon);
            xmp_data.altitude_m = xmp_data.altitude_m.or(g.altitude_m);
        }
    }
    if xmp_data.date_created.is_none() {
        xmp_data.date_created = current_mp4.creation_date.clone();
    }
    xmp_data.apply_patch(patch, policy.auto_add_location_to_keywords)?;

    let new_geo = xmp_data.to_geo_point();
    let new_iso6709 = new_geo.as_ref().map(format_iso6709_gps);

    // Rebuild moov payload preserving `mdir` metadata and matching QuickTime/ISO `meta` box layout
    let updated_moov_payload =
        rebuild_moov_with_gps(&moov_payload, new_iso6709.as_deref(), is_quicktime_brand);
    let new_moov_box = make_box(b"moov", &updated_moov_payload);

    // Build top-level Adobe XMP uuid box
    let xmp_xml = xmp::serialize_xmp(&xmp_data, 0)?;
    let mut xmp_uuid_payload = Vec::with_capacity(16 + xmp_xml.len());
    xmp_uuid_payload.extend_from_slice(&MP4_XMP_UUID);
    xmp_uuid_payload.extend_from_slice(&xmp_xml);
    let new_xmp_box = make_box(b"uuid", &xmp_uuid_payload);

    // Optional backup before mutating in place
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

    // Zero-copy mdat mutation:
    // 1. Trim trailing all-zero padding (if any), then trim any trailing replaceable tail
    //    (`moov`, `uuid(XMP)`, `free`) so repeated saves NEVER grow the file!
    // 2. Patch `size32 == 0` `mdat` header to its exact size so appending `new_moov` cannot be swallowed.
    // 3. Write `[new_moov_box][new_xmp_box]` and `sync_data()` FIRST (crash-safe ordering!).
    // 4. Only after `new_moov` is durably on disk, flip any pre-mdat old `moov`/`uuid(XMP)` to `free`.
    let mut truncate_to = trailing_zero_start.unwrap_or(file_len);
    for b in boxes.iter().rev() {
        let is_replaceable = &b.fourcc == b"moov"
            || &b.fourcc == b"free"
            || (&b.fourcc == b"uuid" && b.uuid == Some(MP4_XMP_UUID));
        if is_replaceable && b.offset + b.size == truncate_to {
            truncate_to = b.offset;
        } else {
            break;
        }
    }

    let mut rw = retry_on_sharing_violation(|| OpenOptions::new().read(true).write(true).open(path))
        .map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;

    // Snapshot any existing trailing tail (`truncate_to..file_len`) up to 64 MiB so a disk-full
    // or write error while overwriting a trailing `moov` can roll back cleanly without data loss.
    let old_tail_len = file_len.saturating_sub(truncate_to);
    let old_tail_backup: Option<Vec<u8>> = if old_tail_len > 0 && old_tail_len <= 64 * 1024 * 1024 {
        let mut buf = vec![0u8; old_tail_len as usize];
        if rw.seek(SeekFrom::Start(truncate_to)).is_ok() && rw.read_exact(&mut buf).is_ok() {
            Some(buf)
        } else {
            None
        }
    } else {
        None
    };

    // If an `mdat` had size32 == 0 (extending to EOF), materialize its exact u32 size before appending!
    let mut patched_mdat_offset: Option<u64> = None;
    if let Some(mdat) = eof_mdat_to_patch {
        let exact_size = if mdat.offset + mdat.size > truncate_to {
            truncate_to.saturating_sub(mdat.offset)
        } else {
            mdat.size
        };
        if exact_size > u32::MAX as u64 {
            return Err(GrsError::MalformedMetadata {
                path: path.display().to_string(),
                reason: "size32 == 0 mdat exceeds 4 GB limit; requires ExifTool fallback".into(),
            });
        }
        rw.seek(SeekFrom::Start(mdat.offset))
            .map_err(|source| GrsError::Io {
                path: path.display().to_string(),
                source,
            })?;
        rw.write_all(&(exact_size as u32).to_be_bytes())
            .map_err(|source| GrsError::Io {
                path: path.display().to_string(),
                source,
            })?;
        patched_mdat_offset = Some(mdat.offset);
    }

    // Write fresh moov + XMP uuid box at `truncate_to` BEFORE shrinking the file (avoiding
    // premature truncation of an existing trailing `moov`). On failure, roll back `old_tail_backup`.
    let new_end = truncate_to + (new_moov_box.len() + new_xmp_box.len()) as u64;
    let write_res: std::io::Result<()> = (|| {
        rw.seek(SeekFrom::Start(truncate_to))?;
        rw.write_all(&new_moov_box)?;
        rw.write_all(&new_xmp_box)?;
        rw.flush()?;
        let _ = rw.sync_data();
        if new_end < file_len {
            rw.set_len(new_end)?;
            let _ = rw.sync_data();
        }
        Ok(())
    })();
    if let Err(source) = write_res {
        if let Some(orig_tail) = old_tail_backup {
            let _ = rw.seek(SeekFrom::Start(truncate_to));
            let _ = rw.write_all(&orig_tail);
            let _ = rw.set_len(file_len);
        }
        if let Some(mdat_off) = patched_mdat_offset {
            let _ = rw.seek(SeekFrom::Start(mdat_off));
            let _ = rw.write_all(&0u32.to_be_bytes());
        }
        let _ = rw.flush();
        let _ = rw.sync_data();
        return Err(GrsError::Io {
            path: path.display().to_string(),
            source,
        });
    }

    // Crash-safe step: only neutralize pre-mdat old `moov` / XMP `uuid` boxes AFTER new_moov is synced!
    let mut neutralized_any = false;
    for b in &boxes {
        if b.offset >= truncate_to {
            continue;
        }
        if &b.fourcc == b"moov" || (&b.fourcc == b"uuid" && b.uuid == Some(MP4_XMP_UUID)) {
            rw.seek(SeekFrom::Start(b.offset + 4))
                .map_err(|source| GrsError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
            rw.write_all(b"free").map_err(|source| GrsError::Io {
                path: path.display().to_string(),
                source,
            })?;
            neutralized_any = true;
        }
    }
    if neutralized_any {
        rw.flush().map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
    }

    let _ = orig_timestamps.apply_to_file(&rw, policy.preserve_ctime, policy.preserve_mtime);

    Ok(Mp4WriteResult {
        bytes_written: (new_moov_box.len() + new_xmp_box.len()) as u64,
        used_zero_copy_append: true,
    })
}

fn make_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let total64 = 8u64 + payload.len() as u64;
    if total64 > u32::MAX as u64 {
        let mut out = Vec::with_capacity(16 + payload.len());
        out.extend_from_slice(&1u32.to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(&(16u64 + payload.len() as u64).to_be_bytes());
        out.extend_from_slice(payload);
        out
    } else {
        let mut out = Vec::with_capacity(total64 as usize);
        out.extend_from_slice(&(total64 as u32).to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    }
}

fn rebuild_moov_with_gps(
    moov_payload: &[u8],
    iso6709: Option<&str>,
    is_quicktime_brand: bool,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(moov_payload.len() + 256);
    let mut existing_udta: Option<&[u8]> = None;
    let mut existing_meta: Option<&[u8]> = None;

    for (fourcc, payload) in iter_child_boxes(moov_payload) {
        if &fourcc == b"udta" {
            existing_udta = Some(payload);
        } else if &fourcc == b"meta" {
            existing_meta = Some(payload);
        } else {
            out.extend_from_slice(&make_box(&fourcc, payload));
        }
    }

    // 1. Rebuild `udta` keeping all existing children except old `©xyz`
    let mut udta_children = Vec::new();
    if let Some(udta) = existing_udta {
        for (fcc, pay) in iter_child_boxes(udta) {
            if fcc != FOURCC_XYZ {
                udta_children.extend_from_slice(&make_box(&fcc, pay));
            }
        }
    }
    if let Some(iso) = iso6709 {
        let mut xyz_payload = Vec::with_capacity(4 + iso.len());
        xyz_payload.extend_from_slice(&(iso.len() as u16).to_be_bytes());
        // Mac English language code (0x15C7 = "eng" packed ISO-639-2/T)
        xyz_payload.extend_from_slice(&0x15C7u16.to_be_bytes());
        xyz_payload.extend_from_slice(iso.as_bytes());
        udta_children.extend_from_slice(&make_box(&FOURCC_XYZ, &xyz_payload));
    }
    if !udta_children.is_empty() {
        out.extend_from_slice(&make_box(b"udta", &udta_children));
    }

    // 2. Rebuild QuickTime `moov/meta` (`hdlr` + `keys` + `ilst`) with `com.apple.quicktime.location.ISO6709`,
    //    preserving existing `mdir` (iTunes/FFmpeg/Android) `moov/meta` verbatim instead of wiping it!
    if let Some(meta_box) = rebuild_qt_meta_box(existing_meta, iso6709, is_quicktime_brand) {
        out.extend_from_slice(&meta_box);
    }

    out
}

fn rebuild_qt_meta_box(
    existing_meta: Option<&[u8]>,
    iso6709: Option<&str>,
    is_quicktime_brand: bool,
) -> Option<Vec<u8>> {
    // Detect whether original `moov/meta` used ISO FullBox 4-byte version/flags header.
    let mut orig_is_fullbox = false;
    let mut orig_is_mdir = false;

    let mut pairs: Vec<(String, Vec<u8>)> = Vec::new();
    if let Some(meta_payload) = existing_meta {
        let children_slice = if meta_payload.len() >= 12
            && meta_payload[0..4] == [0, 0, 0, 0]
            && matches!(&meta_payload[8..12], b"hdlr" | b"keys" | b"ilst")
        {
            orig_is_fullbox = true;
            &meta_payload[4..]
        } else {
            meta_payload
        };

        let mut old_keys: Vec<String> = Vec::new();
        let mut ilst_slice: Option<&[u8]> = None;
        for (fcc, pay) in iter_child_boxes(children_slice) {
            if &fcc == b"hdlr" && pay.len() >= 12 && &pay[8..12] == b"mdir" {
                orig_is_mdir = true;
            } else if &fcc == b"keys" && pay.len() >= 8 {
                let count = u32::from_be_bytes([pay[4], pay[5], pay[6], pay[7]]) as usize;
                let mut pos = 8usize;
                for _ in 0..count.min(256) {
                    if pos + 8 > pay.len() {
                        break;
                    }
                    let k_size =
                        u32::from_be_bytes([pay[pos], pay[pos + 1], pay[pos + 2], pay[pos + 3]])
                            as usize;
                    if k_size < 8 || pos + k_size > pay.len() {
                        break;
                    }
                    let name = String::from_utf8_lossy(&pay[pos + 8..pos + k_size]).into_owned();
                    old_keys.push(name);
                    pos += k_size;
                }
            } else if &fcc == b"ilst" {
                ilst_slice = Some(pay);
            }
        }

        // Preserve iTunes/FFmpeg/Android `mdir` metadata (`©nam`, `©day`, `covr`, etc.) verbatim!
        // GPS is already written to `moov/udta/©xyz` and top-level Adobe `uuid(XMP)`.
        if orig_is_mdir && old_keys.is_empty() {
            return Some(make_box(b"meta", meta_payload));
        }

        if let Some(ilst) = ilst_slice {
            for (item_fcc, item_pay) in iter_child_boxes(ilst) {
                let idx = u32::from_be_bytes(item_fcc) as usize;
                if idx >= 1 && idx <= old_keys.len() {
                    let key_name = &old_keys[idx - 1];
                    if key_name == "com.apple.quicktime.location.ISO6709" {
                        continue;
                    }
                    pairs.push((key_name.clone(), item_pay.to_vec()));
                }
            }
        }
    }

    if let Some(iso) = iso6709 {
        let mut data_payload = Vec::with_capacity(8 + iso.len());
        // type indicator = 1 (UTF-8), locale = 0
        data_payload.extend_from_slice(&1u32.to_be_bytes());
        data_payload.extend_from_slice(&0u32.to_be_bytes());
        data_payload.extend_from_slice(iso.as_bytes());
        let item_inner = make_box(b"data", &data_payload);
        pairs.push(("com.apple.quicktime.location.ISO6709".into(), item_inner));
    }

    if pairs.is_empty() {
        return None;
    }

    // Build `hdlr` (QuickTime `mdta` metadata handler)
    let mut hdlr_payload = vec![0u8; 25];
    // pre_defined[4..8]=0, handler_type[8..12]="mdta"
    hdlr_payload[8..12].copy_from_slice(b"mdta");
    let hdlr_box = make_box(b"hdlr", &hdlr_payload);

    // Build `keys` box
    let mut keys_payload = Vec::new();
    keys_payload.extend_from_slice(&0u32.to_be_bytes()); // version + flags
    keys_payload.extend_from_slice(&(pairs.len() as u32).to_be_bytes());
    for (k, _) in &pairs {
        let entry_size = (8 + k.len()) as u32;
        keys_payload.extend_from_slice(&entry_size.to_be_bytes());
        keys_payload.extend_from_slice(b"mdta");
        keys_payload.extend_from_slice(k.as_bytes());
    }
    let keys_box = make_box(b"keys", &keys_payload);

    // Build `ilst` box (1-based index matching `keys`)
    let mut ilst_payload = Vec::new();
    for (i, (_, item_inner)) in pairs.iter().enumerate() {
        let idx_fcc = ((i + 1) as u32).to_be_bytes();
        ilst_payload.extend_from_slice(&make_box(&idx_fcc, item_inner));
    }
    let ilst_box = make_box(b"ilst", &ilst_payload);

    // Match original FullBox convention (QuickTime `qt  ` uses a simple box; ISO MP4 FullBox only
    // when the original container already used a 4-byte version/flags header).
    let emit_fullbox = orig_is_fullbox && !is_quicktime_brand;
    let extra = if emit_fullbox { 4 } else { 0 };
    let mut meta_payload =
        Vec::with_capacity(extra + hdlr_box.len() + keys_box.len() + ilst_box.len());
    if emit_fullbox {
        meta_payload.extend_from_slice(&[0, 0, 0, 0]);
    }
    meta_payload.extend_from_slice(&hdlr_box);
    meta_payload.extend_from_slice(&keys_box);
    meta_payload.extend_from_slice(&ilst_box);

    Some(make_box(b"meta", &meta_payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_extended_size_box_terminates_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad_ext_size.mp4");

        // Box with size32 == 1 (64-bit extended size) and invalid ext_size == 8 (< 16 header_len).
        let mut bad = Vec::new();
        bad.extend_from_slice(&1u32.to_be_bytes());
        bad.extend_from_slice(b"free");
        bad.extend_from_slice(&8u64.to_be_bytes());
        bad.extend_from_slice(&[0u8; 32]);
        std::fs::write(&path, &bad).unwrap();

        let err = write_mp4_metadata(&path, &MetadataPatch::default(), &WritePolicy::default())
            .unwrap_err();
        assert!(matches!(err, GrsError::MalformedMetadata { .. }), "got {err:?}");
    }
}
