use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use grs_core::{PhotoFormat, PhotoRecord};
use parking_lot::Mutex;
use rayon::prelude::*;
use rusqlite::{params, types::Value, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tracing::{debug, trace, warn};

use crate::error::Result;
use crate::path_util::{
    dir_filter_bounds, haversine_meters, normalize_dir_of, normalize_path_key,
    radius_prefilter_bounds, validate_coords, DirFilterBounds, RTREE_EPS_DEG,
};
use crate::schema::{configure_connection, init_schema};

/// Lightweight filesystem stat used for zero-parse warm folder delta checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStat {
    pub path: PathBuf,
    pub file_size: u64,
    pub mtime_ns: i64,
    #[serde(default)]
    pub ctime_ns: Option<i64>,
}

impl FileStat {
    pub fn new(path: PathBuf, file_size: u64, mtime_ns: i64) -> Self {
        Self {
            path,
            file_size,
            mtime_ns,
            ctime_ns: None,
        }
    }

    pub fn with_ctime(path: PathBuf, file_size: u64, mtime_ns: i64, ctime_ns: Option<i64>) -> Self {
        Self {
            path,
            file_size,
            mtime_ns,
            ctime_ns,
        }
    }
}

/// Result of comparing disk file stats against the SQLite catalog index.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeltaPlan {
    /// Files whose `(file_size, mtime_ns)` match the catalog and need zero re-parsing.
    pub unchanged_paths: Vec<PathBuf>,
    /// New or modified files that must be parsed and upserted.
    pub to_parse: Vec<PathBuf>,
    /// Paths still present in the catalog under the scanned folder that no longer exist on disk.
    pub removed_paths: Vec<PathBuf>,
}

/// GPS tagging status filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpsFilter {
    #[default]
    All,
    Tagged,
    Untagged,
}

/// Supported catalog sort keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortField {
    #[default]
    FileName,
    TakenAt,
    FileSize,
    City,
    Rating,
}

/// Multi-facet + spatial catalog query specification.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CatalogFilter {
    pub dir_path: Option<PathBuf>,
    pub recursive: bool,
    pub gps_filter: GpsFilter,
    pub formats: Vec<PhotoFormat>,
    pub min_rating: Option<i8>,
    pub search_text: Option<String>,
    /// Geographic bounding box `(min_lat, min_lon, max_lat, max_lon)` (SW corner to NE corner).
    /// When `min_lon > max_lon`, matches across the ±180° antimeridian.
    pub bbox: Option<(f64, f64, f64, f64)>,
    /// Radius search `(center_lat, center_lon, radius_m)` using R-Tree prefilter + exact Haversine.
    pub nearby: Option<(f64, f64, f64)>,
    pub sort_by: SortField,
    pub sort_desc: bool,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

/// Aggregated statistics for a catalog folder scope.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogStats {
    pub total_photos: usize,
    pub tagged_photos: usize,
    pub untagged_photos: usize,
    pub raw_photos: usize,
    pub with_sidecar: usize,
    pub rated_photos: usize,
    pub total_bytes: u64,
    pub earliest_taken_at_unix_ms: Option<i64>,
    pub latest_taken_at_unix_ms: Option<i64>,
    pub format_counts: BTreeMap<String, usize>,
}

/// Lightweight map marker projection queried directly from indexed SQL columns without JSON parsing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapPin {
    pub path: PathBuf,
    pub file_name: String,
    pub lat: f64,
    pub lon: f64,
    pub altitude_m: Option<f64>,
    pub heading_deg: Option<f64>,
    pub rating: Option<i8>,
}

/// Thread-safe persistent SQLite WAL + R-Tree catalog database.
pub struct CatalogDb {
    pub(crate) conn: Mutex<Connection>,
}

