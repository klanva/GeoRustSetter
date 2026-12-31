use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Supported photo and metadata container formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PhotoFormat {
    Jpeg,
    Tiff,
    Dng,
    Cr2,
    Cr3,
    Nef,
    Arw,
    Raf,
    Orf,
    Rw2,
    Pef,
    Sr2,
    Heic,
    Avif,
    Png,
    Webp,
    Mp4,
    Mov,
    Other,
}

impl PhotoFormat {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "jpg" | "jpeg" | "jpe" => Some(Self::Jpeg),
            "tif" | "tiff" => Some(Self::Tiff),
            "dng" => Some(Self::Dng),
            "cr2" | "crw" => Some(Self::Cr2),
            "cr3" => Some(Self::Cr3),
            "nef" | "nrw" => Some(Self::Nef),
            "arw" | "srf" => Some(Self::Arw),
            "sr2" => Some(Self::Sr2),
            "raf" => Some(Self::Raf),
            "orf" => Some(Self::Orf),
            "rw2" | "rwl" => Some(Self::Rw2),
            "pef" => Some(Self::Pef),
            "heic" | "heif" => Some(Self::Heic),
            "avif" => Some(Self::Avif),
            "png" => Some(Self::Png),
            "webp" => Some(Self::Webp),
            "mp4" | "m4v" => Some(Self::Mp4),
            "mov" => Some(Self::Mov),
            _ => None,
        }
    }

    pub fn is_raw(self) -> bool {
        matches!(
            self,
            Self::Dng
                | Self::Cr2
                | Self::Cr3
                | Self::Nef
                | Self::Arw
                | Self::Raf
                | Self::Orf
                | Self::Rw2
                | Self::Pef
                | Self::Sr2
        )
    }

    pub fn is_proprietary_raw(self) -> bool {
        self.is_raw() && self != Self::Dng
    }

    pub fn is_jpeg(self) -> bool {
        self == Self::Jpeg
    }

    pub fn is_png(self) -> bool {
        self == Self::Png
    }

    pub fn is_video(self) -> bool {
        matches!(self, Self::Mp4 | Self::Mov)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Tiff => "TIFF",
            Self::Dng => "DNG",
            Self::Cr2 => "CR2",
            Self::Cr3 => "CR3",
            Self::Nef => "NEF",
            Self::Arw => "ARW",
            Self::Raf => "RAF",
            Self::Orf => "ORF",
            Self::Rw2 => "RW2",
            Self::Pef => "PEF",
            Self::Sr2 => "SR2",
            Self::Heic => "HEIC",
            Self::Avif => "AVIF",
            Self::Png => "PNG",
            Self::Webp => "WEBP",
            Self::Mp4 => "MP4",
            Self::Mov => "MOV",
            Self::Other => "OTHER",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum HeadingRef {
    #[default]
    TrueNorth,
    MagneticNorth,
}

impl HeadingRef {
    pub fn as_exif_str(self) -> &'static str {
        match self {
            Self::TrueNorth => "T",
            Self::MagneticNorth => "M",
        }
    }
}

/// Geographic coordinates, altitude, camera direction and LookAt target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct GeoPoint {
    pub lat: f64,
    pub lon: f64,
    pub altitude_m: Option<f64>,
    pub heading_deg: Option<f64>,
    pub heading_ref: Option<HeadingRef>,
    pub dest_lat: Option<f64>,
    pub dest_lon: Option<f64>,
    pub gps_timestamp_utc: Option<String>,
}

/// IPTC Core + XMP location hierarchy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LocationInfo {
    pub sublocation: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub country: Option<String>,
    pub country_code: Option<String>,
}

impl LocationInfo {
    pub fn is_empty(&self) -> bool {
        self.sublocation.is_none()
            && self.city.is_none()
            && self.state.is_none()
            && self.country.is_none()
            && self.country_code.is_none()
    }
}

