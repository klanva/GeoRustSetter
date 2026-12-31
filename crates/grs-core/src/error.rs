use thiserror::Error;

#[derive(Debug, Error)]
pub enum GrsError {
    #[error("I/O error on {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("Unsupported file format: {0}")]
    UnsupportedFormat(String),
    #[error("Malformed image or metadata header in {path}: {reason}")]
    MalformedMetadata { path: String, reason: String },
    #[error("Invalid GPS coordinates: lat={lat}, lon={lon}")]
    InvalidCoordinates { lat: f64, lon: f64 },
    #[error("ExifTool error: {0}")]
    ExifTool(String),
    #[error("Internal error: {0}")]
    Other(String),
}

pub type GrsResult<T> = Result<T, GrsError>;