impl CatalogDb {
    /// Open (or create) a persistent catalog database at `path` with WAL + R-Tree tuning.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        configure_connection(&conn)?;
        init_schema(&conn)?;
        debug!(path = %path.display(), "Opened persistent CatalogDb");
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Open an in-memory catalog database (useful for tests or ephemeral sessions).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        configure_connection(&conn)?;
        init_schema(&conn)?;
        debug!("Opened in-memory CatalogDb");
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Compare disk `file_size` + `mtime_ns` against indexed rows for `root` in a single transaction
    /// using the covering index `idx_photos_dir_delta` so unchanged files require zero re-parsing.
    pub fn plan_folder_delta(
        &self,
        root: &Path,
        recursive: bool,
        disk_files: &[FileStat],
    ) -> Result<DeltaPlan> {
        #[derive(Clone, Copy)]
        enum EntryState {
            New,
            Unchanged,
            Modified,
        }

        let mut statuses = vec![EntryState::New; disk_files.len()];
        let mut disk_map: HashMap<Cow<'_, str>, usize> = HashMap::with_capacity(disk_files.len());
        for (idx, stat) in disk_files.iter().enumerate() {
            disk_map.entry(normalize_path_key(&stat.path)).or_insert(idx);
        }

        let mut removed_paths = Vec::new();
        let dir_bounds = dir_filter_bounds(root, recursive);

        {
            let mut conn = self.conn.lock();
            let tx = conn.transaction()?;

            let (sql, bind_values): (&str, Vec<Value>) = match &dir_bounds {
                DirFilterBounds::Exact(exact) => (
                    "SELECT path, file_size, mtime_ns FROM photos WHERE dir_path = ?1",
                    vec![Value::Text(exact.clone())],
                ),
                DirFilterBounds::RootRange { start, end } => (
                    "SELECT path, file_size, mtime_ns FROM photos WHERE dir_path >= ?1 AND dir_path < ?2",
                    vec![Value::Text(start.clone()), Value::Text(end.clone())],
                ),
                DirFilterBounds::Subtree { exact, start, end } => (
                    "SELECT path, file_size, mtime_ns FROM photos WHERE dir_path = ?1
                     UNION ALL
                     SELECT path, file_size, mtime_ns FROM photos WHERE dir_path >= ?2 AND dir_path < ?3",
                    vec![
                        Value::Text(exact.clone()),
                        Value::Text(start.clone()),
                        Value::Text(end.clone()),
                    ],
                ),
            };

            let mut stmt = tx.prepare_cached(sql)?;
            let mut rows = stmt.query(rusqlite::params_from_iter(bind_values.iter()))?;
            while let Some(row) = rows.next()? {
                let db_path = row.get_ref(0)?.as_str()?;
                let db_size = row.get_ref(1)?.as_i64()?;
                let db_mtime = row.get_ref(2)?.as_i64()?;

                if let Some(&idx) = disk_map.get(db_path) {
                    let stat = &disk_files[idx];
                    let size_i64 = i64::try_from(stat.file_size).unwrap_or(i64::MAX);
                    if db_size == size_i64 && db_mtime == stat.mtime_ns {
                        statuses[idx] = EntryState::Unchanged;
                    } else {
                        statuses[idx] = EntryState::Modified;
                    }
                } else {
                    removed_paths.push(PathBuf::from(db_path));
                }
            }
            drop(rows);
            drop(stmt);
            tx.commit()?;
        }

        let mut unchanged_paths = Vec::with_capacity(disk_files.len());
        let mut to_parse = Vec::new();
        for (stat, state) in disk_files.iter().zip(statuses) {
            match state {
                EntryState::Unchanged => unchanged_paths.push(stat.path.clone()),
                EntryState::New | EntryState::Modified => to_parse.push(stat.path.clone()),
            }
        }
        removed_paths.sort();

        trace!(
            root = %root.display(),
            recursive,
            unchanged = unchanged_paths.len(),
            to_parse = to_parse.len(),
            removed = removed_paths.len(),
            "Computed folder delta plan"
        );

        Ok(DeltaPlan {
            unchanged_paths,
            to_parse,
            removed_paths,
        })
    }

    /// Upsert a batch of `PhotoRecord`s in ONE transaction, keeping `photos` and `photos_rtree`
    /// strictly synchronized (including coordinate updates and cleared GPS removal from R-Tree).
    ///
    /// Pre-serializes `record_json`, `keywords_json`, normalized paths, and `search_text_lc`
    /// outside `conn.lock()` (in parallel via `rayon` for batches >= 64) to minimize write-lock time.
    pub fn upsert_photos(&self, photos: &[PhotoRecord]) -> Result<usize> {
        if photos.is_empty() {
            return Ok(0);
        }

        struct PreparedUpsert<'a> {
            photo: &'a PhotoRecord,
            norm_path: Cow<'a, str>,
            dir_path: String,
            file_size: i64,
            format: &'static str,
            has_sidecar: i64,
            valid_geo: Option<(f64, f64, Option<f64>, Option<f64>)>,
            keywords_json: String,
            search_text_lc: String,
            record_json: String,
        }

        fn prepare_one(photo: &PhotoRecord) -> Result<PreparedUpsert<'_>> {
            let norm_path = normalize_path_key(&photo.path);
            let dir_path = normalize_dir_of(&photo.path);
            let file_size = i64::try_from(photo.file_size).unwrap_or(i64::MAX);
            let format = photo.format.as_str();
            let has_sidecar = i64::from(photo.has_sidecar_xmp);

            let valid_geo = photo.geo.as_ref().and_then(|g| {
                if validate_coords(g.lat, g.lon).is_ok() {
                    Some((g.lat, g.lon, g.altitude_m, g.heading_deg))
                } else {
                    warn!(
                        path = %photo.path.display(),
                        lat = g.lat,
                        lon = g.lon,
                        "Skipping invalid GPS coordinates from spatial index"
                    );
                    None
                }
            });

            let keywords_json = serde_json::to_string(&photo.editorial.keywords)?;
            let search_text_lc = build_search_text_lc(photo);
            let record_json = serde_json::to_string(photo)?;

