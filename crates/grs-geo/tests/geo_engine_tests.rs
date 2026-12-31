use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use grs_core::{CameraInfo, EditorialInfo, GeoPoint, HeadingRef, LocationInfo, PhotoFormat, PhotoRecord};
use grs_geo::tracks::encode_minimal_fit_records;
use grs_geo::*;

fn workspace_geonames_dir() -> PathBuf {
    // CARGO_MANIFEST_DIR = .../crates/grs-geo -> ../../data/geonames
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("data")
        .join("geonames")
}

// ============================================================================
// (a) Multi-format Track Parsers (GPX, KML, FIT, NMEA) & Utilities & 50k Sync
// ============================================================================

#[test]
fn test_gpx_parsing_fast_and_crate_paths() {
    let gpx_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<gpx version="1.1" creator="TestSuite" xmlns="http://www.topografix.com/GPX/1/1">
  <trk>
    <name>Alpine Ridge</name>
    <trkseg>
      <trkpt lat="46.542200" lon="7.982100">
        <ele>1650.5</ele>
        <time>2026-06-15T08:00:00Z</time>
      </trkpt>
      <trkpt lat="46.543200" lon="7.983500">
        <ele>1685.0</ele>
        <time>2026-06-15T08:01:00Z</time>
      </trkpt>
    </trkseg>
  </trk>
</gpx>"#;

    let fast = parse_gpx_str(gpx_xml, "fallback").expect("fast GPX parse");
    let via_crate =
        parse_gpx_with_gpx_crate(gpx_xml.as_bytes(), "fallback", None).expect("gpx crate parse");

    assert_eq!(fast.name, "Alpine Ridge");
    assert_eq!(via_crate.name, "Alpine Ridge");
    assert_eq!(fast.point_count(), 2);
    assert_eq!(via_crate.point_count(), 2);

    let p0 = fast.segments[0].points[0];
    let c0 = via_crate.segments[0].points[0];
    assert!((p0.lat - c0.lat).abs() < 1e-9);
    assert!((p0.lon - c0.lon).abs() < 1e-9);
    assert_eq!(p0.ele, Some(1650.5));
    assert_eq!(p0.time_unix_ms, c0.time_unix_ms);

    // Route-only GPX exercises automatic fallback from fast path to `gpx` crate.
    let rte_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<gpx version="1.1" creator="TestSuite" xmlns="http://www.topografix.com/GPX/1/1">
  <rte>
    <name>City Route</name>
    <rtept lat="55.7558" lon="37.6173"><time>2026-06-15T10:00:00Z</time></rtept>
    <rtept lat="55.7600" lon="37.6200"><time>2026-06-15T10:05:00Z</time></rtept>
  </rte>
</gpx>"#;
    let rte_track = parse_gpx_str(rte_xml, "fallback").expect("route GPX fallback");
    assert_eq!(rte_track.name, "City Route");
    assert_eq!(rte_track.point_count(), 2);
}

#[test]
fn test_kml_linestring_and_gx_track_parsing() {
    let kml_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<kml xmlns="http://www.opengis.net/kml/2.2" xmlns:gx="http://www.google.com/kml/ext/2.2">
  <Document>
    <name>Sydney Harbour Walk</name>
    <Placemark>
      <name>Harbour Track</name>
      <gx:Track>
        <when>2026-07-01T01:00:00Z</when>
        <when>2026-07-01T01:02:00Z</when>
        <gx:coord>151.2093 -33.8688 15.0</gx:coord>
        <gx:coord>151.2153 -33.8568 22.5</gx:coord>
      </gx:Track>
    </Placemark>
    <Placemark>
      <name>Bridge Line</name>
      <TimeSpan>
        <begin>2026-07-01T02:00:00Z</begin>
        <end>2026-07-01T02:04:00Z</end>
      </TimeSpan>
      <LineString>
        <coordinates>151.2100,-33.8523,60.0 151.2110,-33.8500,65.0 151.2120,-33.8480,55.0</coordinates>
      </LineString>
    </Placemark>
  </Document>
</kml>"#;

    let track = parse_kml_str(kml_xml, "fallback").expect("KML parse");
    assert_eq!(track.name, "Sydney Harbour Walk");
    assert_eq!(track.segments.len(), 2);
    assert_eq!(track.point_count(), 5);

    let gx_seg = track
        .segments
        .iter()
        .find(|s| s.points.len() == 2)
        .expect("gx:Track segment");
    assert!((gx_seg.points[0].lat - (-33.8688)).abs() < 1e-6);
    assert!((gx_seg.points[0].lon - 151.2093).abs() < 1e-6);
    assert_eq!(gx_seg.points[0].ele, Some(15.0));
    assert_eq!(
        gx_seg.points[1].time_unix_ms - gx_seg.points[0].time_unix_ms,
        120_000
    );

    let ls_seg = track
        .segments
        .iter()
        .find(|s| s.points.len() == 3)
        .expect("LineString segment");
    assert_eq!(
        ls_seg.points[1].time_unix_ms - ls_seg.points[0].time_unix_ms,
        120_000
    );
}

#[test]
fn test_fit_parsing_semicircles_and_garmin_epoch() {
    // Check unit conversion helpers directly.
    let sydney_lat_semi = (-33.8688_f64 * (2_147_483_648.0 / 180.0)).round() as i32;
    let nyc_lon_semi = (-74.0060_f64 * (2_147_483_648.0 / 180.0)).round() as i32;
    assert!((garmin_semicircles_to_deg(sydney_lat_semi) - (-33.8688)).abs() < 1e-6);
    assert!((garmin_semicircles_to_deg(nyc_lon_semi) - (-74.0060)).abs() < 1e-6);
    assert_eq!(garmin_timestamp_to_unix_ms(0), GARMIN_EPOCH_UNIX_SECS * 1000);

    // Build a valid binary FIT file and round-trip through `parse_fit_bytes` (`fitparser`).
    let t0 = parse_iso8601_unix_ms("2026-05-10T12:00:00Z").unwrap();
    let input_pts = vec![
        TrackPoint {
            lat: 40.7128,
            lon: -74.0060,
            ele: Some(12.4),
            time_unix_ms: t0,
        },
        TrackPoint {
            lat: -33.8688,
            lon: 151.2093,
            ele: Some(45.2),
            time_unix_ms: t0 + 60_000,
        },
    ];
    let fit_bytes = encode_minimal_fit_records(&input_pts);
    let parsed = parse_fit_bytes(&fit_bytes, "GarminRun").expect("FIT parse");
    assert_eq!(parsed.name, "GarminRun");
    assert_eq!(parsed.point_count(), 2);

    let p0 = parsed.segments[0].points[0];
    let p1 = parsed.segments[0].points[1];
    assert!((p0.lat - 40.7128).abs() < 1e-5);
    assert!((p0.lon - (-74.0060)).abs() < 1e-5);
    assert_eq!(p0.time_unix_ms, t0);
    assert!((p0.ele.unwrap() - 12.4).abs() < 0.3);

    assert!((p1.lat - (-33.8688)).abs() < 1e-5);
    assert!((p1.lon - 151.2093).abs() < 1e-5);
    assert_eq!(p1.time_unix_ms, t0 + 60_000);
}

