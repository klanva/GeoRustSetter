//! Multi-format GPS track loader (GPX, KML/KMZ, FIT, NMEA 0183) and track processing utilities.

use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use fitparser::de::{from_bytes_with_options, DecodeOption};
use fitparser::profile::MesgNum;
use fitparser::Value as FitValue;
use grs_core::{GrsError, GrsResult};
use kml::types::{Element as KmlElement, Geometry as KmlGeometry, Kml};
use kml::KmlReader;
use quick_xml::events::Event as XmlEvent;
use quick_xml::Reader as XmlReader;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use tracing::debug;

use crate::math::{haversine_distance_m, point_to_segment_distance_m, validate_lat_lon};

/// Garmin FIT epoch (`1989-12-31T00:00:00Z`) expressed in Unix seconds.
pub const GARMIN_EPOCH_UNIX_SECS: i64 = 631_065_600;

/// Supported GPS track file formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackFormat {
    Gpx,
    Kml,
    Kmz,
    Fit,
    Nmea,
}

impl TrackFormat {
    /// Detects track format from a file path's extension.
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "gpx" => Some(Self::Gpx),
            "kml" => Some(Self::Kml),
            "kmz" => Some(Self::Kmz),
            "fit" => Some(Self::Fit),
            "nmea" | "nme" | "log" | "txt" => Some(Self::Nmea),
            _ => None,
        }
    }
}

/// A single timestamped GPS track point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TrackPoint {
    pub lat: f64,
    pub lon: f64,
    pub ele: Option<f64>,
    pub time_unix_ms: i64,
}

/// A contiguous sequence of track points sorted by `time_unix_ms`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TrackSegment {
    pub points: Vec<TrackPoint>,
}

impl TrackSegment {
    /// Sorts points ascending by `time_unix_ms` (stable for equal timestamps), skipping the sort
    /// in $O(N)$ when the segment is already monotonically non-decreasing.
    pub fn sort_by_time(&mut self) {
        if !self.points.is_sorted_by_key(|p| p.time_unix_ms) {
            self.points.sort_by_key(|p| p.time_unix_ms);
        }
    }

    /// Returns `(min_time_unix_ms, max_time_unix_ms)` if the segment is non-empty.
    pub fn time_bounds(&self) -> Option<(i64, i64)> {
        let first = self.points.first()?;
        let last = self.points.last()?;
        Some((first.time_unix_ms, last.time_unix_ms))
    }
}

/// Unified track representation across GPX, KML/KMZ, FIT, and NMEA sources.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Track {
    pub name: String,
    pub source_path: Option<PathBuf>,
    pub segments: Vec<TrackSegment>,
}

impl Track {
    /// Total number of points across all segments.
    pub fn point_count(&self) -> usize {
        self.segments.iter().map(|s| s.points.len()).sum()
    }

    /// Returns `(min_time_unix_ms, max_time_unix_ms)` across all segments.
    pub fn time_bounds(&self) -> Option<(i64, i64)> {
        let mut min_t = i64::MAX;
        let mut max_t = i64::MIN;
        let mut found = false;
        for seg in &self.segments {
            if let Some((a, b)) = seg.time_bounds() {
                min_t = min_t.min(a);
                max_t = max_t.max(b);
                found = true;
            }
        }
        found.then_some((min_t, max_t))
    }

    /// Returns geographic bounding box `(min_lat, min_lon, max_lat, max_lon)` across all points.
    pub fn bounds(&self) -> Option<(f64, f64, f64, f64)> {
        let mut min_lat = f64::INFINITY;
        let mut min_lon = f64::INFINITY;
        let mut max_lat = f64::NEG_INFINITY;
        let mut max_lon = f64::NEG_INFINITY;
        let mut found = false;
        for seg in &self.segments {
            for pt in &seg.points {
                min_lat = min_lat.min(pt.lat);
                min_lon = min_lon.min(pt.lon);
                max_lat = max_lat.max(pt.lat);
                max_lon = max_lon.max(pt.lon);
                found = true;
            }
        }
        found.then_some((min_lat, min_lon, max_lat, max_lon))
    }

    /// Ensures all segments are non-empty and sorted ascending by timestamp.
    pub fn normalize(&mut self) {
        self.segments.retain(|s| !s.points.is_empty());
        for seg in &mut self.segments {
            seg.sort_by_time();
        }
    }
}

/// Configuration for track cleanup (outlier removal and segment splitting).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackCleanupOptions {
    /// Split segment if consecutive points are separated by more than this many seconds.
    pub split_seconds: Option<i64>,
    /// Split segment if consecutive points are separated by more than this many meters.
    pub split_meters: Option<f64>,
    /// Remove runaway GPS jumps exceeding this speed in meters/second (e.g. `350.0` m/s).
    pub max_speed_mps: Option<f64>,
}

impl Default for TrackCleanupOptions {
    fn default() -> Self {
        Self {
            split_seconds: None,
            split_meters: None,
            max_speed_mps: Some(350.0),
        }
    }
}

/// Converts Garmin FIT semicircle coordinates (`i32`) to WGS84 decimal degrees.
///
/// Formula: `semicircles * (180.0 / 2^31)`.
#[inline]
pub fn garmin_semicircles_to_deg(semicircles: i32) -> f64 {
    f64::from(semicircles) * (180.0 / 2_147_483_648.0)
}

/// Converts Garmin FIT timestamp (seconds since `1989-12-31T00:00:00Z`) to Unix epoch milliseconds.
#[inline]
pub fn garmin_timestamp_to_unix_ms(garmin_secs: u32) -> i64 {
    (i64::from(garmin_secs) + GARMIN_EPOCH_UNIX_SECS) * 1000
}

/// Loads a single GPS track file, auto-detecting format from its extension.
pub fn load_track(path: &Path) -> GrsResult<Track> {
    let format = TrackFormat::from_path(path).ok_or_else(|| {
        GrsError::UnsupportedFormat(format!(
            "Unrecognized GPS track extension: {}",
            path.display()
        ))
    })?;
    let name_fallback = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Track")
        .to_string();

    let track = match format {
        TrackFormat::Gpx => {
            let bytes = std::fs::read(path).map_err(|source| GrsError::Io {
                path: path.display().to_string(),
                source,
            })?;
            parse_gpx_bytes(&bytes, &name_fallback, Some(path.to_path_buf()))?
        }
        TrackFormat::Kml => {
            let content = std::fs::read_to_string(path).map_err(|source| GrsError::Io {
                path: path.display().to_string(),
                source,
            })?;
            let mut t = parse_kml_str(&content, &name_fallback)?;
            t.source_path = Some(path.to_path_buf());
            t
        }
        TrackFormat::Kmz => parse_kmz_path(path, &name_fallback)?,
        TrackFormat::Fit => {
            let bytes = std::fs::read(path).map_err(|source| GrsError::Io {
                path: path.display().to_string(),
                source,
            })?;
            let mut t = parse_fit_bytes(&bytes, &name_fallback)?;
            t.source_path = Some(path.to_path_buf());
            t
        }
        TrackFormat::Nmea => {
            let content = std::fs::read_to_string(path).map_err(|source| GrsError::Io {
                path: path.display().to_string(),
                source,
            })?;
            let mut t = parse_nmea_str(&content, &name_fallback)?;
            t.source_path = Some(path.to_path_buf());
            t
        }
    };

    // Every parser above already filters empty segments and ensures each segment is sorted by time.
    Ok(track)
}

