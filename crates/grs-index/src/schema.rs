use rusqlite::Connection;

use crate::error::Result;

/// Aggressive SQLite performance PRAGMAs for sub-millisecond reads and fast batched WAL writes.
pub const PRAGMAS_SQL: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA temp_store = MEMORY;
PRAGMA mmap_size = 268435456;
PRAGMA cache_size = -65536;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;
";

/// Persistent catalog, spatial R-Tree, favorites, metadata templates, and undo/redo schema.
pub const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS photos (
    id               INTEGER PRIMARY KEY,
    path             TEXT UNIQUE NOT NULL,
    dir_path         TEXT NOT NULL,
    file_name        TEXT NOT NULL,
    file_size        INTEGER NOT NULL,
    mtime_ns         INTEGER NOT NULL,
    ctime_ns         INTEGER,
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
);

CREATE VIRTUAL TABLE IF NOT EXISTS photos_rtree USING rtree(
    id,
    min_lat,
    max_lat,
    min_lon,
    max_lon
);

DROP INDEX IF EXISTS idx_photos_dir_path;
CREATE INDEX IF NOT EXISTS idx_photos_dir_delta ON photos(dir_path, path, file_size, mtime_ns);
CREATE INDEX IF NOT EXISTS idx_photos_has_gps ON photos(has_gps);
CREATE INDEX IF NOT EXISTS idx_photos_taken_at_unix_ms ON photos(taken_at_unix_ms);
CREATE INDEX IF NOT EXISTS idx_photos_format ON photos(format);
CREATE INDEX IF NOT EXISTS idx_photos_rating ON photos(rating);
CREATE INDEX IF NOT EXISTS idx_photos_country_city ON photos(country_code, city);

CREATE TABLE IF NOT EXISTS favorites (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    name         TEXT NOT NULL,
    lat          REAL NOT NULL,
    lon          REAL NOT NULL,
    altitude_m   REAL,
    radius_m     REAL NOT NULL DEFAULT 500.0,
    sublocation  TEXT,
    city         TEXT,
    state        TEXT,
    country      TEXT,
    country_code TEXT
);

CREATE INDEX IF NOT EXISTS idx_favorites_name ON favorites(name COLLATE NOCASE);

CREATE TABLE IF NOT EXISTS templates (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL,
    patch_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_templates_name ON templates(name COLLATE NOCASE);

CREATE TABLE IF NOT EXISTS undo_batches (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    label        TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    entries_json TEXT NOT NULL,
    undone       INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_undo_batches_undone_id ON undo_batches(undone, id);
";

/// Apply WAL, mmap, memory cache, temp store, and foreign-key pragmas to a SQLite connection.
pub fn configure_connection(conn: &Connection) -> Result<()> {
    conn.execute_batch(PRAGMAS_SQL)?;
    Ok(())
}

/// Initialize all tables, R-Tree virtual table, indexes, and idempotent schema migrations.
pub fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(SCHEMA_SQL)?;
    migrate_schema(conn)?;
    Ok(())
}

/// Idempotent schema migration for existing v0.1.0 databases.
pub fn migrate_schema(conn: &Connection) -> Result<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(photos)")?;
    let mut has_ctime_ns = false;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let col_name: String = row.get(1)?;
        if col_name == "ctime_ns" {
            has_ctime_ns = true;
            break;
        }
    }
    drop(rows);
    drop(stmt);

    if !has_ctime_ns {
        conn.execute_batch("ALTER TABLE photos ADD COLUMN ctime_ns INTEGER;")?;
    }
    Ok(())
}
