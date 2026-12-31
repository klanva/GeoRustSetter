use thiserror::Error;

/// Errors returned by the `grs-thumb` thumbnail and preview pipeline.
#[derive(Debug, Error)]
pub enum ThumbError {
    #[error("I/O error on {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("Empty or truncated image file: {path}")]
    EmptyFile { path: String },

    #[error("Unsupported or unrecognized image format for {path}: {reason}")]
    UnsupportedFormat { path: String, reason: String },

    #[error("Failed to decode image {path}: {reason}")]
    Decode { path: String, reason: String },

    #[error("Failed to resize image {path}: {reason}")]
    Resize { path: String, reason: String },

    #[error("Failed to encode thumbnail JPEG: {0}")]
    Encode(String),

    #[error("Thumbnail cache error: {0}")]
    Cache(String),
}

pub type Result<T> = std::result::Result<T, ThumbError>;

impl ThumbError {
    pub(crate) fn io(path: &std::path::Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.display().to_string(),
            source,
        }
    }
}
