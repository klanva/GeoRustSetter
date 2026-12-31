use std::borrow::Cow;
use std::path::Path;

use crate::error::{IndexError, Result};

/// Native path separator used for normalized SQLite path keys.
#[cfg(windows)]
pub(crate) const SEP: char = '\\';
#[cfg(not(windows))]
pub(crate) const SEP: char = '/';

/// Next ASCII character after `SEP` (`']'` after `'\\'`, `'0'` after `'/'`),
/// used for index-friendly prefix range scans (`dir_path >= 'dir\' AND dir_path < 'dir]'`).
#[cfg(windows)]
pub(crate) const NEXT_SEP: char = ']';
#[cfg(not(windows))]
pub(crate) const NEXT_SEP: char = '0';

/// Mean Earth radius in meters (WGS84 / IUGG mean radius).
const EARTH_RADIUS_M: f64 = 6_371_008.8;

/// Padding in degrees added to SQLite R-Tree queries because R-Tree stores 32-bit `f32` bounds
/// (at 180 deg, 1 ULP of `f32` is ~1.53e-5 deg; 1e-4 deg prevents any boundary false negative).
pub(crate) const RTREE_EPS_DEG: f64 = 1e-4;

/// Normalize a file or directory path to a consistent key for SQLite storage and lookup.
///
/// Fast-path returns `Cow::Borrowed` with zero allocation for already-canonical paths.
pub(crate) fn normalize_path_key(path: &Path) -> Cow<'_, str> {
    let raw = path.to_string_lossy();
    normalize_str_key(raw)
}

fn normalize_str_key(raw: Cow<'_, str>) -> Cow<'_, str> {
    let s = raw.as_ref();
    if s.is_empty() {
        return raw;
    }

    #[cfg(windows)]
    let needs_work = s.starts_with(r"\\?\")
        || s.contains('/')
        || has_redundant_internal_sep(s, '\\')
        || has_trimmable_trailing_sep(s, '\\');

    #[cfg(not(windows))]
    let needs_work = has_redundant_internal_sep(s, '/') || has_trimmable_trailing_sep(s, '/');

    if !needs_work {
        return raw;
    }

    let mut owned = match raw {
        Cow::Borrowed(b) => b.to_owned(),
        Cow::Owned(o) => o,
    };

    #[cfg(windows)]
    {
        if let Some(rest) = owned.strip_prefix(r"\\?\UNC\") {
            owned = format!(r"\\{rest}");
        } else if let Some(rest) = owned.strip_prefix(r"\\?\") {
            owned = rest.to_owned();
        }
        if owned.contains('/') {
            owned = owned.replace('/', "\\");
        }
    }

    // Preserve UNC prefix (`\\`) on Windows while collapsing duplicate separators elsewhere.
    #[cfg(windows)]
    let (prefix, body) = if let Some(rest) = owned.strip_prefix(r"\\") {
        (r"\\", rest)
    } else {
        ("", owned.as_str())
    };
    #[cfg(not(windows))]
    let (prefix, body) = ("", owned.as_str());

    let mut collapsed = String::with_capacity(owned.len());
    collapsed.push_str(prefix);
    let mut prev_sep = false;
    for ch in body.chars() {
        if ch == SEP {
            if !prev_sep {
                collapsed.push(ch);
            }
            prev_sep = true;
        } else {
            collapsed.push(ch);
            prev_sep = false;
        }
    }

    while has_trimmable_trailing_sep(&collapsed, SEP) {
        collapsed.pop();
    }

    Cow::Owned(collapsed)
}

fn has_redundant_internal_sep(s: &str, sep: char) -> bool {
    let bytes = s.as_bytes();
    let sep_b = sep as u8;
    let start = if cfg!(windows) && bytes.starts_with(b"\\\\") {
        2
    } else {
        0
    };
    bytes[start..].windows(2).any(|w| w[0] == sep_b && w[1] == sep_b)
}

fn has_trimmable_trailing_sep(s: &str, sep: char) -> bool {
    if !s.ends_with(sep) {
        return false;
    }
    if s.len() == 1 {
        // Root `/` or `\`
        return false;
    }
    #[cfg(windows)]
    {
        // Keep Windows drive root like `C:\`
        let b = s.as_bytes();
        if b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
            return false;
        }
        // Keep bare UNC prefix `\\`
        if s == r"\\" {
            return false;
        }
    }
    true
}

/// Extract normalized parent directory key for a file path.
pub(crate) fn normalize_dir_of(file_path: &Path) -> String {
    let norm = normalize_path_key(file_path);
    match Path::new(norm.as_ref()).parent() {
        Some(parent) if !parent.as_os_str().is_empty() => normalize_path_key(parent).into_owned(),
        _ => String::new(),
    }
}

/// Index-friendly directory filter bounds for exact or recursive directory queries.
#[derive(Debug, Clone)]
pub(crate) enum DirFilterBounds {
    Exact(String),
    /// Drive/root already ending with `SEP`, e.g. `C:\` -> `dir_path >= 'C:\' AND dir_path < 'C:]'`.
    RootRange { start: String, end: String },
    /// Normal directory `C:\Photos` -> `dir_path = 'C:\Photos' OR (dir_path >= 'C:\Photos\' AND dir_path < 'C:\Photos]')`.
    Subtree {
        exact: String,
        start: String,
        end: String,
    },
}

pub(crate) fn dir_filter_bounds(root: &Path, recursive: bool) -> DirFilterBounds {
    let key = normalize_path_key(root).into_owned();
    if !recursive || key.is_empty() {
        return DirFilterBounds::Exact(key);
    }

    if key.ends_with(SEP) {
        let base = &key[..key.len() - SEP.len_utf8()];
        let end = format!("{base}{NEXT_SEP}");
        DirFilterBounds::RootRange { start: key, end }
    } else {
        let start = format!("{key}{SEP}");
        let end = format!("{key}{NEXT_SEP}");
        DirFilterBounds::Subtree {
            exact: key,
            start,
            end,
        }
    }
}

/// Validate that `(lat, lon)` are finite WGS84 coordinates.
pub(crate) fn validate_coords(lat: f64, lon: f64) -> Result<()> {
    if !lat.is_finite()
        || !lon.is_finite()
        || !(-90.0..=90.0).contains(&lat)
        || !(-180.0..=180.0).contains(&lon)
    {
        return Err(IndexError::InvalidCoordinates { lat, lon });
    }
    Ok(())
}

/// Exact great-circle Haversine distance in meters between two WGS84 points.
pub fn haversine_meters(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let lat1_rad = lat1.to_radians();
    let lat2_rad = lat2.to_radians();
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();

    let sin_dlat = (dlat * 0.5).sin();
    let sin_dlon = (dlon * 0.5).sin();
    let a = sin_dlat * sin_dlat + lat1_rad.cos() * lat2_rad.cos() * sin_dlon * sin_dlon;
    let c = 2.0 * a.clamp(0.0, 1.0).sqrt().asin();
    EARTH_RADIUS_M * c
}

/// Conservative lat/lon bounding box for R-Tree prefiltering of a radius search.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RadiusBounds {
    pub min_lat: f64,
    pub max_lat: f64,
    /// `None` when the circle covers all longitudes (e.g., near poles or huge radius).
    /// `Some((min_lon, max_lon))` where `min_lon > max_lon` indicates antimeridian crossing.
    pub lon_range: Option<(f64, f64)>,
}