/// Loads multiple GPS track files in parallel using `rayon`.
pub fn load_tracks(paths: &[PathBuf]) -> GrsResult<Vec<Track>> {
    paths.par_iter().map(|p| load_track(p)).collect()
}

// ---------------------------------------------------------------------------
// GPX Parser (`gpx` crate + fast `quick-xml` parser/fallback)
// ---------------------------------------------------------------------------

/// Parses GPX XML from a string into a unified [`Track`].
pub fn parse_gpx_str(xml: &str, name_fallback: &str) -> GrsResult<Track> {
    parse_gpx_bytes(xml.as_bytes(), name_fallback, None)
}

/// Parses GPX XML from any [`Read`] source into a unified [`Track`].
pub fn parse_gpx_reader<R: Read>(
    mut reader: R,
    name_fallback: &str,
    source_path: Option<PathBuf>,
) -> GrsResult<Track> {
    let mut buf = Vec::new();
    reader.read_to_end(&mut buf).map_err(|source| GrsError::Io {
        path: source_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| name_fallback.to_string()),
        source,
    })?;
    parse_gpx_bytes(&buf, name_fallback, source_path)
}

/// Parses GPX bytes using the fast streaming `quick-xml` track parser first,
/// falling back to the `gpx` crate for routes/waypoints/complex schemas.
pub fn parse_gpx_bytes(
    bytes: &[u8],
    name_fallback: &str,
    source_path: Option<PathBuf>,
) -> GrsResult<Track> {
    // Fast path for standard GPX track files (handles 50k-200k points in a few milliseconds).
    if let Ok(fast_track) = parse_gpx_fast_xml(bytes, name_fallback, source_path.clone()) {
        if fast_track.point_count() > 0 {
            debug!(
                points = fast_track.point_count(),
                segments = fast_track.segments.len(),
                "parsed GPX via fast quick-xml path"
            );
            return Ok(fast_track);
        }
    }

    // Fallback to the `gpx` crate (supports `<rte>`, `<wpt>`, GPX 1.0/1.1 extensions, etc.).
    parse_gpx_with_gpx_crate(bytes, name_fallback, source_path)
}

/// Parses GPX bytes explicitly using the `gpx` crate.
pub fn parse_gpx_with_gpx_crate(
    bytes: &[u8],
    name_fallback: &str,
    source_path: Option<PathBuf>,
) -> GrsResult<Track> {
    let gpx_doc = gpx::read(BufReader::new(bytes)).map_err(|e| GrsError::MalformedMetadata {
        path: source_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| name_fallback.to_string()),
        reason: format!("GPX parse error: {e}"),
    })?;

    let mut name: Option<String> = gpx_doc
        .metadata
        .as_ref()
        .and_then(|m| m.name.clone())
        .filter(|s| !s.trim().is_empty());

    let mut segments = Vec::new();
    for trk in &gpx_doc.tracks {
        if name.is_none() {
            name = trk.name.clone().filter(|s| !s.trim().is_empty());
        }
        for seg in &trk.segments {
            let mut pts = Vec::with_capacity(seg.points.len());
            for wpt in &seg.points {
                let p = wpt.point();
                let lat = p.y();
                let lon = p.x();
                if !validate_lat_lon(lat, lon) {
                    continue;
                }
                let time_unix_ms = wpt
                    .time
                    .and_then(|t| t.format().ok())
                    .and_then(|s| parse_iso8601_unix_ms(&s))
                    .unwrap_or(0);
                pts.push(TrackPoint {
                    lat,
                    lon,
                    ele: wpt.elevation,
                    time_unix_ms,
                });
            }
            if !pts.is_empty() {
                let mut ts = TrackSegment { points: pts };
                ts.sort_by_time();
                segments.push(ts);
            }
        }
    }

    // If no `<trk>` points were found, also collect `<rte>` and `<wpt>` points.
    if segments.is_empty() {
        for rte in &gpx_doc.routes {
            if name.is_none() {
                name = rte.name.clone().filter(|s| !s.trim().is_empty());
            }
            let mut pts = Vec::with_capacity(rte.points.len());
            for wpt in &rte.points {
                let p = wpt.point();
                let lat = p.y();
                let lon = p.x();
                if !validate_lat_lon(lat, lon) {
                    continue;
                }
                let time_unix_ms = wpt
                    .time
                    .and_then(|t| t.format().ok())
                    .and_then(|s| parse_iso8601_unix_ms(&s))
                    .unwrap_or(0);
                pts.push(TrackPoint {
                    lat,
                    lon,
                    ele: wpt.elevation,
                    time_unix_ms,
                });
            }
            if !pts.is_empty() {
                let mut ts = TrackSegment { points: pts };
                ts.sort_by_time();
                segments.push(ts);
            }
        }
    }

    if segments.is_empty() && !gpx_doc.waypoints.is_empty() {
        let mut pts = Vec::with_capacity(gpx_doc.waypoints.len());
        for wpt in &gpx_doc.waypoints {
            let p = wpt.point();
            let lat = p.y();
            let lon = p.x();
            if !validate_lat_lon(lat, lon) {
                continue;
            }
            let time_unix_ms = wpt
                .time
                .and_then(|t| t.format().ok())
                .and_then(|s| parse_iso8601_unix_ms(&s))
                .unwrap_or(0);
            pts.push(TrackPoint {
                lat,
                lon,
                ele: wpt.elevation,
                time_unix_ms,
            });
        }
        if !pts.is_empty() {
            let mut ts = TrackSegment { points: pts };
            ts.sort_by_time();
            segments.push(ts);
        }
    }

    Ok(Track {
        name: name.unwrap_or_else(|| name_fallback.to_string()),
        source_path,
        segments,
    })
}