/// Camera optical & exposure metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CameraInfo {
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    pub focal_length_mm: Option<f32>,
    pub focal_length_35mm: Option<f32>,
    pub crop_factor: Option<f32>,
    pub aperture: Option<f32>,
    pub shutter: Option<String>,
    pub iso: Option<u32>,
    pub orientation: u16,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl CameraInfo {
    /// Horizontal field of view in degrees for map heading cone rendering.
    pub fn horizontal_fov_deg(&self) -> Option<f32> {
        let fl_35 = self.focal_length_35mm.or_else(|| {
            let fl = self.focal_length_mm?;
            let crop = self.crop_factor.unwrap_or(1.0);
            Some(fl * crop)
        })?;
        if fl_35 <= 0.1 {
            return None;
        }
        // 36mm full-frame sensor width
        Some(2.0 * (18.0_f32 / fl_35).atan().to_degrees())
    }

    /// Orientation-corrected pixel dimensions `(width, height)`, swapping axes for EXIF
    /// orientations `5..=8` (90°/270° rotated frames).
    pub fn effective_dimensions(&self) -> Option<(u32, u32)> {
        let (w, h) = (self.width?, self.height?);
        if w == 0 || h == 0 {
            return None;
        }
        if (5..=8).contains(&self.orientation) {
            Some((h, w))
        } else {
            Some((w, h))
        }
    }

    /// Image resolution in megapixels (`width * height / 1_000_000`).
    pub fn megapixels(&self) -> Option<f32> {
        let (w, h) = self.effective_dimensions()?;
        let px = (w as f64) * (h as f64);
        Some((px / 1_000_000.0) as f32)
    }
}

/// Editorial / DAM metadata including GeoSetter XMP foreign keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct EditorialInfo {
    pub title: Option<String>,
    pub caption: Option<String>,
    pub keywords: Vec<String>,
    pub rating: Option<i8>,
    pub foreign_keys: Vec<String>,
}

fn default_true() -> bool {
    true
}

/// Complete scanned metadata record for one photo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhotoRecord {
    pub path: PathBuf,
    pub file_name: String,
    pub file_size: u64,
    pub mtime_ns: i64,
    #[serde(default)]
    pub ctime_ns: Option<i64>,
    #[serde(default = "default_true")]
    pub metadata_loaded: bool,
    pub format: PhotoFormat,
    pub has_sidecar_xmp: bool,
    pub sidecar_path: Option<PathBuf>,
    pub taken_at: Option<String>,
    pub taken_at_unix_ms: Option<i64>,
    pub tz_offset: Option<String>,
    pub geo: Option<GeoPoint>,
    pub location: LocationInfo,
    pub camera: CameraInfo,
    pub editorial: EditorialInfo,
    pub parse_warning: Option<String>,
}

impl PhotoRecord {
    /// Construct an instant Phase-1 skeleton record purely from directory walk metadata
    /// (zero file opens; `metadata_loaded == false`).
    pub fn skeleton_from_stat(
        path: PathBuf,
        file_size: u64,
        mtime_ns: i64,
        ctime_ns: Option<i64>,
        format: PhotoFormat,
    ) -> Self {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self {
            path,
            file_name,
            file_size,
            mtime_ns,
            ctime_ns,
            metadata_loaded: false,
            format,
            has_sidecar_xmp: false,
            sidecar_path: None,
            taken_at: None,
            taken_at_unix_ms: None,
            tz_offset: None,
            geo: None,
            location: LocationInfo::default(),
            camera: CameraInfo {
                orientation: 1,
                ..Default::default()
            },
            editorial: EditorialInfo::default(),
            parse_warning: None,
        }
    }
}

/// Tri-state field patch for batch edits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "op", content = "value", rename_all = "snake_case")]
pub enum FieldPatch<T> {
    #[default]
    Unchanged,
    Set(T),
    Clear,
}

impl<T> FieldPatch<T> {
    pub fn apply_to(self, slot: &mut Option<T>) {
        match self {
            Self::Unchanged => {}
            Self::Set(v) => *slot = Some(v),
            Self::Clear => *slot = None,
        }
    }
}

