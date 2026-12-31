use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use chrono::Utc;
use grs_core::{
    apply_metadata_batch, discover_exiftool, extract_jpeg_entropy_slice, read_photo_metadata,
    scan_directory, sync_buddy_files, BuddySyncDirection, BuddySyncOptions, CameraInfo,
    EditorialInfo, ExifToolPool, ExifToolPoolConfig, FieldPatch, GeoPoint, HeadingRef,
    JpegWriteMode, LocationInfo, MetadataPatch, MetadataWriteJob, PhotoFormat, PhotoRecord,
    RawWriteMode, WritePolicy,
};
use grs_geo::{
    cluster_viewport, load_tracks, simplify_track, sync_photos_to_tracks, BBox, ClusterOptions,
    GeoPin, OfflineGeocoder, SrtmElevationProvider, TrackSyncOptions, SRTM3_SAMPLES,
};
use grs_index::{CatalogDb, CatalogFilter, FileStat, GpsFilter, SortField};
use grs_thumb::{ThumbEngine, ThumbOrigin, ThumbVariant};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ExtendedColorType, ImageFormat};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::corpus::{validate_file_with_exiftool, ExifToolValidationSample};

pub const GEOSETTER_EXIFTOOL_PATH: &str = r"C:\Program Files (x86)\GeoSetter\tools\exiftool.exe";
pub const GEOSETTER_EXIFTOOL_CONFIG: &str =
    r"C:\Program Files (x86)\GeoSetter\tools\.ExifTool_config";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchmarkEnvironment {
    pub timestamp_utc: String,
    pub build_profile: String,
    pub os: String,
    pub arch: String,
    pub logical_cpus: usize,
    pub geosetter_exiftool_path: Option<String>,
    pub geosetter_exiftool_version: Option<String>,
    pub modern_exiftool_path: Option<String>,
    pub modern_exiftool_version: Option<String>,
    pub corpus_dir: String,
    pub corpus_summary: CorpusDiskSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorpusDiskSummary {
    pub heavy_jpegs_count: usize,
    pub heavy_jpegs_bytes: u64,
    pub ultra_jpegs_count: usize,
    pub ultra_jpegs_bytes: u64,
    pub heavy_raws_count: usize,
    pub heavy_raws_bytes: u64,
    pub heavy_pngs_count: usize,
    pub heavy_pngs_bytes: u64,
    pub heavy_mp4s_count: usize,
    pub heavy_mp4s_bytes: u64,
    pub flat_tree_photos_count: usize,
    pub flat_tree_bytes: u64,
    pub tracks_count: usize,
    pub total_heavy_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeoSetterTagContractCheck {
    pub executed: bool,
    pub grs_to_geosetter_foreign_keys_matched: bool,
    pub grs_to_geosetter_gps_matched: bool,
    pub grs_to_geosetter_makernotes_intact: bool,
    pub geosetter_to_grs_foreign_keys_matched: bool,
    pub exiftool_13_validate: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanTimingRow {
    pub engine: String,
    pub files: usize,
    pub total_mb: f64,
    pub wall_ms: f64,
    pub files_per_sec: f64,
    pub effective_mb_per_sec: f64,
    pub warnings: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThumbCategoryTiming {
    pub category: String,
    pub files: usize,
    pub wall_ms: f64,
    pub thumbs_per_sec: f64,
    pub origin_ifd1: usize,
    pub origin_raw_preview: usize,
    pub origin_full_decode: usize,
    pub origin_cache_disk: usize,
    pub origin_cache_ram: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct B1Results {
    pub heavy_scan_220: Vec<ScanTimingRow>,
    pub flat_tree_scan_1000: Vec<ScanTimingRow>,
    pub thumb_single_thread_baseline_grid: ThumbCategoryTiming,
    pub thumb_single_thread_by_category: Vec<ThumbCategoryTiming>,
    pub thumb_grs_cold_grid: ThumbCategoryTiming,
    pub thumb_grs_cold_grid_by_category: Vec<ThumbCategoryTiming>,
    pub thumb_grs_cold_preview: ThumbCategoryTiming,
    pub thumb_grs_warm_disk_grid: ThumbCategoryTiming,
    pub thumb_grs_warm_ram_grid: ThumbCategoryTiming,
    pub speedup_heavy_scan_vs_et1096: Option<f64>,
    pub speedup_heavy_scan_vs_et1372_cold: Option<f64>,
    pub speedup_heavy_scan_vs_et1372_warm: Option<f64>,
    pub speedup_flat_scan_vs_et1096: Option<f64>,
    pub speedup_thumb_cold_grid_vs_baseline: f64,
    pub speedup_thumb_warm_disk_vs_baseline: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LatencyDistribution {
    pub label: String,
    pub count: usize,
    pub total_wall_ms: f64,
    pub sustained_fps: f64,
    pub min_ms: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    pub mean_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct B2Results {
    pub cold_sequential_preview_1920: LatencyDistribution,
    pub cold_by_class: Vec<LatencyDistribution>,
    pub warm_disk_cache_preview_1920: LatencyDistribution,
    pub warm_ram_cache_preview_1920: LatencyDistribution,
    pub parallel_12t_preview_prewarm_100: LatencyDistribution,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct B3Results {
    pub flat_1000_cold_scan_ms: f64,
    pub flat_1000_sqlite_upsert_ms: f64,
    pub flat_1000_warm_walk_stat_ms: f64,
    pub flat_1000_warm_delta_plan_ms: f64,
    pub flat_1000_warm_query_all_ms: f64,
    pub flat_1000_warm_total_reopen_ms: f64,
    pub flat_1000_speedup_vs_et1096_rescan: Option<f64>,
    pub flat_1000_multifacet_filter_ms: f64,
    pub flat_1000_multifacet_hits: usize,
    pub flat_1000_nearby_50km_ms: f64,
    pub flat_1000_nearby_hits: usize,
    pub scale_10k_upsert_ms: f64,
    pub scale_10k_warm_delta_plan_ms: f64,
    pub scale_10k_warm_reload_folder_ms: f64,
    pub scale_10k_multifacet_filter_ms: f64,
    pub scale_10k_multifacet_hits: usize,
    pub scale_10k_rtree_bbox_pins_ms: f64,
    pub scale_10k_rtree_bbox_hits: usize,
    pub scale_10k_rtree_nearby_50km_ms: f64,
    pub scale_10k_rtree_nearby_hits: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WriteBenchmarkRow {
    pub engine: String,
    pub mode_note: String,
    pub measured_files: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub wall_ms: f64,
    pub projected_100_files_ms: Option<f64>,
    pub files_per_sec: f64,
    pub mb_written_to_disk: f64,
    pub disk_write_mb_per_sec: f64,
    pub entropy_sos_eoi_verified: Option<usize>,
    pub validation_samples: Vec<ExifToolValidationSample>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct B4Results {
    pub jpeg_100x24mp: Vec<WriteBenchmarkRow>,
    pub raw_100x27mb_dng: Vec<WriteBenchmarkRow>,
    pub png_50x4k: Vec<WriteBenchmarkRow>,
    pub mp4_20x10mb: Vec<WriteBenchmarkRow>,
    pub speedup_jpeg_splice_vs_et1096_batch: Option<f64>,
    pub speedup_jpeg_inplace_xmp_vs_et1096_batch: Option<f64>,
    pub speedup_raw_sidecar_vs_et1096_embedded: Option<f64>,
    pub nvme_write_reduction_raw_sidecar_x: Option<f64>,
    pub speedup_png_grs_vs_et1096_batch: Option<f64>,
    pub speedup_mp4_grs_vs_et1096_batch: Option<f64>,
    pub speedup_mp4_grs_vs_et1372_stay_open: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct B5Results {
    pub track_files: usize,
    pub total_track_points: usize,
    pub gpx_parse_ms: f64,
    pub gpx_points_per_sec: f64,
    pub douglas_peucker_ms: f64,
    pub simplified_points: usize,
    pub reduction_ratio: f64,
    pub photos_synced_total: usize,
    pub photos_matched: usize,
    pub photos_interpolated: usize,
    pub sync_ms: f64,
    pub sync_photos_per_sec: f64,
    pub cluster_50k_zoom3_ms: f64,
    pub cluster_50k_zoom3_clusters: usize,
    pub cluster_50k_zoom8_ms: f64,
    pub cluster_50k_zoom8_clusters: usize,
    pub geosetter_max_visible_points_cap: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpProbeSample {
    pub url: String,
    pub ok: bool,
    pub latency_ms: f64,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct B6Results {
    pub geonames_city_count: usize,
    pub geonames_tsv_build_ms: f64,
    pub grsgeo_cache_bytes: u64,
    pub grsgeo_cache_load_ms: f64,
    pub reverse_geocode_200_seq_ms: f64,
    pub reverse_geocode_seq_us_per_query: f64,
    pub reverse_geocode_200_batch_12t_ms: f64,
    pub reverse_geocode_batch_us_per_query: f64,
    pub reverse_geocode_hits: usize,
    pub sample_cities: Vec<String>,
    pub elevation_200_geonames_fallback_ms: f64,
    pub elevation_200_srtm3_mmap_ms: f64,
    pub elevation_srtm3_us_per_query: f64,
    pub http_online_probe: Vec<HttpProbeSample>,
    pub buddy_pairs_total: usize,
    pub buddy_pairs_matched: usize,
    pub buddy_files_updated: usize,
    pub buddy_files_failed: usize,
    pub buddy_sync_ms: f64,
    pub buddy_pairs_per_sec: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FullBenchmarkReport {
    pub environment: BenchmarkEnvironment,
    pub geosetter_tag_contract: GeoSetterTagContractCheck,
    pub b1: B1Results,
    pub b2: B2Results,
    pub b3: B3Results,
    pub b4: B4Results,
    pub b5: B5Results,
    pub b6: B6Results,
    pub total_benchmark_wall_ms: u64,
}

// ============================================================================
// Helpers
// ============================================================================

fn collect_by_ext(dir: &Path, ext_lower: &str) -> Vec<PathBuf> {
    if !dir.is_dir() {
        return Vec::new();
    }
    let mut paths: Vec<PathBuf> = WalkDir::new(dir)
        .max_depth(1)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .filter(|p| {
            p.extension()
                .and_then(|s| s.to_str())
                .is_some_and(|x| x.eq_ignore_ascii_case(ext_lower))
        })
        .collect();
    paths.sort();
    paths
}

/// Stream-hash all PNG `IDAT` chunk payloads via `blake3` to prove 0% pixel modification.
fn hash_png_idat_chunks(path: &Path) -> Result<blake3::Hash> {
    let mut f = File::open(path)?;
    let mut sig = [0u8; 8];
    f.read_exact(&mut sig)?;
    if sig != [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        bail!("Invalid PNG signature: {}", path.display());
    }
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let mut hdr = [0u8; 8];
        if f.read_exact(&mut hdr).is_err() {
            break;
        }
        let len = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
        let kind = &hdr[4..8];
        if kind == b"IDAT" {
            let mut left = len;
            while left > 0 {
                let n = left.min(buf.len());
                f.read_exact(&mut buf[..n])?;
                hasher.update(&buf[..n]);
                left -= n;
            }
            // skip CRC32
            f.seek(SeekFrom::Current(4))?;
        } else {
            f.seek(SeekFrom::Current(len as i64 + 4))?;
        }
        if kind == b"IEND" {
            break;
        }
    }
    Ok(hasher.finalize())
}

/// Stream-hash the ISO BMFF `mdat` payload of an MP4 file via `blake3` to prove 0% media modification.
fn hash_mp4_mdat_payload(path: &Path) -> Result<blake3::Hash> {
    let mut f = File::open(path)?;
    let file_len = f.metadata()?.len();
    let mut pos = 0u64;
    let mut buf = vec![0u8; 256 * 1024];
    while pos + 8 <= file_len {
        f.seek(SeekFrom::Start(pos))?;
        let mut hdr = [0u8; 8];
        f.read_exact(&mut hdr)?;
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let kind = &hdr[4..8];
        let (header_len, box_size) = if size32 == 1 {
            let mut ext = [0u8; 8];
            f.read_exact(&mut ext)?;
            (16u64, u64::from_be_bytes(ext))
        } else if size32 == 0 {
            (8u64, file_len.saturating_sub(pos))
        } else {
            (8u64, size32)
        };
        if box_size < header_len || pos + box_size > file_len {
            break;
        }
        if kind == b"mdat" {
            let mut hasher = blake3::Hasher::new();
            let mut left = (box_size - header_len) as usize;
            while left > 0 {
                let n = left.min(buf.len());
                f.read_exact(&mut buf[..n])?;
                hasher.update(&buf[..n]);
                left -= n;
            }
            return Ok(hasher.finalize());
        }
        pos += box_size;
    }
    bail!("No mdat box found in MP4 {}", path.display())
}

fn b4_mp4_exiftool_write_args() -> Vec<String> {
    vec![
        "-charset".into(),
        "exif=utf8".into(),
        "-charset".into(),
        "xmp=utf8".into(),
        "-overwrite_original".into(),
        "-P".into(),
        "-Keys:GPSCoordinates=46.519700, 6.632300, 495.5".into(),
        "-UserData:GPSCoordinates=46.519700, 6.632300, 495.5".into(),
        "-XMP-exif:GPSLatitude=46,31.182000N".into(),
        "-XMP-exif:GPSLongitude=6,37.938000E".into(),
        "-XMP-exif:GPSAltitude=495.500".into(),
        "-XMP-photoshop:City=Lausanne".into(),
        "-XMP-photoshop:Country=Switzerland".into(),
    ]
}

fn collect_photos(dir: &Path, recursive: bool) -> Vec<PathBuf> {
    let walker = if recursive {
        WalkDir::new(dir)
    } else {
        WalkDir::new(dir).max_depth(1)
    };
    let mut paths: Vec<PathBuf> = walker
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .filter(|p| PhotoFormat::from_path(p).is_some())
        .collect();
    paths.sort();
    paths
}

fn sum_file_bytes(paths: &[PathBuf]) -> u64 {
    paths
        .iter()
        .filter_map(|p| fs::metadata(p).ok().map(|m| m.len()))
        .sum()
}

fn probe_exiftool_version(exe: &Path) -> Option<String> {
    if !exe.is_file() {
        return None;
    }
    let out = Command::new(exe).arg("-ver").output().ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

fn standard_scan_exiftool_args() -> Vec<String> {
    [
        "-r",
        "-q",
        "-q",
        "-j",
        "-n",
        "-ext",
        "jpg",
        "-ext",
        "dng",
        "-FileName",
        "-Directory",
        "-FileSize",
        "-Make",
        "-Model",
        "-LensModel",
        "-FocalLength",
        "-FocalLengthIn35mmFormat",
        "-FNumber",
        "-ExposureTime",
        "-ISO",
        "-Orientation",
        "-ImageWidth",
        "-ImageHeight",
        "-DateTimeOriginal",
        "-CreateDate",
        "-OffsetTimeOriginal",
        "-GPSLatitude",
        "-GPSLongitude",
        "-GPSAltitude",
        "-GPSImgDirection",
        "-GPSImgDirectionRef",
        "-Sub-location",
        "-Location",
        "-City",
        "-State",
        "-Province-State",
        "-Country",
        "-Country-PrimaryLocationName",
        "-CountryCode",
        "-Country-PrimaryLocationCode",
        "-Title",
        "-ObjectName",
        "-Description",
        "-Caption-Abstract",
        "-Keywords",
        "-Subject",
        "-Rating",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect()
}

fn run_exiftool_cold_scan(
    exe: &Path,
    engine_label: &str,
    dirs: &[PathBuf],
    expected_files: usize,
    total_bytes: u64,
) -> Result<ScanTimingRow> {
    let started = Instant::now();
    let mut child = Command::new(exe)
        .args(["-charset", "filename=utf8", "-@", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn {}", exe.display()))?;

    {
        let stdin = child.stdin.as_mut().context("exiftool stdin")?;
        for arg in standard_scan_exiftool_args() {
            writeln!(stdin, "{arg}")?;
        }
        for d in dirs {
            writeln!(stdin, "{}", d.display())?;
        }
    }

    let out = child.wait_with_output()?;
    let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
    if !out.status.success() {
        bail!(
            "{engine_label} scan failed (status={:?}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let parsed: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let scanned_files = if parsed.is_empty() {
        expected_files
    } else {
        parsed.len()
    };
    let total_mb = total_bytes as f64 / (1024.0 * 1024.0);
    let secs = (wall_ms / 1000.0).max(1e-9);
    Ok(ScanTimingRow {
        engine: engine_label.into(),
        files: scanned_files,
        total_mb,
        wall_ms,
        files_per_sec: scanned_files as f64 / secs,
        effective_mb_per_sec: total_mb / secs,
        warnings: 0,
    })
}

fn run_exiftool_stay_open_scan(
    pool: &ExifToolPool,
    engine_label: &str,
    dirs: &[PathBuf],
    expected_files: usize,
    total_bytes: u64,
) -> Result<ScanTimingRow> {
    let mut args = standard_scan_exiftool_args();
    for d in dirs {
        args.push(d.to_string_lossy().into_owned());
    }
    let started = Instant::now();
    let out = pool.execute(&args)?;
    let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
    let parsed: Vec<serde_json::Value> = serde_json::from_str(&out.stdout).unwrap_or_default();
    let scanned_files = if parsed.is_empty() {
        expected_files
    } else {
        parsed.len()
    };
    let total_mb = total_bytes as f64 / (1024.0 * 1024.0);
    let secs = (wall_ms / 1000.0).max(1e-9);
    Ok(ScanTimingRow {
        engine: engine_label.into(),
        files: scanned_files,
        total_mb,
        wall_ms,
        files_per_sec: scanned_files as f64 / secs,
        effective_mb_per_sec: total_mb / secs,
        warnings: 0,
    })
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn build_latency_dist(label: &str, samples_ms: &[f64], total_wall_ms: f64) -> LatencyDistribution {
    let mut sorted = samples_ms.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let count = sorted.len();
    let mean_ms = if count > 0 {
        sorted.iter().sum::<f64>() / count as f64
    } else {
        0.0
    };
    let sustained_fps = if total_wall_ms > 0.0 {
        count as f64 / (total_wall_ms / 1000.0)
    } else {
        0.0
    };
    LatencyDistribution {
        label: label.into(),
        count,
        total_wall_ms,
        sustained_fps,
        min_ms: sorted.first().copied().unwrap_or(0.0),
        p50_ms: percentile_sorted(&sorted, 0.50),
        p95_ms: percentile_sorted(&sorted, 0.95),
        p99_ms: percentile_sorted(&sorted, 0.99),
        max_ms: sorted.last().copied().unwrap_or(0.0),
        mean_ms,
    }
}

/// Extract the largest embedded JPEG inside a full DNG byte slice (for single-threaded naive baseline).
fn find_largest_jpeg_in_bytes(data: &[u8]) -> Option<&[u8]> {
    // Parse classic LE TIFF IFD0 + SubIFDs directly from in-memory bytes (naive full-file reader).
    if data.len() < 16 || &data[0..2] != b"II" {
        return None;
    }
    let u16_le = |off: usize| -> Option<u16> {
        let s = data.get(off..off + 2)?;
        Some(u16::from_le_bytes([s[0], s[1]]))
    };
    let u32_le = |off: usize| -> Option<u32> {
        let s = data.get(off..off + 4)?;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };

    let mut queue = vec![u32_le(4)? as usize];
    let mut best: Option<&[u8]> = None;

    while let Some(ifd_off) = queue.pop() {
        let Some(cnt) = u16_le(ifd_off) else {
            continue;
        };
        let mut comp: Option<u32> = None;
        let mut strip_off: Option<usize> = None;
        let mut strip_len: Option<usize> = None;
        for i in 0..cnt as usize {
            let e = ifd_off + 2 + i * 12;
            let Some(tag) = u16_le(e) else { break };
            let Some(count) = u32_le(e + 4) else { break };
            let Some(val) = u32_le(e + 8) else { break };
            match tag {
                0x0103 => comp = Some(val & 0xFFFF),
                0x0111 => strip_off = Some(val as usize),
                0x0117 => strip_len = Some(val as usize),
                0x014A => {
                    if count == 1 {
                        queue.push(val as usize);
                    } else {
                        for k in 0..count as usize {
                            if let Some(sub) = u32_le(val as usize + k * 4) {
                                queue.push(sub as usize);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if comp == Some(7) {
            if let (Some(off), Some(len)) = (strip_off, strip_len) {
                if let Some(slice) = data.get(off..off + len) {
                    if slice.starts_with(&[0xFF, 0xD8])
                        && best.is_none_or(|b| slice.len() > b.len())
                    {
                        best = Some(slice);
                    }
                }
            }
        }
    }
    best
}

fn single_thread_full_decode_thumb(path: &Path) -> Result<usize> {
    let data = fs::read(path)?;
    let jpeg_slice: &[u8] = if PhotoFormat::from_path(path) == Some(PhotoFormat::Jpeg) {
        &data
    } else {
        find_largest_jpeg_in_bytes(&data).context("no embedded JPEG in DNG")?
    };

    let img = image::load_from_memory_with_format(jpeg_slice, ImageFormat::Jpeg)?;
    let thumb = img.resize(320, 320, FilterType::Triangle).to_rgb8();
    let mut out = Vec::with_capacity(24 * 1024);
    let mut enc = JpegEncoder::new_with_quality(&mut out, 82);
    enc.encode(
        thumb.as_raw(),
        thumb.width(),
        thumb.height(),
        ExtendedColorType::Rgb8,
    )?;
    Ok(out.len())
}

fn standard_b4_patch() -> MetadataPatch {
    MetadataPatch {
        lat: FieldPatch::Set(46.5197),
        lon: FieldPatch::Set(6.6323),
        altitude_m: FieldPatch::Set(495.5),
        heading_deg: FieldPatch::Set(132.5),
        heading_ref: FieldPatch::Set(HeadingRef::TrueNorth),
        sublocation: FieldPatch::Set("Place Saint-François".into()),
        city: FieldPatch::Set("Lausanne".into()),
        state: FieldPatch::Set("Vaud".into()),
        country: FieldPatch::Set("Switzerland".into()),
        country_code: FieldPatch::Set("CHE".into()),
        keywords_replace: Some(vec![
            "alps".into(),
            "lake-geneva".into(),
            "georustsetter".into(),
        ]),
        foreign_keys_add: vec!["geonames:2659994".into()],
        ..Default::default()
    }
}

fn b4_exiftool_write_args(include_foreign_keys: bool) -> Vec<String> {
    let mut args = vec![
        "-charset".into(),
        "exif=utf8".into(),
        "-charset".into(),
        "iptc=utf8".into(),
        "-charset".into(),
        "xmp=utf8".into(),
        "-overwrite_original".into(),
        "-P".into(),
        "-EXIF:GPSLatitude=46.51970000".into(),
        "-EXIF:GPSLatitudeRef=N".into(),
        "-XMP-exif:GPSLatitude=46,31.182000N".into(),
        "-EXIF:GPSLongitude=6.63230000".into(),
        "-EXIF:GPSLongitudeRef=E".into(),
        "-XMP-exif:GPSLongitude=6,37.938000E".into(),
        "-EXIF:GPSAltitude=495.500".into(),
        "-EXIF:GPSAltitudeRef#=0".into(),
        "-XMP-exif:GPSAltitude=495.500".into(),
        "-XMP-exif:GPSAltitudeRef#=0".into(),
        "-EXIF:GPSImgDirection=132.50".into(),
        "-EXIF:GPSImgDirectionRef=T".into(),
        "-XMP-exif:GPSImgDirection=132.50".into(),
        "-XMP-exif:GPSImgDirectionRef=T".into(),
        "-XMP-iptcCore:Location=Place Saint-François".into(),
        "-IPTC:Sub-location=Place Saint-François".into(),
        "-XMP-photoshop:City=Lausanne".into(),
        "-IPTC:City=Lausanne".into(),
        "-XMP-photoshop:State=Vaud".into(),
        "-IPTC:Province-State=Vaud".into(),
        "-XMP-photoshop:Country=Switzerland".into(),
        "-IPTC:Country-PrimaryLocationName=Switzerland".into(),
        "-XMP-iptcCore:CountryCode=CHE".into(),
        "-IPTC:Country-PrimaryLocationCode=CHE".into(),
        "-IPTC:CodedCharacterSet=UTF8".into(),
        "-XMP-dc:Subject=".into(),
        "-IPTC:Keywords=".into(),
        "-XMP-dc:Subject+=alps".into(),
        "-IPTC:Keywords+=alps".into(),
        "-XMP-dc:Subject+=lake-geneva".into(),
        "-IPTC:Keywords+=lake-geneva".into(),
        "-XMP-dc:Subject+=georustsetter".into(),
        "-IPTC:Keywords+=georustsetter".into(),
    ];
    if include_foreign_keys {
        args.push("-XMP-geosetter:ForeignKeys+=geonames:2659994".into());
    }
    args
}

fn copy_files_to_dir(src_files: &[PathBuf], dst_dir: &Path) -> Result<Vec<PathBuf>> {
    fs::create_dir_all(dst_dir)?;
    src_files
        .par_iter()
        .map(|src| -> Result<PathBuf> {
            let name = src.file_name().context("file name")?;
            let dst = dst_dir.join(name);
            fs::copy(src, &dst)?;
            Ok(dst)
        })
        .collect()
}

fn hardlink_or_copy_files_to_dir(src_files: &[PathBuf], dst_dir: &Path) -> Result<Vec<PathBuf>> {
    fs::create_dir_all(dst_dir)?;
    src_files
        .par_iter()
        .map(|src| -> Result<PathBuf> {
            let name = src.file_name().context("file name")?;
            let dst = dst_dir.join(name);
            if fs::hard_link(src, &dst).is_err() {
                fs::copy(src, &dst)?;
            }
            Ok(dst)
        })
        .collect()
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    for entry in WalkDir::new(src) {
        let entry = entry?;
        let rel = entry.path().strip_prefix(src)?;
        let target = dst.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(p) = target.parent() {
                fs::create_dir_all(p)?;
            }
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

// ============================================================================
// GeoSetter 3.5.3 Empirical Tag-Contract Compatibility Check
// ============================================================================

fn run_geosetter_tag_contract_check(
    sample_jpeg: &Path,
    gs_et: Option<&Path>,
) -> Result<GeoSetterTagContractCheck> {
    let gs_cfg = Path::new(GEOSETTER_EXIFTOOL_CONFIG);
    let Some(gs_exe) = gs_et.filter(|p| p.is_file()) else {
        return Ok(GeoSetterTagContractCheck {
            executed: false,
            grs_to_geosetter_foreign_keys_matched: false,
            grs_to_geosetter_gps_matched: false,
            grs_to_geosetter_makernotes_intact: false,
            geosetter_to_grs_foreign_keys_matched: false,
            exiftool_13_validate: "skipped".into(),
            notes: vec!["GeoSetter bundled exiftool.exe not found".into()],
        });
    };

    let tmp = tempfile::tempdir()?;
    let copy_a = tmp.path().join("contract_grs_to_gs.jpg");
    let copy_b = tmp.path().join("contract_gs_to_grs.jpg");
    fs::copy(sample_jpeg, &copy_a)?;
    fs::copy(sample_jpeg, &copy_b)?;

    let mut notes = Vec::new();

    // Direction 1: GeoRustSetter writes GPS + Location + Keywords + XMP-geosetter:ForeignKeys -> GeoSetter ExifTool 10.96 reads it!
    let patch = standard_b4_patch();
    let policy = WritePolicy::default();
    let report = apply_metadata_batch(
        &[MetadataWriteJob {
            path: copy_a.clone(),
            patch,
        }],
        &policy,
        None,
    );
    if report.failed > 0 {
        bail!("Tag contract write failed: {:?}", report.outcomes);
    }

    let mut cmd = Command::new(gs_exe);
    if gs_cfg.is_file() {
        cmd.arg("-config").arg(gs_cfg);
    }
    let out = cmd
        .args([
            "-charset",
            "filename=utf8",
            "-j",
            "-G1",
            "-n",
            "-EXIF:GPSLatitude",
            "-EXIF:GPSLongitude",
            "-EXIF:GPSAltitude",
            "-EXIF:GPSImgDirection",
            "-MakerNotes:OwnerName",
            "-XMP-geosetter:ForeignKeys",
            "-XMP-photoshop:City",
            "-IPTC:City",
        ])
        .arg(&copy_a)
        .output()?;

    let json_a: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let obj_a = &json_a[0];

    let fk_ok = obj_a
        .get("XMP-geosetter:ForeignKeys")
        .map(|v| v.to_string().contains("geonames:2659994"))
        .unwrap_or(false);
    let lat_ok = obj_a
        .get("ExifIFD:GPSLatitude")
        .or_else(|| obj_a.get("GPS:GPSLatitude"))
        .and_then(|v| v.as_f64())
        .is_some_and(|v| (v - 46.5197).abs() < 1e-4);
    let lon_ok = obj_a
        .get("ExifIFD:GPSLongitude")
        .or_else(|| obj_a.get("GPS:GPSLongitude"))
        .and_then(|v| v.as_f64())
        .is_some_and(|v| (v - 6.6323).abs() < 1e-4);
    let mn_ok = obj_a
        .get("Canon:OwnerName")
        .and_then(|v| v.as_str())
        .is_some_and(|s| s.contains("GeoRustSetter Bench"));

    notes.push(format!(
        "GeoSetter 10.96 read back ForeignKeys={:?}, Canon:OwnerName={:?}",
        obj_a.get("XMP-geosetter:ForeignKeys"),
        obj_a.get("Canon:OwnerName")
    ));

    // Validate GeoRustSetter output via ExifTool 13.72 -validate
    let val_str = if discover_exiftool().is_some() {
        validate_file_with_exiftool(&copy_a)?.validate
    } else {
        "n/a".into()
    };

    // Direction 2: GeoSetter ExifTool 10.96 writes XMP-geosetter:ForeignKeys using .ExifTool_config -> GeoRustSetter reads it!
    let mut cmd_w = Command::new(gs_exe);
    if gs_cfg.is_file() {
        cmd_w.arg("-config").arg(gs_cfg);
    }
    let out_w = cmd_w
        .args([
            "-overwrite_original",
            "-charset",
            "filename=utf8",
            "-XMP-geosetter:ForeignKeys+=geosetter_roundtrip_key_42",
        ])
        .arg(&copy_b)
        .output()?;
    if !out_w.status.success() {
        notes.push(format!(
            "GeoSetter 10.96 write stderr: {}",
            String::from_utf8_lossy(&out_w.stderr)
        ));
    }
    let rec_b = read_photo_metadata(&copy_b)?;
    let gs_to_grs_fk = rec_b
        .editorial
        .foreign_keys
        .iter()
        .any(|k| k == "geosetter_roundtrip_key_42");
    notes.push(format!(
        "GeoRustSetter read back GeoSetter-written ForeignKeys={:?}",
        rec_b.editorial.foreign_keys
    ));

    Ok(GeoSetterTagContractCheck {
        executed: true,
        grs_to_geosetter_foreign_keys_matched: fk_ok,
        grs_to_geosetter_gps_matched: lat_ok && lon_ok,
        grs_to_geosetter_makernotes_intact: mn_ok,
        geosetter_to_grs_foreign_keys_matched: gs_to_grs_fk,
        exiftool_13_validate: val_str,
        notes,
    })
}

// ============================================================================
// B1: Cold Metadata Scan + Thumbnail Generation on Heavy Photos
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn run_b1(
    heavy_jpegs_dir: &Path,
    ultra_jpegs_dir: &Path,
    heavy_raws_dir: &Path,
    flat_tree_dir: &Path,
    heavy_jpegs: &[PathBuf],
    ultra_jpegs: &[PathBuf],
    heavy_raws: &[PathBuf],
    flat_photos: &[PathBuf],
    gs_et: Option<&Path>,
    modern_et: Option<&Path>,
) -> Result<B1Results> {
    eprintln!("[bench] === B1: Cold Metadata Scan + Thumbnail Generation ===");
    let all_heavy: Vec<PathBuf> = heavy_jpegs
        .iter()
        .chain(ultra_jpegs.iter())
        .chain(heavy_raws.iter())
        .cloned()
        .collect();
    let heavy_total_bytes = sum_file_bytes(&all_heavy);
    let flat_total_bytes = sum_file_bytes(flat_photos);

    let heavy_dirs = vec![
        heavy_jpegs_dir.to_path_buf(),
        ultra_jpegs_dir.to_path_buf(),
        heavy_raws_dir.to_path_buf(),
    ];

    let mut heavy_scan_220 = Vec::new();
    let mut flat_tree_scan_1000 = Vec::new();

    // 1. GeoSetter ExifTool 10.96 cold batch scan
    let mut et1096_heavy_ms = None;
    let mut et1096_flat_ms = None;
    if let Some(exe) = gs_et.filter(|p| p.is_file()) {
        eprintln!("[bench]   B1a: GeoSetter ExifTool 10.96 cold scan (220 heavy files)...");
        let row = run_exiftool_cold_scan(
            exe,
            "GeoSetter ExifTool 10.96 (cold batch)",
            &heavy_dirs,
            all_heavy.len(),
            heavy_total_bytes,
        )?;
        et1096_heavy_ms = Some(row.wall_ms);
        heavy_scan_220.push(row);

        eprintln!("[bench]   B1b: GeoSetter ExifTool 10.96 cold scan (1,000 flat_tree files)...");
        let row_f = run_exiftool_cold_scan(
            exe,
            "GeoSetter ExifTool 10.96 (cold batch)",
            &[flat_tree_dir.to_path_buf()],
            flat_photos.len(),
            flat_total_bytes,
        )?;
        et1096_flat_ms = Some(row_f.wall_ms);
        flat_tree_scan_1000.push(row_f);
    }

    // 2. Modern ExifTool 13.72 cold batch + warm -stay_open
    let mut et1372_cold_heavy_ms = None;
    let mut et1372_warm_heavy_ms = None;
    if let Some(exe) = modern_et.filter(|p| p.is_file()) {
        eprintln!("[bench]   B1a: ExifTool 13.72 cold batch scan (220 heavy files)...");
        let row_c = run_exiftool_cold_scan(
            exe,
            "ExifTool 13.72 (cold batch)",
            &heavy_dirs,
            all_heavy.len(),
            heavy_total_bytes,
        )?;
        et1372_cold_heavy_ms = Some(row_c.wall_ms);
        heavy_scan_220.push(row_c);

        eprintln!("[bench]   B1b: ExifTool 13.72 cold batch scan (1,000 flat_tree files)...");
        let row_fc = run_exiftool_cold_scan(
            exe,
            "ExifTool 13.72 (cold batch)",
            &[flat_tree_dir.to_path_buf()],
            flat_photos.len(),
            flat_total_bytes,
        )?;
        flat_tree_scan_1000.push(row_fc);

        let pool = ExifToolPool::new(ExifToolPoolConfig {
            executable: Some(exe.to_path_buf()),
            workers: 1,
            timeout: Duration::from_secs(120),
        })?;
        // Warm up Perl process once before timing
        let _ = pool.version()?;

        eprintln!("[bench]   B1a: ExifTool 13.72 -stay_open warm scan (220 heavy files)...");
        let row_w = run_exiftool_stay_open_scan(
            &pool,
            "ExifTool 13.72 (-stay_open warm)",
            &heavy_dirs,
            all_heavy.len(),
            heavy_total_bytes,
        )?;
        et1372_warm_heavy_ms = Some(row_w.wall_ms);
        heavy_scan_220.push(row_w);

        eprintln!("[bench]   B1b: ExifTool 13.72 -stay_open warm scan (1,000 flat_tree files)...");
        let row_fw = run_exiftool_stay_open_scan(
            &pool,
            "ExifTool 13.72 (-stay_open warm)",
            &[flat_tree_dir.to_path_buf()],
            flat_photos.len(),
            flat_total_bytes,
        )?;
        flat_tree_scan_1000.push(row_fw);
    }

    // 3. GeoRustSetter 12-thread header-only scan (220 heavy + 1,000 flat_tree)
    eprintln!("[bench]   B1a: GeoRustSetter 12-thread header-only scan (220 heavy files)...");
    let t_grs_h = Instant::now();
    let heavy_recs: Vec<PhotoRecord> = all_heavy
        .par_iter()
        .map(|p| read_photo_metadata(p))
        .collect::<grs_core::GrsResult<Vec<_>>>()?;
    let grs_heavy_ms = t_grs_h.elapsed().as_secs_f64() * 1000.0;
    let grs_heavy_warns = heavy_recs
        .iter()
        .filter(|r| r.parse_warning.is_some())
        .count();
    let heavy_mb = heavy_total_bytes as f64 / (1024.0 * 1024.0);
    heavy_scan_220.push(ScanTimingRow {
        engine: "GeoRustSetter (12-thread header-only nom-exif)".into(),
        files: heavy_recs.len(),
        total_mb: heavy_mb,
        wall_ms: grs_heavy_ms,
        files_per_sec: heavy_recs.len() as f64 / (grs_heavy_ms / 1000.0).max(1e-9),
        effective_mb_per_sec: heavy_mb / (grs_heavy_ms / 1000.0).max(1e-9),
        warnings: grs_heavy_warns,
    });

    eprintln!("[bench]   B1b: GeoRustSetter 12-thread header-only scan (1,000 flat_tree files)...");
    let t_grs_f = Instant::now();
    let flat_recs = scan_directory(flat_tree_dir, true, |_| {})?;
    let grs_flat_ms = t_grs_f.elapsed().as_secs_f64() * 1000.0;
    let grs_flat_warns = flat_recs
        .iter()
        .filter(|r| r.parse_warning.is_some())
        .count();
    let flat_mb = flat_total_bytes as f64 / (1024.0 * 1024.0);
    flat_tree_scan_1000.push(ScanTimingRow {
        engine: "GeoRustSetter (12-thread header-only nom-exif)".into(),
        files: flat_recs.len(),
        total_mb: flat_mb,
        wall_ms: grs_flat_ms,
        files_per_sec: flat_recs.len() as f64 / (grs_flat_ms / 1000.0).max(1e-9),
        effective_mb_per_sec: flat_mb / (grs_flat_ms / 1000.0).max(1e-9),
        warnings: grs_flat_warns,
    });

    // 4. B1c: Thumbnail Generation — Single-threaded Full-Decode Baseline vs GeoRustSetter 12-thread SIMD
    eprintln!("[bench]   B1c: Single-threaded full-decode thumbnail baseline (220 heavy files)...");
    let categories: [(&str, &[PathBuf]); 3] = [
        ("heavy_jpegs_24mp", heavy_jpegs),
        ("ultra_jpegs_50mp_no_ifd1", ultra_jpegs),
        ("heavy_raws_27mb_dng", heavy_raws),
    ];

    let mut baseline_by_cat = Vec::new();
    let mut base_total_ms = 0.0;
    let mut base_total_files = 0usize;
    let mut base_total_failed = 0usize;
    for (cat_name, paths) in &categories {
        let t = Instant::now();
        let mut ok = 0usize;
        let mut fail = 0usize;
        for p in *paths {
            match single_thread_full_decode_thumb(p) {
                Ok(_) => ok += 1,
                Err(_) => fail += 1,
            }
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        base_total_ms += ms;
        base_total_files += paths.len();
        base_total_failed += fail;
        baseline_by_cat.push(ThumbCategoryTiming {
            category: (*cat_name).into(),
            files: paths.len(),
            wall_ms: ms,
            thumbs_per_sec: ok as f64 / (ms / 1000.0).max(1e-9),
            origin_ifd1: 0,
            origin_raw_preview: 0,
            origin_full_decode: ok,
            origin_cache_disk: 0,
            origin_cache_ram: 0,
            failed: fail,
        });
    }
    let thumb_single_thread_baseline_grid = ThumbCategoryTiming {
        category: "all_220_heavy_single_thread_full_decode".into(),
        files: base_total_files,
        wall_ms: base_total_ms,
        thumbs_per_sec: (base_total_files - base_total_failed) as f64
            / (base_total_ms / 1000.0).max(1e-9),
        origin_ifd1: 0,
        origin_raw_preview: 0,
        origin_full_decode: base_total_files - base_total_failed,
        origin_cache_disk: 0,
        origin_cache_ram: 0,
        failed: base_total_failed,
    };

    // GeoRustSetter 12-thread SIMD cold Grid per category (diagnostic breakdown)
    let tmp_cache_dir = tempfile::tempdir()?;
    let cancel = AtomicBool::new(false);
    let mut grs_grid_by_cat = Vec::new();
    for (cat_name, paths) in &categories {
        let eng = ThumbEngine::open(&tmp_cache_dir.path().join(format!("cat_{cat_name}.redb")))?;
        let t = Instant::now();
        let st = eng.prewarm_batch(paths, ThumbVariant::Grid, &cancel, |_, _| {});
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        grs_grid_by_cat.push(ThumbCategoryTiming {
            category: (*cat_name).into(),
            files: paths.len(),
            wall_ms: ms,
            thumbs_per_sec: st.succeeded() as f64 / (ms / 1000.0).max(1e-9),
            origin_ifd1: st.generated_ifd1,
            origin_raw_preview: st.generated_raw_preview,
            origin_full_decode: st.generated_full_decode,
            origin_cache_disk: st.cache_hits_disk,
            origin_cache_ram: st.cache_hits_ram,
            failed: st.failed,
        });
    }

    // GeoRustSetter 12-thread SIMD combined all 220: Cold Grid -> Warm Disk -> Warm RAM
    eprintln!("[bench]   B1c: GeoRustSetter 12-thread SIMD thumbnails (Cold Grid / Preview / Warm redb / Warm RAM)...");
    let combined_grid_db = tmp_cache_dir.path().join("combined_grid.redb");
    let thumb_grs_cold_grid = {
        let eng = ThumbEngine::open(&combined_grid_db)?;
        let t = Instant::now();
        let st = eng.prewarm_batch(&all_heavy, ThumbVariant::Grid, &cancel, |_, _| {});
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        ThumbCategoryTiming {
            category: "grs_12t_cold_grid_320px".into(),
            files: all_heavy.len(),
            wall_ms: ms,
            thumbs_per_sec: st.succeeded() as f64 / (ms / 1000.0).max(1e-9),
            origin_ifd1: st.generated_ifd1,
            origin_raw_preview: st.generated_raw_preview,
            origin_full_decode: st.generated_full_decode,
            origin_cache_disk: st.cache_hits_disk,
            origin_cache_ram: st.cache_hits_ram,
            failed: st.failed,
        }
    };

    // Reopen redb cleanly (empty RAM LRU -> tests persistent redb disk cache hits!)
    let (thumb_grs_warm_disk_grid, thumb_grs_warm_ram_grid) = {
        let eng = ThumbEngine::open(&combined_grid_db)?;
        let t_disk = Instant::now();
        let st_disk = eng.prewarm_batch(&all_heavy, ThumbVariant::Grid, &cancel, |_, _| {});
        let ms_disk = t_disk.elapsed().as_secs_f64() * 1000.0;
        let disk_row = ThumbCategoryTiming {
            category: "grs_12t_warm_redb_disk_grid_320px".into(),
            files: all_heavy.len(),
            wall_ms: ms_disk,
            thumbs_per_sec: st_disk.succeeded() as f64 / (ms_disk / 1000.0).max(1e-9),
            origin_ifd1: st_disk.generated_ifd1,
            origin_raw_preview: st_disk.generated_raw_preview,
            origin_full_decode: st_disk.generated_full_decode,
            origin_cache_disk: st_disk.cache_hits_disk,
            origin_cache_ram: st_disk.cache_hits_ram,
            failed: st_disk.failed,
        };

        let t_ram = Instant::now();
        let st_ram = eng.prewarm_batch(&all_heavy, ThumbVariant::Grid, &cancel, |_, _| {});
        let ms_ram = t_ram.elapsed().as_secs_f64() * 1000.0;
        let ram_row = ThumbCategoryTiming {
            category: "grs_12t_warm_ram_grid_320px".into(),
            files: all_heavy.len(),
            wall_ms: ms_ram,
            thumbs_per_sec: st_ram.succeeded() as f64 / (ms_ram / 1000.0).max(1e-9),
            origin_ifd1: st_ram.generated_ifd1,
            origin_raw_preview: st_ram.generated_raw_preview,
            origin_full_decode: st_ram.generated_full_decode,
            origin_cache_disk: st_ram.cache_hits_disk,
            origin_cache_ram: st_ram.cache_hits_ram,
            failed: st_ram.failed,
        };
        (disk_row, ram_row)
    };

    // Cold Preview (1920px Lanczos3) across all 220 heavy files
    let combined_prev_db = tmp_cache_dir.path().join("combined_preview.redb");
    let thumb_grs_cold_preview = {
        let eng = ThumbEngine::open(&combined_prev_db)?;
        let t = Instant::now();
        let st = eng.prewarm_batch(&all_heavy, ThumbVariant::Preview, &cancel, |_, _| {});
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        ThumbCategoryTiming {
            category: "grs_12t_cold_preview_1920px".into(),
            files: all_heavy.len(),
            wall_ms: ms,
            thumbs_per_sec: st.succeeded() as f64 / (ms / 1000.0).max(1e-9),
            origin_ifd1: st.generated_ifd1,
            origin_raw_preview: st.generated_raw_preview,
            origin_full_decode: st.generated_full_decode,
            origin_cache_disk: st.cache_hits_disk,
            origin_cache_ram: st.cache_hits_ram,
            failed: st.failed,
        }
    };

    Ok(B1Results {
        heavy_scan_220,
        flat_tree_scan_1000,
        speedup_heavy_scan_vs_et1096: et1096_heavy_ms.map(|m| m / grs_heavy_ms.max(0.001)),
        speedup_heavy_scan_vs_et1372_cold: et1372_cold_heavy_ms.map(|m| m / grs_heavy_ms.max(0.001)),
        speedup_heavy_scan_vs_et1372_warm: et1372_warm_heavy_ms.map(|m| m / grs_heavy_ms.max(0.001)),
        speedup_flat_scan_vs_et1096: et1096_flat_ms.map(|m| m / grs_flat_ms.max(0.001)),
        speedup_thumb_cold_grid_vs_baseline: thumb_single_thread_baseline_grid.wall_ms
            / thumb_grs_cold_grid.wall_ms.max(0.001),
        speedup_thumb_warm_disk_vs_baseline: thumb_single_thread_baseline_grid.wall_ms
            / thumb_grs_warm_disk_grid.wall_ms.max(0.001),
        thumb_single_thread_baseline_grid,
        thumb_single_thread_by_category: baseline_by_cat,
        thumb_grs_cold_grid,
        thumb_grs_cold_grid_by_category: grs_grid_by_cat,
        thumb_grs_cold_preview,
        thumb_grs_warm_disk_grid,
        thumb_grs_warm_ram_grid,
    })
}

// ============================================================================
// B2: Rapid Photo Scrubbing / Preview Paint Latency (100 heavy photos)
// ============================================================================

fn run_b2(
    heavy_jpegs: &[PathBuf],
    ultra_jpegs: &[PathBuf],
    heavy_raws: &[PathBuf],
) -> Result<B2Results> {
    eprintln!("[bench] === B2: Rapid Photo Scrubbing / Preview Paint Latency (100 heavy photos) ===");
    let n_24 = heavy_jpegs.len().min(40);
    let n_50 = ultra_jpegs.len().min(20);
    let n_raw = heavy_raws.len().min(40);

    let mut scrub_set: Vec<(&str, PathBuf)> = Vec::with_capacity(n_24 + n_50 + n_raw);
    for p in &heavy_jpegs[..n_24] {
        scrub_set.push(("jpeg_24mp", p.clone()));
    }
    for p in &ultra_jpegs[..n_50] {
        scrub_set.push(("jpeg_50mp", p.clone()));
    }
    for p in &heavy_raws[..n_raw] {
        scrub_set.push(("dng_27mb_4k_preview", p.clone()));
    }

    let tmp = tempfile::tempdir()?;
    let db_path = tmp.path().join("scrub_preview.redb");

    // 1. Cold sequential preview scrub (1920px)
    let mut cold_all = Vec::with_capacity(scrub_set.len());
    let mut by_class: HashMap<&str, Vec<f64>> = HashMap::new();
    let cold_total_ms = {
        let eng = ThumbEngine::open(&db_path)?;
        let t_all = Instant::now();
        for (cls, p) in &scrub_set {
            let t = Instant::now();
            let (_bytes, _origin) = eng.get_or_generate_with_origin(p, ThumbVariant::Preview)?;
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            cold_all.push(ms);
            by_class.entry(*cls).or_default().push(ms);
        }
        let elapsed = t_all.elapsed().as_secs_f64() * 1000.0;
        eng.flush()?;
        elapsed
    };
    let cold_sequential_preview_1920 =
        build_latency_dist("cold_sequential_preview_1920px", &cold_all, cold_total_ms);

    let mut cold_by_class = Vec::new();
    for cls in ["jpeg_24mp", "jpeg_50mp", "dng_27mb_4k_preview"] {
        if let Some(v) = by_class.get(cls) {
            let sum: f64 = v.iter().sum();
            cold_by_class.push(build_latency_dist(cls, v, sum));
        }
    }

    // 2. Warm disk cache scrub (reopen redb with empty RAM LRU)
    let (warm_disk_cache_preview_1920, warm_ram_cache_preview_1920) = {
        let eng = ThumbEngine::open(&db_path)?;
        let mut disk_lat = Vec::with_capacity(scrub_set.len());
        let t_disk = Instant::now();
        for (_, p) in &scrub_set {
            let t = Instant::now();
            let (_b, origin) = eng.get_or_generate_with_origin(p, ThumbVariant::Preview)?;
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            debug_assert_eq!(origin, ThumbOrigin::CacheDisk);
            disk_lat.push(ms);
        }
        let disk_total = t_disk.elapsed().as_secs_f64() * 1000.0;

        // 3. Warm RAM cache scrub (entries now hot in bounded RAM LRU)
        let mut ram_lat = Vec::with_capacity(scrub_set.len());
        let t_ram = Instant::now();
        for (_, p) in &scrub_set {
            let t = Instant::now();
            let (_b, origin) = eng.get_or_generate_with_origin(p, ThumbVariant::Preview)?;
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            debug_assert_eq!(origin, ThumbOrigin::CacheRam);
            ram_lat.push(ms);
        }
        let ram_total = t_ram.elapsed().as_secs_f64() * 1000.0;

        (
            build_latency_dist("warm_redb_disk_preview_1920px", &disk_lat, disk_total),
            build_latency_dist("warm_ram_lru_preview_1920px", &ram_lat, ram_total),
        )
    };

    // 4. Parallel 12-thread cold prewarm throughput for the same 100 Preview frames
    let parallel_paths: Vec<PathBuf> = scrub_set.iter().map(|(_, p)| p.clone()).collect();
    let eng_par = ThumbEngine::open(&tmp.path().join("scrub_parallel.redb"))?;
    let cancel = AtomicBool::new(false);
    let t_par = Instant::now();
    let _st = eng_par.prewarm_batch(&parallel_paths, ThumbVariant::Preview, &cancel, |_, _| {});
    let par_wall = t_par.elapsed().as_secs_f64() * 1000.0;
    let avg_par = par_wall / parallel_paths.len().max(1) as f64;
    let parallel_12t_preview_prewarm_100 = build_latency_dist(
        "parallel_12t_cold_preview_prewarm_100",
        &vec![avg_par; parallel_paths.len()],
        par_wall,
    );

    Ok(B2Results {
        cold_sequential_preview_1920,
        cold_by_class,
        warm_disk_cache_preview_1920,
        warm_ram_cache_preview_1920,
        parallel_12t_preview_prewarm_100,
    })
}

// ============================================================================
// B3: Warm Reopen, Multi-Facet Filter & Spatial Nearby Search (1k real + 10k scale)
// ============================================================================

fn collect_file_stats(root: &Path, recursive: bool) -> Vec<FileStat> {
    let walker = if recursive {
        WalkDir::new(root)
    } else {
        WalkDir::new(root).max_depth(1)
    };
    walker
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter(|e| PhotoFormat::from_path(e.path()).is_some())
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let mtime_ns = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
                .unwrap_or(0);
            Some(FileStat::new(e.into_path(), m.len(), mtime_ns))
        })
        .collect()
}

fn median_ms(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(|a, b| a.total_cmp(b));
    percentile_sorted(&samples, 0.50)
}

fn run_b3(flat_tree_dir: &Path, et1096_flat_rescan_ms: Option<f64>) -> Result<B3Results> {
    eprintln!("[bench] === B3: Warm Reopen, Multi-Facet Filter & Spatial Nearby Search ===");
    let tmp = tempfile::tempdir()?;

    // 1. Real 1,000-file flat_tree folder
    let db_1k = CatalogDb::open(&tmp.path().join("catalog_1k.sqlite"))?;
    let t_cold = Instant::now();
    let records_1k = scan_directory(flat_tree_dir, true, |_| {})?;
    let flat_1000_cold_scan_ms = t_cold.elapsed().as_secs_f64() * 1000.0;

    let t_up = Instant::now();
    db_1k.upsert_photos(&records_1k)?;
    let flat_1000_sqlite_upsert_ms = t_up.elapsed().as_secs_f64() * 1000.0;

    // Warm reopen (5 iterations -> median)
    let mut walk_times = Vec::with_capacity(5);
    let mut delta_times = Vec::with_capacity(5);
    let mut query_times = Vec::with_capacity(5);
    for _ in 0..5 {
        let tw = Instant::now();
        let disk_stats = collect_file_stats(flat_tree_dir, true);
        walk_times.push(tw.elapsed().as_secs_f64() * 1000.0);

        let td = Instant::now();
        let plan = db_1k.plan_folder_delta(flat_tree_dir, true, &disk_stats)?;
        delta_times.push(td.elapsed().as_secs_f64() * 1000.0);
        if !plan.to_parse.is_empty() {
            bail!(
                "B3 warm delta expected 0 to_parse, got {}",
                plan.to_parse.len()
            );
        }

        let tq = Instant::now();
        let _rows = db_1k.get_folder_photos(flat_tree_dir, true)?;
        query_times.push(tq.elapsed().as_secs_f64() * 1000.0);
    }
    let flat_1000_warm_walk_stat_ms = median_ms(walk_times);
    let flat_1000_warm_delta_plan_ms = median_ms(delta_times);
    let flat_1000_warm_query_all_ms = median_ms(query_times);
    let flat_1000_warm_total_reopen_ms =
        flat_1000_warm_walk_stat_ms + flat_1000_warm_delta_plan_ms + flat_1000_warm_query_all_ms;

    let filter_1k = CatalogFilter {
        dir_path: Some(flat_tree_dir.to_path_buf()),
        recursive: true,
        gps_filter: GpsFilter::Untagged,
        formats: vec![PhotoFormat::Jpeg],
        min_rating: Some(3),
        sort_by: SortField::TakenAt,
        sort_desc: true,
        ..Default::default()
    };
    let mut mf_1k_times = Vec::with_capacity(20);
    let mut flat_1000_multifacet_hits = 0usize;
    for _ in 0..20 {
        let t = Instant::now();
        let res = db_1k.query(&filter_1k)?;
        mf_1k_times.push(t.elapsed().as_secs_f64() * 1000.0);
        flat_1000_multifacet_hits = res.len();
    }

    let nearby_1k = CatalogFilter {
        dir_path: Some(flat_tree_dir.to_path_buf()),
        recursive: true,
        nearby: Some((46.6242, 8.0414, 50_000.0)),
        ..Default::default()
    };
    let mut nb_1k_times = Vec::with_capacity(20);
    let mut flat_1000_nearby_hits = 0usize;
    for _ in 0..20 {
        let t = Instant::now();
        let res = db_1k.query(&nearby_1k)?;
        nb_1k_times.push(t.elapsed().as_secs_f64() * 1000.0);
        flat_1000_nearby_hits = res.len();
    }

    // 2. 10,000-row SQLite WAL + R-Tree scalability benchmark
    let db_10k = CatalogDb::open(&tmp.path().join("catalog_10k.sqlite"))?;
    let root_10k = PathBuf::from(r"C:\Photos\Scale10K");
    let centers: &[(f64, f64, &str, &str)] = &[
        (46.6242, 8.0414, "Grindelwald", "Switzerland"),
        (50.1156, 87.9261, "Акташ", "Россия"),
        (35.6595, 139.7004, "Tokyo", "Japan"),
        (-33.8568, 151.2153, "Sydney", "Australia"),
        (-50.9423, -73.4068, "Puerto Natales", "Chile"),
    ];
    let formats = [
        PhotoFormat::Jpeg,
        PhotoFormat::Jpeg,
        PhotoFormat::Dng,
        PhotoFormat::Cr3,
        PhotoFormat::Nef,
    ];

    let mut recs_10k = Vec::with_capacity(10_000);
    let mut stats_10k = Vec::with_capacity(10_000);
    for i in 0..10_000usize {
        let (clat, clon, city, country) = centers[i % centers.len()];
        let folder = root_10k.join(format!("Shoot_{:02}", i % 10));
        let fmt = formats[i % formats.len()];
        let ext = match fmt {
            PhotoFormat::Jpeg => "jpg",
            PhotoFormat::Dng => "dng",
            PhotoFormat::Cr3 => "cr3",
            PhotoFormat::Nef => "nef",
            _ => "jpg",
        };
        let file_name = format!("IMG_{i:05}.{ext}");
        let path = folder.join(&file_name);
        let file_size = if fmt.is_raw() { 26_500_000 } else { 5_800_000 };
        let mtime_ns = 1_752_562_800_000_000_000_i64 + (i as i64) * 1_000_000_000;
        stats_10k.push(FileStat::new(path.clone(), file_size, mtime_ns));

        // 70% tagged, 30% untagged
        let geo = if i % 10 < 7 {
            let dlat = ((i % 200) as f64 - 100.0) * 0.015;
            let dlon = (((i * 7) % 200) as f64 - 100.0) * 0.015;
            Some(GeoPoint {
                lat: clat + dlat,
                lon: clon + dlon,
                altitude_m: Some(200.0 + (i % 1500) as f64),
                heading_deg: Some((i % 360) as f64),
                heading_ref: Some(HeadingRef::TrueNorth),
                ..Default::default()
            })
        } else {
            None
        };

        recs_10k.push(PhotoRecord {
            path,
            file_name,
            file_size,
            mtime_ns,
            ctime_ns: None,
            metadata_loaded: true,
            format: fmt,
            has_sidecar_xmp: fmt.is_raw(),
            sidecar_path: None,
            taken_at: Some("2025:07:15 10:00:00".into()),
            taken_at_unix_ms: Some(1_752_573_600_000 + (i as i64) * 1000),
            tz_offset: Some("+00:00".into()),
            geo,
            location: LocationInfo {
                city: Some(city.into()),
                country: Some(country.into()),
                ..Default::default()
            },
            camera: CameraInfo {
                make: Some("Canon".into()),
                model: Some("Canon EOS R5".into()),
                orientation: 1,
                width: Some(6000),
                height: Some(4000),
                ..Default::default()
            },
            editorial: EditorialInfo {
                rating: Some(((i % 5) + 1) as i8),
                keywords: vec!["landscape".into(), city.into()],
                ..Default::default()
            },
            parse_warning: None,
        });
    }

    let t_u10 = Instant::now();
    db_10k.upsert_photos(&recs_10k)?;
    let scale_10k_upsert_ms = t_u10.elapsed().as_secs_f64() * 1000.0;

    let mut d10_times = Vec::with_capacity(10);
    for _ in 0..10 {
        let t = Instant::now();
        let p = db_10k.plan_folder_delta(&root_10k, true, &stats_10k)?;
        d10_times.push(t.elapsed().as_secs_f64() * 1000.0);
        debug_assert!(p.to_parse.is_empty());
    }

    let mut r10_times = Vec::with_capacity(5);
    for _ in 0..5 {
        let t = Instant::now();
        let rows = db_10k.get_folder_photos(&root_10k, true)?;
        r10_times.push(t.elapsed().as_secs_f64() * 1000.0);
        debug_assert_eq!(rows.len(), 10_000);
    }

    let f10 = CatalogFilter {
        dir_path: Some(root_10k.clone()),
        recursive: true,
        gps_filter: GpsFilter::Untagged,
        formats: vec![PhotoFormat::Jpeg, PhotoFormat::Dng],
        min_rating: Some(3),
        sort_by: SortField::TakenAt,
        sort_desc: true,
        ..Default::default()
    };
    let mut mf10_times = Vec::with_capacity(20);
    let mut scale_10k_multifacet_hits = 0usize;
    for _ in 0..20 {
        let t = Instant::now();
        let r = db_10k.query(&f10)?;
        mf10_times.push(t.elapsed().as_secs_f64() * 1000.0);
        scale_10k_multifacet_hits = r.len();
    }

    let bbox10 = CatalogFilter {
        dir_path: Some(root_10k.clone()),
        recursive: true,
        bbox: Some((45.5, 7.0, 47.5, 9.0)),
        ..Default::default()
    };
    let mut bb10_times = Vec::with_capacity(20);
    let mut scale_10k_rtree_bbox_hits = 0usize;
    for _ in 0..20 {
        let t = Instant::now();
        let r = db_10k.query_map_pins(&bbox10)?;
        bb10_times.push(t.elapsed().as_secs_f64() * 1000.0);
        scale_10k_rtree_bbox_hits = r.len();
    }

    let nb10 = CatalogFilter {
        dir_path: Some(root_10k),
        recursive: true,
        nearby: Some((46.6242, 8.0414, 50_000.0)),
        ..Default::default()
    };
    let mut nb10_times = Vec::with_capacity(20);
    let mut scale_10k_rtree_nearby_hits = 0usize;
    for _ in 0..20 {
        let t = Instant::now();
        let r = db_10k.query(&nb10)?;
        nb10_times.push(t.elapsed().as_secs_f64() * 1000.0);
        scale_10k_rtree_nearby_hits = r.len();
    }

    Ok(B3Results {
        flat_1000_cold_scan_ms,
        flat_1000_sqlite_upsert_ms,
        flat_1000_warm_walk_stat_ms,
        flat_1000_warm_delta_plan_ms,
        flat_1000_warm_query_all_ms,
        flat_1000_warm_total_reopen_ms,
        flat_1000_speedup_vs_et1096_rescan: et1096_flat_rescan_ms
            .map(|m| m / flat_1000_warm_total_reopen_ms.max(0.001)),
        flat_1000_multifacet_filter_ms: median_ms(mf_1k_times),
        flat_1000_multifacet_hits,
        flat_1000_nearby_50km_ms: median_ms(nb_1k_times),
        flat_1000_nearby_hits,
        scale_10k_upsert_ms,
        scale_10k_warm_delta_plan_ms: median_ms(d10_times),
        scale_10k_warm_reload_folder_ms: median_ms(r10_times),
        scale_10k_multifacet_filter_ms: median_ms(mf10_times),
        scale_10k_multifacet_hits,
        scale_10k_rtree_bbox_pins_ms: median_ms(bb10_times),
        scale_10k_rtree_bbox_hits,
        scale_10k_rtree_nearby_50km_ms: median_ms(nb10_times),
        scale_10k_rtree_nearby_hits,
    })
}

// ============================================================================
// B4: Batch Metadata Write (100×24MP JPEGs + 100×27MB DNGs)
// ============================================================================

fn run_b4(
    heavy_jpegs: &[PathBuf],
    heavy_raws: &[PathBuf],
    heavy_pngs: &[PathBuf],
    heavy_mp4s: &[PathBuf],
    gs_et: Option<&Path>,
    modern_et: Option<&Path>,
) -> Result<B4Results> {
    eprintln!(
        "[bench] === B4: Batch Metadata Write (100×24MP JPEGs, 100×27MB DNGs, {}×4K PNGs, {}×10MB MP4s) ===",
        heavy_pngs.len(),
        heavy_mp4s.len()
    );
    let patch = standard_b4_patch();
    let gs_cfg = Path::new(GEOSETTER_EXIFTOOL_CONFIG);

    // Precompute pristine SOS..EOI blake3 hashes of all 100 heavy JPEGs
    let orig_entropy_hashes: Vec<blake3::Hash> = heavy_jpegs
        .par_iter()
        .map(|p| -> Result<blake3::Hash> {
            let slice = extract_jpeg_entropy_slice(p)?;
            Ok(blake3::hash(&slice))
        })
        .collect::<Result<Vec<_>>>()?;

    let mut jpeg_rows = Vec::new();
    let mut et1096_jpeg_batch_ms = None;

    // ------------------------------------------------------------------------
    // B4a: 100 × 24 MP JPEGs (~550–650 MB)
    // ------------------------------------------------------------------------
    if let Some(exe) = gs_et.filter(|p| p.is_file()) {
        // 1. GeoSetter ExifTool 10.96 cold batch (all 100 files)
        {
            eprintln!("[bench]   B4a: GeoSetter ExifTool 10.96 cold batch (100×24MP JPEGs)...");
            let tmp = tempfile::tempdir()?;
            let copies = copy_files_to_dir(heavy_jpegs, tmp.path())?;
            let t = Instant::now();
            let mut cmd = Command::new(exe);
            if gs_cfg.is_file() {
                cmd.arg("-config").arg(gs_cfg);
            }
            let mut child = cmd
                .args(["-charset", "filename=utf8", "-@", "-"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            {
                let stdin = child.stdin.as_mut().context("stdin")?;
                for a in b4_exiftool_write_args(gs_cfg.is_file()) {
                    writeln!(stdin, "{a}")?;
                }
                for c in &copies {
                    writeln!(stdin, "{}", c.display())?;
                }
            }
            let out = child.wait_with_output()?;
            let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
            let bytes_written = sum_file_bytes(&copies);
            let mb = bytes_written as f64 / (1024.0 * 1024.0);
            let secs = (wall_ms / 1000.0).max(1e-9);
            let ok = if out.status.success() { copies.len() } else { 0 };
            et1096_jpeg_batch_ms = Some(wall_ms);
            jpeg_rows.push(WriteBenchmarkRow {
                engine: "GeoSetter ExifTool 10.96 (cold batch)".into(),
                mode_note: "Single batch argfile, full-file rewrite (-overwrite_original -P)".into(),
                measured_files: copies.len(),
                succeeded: ok,
                failed: copies.len() - ok,
                wall_ms,
                projected_100_files_ms: None,
                files_per_sec: ok as f64 / secs,
                mb_written_to_disk: mb,
                disk_write_mb_per_sec: mb / secs,
                entropy_sos_eoi_verified: None,
                validation_samples: vec![],
            });
        }

        // 2. GeoSetter ExifTool 10.96 per-file cold spawn (10 real files measured)
        {
            let sample_n = heavy_jpegs.len().min(10);
            eprintln!(
                "[bench]   B4a: GeoSetter ExifTool 10.96 per-file cold spawn ({sample_n}×24MP JPEGs)..."
            );
            let tmp = tempfile::tempdir()?;
            let copies = copy_files_to_dir(&heavy_jpegs[..sample_n], tmp.path())?;
            let args = b4_exiftool_write_args(gs_cfg.is_file());
            let t = Instant::now();
            let mut ok = 0usize;
            for c in &copies {
                let mut cmd = Command::new(exe);
                if gs_cfg.is_file() {
                    cmd.arg("-config").arg(gs_cfg);
                }
                let mut child = cmd
                    .args(["-charset", "filename=utf8", "-@", "-"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()?;
                {
                    let stdin = child.stdin.as_mut().context("stdin")?;
                    for a in &args {
                        writeln!(stdin, "{a}")?;
                    }
                    writeln!(stdin, "{}", c.display())?;
                }
                if child.wait_with_output()?.status.success() {
                    ok += 1;
                }
            }
            let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
            let bytes_written = sum_file_bytes(&copies);
            let mb = bytes_written as f64 / (1024.0 * 1024.0);
            let secs = (wall_ms / 1000.0).max(1e-9);
            let proj_100 = if sample_n > 0 {
                Some(wall_ms * (100.0 / sample_n as f64))
            } else {
                None
            };
            jpeg_rows.push(WriteBenchmarkRow {
                engine: format!("GeoSetter ExifTool 10.96 (per-file cold spawn, n={sample_n})"),
                mode_note: format!(
                    "Real measured {sample_n} individual spawns; projected_100_files_ms = linear 10x projection"
                ),
                measured_files: sample_n,
                succeeded: ok,
                failed: sample_n - ok,
                wall_ms,
                projected_100_files_ms: proj_100,
                files_per_sec: ok as f64 / secs,
                mb_written_to_disk: mb,
                disk_write_mb_per_sec: mb / secs,
                entropy_sos_eoi_verified: None,
                validation_samples: vec![],
            });
        }
    }

    // 3 & 4. Modern ExifTool 13.72 -stay_open (1 worker & 4-worker pool) on all 100 JPEGs
    if let Some(exe) = modern_et.filter(|p| p.is_file()) {
        // 3. 1-worker -stay_open
        {
            eprintln!("[bench]   B4a: ExifTool 13.72 -stay_open 1 worker (100×24MP JPEGs)...");
            let tmp = tempfile::tempdir()?;
            let copies = copy_files_to_dir(heavy_jpegs, tmp.path())?;
            let pool = ExifToolPool::new(ExifToolPoolConfig {
                executable: Some(exe.to_path_buf()),
                workers: 1,
                timeout: Duration::from_secs(60),
            })?;
            let _ = pool.version()?;
            let policy = WritePolicy {
                jpeg_mode: JpegWriteMode::ExifToolFallback,
                ..Default::default()
            };
            let t = Instant::now();
            let mut ok = 0usize;
            for c in &copies {
                if pool.apply_patch(c, &patch, &policy).is_ok() {
                    ok += 1;
                }
            }
            let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
            let bytes_written = sum_file_bytes(&copies);
            let mb = bytes_written as f64 / (1024.0 * 1024.0);
            let secs = (wall_ms / 1000.0).max(1e-9);
            jpeg_rows.push(WriteBenchmarkRow {
                engine: "ExifTool 13.72 (-stay_open, 1 worker)".into(),
                mode_note: "Persistent Perl process, sequential full-file rewrite".into(),
                measured_files: copies.len(),
                succeeded: ok,
                failed: copies.len() - ok,
                wall_ms,
                projected_100_files_ms: None,
                files_per_sec: ok as f64 / secs,
                mb_written_to_disk: mb,
                disk_write_mb_per_sec: mb / secs,
                entropy_sos_eoi_verified: None,
                validation_samples: vec![],
            });
        }

        // 4. 4-worker -stay_open pool
        {
            eprintln!("[bench]   B4a: ExifTool 13.72 -stay_open 4-worker pool (100×24MP JPEGs)...");
            let tmp = tempfile::tempdir()?;
            let copies = copy_files_to_dir(heavy_jpegs, tmp.path())?;
            let pool = ExifToolPool::new(ExifToolPoolConfig {
                executable: Some(exe.to_path_buf()),
                workers: 4,
                timeout: Duration::from_secs(60),
            })?;
            let _ = pool.version()?;
            let policy = WritePolicy {
                jpeg_mode: JpegWriteMode::ExifToolFallback,
                ..Default::default()
            };
            let jobs: Vec<MetadataWriteJob> = copies
                .iter()
                .map(|p| MetadataWriteJob {
                    path: p.clone(),
                    patch: patch.clone(),
                })
                .collect();
            let t = Instant::now();
            let rep = apply_metadata_batch(&jobs, &policy, Some(&pool));
            let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
            let mb = rep.total_bytes_written as f64 / (1024.0 * 1024.0);
            let secs = (wall_ms / 1000.0).max(1e-9);
            jpeg_rows.push(WriteBenchmarkRow {
                engine: "ExifTool 13.72 (-stay_open, 4-worker pool)".into(),
                mode_note: "4 persistent Perl workers in parallel".into(),
                measured_files: copies.len(),
                succeeded: rep.succeeded,
                failed: rep.failed,
                wall_ms,
                projected_100_files_ms: None,
                files_per_sec: rep.succeeded as f64 / secs,
                mb_written_to_disk: mb,
                disk_write_mb_per_sec: mb / secs,
                entropy_sos_eoi_verified: None,
                validation_samples: vec![],
            });
        }
    }

    // 5. GeoRustSetter SurgicalSegmentSplice (12-thread rayon, full EXIF+IPTC+XMP on all 100 JPEGs)
    let grs_splice_ms: f64;
    {
        eprintln!("[bench]   B4a: GeoRustSetter SurgicalSegmentSplice (12-thread, 100×24MP JPEGs)...");
        let tmp = tempfile::tempdir()?;
        let copies = copy_files_to_dir(heavy_jpegs, tmp.path())?;
        let policy = WritePolicy {
            jpeg_mode: JpegWriteMode::SurgicalSegmentSplice,
            ..Default::default()
        };
        let jobs: Vec<MetadataWriteJob> = copies
            .iter()
            .map(|p| MetadataWriteJob {
                path: p.clone(),
                patch: patch.clone(),
            })
            .collect();
        let t = Instant::now();
        let rep = apply_metadata_batch(&jobs, &policy, None);
        let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
        grs_splice_ms = wall_ms;

        // Verify 100/100 byte-identical SOS..EOI entropy bytes via blake3!
        let verified = copies
            .par_iter()
            .zip(orig_entropy_hashes.par_iter())
            .filter(|(p, orig_hash)| {
                extract_jpeg_entropy_slice(p)
                    .map(|s| blake3::hash(&s) == **orig_hash)
                    .unwrap_or(false)
            })
            .count();

        // Validate 5 spread-out output files via ExifTool 13.72 -validate
        let mut val_samples = Vec::new();
        if discover_exiftool().is_some() && !copies.is_empty() {
            for idx in [0, copies.len() / 4, copies.len() / 2, (copies.len() * 3) / 4, copies.len() - 1] {
                if let Some(p) = copies.get(idx) {
                    val_samples.push(validate_file_with_exiftool(p)?);
                }
            }
        }

        let mb = rep.total_bytes_written as f64 / (1024.0 * 1024.0);
        let secs = (wall_ms / 1000.0).max(1e-9);
        jpeg_rows.push(WriteBenchmarkRow {
            engine: "GeoRustSetter SurgicalSegmentSplice (12-thread Rust)".into(),
            mode_note: "Full EXIF GPS+Heading + IPTC + XMP + ForeignKeys, zero pixel re-encode, MakerNotes preserved".into(),
            measured_files: copies.len(),
            succeeded: rep.succeeded,
            failed: rep.failed,
            wall_ms,
            projected_100_files_ms: None,
            files_per_sec: rep.succeeded as f64 / secs,
            mb_written_to_disk: mb,
            disk_write_mb_per_sec: mb / secs,
            entropy_sos_eoi_verified: Some(verified),
            validation_samples: val_samples,
        });
    }

    // 6. GeoRustSetter InPlaceXmpIfFits (12-thread rayon, IDENTICAL full EXIF+IPTC+XMP patch in-place!)
    let grs_inplace_ms: f64;
    {
        eprintln!("[bench]   B4a: GeoRustSetter InPlaceXmpIfFits (12-thread, full EXIF+IPTC+XMP, 100×24MP JPEGs)...");
        let tmp = tempfile::tempdir()?;
        let copies = copy_files_to_dir(heavy_jpegs, tmp.path())?;
        let policy = WritePolicy {
            jpeg_mode: JpegWriteMode::InPlaceXmpIfFits,
            ..Default::default()
        };
        let jobs: Vec<MetadataWriteJob> = copies
            .iter()
            .map(|p| MetadataWriteJob {
                path: p.clone(),
                patch: patch.clone(),
            })
            .collect();
        let t = Instant::now();
        let rep = apply_metadata_batch(&jobs, &policy, None);
        let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
        grs_inplace_ms = wall_ms;

        let verified = copies
            .par_iter()
            .zip(orig_entropy_hashes.par_iter())
            .filter(|(p, orig_hash)| {
                extract_jpeg_entropy_slice(p)
                    .map(|s| blake3::hash(&s) == **orig_hash)
                    .unwrap_or(false)
            })
            .count();

        let mut val_samples = Vec::new();
        if discover_exiftool().is_some() && !copies.is_empty() {
            for idx in [0, copies.len() / 2, copies.len() - 1] {
                if let Some(p) = copies.get(idx) {
                    val_samples.push(validate_file_with_exiftool(p)?);
                }
            }
        }

        let mb = rep.total_bytes_written as f64 / (1024.0 * 1024.0);
        let secs = (wall_ms / 1000.0).max(1e-9);
        jpeg_rows.push(WriteBenchmarkRow {
            engine: "GeoRustSetter InPlaceXmpIfFits (12-thread Rust)".into(),
            mode_note: "Identical full EXIF GPS+Heading + IPTC + XMP + ForeignKeys written in-place by absorbing header delta into XMP padding (zero SOS..EOF copy)".into(),
            measured_files: copies.len(),
            succeeded: rep.succeeded,
            failed: rep.failed,
            wall_ms,
            projected_100_files_ms: None,
            files_per_sec: rep.succeeded as f64 / secs,
            mb_written_to_disk: mb,
            disk_write_mb_per_sec: mb / secs,
            entropy_sos_eoi_verified: Some(verified),
            validation_samples: val_samples,
        });
    }

    // ------------------------------------------------------------------------
    // B4b: 100 × ~27 MB RAW/DNG (~2.7 GB)
    // ------------------------------------------------------------------------
    let mut raw_rows = Vec::new();
    let mut et1096_raw_ms = None;
    let mut et1096_raw_mb = None;

    // 1. GeoSetter ExifTool 10.96 embedded batch (all 100 DNGs)
    if let Some(exe) = gs_et.filter(|p| p.is_file()) {
        eprintln!("[bench]   B4b: GeoSetter ExifTool 10.96 embedded batch (100×27MB DNGs, ~2.7 GB)...");
        let tmp = tempfile::tempdir()?;
        let copies = copy_files_to_dir(heavy_raws, tmp.path())?;
        let t = Instant::now();
        let mut cmd = Command::new(exe);
        if gs_cfg.is_file() {
            cmd.arg("-config").arg(gs_cfg);
        }
        let mut child = cmd
            .args(["-charset", "filename=utf8", "-@", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        {
            let stdin = child.stdin.as_mut().context("stdin")?;
            for a in b4_exiftool_write_args(gs_cfg.is_file()) {
                writeln!(stdin, "{a}")?;
            }
            for c in &copies {
                writeln!(stdin, "{}", c.display())?;
            }
        }
        let out = child.wait_with_output()?;
        let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
        let bytes_written = sum_file_bytes(&copies);
        let mb = bytes_written as f64 / (1024.0 * 1024.0);
        let secs = (wall_ms / 1000.0).max(1e-9);
        let ok = if out.status.success() { copies.len() } else { 0 };
        et1096_raw_ms = Some(wall_ms);
        et1096_raw_mb = Some(mb);
        raw_rows.push(WriteBenchmarkRow {
            engine: "GeoSetter ExifTool 10.96 (embedded DNG batch)".into(),
            mode_note: "Rewrites entire ~27 MB DNG files in serial batch (~2.7 GB NVMe writes)".into(),
            measured_files: copies.len(),
            succeeded: ok,
            failed: copies.len() - ok,
            wall_ms,
            projected_100_files_ms: None,
            files_per_sec: ok as f64 / secs,
            mb_written_to_disk: mb,
            disk_write_mb_per_sec: mb / secs,
            entropy_sos_eoi_verified: None,
            validation_samples: vec![],
        });
    }

    // 2. GeoRustSetter .xmp sidecar (12-thread pure Rust, all 100 DNGs)
    let grs_sidecar_ms: f64;
    let grs_sidecar_mb: f64;
    {
        eprintln!("[bench]   B4b: GeoRustSetter pure-Rust .xmp sidecar (12-thread, 100×27MB DNGs)...");
        let tmp = tempfile::tempdir()?;
        // Hardlinks expose exact 27 MB DNGs to read_photo_metadata while keeping corpus dir pristine
        let linked = hardlink_or_copy_files_to_dir(heavy_raws, tmp.path())?;
        let policy = WritePolicy {
            raw_mode: RawWriteMode::XmpSidecar,
            dng_use_sidecar: true,
            ..Default::default()
        };
        let jobs: Vec<MetadataWriteJob> = linked
            .iter()
            .map(|p| MetadataWriteJob {
                path: p.clone(),
                patch: patch.clone(),
            })
            .collect();
        let t = Instant::now();
        let rep = apply_metadata_batch(&jobs, &policy, None);
        let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
        grs_sidecar_ms = wall_ms;
        grs_sidecar_mb = rep.total_bytes_written as f64 / (1024.0 * 1024.0);
        let secs = (wall_ms / 1000.0).max(1e-9);
        raw_rows.push(WriteBenchmarkRow {
            engine: "GeoRustSetter .xmp sidecar (12-thread pure Rust)".into(),
            mode_note: "Zero RAW bytes modified; writes Adobe/GeoSetter-compatible <stem>.xmp sidecars".into(),
            measured_files: linked.len(),
            succeeded: rep.succeeded,
            failed: rep.failed,
            wall_ms,
            projected_100_files_ms: None,
            files_per_sec: rep.succeeded as f64 / secs,
            mb_written_to_disk: grs_sidecar_mb,
            disk_write_mb_per_sec: grs_sidecar_mb / secs,
            entropy_sos_eoi_verified: None,
            validation_samples: vec![],
        });
    }

    // 3. GeoRustSetter ExifTool 13.72 -stay_open 4-worker pool (embedded DNG, all 100 files)
    if let Some(exe) = modern_et.filter(|p| p.is_file()) {
        eprintln!("[bench]   B4b: GeoRustSetter ExifTool 13.72 -stay_open 4-worker pool (embedded, 100×27MB DNGs)...");
        let tmp = tempfile::tempdir()?;
        let copies = copy_files_to_dir(heavy_raws, tmp.path())?;
        let pool = ExifToolPool::new(ExifToolPoolConfig {
            executable: Some(exe.to_path_buf()),
            workers: 4,
            timeout: Duration::from_secs(120),
        })?;
        let _ = pool.version()?;
        let policy = WritePolicy {
            raw_mode: RawWriteMode::ExifToolEmbedded,
            dng_use_sidecar: false,
            ..Default::default()
        };
        let jobs: Vec<MetadataWriteJob> = copies
            .iter()
            .map(|p| MetadataWriteJob {
                path: p.clone(),
                patch: patch.clone(),
            })
            .collect();
        let t = Instant::now();
        let rep = apply_metadata_batch(&jobs, &policy, Some(&pool));
        let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
        let mb = rep.total_bytes_written as f64 / (1024.0 * 1024.0);
        let secs = (wall_ms / 1000.0).max(1e-9);

        let mut val_samples = Vec::new();
        if let Some(first) = copies.first() {
            val_samples.push(validate_file_with_exiftool(first)?);
        }

        raw_rows.push(WriteBenchmarkRow {
            engine: "GeoRustSetter ExifTool 13.72 -stay_open 4-worker pool (embedded DNG)".into(),
            mode_note: "Optional direct RAW/DNG embed mode via 4 parallel persistent ExifTool workers".into(),
            measured_files: copies.len(),
            succeeded: rep.succeeded,
            failed: rep.failed,
            wall_ms,
            projected_100_files_ms: None,
            files_per_sec: rep.succeeded as f64 / secs,
            mb_written_to_disk: mb,
            disk_write_mb_per_sec: mb / secs,
            entropy_sos_eoi_verified: None,
            validation_samples: val_samples,
        });
    }

    // ------------------------------------------------------------------------
    // B4c: 50 × 4K PNGs (Lossless eXIf + iTXt XMP chunk write vs ExifTool)
    // ------------------------------------------------------------------------
    let mut png_rows = Vec::new();
    let mut et1096_png_ms = None;
    let mut grs_png_ms = None;

    if !heavy_pngs.is_empty() {
        let orig_png_hashes: Vec<blake3::Hash> = heavy_pngs
            .par_iter()
            .map(|p| hash_png_idat_chunks(p))
            .collect::<Result<Vec<_>>>()?;

        if let Some(exe) = gs_et.filter(|p| p.is_file()) {
            eprintln!(
                "[bench]   B4c: GeoSetter ExifTool 10.96 cold batch ({}×4K PNGs)...",
                heavy_pngs.len()
            );
            let tmp = tempfile::tempdir()?;
            let copies = copy_files_to_dir(heavy_pngs, tmp.path())?;
            let t = Instant::now();
            let mut cmd = Command::new(exe);
            if gs_cfg.is_file() {
                cmd.arg("-config").arg(gs_cfg);
            }
            let mut child = cmd
                .args(["-charset", "filename=utf8", "-@", "-"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            {
                let stdin = child.stdin.as_mut().context("stdin")?;
                for a in b4_exiftool_write_args(gs_cfg.is_file()) {
                    writeln!(stdin, "{a}")?;
                }
                for c in &copies {
                    writeln!(stdin, "{}", c.display())?;
                }
            }
            let out = child.wait_with_output()?;
            let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
            let bytes_written = sum_file_bytes(&copies);
            let mb = bytes_written as f64 / (1024.0 * 1024.0);
            let secs = (wall_ms / 1000.0).max(1e-9);
            let ok = if out.status.success() { copies.len() } else { 0 };
            if ok > 0 {
                et1096_png_ms = Some(wall_ms);
            }
            png_rows.push(WriteBenchmarkRow {
                engine: "GeoSetter ExifTool 10.96 (cold batch PNG)".into(),
                mode_note: if ok > 0 {
                    "Single batch argfile, full PNG rewrite".into()
                } else {
                    format!(
                        "ExifTool 10.96 exited {:?}: {}",
                        out.status.code(),
                        String::from_utf8_lossy(&out.stderr).trim()
                    )
                },
                measured_files: copies.len(),
                succeeded: ok,
                failed: copies.len() - ok,
                wall_ms,
                projected_100_files_ms: None,
                files_per_sec: ok as f64 / secs,
                mb_written_to_disk: mb,
                disk_write_mb_per_sec: mb / secs,
                entropy_sos_eoi_verified: None,
                validation_samples: vec![],
            });
        }

        if let Some(exe) = modern_et.filter(|p| p.is_file()) {
            eprintln!(
                "[bench]   B4c: ExifTool 13.72 -stay_open 1 worker ({}×4K PNGs)...",
                heavy_pngs.len()
            );
            let tmp = tempfile::tempdir()?;
            let copies = copy_files_to_dir(heavy_pngs, tmp.path())?;
            let pool = ExifToolPool::new(ExifToolPoolConfig {
                executable: Some(exe.to_path_buf()),
                workers: 1,
                timeout: Duration::from_secs(60),
            })?;
            let _ = pool.version()?;
            let policy = WritePolicy::default();
            let t = Instant::now();
            let mut ok = 0usize;
            for c in &copies {
                if pool.apply_patch(c, &patch, &policy).is_ok() {
                    ok += 1;
                }
            }
            let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
            let bytes_written = sum_file_bytes(&copies);
            let mb = bytes_written as f64 / (1024.0 * 1024.0);
            let secs = (wall_ms / 1000.0).max(1e-9);
            png_rows.push(WriteBenchmarkRow {
                engine: "ExifTool 13.72 (-stay_open, 1 worker, PNG)".into(),
                mode_note: "Persistent Perl process, sequential PNG chunk rewrite".into(),
                measured_files: copies.len(),
                succeeded: ok,
                failed: copies.len() - ok,
                wall_ms,
                projected_100_files_ms: None,
                files_per_sec: ok as f64 / secs,
                mb_written_to_disk: mb,
                disk_write_mb_per_sec: mb / secs,
                entropy_sos_eoi_verified: None,
                validation_samples: vec![],
            });
        }

        // GeoRustSetter pure-Rust lossless PNG chunk writer (12-thread rayon)
        {
            eprintln!(
                "[bench]   B4c: GeoRustSetter Pure-Rust Lossless PNG Writer ({}×4K PNGs)...",
                heavy_pngs.len()
            );
            let tmp = tempfile::tempdir()?;
            let copies = copy_files_to_dir(heavy_pngs, tmp.path())?;
            let policy = WritePolicy::default();
            let jobs: Vec<MetadataWriteJob> = copies
                .iter()
                .map(|p| MetadataWriteJob {
                    path: p.clone(),
                    patch: patch.clone(),
                })
                .collect();
            let t = Instant::now();
            let rep = apply_metadata_batch(&jobs, &policy, None);
            let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
            grs_png_ms = Some(wall_ms);

            let idat_verified = copies
                .par_iter()
                .zip(orig_png_hashes.par_iter())
                .filter(|(p, orig_hash)| {
                    hash_png_idat_chunks(p)
                        .map(|h| h == **orig_hash)
                        .unwrap_or(false)
                })
                .count();

            let mut val_samples = Vec::new();
            if discover_exiftool().is_some() && !copies.is_empty() {
                for idx in [0, copies.len() / 2, copies.len() - 1] {
                    if let Some(p) = copies.get(idx) {
                        val_samples.push(validate_file_with_exiftool(p)?);
                    }
                }
            }

            let mb = rep.total_bytes_written as f64 / (1024.0 * 1024.0);
            let secs = (wall_ms / 1000.0).max(1e-9);
            png_rows.push(WriteBenchmarkRow {
                engine: "GeoRustSetter Lossless PNG Chunk Writer (12-thread Rust)".into(),
                mode_note: "Surgical PNG eXIf + iTXt(XMP) chunk splice, 100% IDAT byte-identical"
                    .into(),
                measured_files: copies.len(),
                succeeded: rep.succeeded,
                failed: rep.failed,
                wall_ms,
                projected_100_files_ms: None,
                files_per_sec: rep.succeeded as f64 / secs,
                mb_written_to_disk: mb,
                disk_write_mb_per_sec: mb / secs,
                entropy_sos_eoi_verified: Some(idat_verified),
                validation_samples: val_samples,
            });
        }
    }

    // ------------------------------------------------------------------------
    // B4d: 20 × 10 MiB MP4 Clips (ISO 6709 GPS + XMP uuid write vs ExifTool)
    // ------------------------------------------------------------------------
    let mut mp4_rows = Vec::new();
    let mut et1096_mp4_ms = None;
    let mut et1372_mp4_1w_ms = None;
    let mut grs_mp4_ms = None;

    if !heavy_mp4s.is_empty() {
        let orig_mdat_hashes: Vec<blake3::Hash> = heavy_mp4s
            .par_iter()
            .map(|p| hash_mp4_mdat_payload(p))
            .collect::<Result<Vec<_>>>()?;

        if let Some(exe) = gs_et.filter(|p| p.is_file()) {
            eprintln!(
                "[bench]   B4d: GeoSetter ExifTool 10.96 cold batch ({}×10MB MP4s)...",
                heavy_mp4s.len()
            );
            let tmp = tempfile::tempdir()?;
            let copies = copy_files_to_dir(heavy_mp4s, tmp.path())?;
            let t = Instant::now();
            let mut child = Command::new(exe)
                .args(["-charset", "filename=utf8", "-@", "-"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            {
                let stdin = child.stdin.as_mut().context("stdin")?;
                for a in b4_mp4_exiftool_write_args() {
                    writeln!(stdin, "{a}")?;
                }
                for c in &copies {
                    writeln!(stdin, "{}", c.display())?;
                }
            }
            let out = child.wait_with_output()?;
            let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
            let bytes_written = sum_file_bytes(&copies);
            let mb = bytes_written as f64 / (1024.0 * 1024.0);
            let secs = (wall_ms / 1000.0).max(1e-9);
            let ok = if out.status.success() { copies.len() } else { 0 };
            if ok > 0 {
                et1096_mp4_ms = Some(wall_ms);
            }
            mp4_rows.push(WriteBenchmarkRow {
                engine: "GeoSetter ExifTool 10.96 (cold batch MP4)".into(),
                mode_note: if ok > 0 {
                    "Full MP4 rewrite (Keys/UserData GPSCoordinates + XMP)".into()
                } else {
                    format!(
                        "ExifTool 10.96 exited {:?}: {}",
                        out.status.code(),
                        String::from_utf8_lossy(&out.stderr).trim()
                    )
                },
                measured_files: copies.len(),
                succeeded: ok,
                failed: copies.len() - ok,
                wall_ms,
                projected_100_files_ms: None,
                files_per_sec: ok as f64 / secs,
                mb_written_to_disk: mb,
                disk_write_mb_per_sec: mb / secs,
                entropy_sos_eoi_verified: None,
                validation_samples: vec![],
            });
        }

        if let Some(exe) = modern_et.filter(|p| p.is_file()) {
            eprintln!(
                "[bench]   B4d: ExifTool 13.72 -stay_open 1 worker ({}×10MB MP4s)...",
                heavy_mp4s.len()
            );
            let tmp = tempfile::tempdir()?;
            let copies = copy_files_to_dir(heavy_mp4s, tmp.path())?;
            let pool = ExifToolPool::new(ExifToolPoolConfig {
                executable: Some(exe.to_path_buf()),
                workers: 1,
                timeout: Duration::from_secs(60),
            })?;
            let _ = pool.version()?;
            let base_args = b4_mp4_exiftool_write_args();
            let t = Instant::now();
            let mut ok = 0usize;
            for c in &copies {
                let mut args = base_args.clone();
                args.push(c.to_string_lossy().into_owned());
                if pool
                    .execute(&args)
                    .is_ok_and(|o| !o.stderr.contains("Error:"))
                {
                    ok += 1;
                }
            }
            let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
            let bytes_written = sum_file_bytes(&copies);
            let mb = bytes_written as f64 / (1024.0 * 1024.0);
            let secs = (wall_ms / 1000.0).max(1e-9);
            if ok > 0 {
                et1372_mp4_1w_ms = Some(wall_ms);
            }
            mp4_rows.push(WriteBenchmarkRow {
                engine: "ExifTool 13.72 (-stay_open, 1 worker, MP4)".into(),
                mode_note: "Persistent Perl process, full MP4 rewrite".into(),
                measured_files: copies.len(),
                succeeded: ok,
                failed: copies.len() - ok,
                wall_ms,
                projected_100_files_ms: None,
                files_per_sec: ok as f64 / secs,
                mb_written_to_disk: mb,
                disk_write_mb_per_sec: mb / secs,
                entropy_sos_eoi_verified: None,
                validation_samples: vec![],
            });
        }

        // GeoRustSetter pure-Rust lossless ISO 6709 + XMP MP4 writer (12-thread rayon)
        {
            eprintln!(
                "[bench]   B4d: GeoRustSetter Pure-Rust Lossless MP4 ISO 6709 Writer ({}×10MB MP4s)...",
                heavy_mp4s.len()
            );
            let tmp = tempfile::tempdir()?;
            let copies = copy_files_to_dir(heavy_mp4s, tmp.path())?;
            let policy = WritePolicy::default();
            let jobs: Vec<MetadataWriteJob> = copies
                .iter()
                .map(|p| MetadataWriteJob {
                    path: p.clone(),
                    patch: patch.clone(),
                })
                .collect();
            let t = Instant::now();
            let rep = apply_metadata_batch(&jobs, &policy, None);
            let wall_ms = t.elapsed().as_secs_f64() * 1000.0;
            if rep.succeeded > 0 {
                grs_mp4_ms = Some(wall_ms);
            }

            let mdat_verified = copies
                .par_iter()
                .zip(orig_mdat_hashes.par_iter())
                .filter(|(p, orig_hash)| {
                    hash_mp4_mdat_payload(p)
                        .map(|h| h == **orig_hash)
                        .unwrap_or(false)
                })
                .count();

            let mut val_samples = Vec::new();
            if discover_exiftool().is_some() && !copies.is_empty() && rep.succeeded > 0 {
                for idx in [0, copies.len() - 1] {
                    if let Some(p) = copies.get(idx) {
                        val_samples.push(validate_file_with_exiftool(p)?);
                    }
                }
            }

            let mb = rep.total_bytes_written as f64 / (1024.0 * 1024.0);
            let secs = (wall_ms / 1000.0).max(1e-9);
            mp4_rows.push(WriteBenchmarkRow {
                engine: "GeoRustSetter Pure-Rust Lossless MP4 Writer (12-thread Rust)".into(),
                mode_note: "ISO 6709 ©xyz + QuickTime Keys + XMP uuid, zero mdat rewrite"
                    .into(),
                measured_files: copies.len(),
                succeeded: rep.succeeded,
                failed: rep.failed,
                wall_ms,
                projected_100_files_ms: None,
                files_per_sec: rep.succeeded as f64 / secs,
                mb_written_to_disk: mb,
                disk_write_mb_per_sec: mb / secs,
                entropy_sos_eoi_verified: Some(mdat_verified),
                validation_samples: val_samples,
            });
        }
    }

    Ok(B4Results {
        jpeg_100x24mp: jpeg_rows,
        raw_100x27mb_dng: raw_rows,
        png_50x4k: png_rows,
        mp4_20x10mb: mp4_rows,
        speedup_jpeg_splice_vs_et1096_batch: et1096_jpeg_batch_ms
            .map(|m| m / grs_splice_ms.max(0.001)),
        speedup_jpeg_inplace_xmp_vs_et1096_batch: et1096_jpeg_batch_ms
            .map(|m| m / grs_inplace_ms.max(0.001)),
        speedup_raw_sidecar_vs_et1096_embedded: et1096_raw_ms
            .map(|m| m / grs_sidecar_ms.max(0.001)),
        nvme_write_reduction_raw_sidecar_x: et1096_raw_mb
            .map(|m| m / grs_sidecar_mb.max(1e-6)),
        speedup_png_grs_vs_et1096_batch: et1096_png_ms
            .zip(grs_png_ms)
            .map(|(e, g)| e / g.max(0.001)),
        speedup_mp4_grs_vs_et1096_batch: et1096_mp4_ms
            .zip(grs_mp4_ms)
            .map(|(e, g)| e / g.max(0.001)),
        speedup_mp4_grs_vs_et1372_stay_open: et1372_mp4_1w_ms
            .zip(grs_mp4_ms)
            .map(|(e, g)| e / g.max(0.001)),
    })
}

// ============================================================================
// B5: High-Density 50,000-Point GPX Track Load + 1,000-Photo Sync + Simplification + Clustering
// ============================================================================

fn run_b5(tracks_dir: &Path, flat_tree_dir: &Path) -> Result<B5Results> {
    eprintln!("[bench] === B5: 50,000-Point GPX Load + 1,000-Photo Sync + Simplification + Map Clustering ===");
    let mut gpx_files: Vec<PathBuf> = fs::read_dir(tracks_dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("gpx"))
        })
        .collect();
    gpx_files.sort();

    // 1. Parse all 5 GPX files (50,000 trackpoints)
    let t_parse = Instant::now();
    let tracks = load_tracks(&gpx_files)?;
    let gpx_parse_ms = t_parse.elapsed().as_secs_f64() * 1000.0;
    let total_track_points: usize = tracks.iter().map(|t| t.point_count()).sum();
    let gpx_points_per_sec = total_track_points as f64 / (gpx_parse_ms / 1000.0).max(1e-9);

    // 2. Douglas-Peucker simplification (epsilon = 5.0m) across all 50,000 pts
    let t_dp = Instant::now();
    let simplified: Vec<_> = tracks.iter().map(|t| simplify_track(t, 5.0)).collect();
    let douglas_peucker_ms = t_dp.elapsed().as_secs_f64() * 1000.0;
    let simplified_points: usize = simplified.iter().map(|t| t.point_count()).sum();
    let reduction_ratio = if simplified_points > 0 {
        total_track_points as f64 / simplified_points as f64
    } else {
        0.0
    };

    // 3. Sync all 1,000 photos in flat_tree/ with +12s clock drift + interpolation + heading
    let records = scan_directory(flat_tree_dir, true, |_| {})?;
    let photo_times: Vec<(PathBuf, i64)> = records
        .iter()
        .filter_map(|r| r.taken_at_unix_ms.map(|ts| (r.path.clone(), ts)))
        .collect();
    let sync_opts = TrackSyncOptions {
        max_diff_secs: 3600,
        interpolate: true,
        past_points_only: false,
        compute_heading: true,
        camera_clock_offset_secs: 12,
        timezone_offset_secs: 0,
    };
    let t_sync = Instant::now();
    let matches = sync_photos_to_tracks(&photo_times, &tracks, &sync_opts);
    let sync_ms = t_sync.elapsed().as_secs_f64() * 1000.0;
    let photos_matched = matches.iter().filter(|m| m.matched).count();
    let photos_interpolated = matches.iter().filter(|m| m.interpolated).count();
    let sync_photos_per_sec = photo_times.len() as f64 / (sync_ms / 1000.0).max(1e-9);

    // 4. Viewport cluster 50,000 pins at zoom 3 (world) & zoom 8
    let mut pins = Vec::with_capacity(total_track_points);
    let mut id = 1u64;
    for trk in &tracks {
        for seg in &trk.segments {
            for pt in &seg.points {
                pins.push(GeoPin {
                    id,
                    lat: pt.lat,
                    lon: pt.lon,
                });
                id += 1;
            }
        }
    }
    let world = BBox::world();
    let t_c3 = Instant::now();
    let clusters_z3 = cluster_viewport(
        &pins,
        &world,
        &ClusterOptions {
            zoom: 3.0,
            ..Default::default()
        },
    );
    let cluster_50k_zoom3_ms = t_c3.elapsed().as_secs_f64() * 1000.0;

    let t_c8 = Instant::now();
    let clusters_z8 = cluster_viewport(
        &pins,
        &world,
        &ClusterOptions {
            zoom: 8.0,
            ..Default::default()
        },
    );
    let cluster_50k_zoom8_ms = t_c8.elapsed().as_secs_f64() * 1000.0;

    Ok(B5Results {
        track_files: tracks.len(),
        total_track_points,
        gpx_parse_ms,
        gpx_points_per_sec,
        douglas_peucker_ms,
        simplified_points,
        reduction_ratio,
        photos_synced_total: photo_times.len(),
        photos_matched,
        photos_interpolated,
        sync_ms,
        sync_photos_per_sec,
        cluster_50k_zoom3_ms,
        cluster_50k_zoom3_clusters: clusters_z3.len(),
        cluster_50k_zoom8_ms,
        cluster_50k_zoom8_clusters: clusters_z8.len(),
        geosetter_max_visible_points_cap: 2500,
    })
}

// ============================================================================
// B6: Reverse Geocoding + Elevation + Buddy RAW↔JPEG Sync
// ============================================================================

fn build_200_worldwide_coords() -> Vec<(f64, f64)> {
    // 20 distinct anchor cities spanning all inhabited continents, each perturbed across 10 unique offsets = 200 distinct coords
    const ANCHORS: &[(f64, f64)] = &[
        (55.7558, 37.6173),   // Moscow
        (46.5197, 6.6323),    // Lausanne
        (48.8566, 2.3522),    // Paris
        (51.5074, -0.1278),   // London
        (52.5200, 13.4050),   // Berlin
        (41.9028, 12.4964),   // Rome
        (64.1466, -21.9426),  // Reykjavik
        (35.6762, 139.6503),  // Tokyo
        (37.5665, 126.9780),  // Seoul
        (1.3521, 103.8198),   // Singapore
        (25.2048, 55.2708),   // Dubai
        (28.6139, 77.2090),   // New Delhi
        (-33.8688, 151.2093), // Sydney
        (-36.8485, 174.7633), // Auckland
        (40.7128, -74.0060),  // New York
        (37.7749, -122.4194), // San Francisco
        (49.2827, -123.1207), // Vancouver
        (-34.6037, -58.3816), // Buenos Aires
        (-22.9068, -43.1729), // Rio de Janeiro
        (-33.9249, 18.4241),  // Cape Town
    ];
    let mut coords = Vec::with_capacity(200);
    for (ai, &(lat, lon)) in ANCHORS.iter().enumerate() {
        for j in 0..10usize {
            let dlat = ((j as f64) - 4.5) * 0.08 + ((ai % 3) as f64) * 0.013;
            let dlon = (((j * 3) % 10) as f64 - 4.5) * 0.09;
            coords.push((
                (lat + dlat).clamp(-89.0, 89.0),
                (lon + dlon).clamp(-179.0, 179.0),
            ));
        }
    }
    coords
}

fn probe_online_reverse_geocode_3() -> Vec<HttpProbeSample> {
    let urls = [
        "https://nominatim.openstreetmap.org/reverse?format=jsonv2&lat=46.5197&lon=6.6323",
        "https://nominatim.openstreetmap.org/reverse?format=jsonv2&lat=35.6762&lon=139.6503",
        "https://nominatim.openstreetmap.org/reverse?format=jsonv2&lat=-33.8688&lon=151.2093",
    ];
    let mut results = Vec::new();
    for (idx, url) in urls.iter().enumerate() {
        if idx > 0 {
            // Respect Nominatim 1 req/s rate limit so our probe is polite
            std::thread::sleep(Duration::from_millis(1100));
        }
        let t = Instant::now();
        let output = Command::new("curl.exe")
            .args([
                "-sS",
                "--max-time",
                "5",
                "-w",
                "\nHTTP_STATUS:%{http_code}",
                "-A",
                "GeoRustSetter-Bench/0.1 (https://github.com/klanva/GeoRustSetter)",
                url,
            ])
            .output();
        let latency_ms = t.elapsed().as_secs_f64() * 1000.0;
        match output {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                let status_code = text
                    .lines()
                    .rev()
                    .find_map(|l| l.strip_prefix("HTTP_STATUS:"))
                    .unwrap_or("unknown")
                    .trim()
                    .to_string();
                let ok = status_code == "200";
                results.push(HttpProbeSample {
                    url: (*url).into(),
                    ok,
                    latency_ms,
                    note: format!("HTTP {status_code}"),
                });
            }
            Ok(out) => {
                results.push(HttpProbeSample {
                    url: (*url).into(),
                    ok: false,
                    latency_ms,
                    note: format!(
                        "curl exit {:?}: {}",
                        out.status.code(),
                        String::from_utf8_lossy(&out.stderr).trim()
                    ),
                });
            }
            Err(e) => {
                results.push(HttpProbeSample {
                    url: (*url).into(),
                    ok: false,
                    latency_ms,
                    note: format!("curl unavailable: {e}"),
                });
            }
        }
    }
    results
}

fn run_b6(geonames_dir: &Path, flat_tree_dir: &Path) -> Result<B6Results> {
    eprintln!("[bench] === B6: Offline Reverse Geocoding + SRTM Elevation + Buddy RAW↔JPEG Sync ===");
    let tmp = tempfile::tempdir()?;

    // 1. Cold TSV build + .grsgeo cache save/load
    let (geocoder, geonames_tsv_build_ms, grsgeo_cache_bytes, grsgeo_cache_load_ms) =
        if geonames_dir.join("cities5000.txt").is_file() {
            let t_tsv = Instant::now();
            let g = OfflineGeocoder::from_geonames_dir(geonames_dir)?;
            let tsv_ms = t_tsv.elapsed().as_secs_f64() * 1000.0;

            let cache_path = tmp.path().join("geonames.grsgeo");
            g.save_cache(&cache_path)?;
            let cache_bytes = fs::metadata(&cache_path)?.len();

            let t_load = Instant::now();
            let g_cached = OfflineGeocoder::load_cache(&cache_path)?;
            let load_ms = t_load.elapsed().as_secs_f64() * 1000.0;

            (g_cached, tsv_ms, cache_bytes, load_ms)
        } else {
            let t_fb = Instant::now();
            let g = OfflineGeocoder::builtin_fallback();
            let fb_ms = t_fb.elapsed().as_secs_f64() * 1000.0;
            (g, fb_ms, 0, 0.0)
        };

    // 2. 200 distinct worldwide coordinates: sequential & 12-thread batch (100x repeats for precise sub-us timing)
    let coords = build_200_worldwide_coords();
    const REPEATS: usize = 100;

    let mut sample_cities = Vec::new();
    let mut hits = 0usize;
    for (idx, &(lat, lon)) in coords.iter().enumerate() {
        if let Some(place) = geocoder.reverse_geocode(lat, lon) {
            hits += 1;
            if idx % 20 == 0 && sample_cities.len() < 10 {
                sample_cities.push(format!(
                    "{} ({}, {:.1} km)",
                    place.name, place.country_code, place.distance_km
                ));
            }
        }
    }

    let t_seq = Instant::now();
    let mut seq_sink = 0usize;
    for _ in 0..REPEATS {
        for &(lat, lon) in &coords {
            if geocoder.reverse_geocode(lat, lon).is_some() {
                seq_sink += 1;
            }
        }
    }
    let seq_total_ms = t_seq.elapsed().as_secs_f64() * 1000.0;
    let _ = seq_sink;
    let reverse_geocode_200_seq_ms = seq_total_ms / REPEATS as f64;
    let reverse_geocode_seq_us_per_query =
        (reverse_geocode_200_seq_ms * 1000.0) / coords.len() as f64;

    let t_par = Instant::now();
    let mut par_sink = 0usize;
    for _ in 0..REPEATS {
        let res = geocoder.reverse_geocode_batch(&coords);
        par_sink += res.iter().filter(|r| r.is_some()).count();
    }
    let par_total_ms = t_par.elapsed().as_secs_f64() * 1000.0;
    let _ = par_sink;
    let reverse_geocode_200_batch_12t_ms = par_total_ms / REPEATS as f64;
    let reverse_geocode_batch_us_per_query =
        (reverse_geocode_200_batch_12t_ms * 1000.0) / coords.len() as f64;

    // 3. Elevation: GeoNames fallback on 200 coords + SRTM3 mmap bilinear tile on 200 coords inside N46E008.hgt
    let srtm_dir = tmp.path().join("srtm");
    fs::create_dir_all(&srtm_dir)?;
    let empty_provider = SrtmElevationProvider::new(&srtm_dir);
    let t_ele_gn = Instant::now();
    for _ in 0..REPEATS {
        let _ = empty_provider.elevation_batch(&coords, Some(&geocoder));
    }
    let elevation_200_geonames_fallback_ms =
        (t_ele_gn.elapsed().as_secs_f64() * 1000.0) / REPEATS as f64;

    // Write synthetic valid SRTM3 tile N46E008.hgt (1201×1201 big-endian i16 = 2,884,802 bytes)
    let tile_path = srtm_dir.join("N46E008.hgt");
    {
        let mut tile_bytes = Vec::with_capacity(SRTM3_SAMPLES * SRTM3_SAMPLES * 2);
        for row in 0..SRTM3_SAMPLES {
            for col in 0..SRTM3_SAMPLES {
                let elev = (800 + ((row + col) % 2400)) as i16;
                tile_bytes.extend_from_slice(&elev.to_be_bytes());
            }
        }
        File::create(&tile_path)?.write_all(&tile_bytes)?;
    }
    let srtm_provider = SrtmElevationProvider::new(&srtm_dir);
    let tile_coords: Vec<(f64, f64)> = (0..200)
        .map(|i| {
            let lat = 46.02 + (i as f64) * 0.0045;
            let lon = 8.02 + ((i * 7) % 200) as f64 * 0.0045;
            (lat, lon)
        })
        .collect();
    // Prime mmap once
    let _ = srtm_provider.elevation_srtm(46.5, 8.5);
    let t_srtm = Instant::now();
    let mut srtm_sink = 0usize;
    for _ in 0..REPEATS {
        for &(lat, lon) in &tile_coords {
            if srtm_provider.elevation_srtm(lat, lon).is_some() {
                srtm_sink += 1;
            }
        }
    }
    let _ = srtm_sink;
    let elevation_200_srtm3_mmap_ms = (t_srtm.elapsed().as_secs_f64() * 1000.0) / REPEATS as f64;
    let elevation_srtm3_us_per_query =
        (elevation_200_srtm3_mmap_ms * 1000.0) / tile_coords.len() as f64;

    // 4. Real 3-call polite HTTP online reverse-geocoding probe (Nominatim, 5s timeout)
    eprintln!("[bench]   B6: Running 3-call live HTTP Nominatim RTT probe (5s timeout)...");
    let http_online_probe = probe_online_reverse_geocode_3();

    // 5. Buddy RAW↔JPEG sync across 5 nested subfolders (200 pairs)
    eprintln!("[bench]   B6: Buddy RAW↔JPEG sync across 5 nested subfolders (200 pairs)...");
    let buddy_src = flat_tree_dir.join("buddy_pairs");
    let buddy_tmp = tmp.path().join("buddy_pairs_run");
    copy_dir_recursive(&buddy_src, &buddy_tmp)?;
    let opts = BuddySyncOptions {
        recursive: true,
        prefix_len: None,
        require_same_taken_date: true,
        max_taken_diff_secs: 2,
        direction: BuddySyncDirection::LeftToRight,
        copy_geo: true,
        copy_location: true,
        copy_editorial: true,
        dry_run: false,
        write_policy: WritePolicy::default(),
    };
    let t_buddy = Instant::now();
    let buddy_rep = sync_buddy_files(&buddy_tmp, &buddy_tmp, &opts)?;
    let buddy_sync_ms = t_buddy.elapsed().as_secs_f64() * 1000.0;
    let buddy_pairs_per_sec =
        buddy_rep.files_updated as f64 / (buddy_sync_ms / 1000.0).max(1e-9);

    Ok(B6Results {
        geonames_city_count: geocoder.len(),
        geonames_tsv_build_ms,
        grsgeo_cache_bytes,
        grsgeo_cache_load_ms,
        reverse_geocode_200_seq_ms,
        reverse_geocode_seq_us_per_query,
        reverse_geocode_200_batch_12t_ms,
        reverse_geocode_batch_us_per_query,
        reverse_geocode_hits: hits,
        sample_cities,
        elevation_200_geonames_fallback_ms,
        elevation_200_srtm3_mmap_ms,
        elevation_srtm3_us_per_query,
        http_online_probe,
        buddy_pairs_total: buddy_rep.scanned_left,
        buddy_pairs_matched: buddy_rep.pairs_matched,
        buddy_files_updated: buddy_rep.files_updated,
        buddy_files_failed: buddy_rep.files_failed,
        buddy_sync_ms,
        buddy_pairs_per_sec,
    })
}

// ============================================================================
// Top-Level Benchmark Orchestrator
// ============================================================================

pub fn run_all_benchmarks(
    corpus_dir: &Path,
    geonames_dir: &Path,
    out_json: &Path,
) -> Result<FullBenchmarkReport> {
    let total_started = Instant::now();

    let heavy_jpegs_dir = corpus_dir.join("heavy_jpegs");
    let ultra_jpegs_dir = corpus_dir.join("ultra_jpegs");
    let heavy_raws_dir = corpus_dir.join("heavy_raws");
    let heavy_pngs_dir = corpus_dir.join("heavy_pngs");
    let heavy_mp4s_dir = corpus_dir.join("heavy_mp4s");
    let flat_tree_dir = corpus_dir.join("flat_tree");
    let tracks_dir = corpus_dir.join("tracks");

    for required in [
        &heavy_jpegs_dir,
        &ultra_jpegs_dir,
        &heavy_raws_dir,
        &flat_tree_dir,
        &tracks_dir,
    ] {
        if !required.is_dir() {
            bail!(
                "Corpus directory missing: {} — run `georustsetter bench-corpus --out {}` first",
                required.display(),
                corpus_dir.display()
            );
        }
    }

    let heavy_jpegs = collect_photos(&heavy_jpegs_dir, false);
    let ultra_jpegs = collect_photos(&ultra_jpegs_dir, false);
    let heavy_raws = collect_photos(&heavy_raws_dir, false);
    let heavy_pngs = collect_by_ext(&heavy_pngs_dir, "png");
    let heavy_mp4s = collect_by_ext(&heavy_mp4s_dir, "mp4");
    let flat_photos = collect_photos(&flat_tree_dir, true);
    let tracks_count = fs::read_dir(&tracks_dir)?
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.path()
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|x| x.eq_ignore_ascii_case("gpx"))
        })
        .count();

    let heavy_jpegs_bytes = sum_file_bytes(&heavy_jpegs);
    let ultra_jpegs_bytes = sum_file_bytes(&ultra_jpegs);
    let heavy_raws_bytes = sum_file_bytes(&heavy_raws);
    let heavy_pngs_bytes = sum_file_bytes(&heavy_pngs);
    let heavy_mp4s_bytes = sum_file_bytes(&heavy_mp4s);
    let flat_tree_bytes = sum_file_bytes(&flat_photos);

    let gs_et_path = Path::new(GEOSETTER_EXIFTOOL_PATH);
    let gs_et_ver = probe_exiftool_version(gs_et_path);
    let gs_et_opt = gs_et_ver.as_ref().map(|_| gs_et_path);

    let modern_et_path = discover_exiftool();
    let modern_et_ver = modern_et_path
        .as_deref()
        .and_then(probe_exiftool_version);

    let environment = BenchmarkEnvironment {
        timestamp_utc: Utc::now().to_rfc3339(),
        build_profile: if cfg!(debug_assertions) {
            "debug".into()
        } else {
            "release".into()
        },
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        logical_cpus: std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1),
        geosetter_exiftool_path: gs_et_opt.map(|p| p.display().to_string()),
        geosetter_exiftool_version: gs_et_ver,
        modern_exiftool_path: modern_et_path.as_ref().map(|p| p.display().to_string()),
        modern_exiftool_version: modern_et_ver,
        corpus_dir: corpus_dir.display().to_string(),
        corpus_summary: CorpusDiskSummary {
            heavy_jpegs_count: heavy_jpegs.len(),
            heavy_jpegs_bytes,
            ultra_jpegs_count: ultra_jpegs.len(),
            ultra_jpegs_bytes,
            heavy_raws_count: heavy_raws.len(),
            heavy_raws_bytes,
            heavy_pngs_count: heavy_pngs.len(),
            heavy_pngs_bytes,
            heavy_mp4s_count: heavy_mp4s.len(),
            heavy_mp4s_bytes,
            flat_tree_photos_count: flat_photos.len(),
            flat_tree_bytes,
            tracks_count,
            total_heavy_bytes: heavy_jpegs_bytes + ultra_jpegs_bytes + heavy_raws_bytes,
        },
    };

    // Empirical GeoSetter 3.5.3 tag-contract check
    eprintln!("[bench] === GeoSetter 3.5.3 Tag-Contract Empirical Compatibility Check ===");
    let sample_jpeg = heavy_jpegs
        .first()
        .context("heavy_jpegs/ is empty")?;
    let geosetter_tag_contract = run_geosetter_tag_contract_check(sample_jpeg, gs_et_opt)?;

    let b1 = run_b1(
        &heavy_jpegs_dir,
        &ultra_jpegs_dir,
        &heavy_raws_dir,
        &flat_tree_dir,
        &heavy_jpegs,
        &ultra_jpegs,
        &heavy_raws,
        &flat_photos,
        gs_et_opt,
        modern_et_path.as_deref(),
    )?;

    let et1096_flat_ms = b1
        .flat_tree_scan_1000
        .iter()
        .find(|r| r.engine.contains("10.96"))
        .map(|r| r.wall_ms);

    let b2 = run_b2(&heavy_jpegs, &ultra_jpegs, &heavy_raws)?;
    let b3 = run_b3(&flat_tree_dir, et1096_flat_ms)?;
    let b4 = run_b4(
        &heavy_jpegs,
        &heavy_raws,
        &heavy_pngs,
        &heavy_mp4s,
        gs_et_opt,
        modern_et_path.as_deref(),
    )?;
    let b5 = run_b5(&tracks_dir, &flat_tree_dir)?;
    let b6 = run_b6(geonames_dir, &flat_tree_dir)?;

    let report = FullBenchmarkReport {
        environment,
        geosetter_tag_contract,
        b1,
        b2,
        b3,
        b4,
        b5,
        b6,
        total_benchmark_wall_ms: total_started.elapsed().as_millis() as u64,
    };

    if let Some(parent) = out_json.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(out_json, serde_json::to_string_pretty(&report)?)?;

    print_markdown_summary(&report);
    Ok(report)
}

pub fn print_markdown_summary(r: &FullBenchmarkReport) {
    println!("\n================ GEORUSTSETTER BENCHMARK SUMMARY ================");
    println!(
        "Build: {} | CPUs: {} | ExifTool GeoSetter: {} | ExifTool Modern: {}",
        r.environment.build_profile,
        r.environment.logical_cpus,
        r.environment
            .geosetter_exiftool_version
            .as_deref()
            .unwrap_or("n/a"),
        r.environment
            .modern_exiftool_version
            .as_deref()
            .unwrap_or("n/a"),
    );
    println!(
        "Tag Contract (GeoSetter 10.96 <-> GeoRustSetter): FK_out={} GPS={} MakerNotes={} FK_in={} Validate={}",
        r.geosetter_tag_contract.grs_to_geosetter_foreign_keys_matched,
        r.geosetter_tag_contract.grs_to_geosetter_gps_matched,
        r.geosetter_tag_contract.grs_to_geosetter_makernotes_intact,
        r.geosetter_tag_contract.geosetter_to_grs_foreign_keys_matched,
        r.geosetter_tag_contract.exiftool_13_validate
    );

    println!("\n--- B1a: Cold Metadata Scan (220 Heavy Files, {:.1} MB) ---",
        r.environment.corpus_summary.total_heavy_bytes as f64 / (1024.0 * 1024.0));
    for row in &r.b1.heavy_scan_220 {
        println!(
            "  {:48} | {:8.1} ms | {:7.1} files/s | {:8.1} MB/s | warns={}",
            row.engine, row.wall_ms, row.files_per_sec, row.effective_mb_per_sec, row.warnings
        );
    }

    println!("\n--- B1b: Cold Metadata Scan (1,000 Flat-Tree Files) ---");
    for row in &r.b1.flat_tree_scan_1000 {
        println!(
            "  {:48} | {:8.1} ms | {:7.1} files/s | {:8.1} MB/s | warns={}",
            row.engine, row.wall_ms, row.files_per_sec, row.effective_mb_per_sec, row.warnings
        );
    }

    println!("\n--- B1c: Thumbnails (220 Heavy Files) ---");
    for row in [
        &r.b1.thumb_single_thread_baseline_grid,
        &r.b1.thumb_grs_cold_grid,
        &r.b1.thumb_grs_cold_preview,
        &r.b1.thumb_grs_warm_disk_grid,
        &r.b1.thumb_grs_warm_ram_grid,
    ] {
        println!(
            "  {:40} | {:8.1} ms | {:7.1} img/s | ifd1={} raw={} full={} disk={} ram={} fail={}",
            row.category,
            row.wall_ms,
            row.thumbs_per_sec,
            row.origin_ifd1,
            row.origin_raw_preview,
            row.origin_full_decode,
            row.origin_cache_disk,
            row.origin_cache_ram,
            row.failed
        );
    }

    println!("\n--- B2: Rapid Scrubbing Preview (1920px, 100 Heavy Photos) ---");
    for d in [
        &r.b2.cold_sequential_preview_1920,
        &r.b2.warm_disk_cache_preview_1920,
        &r.b2.warm_ram_cache_preview_1920,
        &r.b2.parallel_12t_preview_prewarm_100,
    ] {
        println!(
            "  {:38} | p50={:6.2}ms p95={:6.2}ms p99={:6.2}ms | {:8.1} FPS",
            d.label, d.p50_ms, d.p95_ms, d.p99_ms, d.sustained_fps
        );
    }

    println!("\n--- B3: Warm Reopen, Filter & Spatial Search ---");
    println!(
        "  1k real flat_tree warm reopen: {:.2} ms (walk={:.2}ms delta={:.2}ms query={:.2}ms)",
        r.b3.flat_1000_warm_total_reopen_ms,
        r.b3.flat_1000_warm_walk_stat_ms,
        r.b3.flat_1000_warm_delta_plan_ms,
        r.b3.flat_1000_warm_query_all_ms
    );
    println!(
        "  10k scale: upsert={:.1}ms | delta={:.2}ms | reload_10k={:.2}ms | filter={:.2}ms ({} hits) | bbox={:.2}ms ({} pins) | nearby50km={:.2}ms ({} hits)",
        r.b3.scale_10k_upsert_ms,
        r.b3.scale_10k_warm_delta_plan_ms,
        r.b3.scale_10k_warm_reload_folder_ms,
        r.b3.scale_10k_multifacet_filter_ms,
        r.b3.scale_10k_multifacet_hits,
        r.b3.scale_10k_rtree_bbox_pins_ms,
        r.b3.scale_10k_rtree_bbox_hits,
        r.b3.scale_10k_rtree_nearby_50km_ms,
        r.b3.scale_10k_rtree_nearby_hits
    );

    println!("\n--- B4a: Batch Metadata Write (100×24MP JPEGs) ---");
    for row in &r.b4.jpeg_100x24mp {
        println!(
            "  {:52} | {:8.1} ms | {:7.1} f/s | {:7.2} MB written | ok={}/{}",
            row.engine,
            row.wall_ms,
            row.files_per_sec,
            row.mb_written_to_disk,
            row.succeeded,
            row.measured_files
        );
    }

    println!("\n--- B4b: Batch Metadata Write (100×27MB DNGs) ---");
    for row in &r.b4.raw_100x27mb_dng {
        println!(
            "  {:52} | {:8.1} ms | {:7.1} f/s | {:7.2} MB written | ok={}/{}",
            row.engine,
            row.wall_ms,
            row.files_per_sec,
            row.mb_written_to_disk,
            row.succeeded,
            row.measured_files
        );
    }

    if !r.b4.png_50x4k.is_empty() {
        println!("\n--- B4c: Batch Metadata Write (50×4K PNGs) ---");
        for row in &r.b4.png_50x4k {
            println!(
                "  {:52} | {:8.1} ms | {:7.1} f/s | {:7.2} MB written | ok={}/{}",
                row.engine,
                row.wall_ms,
                row.files_per_sec,
                row.mb_written_to_disk,
                row.succeeded,
                row.measured_files
            );
        }
    }

    if !r.b4.mp4_20x10mb.is_empty() {
        println!("\n--- B4d: Batch Metadata Write (20×10MB MP4s) ---");
        for row in &r.b4.mp4_20x10mb {
            println!(
                "  {:52} | {:8.1} ms | {:7.1} f/s | {:7.2} MB written | ok={}/{}",
                row.engine,
                row.wall_ms,
                row.files_per_sec,
                row.mb_written_to_disk,
                row.succeeded,
                row.measured_files
            );
        }
    }

    println!("\n--- B5: 50,000-pt GPX + 1,000-Photo Sync + Simplification + Clustering ---");
    println!(
        "  GPX parse ({} pts): {:.2} ms ({:.0} pts/s) | DP simplify -> {} pts: {:.2} ms",
        r.b5.total_track_points,
        r.b5.gpx_parse_ms,
        r.b5.gpx_points_per_sec,
        r.b5.simplified_points,
        r.b5.douglas_peucker_ms
    );
    println!(
        "  Sync ({}/{} matched, {} interp): {:.2} ms ({:.0} photos/s) | Cluster 50k z3={:.2}ms ({} cls), z8={:.2}ms ({} cls)",
        r.b5.photos_matched,
        r.b5.photos_synced_total,
        r.b5.photos_interpolated,
        r.b5.sync_ms,
        r.b5.sync_photos_per_sec,
        r.b5.cluster_50k_zoom3_ms,
        r.b5.cluster_50k_zoom3_clusters,
        r.b5.cluster_50k_zoom8_ms,
        r.b5.cluster_50k_zoom8_clusters
    );

    println!("\n--- B6: Reverse Geocoding + Elevation + Buddy Sync ---");
    println!(
        "  GeoNames ({} cities): TSV build={:.1}ms | .grsgeo load={:.1}ms | 200 coords seq={:.3}ms ({:.2} us/q) | 12t={:.3}ms ({:.2} us/q)",
        r.b6.geonames_city_count,
        r.b6.geonames_tsv_build_ms,
        r.b6.grsgeo_cache_load_ms,
        r.b6.reverse_geocode_200_seq_ms,
        r.b6.reverse_geocode_seq_us_per_query,
        r.b6.reverse_geocode_200_batch_12t_ms,
        r.b6.reverse_geocode_batch_us_per_query
    );
    println!(
        "  Elevation: 200 SRTM3 mmap={:.3}ms ({:.3} us/q) | 200 GeoNames fallback={:.3}ms",
        r.b6.elevation_200_srtm3_mmap_ms,
        r.b6.elevation_srtm3_us_per_query,
        r.b6.elevation_200_geonames_fallback_ms
    );
    println!(
        "  Buddy sync (5 nested dirs): {}/{} matched, {} updated, {} failed in {:.1} ms ({:.1} pairs/s)",
        r.b6.buddy_pairs_matched,
        r.b6.buddy_pairs_total,
        r.b6.buddy_files_updated,
        r.b6.buddy_files_failed,
        r.b6.buddy_sync_ms,
        r.b6.buddy_pairs_per_sec
    );
    println!("=================================================================\n");
}