fn parse_gpx_fast_xml(
    bytes: &[u8],
    name_fallback: &str,
    source_path: Option<PathBuf>,
) -> GrsResult<Track> {
    let mut reader = XmlReader::from_reader(bytes);
    reader.config_mut().trim_text(true);

    let mut buf = Vec::with_capacity(4096);
    let mut track_name: Option<String> = None;
    let mut segments: Vec<TrackSegment> = Vec::new();
    let est_points = (bytes.len() / 120).clamp(16, 250_000);
    let mut cur_seg: Vec<TrackPoint> = Vec::with_capacity(est_points);

    let mut in_trk = false;
    let mut in_trkseg = false;
    let mut in_trkpt = false;
    let mut in_ele = false;
    let mut in_time = false;
    let mut in_name = false;

    let mut cur_lat: Option<f64> = None;
    let mut cur_lon: Option<f64> = None;
    let mut cur_ele: Option<f64> = None;
    let mut cur_time: i64 = 0;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(XmlEvent::Start(ref e)) => {
                let local = e.local_name();
                match local.as_ref() {
                    b"trk" => in_trk = true,
                    b"trkseg" => {
                        in_trkseg = true;
                        cur_seg.clear();
                    }
                    b"trkpt" => {
                        in_trkpt = true;
                        cur_lat = None;
                        cur_lon = None;
                        cur_ele = None;
                        cur_time = 0;
                        for attr in e.attributes().flatten() {
                            match attr.key.as_ref() {
                                b"lat" => {
                                    if let Ok(v) = std::str::from_utf8(&attr.value) {
                                        cur_lat = v.trim().parse::<f64>().ok();
                                    }
                                }
                                b"lon" => {
                                    if let Ok(v) = std::str::from_utf8(&attr.value) {
                                        cur_lon = v.trim().parse::<f64>().ok();
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    b"ele" if in_trkpt => in_ele = true,
                    b"time" if in_trkpt => in_time = true,
                    b"name" if in_trk && !in_trkpt && track_name.is_none() => in_name = true,
                    _ => {}
                }
            }
            Ok(XmlEvent::Empty(ref e)) => {
                if e.local_name().as_ref() == b"trkpt" {
                    let mut lat = None;
                    let mut lon = None;
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            b"lat" => {
                                lat = std::str::from_utf8(&attr.value)
                                    .ok()
                                    .and_then(|s| s.trim().parse::<f64>().ok());
                            }
                            b"lon" => {
                                lon = std::str::from_utf8(&attr.value)
                                    .ok()
                                    .and_then(|s| s.trim().parse::<f64>().ok());
                            }
                            _ => {}
                        }
                    }
                    if let (Some(lat), Some(lon)) = (lat, lon) {
                        if validate_lat_lon(lat, lon) {
                            cur_seg.push(TrackPoint {
                                lat,
                                lon,
                                ele: None,
                                time_unix_ms: 0,
                            });
                        }
                    }
                }
            }
            Ok(XmlEvent::Text(ref e)) => {
                if in_ele {
                    if let Ok(txt) = e.unescape() {
                        cur_ele = txt.trim().parse::<f64>().ok().filter(|v| v.is_finite());
                    }
                } else if in_time {
                    if let Ok(txt) = e.unescape() {
                        if let Some(ms) = parse_iso8601_unix_ms(txt.trim()) {
                            cur_time = ms;
                        }
                    }
                } else if in_name {
                    if let Ok(txt) = e.unescape() {
                        let s = txt.trim();
                        if !s.is_empty() {
                            track_name = Some(s.to_string());
                        }
                    }
                }
            }
            Ok(XmlEvent::End(ref e)) => {
                let local = e.local_name();
                match local.as_ref() {
                    b"ele" => in_ele = false,
                    b"time" => in_time = false,
                    b"name" => in_name = false,
                    b"trkpt" => {
                        if in_trkpt {
                            if let (Some(lat), Some(lon)) = (cur_lat, cur_lon) {
                                if validate_lat_lon(lat, lon) {
                                    cur_seg.push(TrackPoint {
                                        lat,
                                        lon,
                                        ele: cur_ele,
                                        time_unix_ms: cur_time,
                                    });
                                }
                            }
                        }
                        in_trkpt = false;
                    }
                    b"trkseg" => {
                        if in_trkseg && !cur_seg.is_empty() {
                            let mut ts = TrackSegment {
                                points: std::mem::take(&mut cur_seg),
                            };
                            ts.sort_by_time();
                            segments.push(ts);
                        }
                        in_trkseg = false;
                    }
                    b"trk" => in_trk = false,
                    _ => {}
                }
            }
            Ok(XmlEvent::Eof) => break,
            Err(e) => {
                return Err(GrsError::MalformedMetadata {
                    path: source_path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| name_fallback.to_string()),
                    reason: format!("XML parse error: {e}"),
                });
            }
            _ => {}
        }
        buf.clear();
    }

    if !cur_seg.is_empty() {
        let mut ts = TrackSegment { points: cur_seg };
        ts.sort_by_time();
        segments.push(ts);
    }

    Ok(Track {
        name: track_name.unwrap_or_else(|| name_fallback.to_string()),
        source_path,
        segments,
    })
}

// ---------------------------------------------------------------------------
// KML / KMZ Parser (`kml` crate)
// ---------------------------------------------------------------------------

/// Parses a KML string into a unified [`Track`].
///
/// Supports `<LineString>`, timestamped `<Placemark><Point>`, `<MultiGeometry>`,
/// and Google Earth `<gx:Track>` (`<when>` + `<gx:coord>`).
pub fn parse_kml_str(xml: &str, name_fallback: &str) -> GrsResult<Track> {
    let kml_root: Kml<f64> = xml.parse().map_err(|e| GrsError::MalformedMetadata {
        path: name_fallback.to_string(),
        reason: format!("KML parse error: {e}"),
    })?;
    Ok(extract_kml_track(kml_root, name_fallback, None))
}

fn parse_kmz_path(path: &Path, name_fallback: &str) -> GrsResult<Track> {
    let mut reader =
        KmlReader::<_, f64>::from_kmz_path(path).map_err(|e| GrsError::MalformedMetadata {
            path: path.display().to_string(),
            reason: format!("KMZ open error: {e}"),
        })?;
    let kml_root = reader.read().map_err(|e| GrsError::MalformedMetadata {
        path: path.display().to_string(),
        reason: format!("KMZ parse error: {e}"),
    })?;
    Ok(extract_kml_track(
        kml_root,
        name_fallback,
        Some(path.to_path_buf()),
    ))
}

fn extract_kml_track(kml_root: Kml<f64>, name_fallback: &str, source_path: Option<PathBuf>) -> Track {
    let mut name: Option<String> = None;
    let mut segments: Vec<TrackSegment> = Vec::new();
    let mut loose_points: Vec<TrackPoint> = Vec::new();

    collect_kml_node(&kml_root, &mut name, &mut segments, &mut loose_points);

    if !loose_points.is_empty() {
        let mut seg = TrackSegment {
            points: loose_points,
        };
        seg.sort_by_time();
        segments.push(seg);
    }

    let mut track = Track {
        name: name.unwrap_or_else(|| name_fallback.to_string()),
        source_path,
        segments,
    };
    track.normalize();
    track
}

