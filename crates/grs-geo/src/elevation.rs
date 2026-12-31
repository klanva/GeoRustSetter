//! Offline SRTM `.hgt` memory-mapped (`mmap`) bilinear elevation lookup with GeoNames fallback.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use memmap2::Mmap;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use tracing::debug;

use crate::geocoder::OfflineGeocoder;
use crate::math::validate_lat_lon;

/// SRTM1 (1 arc-second, ~30 m) tile grid dimension.
pub const SRTM1_SAMPLES: usize = 3601;
/// SRTM1 tile file size in bytes (`3601 * 3601 * 2`).
pub const SRTM1_BYTES: usize = SRTM1_SAMPLES * SRTM1_SAMPLES * 2;

/// SRTM3 (3 arc-second, ~90 m) tile grid dimension.
pub const SRTM3_SAMPLES: usize = 1201;
/// SRTM3 tile file size in bytes (`1201 * 1201 * 2`).
pub const SRTM3_BYTES: usize = SRTM3_SAMPLES * SRTM3_SAMPLES * 2;

/// SRTM missing-data void sentinel (`-32768`).
pub const SRTM_VOID: i16 = i16::MIN;

/// Provenance of a resolved elevation value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElevationSource {
    Srtm1,
    Srtm3,
    GeoNamesFallback,
}

/// Resolved elevation in meters above sea level along with its source.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ElevationResult {
    pub elevation_m: f64,
    pub source: ElevationSource,
}

struct MmapTile {
    mmap: Mmap,
    samples: usize,
    source: ElevationSource,
}

impl MmapTile {
    #[inline]
    fn sample(&self, row: usize, col: usize) -> Option<f64> {
        let offset = (row * self.samples + col) * 2;
        let bytes = self.mmap.get(offset..offset + 2)?;
        let val = i16::from_be_bytes([bytes[0], bytes[1]]);
        if val == SRTM_VOID {
            None
        } else {
            Some(f64::from(val))
        }
    }

    /// Bilinear interpolation across the 4 surrounding DEM posts with graceful void renormalization.
    #[inline]
    fn interpolate(&self, frac_lat: f64, frac_lon: f64) -> Option<f64> {
        let max_idx = (self.samples - 1) as f64;
        // Row 0 is the northern edge (lat_floor + 1), row (samples - 1) is the southern edge (lat_floor).
        let row_f = ((1.0 - frac_lat) * max_idx).clamp(0.0, max_idx);
        let col_f = (frac_lon * max_idx).clamp(0.0, max_idx);

        let r0 = row_f.floor() as usize;
        let c0 = col_f.floor() as usize;
        let r1 = (r0 + 1).min(self.samples - 1);
        let c1 = (c0 + 1).min(self.samples - 1);

        let dr = row_f - r0 as f64;
        let dc = col_f - c0 as f64;

        let corners = [
            (self.sample(r0, c0), (1.0 - dr) * (1.0 - dc)),
            (self.sample(r0, c1), (1.0 - dr) * dc),
            (self.sample(r1, c0), dr * (1.0 - dc)),
            (self.sample(r1, c1), dr * dc),
        ];

        let mut weighted_sum = 0.0_f64;
        let mut total_weight = 0.0_f64;
        for (val, w) in corners {
            if let Some(v) = val {
                weighted_sum += v * w;
                total_weight += w;
            }
        }

        if total_weight > 0.0 {
            Some(weighted_sum / total_weight)
        } else {
            None
        }
    }
}

/// Computes the canonical SRTM tile filename (e.g., `N55E037.hgt`, `S34E151.hgt`, `N40W075.hgt`).
pub fn srtm_tile_name(lat: f64, lon: f64) -> String {
    let (lat_floor, lon_floor) = tile_key(lat, lon);
    format_tile_name(lat_floor, lon_floor)
}

#[inline]
fn tile_key(lat: f64, lon: f64) -> (i32, i32) {
    let lat_floor = (lat.floor() as i32).clamp(-90, 89);
    let lon_norm = if lon >= 180.0 { 179.999_999 } else { lon };
    let lon_floor = (lon_norm.floor() as i32).clamp(-180, 179);
    (lat_floor, lon_floor)
}

fn format_tile_name(lat_floor: i32, lon_floor: i32) -> String {
    let ns = if lat_floor >= 0 { 'N' } else { 'S' };
    let ew = if lon_floor >= 0 { 'E' } else { 'W' };
    format!("{ns}{:02}{ew}{:03}.hgt", lat_floor.unsigned_abs(), lon_floor.unsigned_abs())
}

type TileCache = HashMap<(i32, i32), Option<Arc<MmapTile>>>;

/// Thread-safe memory-mapped SRTM `.hgt` elevation provider (<1 µs per cached lookup).
pub struct SrtmElevationProvider {
    tile_dir: PathBuf,
    cache: RwLock<TileCache>,
}

