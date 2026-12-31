//! $O(\log N)$ parallel photo-to-track synchronizer with linear/SLERP interpolation and heading calculation.

use std::path::PathBuf;

use chrono::{TimeZone, Utc};
use grs_core::{GeoPoint, HeadingRef};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::math::{
    haversine_distance_m, initial_bearing_deg, linear_interp_lat_lon, slerp_lat_lon,
};
use crate::tracks::{Track, TrackPoint};

/// Distance threshold in meters above which interpolation switches from linear to 3D unit-vector SLERP.
const SLERP_THRESHOLD_M: f64 = 10_000.0;

/// Minimum displacement in meters between two track points to compute a meaningful movement heading.
const MIN_HEADING_DIST_M: f64 = 0.5;

/// Options controlling how photo timestamps are matched against GPS tracks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackSyncOptions {
    /// Maximum allowed time gap in seconds between a photo and matching track point(s).
    pub max_diff_secs: i64,
    /// When `true`, interpolates between bracketing track points (linear < 10 km, 3D SLERP >= 10 km).
    /// When `false`, snaps to the nearest track point within `max_diff_secs`.
    pub interpolate: bool,
    /// When `true`, only considers track points at or before the adjusted photo timestamp.
    pub past_points_only: bool,
    /// When `true`, computes forward movement azimuth (`0.0..360.0` True North) for `GPSImgDirection`.
    pub compute_heading: bool,
    /// Additive camera clock correction in seconds: `adjusted_utc = photo_time + camera_clock_offset_secs - timezone_offset_secs`.
    /// Example: if the camera clock ran 12 seconds slow, pass `+12`.
    pub camera_clock_offset_secs: i64,
    /// Timezone offset in seconds east of UTC when `photo_time` represents naive local time.
    /// Example: UTC+3 (`+10800`) subtracts 3 hours to align with UTC GPS track timestamps.
    /// Pass `0` when photo timestamps are already UTC.
    pub timezone_offset_secs: i64,
}

impl Default for TrackSyncOptions {
    fn default() -> Self {
        Self {
            max_diff_secs: 300,
            interpolate: true,
            past_points_only: false,
            compute_heading: true,
            camera_clock_offset_secs: 0,
            timezone_offset_secs: 0,
        }
    }
}

/// Output of synchronizing a single photo against one or more GPS tracks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackSyncMatch {
    pub path: PathBuf,
    pub matched: bool,
    pub geo: Option<GeoPoint>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub ele: Option<f64>,
    pub heading_deg: Option<f64>,
    pub interpolated: bool,
    /// Absolute time difference in milliseconds to the nearest matched track point.
    pub time_diff_ms: Option<i64>,
    pub track_name: Option<String>,
}

impl TrackSyncMatch {
    fn unmatched(path: PathBuf) -> Self {
        Self {
            path,
            matched: false,
            geo: None,
            lat: None,
            lon: None,
            ele: None,
            heading_deg: None,
            interpolated: false,
            time_diff_ms: None,
            track_name: None,
        }
    }
}

/// Pre-indexed view of a non-empty sorted track segment for fast $O(\log N)$ lookup.
struct IndexedSegment<'a> {
    track_name: &'a str,
    points: &'a [TrackPoint],
    min_time_ms: i64,
    max_time_ms: i64,
}

#[derive(Debug, Clone)]
struct Candidate<'a> {
    lat: f64,
    lon: f64,
    ele: Option<f64>,
    heading_deg: Option<f64>,
    interpolated: bool,
    time_diff_ms: i64,
    track_name: &'a str,
    effective_time_ms: i64,
}

/// Synchronizes a batch of `(photo_path, photo_time_unix_ms)` pairs against `tracks` in parallel
/// using `rayon` and $O(\log N)$ binary search (`partition_point`).
pub fn sync_photos_to_tracks(
    photos: &[(PathBuf, i64)],
    tracks: &[Track],
    opts: &TrackSyncOptions,
) -> Vec<TrackSyncMatch> {
    let segments = build_segment_index(tracks);
    if segments.is_empty() {
        return photos
            .iter()
            .map(|(p, _)| TrackSyncMatch::unmatched(p.clone()))
            .collect();
    }

    let max_diff_ms = opts.max_diff_secs.max(0).saturating_mul(1000);
    let offset_ms = opts
        .camera_clock_offset_secs
        .saturating_sub(opts.timezone_offset_secs)
        .saturating_mul(1000);

    photos
        .par_iter()
        .map(|(path, photo_time_ms)| {
            let target_ms = photo_time_ms.saturating_add(offset_ms);
            match find_best_candidate(target_ms, &segments, max_diff_ms, opts) {
                Some(best) => candidate_to_match(path.clone(), best),
                None => TrackSyncMatch::unmatched(path.clone()),
            }
        })
        .collect()
}