fn collect_kml_node(
    node: &Kml<f64>,
    name: &mut Option<String>,
    segments: &mut Vec<TrackSegment>,
    loose_points: &mut Vec<TrackPoint>,
) {
    match node {
        Kml::KmlDocument(doc) => {
            for el in &doc.elements {
                collect_kml_node(el, name, segments, loose_points);
            }
        }
        Kml::Document { elements, .. } => {
            for el in elements {
                if let Kml::Element(raw) = el {
                    if raw.name.eq_ignore_ascii_case("name") && name.is_none() {
                        if let Some(c) = raw.content.as_deref().map(str::trim) {
                            if !c.is_empty() {
                                *name = Some(c.to_string());
                            }
                        }
                    }
                }
                collect_kml_node(el, name, segments, loose_points);
            }
        }
        Kml::Folder(folder) => {
            if name.is_none() {
                if let Some(n) = folder.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    *name = Some(n.to_string());
                }
            }
            for el in &folder.elements {
                collect_kml_node(el, name, segments, loose_points);
            }
        }
        Kml::Placemark(pm) => {
            if name.is_none() {
                if let Some(n) = pm.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    *name = Some(n.to_string());
                }
            }
            let (ts_when, ts_span) = extract_kml_time_metadata(&pm.children);
            if let Some(geom) = &pm.geometry {
                collect_kml_geometry(geom, ts_when, ts_span, segments, loose_points);
            }
            for child in &pm.children {
                collect_kml_raw_element(child, segments);
            }
        }
        Kml::LineString(ls) => {
            push_kml_linestring(&ls.coords, None, None, segments);
        }
        Kml::Point(pt) => {
            if validate_lat_lon(pt.coord.y, pt.coord.x) {
                loose_points.push(TrackPoint {
                    lat: pt.coord.y,
                    lon: pt.coord.x,
                    ele: pt.coord.z,
                    time_unix_ms: 0,
                });
            }
        }
        Kml::MultiGeometry(mg) => {
            for g in &mg.geometries {
                collect_kml_geometry(g, None, None, segments, loose_points);
            }
        }
        Kml::Element(raw) => {
            collect_kml_raw_element(raw, segments);
        }
        _ => {}
    }
}

fn collect_kml_geometry(
    geom: &KmlGeometry<f64>,
    ts_when: Option<i64>,
    ts_span: Option<(i64, i64)>,
    segments: &mut Vec<TrackSegment>,
    loose_points: &mut Vec<TrackPoint>,
) {
    match geom {
        KmlGeometry::Point(pt) => {
            if validate_lat_lon(pt.coord.y, pt.coord.x) {
                loose_points.push(TrackPoint {
                    lat: pt.coord.y,
                    lon: pt.coord.x,
                    ele: pt.coord.z,
                    time_unix_ms: ts_when.or(ts_span.map(|(a, _)| a)).unwrap_or(0),
                });
            }
        }
        KmlGeometry::LineString(ls) => {
            push_kml_linestring(&ls.coords, ts_when, ts_span, segments);
        }
        KmlGeometry::MultiGeometry(mg) => {
            for sub in &mg.geometries {
                collect_kml_geometry(sub, ts_when, ts_span, segments, loose_points);
            }
        }
        KmlGeometry::Element(raw) => {
            collect_kml_raw_element(raw, segments);
        }
        _ => {}
    }
}

fn push_kml_linestring(
    coords: &[kml::types::Coord<f64>],
    ts_when: Option<i64>,
    ts_span: Option<(i64, i64)>,
    segments: &mut Vec<TrackSegment>,
) {
    if coords.is_empty() {
        return;
    }
    let n = coords.len();
    let mut pts = Vec::with_capacity(n);
    for (idx, c) in coords.iter().enumerate() {
        if !validate_lat_lon(c.y, c.x) {
            continue;
        }
        let time_unix_ms = if let Some((begin, end)) = ts_span {
            if n <= 1 {
                begin
            } else {
                let frac = idx as f64 / (n - 1) as f64;
                begin + ((end - begin) as f64 * frac).round() as i64
            }
        } else {
            ts_when.unwrap_or(0)
        };
        pts.push(TrackPoint {
            lat: c.y,
            lon: c.x,
            ele: c.z,
            time_unix_ms,
        });
    }
    if !pts.is_empty() {
        let mut seg = TrackSegment { points: pts };
        seg.sort_by_time();
        segments.push(seg);
    }
}

fn extract_kml_time_metadata(children: &[KmlElement]) -> (Option<i64>, Option<(i64, i64)>) {
    let mut when: Option<i64> = None;
    let mut begin: Option<i64> = None;
    let mut end: Option<i64> = None;

    for child in children {
        let lname = strip_xml_prefix(&child.name);
        if lname.eq_ignore_ascii_case("TimeStamp") {
            for sub in &child.children {
                if strip_xml_prefix(&sub.name).eq_ignore_ascii_case("when") {
                    if let Some(txt) = sub.content.as_deref() {
                        when = parse_iso8601_unix_ms(txt.trim());
                    }
                }
            }
        } else if lname.eq_ignore_ascii_case("TimeSpan") {
            for sub in &child.children {
                let sname = strip_xml_prefix(&sub.name);
                if sname.eq_ignore_ascii_case("begin") {
                    if let Some(txt) = sub.content.as_deref() {
                        begin = parse_iso8601_unix_ms(txt.trim());
                    }
                } else if sname.eq_ignore_ascii_case("end") {
                    if let Some(txt) = sub.content.as_deref() {
                        end = parse_iso8601_unix_ms(txt.trim());
                    }
                }
            }
        }
    }

    let span = match (begin, end) {
        (Some(b), Some(e)) => Some((b, e)),
        _ => None,
    };
    (when, span)
}

fn collect_kml_raw_element(el: &KmlElement, segments: &mut Vec<TrackSegment>) {
    let lname = strip_xml_prefix(&el.name);
    if lname.eq_ignore_ascii_case("Track") {
        let mut whens: Vec<i64> = Vec::new();
        let mut coords: Vec<(f64, f64, Option<f64>)> = Vec::new();
        for child in &el.children {
            let cname = strip_xml_prefix(&child.name);
            if cname.eq_ignore_ascii_case("when") {
                if let Some(txt) = child.content.as_deref() {
                    whens.push(parse_iso8601_unix_ms(txt.trim()).unwrap_or(0));
                }
            } else if cname.eq_ignore_ascii_case("coord") {
                if let Some(txt) = child.content.as_deref() {
                    let parts: Vec<&str> = txt.split_whitespace().collect();
                    if parts.len() >= 2 {
                        if let (Ok(lon), Ok(lat)) =
                            (parts[0].parse::<f64>(), parts[1].parse::<f64>())
                        {
                            let ele = parts.get(2).and_then(|s| s.parse::<f64>().ok());
                            coords.push((lat, lon, ele));
                        }
                    }
                }
            }
        }
        if !coords.is_empty() {
            let mut pts = Vec::with_capacity(coords.len());
            for (idx, (lat, lon, ele)) in coords.into_iter().enumerate() {
                if validate_lat_lon(lat, lon) {
                    pts.push(TrackPoint {
                        lat,
                        lon,
                        ele,
                        time_unix_ms: whens.get(idx).copied().unwrap_or(0),
                    });
                }
            }
            if !pts.is_empty() {
                let mut seg = TrackSegment { points: pts };
                seg.sort_by_time();
                segments.push(seg);
            }
        }
    } else {
        for child in &el.children {
            collect_kml_raw_element(child, segments);
        }
    }
}