#[test]
fn test_nmea_0183_parsing_checksum_and_merge() {
    fn sign_nmea(body: &str) -> String {
        let cs = body.bytes().fold(0u8, |acc, b| acc ^ b);
        format!("${body}*{cs:02X}")
    }

    // Two fixes in Southern & Western hemisphere (Buenos Aires: ~34°36.79'S, 58°22.63'W) + corrupted checksum line + void fix.
    let nmea = [
        sign_nmea("GPRMC,120000.00,A,3436.7920,S,05822.6320,W,0.5,90.0,150626,,,A"),
        sign_nmea("GPGGA,120000.00,3436.7920,S,05822.6320,W,1,09,0.9,25.4,M,15.0,M,,"),
        "$GPRMC,120005.00,A,3436.8000,S,05822.6000,W,0.5,90.0,150626,,,A*FF".to_string(), // bad checksum -> ignored
        sign_nmea("GNRMC,120010.00,V,3436.9000,S,05822.5000,W,0.0,0.0,150626,,,N"), // void status -> ignored
        sign_nmea("GNRMC,120020.00,A,3436.0000,S,05822.0000,W,1.2,45.0,150626,,,A"),
        sign_nmea("GNGGA,120020.00,3436.0000,S,05822.0000,W,1,10,0.8,31.0,M,15.0,M,,"),
    ]
    .join("\r\n");

    let track = parse_nmea_str(&nmea, "NmeaLog").expect("NMEA parse");
    assert_eq!(track.point_count(), 2);

    let p0 = track.segments[0].points[0];
    let expected_lat0 = -(34.0 + 36.7920 / 60.0);
    let expected_lon0 = -(58.0 + 22.6320 / 60.0);
    assert!((p0.lat - expected_lat0).abs() < 1e-6);
    assert!((p0.lon - expected_lon0).abs() < 1e-6);
    assert_eq!(p0.ele, Some(25.4));
    assert_eq!(p0.time_unix_ms, parse_iso8601_unix_ms("2026-06-15T12:00:00Z").unwrap());

    let p1 = track.segments[0].points[1];
    assert!((p1.lat - (-34.6)).abs() < 1e-6);
    assert!((p1.lon - (-(58.0 + 22.0 / 60.0))).abs() < 1e-6);
    assert_eq!(p1.ele, Some(31.0));
    assert_eq!(p1.time_unix_ms - p0.time_unix_ms, 20_000);
}

#[test]
fn test_track_utilities_outliers_split_and_douglas_peucker() {
    let t0 = 1_750_000_000_000_i64;
    let track = Track {
        name: "UtilityTrack".to_string(),
        source_path: None,
        segments: vec![TrackSegment {
            points: vec![
                TrackPoint { lat: 55.7500, lon: 37.6100, ele: Some(140.0), time_unix_ms: t0 },
                TrackPoint { lat: 55.7505, lon: 37.6105, ele: Some(141.0), time_unix_ms: t0 + 10_000 },
                // Runaway GPS teleport spike (+500 km in 10 seconds -> 50,000 m/s!)
                TrackPoint { lat: 60.0000, lon: 42.0000, ele: Some(999.0), time_unix_ms: t0 + 20_000 },
                TrackPoint { lat: 55.7510, lon: 37.6110, ele: Some(142.0), time_unix_ms: t0 + 30_000 },
                // 20-minute time gap -> should split when split_seconds = 600
                TrackPoint { lat: 55.7520, lon: 37.6120, ele: Some(143.0), time_unix_ms: t0 + 1_230_000 },
                TrackPoint { lat: 55.7525, lon: 37.6125, ele: Some(144.0), time_unix_ms: t0 + 1_240_000 },
            ],
        }],
    };

    let cleaned = cleanup_track(
        &track,
        &TrackCleanupOptions {
            split_seconds: Some(600),
            split_meters: None,
            max_speed_mps: Some(350.0),
        },
    );
    assert_eq!(cleaned.point_count(), 5, "outlier spike should be removed");
    assert_eq!(cleaned.segments.len(), 2, "20-minute gap should split into 2 segments");
    assert_eq!(cleaned.segments[0].points.len(), 3);
    assert_eq!(cleaned.segments[1].points.len(), 2);

    // Douglas-Peucker on a 50,000-point synthetic track (straight segments with slight jitter).
    let mut dense = Vec::with_capacity(50_000);
    for i in 0..50_000usize {
        let frac = i as f64 / 50_000.0;
        let lat = if i < 25_000 {
            55.0 + frac * 0.5
        } else {
            55.25 + (frac - 0.5) * 0.1
        };
        let lon = 37.0 + frac * 1.0 + ((i % 5) as f64) * 1e-6; // ~0.1m jitter
        dense.push(TrackPoint {
            lat,
            lon,
            ele: Some(150.0),
            time_unix_ms: t0 + (i as i64) * 1000,
        });
    }
    let start = Instant::now();
    let simplified = simplify_douglas_peucker(&dense, 10.0);
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    assert!(
        simplified.len() < 100,
        "expected drastic reduction from 50,000 pts, got {}",
        simplified.len()
    );
    assert_eq!(simplified.first().unwrap().time_unix_ms, dense.first().unwrap().time_unix_ms);
    assert_eq!(simplified.last().unwrap().time_unix_ms, dense.last().unwrap().time_unix_ms);
    eprintln!(
        "[bench] Douglas-Peucker 50,000 -> {} pts in {:.2} ms",
        simplified.len(),
        elapsed_ms
    );
}