impl std::fmt::Debug for SrtmElevationProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let cached = self.cache.read().map(|m| m.len()).unwrap_or(0);
        f.debug_struct("SrtmElevationProvider")
            .field("tile_dir", &self.tile_dir)
            .field("cached_tiles", &cached)
            .finish()
    }
}

impl SrtmElevationProvider {
    /// Creates an elevation provider reading `.hgt` tiles from `tile_dir`.
    pub fn new(tile_dir: impl Into<PathBuf>) -> Self {
        Self {
            tile_dir: tile_dir.into(),
            cache: RwLock::new(HashMap::new()),
        }
    }

    /// Returns the configured SRTM tile directory.
    pub fn tile_dir(&self) -> &Path {
        &self.tile_dir
    }

    /// Clears the in-memory `mmap` tile cache (useful if new `.hgt` tiles were added at runtime).
    pub fn clear_cache(&self) {
        if let Ok(mut guard) = self.cache.write() {
            guard.clear();
        }
    }

    /// Looks up elevation in meters strictly from SRTM `.hgt` tiles (returns `None` on missing tile or void).
    pub fn elevation_m(&self, lat: f64, lon: f64) -> Option<f64> {
        self.elevation_srtm(lat, lon).map(|r| r.elevation_m)
    }

    /// Looks up SRTM elevation with its resolution source (`Srtm1` or `Srtm3`).
    pub fn elevation_srtm(&self, lat: f64, lon: f64) -> Option<ElevationResult> {
        if !validate_lat_lon(lat, lon) {
            return None;
        }
        let key = tile_key(lat, lon);
        let tile = self.get_or_load_tile(key)?;
        let frac_lat = (lat - f64::from(key.0)).clamp(0.0, 1.0);
        let frac_lon = (lon - f64::from(key.1)).clamp(0.0, 1.0);
        let elevation_m = tile.interpolate(frac_lat, frac_lon)?;
        Some(ElevationResult {
            elevation_m,
            source: tile.source,
        })
    }

    /// Looks up elevation from SRTM `.hgt` first, gracefully falling back to the nearest
    /// GeoNames city elevation when the `.hgt` tile is missing or hits a `-32768` void.
    pub fn elevation_with_fallback(
        &self,
        lat: f64,
        lon: f64,
        geocoder: Option<&OfflineGeocoder>,
    ) -> Option<ElevationResult> {
        if let Some(res) = self.elevation_srtm(lat, lon) {
            return Some(res);
        }
        let place = geocoder?.reverse_geocode(lat, lon)?;
        let elevation_m = place.elevation_m?;
        Some(ElevationResult {
            elevation_m,
            source: ElevationSource::GeoNamesFallback,
        })
    }

    /// Parallel batch elevation lookup across `(lat, lon)` coordinates using `rayon`.
    pub fn elevation_batch(
        &self,
        coords: &[(f64, f64)],
        geocoder: Option<&OfflineGeocoder>,
    ) -> Vec<Option<ElevationResult>> {
        coords
            .par_iter()
            .map(|&(lat, lon)| self.elevation_with_fallback(lat, lon, geocoder))
            .collect()
    }

    fn get_or_load_tile(&self, key: (i32, i32)) -> Option<Arc<MmapTile>> {
        if let Ok(guard) = self.cache.read() {
            if let Some(entry) = guard.get(&key) {
                return entry.clone();
            }
        }

        let loaded = self.load_tile_from_disk(key).map(Arc::new);
        if let Ok(mut guard) = self.cache.write() {
            guard.insert(key, loaded.clone());
        }
        loaded
    }

    fn load_tile_from_disk(&self, key: (i32, i32)) -> Option<MmapTile> {
        let canonical = format_tile_name(key.0, key.1);
        let path = {
            let p1 = self.tile_dir.join(&canonical);
            if p1.is_file() {
                p1
            } else {
                let p2 = self.tile_dir.join(canonical.to_ascii_lowercase());
                if p2.is_file() {
                    p2
                } else {
                    return None;
                }
            }
        };

        let file = File::open(&path).ok()?;
        let len = file.metadata().ok()?.len() as usize;
        let (samples, source) = match len {
            SRTM1_BYTES => (SRTM1_SAMPLES, ElevationSource::Srtm1),
            SRTM3_BYTES => (SRTM3_SAMPLES, ElevationSource::Srtm3),
            _ => return None,
        };

        // SAFETY: File length was validated against exact SRTM1/SRTM3 byte sizes above,
        // and SRTM DEM tiles are read-only static archives.
        let mmap = unsafe { Mmap::map(&file).ok()? };
        if mmap.len() != len {
            return None;
        }
        debug!(tile = %canonical, ?source, "memory-mapped SRTM tile");
        Some(MmapTile {
            mmap,
            samples,
            source,
        })
    }
}