#[inline]
fn strip_xml_prefix(name: &str) -> &str {
    name.rsplit_once(':').map(|(_, local)| local).unwrap_or(name)
}

// ---------------------------------------------------------------------------
// FIT Parser (`fitparser` crate)
// ---------------------------------------------------------------------------

/// Parses a binary Garmin/ANT+ `.fit` buffer into a unified [`Track`].
///
/// Handles Garmin semicircle-to-degree conversion (`val * 180.0 / 2^31`) and
/// Garmin epoch (`1989-12-31T00:00:00Z`) timestamps.
pub fn parse_fit_bytes(bytes: &[u8], name_fallback: &str) -> GrsResult<Track> {
    let records = fitparser::from_bytes(bytes).or_else(|_| {
        let opts: HashSet<DecodeOption> = [
            DecodeOption::SkipHeaderCrcValidation,
            DecodeOption::SkipDataCrcValidation,
        ]
        .into_iter()
        .collect();
        from_bytes_with_options(bytes, &opts)
    });

    let records = records.map_err(|e| GrsError::MalformedMetadata {
        path: name_fallback.to_string(),
        reason: format!("FIT parse error: {e}"),
    })?;

    let mut points = Vec::new();
    for rec in records {
        if rec.kind() != MesgNum::Record {
            continue;
        }
        let mut lat: Option<f64> = None;
        let mut lon: Option<f64> = None;
        let mut ele: Option<f64> = None;
        let mut time_ms: Option<i64> = None;

        for field in rec.fields() {
            match field.name() {
                "position_lat" => {
                    lat = extract_fit_coord(field.value(), field.units());
                }
                "position_long" => {
                    lon = extract_fit_coord(field.value(), field.units());
                }
                "enhanced_altitude" => {
                    if let Some(v) = extract_fit_f64(field.value()) {
                        ele = Some(v);
                    }
                }
                "altitude" if ele.is_none() => {
                    if let Some(v) = extract_fit_f64(field.value()) {
                        ele = Some(v);
                    }
                }
                "timestamp" => {
                    time_ms = match field.value() {
                        FitValue::Timestamp(dt) => Some(dt.timestamp_millis()),
                        FitValue::UInt32(secs) => Some(garmin_timestamp_to_unix_ms(*secs)),
                        FitValue::SInt64(secs) if *secs >= 0 => {
                            Some(garmin_timestamp_to_unix_ms(*secs as u32))
                        }
                        _ => None,
                    };
                }
                _ => {}
            }
        }

        if let (Some(lat), Some(lon)) = (lat, lon) {
            if validate_lat_lon(lat, lon) {
                points.push(TrackPoint {
                    lat,
                    lon,
                    ele,
                    time_unix_ms: time_ms.unwrap_or(0),
                });
            }
        }
    }

    let mut segments = Vec::new();
    if !points.is_empty() {
        let mut seg = TrackSegment { points };
        seg.sort_by_time();
        segments.push(seg);
    }

    Ok(Track {
        name: name_fallback.to_string(),
        source_path: None,
        segments,
    })
}

fn extract_fit_coord(value: &FitValue, units: &str) -> Option<f64> {
    match *value {
        FitValue::SInt32(raw) => {
            if raw == i32::MAX {
                return None;
            }
            Some(garmin_semicircles_to_deg(raw))
        }
        FitValue::Float64(v) => {
            if units.eq_ignore_ascii_case("semicircles") {
                Some(v * (180.0 / 2_147_483_648.0))
            } else {
                Some(v)
            }
        }
        FitValue::Float32(v) => {
            let v = f64::from(v);
            if units.eq_ignore_ascii_case("semicircles") {
                Some(v * (180.0 / 2_147_483_648.0))
            } else {
                Some(v)
            }
        }
        _ => None,
    }
}