            Ok(PreparedUpsert {
                photo,
                norm_path,
                dir_path,
                file_size,
                format,
                has_sidecar,
                valid_geo,
                keywords_json,
                search_text_lc,
                record_json,
            })
        }

        let prepared: Vec<PreparedUpsert<'_>> = if photos.len() >= 64 {
            photos
                .par_iter()
                .map(prepare_one)
                .collect::<Result<Vec<_>>>()?
        } else {
            photos
                .iter()
                .map(prepare_one)
                .collect::<Result<Vec<_>>>()?
        };

        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;

        {
            let mut upsert_stmt = tx.prepare_cached(
                "INSERT INTO photos (
                    path, dir_path, file_name, file_size, mtime_ns, ctime_ns, format, has_sidecar,
                    taken_at, taken_at_unix_ms, has_gps, lat, lon, altitude_m, heading_deg,
                    city, state, country, country_code, sublocation,
                    camera_make, camera_model, rating, caption, keywords_json,
                    search_text_lc, record_json
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                    ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                    ?16, ?17, ?18, ?19, ?20,
                    ?21, ?22, ?23, ?24, ?25,
                    ?26, ?27
                )
                ON CONFLICT(path) DO UPDATE SET
                    dir_path         = excluded.dir_path,
                    file_name        = excluded.file_name,
                    file_size        = excluded.file_size,
                    mtime_ns         = excluded.mtime_ns,
                    ctime_ns         = excluded.ctime_ns,
                    format           = excluded.format,
                    has_sidecar      = excluded.has_sidecar,
                    taken_at         = excluded.taken_at,
                    taken_at_unix_ms = excluded.taken_at_unix_ms,
                    has_gps          = excluded.has_gps,
                    lat              = excluded.lat,
                    lon              = excluded.lon,
                    altitude_m       = excluded.altitude_m,
                    heading_deg      = excluded.heading_deg,
                    city             = excluded.city,
                    state            = excluded.state,
                    country          = excluded.country,
                    country_code     = excluded.country_code,
                    sublocation      = excluded.sublocation,
                    camera_make      = excluded.camera_make,
                    camera_model     = excluded.camera_model,
                    rating           = excluded.rating,
                    caption          = excluded.caption,
                    keywords_json    = excluded.keywords_json,
                    search_text_lc   = excluded.search_text_lc,
                    record_json      = excluded.record_json
                RETURNING id",
            )?;

            let mut rtree_upsert_stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO photos_rtree (id, min_lat, max_lat, min_lon, max_lon)
                 VALUES (?1, ?2, ?2, ?3, ?3)",
            )?;

            let mut rtree_delete_stmt =
                tx.prepare_cached("DELETE FROM photos_rtree WHERE id = ?1")?;

            for item in &prepared {
                let photo = item.photo;
                let has_gps = i64::from(item.valid_geo.is_some());
                let (lat, lon, altitude_m, heading_deg) = match item.valid_geo {
                    Some((lat, lon, alt, hdg)) => (Some(lat), Some(lon), alt, hdg),
                    None => (None, None, None, None),
                };

                let row_id: i64 = upsert_stmt.query_row(
                    params![
                        item.norm_path.as_ref(),
                        item.dir_path,
                        photo.file_name,
                        item.file_size,
                        photo.mtime_ns,
                        photo.ctime_ns,
                        item.format,
                        item.has_sidecar,
                        photo.taken_at,
                        photo.taken_at_unix_ms,
                        has_gps,
                        lat,
                        lon,
                        altitude_m,
                        heading_deg,
                        photo.location.city,
                        photo.location.state,
                        photo.location.country,
                        photo.location.country_code,
                        photo.location.sublocation,
                        photo.camera.make,
                        photo.camera.model,
                        photo.editorial.rating.map(i64::from),
                        photo.editorial.caption,
                        item.keywords_json,
                        item.search_text_lc,
                        item.record_json,
                    ],
                    |row| row.get(0),
                )?;

                if let Some((g_lat, g_lon, _, _)) = item.valid_geo {
                    rtree_upsert_stmt.execute(params![row_id, g_lat, g_lon])?;
                } else {
                    rtree_delete_stmt.execute(params![row_id])?;
                }
            }
        }

        tx.commit()?;
        debug!(count = photos.len(), "Upserted photo batch into CatalogDb");
        Ok(photos.len())
    }

    /// Remove paths from BOTH `photos` and `photos_rtree` in a single transaction.
    pub fn remove_paths(&self, paths: &[PathBuf]) -> Result<usize> {
        if paths.is_empty() {
            return Ok(0);
        }

        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut removed = 0usize;

        {
            let mut del_photo_stmt =
                tx.prepare_cached("DELETE FROM photos WHERE path = ?1 RETURNING id")?;
            let mut del_rtree_stmt =
                tx.prepare_cached("DELETE FROM photos_rtree WHERE id = ?1")?;

            for path in paths {
                let norm = normalize_path_key(path);
                if let Some(id) = del_photo_stmt
                    .query_row(params![norm.as_ref()], |row| row.get::<_, i64>(0))
                    .optional()?
                {
                    del_rtree_stmt.execute(params![id])?;
                    removed += 1;
                }
            }
        }

        tx.commit()?;
        debug!(requested = paths.len(), removed, "Removed paths from CatalogDb");
        Ok(removed)
    }

    /// Fetch a single `PhotoRecord` by path.
    pub fn get_photo(&self, path: &Path) -> Result<Option<PhotoRecord>> {
        let norm = normalize_path_key(path);
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("SELECT record_json FROM photos WHERE path = ?1")?;
        let json: Option<String> = stmt
            .query_row(params![norm.as_ref()], |row| row.get(0))
            .optional()?;
        match json {
            Some(s) => Ok(Some(serde_json::from_str(&s)?)),
            None => Ok(None),
        }
    }

    /// Fetch all indexed `PhotoRecord`s in `root` (and optionally subfolders) using ONE
    /// index-backed folder range scan and parallel `rayon` JSON deserialization outside the DB lock.
    pub fn get_folder_photos(&self, root: &Path, recursive: bool) -> Result<Vec<PhotoRecord>> {
        let dir_bounds = dir_filter_bounds(root, recursive);
        let (sql, bind_values): (&str, Vec<Value>) = match &dir_bounds {
            DirFilterBounds::Exact(exact) => (
                "SELECT record_json FROM photos WHERE dir_path = ?1",
                vec![Value::Text(exact.clone())],
            ),
            DirFilterBounds::RootRange { start, end } => (
                "SELECT record_json FROM photos WHERE dir_path >= ?1 AND dir_path < ?2",
                vec![Value::Text(start.clone()), Value::Text(end.clone())],
            ),
            DirFilterBounds::Subtree { exact, start, end } => (
                "SELECT record_json FROM photos WHERE dir_path = ?1
                 UNION ALL
                 SELECT record_json FROM photos WHERE dir_path >= ?2 AND dir_path < ?3",
                vec![
                    Value::Text(exact.clone()),
                    Value::Text(start.clone()),
                    Value::Text(end.clone()),
                ],
            ),
        };

        let raw_jsons: Vec<String> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(sql)?;
            let mut rows = stmt.query(rusqlite::params_from_iter(bind_values.iter()))?;
            let mut buf = Vec::new();
            while let Some(row) = rows.next()? {
                buf.push(row.get_ref(0)?.as_str()?.to_owned());
            }
            buf
        };

        deserialize_records_maybe_parallel(&raw_jsons)
    }

    /// Fetch multiple `PhotoRecord`s by paths in a single read transaction, preserving input order
    /// for all paths present in the catalog, with parallel `rayon` JSON deserialization.
    pub fn get_photos_by_paths(&self, paths: &[PathBuf]) -> Result<Vec<PhotoRecord>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let raw_jsons: Vec<String> = {
            let mut conn = self.conn.lock();
            let tx = conn.transaction()?;
            let mut buf = Vec::with_capacity(paths.len());
            {
                let mut stmt = tx.prepare_cached("SELECT record_json FROM photos WHERE path = ?1")?;
                for path in paths {
                    let norm = normalize_path_key(path);
                    if let Some(json) = stmt
                        .query_row(params![norm.as_ref()], |row| row.get::<_, String>(0))
                        .optional()?
                    {
                        buf.push(json);
                    }
                }
            }
            tx.commit()?;
            buf
        };

        deserialize_records_maybe_parallel(&raw_jsons)
    }

    /// Query photos matching multi-facet filters, Unicode text search, R-Tree bbox,
    /// and R-Tree + exact Haversine nearby radius, with sorting and pagination.
    pub fn query(&self, filter: &CatalogFilter) -> Result<Vec<PhotoRecord>> {
        let nearby = match filter.nearby {
            Some((lat, lon, radius_m)) => {
                let bounds = radius_prefilter_bounds(lat, lon, radius_m)?;
                Some((lat, lon, radius_m, bounds))
            }
            None => None,
        };

        let normalized_bbox = match filter.bbox {
            Some((lat_a, min_lon, lat_b, max_lon)) => {
                validate_coords(lat_a, min_lon)?;
                validate_coords(lat_b, max_lon)?;
                let (min_lat, max_lat) = if lat_a <= lat_b {
                    (lat_a, lat_b)
                } else {
                    (lat_b, lat_a)
                };
                Some((min_lat, min_lon, max_lat, max_lon))
            }
            None => None,
        };

        // Spatial filters require GPS coordinates; combining them with Untagged is always empty.
        if filter.gps_filter == GpsFilter::Untagged
            && (normalized_bbox.is_some() || nearby.is_some())
        {
            return Ok(Vec::new());
        }

        let use_rtree = normalized_bbox.is_some() || nearby.is_some();

        let mut sql = String::with_capacity(512);
        if nearby.is_some() {
            sql.push_str("SELECT p.lat, p.lon, p.record_json FROM photos p");
        } else {
            sql.push_str("SELECT p.record_json FROM photos p");
        }

        if use_rtree {
            sql.push_str(" INNER JOIN photos_rtree r ON r.id = p.id");
        }

        let mut conditions: Vec<String> = Vec::new();
        let mut params_vec: Vec<Value> = Vec::new();

        append_common_where(
            filter,
            normalized_bbox,
            nearby.map(|(_, _, _, b)| b),
            &mut conditions,
            &mut params_vec,
        );

        if !conditions.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&conditions.join(" AND "));
        }

        sql.push_str(" ORDER BY ");
        sql.push_str(order_by_clause(filter.sort_by, filter.sort_desc));

        // When `nearby` is active, LIMIT/OFFSET are enforced AFTER exact Haversine check in Rust
        // so rectangular R-Tree corner rejections never corrupt pagination counts.
        if nearby.is_none() {
            match (filter.limit, filter.offset) {
                (Some(limit), Some(offset)) => {
                    sql.push_str(" LIMIT ? OFFSET ?");
                    params_vec.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
                    params_vec.push(Value::Integer(i64::try_from(offset).unwrap_or(i64::MAX)));
                }
                (Some(limit), None) => {
                    sql.push_str(" LIMIT ?");
                    params_vec.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
                }
                (None, Some(offset)) => {
                    sql.push_str(" LIMIT -1 OFFSET ?");
                    params_vec.push(Value::Integer(i64::try_from(offset).unwrap_or(i64::MAX)));
                }
                (None, None) => {}
            }
        }

        let raw_jsons: Vec<String> = {
            let conn = self.conn.lock();
            let mut stmt = conn.prepare_cached(&sql)?;
            let mut rows = stmt.query(rusqlite::params_from_iter(params_vec.iter()))?;
            let mut buf = Vec::new();

            if let Some((center_lat, center_lon, radius_m, _)) = nearby {
                let mut skipped = 0usize;
                let offset = filter.offset.unwrap_or(0);
                let limit = filter.limit.unwrap_or(usize::MAX);

                while let Some(row) = rows.next()? {
                    let Some(lat) = row.get::<_, Option<f64>>(0)? else {
                        continue;
                    };
                    let Some(lon) = row.get::<_, Option<f64>>(1)? else {
                        continue;
                    };
                    if haversine_meters(center_lat, center_lon, lat, lon) > radius_m {
                        continue;
                    }
                    if skipped < offset {
                        skipped += 1;
                        continue;
                    }
                    if buf.len() >= limit {
                        break;
                    }
                    buf.push(row.get_ref(2)?.as_str()?.to_owned());
                }
            } else {
                while let Some(row) = rows.next()? {
                    buf.push(row.get_ref(0)?.as_str()?.to_owned());
                }
            }
            buf
        };

        deserialize_records_maybe_parallel(&raw_jsons)
    }

    /// Query lightweight map pins for all geotagged photos matching `filter`, avoiding `record_json`
    /// deserialization for instant 10,000+ pin rendering on WebGL2 maps.
    pub fn query_map_pins(&self, filter: &CatalogFilter) -> Result<Vec<MapPin>> {
        if filter.gps_filter == GpsFilter::Untagged {
            return Ok(Vec::new());
        }

        let nearby = match filter.nearby {
            Some((lat, lon, radius_m)) => {
                let bounds = radius_prefilter_bounds(lat, lon, radius_m)?;
                Some((lat, lon, radius_m, bounds))
            }
            None => None,
        };

        let normalized_bbox = match filter.bbox {
            Some((lat_a, min_lon, lat_b, max_lon)) => {
                validate_coords(lat_a, min_lon)?;
                validate_coords(lat_b, max_lon)?;
                let (min_lat, max_lat) = if lat_a <= lat_b {
                    (lat_a, lat_b)
                } else {
                    (lat_b, lat_a)
                };
                Some((min_lat, min_lon, max_lat, max_lon))
            }
            None => None,
        };

        let use_rtree = normalized_bbox.is_some() || nearby.is_some();
        let mut sql = String::with_capacity(512);
        sql.push_str(
            "SELECT p.path, p.file_name, p.lat, p.lon, p.altitude_m, p.heading_deg, p.rating \
             FROM photos p",
        );
        if use_rtree {
            sql.push_str(" INNER JOIN photos_rtree r ON r.id = p.id");
        }

        let mut conditions = vec!["p.has_gps = 1".to_owned()];
        let mut params_vec = Vec::new();
        append_common_where(
            filter,
            normalized_bbox,
            nearby.map(|(_, _, _, b)| b),
            &mut conditions,
            &mut params_vec,
        );

        sql.push_str(" WHERE ");
        sql.push_str(&conditions.join(" AND "));
        sql.push_str(" ORDER BY ");
        sql.push_str(order_by_clause(filter.sort_by, filter.sort_desc));

        if nearby.is_none() {
            match (filter.limit, filter.offset) {
                (Some(limit), Some(offset)) => {
                    sql.push_str(" LIMIT ? OFFSET ?");
                    params_vec.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
                    params_vec.push(Value::Integer(i64::try_from(offset).unwrap_or(i64::MAX)));
                }
                (Some(limit), None) => {
                    sql.push_str(" LIMIT ?");
                    params_vec.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
                }
                (None, Some(offset)) => {
                    sql.push_str(" LIMIT -1 OFFSET ?");
                    params_vec.push(Value::Integer(i64::try_from(offset).unwrap_or(i64::MAX)));
                }
                (None, None) => {}
            }
        }

        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(&sql)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(params_vec.iter()))?;
        let mut pins = Vec::new();

        let offset = if nearby.is_some() {
            filter.offset.unwrap_or(0)
        } else {
            0
        };
        let limit = if nearby.is_some() {
            filter.limit.unwrap_or(usize::MAX)
        } else {
            usize::MAX
        };
        let mut skipped = 0usize;

        while let Some(row) = rows.next()? {
            let (Some(lat), Some(lon)) =
                (row.get::<_, Option<f64>>(2)?, row.get::<_, Option<f64>>(3)?)
            else {
                continue;
            };
            if let Some((center_lat, center_lon, radius_m, _)) = nearby {
                if haversine_meters(center_lat, center_lon, lat, lon) > radius_m {
                    continue;
                }
                if skipped < offset {
                    skipped += 1;
                    continue;
                }
                if pins.len() >= limit {
                    break;
                }
            }
            let path = PathBuf::from(row.get_ref(0)?.as_str()?);
            let file_name = row.get_ref(1)?.as_str()?.to_owned();
            let altitude_m: Option<f64> = row.get(4)?;
            let heading_deg: Option<f64> = row.get(5)?;
            let rating: Option<i8> = row.get::<_, Option<i64>>(6)?.and_then(|v| i8::try_from(v).ok());
            pins.push(MapPin {
                path,
                file_name,
                lat,
                lon,
                altitude_m,
                heading_deg,
                rating,
            });
        }

        Ok(pins)
    }

    /// Count photos matching `filter` (ignoring `limit` and `offset`).
    pub fn count(&self, filter: &CatalogFilter) -> Result<usize> {
        let nearby = match filter.nearby {
            Some((lat, lon, radius_m)) => {
                let bounds = radius_prefilter_bounds(lat, lon, radius_m)?;
                Some((lat, lon, radius_m, bounds))
            }
            None => None,
        };

        let normalized_bbox = match filter.bbox {
            Some((lat_a, min_lon, lat_b, max_lon)) => {
                validate_coords(lat_a, min_lon)?;
                validate_coords(lat_b, max_lon)?;
                let (min_lat, max_lat) = if lat_a <= lat_b {
                    (lat_a, lat_b)
                } else {
                    (lat_b, lat_a)
                };
                Some((min_lat, min_lon, max_lat, max_lon))
            }
            None => None,
        };

        if filter.gps_filter == GpsFilter::Untagged
            && (normalized_bbox.is_some() || nearby.is_some())
        {
            return Ok(0);
        }

        let use_rtree = normalized_bbox.is_some() || nearby.is_some();
        let mut sql = String::with_capacity(384);
        if nearby.is_some() {
            sql.push_str("SELECT p.lat, p.lon FROM photos p");
        } else {
            sql.push_str("SELECT COUNT(*) FROM photos p");
        }

        if use_rtree {
            sql.push_str(" INNER JOIN photos_rtree r ON r.id = p.id");
        }

        let mut conditions = Vec::new();
        let mut params_vec = Vec::new();
        append_common_where(
            filter,
            normalized_bbox,
            nearby.map(|(_, _, _, b)| b),
            &mut conditions,
            &mut params_vec,
        );

        if !conditions.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&conditions.join(" AND "));
        }

        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(&sql)?;

        if let Some((center_lat, center_lon, radius_m, _)) = nearby {
            let mut rows = stmt.query(rusqlite::params_from_iter(params_vec.iter()))?;
            let mut count = 0usize;
            while let Some(row) = rows.next()? {
                let (Some(lat), Some(lon)) =
                    (row.get::<_, Option<f64>>(0)?, row.get::<_, Option<f64>>(1)?)
                else {
                    continue;
                };
                if haversine_meters(center_lat, center_lon, lat, lon) <= radius_m {
                    count += 1;
                }
            }
            Ok(count)
        } else {
            let count: i64 =
                stmt.query_row(rusqlite::params_from_iter(params_vec.iter()), |row| {
                    row.get(0)
                })?;
            Ok(usize::try_from(count).unwrap_or(0))
        }
    }

    /// Compute aggregated folder statistics (total, tagged/untagged, RAW, sidecar, bytes, formats)
    /// in a single consistent WAL read transaction.
    pub fn folder_stats(&self, root: &Path, recursive: bool) -> Result<CatalogStats> {
        let dir_bounds = dir_filter_bounds(root, recursive);
        let mut where_sql = String::new();
        let mut params_vec = Vec::new();
        append_dir_condition(&dir_bounds, "dir_path", &mut where_sql, &mut params_vec);

        let agg_sql = format!(
            "SELECT
                COUNT(*),
                COALESCE(SUM(CASE WHEN has_gps = 1 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN has_sidecar = 1 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN rating > 0 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(file_size), 0),
                MIN(taken_at_unix_ms),
                MAX(taken_at_unix_ms)
             FROM photos
             WHERE {where_sql}"
        );

        let fmt_sql = format!(
            "SELECT format, COUNT(*)
             FROM photos
             WHERE {where_sql}
             GROUP BY format"
        );

        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;

        let (
            total_photos,
            tagged_photos,
            with_sidecar,
            rated_photos,
            total_bytes,
            earliest_taken_at_unix_ms,
            latest_taken_at_unix_ms,
        ) = {
            let mut stmt = tx.prepare_cached(&agg_sql)?;
            stmt.query_row(rusqlite::params_from_iter(params_vec.iter()), |row| {
                let total: i64 = row.get(0)?;
                let tagged: i64 = row.get(1)?;
                let sidecar: i64 = row.get(2)?;
                let rated: i64 = row.get(3)?;
                let bytes: i64 = row.get(4)?;
                let earliest: Option<i64> = row.get(5)?;
                let latest: Option<i64> = row.get(6)?;
                Ok((
                    usize::try_from(total).unwrap_or(0),
                    usize::try_from(tagged).unwrap_or(0),
                    usize::try_from(sidecar).unwrap_or(0),
                    usize::try_from(rated).unwrap_or(0),
                    u64::try_from(bytes).unwrap_or(0),
                    earliest,
                    latest,
                ))
            })?
        };

        let mut format_counts = BTreeMap::new();
        let mut raw_photos = 0usize;
        {
            let mut stmt = tx.prepare_cached(&fmt_sql)?;
            let mut rows = stmt.query(rusqlite::params_from_iter(params_vec.iter()))?;
            while let Some(row) = rows.next()? {
                let fmt: String = row.get(0)?;
                let count = usize::try_from(row.get::<_, i64>(1)?).unwrap_or(0);
                if is_raw_format_str(&fmt) {
                    raw_photos += count;
                }
                format_counts.insert(fmt, count);
            }
        }

        tx.commit()?;

        Ok(CatalogStats {
            total_photos,
            tagged_photos,
            untagged_photos: total_photos.saturating_sub(tagged_photos),
            raw_photos,
            with_sidecar,
            rated_photos,
            total_bytes,
            earliest_taken_at_unix_ms,
            latest_taken_at_unix_ms,
            format_counts,
        })
    }

    /// Delete all indexed photos in `root` (and optionally subfolders) from both `photos` and `photos_rtree`.
    pub fn clear_folder(&self, root: &Path, recursive: bool) -> Result<usize> {
        let dir_bounds = dir_filter_bounds(root, recursive);
        let mut where_sql = String::new();
        let mut params_vec = Vec::new();
        append_dir_condition(&dir_bounds, "dir_path", &mut where_sql, &mut params_vec);

        let rtree_sql =
            format!("DELETE FROM photos_rtree WHERE id IN (SELECT id FROM photos WHERE {where_sql})");
        let photos_sql = format!("DELETE FROM photos WHERE {where_sql}");

        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute(&rtree_sql, rusqlite::params_from_iter(params_vec.iter()))?;
        let deleted = tx.execute(&photos_sql, rusqlite::params_from_iter(params_vec.iter()))?;
        tx.commit()?;
        Ok(deleted)
    }

    /// Wipe ALL cached photo records (`photos` + `photos_rtree`) and reclaim disk space with `VACUUM`,
    /// while explicitly preserving user `favorites`, `templates`, and `undo_batches`!
    pub fn clear_photo_cache(&self) -> Result<usize> {
        let mut conn = self.conn.lock();
        let deleted = {
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM photos_rtree", [])?;
            let count = tx.execute("DELETE FROM photos", [])?;
            tx.commit()?;
            count
        };
        conn.execute_batch("VACUUM;")?;
        Ok(deleted)
    }
}

