//! Fast Rust spatial viewport clustering (for 50k–250k pins in MapLibre) and Haversine radius search.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::math::{haversine_distance_m, validate_lat_lon, EARTH_RADIUS_M};

/// Threshold at which `cluster_viewport` switches Mercator projection & filtering to parallel `rayon`.
const PARALLEL_CLUSTER_THRESHOLD: usize = 10_000;

/// Fast non-cryptographic splitmix64/FNV-style integer hasher for `(i64, i64)` grid keys.
#[derive(Default, Clone, Copy)]
struct FastIntBuildHasher;

impl BuildHasher for FastIntBuildHasher {
    type Hasher = FastIntHasher;

    #[inline]
    fn build_hasher(&self) -> Self::Hasher {
        FastIntHasher { state: 0 }
    }
}

struct FastIntHasher {
    state: u64,
}

impl Hasher for FastIntHasher {
    #[inline]
    fn finish(&self) -> u64 {
        let mut z = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.state ^ 0xcbf2_9ce4_8422_2325;
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self.state = h;
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.state = self
            .state
            .rotate_left(5)
            .wrapping_mul(0x517c_c1b7_2722_0a95)
            ^ i;
    }

    #[inline]
    fn write_i64(&mut self, i: i64) {
        self.write_u64(i as u64);
    }
}

/// Geographic viewport bounding box.
///
/// Supports antimeridian-crossing viewports when `min_lon > max_lon`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BBox {
    pub min_lat: f64,
    pub min_lon: f64,
    pub max_lat: f64,
    pub max_lon: f64,
}

impl BBox {
    /// Creates a new bounding box.
    pub fn new(min_lat: f64, min_lon: f64, max_lat: f64, max_lon: f64) -> Self {
        Self {
            min_lat,
            min_lon,
            max_lat,
            max_lon,
        }
    }

    /// World-wide bounding box (`[-90, -180]` to `[90, 180]`).
    pub fn world() -> Self {
        Self {
            min_lat: -90.0,
            min_lon: -180.0,
            max_lat: 90.0,
            max_lon: 180.0,
        }
    }

    /// Returns `true` if `(lat, lon)` falls inside this bounding box (including antimeridian wrap).
    #[inline]
    pub fn contains(&self, lat: f64, lon: f64) -> bool {
        if lat < self.min_lat || lat > self.max_lat {
            return false;
        }
        if self.min_lon <= self.max_lon {
            lon >= self.min_lon && lon <= self.max_lon
        } else {
            // Antimeridian crossing (e.g. min_lon = 170, max_lon = -170)
            lon >= self.min_lon || lon <= self.max_lon
        }
    }
}

/// Minimal pin descriptor for high-throughput viewport clustering (24 bytes, `Copy`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GeoPin {
    pub id: u64,
    pub lat: f64,
    pub lon: f64,
}

/// Parameters controlling viewport clustering density and payload limits.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ClusterOptions {
    /// Current MapLibre zoom level (e.g. `0.0..=22.0`).
    pub zoom: f64,
    /// Cluster radius in logical CSS pixels on a 512px Web Mercator tile pyramid (default `48.0`).
    pub radius_px: f64,
    /// Zoom level at or above which pins are emitted individually without clustering (default `16.0`).
    pub max_cluster_zoom: f64,
    /// Maximum number of `member_ids` stored per cluster (`0` = store all; default `64`).
    pub max_member_ids: usize,
}

impl Default for ClusterOptions {
    fn default() -> Self {
        Self {
            zoom: 4.0,
            radius_px: 48.0,
            max_cluster_zoom: 16.0,
            max_member_ids: 64,
        }
    }
}

/// A single map pin or aggregated cluster ready for MapLibre GeoJSON/feature rendering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapCluster {
    pub lat: f64,
    pub lon: f64,
    pub count: usize,
    pub is_cluster: bool,
    pub representative_id: u64,
    pub member_ids: Vec<u64>,
    pub expansion_zoom: u8,
}

