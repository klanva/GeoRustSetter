use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use grs_core::{ExifToolPool, ExifToolPoolConfig};
use grs_geo::{OfflineGeocoder, SrtmElevationProvider, Track};
use grs_index::CatalogDb;
use grs_thumb::ThumbEngine;
use parking_lot::{Mutex, RwLock};
use tracing::{info, warn};

/// Mutable live performance counters surfaced by the UI TelemetryBar & BenchmarkDrawer.
#[derive(Debug, Clone, Default)]
pub struct RuntimeMetrics {
    pub scan_ms: u64,
    pub scan_files_per_sec: u64,
    pub last_save_files: usize,
    pub last_save_ms: u64,
    pub last_save_files_per_sec: u64,
    pub last_save_bytes: u64,
    pub geocoder_avg_us: f64,
}

/// Shared application state managed by Tauri across async IPC commands and URI protocol handlers.
pub struct AppState {
    pub data_dir: PathBuf,
    pub thumbs: ThumbEngine,
    pub catalog: Arc<CatalogDb>,
    pub geocoder: Arc<OfflineGeocoder>,
    pub elevation: Arc<SrtmElevationProvider>,
    pub exiftool: Mutex<Option<Arc<ExifToolPool>>>,
    pub tracks: RwLock<HashMap<String, Track>>,
    pub metrics: RwLock<RuntimeMetrics>,
}

impl AppState {
    /// Initialize all persistent engines (thumbnail cache, SQLite WAL+R-Tree catalog,
    /// offline KD-Tree geocoder, SRTM mmap elevation provider) cleanly with graceful fallbacks.
    pub fn initialize() -> Self {
        let data_dir = resolve_app_data_dir();
        let _ = std::fs::create_dir_all(&data_dir);

        let thumbs_path = data_dir.join("thumbs.redb");
        let thumbs = match ThumbEngine::open(&thumbs_path) {
            Ok(engine) => {
                info!(path = %thumbs_path.display(), "Opened persistent redb thumbnail cache");
                engine
            }
            Err(err) => {
                warn!(error = %err, "Falling back to in-memory thumbnail cache");
                ThumbEngine::in_memory().expect("in-memory ThumbEngine initialization")
            }
        };

        let catalog_path = data_dir.join("catalog.sqlite");
        let catalog = match CatalogDb::open(&catalog_path) {
            Ok(db) => {
                info!(path = %catalog_path.display(), "Opened persistent SQLite WAL+R-Tree catalog");
                Arc::new(db)
            }
            Err(err) => {
                warn!(error = %err, "Falling back to in-memory SQLite catalog");
                Arc::new(CatalogDb::open_in_memory().expect("in-memory CatalogDb initialization"))
            }
        };

        let geocoder_cache = data_dir.join("geonames.grsgeo");
        let geocoder = load_geocoder(&data_dir, &geocoder_cache);

        let srtm_dir = find_existing_dir(&[
            data_dir.join("srtm"),
            PathBuf::from("data").join("srtm"),
            repo_relative_dir("data/srtm"),
        ])
        .unwrap_or_else(|| data_dir.join("srtm"));
        let elevation = Arc::new(SrtmElevationProvider::new(srtm_dir));

        Self {
            data_dir,
            thumbs,
            catalog,
            geocoder,
            elevation,
            exiftool: Mutex::new(None),
            tracks: RwLock::new(HashMap::new()),
            metrics: RwLock::new(RuntimeMetrics::default()),
        }
    }

    /// Lazily start the persistent `ExifTool -stay_open` pool only if the user chooses embedded
    /// RAW writes or ExifTool JPEG fallback, avoiding startup cost on pure-Rust paths.
    pub fn get_or_init_exiftool(&self) -> Result<Arc<ExifToolPool>, String> {
        let mut guard = self.exiftool.lock();
        if let Some(pool) = guard.as_ref() {
            return Ok(Arc::clone(pool));
        }
        let workers = rayon::current_num_threads().clamp(2, 4);
        let pool = ExifToolPool::new(ExifToolPoolConfig {
            workers,
            ..Default::default()
        })
        .map_err(|e| format!("Failed to initialize ExifTool pool: {e}"))?;
        let arc = Arc::new(pool);
        *guard = Some(Arc::clone(&arc));
        Ok(arc)
    }
}

fn resolve_app_data_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local).join("GeoRustSetter");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join(".local").join("share").join("georustsetter");
        }
    }
    std::env::temp_dir().join("GeoRustSetter")
}

fn repo_relative_dir(rel: &str) -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(6) {
            let candidate = ancestor.join(rel);
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors().take(5) {
            let candidate = ancestor.join(rel);
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    PathBuf::from(rel)
}

fn find_existing_dir(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| p.is_dir()).cloned()
}

fn load_geocoder(data_dir: &Path, cache_path: &Path) -> Arc<OfflineGeocoder> {
    let candidates = [
        repo_relative_dir("data/geonames"),
        PathBuf::from("data").join("geonames"),
        data_dir.join("geonames"),
    ];

    for dir in &candidates {
        if dir.is_dir() {
            match OfflineGeocoder::load_or_build_cache(dir, cache_path) {
                Ok(geo) => {
                    info!(
                        places = geo.len(),
                        dir = %dir.display(),
                        "Loaded offline GeoNames KD-Tree geocoder"
                    );
                    return Arc::new(geo);
                }
                Err(err) => {
                    warn!(dir = %dir.display(), error = %err, "Failed loading GeoNames directory");
                }
            }
        }
    }

    if cache_path.is_file() {
        if let Ok(geo) = OfflineGeocoder::load_cache(cache_path) {
            info!(
                places = geo.len(),
                cache = %cache_path.display(),
                "Loaded offline geocoder from binary .grsgeo cache"
            );
            return Arc::new(geo);
        }
    }

    warn!("GeoNames dataset not found; using built-in world hubs fallback geocoder");
    Arc::new(OfflineGeocoder::builtin_fallback())
}