/// Synchronizes a single photo timestamp (`photo_time_unix_ms`) against `tracks`.
pub fn sync_single_photo(
    path: PathBuf,
    photo_time_unix_ms: i64,
    tracks: &[Track],
    opts: &TrackSyncOptions,
) -> TrackSyncMatch {
    let segments = build_segment_index(tracks);
    if segments.is_empty() {
        return TrackSyncMatch::unmatched(path);
    }
    let max_diff_ms = opts.max_diff_secs.max(0).saturating_mul(1000);
    let offset_ms = opts
        .camera_clock_offset_secs
        .saturating_sub(opts.timezone_offset_secs)
        .saturating_mul(1000);
    let target_ms = photo_time_unix_ms.saturating_add(offset_ms);
    match find_best_candidate(target_ms, &segments, max_diff_ms, opts) {
        Some(best) => candidate_to_match(path, best),
        None => TrackSyncMatch::unmatched(path),
    }
}

fn build_segment_index(tracks: &[Track]) -> Vec<IndexedSegment<'_>> {
    let mut out = Vec::new();
    for track in tracks {
        for seg in &track.segments {
            if let (Some(first), Some(last)) = (seg.points.first(), seg.points.last()) {
                out.push(IndexedSegment {
                    track_name: &track.name,
                    points: &seg.points,
                    min_time_ms: first.time_unix_ms,
                    max_time_ms: last.time_unix_ms,
                });
            }
        }
    }
    out
}

fn find_best_candidate<'a>(
    target_ms: i64,
    segments: &[IndexedSegment<'a>],
    max_diff_ms: i64,
    opts: &TrackSyncOptions,
) -> Option<Candidate<'a>> {
    let mut best: Option<Candidate<'a>> = None;

    for seg in segments {
        // O(1) time-range pruning per segment.
        if target_ms < seg.min_time_ms.saturating_sub(max_diff_ms)
            || target_ms > seg.max_time_ms.saturating_add(max_diff_ms)
        {
            continue;
        }
        if opts.past_points_only && target_ms < seg.min_time_ms {
            continue;
        }

        if let Some(cand) = eval_segment(target_ms, seg, max_diff_ms, opts) {
            let replace = match &best {
                None => true,
                Some(cur) => {
                    cand.time_diff_ms < cur.time_diff_ms
                        || (cand.time_diff_ms == cur.time_diff_ms
                            && cand.interpolated
                            && !cur.interpolated)
                }
            };
            if replace {
                best = Some(cand);
                if best.as_ref().is_some_and(|b| b.time_diff_ms == 0) {
                    break;
                }
            }
        }
    }

    best
}