/// Inline single-member representation: avoids heap `Vec` allocation for single-pin cells.
/// `representative_id` stores the first pin; `extra_member_ids` stays empty (zero alloc) until a
/// second pin lands in the cell.
#[derive(Debug, Clone)]
struct CellAccum {
    sum_px_x: f64,
    sum_px_y: f64,
    sum_lat: f64,
    /// Circular longitude accumulators (`sin`/`cos` in radians) for exact antimeridian averaging.
    /// Lazily populated only when `count > 1` or on merge (or when pins cross `±180°`).
    sum_lon_sin: f64,
    sum_lon_cos: f64,
    /// Fast arithmetic longitude sum (valid whenever cell does not cross `±180°`).
    sum_lon: f64,
    /// Minimum/maximum longitude in the cell (detects `±180°` wrap in $O(1)$ without trig!).
    min_lon: f64,
    max_lon: f64,
    /// Whether circular accumulators were populated for antimeridian averaging.
    uses_circular_lon: bool,
    count: usize,
    representative_id: u64,
    extra_member_ids: Vec<u64>,
    min_px_x: f64,
    max_px_x: f64,
    min_px_y: f64,
    max_px_y: f64,
    merged: bool,
}

impl CellAccum {
    #[inline]
    fn empty_placeholder() -> Self {
        Self {
            sum_px_x: 0.0,
            sum_px_y: 0.0,
            sum_lat: 0.0,
            sum_lon_sin: 0.0,
            sum_lon_cos: 0.0,
            sum_lon: 0.0,
            min_lon: 0.0,
            max_lon: 0.0,
            uses_circular_lon: false,
            count: 0,
            representative_id: 0,
            extra_member_ids: Vec::new(),
            min_px_x: 0.0,
            max_px_x: 0.0,
            min_px_y: 0.0,
            max_px_y: 0.0,
            merged: true,
        }
    }

    #[inline]
    fn new_single(id: u64, lat: f64, lon: f64, px_x: f64, px_y: f64) -> Self {
        Self {
            sum_px_x: px_x,
            sum_px_y: px_y,
            sum_lat: lat,
            sum_lon_sin: 0.0,
            sum_lon_cos: 0.0,
            sum_lon: lon,
            min_lon: lon,
            max_lon: lon,
            uses_circular_lon: false,
            count: 1,
            representative_id: id,
            extra_member_ids: Vec::new(),
            min_px_x: px_x,
            max_px_x: px_x,
            min_px_y: px_y,
            max_px_y: px_y,
            merged: false,
        }
    }

    #[inline]
    fn upgrade_to_circular(&mut self) {
        if !self.uses_circular_lon {
            // Exact when count == 1; for a non-wrapping sub-cell (max_lon - min_lon <= 180),
            // its mean longitude weighted by count is an accurate circular vector sum.
            let mean_rad = (self.sum_lon / (self.count as f64)).to_radians();
            let (s, c) = mean_rad.sin_cos();
            let weight = self.count as f64;
            self.sum_lon_sin = s * weight;
            self.sum_lon_cos = c * weight;
            self.uses_circular_lon = true;
        }
    }

    #[inline]
    fn add_pin(&mut self, id: u64, lat: f64, lon: f64, px_x: f64, px_y: f64, max_members: usize) {
        self.sum_px_x += px_x;
        self.sum_px_y += px_y;
        self.sum_lat += lat;
        self.min_lon = self.min_lon.min(lon);
        self.max_lon = self.max_lon.max(lon);
        if self.uses_circular_lon || (self.max_lon - self.min_lon) > 180.0 {
            self.upgrade_to_circular();
            let (s, c) = lon.to_radians().sin_cos();
            self.sum_lon_sin += s;
            self.sum_lon_cos += c;
        } else {
            self.sum_lon += lon;
        }
        self.count += 1;
        self.min_px_x = self.min_px_x.min(px_x);
        self.max_px_x = self.max_px_x.max(px_x);
        self.min_px_y = self.min_px_y.min(px_y);
        self.max_px_y = self.max_px_y.max(px_y);
        // Total member_ids = 1 (representative_id) + extra_member_ids.len()
        if max_members == 0 || (1 + self.extra_member_ids.len()) < max_members {
            self.extra_member_ids.push(id);
        }
    }