/// Partial metadata update applied to one or many photos.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MetadataPatch {
    pub lat: FieldPatch<f64>,
    pub lon: FieldPatch<f64>,
    pub altitude_m: FieldPatch<f64>,
    pub heading_deg: FieldPatch<f64>,
    pub heading_ref: FieldPatch<HeadingRef>,
    pub dest_lat: FieldPatch<f64>,
    pub dest_lon: FieldPatch<f64>,
    pub sublocation: FieldPatch<String>,
    pub city: FieldPatch<String>,
    pub state: FieldPatch<String>,
    pub country: FieldPatch<String>,
    pub country_code: FieldPatch<String>,
    pub caption: FieldPatch<String>,
    pub title: FieldPatch<String>,
    pub rating: FieldPatch<i8>,
    pub keywords_replace: Option<Vec<String>>,
    pub keywords_add: Vec<String>,
    pub keywords_remove: Vec<String>,
    #[serde(default)]
    pub foreign_keys_replace: Option<Vec<String>>,
    pub foreign_keys_add: Vec<String>,
    pub date_shift_secs: Option<i64>,
    pub tz_offset: FieldPatch<String>,
}

impl MetadataPatch {
    pub fn clear_geo() -> Self {
        Self {
            lat: FieldPatch::Clear,
            lon: FieldPatch::Clear,
            altitude_m: FieldPatch::Clear,
            heading_deg: FieldPatch::Clear,
            dest_lat: FieldPatch::Clear,
            dest_lon: FieldPatch::Clear,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum JpegWriteMode {
    /// Lossless APP1/APP13 segment splice (0% pixel re-encoding, atomic replace).
    #[default]
    SurgicalSegmentSplice,
    /// In-place XMP packet overwrite when new XMP fits existing padding; falls back to splice.
    InPlaceXmpIfFits,
    /// Delegate write to persistent ExifTool pool.
    ExifToolFallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RawWriteMode {
    /// Write/update `<stem>.xmp` sidecar in pure Rust (<1 ms, 0% risk to RAW).
    #[default]
    XmpSidecar,
    /// Embed directly into RAW/DNG via persistent ExifTool `-stay_open` worker pool.
    ExifToolEmbedded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WritePolicy {
    pub jpeg_mode: JpegWriteMode,
    pub raw_mode: RawWriteMode,
    pub dng_use_sidecar: bool,
    #[serde(default = "default_true")]
    pub preserve_mtime: bool,
    #[serde(default = "default_true")]
    pub preserve_ctime: bool,
    pub create_backup: bool,
    pub write_dual_iptc_xmp: bool,
    pub iptc_utf8: bool,
    pub auto_add_location_to_keywords: bool,
    pub copy_taken_to_all_dates: bool,
}

impl Default for WritePolicy {
    fn default() -> Self {
        Self {
            jpeg_mode: JpegWriteMode::SurgicalSegmentSplice,
            raw_mode: RawWriteMode::XmpSidecar,
            dng_use_sidecar: true,
            preserve_mtime: true,
            preserve_ctime: true,
            create_backup: false,
            write_dual_iptc_xmp: true,
            iptc_utf8: true,
            auto_add_location_to_keywords: false,
            copy_taken_to_all_dates: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetadataWriteJob {
    pub path: PathBuf,
    pub patch: MetadataPatch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileWriteOutcome {
    pub path: PathBuf,
    pub target_written: PathBuf,
    pub used_sidecar: bool,
    pub bytes_written: u64,
    pub elapsed_us: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BatchWriteReport {
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub total_bytes_written: u64,
    pub wall_ms: u64,
    pub outcomes: Vec<FileWriteOutcome>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanProgress {
    pub scanned: usize,
    pub total: usize,
    pub current_file: String,
}

/// Single flattened metadata tag entry for full ImageInfo inspection panels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawTagEntry {
    pub group: String,
    pub tag: String,
    pub value: String,
}

/// Canonical sidecar path `<photo>.xmp` (Adobe/GeoSetter convention: `IMG_0001.CR3` -> `IMG_0001.xmp`).
pub fn sidecar_xmp_path(photo_path: &Path) -> PathBuf {
    photo_path.with_extension("xmp")
}
