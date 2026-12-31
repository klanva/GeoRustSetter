pub mod buddy;
pub mod cameras;
pub mod error;
pub mod exiftool_pool;
pub mod iptc;
pub mod jpeg_writer;
pub mod model;
pub mod mp4_writer;
pub mod png_writer;
pub mod scanner;
pub mod timestamps;
pub mod writer;
pub mod xmp;

pub use buddy::{
    sync_buddy_files, sync_buddy_files_with_exiftool, BuddyPair, BuddySyncDirection,
    BuddySyncOptions, BuddySyncReport,
};
pub use cameras::{lookup_crop_factor, CameraDb};
pub use error::{classify_write_error, FileWriteFailure, GrsError, GrsResult, WriteErrorKind};
pub use exiftool_pool::{
    discover_exiftool, discover_exiftool_in, ExifToolOutput, ExifToolPool, ExifToolPoolConfig,
};
pub use iptc::{build_app13_payload, parse_app13, parse_iptc_iim, serialize_iptc_iim, IptcData};
pub use jpeg_writer::{
    extract_jpeg_entropy_slice, read_jpeg_exif_app1_len, write_jpeg_metadata, JpegWriteResult,
};
pub use model::*;
pub use mp4_writer::{
    format_iso6709_gps, parse_iso6709_gps, read_mp4_metadata, write_mp4_metadata, Mp4Metadata,
    Mp4WriteResult, MP4_XMP_UUID,
};
pub use png_writer::{extract_png_idat_bytes, write_png_metadata, PngWriteResult};
pub use scanner::{
    read_all_tags, read_photo_metadata, read_photo_metadata_with_known_sidecars, scan_directory,
    sidecar_lookup_key,
};
pub use timestamps::{
    metadata_ctime_ns, metadata_mtime_ns, retry_on_sharing_violation, system_time_to_unix_ns,
    FileTimestamps,
};
pub use writer::{apply_metadata_batch, apply_metadata_one, apply_patch_to_record};
pub use xmp::{
    format_xmp_coordinate, parse_xmp, parse_xmp_coordinate, read_xmp_sidecar, serialize_xmp,
    serialize_xmp_exact_len, write_xmp_sidecar, write_xmp_sidecar_with_policy, XmpData,
    DEFAULT_EMBEDDED_XMP_PADDING,
};

#[cfg(test)]
mod tests;