#[test]
fn test_50k_track_sync_accuracy_hemispheres_clock_drift_and_throughput() {
    let t0 = parse_iso8601_unix_ms("2026-08-01T00:00:00Z").unwrap();

    // 50,000-point track in Southern + Western hemisphere heading due North-East (~45°),
    // with a deliberate 30-minute gap at index 25,000 and a long 120 km SLERP jump at the end.
    let mut seg1 = Vec::with_capacity(25_000);
    for i in 0..25_000usize {
        // Starts around Buenos Aires (-34.6, -58.4), moving ~0.0001°/s North and ~0.00012°/s East.
        seg1.push(TrackPoint {
            lat: -34.6 + (i as f64) * 0.0001,
            lon: -58.4 + (i as f64) * 0.00012,
            ele: Some(20.0 + (i as f64) * 0.01),
            time_unix_ms: t0 + (i as i64) * 1000,
        });
    }
    let seg2_start_t = t0 + 25_000_000 + 1_800_000; // +30 min gap
    let mut seg2 = Vec::with_capacity(25_000);
    for i in 0..25_000usize {
        seg2.push(TrackPoint {
            lat: -32.0 + (i as f64) * 0.0001,
            lon: -55.0 + (i as f64) * 0.0001,
            ele: Some(100.0),
            time_unix_ms: seg2_start_t + (i as i64) * 1000,
        });
    }

    // Long-span segment (>10 km) to test 3D unit-vector SLERP path.
    let slerp_t0 = seg2_start_t + 30_000_000;
    let seg3 = vec![
        TrackPoint {
            lat: -33.8688,
            lon: 151.2093,
            ele: Some(10.0),
            time_unix_ms: slerp_t0,
        },
        TrackPoint {
            lat: -35.2809,
            lon: 149.1300, // Canberra, ~248 km SW of Sydney
            ele: Some(580.0),
            time_unix_ms: slerp_t0 + 100_000,
        },
    ];

    let track = Track {
        name: "50kSouthWest".to_string(),
        source_path: None,
        segments: vec![
            TrackSegment { points: seg1 },
            TrackSegment { points: seg2 },
            TrackSegment { points: seg3 },
        ],
    };
    assert_eq!(track.point_count(), 50_002);

    // 1. Accuracy check: midpoint interpolation + clock drift offset (+15s) + TZ offset (UTC-3 = -10800s) + heading.
    // Desired UTC target: t0 + 10_000.5s (halfway between idx 10000 and idx 10001).
    // With camera_clock_offset = +15s and timezone_offset = -10800s (UTC-3):
    // target = photo_time + 15s - (-10800s) = photo_time + 10815s
    // => photo_time = target - 10815s
    let target_utc_ms = t0 + 10_000_500;
    let photo_time_ms = target_utc_ms - (15 + 10_800) * 1000;

    let opts = TrackSyncOptions {
        max_diff_secs: 60,
        interpolate: true,
        past_points_only: false,
        compute_heading: true,
        camera_clock_offset_secs: 15,
        timezone_offset_secs: -10_800,
    };

    let m = sync_single_photo(
        PathBuf::from("IMG_0001.JPG"),
        photo_time_ms,
        std::slice::from_ref(&track),
        &opts,
    );
    assert!(m.matched);
    assert!(m.interpolated);
    let expected_lat = -34.6 + 10_000.5 * 0.0001;
    let expected_lon = -58.4 + 10_000.5 * 0.00012;
    assert!((m.lat.unwrap() - expected_lat).abs() < 1e-7);
    assert!((m.lon.unwrap() - expected_lon).abs() < 1e-7);
    assert!((m.ele.unwrap() - (20.0 + 10_000.5 * 0.01)).abs() < 1e-5);
    let heading = m.heading_deg.expect("heading computed");
    // Moving North (+0.0001 deg lat) and East (+0.00012 deg lon at ~33.6°S -> cos(33.6°)*0.00012 ≈ 0.00010): ~45° True North!
    assert!(
        (heading - 45.0).abs() < 2.0,
        "expected ~45° NE heading, got {heading:.2}°"
    );
    assert_eq!(m.geo.as_ref().unwrap().heading_ref, Some(HeadingRef::TrueNorth));

    // 2. Max gap cutoff check: photo taken right in the middle of the 30-min gap must NOT match.
    let gap_mid_utc = t0 + 25_000_000 + 900_000;
    let gap_opts = TrackSyncOptions {
        max_diff_secs: 120,
        ..Default::default()
    };
    let gap_m = sync_single_photo(
        PathBuf::from("GAP.JPG"),
        gap_mid_utc,
        std::slice::from_ref(&track),
        &gap_opts,
    );
    assert!(!gap_m.matched, "photo inside 30-min gap should exceed max_diff_secs=120");

    // 3. Past-points-only check: photo 0.5s after pt 500 must snap strictly to pt 500 (not interpolate).
    let past_opts = TrackSyncOptions {
        max_diff_secs: 60,
        interpolate: true,
        past_points_only: true,
        compute_heading: true,
        camera_clock_offset_secs: 0,
        timezone_offset_secs: 0,
    };
    let past_m = sync_single_photo(
        PathBuf::from("PAST.JPG"),
        t0 + 500_500,
        std::slice::from_ref(&track),
        &past_opts,
    );
    assert!(past_m.matched);
    assert!(!past_m.interpolated);
    assert_eq!(past_m.time_diff_ms, Some(500));
    assert!((past_m.lat.unwrap() - (-34.6 + 500.0 * 0.0001)).abs() < 1e-9);

    // 4. Long-span SLERP check (Sydney -> Canberra midpoint).
    let slerp_opts = TrackSyncOptions {
        max_diff_secs: 120,
        ..Default::default()
    };
    let slerp_m = sync_single_photo(
        PathBuf::from("FLIGHT.JPG"),
        slerp_t0 + 50_000,
        std::slice::from_ref(&track),
        &slerp_opts,
    );
    assert!(slerp_m.matched && slerp_m.interpolated);
    let expected_slerp = slerp_lat_lon(-33.8688, 151.2093, -35.2809, 149.1300, 0.5);
    assert!((slerp_m.lat.unwrap() - expected_slerp.0).abs() < 1e-9);
    assert!((slerp_m.lon.unwrap() - expected_slerp.1).abs() < 1e-9);
    assert!((slerp_m.ele.unwrap() - 295.0).abs() < 1e-6);

    // 5. Parallel batch throughput check: 10,000 photos synced against 50,002-point track.
    let batch_photos: Vec<(PathBuf, i64)> = (0..10_000usize)
        .map(|i| {
            let ts = t0 + ((i as i64) * 2_400) + 333;
            (PathBuf::from(format!("DSC_{i:05}.ARW")), ts)
        })
        .collect();
    let batch_opts = TrackSyncOptions::default();
    let start = Instant::now();
    let results = sync_photos_to_tracks(&batch_photos, &[track], &batch_opts);
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(results.len(), 10_000);
    assert!(results.iter().all(|r| r.matched && r.interpolated));
    eprintln!(
        "[bench] Synced 10,000 photos against 50,002-point track in {:.2} ms ({:.2} us/photo)",
        elapsed_ms,
        elapsed_ms * 1000.0 / 10_000.0
    );
}

// ============================================================================
// (b) Real Offline Reverse Geocoding (data/geonames/) + Binary Cache Round-Trip
// ============================================================================