fn eval_segment<'a>(
    target_ms: i64,
    seg: &IndexedSegment<'a>,
    max_diff_ms: i64,
    opts: &TrackSyncOptions,
) -> Option<Candidate<'a>> {
    let pts = seg.points;
    // First index with time > target_ms
    let idx = pts.partition_point(|p| p.time_unix_ms <= target_ms);
    let prev_idx = idx.checked_sub(1);
    let next_idx = if idx < pts.len() { Some(idx) } else { None };

    // Exact match at prev_idx.
    if let Some(pi) = prev_idx {
        let p = &pts[pi];
        if p.time_unix_ms == target_ms {
            let heading_deg = opts
                .compute_heading
                .then(|| heading_at_index(pts, pi))
                .flatten();
            return Some(Candidate {
                lat: p.lat,
                lon: p.lon,
                ele: p.ele,
                heading_deg,
                interpolated: false,
                time_diff_ms: 0,
                track_name: seg.track_name,
                effective_time_ms: target_ms,
            });
        }
    }

    // Past-points-only mode: never look ahead of target_ms.
    if opts.past_points_only {
        let pi = prev_idx?;
        let p = &pts[pi];
        let diff = target_ms - p.time_unix_ms;
        if diff <= max_diff_ms {
            let heading_deg = opts
                .compute_heading
                .then(|| heading_at_index(pts, pi))
                .flatten();
            return Some(Candidate {
                lat: p.lat,
                lon: p.lon,
                ele: p.ele,
                heading_deg,
                interpolated: false,
                time_diff_ms: diff,
                track_name: seg.track_name,
                effective_time_ms: target_ms,
            });
        }
        return None;
    }

    // Interpolate between bracketing points when both exist and both are within max_diff_ms.
    if opts.interpolate {
        if let (Some(pi), Some(ni)) = (prev_idx, next_idx) {
            let a = &pts[pi];
            let b = &pts[ni];
            let prev_diff = target_ms - a.time_unix_ms;
            let next_diff = b.time_unix_ms - target_ms;
            let span = b.time_unix_ms - a.time_unix_ms;

            if span > 0 && prev_diff <= max_diff_ms && next_diff <= max_diff_ms {
                let t = (prev_diff as f64) / (span as f64);
                let dist_m = haversine_distance_m(a.lat, a.lon, b.lat, b.lon);
                let (lat, lon) = if dist_m < SLERP_THRESHOLD_M {
                    linear_interp_lat_lon(a.lat, a.lon, b.lat, b.lon, t)
                } else {
                    slerp_lat_lon(a.lat, a.lon, b.lat, b.lon, t)
                };
                let ele = match (a.ele, b.ele) {
                    (Some(ea), Some(eb)) => Some(ea + (eb - ea) * t),
                    (Some(ea), None) => Some(ea),
                    (None, Some(eb)) => Some(eb),
                    (None, None) => None,
                };
                let heading_deg = if opts.compute_heading {
                    if dist_m >= MIN_HEADING_DIST_M {
                        Some(initial_bearing_deg(a.lat, a.lon, b.lat, b.lon))
                    } else {
                        heading_at_index(pts, pi).or_else(|| heading_at_index(pts, ni))
                    }
                } else {
                    None
                };

                return Some(Candidate {
                    lat,
                    lon,
                    ele,
                    heading_deg,
                    interpolated: true,
                    time_diff_ms: prev_diff.min(next_diff),
                    track_name: seg.track_name,
                    effective_time_ms: target_ms,
                });
            }
        }
    }

    // Fallback: snap to nearest point (prev or next) within max_diff_ms.
    let nearest = match (prev_idx, next_idx) {
        (Some(pi), Some(ni)) => {
            let dp = (target_ms - pts[pi].time_unix_ms).abs();
            let dn = (pts[ni].time_unix_ms - target_ms).abs();
            if dp <= dn {
                Some((pi, dp))
            } else {
                Some((ni, dn))
            }
        }
        (Some(pi), None) => Some((pi, (target_ms - pts[pi].time_unix_ms).abs())),
        (None, Some(ni)) => Some((ni, (pts[ni].time_unix_ms - target_ms).abs())),
        (None, None) => None,
    }?;

    if nearest.1 <= max_diff_ms {
        let p = &pts[nearest.0];
        let heading_deg = opts
            .compute_heading
            .then(|| heading_at_index(pts, nearest.0))
            .flatten();
        return Some(Candidate {
            lat: p.lat,
            lon: p.lon,
            ele: p.ele,
            heading_deg,
            interpolated: false,
            time_diff_ms: nearest.1,
            track_name: seg.track_name,
            effective_time_ms: target_ms,
        });
    }

    None
}

/// Computes forward heading at index `i` using the nearest non-stationary neighbor
/// (preferring forward segment `i -> i+1`, falling back to `i-1 -> i`).
fn heading_at_index(pts: &[TrackPoint], i: usize) -> Option<f64> {
    let cur = &pts[i];
    if let Some(next) = pts.get(i + 1) {
        if haversine_distance_m(cur.lat, cur.lon, next.lat, next.lon) >= MIN_HEADING_DIST_M {
            return Some(initial_bearing_deg(cur.lat, cur.lon, next.lat, next.lon));
        }
    }
    if i > 0 {
        let prev = &pts[i - 1];
        if haversine_distance_m(prev.lat, prev.lon, cur.lat, cur.lon) >= MIN_HEADING_DIST_M {
            return Some(initial_bearing_deg(prev.lat, prev.lon, cur.lat, cur.lon));
        }
    }
    None
}

fn candidate_to_match(path: PathBuf, c: Candidate<'_>) -> TrackSyncMatch {
    let gps_timestamp_utc = Utc
        .timestamp_millis_opt(c.effective_time_ms)
        .single()
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%SZ").to_string());

    let geo = GeoPoint {
        lat: c.lat,
        lon: c.lon,
        altitude_m: c.ele,
        heading_deg: c.heading_deg,
        heading_ref: c.heading_deg.map(|_| HeadingRef::TrueNorth),
        dest_lat: None,
        dest_lon: None,
        gps_timestamp_utc,
    };

    TrackSyncMatch {
        path,
        matched: true,
        geo: Some(geo),
        lat: Some(c.lat),
        lon: Some(c.lon),
        ele: c.ele,
        heading_deg: c.heading_deg,
        interpolated: c.interpolated,
        time_diff_ms: Some(c.time_diff_ms),
        track_name: Some(c.track_name.to_string()),
    }
}