fn extract_fit_f64(value: &FitValue) -> Option<f64> {
    match *value {
        FitValue::Float64(v) if v.is_finite() => Some(v),
        FitValue::Float32(v) if v.is_finite() => Some(f64::from(v)),
        FitValue::SInt32(v) => Some(f64::from(v)),
        FitValue::UInt32(v) => Some(f64::from(v)),
        FitValue::SInt16(v) => Some(f64::from(v)),
        FitValue::UInt16(v) => Some(f64::from(v)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust NMEA 0183 Parser ($GPGGA / $GNGGA / $GPRMC / $GNRMC / $GPZDA)
// ---------------------------------------------------------------------------

/// Parses NMEA 0183 sentences (`$GPGGA`, `$GNGGA`, `$GPRMC`, `$GNRMC`, `$GPZDA`, etc.)
/// into a unified [`Track`].
///
/// Validates `*XX` XOR checksums when present and merges matching RMC (date+fix) and
/// GGA (altitude+fix) sentences at the same UTC timestamp.
pub fn parse_nmea_str(input: &str, name_fallback: &str) -> GrsResult<Track> {
    #[derive(Debug, Clone)]
    struct PartialFix {
        lat: f64,
        lon: f64,
        ele: Option<f64>,
        date: Option<NaiveDate>,
        time: NaiveTime,
        order: usize,
    }

    let mut current_date: Option<NaiveDate> = None;
    let mut fixes: Vec<PartialFix> = Vec::new();
    // Map (date_opt, time_ms_of_day) -> index in `fixes` for merging RMC + GGA at identical UTC time.
    let mut by_time_key: HashMap<(Option<NaiveDate>, u32), usize> = HashMap::new();

    for (line_idx, raw_line) in input.lines().enumerate() {
        let line = raw_line.trim();
        if !line.starts_with('$') {
            continue;
        }
        let body = match verify_nmea_checksum(line) {
            Some(b) => b,
            None => continue,
        };

        let fields: Vec<&str> = body.split(',').collect();
        if fields.is_empty() || fields[0].len() < 5 {
            continue;
        }
        let sentence_type = &fields[0][fields[0].len() - 3..];

        match sentence_type {
            "ZDA" => {
                // $GPZDA,hhmmss.ss,dd,mm,yyyy,xx,yy
                if fields.len() >= 5 {
                    if let (Ok(d), Ok(m), Ok(y)) = (
                        fields[2].parse::<u32>(),
                        fields[3].parse::<u32>(),
                        fields[4].parse::<i32>(),
                    ) {
                        if let Some(date) = NaiveDate::from_ymd_opt(y, m, d) {
                            current_date = Some(date);
                        }
                    }
                }
            }
            "RMC" => {
                // $GPRMC,hhmmss.ss,A,ddmm.mmmm,N,dddmm.mmmm,E,sog,cog,ddmmyy,...
                if fields.len() < 10 || fields[2] != "A" {
                    continue;
                }
                let Some(time) = parse_nmea_time(fields[1]) else {
                    continue;
                };
                let Some(lat) = parse_nmea_coord(fields[3], fields[4], true) else {
                    continue;
                };
                let Some(lon) = parse_nmea_coord(fields[5], fields[6], false) else {
                    continue;
                };
                if !validate_lat_lon(lat, lon) {
                    continue;
                }
                let date = parse_nmea_date(fields[9]).or(current_date);
                if let Some(d) = date {
                    current_date = Some(d);
                }

                let ms_of_day = naive_time_ms(time);
                // If an earlier GGA at the same time had no date yet, merge into it.
                if let Some(&idx) = by_time_key
                    .get(&(date, ms_of_day))
                    .or_else(|| by_time_key.get(&(None, ms_of_day)))
                {
                    let fix = &mut fixes[idx];
                    fix.lat = lat;
                    fix.lon = lon;
                    if fix.date.is_none() {
                        fix.date = date;
                    }
                    by_time_key.insert((fix.date, ms_of_day), idx);
                } else {
                    let idx = fixes.len();
                    fixes.push(PartialFix {
                        lat,
                        lon,
                        ele: None,
                        date,
                        time,
                        order: line_idx,
                    });
                    by_time_key.insert((date, ms_of_day), idx);
                }
            }
            "GGA" => {
                // $GPGGA,hhmmss.ss,ddmm.mmmm,N,dddmm.mmmm,E,fix_q,sats,hdop,alt,M,...
                if fields.len() < 10 {
                    continue;
                }
                let fix_quality: u8 = fields[6].parse().unwrap_or(0);
                if fix_quality == 0 {
                    continue;
                }
                let Some(time) = parse_nmea_time(fields[1]) else {
                    continue;
                };
                let Some(lat) = parse_nmea_coord(fields[2], fields[3], true) else {
                    continue;
                };
                let Some(lon) = parse_nmea_coord(fields[4], fields[5], false) else {
                    continue;
                };
                if !validate_lat_lon(lat, lon) {
                    continue;
                }
                let ele = fields[9].trim().parse::<f64>().ok().filter(|v| v.is_finite());

                let ms_of_day = naive_time_ms(time);
                if let Some(&idx) = by_time_key.get(&(current_date, ms_of_day)) {
                    let fix = &mut fixes[idx];
                    if ele.is_some() {
                        fix.ele = ele;
                    }
                    // Prefer GGA lat/lon if RMC didn't set it, or keep consistent coords.
                } else {
                    let idx = fixes.len();
                    fixes.push(PartialFix {
                        lat,
                        lon,
                        ele,
                        date: current_date,
                        time,
                        order: line_idx,
                    });
                    by_time_key.insert((current_date, ms_of_day), idx);
                }
            }
            _ => {}
        }
    }

    // Backfill date for any GGA entries parsed before the first RMC/ZDA line.
    if let Some(first_known_date) = fixes.iter().find_map(|f| f.date).or(current_date) {
        for fix in &mut fixes {
            if fix.date.is_none() {
                fix.date = Some(first_known_date);
            }
        }
    }

    let fallback_date = NaiveDate::from_ymd_opt(1970, 1, 1).expect("epoch date valid");
    fixes.sort_by_key(|f| f.order);

    let mut points = Vec::with_capacity(fixes.len());
    for fix in fixes {
        let date = fix.date.unwrap_or(fallback_date);
        let dt = NaiveDateTime::new(date, fix.time);
        let time_unix_ms = Utc.from_utc_datetime(&dt).timestamp_millis();
        points.push(TrackPoint {
            lat: fix.lat,
            lon: fix.lon,
            ele: fix.ele,
            time_unix_ms,
        });
    }

    let mut segments = Vec::new();
    if !points.is_empty() {
        let mut seg = TrackSegment { points };
        seg.sort_by_time();
        segments.push(seg);
    }

    Ok(Track {
        name: name_fallback.to_string(),
        source_path: None,
        segments,
    })
}

/// Verifies NMEA `$...*XX` checksum (if `*XX` is present) and returns the inner body without `$` and `*XX`.
fn verify_nmea_checksum(line: &str) -> Option<&str> {
    let without_dollar = line.strip_prefix('$')?;
    if let Some((body, hex)) = without_dollar.rsplit_once('*') {
        let expected = u8::from_str_radix(hex.trim(), 16).ok()?;
        let computed = body.bytes().fold(0u8, |acc, b| acc ^ b);
        if computed != expected {
            return None;
        }
        Some(body)
    } else {
        Some(without_dollar)
    }
}

fn parse_nmea_time(s: &str) -> Option<NaiveTime> {
    let s = s.trim();
    if s.len() < 6 {
        return None;
    }
    let hh: u32 = s.get(0..2)?.parse().ok()?;
    let mm: u32 = s.get(2..4)?.parse().ok()?;
    let ss: u32 = s.get(4..6)?.parse().ok()?;
    let millis: u32 = if let Some(frac) = s.get(7..) {
        let digits: String = frac.chars().take(3).collect();
        if digits.is_empty() {
            0
        } else {
            let mut val: u32 = digits.parse().ok()?;
            for _ in digits.len()..3 {
                val *= 10;
            }
            val
        }
    } else {
        0
    };
    NaiveTime::from_hms_milli_opt(hh, mm, ss, millis)
}

fn parse_nmea_date(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    if s.len() != 6 {
        return None;
    }
    let dd: u32 = s.get(0..2)?.parse().ok()?;
    let mm: u32 = s.get(2..4)?.parse().ok()?;
    let yy: i32 = s.get(4..6)?.parse().ok()?;
    let yyyy = if yy >= 80 { 1900 + yy } else { 2000 + yy };
    NaiveDate::from_ymd_opt(yyyy, mm, dd)
}

fn parse_nmea_coord(raw: &str, hemi: &str, is_lat: bool) -> Option<f64> {
    let raw = raw.trim();
    let hemi = hemi.trim();
    if raw.is_empty() || hemi.is_empty() {
        return None;
    }
    let deg_digits = if is_lat { 2 } else { 3 };
    if raw.len() < deg_digits + 2 {
        return None;
    }
    let deg: f64 = raw.get(0..deg_digits)?.parse().ok()?;
    let min: f64 = raw.get(deg_digits..)?.parse().ok()?;
    let mut val = deg + min / 60.0;
    match hemi {
        "N" | "E" => {}
        "S" | "W" => val = -val,
        _ => return None,
    }
    Some(val)
}

#[inline]
fn naive_time_ms(t: NaiveTime) -> u32 {
    use chrono::Timelike;
    (t.num_seconds_from_midnight() * 1000) + (t.nanosecond() / 1_000_000)
}

// ---------------------------------------------------------------------------
// Fast ISO 8601 Timestamp Parser
// ---------------------------------------------------------------------------

/// Parses an ISO 8601 / RFC 3339 timestamp string into Unix epoch milliseconds.
///
/// Includes a fast zero-allocation ASCII path for common `YYYY-MM-DDTHH:MM:SS[.sss]Z`
/// timestamps, falling back to `chrono` for arbitrary offsets or formats.
pub fn parse_iso8601_unix_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    // Fast path: "YYYY-MM-DDTHH:MM:SSZ" (20 bytes) or "YYYY-MM-DDTHH:MM:SS.sssZ"
    if b.len() >= 19
        && b[4] == b'-'
        && b[7] == b'-'
        && (b[10] == b'T' || b[10] == b' ')
        && b[13] == b':'
        && b[16] == b':'
    {
        let rest = &b[19..];
        let is_simple_utc = rest.is_empty()
            || rest == b"Z"
            || rest == b"z"
            || (rest.starts_with(b".")
                && rest
                    .strip_suffix(b"Z")
                    .or_else(|| rest.strip_suffix(b"z"))
                    .unwrap_or(rest)[1..]
                    .iter()
                    .all(|c| c.is_ascii_digit()));

        if is_simple_utc {
            let year = parse_u32_ascii(&b[0..4])? as i32;
            let month = parse_u32_ascii(&b[5..7])?;
            let day = parse_u32_ascii(&b[8..10])?;
            let hour = parse_u32_ascii(&b[11..13])?;
            let min = parse_u32_ascii(&b[14..16])?;
            let sec = parse_u32_ascii(&b[17..19])?;

            let millis = if rest.starts_with(b".") {
                let frac_end = if rest.ends_with(b"Z") || rest.ends_with(b"z") {
                    rest.len() - 1
                } else {
                    rest.len()
                };
                let frac = &rest[1..frac_end];
                if frac.is_empty() {
                    0
                } else {
                    let take = frac.len().min(3);
                    let mut v = parse_u32_ascii(&frac[..take])?;
                    for _ in take..3 {
                        v *= 10;
                    }
                    v
                }
            } else {
                0
            };

            let date = NaiveDate::from_ymd_opt(year, month, day)?;
            let time = NaiveTime::from_hms_milli_opt(hour, min, sec, millis)?;
            return Some(Utc.from_utc_datetime(&NaiveDateTime::new(date, time)).timestamp_millis());
        }
    }

    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.timestamp_millis());
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        return Some(Utc.from_utc_datetime(&ndt).timestamp_millis());
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S") {
        return Some(Utc.from_utc_datetime(&ndt).timestamp_millis());
    }
    None
}