    #[inline]
    fn centroid_px(&self) -> (f64, f64) {
        let inv = 1.0 / (self.count as f64);
        (self.sum_px_x * inv, self.sum_px_y * inv)
    }

    fn absorb(&mut self, other: &mut CellAccum, max_members: usize) {
        let combined_min_lon = self.min_lon.min(other.min_lon);
        let combined_max_lon = self.max_lon.max(other.max_lon);
        let need_circular = self.uses_circular_lon
            || other.uses_circular_lon
            || (combined_max_lon - combined_min_lon) > 180.0;

        if need_circular {
            self.upgrade_to_circular();
            other.upgrade_to_circular();
            self.sum_lon_sin += other.sum_lon_sin;
            self.sum_lon_cos += other.sum_lon_cos;
        } else {
            self.sum_lon += other.sum_lon;
        }
        self.min_lon = combined_min_lon;
        self.max_lon = combined_max_lon;

        self.sum_px_x += other.sum_px_x;
        self.sum_px_y += other.sum_px_y;
        self.sum_lat += other.sum_lat;
        self.count += other.count;
        self.min_px_x = self.min_px_x.min(other.min_px_x);
        self.max_px_x = self.max_px_x.max(other.max_px_x);
        self.min_px_y = self.min_px_y.min(other.min_px_y);
        self.max_px_y = self.max_px_y.max(other.max_px_y);

        if max_members == 0 {
            self.extra_member_ids.push(other.representative_id);
            self.extra_member_ids
                .extend_from_slice(&other.extra_member_ids);
        } else {
            let current = 1 + self.extra_member_ids.len();
            if current < max_members {
                self.extra_member_ids.push(other.representative_id);
                let remaining = max_members.saturating_sub(1 + self.extra_member_ids.len());
                if remaining > 0 {
                    let take = remaining.min(other.extra_member_ids.len());
                    self.extra_member_ids
                        .extend_from_slice(&other.extra_member_ids[..take]);
                }
            }
        }
        other.merged = true;
    }

    #[inline]
    fn mean_lon(&self) -> f64 {
        if self.count <= 1 {
            return self.sum_lon;
        }
        if self.uses_circular_lon {
            // Circular mean handles antimeridian wraparound cleanly (e.g. +179.9° & -179.9° -> ±180°).
            self.sum_lon_sin.atan2(self.sum_lon_cos).to_degrees()
        } else {
            self.sum_lon / (self.count as f64)
        }
    }

    #[inline]
    fn into_member_ids(self) -> Vec<u64> {
        if self.extra_member_ids.is_empty() {
            vec![self.representative_id]
        } else {
            let mut ids = Vec::with_capacity(1 + self.extra_member_ids.len());
            ids.push(self.representative_id);
            ids.extend_from_slice(&self.extra_member_ids);
            ids
        }
    }
}