fn deserialize_records_maybe_parallel(raw_jsons: &[String]) -> Result<Vec<PhotoRecord>> {
    if raw_jsons.len() >= 64 {
        raw_jsons
            .par_iter()
            .map(|s| Ok(serde_json::from_str(s)?))
            .collect()
    } else {
        raw_jsons
            .iter()
            .map(|s| Ok(serde_json::from_str(s)?))
            .collect()
    }
}

fn is_raw_format_str(fmt: &str) -> bool {
    matches!(
        fmt,
        "DNG" | "CR2" | "CR3" | "NEF" | "ARW" | "RAF" | "ORF" | "RW2" | "PEF" | "SR2"
    )
}

fn build_search_text_lc(photo: &PhotoRecord) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(16 + photo.editorial.keywords.len());
    parts.push(&photo.file_name);
    if let Some(ref s) = photo.location.sublocation {
        parts.push(s);
    }
    if let Some(ref s) = photo.location.city {
        parts.push(s);
    }
    if let Some(ref s) = photo.location.state {
        parts.push(s);
    }
    if let Some(ref s) = photo.location.country {
        parts.push(s);
    }
    if let Some(ref s) = photo.location.country_code {
        parts.push(s);
    }
    if let Some(ref s) = photo.camera.make {
        parts.push(s);
    }
    if let Some(ref s) = photo.camera.model {
        parts.push(s);
    }
    if let Some(ref s) = photo.camera.lens {
        parts.push(s);
    }
    if let Some(ref s) = photo.editorial.title {
        parts.push(s);
    }
    if let Some(ref s) = photo.editorial.caption {
        parts.push(s);
    }
    if let Some(ref s) = photo.taken_at {
        parts.push(s);
    }
    for kw in &photo.editorial.keywords {
        parts.push(kw);
    }
    for fk in &photo.editorial.foreign_keys {
        parts.push(fk);
    }

    let joined = parts.join(" ");
    joined.to_lowercase()
}

