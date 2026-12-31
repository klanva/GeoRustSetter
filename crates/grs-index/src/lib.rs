//! Persistent SQLite WAL + R-Tree catalog index for GeoRustSetter.
//!
//! Provides:
//! - Sub-millisecond warm folder reopen via `(file_size, mtime_ns)` delta planning.
//! - Synchronized `photos` + `photos_rtree` batched upserts and removals.
//! - Multi-facet filtering (folder/recursive, GPS tagged/untagged, format, min rating,
//!   Unicode/Cyrillic case-insensitive search, R-Tree viewport bbox, and R-Tree + exact
//!   Haversine nearby radius).
//! - Persistent CRUD for map favorites, metadata templates, and branching undo/redo history.

pub mod catalog;
pub mod error;
pub mod favorites;
pub mod history;
mod path_util;
pub mod schema;
pub mod templates;

pub use catalog::{
    CatalogDb, CatalogFilter, CatalogStats, DeltaPlan, FileStat, GpsFilter, MapPin, SortField,
};
pub use error::{IndexError, Result};
pub use favorites::{FavoriteLocation, NewFavoriteLocation};
pub use history::{HistoryStatus, UndoBatch, UndoEntry};
pub use path_util::haversine_meters;
pub use schema::{configure_connection, init_schema, PRAGMAS_SQL, SCHEMA_SQL};
pub use templates::MetadataTemplate;
