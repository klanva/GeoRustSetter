mod bench;
mod corpus;

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Instant, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use grs_core::{
    apply_metadata_batch, read_photo_metadata, scan_directory, sync_buddy_files_with_exiftool,
    BuddySyncDirection, BuddySyncOptions, ExifToolPool, FieldPatch, HeadingRef, JpegWriteMode,
    MetadataPatch, MetadataWriteJob, PhotoFormat, PhotoRecord, RawWriteMode, WritePolicy,
};
use grs_geo::{
    export_photos_csv, export_photos_gpx, export_photos_kml, load_tracks, sync_photos_to_tracks,
    OfflineGeocoder, SrtmElevationProvider, TrackSyncOptions,
};
use grs_index::{CatalogDb, FileStat};
use grs_thumb::{ThumbEngine, ThumbVariant};
use rayon::prelude::*;
use serde::Serialize;
use walkdir::WalkDir;

use crate::bench::run_all_benchmarks;
use crate::corpus::{generate_corpus, CorpusConfig};

#[derive(Parser, Debug)]
#[command(
    name = "georustsetter",
    version,
    about = "High-performance 64-bit photo geotagging CLI & benchmark suite"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliThumbVariant {
    Grid,
    Medium,
    Preview,
}

impl From<CliThumbVariant> for ThumbVariant {
    fn from(v: CliThumbVariant) -> Self {
        match v {
            CliThumbVariant::Grid => ThumbVariant::Grid,
            CliThumbVariant::Medium => ThumbVariant::Medium,
            CliThumbVariant::Preview => ThumbVariant::Preview,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliRawMode {
    Sidecar,
    Exiftool,
}

impl From<CliRawMode> for RawWriteMode {
    fn from(v: CliRawMode) -> Self {
        match v {
            CliRawMode::Sidecar => RawWriteMode::XmpSidecar,
            CliRawMode::Exiftool => RawWriteMode::ExifToolEmbedded,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliJpegMode {
    Splice,
    Inplace,
    Exiftool,
}

impl From<CliJpegMode> for JpegWriteMode {
    fn from(v: CliJpegMode) -> Self {
        match v {
            CliJpegMode::Splice => JpegWriteMode::SurgicalSegmentSplice,
            CliJpegMode::Inplace => JpegWriteMode::InPlaceXmpIfFits,
            CliJpegMode::Exiftool => JpegWriteMode::ExifToolFallback,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliExportFormat {
    Gpx,
    Kml,
    Csv,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliBuddyDirection {
    LeftToRight,
    RightToLeft,
    Both,
}

impl From<CliBuddyDirection> for BuddySyncDirection {
    fn from(v: CliBuddyDirection) -> Self {
        match v {
            CliBuddyDirection::LeftToRight => BuddySyncDirection::LeftToRight,
            CliBuddyDirection::RightToLeft => BuddySyncDirection::RightToLeft,
            CliBuddyDirection::Both => BuddySyncDirection::FillMissingBothWays,
        }
    }
}

#[derive(Args, Debug)]
struct TagArgs {
    /// One or more photo files or directories.
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    /// Latitude in decimal degrees (-90..90).
    #[arg(long, allow_hyphen_values = true)]
    lat: Option<f64>,
    /// Longitude in decimal degrees (-180..180).
    #[arg(long, allow_hyphen_values = true)]
    lon: Option<f64>,
    /// Altitude in meters (negative supported).
    #[arg(long, allow_hyphen_values = true)]
    alt: Option<f64>,
    /// Camera viewing heading in degrees (0..360, True North).
    #[arg(long, allow_hyphen_values = true)]
    heading: Option<f64>,
    /// City name (IPTC + XMP).
    #[arg(long)]
    city: Option<String>,
    /// State / Province (IPTC + XMP).
    #[arg(long)]
    state: Option<String>,
    /// Country name (IPTC + XMP).
    #[arg(long)]
    country: Option<String>,
    /// ISO 2- or 3-letter country code.
    #[arg(long)]
    country_code: Option<String>,
    /// Sublocation / landmark.
    #[arg(long)]
    sublocation: Option<String>,
    /// Editorial title.
    #[arg(long)]
    title: Option<String>,
    /// Editorial caption / description.
    #[arg(long)]
    caption: Option<String>,
    /// Comma-separated keywords (replaces existing keywords).
    #[arg(long, value_delimiter = ',')]
    keywords: Option<Vec<String>>,
    /// Star rating (1..5).
    #[arg(long, value_parser = clap::value_parser!(i8).range(1..=5))]
    rating: Option<i8>,
    /// GeoSetter foreign keys to append (comma-separated).
    #[arg(long, value_delimiter = ',')]
    foreign_keys: Vec<String>,
    /// RAW/DNG write strategy (`sidecar` pure Rust or `exiftool` embedded pool).
    #[arg(long, value_enum, default_value_t = CliRawMode::Sidecar)]
    raw_mode: CliRawMode,
    /// JPEG write strategy (`splice` lossless, `inplace` XMP, or `exiftool`).
    #[arg(long, value_enum, default_value_t = CliJpegMode::Splice)]
    jpeg_mode: CliJpegMode,
    /// Recurse into directory arguments.
    #[arg(long)]
    recursive: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Fast parallel header-only metadata scan (with optional SQLite WAL delta index).
    Scan {
        /// Folder containing photos to scan.
        dir: PathBuf,
        /// Scan nested subfolders recursively (Flat Mode).
        #[arg(long)]
        recursive: bool,
        /// Output structured JSON instead of human-readable summary.
        #[arg(long)]
        json: bool,
        /// Optional SQLite catalog path for delta-indexed warm reopens.
        #[arg(long)]
        db: Option<PathBuf>,
    },

    /// Parallel 12-thread SIMD thumbnail & RAW preview prewarm.
    Thumbs {
        /// Folder containing photos.
        dir: PathBuf,
        /// Target thumbnail resolution profile.
        #[arg(long, value_enum, default_value_t = CliThumbVariant::Grid)]
        variant: CliThumbVariant,
        /// Persistent `redb` cache path (uses ephemeral in-memory cache if omitted).
        #[arg(long)]
        cache: Option<PathBuf>,
        /// Scan nested subfolders recursively.
        #[arg(long)]
        recursive: bool,
    },

    /// Batch write GPS, heading, IPTC/XMP location, caption, keywords, and rating.
    Tag(Box<TagArgs>),

    /// Synchronize photos against one or more GPX/KML/FIT/NMEA tracks.
    SyncGpx {
        /// Folder containing photos.
        dir: PathBuf,
        /// Track files (.gpx, .kml, .fit, .nmea).
        #[arg(long, required = true, num_args = 1..)]
        tracks: Vec<PathBuf>,
        /// Maximum time difference in seconds to match a trackpoint.
        #[arg(long, default_value_t = 3600)]
        max_diff: i64,
        /// Camera clock offset in seconds (added to photo timestamp before matching).
        #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
        clock_offset: i64,
        /// Timezone offset in seconds if photo EXIF has no offset tag.
        #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
        tz_offset: i64,
        /// Scan nested subfolders recursively.
        #[arg(long)]
        recursive: bool,
        /// Persist matched GPS + altitude + heading back to photo files.
        #[arg(long)]
        write: bool,
    },

    /// Offline KD-tree reverse geocoding (GeoNames + optional SRTM elevation).
    Geocode {
        /// Folder containing geotagged photos.
        dir: PathBuf,
        /// Directory containing GeoNames TSV files (`cities5000.txt`, `admin1CodesASCII.txt`, `countryInfo.txt`).
        #[arg(long, default_value = "data/geonames")]
        geonames: PathBuf,
        /// Optional directory containing SRTM `.hgt` elevation tiles.
        #[arg(long)]
        srtm: Option<PathBuf>,
        /// Scan nested subfolders recursively.
        #[arg(long)]
        recursive: bool,
        /// Persist resolved City/State/Country/CountryCode (+ altitude if missing) to photos.
        #[arg(long)]
        write: bool,
    },

    /// Synchronize metadata across RAW ↔ JPEG buddy file pairs.
    SyncBuddy {
        /// Left folder (or shared folder when left == right to partition RAW vs non-RAW).
        left: PathBuf,
        /// Right folder.
        right: PathBuf,
        /// Match only the first N characters of the filename stem (omit for exact stem match).
        #[arg(long)]
        prefix_chars: Option<usize>,
        /// Require EXIF DateTimeOriginal to match within 2 seconds.
        #[arg(long)]
        same_date: bool,
        /// Scan nested subfolders recursively.
        #[arg(long)]
        recursive: bool,
        /// Copy direction.
        #[arg(long, value_enum, default_value_t = CliBuddyDirection::LeftToRight)]
        direction: CliBuddyDirection,
        /// Preview matches without writing any files.
        #[arg(long)]
        dry_run: bool,
    },

    /// Export geotagged photos to GeoSetter-compatible GPX, KML, or CSV.
    Export {
        /// Folder containing geotagged photos.
        dir: PathBuf,
        /// Output format (`gpx`, `kml`, or `csv`).
        #[arg(long, value_enum)]
        format: CliExportFormat,
        /// Output file path.
        #[arg(long)]
        out: PathBuf,
        /// Scan nested subfolders recursively.
        #[arg(long)]
        recursive: bool,
        /// Optional track/document title for GPX/KML.
        #[arg(long)]
        name: Option<String>,
    },

    /// Generate a realistic, high-entropy heavy photo benchmark corpus.
    BenchCorpus {
        /// Output directory for generated corpus (default: `benchmarks/corpus`).
        #[arg(long, default_value = "benchmarks/corpus")]
        out: PathBuf,
        /// Force regeneration even if a corpus already exists at `--out`.
        #[arg(long)]
        force: bool,
    },

    /// Execute all 6 real measured head-to-head benchmarks (B1–B6) and save results JSON.
    BenchRun {
        /// Input benchmark corpus directory.
        #[arg(long, default_value = "benchmarks/corpus")]
        corpus: PathBuf,
        /// GeoNames data directory for B6 offline geocoding.
        #[arg(long, default_value = "data/geonames")]
        geonames: PathBuf,
        /// Output JSON path for structured benchmark results.
        #[arg(long, default_value = "benchmarks/results.json")]
        out: PathBuf,
    },
}

#[derive(Serialize)]
struct ScanJsonOutput {
    dir: PathBuf,
    recursive: bool,
    total_files: usize,
    tagged_files: usize,
    untagged_files: usize,
    parsed_now: usize,
    reused_from_db: usize,
    warnings: usize,
    total_bytes: u64,
    elapsed_ms: f64,
    files_per_sec: f64,
    effective_mb_per_sec: f64,
    photos: Vec<PhotoRecord>,
}

fn collect_photo_paths(dir: &Path, recursive: bool) -> Result<Vec<PathBuf>> {
    if !dir.exists() {
        bail!("Path does not exist: {}", dir.display());
    }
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
    Ok(paths)
}

fn collect_file_stats(dir: &Path, recursive: bool) -> Result<Vec<FileStat>> {
    if !dir.exists() {
        bail!("Directory does not exist: {}", dir.display());
    }
    let walker = if recursive {
        WalkDir::new(dir)
    } else {
        WalkDir::new(dir).max_depth(1)
    };
    let stats: Vec<FileStat> = walker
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
        .collect();
    Ok(stats)
}

fn cmd_scan(dir: &Path, recursive: bool, json_out: bool, db_path: Option<&Path>) -> Result<()> {
    let started = Instant::now();
    let (records, parsed_now, reused_from_db) = if let Some(dbp) = db_path {
        let db = CatalogDb::open(dbp)?;
        let stats = collect_file_stats(dir, recursive)?;
        let delta = db.plan_folder_delta(dir, recursive, &stats)?;
        let reused = delta.unchanged_paths.len();
        let to_parse_len = delta.to_parse.len();

        if !delta.to_parse.is_empty() {
            let fresh: Vec<PhotoRecord> = delta
                .to_parse
                .par_iter()
                .filter_map(|p| read_photo_metadata(p).ok())
                .collect();
            db.upsert_photos(&fresh)?;
        }
        if !delta.removed_paths.is_empty() {
            db.remove_paths(&delta.removed_paths)?;
        }
        let all = db.get_folder_photos(dir, recursive)?;
        (all, to_parse_len, reused)
    } else {
        let all = scan_directory(dir, recursive, |_| {})?;
        let n = all.len();
        (all, n, 0)
    };

    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let total_files = records.len();
    let tagged_files = records.iter().filter(|r| r.geo.is_some()).count();
    let untagged_files = total_files - tagged_files;
    let warnings = records.iter().filter(|r| r.parse_warning.is_some()).count();
    let total_bytes: u64 = records.iter().map(|r| r.file_size).sum();
    let secs = (elapsed_ms / 1000.0).max(1e-9);
    let files_per_sec = total_files as f64 / secs;
    let effective_mb_per_sec = (total_bytes as f64 / (1024.0 * 1024.0)) / secs;

    if json_out {
        let payload = ScanJsonOutput {
            dir: dir.to_path_buf(),
            recursive,
            total_files,
            tagged_files,
            untagged_files,
            parsed_now,
            reused_from_db,
            warnings,
            total_bytes,
            elapsed_ms,
            files_per_sec,
            effective_mb_per_sec,
            photos: records,
        };
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        println!(
            "Scanned {} photos in {:.2} ms ({:.1} files/s, {:.1} MB/s effective)",
            total_files, elapsed_ms, files_per_sec, effective_mb_per_sec
        );
        println!(
            "  Tagged: {} | Untagged: {} | Parsed: {} | Cached (SQLite): {} | Warnings: {} | Corpus: {:.2} MB",
            tagged_files,
            untagged_files,
            parsed_now,
            reused_from_db,
            warnings,
            total_bytes as f64 / (1024.0 * 1024.0)
        );
    }
    Ok(())
}

fn cmd_thumbs(
    dir: &Path,
    variant: ThumbVariant,
    cache_path: Option<&Path>,
    recursive: bool,
) -> Result<()> {
    let paths = collect_photo_paths(dir, recursive)?;
    let engine = match cache_path {
        Some(p) => ThumbEngine::open(p)?,
        None => ThumbEngine::in_memory()?,
    };
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    let stats = engine.prewarm_batch(&paths, variant, &cancel, |_, _| {});
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let rate = stats.succeeded() as f64 / (elapsed_ms / 1000.0).max(1e-9);

    println!(
        "Thumbnails ({:?}, {}px): {}/{} succeeded ({} failed) in {:.2} ms ({:.1} thumbs/s)",
        variant,
        variant.max_edge(),
        stats.succeeded(),
        paths.len(),
        stats.failed,
        elapsed_ms,
        rate
    );
    println!(
        "  Origin breakdown: IFD1={} | RAW_preview={} | Full_decode={} | Cache_RAM={} | Cache_Disk={}",
        stats.generated_ifd1,
        stats.generated_raw_preview,
        stats.generated_full_decode,
        stats.cache_hits_ram,
        stats.cache_hits_disk
    );
    if cache_path.is_some() {
        let cs = engine.cache_stats();
        println!(
            "  Cache stats: disk_entries={} ({:.2} MB) | ram_entries={} ({:.2} MB)",
            cs.disk_entries,
            cs.disk_stored_bytes as f64 / (1024.0 * 1024.0),
            cs.ram_entries,
            cs.ram_bytes as f64 / (1024.0 * 1024.0)
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_tag(
    paths: &[PathBuf],
    lat: Option<f64>,
    lon: Option<f64>,
    alt: Option<f64>,
    heading: Option<f64>,
    city: Option<String>,
    state: Option<String>,
    country: Option<String>,
    country_code: Option<String>,
    sublocation: Option<String>,
    title: Option<String>,
    caption: Option<String>,
    keywords: Option<Vec<String>>,
    rating: Option<i8>,
    foreign_keys: Vec<String>,
    raw_mode: RawWriteMode,
    jpeg_mode: JpegWriteMode,
    recursive: bool,
) -> Result<()> {
    if lat.is_some() ^ lon.is_some() {
        bail!("--lat and --lon must be specified together");
    }

    let mut targets = Vec::new();
    for p in paths {
        if p.is_dir() {
            targets.extend(collect_photo_paths(p, recursive)?);
        } else if p.is_file() {
            targets.push(p.clone());
        } else {
            bail!("Target path does not exist: {}", p.display());
        }
    }
    if targets.is_empty() {
        bail!("No supported photo files found in given paths");
    }

    let mut patch = MetadataPatch::default();
    if let (Some(la), Some(lo)) = (lat, lon) {
        patch.lat = FieldPatch::Set(la);
        patch.lon = FieldPatch::Set(lo);
    }
    if let Some(a) = alt {
        patch.altitude_m = FieldPatch::Set(a);
    }
    if let Some(h) = heading {
        patch.heading_deg = FieldPatch::Set(h);
        patch.heading_ref = FieldPatch::Set(HeadingRef::TrueNorth);
    }
    if let Some(v) = city {
        patch.city = FieldPatch::Set(v);
    }
    if let Some(v) = state {
        patch.state = FieldPatch::Set(v);
    }
    if let Some(v) = country {
        patch.country = FieldPatch::Set(v);
    }
    if let Some(v) = country_code {
        patch.country_code = FieldPatch::Set(v);
    }
    if let Some(v) = sublocation {
        patch.sublocation = FieldPatch::Set(v);
    }
    if let Some(v) = title {
        patch.title = FieldPatch::Set(v);
    }
    if let Some(v) = caption {
        patch.caption = FieldPatch::Set(v);
    }
    if let Some(kws) = keywords {
        patch.keywords_replace = Some(
            kws.into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
        );
    }
    if let Some(r) = rating {
        patch.rating = FieldPatch::Set(r);
    }
    if !foreign_keys.is_empty() {
        patch.foreign_keys_add = foreign_keys;
    }

    let needs_exiftool =
        raw_mode == RawWriteMode::ExifToolEmbedded || jpeg_mode == JpegWriteMode::ExifToolFallback;
    let pool = if needs_exiftool {
        Some(ExifToolPool::auto(4).context("ExifTool required for selected write mode")?)
    } else {
        None
    };

    let policy = WritePolicy {
        jpeg_mode,
        raw_mode,
        dng_use_sidecar: raw_mode == RawWriteMode::XmpSidecar,
        ..Default::default()
    };

    let jobs: Vec<MetadataWriteJob> = targets
        .into_iter()
        .map(|path| MetadataWriteJob {
            path,
            patch: patch.clone(),
        })
        .collect();

    let started = Instant::now();
    let report = apply_metadata_batch(&jobs, &policy, pool.as_ref());
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let mb = report.total_bytes_written as f64 / (1024.0 * 1024.0);
    let rate = report.succeeded as f64 / (elapsed_ms / 1000.0).max(1e-9);

    println!(
        "Tagged {}/{} photos ({} failed) in {:.2} ms ({:.1} files/s, {:.2} MB written)",
        report.succeeded, report.total, report.failed, elapsed_ms, rate, mb
    );
    for o in report.outcomes.iter().filter(|o| o.error.is_some()) {
        eprintln!(
            "  ERROR {}: {}",
            o.path.display(),
            o.error.as_deref().unwrap_or("")
        );
    }
    if report.failed > 0 {
        bail!("{} files failed during tagging", report.failed);
    }
    Ok(())
}

fn cmd_sync_gpx(
    dir: &Path,
    tracks_paths: &[PathBuf],
    max_diff: i64,
    clock_offset: i64,
    tz_offset: i64,
    recursive: bool,
    write: bool,
) -> Result<()> {
    let t_trk = Instant::now();
    let tracks = load_tracks(tracks_paths)?;
    let trk_ms = t_trk.elapsed().as_secs_f64() * 1000.0;
    let total_pts: usize = tracks.iter().map(|t| t.point_count()).sum();

    let records = scan_directory(dir, recursive, |_| {})?;
    let photo_times: Vec<(PathBuf, i64)> = records
        .iter()
        .filter_map(|r| r.taken_at_unix_ms.map(|ts| (r.path.clone(), ts)))
        .collect();

    let opts = TrackSyncOptions {
        max_diff_secs: max_diff,
        interpolate: true,
        past_points_only: false,
        compute_heading: true,
        camera_clock_offset_secs: clock_offset,
        timezone_offset_secs: tz_offset,
    };

    let t_sync = Instant::now();
    let matches = sync_photos_to_tracks(&photo_times, &tracks, &opts);
    let sync_ms = t_sync.elapsed().as_secs_f64() * 1000.0;

    let matched: Vec<_> = matches.iter().filter(|m| m.matched).collect();
    let interpolated = matched.iter().filter(|m| m.interpolated).count();
    println!(
        "Loaded {} tracks ({} pts) in {:.2} ms | Matched {}/{} timestamped photos ({} interpolated) in {:.2} ms",
        tracks.len(),
        total_pts,
        trk_ms,
        matched.len(),
        photo_times.len(),
        interpolated,
        sync_ms
    );

    if write && !matched.is_empty() {
        let jobs: Vec<MetadataWriteJob> = matched
            .iter()
            .filter_map(|m| {
                let lat = m.lat?;
                let lon = m.lon?;
                let mut patch = MetadataPatch {
                    lat: FieldPatch::Set(lat),
                    lon: FieldPatch::Set(lon),
                    ..Default::default()
                };
                if let Some(ele) = m.ele {
                    patch.altitude_m = FieldPatch::Set(ele);
                }
                if let Some(hdg) = m.heading_deg {
                    patch.heading_deg = FieldPatch::Set(hdg);
                    patch.heading_ref = FieldPatch::Set(HeadingRef::TrueNorth);
                }
                Some(MetadataWriteJob {
                    path: m.path.clone(),
                    patch,
                })
            })
            .collect();
        let report = apply_metadata_batch(&jobs, &WritePolicy::default(), None);
        println!(
            "  Wrote GPS to {}/{} photos ({} failed) in {} ms ({:.2} MB written)",
            report.succeeded,
            report.total,
            report.failed,
            report.wall_ms,
            report.total_bytes_written as f64 / (1024.0 * 1024.0)
        );
    }
    Ok(())
}

fn cmd_geocode(
    dir: &Path,
    geonames_dir: &Path,
    srtm_dir: Option<&Path>,
    recursive: bool,
    write: bool,
) -> Result<()> {
    let t_load = Instant::now();
    let geocoder = if geonames_dir.join("cities5000.txt").is_file() {
        let cache = geonames_dir.join("geonames.grsgeo");
        OfflineGeocoder::load_or_build_cache(geonames_dir, &cache)?
    } else {
        eprintln!(
            "Warning: {} missing cities5000.txt — using built-in fallback geocoder",
            geonames_dir.display()
        );
        OfflineGeocoder::builtin_fallback()
    };
    let load_ms = t_load.elapsed().as_secs_f64() * 1000.0;

    let srtm = srtm_dir.map(SrtmElevationProvider::new);
    let records = scan_directory(dir, recursive, |_| {})?;
    let geotagged: Vec<&PhotoRecord> = records.iter().filter(|r| r.geo.is_some()).collect();
    let coords: Vec<(f64, f64)> = geotagged
        .iter()
        .filter_map(|r| r.geo.as_ref().map(|g| (g.lat, g.lon)))
        .collect();

    let t_q = Instant::now();
    let places = geocoder.reverse_geocode_batch(&coords);
    let query_ms = t_q.elapsed().as_secs_f64() * 1000.0;
    let resolved = places.iter().filter(|p| p.is_some()).count();

    println!(
        "Geocoder ({} cities, loaded in {:.1} ms): resolved {}/{} geotagged photos in {:.3} ms ({:.2} us/photo)",
        geocoder.len(),
        load_ms,
        resolved,
        geotagged.len(),
        query_ms,
        if geotagged.is_empty() {
            0.0
        } else {
            (query_ms * 1000.0) / geotagged.len() as f64
        }
    );

    for (rec, place_opt) in geotagged.iter().zip(places.iter()).take(5) {
        if let Some(p) = place_opt {
            println!(
                "  {} -> {}, {} ({}, {:.1} km)",
                rec.file_name,
                p.name,
                p.admin1_name.as_deref().unwrap_or("-"),
                p.country_code,
                p.distance_km
            );
        }
    }

    if write && resolved > 0 {
        let jobs: Vec<MetadataWriteJob> = geotagged
            .iter()
            .zip(places.iter())
            .filter_map(|(rec, place_opt)| {
                let p = place_opt.as_ref()?;
                let mut patch = MetadataPatch {
                    city: FieldPatch::Set(p.name.clone()),
                    country: FieldPatch::Set(p.country_name.clone()),
                    country_code: FieldPatch::Set(p.country_code.clone()),
                    foreign_keys_add: vec![format!("geonames:{}", p.geoname_id)],
                    ..Default::default()
                };
                if let Some(state) = &p.admin1_name {
                    patch.state = FieldPatch::Set(state.clone());
                }
                if rec.geo.as_ref().is_some_and(|g| g.altitude_m.is_none()) {
                    if let Some(geo) = &rec.geo {
                        let ele = srtm
                            .as_ref()
                            .and_then(|s| s.elevation_with_fallback(geo.lat, geo.lon, Some(&geocoder)))
                            .map(|e| e.elevation_m)
                            .or(p.elevation_m);
                        if let Some(alt) = ele {
                            patch.altitude_m = FieldPatch::Set(alt);
                        }
                    }
                }
                Some(MetadataWriteJob {
                    path: rec.path.clone(),
                    patch,
                })
            })
            .collect();
        let rep = apply_metadata_batch(&jobs, &WritePolicy::default(), None);
        println!(
            "  Wrote location metadata to {}/{} photos ({} failed) in {} ms",
            rep.succeeded, rep.total, rep.failed, rep.wall_ms
        );
    }
    Ok(())
}

fn cmd_sync_buddy(
    left: &Path,
    right: &Path,
    prefix_chars: Option<usize>,
    same_date: bool,
    recursive: bool,
    direction: BuddySyncDirection,
    dry_run: bool,
) -> Result<()> {
    let opts = BuddySyncOptions {
        recursive,
        prefix_len: prefix_chars,
        require_same_taken_date: same_date,
        max_taken_diff_secs: 2,
        direction,
        copy_geo: true,
        copy_location: true,
        copy_editorial: true,
        dry_run,
        write_policy: WritePolicy::default(),
    };
    let report = sync_buddy_files_with_exiftool(left, right, &opts, None)?;
    println!(
        "Buddy sync: scanned left={}, right={} | matched {} pairs | updated={} failed={} in {} ms{}",
        report.scanned_left,
        report.scanned_right,
        report.pairs_matched,
        report.files_updated,
        report.files_failed,
        report.elapsed_ms,
        if dry_run { " (dry-run)" } else { "" }
    );
    Ok(())
}

fn cmd_export(
    dir: &Path,
    format: CliExportFormat,
    out: &Path,
    recursive: bool,
    name: Option<&str>,
) -> Result<()> {
    let started = Instant::now();
    let records = scan_directory(dir, recursive, |_| {})?;
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let file = File::create(out)?;
    let mut writer = BufWriter::new(file);
    let doc_name = name.unwrap_or("GeoRustSetter Export");
    let count = match format {
        CliExportFormat::Gpx => export_photos_gpx(&records, &mut writer, Some(doc_name))?,
        CliExportFormat::Kml => export_photos_kml(&records, &mut writer, doc_name)?,
        CliExportFormat::Csv => export_photos_csv(&records, &mut writer)?,
    };
    drop(writer);
    let out_bytes = fs::metadata(out)?.len();
    println!(
        "Exported {} geotagged photos as {:?} -> {} ({} bytes) in {:.2} ms",
        count,
        format,
        out.display(),
        out_bytes,
        started.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,nom_exif=error")),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Scan {
            dir,
            recursive,
            json,
            db,
        } => cmd_scan(&dir, recursive, json, db.as_deref()),
        Commands::Thumbs {
            dir,
            variant,
            cache,
            recursive,
        } => cmd_thumbs(&dir, variant.into(), cache.as_deref(), recursive),
        Commands::Tag(args) => cmd_tag(
            &args.paths,
            args.lat,
            args.lon,
            args.alt,
            args.heading,
            args.city,
            args.state,
            args.country,
            args.country_code,
            args.sublocation,
            args.title,
            args.caption,
            args.keywords,
            args.rating,
            args.foreign_keys,
            args.raw_mode.into(),
            args.jpeg_mode.into(),
            args.recursive,
        ),
        Commands::SyncGpx {
            dir,
            tracks,
            max_diff,
            clock_offset,
            tz_offset,
            recursive,
            write,
        } => cmd_sync_gpx(
            &dir,
            &tracks,
            max_diff,
            clock_offset,
            tz_offset,
            recursive,
            write,
        ),
        Commands::Geocode {
            dir,
            geonames,
            srtm,
            recursive,
            write,
        } => cmd_geocode(&dir, &geonames, srtm.as_deref(), recursive, write),
        Commands::SyncBuddy {
            left,
            right,
            prefix_chars,
            same_date,
            recursive,
            direction,
            dry_run,
        } => cmd_sync_buddy(
            &left,
            &right,
            prefix_chars,
            same_date,
            recursive,
            direction.into(),
            dry_run,
        ),
        Commands::Export {
            dir,
            format,
            out,
            recursive,
            name,
        } => cmd_export(&dir, format, &out, recursive, name.as_deref()),
        Commands::BenchCorpus { out, force: _ } => {
            let report = generate_corpus(&out, CorpusConfig::default())?;
            println!(
                "Generated benchmark corpus at {}: {} files ({:.2} MB) in {:.2} s",
                report.out_dir.display(),
                report.total_files,
                report.total_bytes as f64 / (1024.0 * 1024.0),
                report.total_elapsed_ms as f64 / 1000.0
            );
            for d in &report.directories {
                println!(
                    "  {:12} | {:4} files | {:8.2} MB total | avg {:6.2} MB | {} ms",
                    d.name,
                    d.file_count,
                    d.total_bytes as f64 / (1024.0 * 1024.0),
                    d.avg_bytes as f64 / (1024.0 * 1024.0),
                    d.elapsed_ms
                );
            }
            Ok(())
        }
        Commands::BenchRun {
            corpus,
            geonames,
            out,
        } => {
            let _report = run_all_benchmarks(&corpus, &geonames, &out)?;
            println!("Saved full benchmark report to {}", out.display());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus::{generate_corpus, CorpusConfig};

    #[test]
    fn test_cli_subcommands_end_to_end_smoke() {
        let dir = tempfile::tempdir().unwrap();
        let corpus_dir = dir.path().join("mini_corpus");
        generate_corpus(
            &corpus_dir,
            CorpusConfig {
                heavy_jpeg_count: 2,
                ultra_jpeg_count: 1,
                heavy_raw_count: 1,
                heavy_png_count: 1,
                heavy_mp4_count: 1,
                flat_tree_regular_jpegs: 4,
                flat_tree_buddy_pairs: 2,
                track_files: 2,
                points_per_track: 200,
                verify_with_exiftool: true,
            },
        )
        .unwrap();

        let db_path = dir.path().join("scan.sqlite");
        // Cold scan -> warm delta scan
        cmd_scan(&corpus_dir.join("flat_tree"), true, false, Some(&db_path)).unwrap();
        cmd_scan(&corpus_dir.join("flat_tree"), true, true, Some(&db_path)).unwrap();

        // Thumbs prewarm
        let thumb_cache = dir.path().join("thumbs.redb");
        cmd_thumbs(
            &corpus_dir.join("heavy_jpegs"),
            ThumbVariant::Grid,
            Some(&thumb_cache),
            false,
        )
        .unwrap();

        // Tag one JPEG + one DNG + one PNG + one MP4
        let jpg = corpus_dir.join("heavy_jpegs").join("IMG_24MP_0001.jpg");
        let dng = corpus_dir.join("heavy_raws").join("RAW_DNG_0001.dng");
        let png = corpus_dir.join("heavy_pngs").join("IMG_4K_0001.png");
        let mp4 = corpus_dir.join("heavy_mp4s").join("CLIP_1080P_0001.mp4");
        cmd_tag(
            &[jpg.clone(), dng.clone(), png.clone(), mp4.clone()],
            Some(-33.8688),
            Some(151.2093),
            Some(42.5),
            Some(180.0),
            Some("Sydney".into()),
            Some("NSW".into()),
            Some("Australia".into()),
            Some("AUS".into()),
            Some("Circular Quay".into()),
            Some("Harbour".into()),
            Some("Test caption".into()),
            Some(vec!["sydney".into(), "harbour".into()]),
            Some(5),
            vec!["geonames:2147714".into()],
            RawWriteMode::XmpSidecar,
            JpegWriteMode::SurgicalSegmentSplice,
            false,
        )
        .unwrap();
        for p in [&jpg, &png, &mp4] {
            let rec = read_photo_metadata(p).unwrap();
            assert!(
                (rec.geo.as_ref().expect("geo set").lat - (-33.8688)).abs() < 1e-4,
                "GPS lat mismatch on {}",
                p.display()
            );
            assert!(
                (rec.geo.as_ref().expect("geo set").lon - 151.2093).abs() < 1e-4,
                "GPS lon mismatch on {}",
                p.display()
            );
        }
        let rec = read_photo_metadata(&jpg).unwrap();
        assert_eq!(rec.location.city.as_deref(), Some("Sydney"));

        // Sync GPX (dry-run + write)
        let trk1 = corpus_dir.join("tracks").join("01_europe_alps.gpx");
        let trk2 = corpus_dir.join("tracks").join("02_asia_altai.gpx");
        cmd_sync_gpx(
            &corpus_dir.join("flat_tree"),
            &[trk1, trk2],
            3600,
            12,
            0,
            true,
            true,
        )
        .unwrap();

        // Offline geocode (fallback or real data/geonames)
        cmd_geocode(
            &corpus_dir.join("heavy_jpegs"),
            Path::new("nonexistent_geonames_triggers_fallback"),
            None,
            false,
            true,
        )
        .unwrap();

        // Buddy sync
        let buddy_dir = corpus_dir.join("flat_tree").join("buddy_pairs");
        cmd_sync_buddy(
            &buddy_dir,
            &buddy_dir,
            None,
            true,
            true,
            BuddySyncDirection::LeftToRight,
            false,
        )
        .unwrap();

        // Export GPX, KML, CSV
        for (fmt, ext) in [
            (CliExportFormat::Gpx, "gpx"),
            (CliExportFormat::Kml, "kml"),
            (CliExportFormat::Csv, "csv"),
        ] {
            let out_p = dir.path().join(format!("out.{ext}"));
            cmd_export(&corpus_dir.join("heavy_jpegs"), fmt, &out_p, false, Some("Test")).unwrap();
            assert!(fs::metadata(&out_p).unwrap().len() > 20);
        }
    }
}