#[test]
fn test_real_offline_geocoder_cities_cache_and_speed() {
    let geo_dir = workspace_geonames_dir();
    assert!(
        geo_dir.join("cities5000.txt").is_file(),
        "expected real GeoNames data at {}",
        geo_dir.display()
    );

    let parse_start = Instant::now();
    let geocoder = OfflineGeocoder::from_geonames_dir(&geo_dir).expect("load real GeoNames");
    let parse_ms = parse_start.elapsed().as_secs_f64() * 1000.0;
    assert!(
        geocoder.len() > 50_000,
        "expected >50k cities, got {}",
        geocoder.len()
    );

    // Verify all 4 target world cities!
    let moscow = geocoder.reverse_geocode(55.7558, 37.6173).expect("Moscow");
    assert_eq!(moscow.country_code, "RU");
    assert_eq!(moscow.country_name, "Russia");
    assert!(moscow.distance_km < 10.0, "Moscow dist = {:.2} km", moscow.distance_km);

    let sydney = geocoder.reverse_geocode(-33.8688, 151.2093).expect("Sydney");
    assert_eq!(sydney.country_code, "AU");
    assert_eq!(sydney.country_name, "Australia");
    assert!(sydney.distance_km < 10.0, "Sydney dist = {:.2} km", sydney.distance_km);

    let nyc = geocoder.reverse_geocode(40.7128, -74.0060).expect("New York");
    assert_eq!(nyc.country_code, "US");
    assert_eq!(nyc.country_name, "United States");
    assert!(nyc.distance_km < 10.0, "NYC dist = {:.2} km", nyc.distance_km);

    let tokyo = geocoder.reverse_geocode(35.6762, 139.6503).expect("Tokyo");
    assert_eq!(tokyo.country_code, "JP");
    assert_eq!(tokyo.country_name, "Japan");
    assert!(tokyo.distance_km < 10.0, "Tokyo dist = {:.2} km", tokyo.distance_km);

    // Convert to grs_core::LocationInfo
    let loc = moscow.to_location_info();
    assert_eq!(loc.country_code.as_deref(), Some("RU"));
    assert!(loc.city.is_some());

    // Binary `.grsgeo` cache round-trip & cold load timing
    let tmp = tempfile::tempdir().expect("tempdir");
    let cache_path = tmp.path().join("cities5000.grsgeo");
    geocoder.save_cache(&cache_path).expect("save .grsgeo cache");

    let cache_start = Instant::now();
    let loaded = OfflineGeocoder::load_cache(&cache_path).expect("load .grsgeo cache");
    let cache_load_ms = cache_start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(loaded.len(), geocoder.len());

    // Verify exact parity after binary cache reload
    for (lat, lon, expected_cc) in [
        (55.7558, 37.6173, "RU"),
        (-33.8688, 151.2093, "AU"),
        (40.7128, -74.0060, "US"),
        (35.6762, 139.6503, "JP"),
    ] {
        let a = geocoder.reverse_geocode(lat, lon).unwrap();
        let b = loaded.reverse_geocode(lat, lon).unwrap();
        assert_eq!(a.geoname_id, b.geoname_id);
        assert_eq!(a.name, b.name);
        assert_eq!(a.admin1_name, b.admin1_name);
        assert_eq!(a.country_name, b.country_name);
        assert_eq!(a.country_code, expected_cc);
        assert_eq!(b.country_code, expected_cc);
    }

    // Measure zero-alloc single-threaded lookup, owned single-threaded lookup, and parallel batch latency over 10,000 queries
    let queries: Vec<(f64, f64)> = (0..10_000usize)
        .map(|i| {
            let lat = -60.0 + ((i * 73) % 12000) as f64 * 0.01;
            let lon = -180.0 + ((i * 137) % 36000) as f64 * 0.01;
            (lat, lon)
        })
        .collect();

    let ref_start = Instant::now();
    let mut ref_checksum = 0u64;
    for &(lat, lon) in &queries {
        if let Some(p) = loaded.reverse_geocode_ref(lat, lon) {
            ref_checksum = ref_checksum.wrapping_add(u64::from(p.geoname_id));
        }
    }
    let ref_us = ref_start.elapsed().as_secs_f64() * 1_000_000.0 / queries.len() as f64;
    assert!(ref_checksum > 0);

    let q_start = Instant::now();
    let mut checksum = 0u64;
    for &(lat, lon) in &queries {
        if let Some(p) = loaded.reverse_geocode(lat, lon) {
            checksum = checksum.wrapping_add(u64::from(p.geoname_id));
        }
    }
    let single_us = q_start.elapsed().as_secs_f64() * 1_000_000.0 / queries.len() as f64;
    assert_eq!(checksum, ref_checksum);

    let par_start = Instant::now();
    let batch_res = loaded.reverse_geocode_batch(&queries);
    let par_us = par_start.elapsed().as_secs_f64() * 1_000_000.0 / queries.len() as f64;
    assert_eq!(batch_res.len(), queries.len());
    assert!(batch_res.iter().all(Option::is_some));

    eprintln!(
        "[bench] GeoNames ({} cities): TSV parse={:.1} ms, .grsgeo load={:.1} ms, ref={:.2} us/q, owned={:.2} us/q, parallel={:.2} us/q",
        loaded.len(),
        parse_ms,
        cache_load_ms,
        ref_us,
        single_us,
        par_us
    );
}

#[test]
fn test_builtin_fallback_geocoder_and_antimeridian() {
    let fallback = OfflineGeocoder::builtin_fallback();
    assert!(fallback.len() >= 40);
    assert_eq!(fallback.reverse_geocode(55.7558, 37.6173).unwrap().country_code, "RU");
    assert_eq!(fallback.reverse_geocode(-33.8688, 151.2093).unwrap().country_code, "AU");
    assert_eq!(fallback.reverse_geocode(40.7128, -74.0060).unwrap().country_code, "US");
    assert_eq!(fallback.reverse_geocode(35.6762, 139.6503).unwrap().country_code, "JP");
    // Antimeridian query (+179.9 -> closest is Auckland/Honolulu without wrap bugs)
    let near_dateline = fallback.reverse_geocode(-36.8, 179.9).unwrap();
    assert_eq!(near_dateline.country_code, "NZ");
    // Invalid coordinates return None
    assert!(fallback.reverse_geocode(f64::NAN, 0.0).is_none());
    assert!(fallback.reverse_geocode(95.0, 0.0).is_none());
}

// ============================================================================
// (c) Synthetic SRTM `.hgt` Bilinear Elevation Interpolation & Void Handling
// ============================================================================

fn write_synthetic_srtm3_tile(
    dir: &Path,
    filename: &str,
    height_fn: impl Fn(usize, usize) -> i16,
) {
    let mut data = vec![0u8; SRTM3_BYTES];
    for row in 0..SRTM3_SAMPLES {
        for col in 0..SRTM3_SAMPLES {
            let val = height_fn(row, col);
            let be = val.to_be_bytes();
            let off = (row * SRTM3_SAMPLES + col) * 2;
            data[off] = be[0];
            data[off + 1] = be[1];
        }
    }
    fs::write(dir.join(filename), &data).expect("write synthetic .hgt");
}