#[inline]
fn parse_u32_ascii(bytes: &[u8]) -> Option<u32> {
    let mut val = 0u32;
    for &c in bytes {
        if !c.is_ascii_digit() {
            return None;
        }
        val = val * 10 + u32::from(c - b'0');
    }
    Some(val)
}

// ---------------------------------------------------------------------------
// Track Utilities: Outlier Filter, Segment Split, Douglas-Peucker Simplifier
// ---------------------------------------------------------------------------

/// Removes runaway GPS outlier points whose implied speed from the last valid anchor exceeds
/// `max_speed_mps` (meters/second, e.g., `350.0` m/s).
pub fn filter_outliers(track: &Track, max_speed_mps: f64) -> Track {
    if !max_speed_mps.is_finite() || max_speed_mps <= 0.0 {
        return track.clone();
    }

    let mut out_segments = Vec::with_capacity(track.segments.len());
    for seg in &track.segments {
        if seg.points.len() <= 2 {
            if !seg.points.is_empty() {
                out_segments.push(seg.clone());
            }
            continue;
        }

        let pts = &seg.points;
        // Guard against a corrupted very first point: if pt[0]->pt[1] is an impossible jump
        // while pt[1]->pt[2] is normal, drop pt[0] and start from pt[1].
        let start_idx = if pts.len() >= 3
            && implied_speed_mps(&pts[0], &pts[1]) > max_speed_mps
            && implied_speed_mps(&pts[1], &pts[2]) <= max_speed_mps
        {
            1
        } else {
            0
        };

        let mut kept = Vec::with_capacity(pts.len());
        kept.push(pts[start_idx]);
        for &pt in &pts[(start_idx + 1)..] {
            let anchor = kept.last().expect("kept is non-empty");
            if implied_speed_mps(anchor, &pt) <= max_speed_mps {
                kept.push(pt);
            }
        }

        if !kept.is_empty() {
            out_segments.push(TrackSegment { points: kept });
        }
    }

    Track {
        name: track.name.clone(),
        source_path: track.source_path.clone(),
        segments: out_segments,
    }
}

#[inline]
fn implied_speed_mps(a: &TrackPoint, b: &TrackPoint) -> f64 {
    let dt_s = ((b.time_unix_ms - a.time_unix_ms).abs() as f64) * 0.001;
    let dist_m = haversine_distance_m(a.lat, a.lon, b.lat, b.lon);
    if dt_s <= 1e-6 {
        // Simultaneous points at the same location are fine; large jumps in 0s are spikes.
        if dist_m <= 50.0 {
            0.0
        } else {
            f64::INFINITY
        }
    } else {
        dist_m / dt_s
    }
}

/// Splits track segments wherever consecutive points exceed `split_seconds` or `split_meters`.
pub fn split_segments(
    track: &Track,
    split_seconds: Option<i64>,
    split_meters: Option<f64>,
) -> Track {
    let split_ms = split_seconds.filter(|&s| s > 0).map(|s| s.saturating_mul(1000));
    let split_m = split_meters.filter(|&m| m.is_finite() && m > 0.0);

    if split_ms.is_none() && split_m.is_none() {
        return track.clone();
    }

    let mut out_segments = Vec::with_capacity(track.segments.len());
    for seg in &track.segments {
        if seg.points.is_empty() {
            continue;
        }
        let mut current = vec![seg.points[0]];
        for pair in seg.points.windows(2) {
            let a = &pair[0];
            let b = &pair[1];
            let too_long_time = split_ms.is_some_and(|lim| (b.time_unix_ms - a.time_unix_ms).abs() > lim);
            let too_far_dist = split_m.is_some_and(|lim| haversine_distance_m(a.lat, a.lon, b.lat, b.lon) > lim);
            if too_long_time || too_far_dist {
                out_segments.push(TrackSegment {
                    points: std::mem::take(&mut current),
                });
            }
            current.push(*b);
        }
        if !current.is_empty() {
            out_segments.push(TrackSegment { points: current });
        }
    }

    Track {
        name: track.name.clone(),
        source_path: track.source_path.clone(),
        segments: out_segments,
    }
}

