//! `grs-geo`: Sub-microsecond offline geo engine for GeoRustSetter.
//!
//! Provides:
//! - Multi-format GPS track loaders (`GPX`, `KML`/`KMZ`, `FIT`, `NMEA 0183`) + outlier filter,
//!   segment splitting, and iterative Douglas-Peucker simplification ([`tracks`]).
//! - Parallel $O(\log N)$ photo-to-track synchronization with linear/3D-SLERP interpolation,
//!   camera clock/timezone adjustment, and True North heading ([`sync`]).
//! - Sub-microsecond 100% offline reverse geocoding using `kiddo 6.4` `ImmutableKdTree` over 3D
//!   ECEF unit vectors with compact `.grsgeo` binary caching ([`geocoder`]).
//! - Memory-mapped (`mmap`) SRTM `.hgt` bilinear elevation lookup with void handling and GeoNames
//!   fallback ([`elevation`]).
//! - Fast viewport clustering (50k–250k pins) and Haversine radius search ([`cluster`]).
//! - `GPX 1.1`, `KML 2.2`, and GeoSetter-compatible RFC 4180 `CSV` (`%.6f`) exporters ([`export`]).

pub mod cluster;
pub mod elevation;
pub mod export;
pub mod geocoder;
pub mod math;
pub mod sync;
pub mod tracks;

pub use cluster::{
    cluster_viewport, filter_pins_within_radius, filter_within_radius, BBox, ClusterOptions,
    GeoPin, MapCluster,
};
pub use elevation::{
    srtm_tile_name, ElevationResult, ElevationSource, SrtmElevationProvider, SRTM1_BYTES,
    SRTM1_SAMPLES, SRTM3_BYTES, SRTM3_SAMPLES, SRTM_VOID,
};
pub use export::{
    export_photos_csv, export_photos_csv_string, export_photos_gpx, export_photos_gpx_string,
    export_photos_kml, export_photos_kml_string, export_track_gpx, export_track_kml, CSV_HEADER,
};
pub use geocoder::{GeoLang, GeocodedPlace, GeocodedPlaceRef, OfflineGeocoder};
pub use math::{
    ecef_sq_dist_to_km, ecef_to_lat_lon, haversine_distance_m, initial_bearing_deg,
    lat_lon_to_ecef, linear_interp_lat_lon, normalize_lon, point_to_segment_distance_m,
    slerp_lat_lon, validate_lat_lon, EARTH_RADIUS_M,
};
pub use sync::{sync_photos_to_tracks, sync_single_photo, TrackSyncMatch, TrackSyncOptions};
pub use tracks::{
    cleanup_track, filter_outliers, garmin_semicircles_to_deg, garmin_timestamp_to_unix_ms,
    load_track, load_tracks, parse_fit_bytes, parse_gpx_bytes, parse_gpx_reader, parse_gpx_str,
    parse_gpx_with_gpx_crate, parse_iso8601_unix_ms, parse_kml_str, parse_nmea_str,
    simplify_douglas_peucker, simplify_track, split_segments, Track, TrackCleanupOptions,
    TrackFormat, TrackPoint, TrackSegment, GARMIN_EPOCH_UNIX_SECS,
};