#[test]
fn test_srtm_hgt_bilinear_interpolation_voids_and_fallback() {
    assert_eq!(srtm_tile_name(55.7558, 37.6173), "N55E037.hgt");
    assert_eq!(srtm_tile_name(-33.8688, 151.2093), "S34E151.hgt");
    assert_eq!(srtm_tile_name(40.7128, -74.0060), "N40W075.hgt");

    let tmp = tempfile::tempdir().expect("tempdir");

    // Create a synthetic SRTM3 tile for N45E007 (45..46N, 7..8E):
    // Linear ramp: elevation = 1000 + row + 2*col, except:
    // - Cell around (row=600, col=600) has 1 corner void (-32768) at (600, 600)
    // - Cell around (row=300..=301, col=300..=301) is ALL void (-32768)
    write_synthetic_srtm3_tile(tmp.path(), "N45E007.hgt", |r, c| {
        if ((r == 300 || r == 301) && (c == 300 || c == 301)) || (r == 600 && c == 600) {
            SRTM_VOID
        } else {
            (1000 + r as i32 + 2 * c as i32) as i16
        }
    });

    let provider = SrtmElevationProvider::new(tmp.path());

    // 1. Exact grid post check: row=0, col=0 corresponds to lat=46.0, lon=7.0 -> value = 1000
    //    row=1200, col=0 corresponds to lat=45.0, lon=7.0 -> value = 2200
    //    row=600.5, col=400.25 => lat = 45.0 + (1 - 600.5/1200), lon = 7.0 + 400.25/1200
    let lat = 45.0 + (1.0 - 600.5 / 1200.0);
    let lon = 7.0 + 400.25 / 1200.0;
    let res = provider.elevation_srtm(lat, lon).expect("valid bilinear lookup");
    assert_eq!(res.source, ElevationSource::Srtm3);
    let expected = 1000.0 + 600.5 + 2.0 * 400.25;
    assert!(
        (res.elevation_m - expected).abs() < 1e-4,
        "expected {expected}, got {}",
        res.elevation_m
    );

    // 2. Partial void handling: midpoint of cell (600..601, 600..601) where (600,600) is -32768 void.
    // Remaining 3 corners have equal weight (0.25 each -> renormalized to 1/3 each):
    // (600, 601) = 1000 + 600 + 1202 = 2802
    // (601, 600) = 1000 + 601 + 1200 = 2801
    // (601, 601) = 1000 + 601 + 1202 = 2803
    // Average = 2802.0
    let partial_lat = 45.0 + (1.0 - 600.5 / 1200.0);
    let partial_lon = 7.0 + 600.5 / 1200.0;
    let partial_ele = provider
        .elevation_m(partial_lat, partial_lon)
        .expect("partial void renormalized");
    assert!(
        (partial_ele - 2802.0).abs() < 1e-3,
        "expected 2802.0, got {partial_ele}"
    );

    // 3. Full 4-corner void returns None from SRTM and falls back gracefully to GeoNames!
    let void_lat = 45.0 + (1.0 - 300.5 / 1200.0);
    let void_lon = 7.0 + 300.5 / 1200.0;
    assert!(provider.elevation_m(void_lat, void_lon).is_none());

    let fallback_geo = OfflineGeocoder::builtin_fallback();
    let fb_res = provider
        .elevation_with_fallback(void_lat, void_lon, Some(&fallback_geo))
        .expect("fallback on full void");
    assert_eq!(fb_res.source, ElevationSource::GeoNamesFallback);

    // 4. Missing tile (Moscow N55E037.hgt absent) falls back gracefully to GeoNames (144 m in builtin).
    let moscow_fb = provider
        .elevation_with_fallback(55.7558, 37.6173, Some(&fallback_geo))
        .expect("missing tile GeoNames fallback");
    assert_eq!(moscow_fb.source, ElevationSource::GeoNamesFallback);
    assert_eq!(moscow_fb.elevation_m, 144.0);

    // 5. Measure cached mmap lookup speed over 50,000 queries
    let start = Instant::now();
    let mut acc = 0.0_f64;
    for i in 0..50_000usize {
        let qlat = 45.01 + ((i * 31) % 980) as f64 * 0.001;
        let qlon = 7.01 + ((i * 59) % 980) as f64 * 0.001;
        if let Some(e) = provider.elevation_m(qlat, qlon) {
            acc += e;
        }
    }
    let us_per_query = start.elapsed().as_secs_f64() * 1_000_000.0 / 50_000.0;
    assert!(acc > 0.0);
    eprintln!("[bench] SRTM mmap bilinear lookup: {:.3} us/query", us_per_query);
}

// ============================================================================
// (d) Viewport Clustering on 50,000 Points + Haversine Radius Search
// ============================================================================

#[test]
fn test_viewport_clustering_50k_points_and_radius_search() {
    // Generate 50,000 deterministic pins clustered around 10 global hubs + spread across Europe.
    let hubs = [
        (55.7558, 37.6173),
        (51.5074, -0.1278),
        (48.8566, 2.3522),
        (40.7128, -74.0060),
        (35.6762, 139.6503),
        (-33.8688, 151.2093),
        (37.7749, -122.4194),
        (41.9028, 12.4964),
        (52.5200, 13.4050),
        (1.3521, 103.8198),
    ];

    let mut pins = Vec::with_capacity(50_000);
    for i in 0..50_000usize {
        let (hlat, hlon) = hubs[i % hubs.len()];
        let jlat = (((i * 2654435761) % 2000) as f64 - 1000.0) * 0.0005;
        let jlon = (((i * 2246822519) % 2000) as f64 - 1000.0) * 0.0005;
        pins.push(GeoPin {
            id: i as u64,
            lat: (hlat + jlat).clamp(-85.0, 85.0),
            lon: normalize_lon(hlon + jlon),
        });
    }

    let world = BBox::world();
    let opts = ClusterOptions {
        zoom: 3.0,
        radius_px: 48.0,
        max_cluster_zoom: 16.0,
        max_member_ids: 32,
    };

    let start = Instant::now();
    let clusters = cluster_viewport(&pins, &world, &opts);
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

    let total_represented: usize = clusters.iter().map(|c| c.count).sum();
    assert_eq!(
        total_represented, 50_000,
        "clusters must conserve all 50,000 pins"
    );
    assert!(
        clusters.len() <= 25,
        "expected tight hub clustering at zoom 3, got {} clusters",
        clusters.len()
    );
    assert!(clusters.iter().all(|c| c.member_ids.len() <= 32));
    eprintln!(
        "[bench] Clustered 50,000 pins -> {} clusters at z=3 in {:.2} ms",
        clusters.len(),
        elapsed_ms
    );

    // High zoom (>= max_cluster_zoom) inside Moscow viewport emits individual pins
    let moscow_box = BBox::new(55.70, 37.55, 55.81, 37.68);
    let hi_opts = ClusterOptions {
        zoom: 17.0,
        ..opts
    };
    let hi_pins = cluster_viewport(&pins, &moscow_box, &hi_opts);
    assert!(!hi_pins.is_empty());
    assert!(hi_pins.iter().all(|c| !c.is_cluster && c.count == 1));

    // Haversine nearby radius search around Moscow hub (5 km)
    let nearby = filter_pins_within_radius(&pins, 55.7558, 37.6173, 5_000.0);
    assert!(!nearby.is_empty());
    assert!(nearby.windows(2).all(|w| w[0].1 <= w[1].1), "must be sorted ascending");
    assert!(nearby.iter().all(|&(_, d)| d <= 5_000.0));
}

// ============================================================================
// (e) GPX 1.1, KML 2.2, and RFC 4180 CSV Export Validity
// ============================================================================

