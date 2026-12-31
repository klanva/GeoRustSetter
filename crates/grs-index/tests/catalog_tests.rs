use std::path::{Path, PathBuf};
use std::time::Instant;

use grs_core::{
    CameraInfo, EditorialInfo, FieldPatch, GeoPoint, HeadingRef, LocationInfo, MetadataPatch,
    PhotoFormat, PhotoRecord,
};
use grs_index::{
    haversine_meters, CatalogDb, CatalogFilter, FileStat, GpsFilter, IndexError,
    NewFavoriteLocation, SortField, UndoEntry,
};
use tempfile::TempDir;

fn make_photo(
    path: impl Into<PathBuf>,
    format: PhotoFormat,
    size: u64,
    mtime_ns: i64,
    geo: Option<(f64, f64)>,
) -> PhotoRecord {
    let path = path.into();
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown.jpg")
        .to_owned();
    PhotoRecord {
        path,
        file_name,
        file_size: size,
        mtime_ns,
        ctime_ns: None,
        metadata_loaded: true,
        format,
        has_sidecar_xmp: format.is_raw(),
        sidecar_path: None,
        taken_at: Some("2026:07:15 18:30:00".to_owned()),
        taken_at_unix_ms: Some(1_784_140_200_000),
        tz_offset: Some("+03:00".to_owned()),
        geo: geo.map(|(lat, lon)| GeoPoint {
            lat,
            lon,
            altitude_m: Some(156.5),
            heading_deg: Some(125.0),
            heading_ref: Some(HeadingRef::TrueNorth),
            dest_lat: None,
            dest_lon: None,
            gps_timestamp_utc: Some("2026-07-15T15:30:00Z".to_owned()),
        }),
        location: LocationInfo::default(),
        camera: CameraInfo {
            make: Some("Canon".to_owned()),
            model: Some("EOS R5".to_owned()),
            orientation: 1,
            ..Default::default()
        },
        editorial: EditorialInfo::default(),
        parse_warning: None,
    }
}

