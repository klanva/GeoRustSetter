//! `grs-thumb`: 12-thread SIMD thumbnail & zero-demosaic RAW preview pipeline + `redb` cache.

pub mod cache;
pub mod decode;
pub mod error;
pub mod extract;
pub mod pipeline;

pub use cache::{
    compute_cache_key, normalize_path_lexical, CacheKey, CacheStats, DEFAULT_RAM_CACHE_BYTES,
};
pub use decode::{apply_orientation_rgb8, decode_resize_orient_encode_jpeg, fit_dimensions};
pub use error::{Result, ThumbError};
pub use extract::{
    extract_image_source_with_ffmpeg, is_valid_passthrough_jpeg, parse_jpeg_dimensions,
    ExtractedImage, ExtractionStage,
};
pub use pipeline::{
    generate_uncached, generate_uncached_with_ffmpeg, ThumbEngine, ThumbOrigin, ThumbStats,
    ThumbVariant,
};