fn sample_photos() -> Vec<PhotoRecord> {
    vec![
        PhotoRecord {
            path: PathBuf::from(r"C:\Photos\Путешествие\IMG_0001.JPG"),
            file_name: "IMG_0001.JPG".to_string(),
            file_size: 8_400_000,
            mtime_ns: 1_750_000_000_000_000_000,
            ctime_ns: None,
            metadata_loaded: true,
            format: PhotoFormat::Jpeg,
            has_sidecar_xmp: false,
            sidecar_path: None,
            taken_at: Some("2026-06-15T09:30:00Z".to_string()),
            taken_at_unix_ms: parse_iso8601_unix_ms("2026-06-15T09:30:00Z"),
            tz_offset: Some("+03:00".to_string()),
            geo: Some(GeoPoint {
                lat: 55.755812,
                lon: 37.617345,
                altitude_m: Some(152.35),
                heading_deg: Some(135.5),
                heading_ref: Some(HeadingRef::TrueNorth),
                dest_lat: None,
                dest_lon: None,
                gps_timestamp_utc: Some("2026-06-15T09:30:00Z".to_string()),
            }),
            location: LocationInfo {
                sublocation: Some("Red Square & Kremlin".to_string()),
                city: Some("Moscow".to_string()),
                state: Some("Moscow".to_string()),
                country: Some("Russia".to_string()),
                country_code: Some("RU".to_string()),
            },
            camera: CameraInfo::default(),
            editorial: EditorialInfo {
                title: Some("Morning \"Light\", Square".to_string()),
                caption: Some("Sun over <St. Basil's>, Moscow".to_string()),
                keywords: vec!["architecture".to_string(), "travel".to_string()],
                rating: Some(5),
                foreign_keys: vec![],
            },
            parse_warning: None,
        },
        PhotoRecord {
            path: PathBuf::from(r"C:\Photos\Sydney\DSC_0002.ARW"),
            file_name: "DSC_0002.ARW".to_string(),
            file_size: 42_000_000,
            mtime_ns: 1_750_000_100_000_000_000,
            ctime_ns: None,
            metadata_loaded: true,
            format: PhotoFormat::Arw,
            has_sidecar_xmp: true,
            sidecar_path: Some(PathBuf::from(r"C:\Photos\Sydney\DSC_0002.xmp")),
            taken_at: Some("2026-06-15T10:00:00Z".to_string()),
            taken_at_unix_ms: parse_iso8601_unix_ms("2026-06-15T10:00:00Z"),
            tz_offset: Some("+10:00".to_string()),
            geo: Some(GeoPoint {
                lat: -33.868820,
                lon: 151.209290,
                altitude_m: Some(19.0),
                heading_deg: Some(270.0),
                heading_ref: Some(HeadingRef::TrueNorth),
                dest_lat: None,
                dest_lon: None,
                gps_timestamp_utc: Some("2026-06-15T10:00:00Z".to_string()),
            }),
            location: LocationInfo {
                sublocation: Some("Circular Quay".to_string()),
                city: Some("Sydney".to_string()),
                state: Some("New South Wales".to_string()),
                country: Some("Australia".to_string()),
                country_code: Some("AU".to_string()),
            },
            camera: CameraInfo::default(),
            editorial: EditorialInfo::default(),
            parse_warning: None,
        },
        PhotoRecord {
            path: PathBuf::from(r"C:\Photos\Untagged.JPG"),
            file_name: "Untagged.JPG".to_string(),
            file_size: 2_000_000,
            mtime_ns: 1_750_000_200_000_000_000,
            ctime_ns: None,
            metadata_loaded: true,
            format: PhotoFormat::Jpeg,
            has_sidecar_xmp: false,
            sidecar_path: None,
            taken_at: None,
            taken_at_unix_ms: None,
            tz_offset: None,
            geo: None,
            location: LocationInfo::default(),
            camera: CameraInfo::default(),
            editorial: EditorialInfo::default(),
            parse_warning: None,
        },
    ]
}