fn append_dir_condition(
    bounds: &DirFilterBounds,
    col: &str,
    out: &mut String,
    params_vec: &mut Vec<Value>,
) {
    match bounds {
        DirFilterBounds::Exact(exact) => {
            out.push_str(col);
            out.push_str(" = ?");
            params_vec.push(Value::Text(exact.clone()));
        }
        DirFilterBounds::RootRange { start, end } => {
            out.push('(');
            out.push_str(col);
            out.push_str(" >= ? AND ");
            out.push_str(col);
            out.push_str(" < ?)");
            params_vec.push(Value::Text(start.clone()));
            params_vec.push(Value::Text(end.clone()));
        }
        DirFilterBounds::Subtree { exact, start, end } => {
            out.push('(');
            out.push_str(col);
            out.push_str(" = ? OR (");
            out.push_str(col);
            out.push_str(" >= ? AND ");
            out.push_str(col);
            out.push_str(" < ?))");
            params_vec.push(Value::Text(exact.clone()));
            params_vec.push(Value::Text(start.clone()));
            params_vec.push(Value::Text(end.clone()));
        }
    }
}

fn append_common_where(
    filter: &CatalogFilter,
    bbox: Option<(f64, f64, f64, f64)>,
    nearby_bounds: Option<crate::path_util::RadiusBounds>,
    conditions: &mut Vec<String>,
    params_vec: &mut Vec<Value>,
) {
    if let Some(ref dir) = filter.dir_path {
        let bounds = dir_filter_bounds(dir, filter.recursive);
        let mut cond = String::new();
        append_dir_condition(&bounds, "p.dir_path", &mut cond, params_vec);
        conditions.push(cond);
    }

    match filter.gps_filter {
        GpsFilter::All => {}
        GpsFilter::Tagged => conditions.push("p.has_gps = 1".to_owned()),
        GpsFilter::Untagged => conditions.push("p.has_gps = 0".to_owned()),
    }

    if !filter.formats.is_empty() {
        let placeholders = vec!["?"; filter.formats.len()].join(", ");
        conditions.push(format!("p.format IN ({placeholders})"));
        for fmt in &filter.formats {
            params_vec.push(Value::Text(fmt.as_str().to_owned()));
        }
    }

    if let Some(min_rating) = filter.min_rating {
        if min_rating > 0 {
            conditions.push("p.rating >= ?".to_owned());
        } else {
            conditions.push("COALESCE(p.rating, 0) >= ?".to_owned());
        }
        params_vec.push(Value::Integer(i64::from(min_rating)));
    }

    if let Some(ref raw_search) = filter.search_text {
        for term in raw_search.split_whitespace() {
            let lowered = term.to_lowercase();
            if !lowered.is_empty() {
                conditions.push("instr(p.search_text_lc, ?) > 0".to_owned());
                params_vec.push(Value::Text(lowered));
            }
        }
    }

    if let Some((min_lat, min_lon, max_lat, max_lon)) = bbox {
        // R-Tree f32-padded coarse filter + exact f64 verification.
        conditions.push("r.max_lat >= ? AND r.min_lat <= ?".to_owned());
        params_vec.push(Value::Real((min_lat - RTREE_EPS_DEG).max(-90.0)));
        params_vec.push(Value::Real((max_lat + RTREE_EPS_DEG).min(90.0)));

        conditions.push("p.lat >= ? AND p.lat <= ?".to_owned());
        params_vec.push(Value::Real(min_lat));
        params_vec.push(Value::Real(max_lat));

        if min_lon <= max_lon {
            conditions.push("r.max_lon >= ? AND r.min_lon <= ?".to_owned());
            params_vec.push(Value::Real((min_lon - RTREE_EPS_DEG).max(-180.0)));
            params_vec.push(Value::Real((max_lon + RTREE_EPS_DEG).min(180.0)));

            conditions.push("p.lon >= ? AND p.lon <= ?".to_owned());
            params_vec.push(Value::Real(min_lon));
            params_vec.push(Value::Real(max_lon));
        } else {
            // Antimeridian crossing: [min_lon, 180] U [-180, max_lon]
            conditions.push("(r.max_lon >= ? OR r.min_lon <= ?)".to_owned());
            params_vec.push(Value::Real((min_lon - RTREE_EPS_DEG).max(-180.0)));
            params_vec.push(Value::Real((max_lon + RTREE_EPS_DEG).min(180.0)));

            conditions.push("(p.lon >= ? OR p.lon <= ?)".to_owned());
            params_vec.push(Value::Real(min_lon));
            params_vec.push(Value::Real(max_lon));
        }
    }

    if let Some(rb) = nearby_bounds {
        conditions.push("r.max_lat >= ? AND r.min_lat <= ?".to_owned());
        params_vec.push(Value::Real(rb.min_lat));
        params_vec.push(Value::Real(rb.max_lat));

        if let Some((min_lon, max_lon)) = rb.lon_range {
            if min_lon <= max_lon {
                conditions.push("r.max_lon >= ? AND r.min_lon <= ?".to_owned());
                params_vec.push(Value::Real(min_lon));
                params_vec.push(Value::Real(max_lon));
            } else {
                conditions.push("(r.max_lon >= ? OR r.min_lon <= ?)".to_owned());
                params_vec.push(Value::Real(min_lon));
                params_vec.push(Value::Real(max_lon));
            }
        }
    }
}