/// Applies outlier filtering followed by segment splitting according to [`TrackCleanupOptions`].
pub fn cleanup_track(track: &Track, opts: &TrackCleanupOptions) -> Track {
    let filtered = match opts.max_speed_mps {
        Some(max_v) => filter_outliers(track, max_v),
        None => track.clone(),
    };
    split_segments(&filtered, opts.split_seconds, opts.split_meters)
}

/// Iterative (stack-safe) Douglas-Peucker polyline simplification for a slice of [`TrackPoint`]s.
///
/// `tolerance_meters` controls the maximum allowed perpendicular deviation in meters.
/// Safe for 200,000+ point tracks without risking stack overflow.
pub fn simplify_douglas_peucker(points: &[TrackPoint], tolerance_meters: f64) -> Vec<TrackPoint> {
    let n = points.len();
    if n <= 2 || !tolerance_meters.is_finite() || tolerance_meters <= 0.0 {
        return points.to_vec();
    }

    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;

    let mut stack: Vec<(usize, usize)> = Vec::with_capacity(64);
    stack.push((0, n - 1));

    while let Some((start, end)) = stack.pop() {
        if end <= start + 1 {
            continue;
        }
        let a = &points[start];
        let b = &points[end];

        let mut max_dist = -1.0_f64;
        let mut max_idx = start;

        for (i, pt) in points.iter().enumerate().take(end).skip(start + 1) {
            let d = point_to_segment_distance_m(pt.lat, pt.lon, a.lat, a.lon, b.lat, b.lon);
            if d > max_dist {
                max_dist = d;
                max_idx = i;
            }
        }

        if max_dist > tolerance_meters {
            keep[max_idx] = true;
            stack.push((start, max_idx));
            stack.push((max_idx, end));
        }
    }

    points
        .iter()
        .enumerate()
        .filter_map(|(i, &p)| keep[i].then_some(p))
        .collect()
}

/// Simplifies every segment in a [`Track`] using Douglas-Peucker simplification.
pub fn simplify_track(track: &Track, tolerance_meters: f64) -> Track {
    let segments = track
        .segments
        .par_iter()
        .map(|seg| TrackSegment {
            points: simplify_douglas_peucker(&seg.points, tolerance_meters),
        })
        .collect();

    Track {
        name: track.name.clone(),
        source_path: track.source_path.clone(),
        segments,
    }
}

/// Helper to build a minimal valid binary FIT file in memory (useful for tests & round-trip checks).
#[doc(hidden)]
pub fn encode_minimal_fit_records(points: &[TrackPoint]) -> Vec<u8> {
    fn fit_crc(data: &[u8]) -> u16 {
        const CRC_TABLE: [u16; 16] = [
            0x0000, 0xCC01, 0xD801, 0x1400, 0xF001, 0x3C00, 0x2800, 0xE401, 0xA001, 0x6C00, 0x7800,
            0xB401, 0x5000, 0x9C01, 0x8801, 0x4400,
        ];
        let mut crc: u16 = 0;
        for &byte in data {
            let tmp = CRC_TABLE[(crc & 0xF) as usize];
            crc = (crc >> 4) & 0x0FFF;
            crc = crc ^ tmp ^ CRC_TABLE[(byte & 0xF) as usize];
            let tmp = CRC_TABLE[(crc & 0xF) as usize];
            crc = (crc >> 4) & 0x0FFF;
            crc = crc ^ tmp ^ CRC_TABLE[((byte >> 4) & 0xF) as usize];
        }
        crc
    }

    let mut data_section = Vec::with_capacity(16 + points.len() * 15);
    // Definition message for local message 0 -> global MesgNum::Record (20), little-endian, 4 fields:
    // field 253: timestamp (uint32, 4 bytes, base_type 0x86)
    // field 0: position_lat (sint32, 4 bytes, base_type 0x85)
    // field 1: position_long (sint32, 4 bytes, base_type 0x85)
    // field 2: altitude (uint16, 2 bytes, base_type 0x84, scale 5, offset 500)
    data_section.push(0x40); // definition header, local msg 0
    data_section.push(0x00); // reserved
    data_section.push(0x00); // architecture: little-endian
    data_section.extend_from_slice(&20u16.to_le_bytes()); // MesgNum::Record = 20
    data_section.push(4); // 4 fields
    data_section.extend_from_slice(&[253, 4, 0x86]); // timestamp
    data_section.extend_from_slice(&[0, 4, 0x85]); // position_lat
    data_section.extend_from_slice(&[1, 4, 0x85]); // position_long
    data_section.extend_from_slice(&[2, 2, 0x84]); // altitude

    for pt in points {
        data_section.push(0x00); // data header, local msg 0
        let garmin_secs = ((pt.time_unix_ms / 1000) - GARMIN_EPOCH_UNIX_SECS).max(0) as u32;
        let lat_semi = (pt.lat * (2_147_483_648.0 / 180.0)).round() as i32;
        let lon_semi = (pt.lon * (2_147_483_648.0 / 180.0)).round() as i32;
        let alt_raw = match pt.ele {
            Some(m) => ((m + 500.0) * 5.0).round().clamp(0.0, 65534.0) as u16,
            None => 0xFFFF,
        };
        data_section.extend_from_slice(&garmin_secs.to_le_bytes());
        data_section.extend_from_slice(&lat_semi.to_le_bytes());
        data_section.extend_from_slice(&lon_semi.to_le_bytes());
        data_section.extend_from_slice(&alt_raw.to_le_bytes());
    }

    let data_size = data_section.len() as u32;
    let mut header = Vec::with_capacity(14);
    header.push(14); // header size
    header.push(0x20); // protocol version 2.0
    header.extend_from_slice(&2100u16.to_le_bytes()); // profile version
    header.extend_from_slice(&data_size.to_le_bytes());
    header.extend_from_slice(b".FIT");
    let hdr_crc = fit_crc(&header);
    header.extend_from_slice(&hdr_crc.to_le_bytes());

    let mut out = Vec::with_capacity(header.len() + data_section.len() + 2);
    out.extend_from_slice(&header);
    out.extend_from_slice(&data_section);
    let file_crc = fit_crc(&out);
    out.extend_from_slice(&file_crc.to_le_bytes());
    out
}