/// Clusters photo pins inside `bbox` at `opts.zoom` using $O(N)$ Web Mercator grid aggregation
/// followed by an $O(M)$ adjacent-cell supercluster merge pass.
///
/// Uses a fast non-cryptographic integer hasher, zero-allocation single-pin cells during
/// accumulation, circular-mean longitude averaging across `±180°`, and parallel `rayon`
/// Mercator projection for `>= 10,000` pins.
pub fn cluster_viewport(pins: &[GeoPin], bbox: &BBox, opts: &ClusterOptions) -> Vec<MapCluster> {
    if pins.is_empty() {
        return Vec::new();
    }

    let zoom = opts.zoom.clamp(0.0, 22.0);
    if zoom >= opts.max_cluster_zoom || opts.radius_px <= 0.0 {
        let exp = zoom.ceil() as u8;
        if pins.len() >= PARALLEL_CLUSTER_THRESHOLD {
            return pins
                .par_iter()
                .filter_map(|&pin| {
                    (validate_lat_lon(pin.lat, pin.lon) && bbox.contains(pin.lat, pin.lon)).then(
                        || MapCluster {
                            lat: pin.lat,
                            lon: pin.lon,
                            count: 1,
                            is_cluster: false,
                            representative_id: pin.id,
                            member_ids: vec![pin.id],
                            expansion_zoom: exp,
                        },
                    )
                })
                .collect();
        }
        let mut out = Vec::new();
        for &pin in pins {
            if validate_lat_lon(pin.lat, pin.lon) && bbox.contains(pin.lat, pin.lon) {
                out.push(MapCluster {
                    lat: pin.lat,
                    lon: pin.lon,
                    count: 1,
                    is_cluster: false,
                    representative_id: pin.id,
                    member_ids: vec![pin.id],
                    expansion_zoom: exp,
                });
            }
        }
        return out;
    }

    let world_px = 512.0 * 2.0_f64.powf(zoom);
    let cell_px = opts.radius_px.max(4.0);
    let inv_cell_px = 1.0 / cell_px;
    let max_members = opts.max_member_ids;

    let init_cap = (pins.len() / 8).clamp(64, 4096);
    let (mut cells, grid): (Vec<CellAccum>, HashMap<(i64, i64), usize, FastIntBuildHasher>) =
        if pins.len() >= PARALLEL_CLUSTER_THRESHOLD {
            // Parallel per-chunk Web Mercator projection + thread-local grid aggregation (zero intermediate Vec!).
            type PartialGrid = (Vec<CellAccum>, HashMap<(i64, i64), usize, FastIntBuildHasher>);
            let partials: Vec<PartialGrid> = pins
                .par_chunks(4_096)
                .map(|chunk| {
                    let mut local_cells: Vec<CellAccum> = Vec::with_capacity(128);
                    let mut local_grid: HashMap<(i64, i64), usize, FastIntBuildHasher> =
                        HashMap::with_capacity_and_hasher(128, FastIntBuildHasher);
                    for &pin in chunk {
                        if !validate_lat_lon(pin.lat, pin.lon) || !bbox.contains(pin.lat, pin.lon) {
                            continue;
                        }
                        let (px_x, px_y) = project_mercator_px(pin.lat, pin.lon, world_px);
                        let cx = (px_x * inv_cell_px).floor() as i64;
                        let cy = (px_y * inv_cell_px).floor() as i64;
                        if let Some(&idx) = local_grid.get(&(cx, cy)) {
                            local_cells[idx].add_pin(
                                pin.id,
                                pin.lat,
                                pin.lon,
                                px_x,
                                px_y,
                                max_members,
                            );
                        } else {
                            let idx = local_cells.len();
                            local_grid.insert((cx, cy), idx);
                            local_cells.push(CellAccum::new_single(
                                pin.id, pin.lat, pin.lon, px_x, px_y,
                            ));
                        }
                    }
                    (local_cells, local_grid)
                })
                .collect();

            let mut cells: Vec<CellAccum> = Vec::with_capacity(init_cap);
            let mut grid: HashMap<(i64, i64), usize, FastIntBuildHasher> =
                HashMap::with_capacity_and_hasher(init_cap, FastIntBuildHasher);
            for (mut local_cells, local_grid) in partials {
                for ((cx, cy), l_idx) in local_grid {
                    let mut cell = std::mem::replace(
                        &mut local_cells[l_idx],
                        CellAccum::empty_placeholder(),
                    );
                    if let Some(&g_idx) = grid.get(&(cx, cy)) {
                        cells[g_idx].absorb(&mut cell, max_members);
                    } else {
                        let g_idx = cells.len();
                        grid.insert((cx, cy), g_idx);
                        cells.push(cell);
                    }
                }
            }
            (cells, grid)
        } else {
            let mut cells: Vec<CellAccum> = Vec::with_capacity(init_cap);
            let mut grid: HashMap<(i64, i64), usize, FastIntBuildHasher> =
                HashMap::with_capacity_and_hasher(init_cap, FastIntBuildHasher);
            for &pin in pins {
                if !validate_lat_lon(pin.lat, pin.lon) || !bbox.contains(pin.lat, pin.lon) {
                    continue;
                }
                let (px_x, px_y) = project_mercator_px(pin.lat, pin.lon, world_px);
                let cx = (px_x * inv_cell_px).floor() as i64;
                let cy = (px_y * inv_cell_px).floor() as i64;

                if let Some(&idx) = grid.get(&(cx, cy)) {
                    cells[idx].add_pin(pin.id, pin.lat, pin.lon, px_x, px_y, max_members);
                } else {
                    let idx = cells.len();
                    grid.insert((cx, cy), idx);
                    cells.push(CellAccum::new_single(pin.id, pin.lat, pin.lon, px_x, px_y));
                }
            }
            (cells, grid)
        };

    // Supercluster-style adjacent-cell merge pass eliminates artificial grid boundaries.
    // Also supports wrapping across the ±180° antimeridian column (`world_cols`).
    let world_cols = (world_px * inv_cell_px).floor() as i64;
    let merge_radius_sq = opts.radius_px * opts.radius_px;
    let mut ordered_cells: Vec<((i64, i64), usize)> = grid.iter().map(|(&k, &v)| (k, v)).collect();
    // Deterministic descending-count order merges smaller neighbor cells into denser hubs.
    ordered_cells.sort_unstable_by(|a, b| {
        cells[b.1]
            .count
            .cmp(&cells[a.1].count)
            .then_with(|| a.0.cmp(&b.0))
    });

    const NEIGHBORS: [(i64, i64); 8] = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
    ];

    for ((cx, cy), idx) in ordered_cells {
        if cells[idx].merged {
            continue;
        }
        for (dx, dy) in NEIGHBORS {
            let mut ncx = cx + dx;
            let ncy = cy + dy;
            let mut wrapped = false;
            if world_cols > 1 {
                if ncx < 0 {
                    ncx = world_cols - 1;
                    wrapped = true;
                } else if ncx >= world_cols {
                    ncx = 0;
                    wrapped = true;
                }
            }
            let Some(&n_idx) = grid.get(&(ncx, ncy)) else {
                continue;
            };
            if n_idx == idx || cells[n_idx].merged {
                continue;
            }
            let (ax, ay) = cells[idx].centroid_px();
            let (bx, by) = cells[n_idx].centroid_px();
            let mut diff_x = (ax - bx).abs();
            if wrapped || diff_x > world_px * 0.5 {
                diff_x = (world_px - diff_x).abs();
            }
            let diff_y = ay - by;
            let dist_sq = diff_x * diff_x + diff_y * diff_y;
            if dist_sq <= merge_radius_sq {
                // Split borrow safely by swapping out neighbor before absorbing.
                let mut neighbor =
                    std::mem::replace(&mut cells[n_idx], CellAccum::empty_placeholder());
                cells[idx].absorb(&mut neighbor, max_members);
            }
        }
    }

    let max_zoom_u8 = opts.max_cluster_zoom.ceil().clamp(1.0, 22.0) as u8;
    let mut result = Vec::with_capacity(cells.len());
    for acc in cells {
        if acc.merged || acc.count == 0 {
            continue;
        }
        let inv = 1.0 / (acc.count as f64);
        let lat = acc.sum_lat * inv;
        let lon = acc.mean_lon();
        let is_cluster = acc.count > 1;
        let expansion_zoom = if !is_cluster {
            zoom.ceil() as u8
        } else {
            let span_px = (acc.max_px_x - acc.min_px_x).max(acc.max_px_y - acc.min_px_y);
            if span_px <= 1e-6 {
                max_zoom_u8
            } else {
                let extra = (opts.radius_px / span_px).max(1.0).log2().ceil();
                ((zoom + extra).ceil() as u8)
                    .clamp((zoom.floor() as u8).saturating_add(1), max_zoom_u8)
            }
        };
        let count = acc.count;
        let representative_id = acc.representative_id;
        let member_ids = acc.into_member_ids();

        result.push(MapCluster {
            lat,
            lon,
            count,
            is_cluster,
            representative_id,
            member_ids,
            expansion_zoom,
        });
    }

    result
}

