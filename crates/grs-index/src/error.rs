use thiserror::Error;

/// Errors returned by `grs-index` catalog, favorites, template, and history operations.
#[derive(Debug, Error)]
pub enum IndexError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("SQLite column decoding error: {0}")]
    FromSql(#[from] rusqlite::types::FromSqlError),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Invalid geographic coordinates: lat={lat}, lon={lon}")]
    InvalidCoordinates { lat: f64, lon: f64 },

    #[error("Invalid search radius in meters: {0}")]
    InvalidRadius(f64),

    #[error("Invalid path: {0}")]
    InvalidPath(String),

    #[error("{entity} with id={id} not found")]
    NotFound { entity: &'static str, id: i64 },
}

pub type Result<T> = std::result::Result<T, IndexError>;