#[test]
fn test_gpx_kml_csv_exports_validity_and_roundtrip() {
    let photos = sample_photos();

    // 1. GPX 1.1 export -> validate by parsing back with `gpx::read` AND `parse_gpx_str`!
    let gpx_str = export_photos_gpx_string(&photos, Some("World Trip")).expect("GPX export");
    assert!(gpx_str.contains(r#"version="1.1""#));
    assert!(gpx_str.contains("Red Square &amp; Kremlin"));
    assert!(gpx_str.contains(r#"lat="-33.868820" lon="151.209290""#));
    let parsed_gpx = gpx::read(gpx_str.as_bytes()).expect("valid GPX 1.1 readable by `gpx` crate");
    assert_eq!(parsed_gpx.waypoints.len(), 2);
    assert_eq!(parsed_gpx.tracks.len(), 1);
    assert_eq!(parsed_gpx.tracks[0].segments[0].points.len(), 2);

    // 2. KML 2.2 export -> validate by parsing back with `kml` crate!
    let kml_str = export_photos_kml_string(&photos, "Photo Map").expect("KML export");
    assert!(kml_str.contains("http://www.opengis.net/kml/2.2"));
    assert!(kml_str.contains("<coordinates>151.209290,-33.868820,19.00</coordinates>"));
    let parsed_kml = parse_kml_str(&kml_str, "roundtrip").expect("valid KML 2.2 readable by `kml` crate");
    assert_eq!(parsed_kml.point_count(), 2);

    // 3. CSV export -> verify RFC 4180 quoting, %.6f coordinates, CRLF endings, header parity
    let csv_str = export_photos_csv_string(&photos).expect("CSV export");
    let lines: Vec<&str> = csv_str.split("\r\n").filter(|l| !l.is_empty()).collect();
    assert_eq!(lines.len(), 4, "header + 3 photo rows");
    assert_eq!(lines[0], CSV_HEADER);
    assert!(lines[1].contains("55.755812,37.617345,152.35,135.50"));
    // Embedded quotes + comma in title MUST be RFC 4180 escaped: `"Morning ""Light"", Square"`
    assert!(lines[1].contains(r#""Morning ""Light"", Square""#));
    assert!(lines[2].contains("-33.868820,151.209290,19.00,270.00"));
    // Untagged row has 16 columns: SourceFile, Untagged.JPG, followed by 14 blank columns (14 commas).
    assert!(lines[3].ends_with("Untagged.JPG,,,,,,,,,,,,,,"));
    assert_eq!(lines[3].split(',').count(), 16);
}

#[test]
fn test_load_tracks_from_files_unicode_and_track_exports() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let sub = tmp.path().join("Треки 2026");
    fs::create_dir_all(&sub).expect("mkdir unicode");

    let t0 = parse_iso8601_unix_ms("2026-09-01T08:00:00Z").unwrap();
    let sample_track = Track {
        name: "Mountain Loop".to_string(),
        source_path: None,
        segments: vec![TrackSegment {
            points: vec![
                TrackPoint {
                    lat: 45.8326,
                    lon: 6.8652,
                    ele: Some(3842.0),
                    time_unix_ms: t0,
                },
                TrackPoint {
                    lat: 45.8400,
                    lon: 6.8700,
                    ele: Some(3900.0),
                    time_unix_ms: t0 + 300_000,
                },
            ],
        }],
    };

    let gpx_path = sub.join("маршрут.gpx");
    let mut gpx_buf = Vec::new();
    let gpx_pts = export_track_gpx(&sample_track, &mut gpx_buf).expect("export track GPX");
    assert_eq!(gpx_pts, 2);
    fs::write(&gpx_path, &gpx_buf).expect("write gpx");

    let kml_path = sub.join("маршрут.kml");
    let mut kml_buf = Vec::new();
    let kml_pts = export_track_kml(&sample_track, &mut kml_buf).expect("export track KML");
    assert_eq!(kml_pts, 2);
    fs::write(&kml_path, &kml_buf).expect("write kml");

    let fit_path = sub.join("активность.fit");
    let fit_bytes = encode_minimal_fit_records(&sample_track.segments[0].points);
    fs::write(&fit_path, &fit_bytes).expect("write fit");

    let nmea_path = sub.join("лог.nmea");
    let nmea_body = "GPRMC,080000.00,A,4549.9560,N,00651.9120,E,0.5,30.0,010926,,,A";
    let cs = nmea_body.bytes().fold(0u8, |a, b| a ^ b);
    fs::write(&nmea_path, format!("${nmea_body}*{cs:02X}\r\n")).expect("write nmea");

    let loaded = load_tracks(&[gpx_path, kml_path, fit_path, nmea_path]).expect("load all tracks");
    assert_eq!(loaded.len(), 4);
    assert_eq!(loaded[0].point_count(), 2);
    assert_eq!(loaded[1].point_count(), 2);
    assert_eq!(loaded[2].point_count(), 2);
    assert_eq!(loaded[3].point_count(), 1);
    assert!(loaded[0].bounds().is_some());
    assert!(loaded[0].time_bounds().is_some());

    // Exercise serde_json serialization round-trip of public types.
    let json = serde_json::to_string(&loaded[0]).expect("serialize Track");
    let roundtrip: Track = serde_json::from_str(&json).expect("deserialize Track");
    assert_eq!(roundtrip.point_count(), 2);
}

#[test]
fn test_srtm1_3601_tile_and_batch_elevation() {
    let tmp = tempfile::tempdir().expect("tempdir");
    // Build a synthetic SRTM1 tile (3601x3601 = 25.9 MB) with constant 512 m elevation.
    let mut data = vec![0u8; SRTM1_BYTES];
    let hi = (512i16).to_be_bytes()[0];
    let lo = (512i16).to_be_bytes()[1];
    for chunk in data.as_chunks_mut::<2>().0 {
        chunk[0] = hi;
        chunk[1] = lo;
    }
    fs::write(tmp.path().join("S34E151.hgt"), &data).expect("write SRTM1");

    let provider = SrtmElevationProvider::new(tmp.path());
    let fallback = OfflineGeocoder::builtin_fallback();
    let batch = provider.elevation_batch(
        &[(-33.8688, 151.2093), (55.7558, 37.6173)],
        Some(&fallback),
    );
    assert_eq!(batch.len(), 2);
    let sydney = batch[0].expect("SRTM1 hit");
    assert_eq!(sydney.source, ElevationSource::Srtm1);
    assert!((sydney.elevation_m - 512.0).abs() < 1e-6);

    let moscow = batch[1].expect("GeoNames fallback");
    assert_eq!(moscow.source, ElevationSource::GeoNamesFallback);
    assert_eq!(moscow.elevation_m, 144.0);
}

#[test]
fn test_geocoder_load_or_build_cache_and_nearest_n() {
    let geo_dir = workspace_geonames_dir();
    let tmp = tempfile::tempdir().expect("tempdir");
    let cache_path = tmp.path().join("sub").join("geonames.grsgeo");

    // First call builds cache from TSV and writes `.grsgeo`.
    let g1 = OfflineGeocoder::load_or_build_cache(&geo_dir, &cache_path).expect("build cache");
    assert!(cache_path.is_file());

    // Second call hits `.grsgeo` directly.
    let g2 = OfflineGeocoder::load_or_build_cache(&geo_dir, &cache_path).expect("load cache");
    assert_eq!(g1.len(), g2.len());

    let top5 = g2.reverse_geocode_nearest_n(40.7128, -74.0060, 5);
    assert_eq!(top5.len(), 5);
    assert!(top5.windows(2).all(|w| w[0].distance_km <= w[1].distance_km));
    assert!(top5.iter().all(|p| p.country_code == "US"));
}

#[test]
fn test_antimeridian_bbox_and_slerp() {
    let pacific = BBox::new(-45.0, 170.0, 25.0, -150.0);
    assert!(pacific.contains(-36.8485, 174.7633)); // Auckland
    assert!(pacific.contains(21.3069, -157.8583)); // Honolulu
    assert!(!pacific.contains(55.7558, 37.6173)); // Moscow

    let pins = vec![
        GeoPin { id: 1, lat: -36.8485, lon: 174.7633 },
        GeoPin { id: 2, lat: 21.3069, lon: -157.8583 },
        GeoPin { id: 3, lat: 55.7558, lon: 37.6173 },
    ];
    let clustered = cluster_viewport(&pins, &pacific, &ClusterOptions::default());
    let total: usize = clustered.iter().map(|c| c.count).sum();
    assert_eq!(total, 2);

    // SLERP across antimeridian: (0, 179) -> (0, -179) midpoint MUST be near (0, +-180), NOT (0, 0)!
    let (mid_lat, mid_lon) = slerp_lat_lon(0.0, 179.0, 0.0, -179.0, 0.5);
    assert!(mid_lat.abs() < 1e-6);
    assert!(mid_lon.abs() > 179.9, "expected +-180 antimeridian, got {mid_lon}");

    let (lin_lat, lin_lon) = linear_interp_lat_lon(0.0, 179.0, 0.0, -179.0, 0.5);
    assert!(lin_lat.abs() < 1e-6);
    assert!(lin_lon.abs() > 179.9, "expected +-180 antimeridian, got {lin_lon}");
}

#[test]
fn test_antimeridian_cluster_centroid_circular_mean() {
    // Two pins straddling the ±180° International Date Line (+179.9° and -179.9°) at the equator.
    // Arithmetic mean would yield 0° (Prime Meridian — wrong!); circular mean MUST yield near ±180°.
    let pins = vec![
        GeoPin { id: 101, lat: -16.5, lon: 179.9 },
        GeoPin { id: 102, lat: -16.5, lon: -179.9 },
        GeoPin { id: 103, lat: -16.5, lon: 179.95 },
        GeoPin { id: 104, lat: -16.5, lon: -179.95 },
    ];
    let bbox = BBox::new(-20.0, 175.0, -10.0, -175.0);
    let opts = ClusterOptions {
        zoom: 4.0,
        radius_px: 48.0,
        max_cluster_zoom: 16.0,
        max_member_ids: 64,
    };

    let clusters = cluster_viewport(&pins, &bbox, &opts);
    assert_eq!(
        clusters.len(),
        1,
        "pins straddling ±180° within radius_px should merge into 1 cluster, got {clusters:?}"
    );
    let c = &clusters[0];
    assert_eq!(c.count, 4);
    assert!(c.is_cluster);
    assert!((c.lat - (-16.5)).abs() < 1e-6);
    assert!(
        c.lon.abs() > 179.9,
        "antimeridian cluster centroid lon must be near ±180°, NOT 0°; got {}",
        c.lon
    );
    assert_eq!(c.member_ids.len(), 4);
}

#[test]
fn test_russian_geocoding_sharm_and_major_cities() {
    let geo_dir = workspace_geonames_dir();
    assert!(
        geo_dir.join("geonames_ru.tsv").is_file(),
        "expected geonames_ru.tsv at {}",
        geo_dir.display()
    );

    let g = OfflineGeocoder::from_geonames_dir(&geo_dir).expect("load GeoNames with ru");

    let sharm = g.reverse_geocode(27.9158, 34.3299).expect("Sharm el-Sheikh");
    assert_eq!(sharm.geoname_id, 349340);
    assert_eq!(sharm.country_code, "EG");
    assert_eq!(sharm.localized_name(GeoLang::Ru), "Шарм-эль-Шейх");
    assert_eq!(sharm.localized_country(GeoLang::Ru), "Египет");
    let sharm_admin_ru = sharm
        .localized_admin1(GeoLang::Ru)
        .expect("Sharm admin1 ru");
    assert!(
        sharm_admin_ru.contains("Синай"),
        "expected Sinai in Russian admin1, got {sharm_admin_ru}"
    );
    let loc_ru = sharm.to_location_info_for_lang(GeoLang::Ru);
    assert_eq!(loc_ru.city.as_deref(), Some("Шарм-эль-Шейх"));
    assert_eq!(loc_ru.country.as_deref(), Some("Египет"));
    assert_eq!(loc_ru.country_code.as_deref(), Some("EG"));
    let loc_en = sharm.to_location_info_for_lang(GeoLang::En);
    assert_eq!(loc_en.city.as_deref(), Some("Sharm el-Sheikh"));
    assert_eq!(loc_en.country.as_deref(), Some("Egypt"));

    for (lat, lon, expected_ru, expected_country_ru, cc) in [
        (55.7522, 37.6156, "Москва", "Россия", "RU"),
        (59.9386, 30.3141, "Санкт-Петербург", "Россия", "RU"),
        (51.5085, -0.1257, "Лондон", "Великобритания", "GB"),
        (29.55805, 34.94821, "Эйлат", "Израиль", "IL"),
    ] {
        let p = g.reverse_geocode(lat, lon).expect(expected_ru);
        assert_eq!(p.country_code, cc);
        assert_eq!(
            p.localized_name(GeoLang::Ru),
            expected_ru,
            "mismatch for {expected_ru}: got {:?}",
            p.name_ru
        );
        assert_eq!(
            p.localized_country(GeoLang::Ru),
            expected_country_ru,
            "country mismatch for {expected_ru}: got {:?}",
            p.country_name_ru
        );
    }
}

#[test]
fn test_places_in_bbox_sinai_and_antimeridian() {
    let geo_dir = workspace_geonames_dir();
    let g = OfflineGeocoder::from_geonames_dir(&geo_dir).expect("load GeoNames with ru");

    let start = Instant::now();
    let sinai = g.places_in_bbox(27.0, 29.8, 33.0, 35.5, 5_000, 32);
    let elapsed_us = start.elapsed().as_secs_f64() * 1_000_000.0;
    assert!(!sinai.is_empty());
    assert!(
        sinai
            .iter()
            .any(|p| p.geoname_id == 349340 && p.localized_name(GeoLang::Ru) == "Шарм-эль-Шейх"),
        "expected Sharm El Sheikh in Sinai bbox, got {:?}",
        sinai
            .iter()
            .map(|p| (p.geoname_id, p.localized_name(GeoLang::Ru)))
            .collect::<Vec<_>>()
    );
    assert!(
        sinai.windows(2).all(|w| w[0].population >= w[1].population),
        "places_in_bbox must be sorted by population DESC"
    );
    assert_eq!(g.places_in_bbox(27.0, 29.8, 33.0, 35.5, 5_000, 2).len(), 2);
    assert!(g.places_in_bbox(27.0, 29.8, 33.0, 35.5, 50_000_000, 10).is_empty());
    eprintln!("[bench] places_in_bbox Sinai ({} hits): {:.1} us", sinai.len(), elapsed_us);

    // Antimeridian wrap bbox spanning Pacific (170°E .. -150°W)
    let pacific = g.places_in_bbox(-45.0, 25.0, 170.0, -150.0, 100_000, 20);
    assert!(!pacific.is_empty());
    assert!(pacific.iter().all(|p| p.lon >= 170.0 || p.lon <= -150.0));
}

#[test]
fn test_grsgeo03_cache_roundtrip_and_ru_parity() {
    let geo_dir = workspace_geonames_dir();
    let tmp = tempfile::tempdir().expect("tempdir");
    let cache_path = tmp.path().join("ru_test.grsgeo");

    let built = OfflineGeocoder::from_geonames_dir(&geo_dir).expect("from_geonames_dir");
    built.save_cache(&cache_path).expect("save GRSGEO03");

    let raw = fs::read(&cache_path).expect("read cache bytes");
    assert_eq!(&raw[..8], b"GRSGEO03", "expected GRSGEO03 magic header");

    let loaded = OfflineGeocoder::load_cache(&cache_path).expect("load GRSGEO03");
    assert_eq!(loaded.len(), built.len());

    let a = built.reverse_geocode(27.9158, 34.3299).unwrap();
    let b = loaded.reverse_geocode(27.9158, 34.3299).unwrap();
    assert_eq!(a.geoname_id, b.geoname_id);
    assert_eq!(a.name_ru, b.name_ru);
    assert_eq!(a.admin1_name_ru, b.admin1_name_ru);
    assert_eq!(a.country_name_ru, b.country_name_ru);

    let box_a: Vec<u32> = built
        .places_in_bbox(27.0, 29.8, 33.0, 35.5, 5_000, 16)
        .into_iter()
        .map(|p| p.geoname_id)
        .collect();
    let box_b: Vec<u32> = loaded
        .places_in_bbox(27.0, 29.8, 33.0, 35.5, 5_000, 16)
        .into_iter()
        .map(|p| p.geoname_id)
        .collect();
    assert_eq!(box_a, box_b);
}

#[test]
fn test_builtin_fallback_russian_and_sharm() {
    let fallback = OfflineGeocoder::builtin_fallback();
    let sharm = fallback.reverse_geocode(27.9158, 34.3299).expect("Sharm");
    assert_eq!(sharm.geoname_id, 349340);
    assert_eq!(sharm.localized_name(GeoLang::Ru), "Шарм-эль-Шейх");
    assert_eq!(sharm.localized_country(GeoLang::Ru), "Египет");
    assert_eq!(sharm.localized_admin1(GeoLang::Ru), Some("Южный Синай"));

    let moscow = fallback.reverse_geocode(55.7522, 37.6156).expect("Moscow");
    assert_eq!(moscow.localized_name(GeoLang::Ru), "Москва");
    assert_eq!(moscow.localized_country(GeoLang::Ru), "Россия");

    let sinai = fallback.places_in_bbox(27.0, 29.0, 33.5, 35.0, 10_000, 10);
    assert!(sinai.iter().any(|p| p.geoname_id == 349340));
}