#[test]
fn catalog_db_is_send_and_sync_and_enables_wal_and_rtree() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<CatalogDb>();

    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("catalog.sqlite");
    let db = CatalogDb::open(&db_path).unwrap();

    // Verify persistent WAL pragmas and R-Tree virtual table directly via rusqlite.
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let journal_mode: String = conn
        .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
        .unwrap();
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");

    let rtree_exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'photos_rtree'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rtree_exists, 1);

    // Ensure basic upsert + spatial query works on this WAL + R-Tree database.
    let rec = make_photo(
        r"C:\Photos\test.jpg",
        PhotoFormat::Jpeg,
        1_024,
        100,
        Some((55.7558, 37.6173)),
    );
    assert_eq!(db.upsert_photos(&[rec]).unwrap(), 1);
    let found = db
        .query(&CatalogFilter {
            bbox: Some((55.0, 37.0, 56.0, 38.0)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(found.len(), 1);
}

#[test]
fn batch_upsert_10k_and_warm_delta_reopen_under_50ms() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("bench_10k.sqlite");
    let root = PathBuf::from(r"C:\Photos\Архив_2026");

    let mut records = Vec::with_capacity(10_000);
    let mut disk_stats = Vec::with_capacity(10_000);

    for i in 0..10_000usize {
        let sub = format!("День_{:02}", i % 20);
        let path = root.join(&sub).join(format!("IMG_{i:05}.JPG"));
        let size = 4_000_000 + (i as u64) * 137;
        let mtime = 1_784_000_000_000_000_000 + (i as i64) * 1_000_000;
        let fmt = match i % 4 {
            0 => PhotoFormat::Jpeg,
            1 => PhotoFormat::Cr3,
            2 => PhotoFormat::Dng,
            _ => PhotoFormat::Nef,
        };
        let geo = if i % 5 != 0 {
            Some((
                55.0 + ((i % 100) as f64) * 0.01,
                37.0 + ((i / 100) as f64) * 0.01,
            ))
        } else {
            None
        };
        records.push(make_photo(path.clone(), fmt, size, mtime, geo));
        disk_stats.push(FileStat::new(path, size, mtime));
    }

    // Add an unrelated sibling folder whose prefix starts with `Архив_2026` to verify exact subtree bounds!
    let sibling_photo = make_photo(
        r"C:\Photos\Архив_2026_Backup\IMG_99999.JPG",
        PhotoFormat::Jpeg,
        5_000,
        42,
        None,
    );

    {
        let db = CatalogDb::open(&db_path).unwrap();
        let t_upsert = Instant::now();
        let n = db.upsert_photos(&records).unwrap();
        let upsert_ms = t_upsert.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(n, 10_000);
        db.upsert_photos(&[sibling_photo]).unwrap();
        eprintln!("[bench] 10,000-photo batch upsert: {upsert_ms:.2} ms");
    }

    // Warm reopen from persistent SQLite WAL file.
    let db = CatalogDb::open(&db_path).unwrap();

    // Prime mmap / run warm delta check and assert < 50 ms!
    let t_delta = Instant::now();
    let plan = db.plan_folder_delta(&root, true, &disk_stats).unwrap();
    let delta_ms = t_delta.elapsed().as_secs_f64() * 1000.0;
    eprintln!("[bench] 10,000-photo warm delta reopen: {delta_ms:.2} ms");

    assert_eq!(plan.unchanged_paths.len(), 10_000);
    assert!(plan.to_parse.is_empty());
    assert!(plan.removed_paths.is_empty());
    assert!(
        delta_ms < 50.0,
        "Warm delta reopen on 10,000 rows took {delta_ms:.2} ms (limit: 50 ms)"
    );

    // Verify incremental mutations: 3 modified, 2 added, 4 removed.
    let mut mutated_stats = disk_stats.clone();
    // Remove 4 files (indices 10, 20, 30, 40)
    mutated_stats.remove(40);
    mutated_stats.remove(30);
    mutated_stats.remove(20);
    mutated_stats.remove(10);
    // Modify 3 files (size change, mtime change, both)
    mutated_stats[0].file_size += 1;
    mutated_stats[1].mtime_ns += 1_000;
    mutated_stats[2].file_size += 512;
    mutated_stats[2].mtime_ns += 9_999;
    // Add 2 brand new files
    mutated_stats.push(FileStat::new(
        root.join("День_00").join("NEW_00001.CR3"),
        12_345_678,
        1_785_000_000_000_000_000,
    ));
    mutated_stats.push(FileStat::new(
        root.join("День_19").join("NEW_00002.JPG"),
        3_456_789,
        1_785_000_000_000_000_001,
    ));

    let delta2 = db.plan_folder_delta(&root, true, &mutated_stats).unwrap();
    assert_eq!(delta2.unchanged_paths.len(), 9_993);
    assert_eq!(delta2.to_parse.len(), 5);
    assert_eq!(delta2.removed_paths.len(), 4);

    // Verify remove_paths deletes from both photos and photos_rtree.
    let removed = db.remove_paths(&delta2.removed_paths).unwrap();
    assert_eq!(removed, 4);

    let stats = db.folder_stats(&root, true).unwrap();
    assert_eq!(stats.total_photos, 9_996);
}

#[test]
fn rtree_bbox_and_exact_haversine_nearby_accuracy_and_speed_on_10k_rows() {
    let db = CatalogDb::open_in_memory().unwrap();
    let center_lat = 55.7558_f64; // Moscow Red Square
    let center_lon = 37.6173_f64;
    let radius_m = 5_000.0_f64;

    let mut records = Vec::with_capacity(10_000);

    // 1. Deterministic 100x100 grid covering ~10x10 degrees around Moscow, plus dense points near center.
    for i in 0..9_900usize {
        let row = i / 100;
        let col = i % 100;
        let lat = 50.0 + (row as f64) * 0.11;
        let lon = 32.0 + (col as f64) * 0.11;
        records.push(make_photo(
            format!(r"C:\GeoBench\GRID_{i:05}.JPG"),
            PhotoFormat::Jpeg,
            2_000_000,
            i as i64,
            Some((lat, lon)),
        ));
    }

    // 2. Dense 10x10 grid around center spanning +/- 0.06 deg (~6.7 km NS, ~3.7 km EW -> tests bbox corners vs circle!)
    for i in 0..100usize {
        let dr = ((i / 10) as f64 - 4.5) * 0.015;
        let dc = ((i % 10) as f64 - 4.5) * 0.022;
        let lat = center_lat + dr;
        let lon = center_lon + dc;
        records.push(make_photo(
            format!(r"C:\GeoBench\LOCAL_{i:03}.JPG"),
            PhotoFormat::Jpeg,
            3_000_000,
            100_000 + i as i64,
            Some((lat, lon)),
        ));
    }

    db.upsert_photos(&records).unwrap();

    // --- BBOX exact verification ---
    let bbox = (55.50, 37.30, 56.00, 37.90);
    let expected_bbox: Vec<PathBuf> = records
        .iter()
        .filter(|r| {
            let g = r.geo.as_ref().unwrap();
            g.lat >= bbox.0 && g.lat <= bbox.2 && g.lon >= bbox.1 && g.lon <= bbox.3
        })
        .map(|r| r.path.clone())
        .collect();

    let t_bbox = Instant::now();
    let got_bbox = db
        .query(&CatalogFilter {
            bbox: Some(bbox),
            ..Default::default()
        })
        .unwrap();
    let bbox_ms = t_bbox.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "[bench] R-Tree bbox on 10,000 rows ({} hits): {bbox_ms:.2} ms",
        got_bbox.len()
    );
    assert!(!expected_bbox.is_empty());
    assert_eq!(got_bbox.len(), expected_bbox.len());
    let mut got_bbox_paths: Vec<PathBuf> = got_bbox.into_iter().map(|r| r.path).collect();
    let mut exp_bbox_paths = expected_bbox;
    got_bbox_paths.sort();
    exp_bbox_paths.sort();
    assert_eq!(got_bbox_paths, exp_bbox_paths);

    // --- Nearby (R-Tree + exact Haversine) verification ---
    let mut expected_nearby: Vec<PathBuf> = records
        .iter()
        .filter(|r| {
            let g = r.geo.as_ref().unwrap();
            haversine_meters(center_lat, center_lon, g.lat, g.lon) <= radius_m
        })
        .map(|r| r.path.clone())
        .collect();
    expected_nearby.sort();
    assert!(
        expected_nearby.len() > 10 && expected_nearby.len() < 120,
        "Expected nontrivial nearby subset, got {}",
        expected_nearby.len()
    );

    let t_nearby = Instant::now();
    let got_nearby = db
        .query(&CatalogFilter {
            nearby: Some((center_lat, center_lon, radius_m)),
            ..Default::default()
        })
        .unwrap();
    let nearby_ms = t_nearby.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "[bench] R-Tree + Haversine nearby on 10,000 rows ({} hits): {nearby_ms:.2} ms",
        got_nearby.len()
    );

    let mut got_nearby_paths: Vec<PathBuf> = got_nearby.iter().map(|r| r.path.clone()).collect();
    got_nearby_paths.sort();
    assert_eq!(got_nearby_paths, expected_nearby);
    assert_eq!(
        db.count(&CatalogFilter {
            nearby: Some((center_lat, center_lon, radius_m)),
            ..Default::default()
        })
        .unwrap(),
        expected_nearby.len()
    );

    // Verify exact pagination (limit + offset) WITH nearby radius filter!
    let page = db
        .query(&CatalogFilter {
            nearby: Some((center_lat, center_lon, radius_m)),
            sort_by: SortField::FileName,
            sort_desc: false,
            limit: Some(5),
            offset: Some(3),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.len(), 5);
    let page_paths: Vec<PathBuf> = page.into_iter().map(|r| r.path).collect();
    assert_eq!(page_paths, got_nearby[3..8].iter().map(|r| r.path.clone()).collect::<Vec<_>>());

    // --- Verify R-Tree stays synchronized on coordinate move and GPS clear ---
    let mut moved = got_nearby[0].clone();
    let moved_path = moved.path.clone();
    moved.geo.as_mut().unwrap().lat = -33.8688; // Sydney
    moved.geo.as_mut().unwrap().lon = 151.2093;
    db.upsert_photos(&[moved]).unwrap();

    let after_move = db
        .count(&CatalogFilter {
            nearby: Some((center_lat, center_lon, radius_m)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(after_move, expected_nearby.len() - 1);

    let sydney_hits = db
        .query(&CatalogFilter {
            nearby: Some((-33.8688, 151.2093, 500.0)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(sydney_hits.len(), 1);
    assert_eq!(sydney_hits[0].path, moved_path);

    // Now clear GPS completely and verify removal from R-Tree.
    let mut cleared = sydney_hits[0].clone();
    cleared.geo = None;
    db.upsert_photos(&[cleared]).unwrap();
    assert_eq!(
        db.count(&CatalogFilter {
            nearby: Some((-33.8688, 151.2093, 500.0)),
            ..Default::default()
        })
        .unwrap(),
        0
    );
}

#[test]
fn antimeridian_bbox_and_nearby_queries() {
    let db = CatalogDb::open_in_memory().unwrap();
    let west_of_line = make_photo(
        r"C:\Pacific\EAST_179_99.JPG",
        PhotoFormat::Jpeg,
        1_000,
        1,
        Some((0.0, 179.99)),
    );
    let east_of_line = make_photo(
        r"C:\Pacific\WEST_179_99.JPG",
        PhotoFormat::Jpeg,
        1_000,
        2,
        Some((0.0, -179.99)),
    );
    let far_away = make_photo(
        r"C:\Pacific\LONDON.JPG",
        PhotoFormat::Jpeg,
        1_000,
        3,
        Some((51.5074, -0.1278)),
    );
    db.upsert_photos(&[west_of_line, east_of_line, far_away])
        .unwrap();

    // Antimeridian bbox: min_lon = 179.5 > max_lon = -179.5
    let bbox_hits = db
        .query(&CatalogFilter {
            bbox: Some((-1.0, 179.5, 1.0, -179.5)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(bbox_hits.len(), 2);

    // Nearby across antimeridian (~2.22 km separation at equator between +179.99 and -179.99)
    let nearby_hits = db
        .query(&CatalogFilter {
            nearby: Some((0.0, 179.995, 3_000.0)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(nearby_hits.len(), 2);
}

#[test]
fn multi_facet_filtering_cyrillic_search_sorting_and_stats() {
    let db = CatalogDb::open_in_memory().unwrap();
    let root = Path::new(r"C:\Фото\Экспедиция");

    // 1. Target match: Untagged + CR3 + rating 5 + Cyrillic city/caption/keywords
    let mut p1 = make_photo(
        root.join("Байкал_001.CR3"),
        PhotoFormat::Cr3,
        42_000_000,
        10,
        None,
    );
    p1.location.city = Some("Москва".to_owned());
    p1.location.country = Some("Россия".to_owned());
    p1.location.country_code = Some("RU".to_owned());
    p1.editorial.rating = Some(5);
    p1.editorial.caption = Some("Золотой Закат и Ёжик в тумане".to_owned());
    p1.editorial.keywords = vec!["Природа".to_owned(), "Закат".to_owned()];
    p1.taken_at_unix_ms = Some(2_000);

    // 2. Untagged + DNG + rating 4 + Cyrillic match
    let mut p2 = make_photo(
        root.join("Подпапка").join("Байкал_002.DNG"),
        PhotoFormat::Dng,
        38_000_000,
        20,
        None,
    );
    p2.location.city = Some("Москва".to_owned());
    p2.editorial.rating = Some(4);
    p2.editorial.caption = Some("Вечерний ЗАКАТ над рекой".to_owned());
    p2.taken_at_unix_ms = Some(3_000);

    // 3. Tagged (should be excluded by Untagged!) + CR3 + rating 5 + same Cyrillic text
    let mut p3 = make_photo(
        root.join("Байкал_003.CR3"),
        PhotoFormat::Cr3,
        41_000_000,
        30,
        Some((55.7558, 37.6173)),
    );
    p3.location.city = Some("Москва".to_owned());
    p3.editorial.rating = Some(5);
    p3.editorial.caption = Some("Золотой закат".to_owned());
    p3.taken_at_unix_ms = Some(1_000);

    // 4. Untagged + CR3 + rating 2 (below min_rating 4)
    let mut p4 = make_photo(
        root.join("Байкал_004.CR3"),
        PhotoFormat::Cr3,
        35_000_000,
        40,
        None,
    );
    p4.location.city = Some("Москва".to_owned());
    p4.editorial.rating = Some(2);
    p4.editorial.caption = Some("Закат".to_owned());
    p4.taken_at_unix_ms = None;

    // 5. Untagged + JPEG (excluded by format filter) + rating 5
    let mut p5 = make_photo(
        root.join("Байкал_005.JPG"),
        PhotoFormat::Jpeg,
        8_000_000,
        50,
        None,
    );
    p5.location.city = Some("Санкт-Петербург".to_owned());
    p5.editorial.rating = Some(5);
    p5.editorial.caption = Some("Закат в Москве".to_owned());
    p5.taken_at_unix_ms = Some(4_000);

    db.upsert_photos(&[p1.clone(), p2.clone(), p3, p4, p5])
        .unwrap();

    // Multi-facet: Untagged + (CR3 | DNG) + rating >= 4 + case-insensitive Cyrillic multi-word search
    let hits = db
        .query(&CatalogFilter {
            dir_path: Some(root.to_path_buf()),
            recursive: true,
            gps_filter: GpsFilter::Untagged,
            formats: vec![PhotoFormat::Cr3, PhotoFormat::Dng],
            min_rating: Some(4),
            search_text: Some("москва закат".to_owned()),
            sort_by: SortField::Rating,
            sort_desc: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].file_name, "Байкал_001.CR3");
    assert_eq!(hits[1].file_name, "Байкал_002.DNG");

    // Verify Cyrillic `Ё`/`ё` case folding specifically!
    let yo_hits = db
        .query(&CatalogFilter {
            search_text: Some("ёжик".to_owned()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(yo_hits.len(), 1);
    assert_eq!(yo_hits[0].path, p1.path);

    // Non-recursive excludes `Подпапка\Байкал_002.DNG`
    let flat_off = db
        .query(&CatalogFilter {
            dir_path: Some(root.to_path_buf()),
            recursive: false,
            gps_filter: GpsFilter::Untagged,
            formats: vec![PhotoFormat::Cr3, PhotoFormat::Dng],
            min_rating: Some(4),
            search_text: Some("москва закат".to_owned()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(flat_off.len(), 1);
    assert_eq!(flat_off[0].path, p1.path);

    // Verify TakenAt sorting places NULLS LAST even in ascending order
    let sorted_time = db
        .query(&CatalogFilter {
            dir_path: Some(root.to_path_buf()),
            recursive: true,
            sort_by: SortField::TakenAt,
            sort_desc: false,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(sorted_time.len(), 5);
    assert_eq!(sorted_time[0].taken_at_unix_ms, Some(1_000));
    assert_eq!(sorted_time[3].taken_at_unix_ms, Some(4_000));
    assert_eq!(sorted_time[4].taken_at_unix_ms, None);

    // Verify Untagged + bbox returns empty cleanly
    let empty_spatial = db
        .query(&CatalogFilter {
            gps_filter: GpsFilter::Untagged,
            bbox: Some((55.0, 37.0, 56.0, 38.0)),
            ..Default::default()
        })
        .unwrap();
    assert!(empty_spatial.is_empty());

    // Verify folder_stats (recursive vs non-recursive)
    let stats_rec = db.folder_stats(root, true).unwrap();
    assert_eq!(stats_rec.total_photos, 5);
    assert_eq!(stats_rec.tagged_photos, 1);
    assert_eq!(stats_rec.untagged_photos, 4);
    assert_eq!(stats_rec.raw_photos, 4);
    assert_eq!(stats_rec.with_sidecar, 4);
    assert_eq!(stats_rec.rated_photos, 5);
    assert_eq!(stats_rec.total_bytes, 164_000_000);
    assert_eq!(stats_rec.earliest_taken_at_unix_ms, Some(1_000));
    assert_eq!(stats_rec.latest_taken_at_unix_ms, Some(4_000));
    assert_eq!(stats_rec.format_counts.get("CR3"), Some(&3));
    assert_eq!(stats_rec.format_counts.get("DNG"), Some(&1));
    assert_eq!(stats_rec.format_counts.get("JPEG"), Some(&1));

    let stats_nonrec = db.folder_stats(root, false).unwrap();
    assert_eq!(stats_nonrec.total_photos, 4);
    assert_eq!(stats_nonrec.format_counts.get("DNG"), None);
}

#[test]
fn cyrillic_windows_paths_round_trip_and_normalization() {
    let temp = TempDir::new().unwrap();
    let db_path = temp
        .path()
        .join("Каталог БД (Тест 100%)")
        .join("индекс.sqlite");

    let photo_path = PathBuf::from(
        r"C:\Фотографии\Отпуск 2026 (Байкал)\День 1_100%\Закат_Ёлка_001.CR3",
    );
    let sub_photo_path = PathBuf::from(
        r"C:\Фотографии\Отпуск 2026 (Байкал)\День 1_100%\Панорамы\Вид_002.JPG",
    );

    let mut rec1 = make_photo(
        photo_path.clone(),
        PhotoFormat::Cr3,
        55_555_555,
        1_784_111_222_333,
        Some((53.5587, 108.1650)),
    );
    rec1.location.city = Some("Листвянка".to_owned());
    rec1.location.state = Some("Иркутская область".to_owned());
    rec1.location.country = Some("Россия".to_owned());
    rec1.editorial.title = Some("Озеро Байкал".to_owned());
    rec1.editorial.foreign_keys = vec!["GeoSetter:RU-IRK-001".to_owned()];

    let rec2 = make_photo(
        sub_photo_path.clone(),
        PhotoFormat::Jpeg,
        12_345_678,
        1_784_111_222_999,
        None,
    );

    {
        let db = CatalogDb::open(&db_path).unwrap();
        db.upsert_photos(&[rec1.clone(), rec2.clone()]).unwrap();
    }

    // Reopen persistent DB stored at Cyrillic path and verify exact round-trip!
    let db = CatalogDb::open(&db_path).unwrap();

    // Lookup with verbatim `\\?\` prefix and forward-slash variants should normalize cleanly.
    let loaded1 = db
        .get_photo(Path::new(
            r"\\?\C:\Фотографии\Отпуск 2026 (Байкал)\День 1_100%\Закат_Ёлка_001.CR3",
        ))
        .unwrap()
        .expect("record must round-trip across verbatim prefix");
    assert_eq!(loaded1, rec1);

    let loaded_slash = db
        .get_photo(Path::new(
            "C:/Фотографии/Отпуск 2026 (Байкал)/День 1_100%/Панорамы/Вид_002.JPG",
        ))
        .unwrap()
        .expect("record must round-trip across slash style");
    assert_eq!(loaded_slash, rec2);

    // Recursive folder query with trailing backslash AND special `%`/`_` characters in folder name.
    let folder_hits = db
        .query(&CatalogFilter {
            dir_path: Some(PathBuf::from(
                r"C:\Фотографии\Отпуск 2026 (Байкал)\День 1_100%\",
            )),
            recursive: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(folder_hits.len(), 2);

    // Delta plan with mixed slashes matches both cleanly.
    let plan = db
        .plan_folder_delta(
            Path::new("C:/Фотографии/Отпуск 2026 (Байкал)/День 1_100%/"),
            true,
            &[
                FileStat::new(photo_path.clone(), 55_555_555, 1_784_111_222_333),
                FileStat::new(sub_photo_path.clone(), 12_345_678, 1_784_111_222_999),
            ],
        )
        .unwrap();
    assert_eq!(plan.unchanged_paths.len(), 2);
    assert!(plan.to_parse.is_empty());
    assert!(plan.removed_paths.is_empty());
}

#[test]
fn favorites_crud_and_radius_matching() {
    let db = CatalogDb::open_in_memory().unwrap();

    // Validation errors
    let bad_coords = NewFavoriteLocation {
        name: "Invalid".to_owned(),
        lat: 95.0,
        lon: 10.0,
        altitude_m: None,
        radius_m: 100.0,
        sublocation: None,
        city: None,
        state: None,
        country: None,
        country_code: None,
    };
    assert!(matches!(
        db.create_favorite(&bad_coords),
        Err(IndexError::InvalidCoordinates { .. })
    ));

    let bad_radius = NewFavoriteLocation {
        lat: 55.75,
        radius_m: -10.0,
        ..bad_coords
    };
    assert!(matches!(
        db.create_favorite(&bad_radius),
        Err(IndexError::InvalidRadius(_))
    ));

    // Create two favorites
    let fav_moscow = db
        .create_favorite(&NewFavoriteLocation {
            name: "Красная площадь".to_owned(),
            lat: 55.7539,
            lon: 37.6208,
            altitude_m: Some(156.0),
            radius_m: 1_000.0,
            sublocation: Some("Китай-город".to_owned()),
            city: Some("Москва".to_owned()),
            state: Some("Москва".to_owned()),
            country: Some("Россия".to_owned()),
            country_code: Some("RU".to_owned()),
        })
        .unwrap();

    let fav_alps = db
        .create_favorite(&NewFavoriteLocation {
            name: "Alpine Pass".to_owned(),
            lat: 46.5572,
            lon: 7.9821,
            altitude_m: Some(2_061.0),
            radius_m: 500.0,
            sublocation: None,
            city: Some("Lauterbrunnen".to_owned()),
            state: Some("Bern".to_owned()),
            country: Some("Switzerland".to_owned()),
            country_code: Some("CH".to_owned()),
        })
        .unwrap();

    // Read & list
    assert_eq!(db.get_favorite(fav_moscow.id).unwrap(), Some(fav_moscow.clone()));
    let listed = db.list_favorites().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].name, "Alpine Pass");
    assert_eq!(listed[1].name, "Красная площадь");

    // MetadataPatch conversion
    let patch = fav_moscow.to_metadata_patch();
    assert_eq!(patch.lat, FieldPatch::Set(55.7539));
    assert_eq!(patch.city, FieldPatch::Set("Москва".to_owned()));
    assert_eq!(patch.country_code, FieldPatch::Set("RU".to_owned()));

    // Radius matching
    let matched = db.find_matching_favorites(55.7550, 37.6200).unwrap();
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, fav_moscow.id);
    assert!(db.find_matching_favorites(0.0, 0.0).unwrap().is_empty());

    // Update
    let mut updated = fav_alps.clone();
    updated.name = "Kleine Scheidegg".to_owned();
    updated.radius_m = 1_500.0;
    assert!(db.update_favorite(&updated).unwrap());
    assert_eq!(db.get_favorite(fav_alps.id).unwrap(), Some(updated));

    // Delete
    assert!(db.delete_favorite(fav_moscow.id).unwrap());
    assert!(!db.delete_favorite(fav_moscow.id).unwrap());
    assert_eq!(db.list_favorites().unwrap().len(), 1);
}

#[test]
fn templates_crud_round_trip() {
    let db = CatalogDb::open_in_memory().unwrap();

    let mut patch = MetadataPatch {
        city: FieldPatch::Set("Москва".to_owned()),
        country: FieldPatch::Set("Россия".to_owned()),
        country_code: FieldPatch::Set("RU".to_owned()),
        rating: FieldPatch::Set(4),
        keywords_add: vec!["Путешествие".to_owned(), "2026".to_owned()],
        foreign_keys_add: vec!["GS:Moscow".to_owned()],
        ..Default::default()
    };

    let created = db.create_template("Отпуск в Москве", &patch).unwrap();
    assert!(created.id > 0);
    assert_eq!(created.name, "Отпуск в Москве");
    assert_eq!(created.patch, patch);

    let fetched = db.get_template(created.id).unwrap().unwrap();
    assert_eq!(fetched, created);

    let by_name = db.get_template_by_name("Отпуск в Москве").unwrap().unwrap();
    assert_eq!(by_name.id, created.id);

    // Update template
    patch.rating = FieldPatch::Set(5);
    let updated = db
        .update_template(created.id, "Отпуск в Москве (v2)", &patch)
        .unwrap()
        .expect("template should exist");
    assert_eq!(updated.name, "Отпуск в Москве (v2)");
    assert_eq!(updated.patch.rating, FieldPatch::Set(5));
    assert!(db.update_template(999_999, "Missing", &patch).unwrap().is_none());

    // Create second template and list
    let second = db
        .create_template("Clear GPS", &MetadataPatch::clear_geo())
        .unwrap();
    let list = db.list_templates().unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().any(|t| t.id == second.id));

    // Delete
    assert!(db.delete_template(created.id).unwrap());
    assert!(!db.delete_template(created.id).unwrap());
    assert_eq!(db.list_templates().unwrap().len(), 1);
}

#[test]
fn partial_history_replay_retries_only_failed_files() {
    let db = CatalogDb::open_in_memory().unwrap();
    let entries = ["first.jpg", "second.jpg"].map(|file| UndoEntry {
        path: PathBuf::from(file),
        before: MetadataPatch::default(),
        after: MetadataPatch::clear_geo(),
    });
    let batch = db.push_undo_batch("save", &entries).unwrap();
    assert_eq!(db.peek_history(false).unwrap(), Some(batch.clone()));
    db.finish_history(&batch, &[entries[0].path.clone()]).unwrap();
    let pending = db.peek_history(false).unwrap().unwrap();
    assert_eq!(pending.entries, [entries[1].clone()]);
    assert_eq!(db.peek_history(true).unwrap().unwrap().entries, [entries[0].clone()]);
    db.finish_history(&pending, &[entries[1].path.clone()]).unwrap();
    assert!(db.peek_history(false).unwrap().is_none());
    let redo = db.peek_history(true).unwrap().unwrap();
    assert_eq!(redo.entries, [entries[1].clone()]);
    db.finish_history(&redo, &[entries[1].path.clone()]).unwrap();
    assert_eq!(db.peek_history(true).unwrap().unwrap().entries, [entries[0].clone()]);
}

#[test]
fn undo_redo_stack_and_branching_truncation_persisted() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("history.sqlite");

    let entry = |file: &str, rating_before: Option<i8>, rating_after: i8| UndoEntry {
        path: PathBuf::from(file),
        before: MetadataPatch {
            rating: match rating_before {
                Some(r) => FieldPatch::Set(r),
                None => FieldPatch::Clear,
            },
            ..Default::default()
        },
        after: MetadataPatch {
            rating: FieldPatch::Set(rating_after),
            ..Default::default()
        },
    };

    let (b1_id, b2_id, b3_id);
    {
        let db = CatalogDb::open(&db_path).unwrap();
        assert!(db.undo_latest().unwrap().is_none());
        assert!(db.redo_latest().unwrap().is_none());

        let b1 = db
            .push_undo_batch("Batch 1: Initial tag", &[entry(r"C:\P\1.jpg", None, 3)])
            .unwrap();
        let b2 = db
            .push_undo_batch("Batch 2: Promote", &[entry(r"C:\P\1.jpg", Some(3), 4)])
            .unwrap();
        let b3 = db
            .push_undo_batch("Batch 3: Favorite", &[entry(r"C:\P\1.jpg", Some(4), 5)])
            .unwrap();
        b1_id = b1.id;
        b2_id = b2.id;
        b3_id = b3.id;

        let st = db.history_status().unwrap();
        assert!(st.can_undo);
        assert!(!st.can_redo);
        assert_eq!(st.undo_count, 3);
        assert_eq!(st.redo_count, 0);

        // Undo 3, then 2
        let u1 = db.undo_latest().unwrap().unwrap();
        assert_eq!(u1.id, b3_id);
        assert!(u1.undone);

        let u2 = db.undo_latest().unwrap().unwrap();
        assert_eq!(u2.id, b2_id);
        assert!(u2.undone);

        // Redo must restore b2 first (FIFO of undone items), NOT b3!
        let r1 = db.redo_latest().unwrap().unwrap();
        assert_eq!(r1.id, b2_id);
        assert!(!r1.undone);

        let st2 = db.history_status().unwrap();
        assert_eq!(st2.undo_count, 2);
        assert_eq!(st2.redo_count, 1);
    }

    // Reopen from disk and verify branching truncation on new push!
    let db = CatalogDb::open(&db_path).unwrap();
    let b4 = db
        .push_undo_batch("Batch 4: Diverged edit", &[entry(r"C:\P\1.jpg", Some(4), 2)])
        .unwrap();

    // Batch 3 must have been truncated!
    assert!(db.redo_latest().unwrap().is_none());
    let st3 = db.history_status().unwrap();
    assert_eq!(st3.undo_count, 3);
    assert_eq!(st3.redo_count, 0);

    let history = db.list_history(None).unwrap();
    let ids: Vec<i64> = history.iter().map(|b| b.id).collect();
    assert_eq!(ids, vec![b4.id, b2_id, b1_id]);
    assert!(!ids.contains(&b3_id));

    let limited = db.list_history(Some(2)).unwrap();
    assert_eq!(limited.len(), 2);
    assert_eq!(limited[0].id, b4.id);
    assert_eq!(limited[1].id, b2_id);

    assert_eq!(db.clear_history().unwrap(), 3);
    assert!(db.list_history(None).unwrap().is_empty());
}

#[test]
fn query_plans_use_covering_index_and_rtree_with_zero_orphans() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("plan_verify.sqlite");
    let db = CatalogDb::open(&db_path).unwrap();

    let records = vec![
        make_photo(
            r"C:\Root\A.JPG",
            PhotoFormat::Jpeg,
            1_000,
            1,
            Some((55.75, 37.61)),
        ),
        make_photo(
            r"C:\Root\Sub\B.JPG",
            PhotoFormat::Jpeg,
            2_000,
            2,
            Some((55.76, 37.62)),
        ),
        make_photo(r"C:\Root\C.JPG", PhotoFormat::Jpeg, 3_000, 3, None),
    ];
    db.upsert_photos(&records).unwrap();

    let conn = rusqlite::Connection::open(&db_path).unwrap();

    // Verify redundant idx_photos_dir_path was dropped while idx_photos_dir_delta remains
    let dir_path_idx_exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_photos_dir_path'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        dir_path_idx_exists, 0,
        "Redundant idx_photos_dir_path must not exist"
    );

    // Verify covering index is chosen for delta query
    let delta_plan: Vec<String> = conn
        .prepare("EXPLAIN QUERY PLAN SELECT path, file_size, mtime_ns FROM photos WHERE dir_path = ?1")
        .unwrap()
        .query_map([r"C:\Root"], |r| r.get::<_, String>(3))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert!(
        delta_plan
            .iter()
            .any(|line| line.contains("COVERING INDEX idx_photos_dir_delta")),
        "Expected covering index idx_photos_dir_delta, got: {delta_plan:?}"
    );

    // Verify R-Tree virtual table index is chosen for spatial bbox query
    let spatial_plan: Vec<String> = conn
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT p.record_json FROM photos p
             INNER JOIN photos_rtree r ON r.id = p.id
             WHERE r.max_lat >= 55.0 AND r.min_lat <= 56.0 AND r.max_lon >= 37.0 AND r.min_lon <= 38.0",
        )
        .unwrap()
        .query_map([], |r| r.get::<_, String>(3))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert!(
        spatial_plan
            .iter()
            .any(|line| line.contains("SCAN r VIRTUAL TABLE INDEX 2:")),
        "Expected photos_rtree (`r`) 2D virtual table index scan, got: {spatial_plan:?}"
    );
    assert!(
        spatial_plan
            .iter()
            .any(|line| line.contains("SEARCH p USING INTEGER PRIMARY KEY")),
        "Expected O(1) primary key lookup into photos, got: {spatial_plan:?}"
    );

    // Verify R-Tree count == has_gps count across mutations & clear_folder
    let rtree_count = || -> i64 {
        conn.query_row("SELECT COUNT(*) FROM photos_rtree", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(rtree_count(), 2);

    db.remove_paths(&[PathBuf::from(r"C:\Root\A.JPG")]).unwrap();
    assert_eq!(rtree_count(), 1);

    let cleared = db.clear_folder(Path::new(r"C:\Root"), true).unwrap();
    assert_eq!(cleared, 2);
    assert_eq!(rtree_count(), 0);
}

#[test]
fn sort_fields_pagination_map_pins_polar_and_special_paths() {
    let db = CatalogDb::open_in_memory().unwrap();

    let mut a = make_photo(r"C:\A.JPG", PhotoFormat::Jpeg, 500, 1, Some((89.95, 10.0)));
    a.location.city = Some("Zurich".to_owned());
    a.editorial.rating = Some(2);
    a.taken_at_unix_ms = Some(300);

    let mut b = make_photo(r"C:\B.JPG", PhotoFormat::Jpeg, 300, 2, Some((89.95, -170.0)));
    b.location.city = Some("Berlin".to_owned());
    b.editorial.rating = Some(5);
    b.taken_at_unix_ms = Some(100);

    let mut c = make_photo(r"\\nas\photos\C.JPG", PhotoFormat::Jpeg, 900, 3, None);
    c.location.city = None;
    c.editorial.rating = None;
    c.taken_at_unix_ms = Some(200);

    db.upsert_photos(&[a.clone(), b.clone(), c.clone()])
        .unwrap();

    // Drive root recursive query (`C:\`) finds A and B, not UNC `\\nas\photos\C.JPG`
    let c_drive = db
        .query(&CatalogFilter {
            dir_path: Some(PathBuf::from(r"C:\")),
            recursive: true,
            sort_by: SortField::FileSize,
            sort_desc: false,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(c_drive.len(), 2);
    assert_eq!(c_drive[0].file_name, "B.JPG");
    assert_eq!(c_drive[1].file_name, "A.JPG");

    // UNC path lookup with `\\?\UNC\` verbatim prefix
    let unc = db
        .get_photo(Path::new(r"\\?\UNC\nas\photos\C.JPG"))
        .unwrap()
        .expect("UNC verbatim lookup must resolve");
    assert_eq!(unc.path, c.path);

    // City sort ASC (NULLS LAST)
    let by_city = db
        .query(&CatalogFilter {
            sort_by: SortField::City,
            sort_desc: false,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_city[0].file_name, "B.JPG");
    assert_eq!(by_city[1].file_name, "A.JPG");
    assert_eq!(by_city[2].file_name, "C.JPG");

    // Offset without limit (`LIMIT -1 OFFSET ?`)
    let tail = db
        .query(&CatalogFilter {
            sort_by: SortField::FileName,
            offset: Some(1),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(tail.len(), 2);
    assert_eq!(tail[0].file_name, "B.JPG");
    assert_eq!(tail[1].file_name, "C.JPG");

    // Polar nearby query: both (89.95, 10) and (89.95, -170) are ~5.56 km from North Pole (90, 0)
    let polar_pins = db
        .query_map_pins(&CatalogFilter {
            nearby: Some((90.0, 0.0, 10_000.0)),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(polar_pins.len(), 2);

    // get_photos_by_paths preserves requested order and skips missing
    let fetched = db
        .get_photos_by_paths(&[
            PathBuf::from(r"\\nas\photos\C.JPG"),
            PathBuf::from(r"C:\DOES_NOT_EXIST.JPG"),
            PathBuf::from(r"C:\A.JPG"),
        ])
        .unwrap();
    assert_eq!(fetched.len(), 2);
    assert_eq!(fetched[0].file_name, "C.JPG");
    assert_eq!(fetched[1].file_name, "A.JPG");

    // Invalid spatial filter validation
    assert!(matches!(
        db.query(&CatalogFilter {
            nearby: Some((55.0, 37.0, -1.0)),
            ..Default::default()
        }),
        Err(IndexError::InvalidRadius(_))
    ));
    assert!(matches!(
        db.query(&CatalogFilter {
            bbox: Some((91.0, 0.0, 92.0, 1.0)),
            ..Default::default()
        }),
        Err(IndexError::InvalidCoordinates { .. })
    ));
}

#[test]
fn get_folder_photos_10k_warm_reload_and_parallel_paths_speed() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("warm_reload_10k.sqlite");
    let root = PathBuf::from(r"C:\Photos\WarmReload_2026");

    let mut records = Vec::with_capacity(10_000);
    let mut all_paths = Vec::with_capacity(10_000);
    for i in 0..10_000usize {
        let path = if i < 200 {
            root.join(format!("ROOT_{i:05}.JPG"))
        } else {
            root.join(format!("Sub_{:02}", i % 20))
                .join(format!("IMG_{i:05}.JPG"))
        };
        let mut rec = make_photo(
            path.clone(),
            if i % 3 == 0 {
                PhotoFormat::Cr3
            } else {
                PhotoFormat::Jpeg
            },
            5_000_000 + (i as u64) * 19,
            1_784_000_000_000_000_000 + i as i64,
            Some((
                55.0 + ((i % 100) as f64) * 0.01,
                37.0 + ((i / 100) as f64) * 0.01,
            )),
        );
        rec.location.city = Some("Москва".to_owned());
        rec.editorial.keywords = vec!["Природа".to_owned(), format!("Tag_{}", i % 50)];
        all_paths.push(path);
        records.push(rec);
    }

    // Sibling folder with matching string prefix that MUST NOT be returned
    let sibling = make_photo(
        r"C:\Photos\WarmReload_2026_Other\IMG_00001.JPG",
        PhotoFormat::Jpeg,
        1_234,
        99,
        None,
    );

    {
        let db = CatalogDb::open(&db_path).unwrap();
        let t_upsert = Instant::now();
        assert_eq!(db.upsert_photos(&records).unwrap(), 10_000);
        let upsert_ms = t_upsert.elapsed().as_secs_f64() * 1000.0;
        db.upsert_photos(&[sibling]).unwrap();
        eprintln!("[bench] 10,000-photo parallel-prepared batch upsert: {upsert_ms:.2} ms");
    }

    let db = CatalogDb::open(&db_path).unwrap();

    // Non-recursive load returns only the 200 direct children of root
    let root_only = db.get_folder_photos(&root, false).unwrap();
    assert_eq!(root_only.len(), 200);

    // Recursive warm reload: ONE folder range scan + parallel rayon JSON parse
    let t_folder = Instant::now();
    let loaded_folder = db.get_folder_photos(&root, true).unwrap();
    let folder_ms = t_folder.elapsed().as_secs_f64() * 1000.0;
    eprintln!("[bench] 10,000-photo get_folder_photos (recursive, parallel rayon): {folder_ms:.2} ms");
    assert_eq!(loaded_folder.len(), 10_000);
    assert!(loaded_folder
        .iter()
        .all(|r| r.path.starts_with(&root)));

    // Parallel get_photos_by_paths on 10,000 paths preserves exact input order
    let t_by_paths = Instant::now();
    let loaded_by_paths = db.get_photos_by_paths(&all_paths).unwrap();
    let by_paths_ms = t_by_paths.elapsed().as_secs_f64() * 1000.0;
    eprintln!("[bench] 10,000-photo get_photos_by_paths (parallel rayon): {by_paths_ms:.2} ms");
    assert_eq!(loaded_by_paths.len(), 10_000);
    assert_eq!(loaded_by_paths[0].path, all_paths[0]);
    assert_eq!(loaded_by_paths[9_999].path, all_paths[9_999]);
}

#[test]
fn test_migrate_schema_adds_ctime_ns_on_legacy_v01_db() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("legacy.db");

    // Simulate legacy v0.1.0 photos table WITHOUT `ctime_ns` column.
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE photos (
                id               INTEGER PRIMARY KEY,
                path             TEXT UNIQUE NOT NULL,
                dir_path         TEXT NOT NULL,
                file_name        TEXT NOT NULL,
                file_size        INTEGER NOT NULL,
                mtime_ns         INTEGER NOT NULL,
                format           TEXT NOT NULL,
                has_sidecar      INTEGER NOT NULL DEFAULT 0,
                taken_at         TEXT,
                taken_at_unix_ms INTEGER,
                has_gps          INTEGER NOT NULL DEFAULT 0,
                lat              REAL,
                lon              REAL,
                altitude_m       REAL,
                heading_deg      REAL,
                city             TEXT,
                state            TEXT,
                country          TEXT,
                country_code     TEXT,
                sublocation      TEXT,
                camera_make      TEXT,
                camera_model     TEXT,
                rating           INTEGER,
                caption          TEXT,
                keywords_json    TEXT NOT NULL DEFAULT '[]',
                search_text_lc   TEXT NOT NULL DEFAULT '',
                record_json      TEXT NOT NULL
            );",
        )
        .unwrap();
    }

    // Reopening via CatalogDb::open must run idempotent migrate_schema without error.
    let db = CatalogDb::open(&db_path).unwrap();
    let mut rec = make_photo(
        dir.path().join("legacy_photo.jpg"),
        PhotoFormat::Jpeg,
        4096,
        1_700_000_000_000,
        Some((48.8566, 2.3522)),
    );
    rec.ctime_ns = Some(1_600_000_000_000);
    assert_eq!(db.upsert_photos(&[rec.clone()]).unwrap(), 1);
    let fetched = db.get_photo(&rec.path).unwrap().unwrap();
    assert_eq!(fetched.ctime_ns, Some(1_600_000_000_000));
}

#[test]
fn test_clear_photo_cache_preserves_favorites_and_templates() {
    let db = CatalogDb::open_in_memory().unwrap();
    let rec = make_photo(
        r"C:\Photos\trip.jpg",
        PhotoFormat::Jpeg,
        2048,
        100,
        Some((27.9158, 34.3299)),
    );
    db.upsert_photos(&[rec]).unwrap();

    db.create_favorite(&NewFavoriteLocation {
        name: "Sharm".into(),
        lat: 27.9158,
        lon: 34.3299,
        altitude_m: None,
        radius_m: 500.0,
        sublocation: None,
        city: Some("Sharm El Sheikh".into()),
        state: None,
        country: Some("Egypt".into()),
        country_code: Some("EG".into()),
    })
    .unwrap();
    db.create_template("Travel", &grs_core::MetadataPatch::default())
        .unwrap();

    let deleted = db.clear_photo_cache().unwrap();
    assert_eq!(deleted, 1);
    assert_eq!(db.count(&CatalogFilter::default()).unwrap(), 0);
    assert_eq!(db.list_favorites().unwrap().len(), 1);
    assert_eq!(db.list_templates().unwrap().len(), 1);
}