/// Web Mercator pixel projection (`x`, `y`) in `[0, world_px]`.
#[inline]
fn project_mercator_px(lat: f64, lon: f64, world_px: f64) -> (f64, f64) {
    let clamped_lat = lat.clamp(-85.051_128_78, 85.051_128_78);
    let x = (lon + 180.0) / 360.0;
    let sin_lat = clamped_lat.to_radians().sin();
    let y = 0.5 - ((1.0 + sin_lat) / (1.0 - sin_lat)).ln() / (4.0 * std::f64::consts::PI);
    (x * world_px, y * world_px)
}

/// Filters arbitrary items within `radius_m` meters of `(center_lat, center_lon)` using a fast
/// degree bounding-box prefilter followed by exact Haversine distance.
///
/// Returns `(item_index, distance_m)` sorted ascending by distance.
pub fn filter_within_radius<T>(
    items: &[T],
    center_lat: f64,
    center_lon: f64,
    radius_m: f64,
    coords: impl Fn(&T) -> Option<(f64, f64)>,
) -> Vec<(usize, f64)> {
    if !validate_lat_lon(center_lat, center_lon) || !radius_m.is_finite() || radius_m < 0.0 {
        return Vec::new();
    }

    let delta_lat = (radius_m / EARTH_RADIUS_M).to_degrees();
    let min_lat = (center_lat - delta_lat).max(-90.0);
    let max_lat = (center_lat + delta_lat).min(90.0);

    // Near the poles, skip longitude prefilter to avoid division by ~0.
    let cos_lat = center_lat.to_radians().cos().abs();
    let lon_filter = if cos_lat > 1e-4 && delta_lat < 89.0 {
        let delta_lon = (delta_lat / cos_lat).min(180.0);
        if delta_lon < 180.0 {
            Some(delta_lon)
        } else {
            None
        }
    } else {
        None
    };

    let mut hits = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let Some((lat, lon)) = coords(item) else {
            continue;
        };
        if !validate_lat_lon(lat, lon) {
            continue;
        }
        if lat < min_lat || lat > max_lat {
            continue;
        }
        if let Some(dlon_lim) = lon_filter {
            let mut dlon = (lon - center_lon).abs();
            if dlon > 180.0 {
                dlon = 360.0 - dlon;
            }
            if dlon > dlon_lim + 1e-6 {
                continue;
            }
        }

        let d = haversine_distance_m(center_lat, center_lon, lat, lon);
        if d <= radius_m {
            hits.push((idx, d));
        }
    }

    hits.sort_by(|a, b| a.1.total_cmp(&b.1));
    hits
}

/// Convenience wrapper around [`filter_within_radius`] for [`GeoPin`] slices.
///
/// Returns `(pin_id, distance_m)` sorted ascending by distance.
pub fn filter_pins_within_radius(
    pins: &[GeoPin],
    center_lat: f64,
    center_lon: f64,
    radius_m: f64,
) -> Vec<(u64, f64)> {
    filter_within_radius(pins, center_lat, center_lon, radius_m, |p| Some((p.lat, p.lon)))
        .into_iter()
        .map(|(idx, dist)| (pins[idx].id, dist))
        .collect()
}