pub(crate) fn radius_prefilter_bounds(
    center_lat: f64,
    center_lon: f64,
    radius_m: f64,
) -> Result<RadiusBounds> {
    validate_coords(center_lat, center_lon)?;
    if !radius_m.is_finite() || radius_m < 0.0 {
        return Err(IndexError::InvalidRadius(radius_m));
    }

    // 1% safety margin + R-Tree f32 epsilon guarantees zero false negatives before exact Haversine.
    let delta_lat = (radius_m / 6_371_000.0).to_degrees() * 1.01 + RTREE_EPS_DEG;
    let min_lat = (center_lat - delta_lat).max(-90.0);
    let max_lat = (center_lat + delta_lat).min(90.0);

    if min_lat <= -89.9 || max_lat >= 89.9 {
        return Ok(RadiusBounds {
            min_lat,
            max_lat,
            lon_range: None,
        });
    }

    let poleward_lat = min_lat.abs().max(max_lat.abs());
    let cos_lat = poleward_lat.to_radians().cos().max(1e-6);
    let delta_lon = delta_lat / cos_lat;

    if delta_lon >= 180.0 {
        return Ok(RadiusBounds {
            min_lat,
            max_lat,
            lon_range: None,
        });
    }

    let mut min_lon = center_lon - delta_lon;
    let mut max_lon = center_lon + delta_lon;
    if min_lon < -180.0 {
        min_lon += 360.0;
    }
    if max_lon > 180.0 {
        max_lon -= 360.0;
    }

    Ok(RadiusBounds {
        min_lat,
        max_lat,
        lon_range: Some((min_lon, max_lon)),
    })
}