fn order_by_clause(sort_by: SortField, sort_desc: bool) -> &'static str {
    match (sort_by, sort_desc) {
        (SortField::FileName, false) => "p.file_name COLLATE NOCASE ASC, p.path ASC",
        (SortField::FileName, true) => "p.file_name COLLATE NOCASE DESC, p.path DESC",
        (SortField::TakenAt, false) => {
            "p.taken_at_unix_ms ASC NULLS LAST, p.file_name COLLATE NOCASE ASC"
        }
        (SortField::TakenAt, true) => {
            "p.taken_at_unix_ms DESC NULLS LAST, p.file_name COLLATE NOCASE ASC"
        }
        (SortField::FileSize, false) => "p.file_size ASC, p.file_name COLLATE NOCASE ASC",
        (SortField::FileSize, true) => "p.file_size DESC, p.file_name COLLATE NOCASE ASC",
        (SortField::City, false) => "p.city COLLATE NOCASE ASC NULLS LAST, p.file_name COLLATE NOCASE ASC",
        (SortField::City, true) => "p.city COLLATE NOCASE DESC NULLS LAST, p.file_name COLLATE NOCASE ASC",
        (SortField::Rating, false) => "p.rating ASC NULLS LAST, p.file_name COLLATE NOCASE ASC",
        (SortField::Rating, true) => "p.rating DESC NULLS LAST, p.file_name COLLATE NOCASE ASC",
    }
}
