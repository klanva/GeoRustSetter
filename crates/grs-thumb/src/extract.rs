use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use grs_core::PhotoFormat;
use memmap2::Mmap;
use rawler::decoders::RawDecodeParams;
use rawler::rawsource::RawSource;
use serde::{Deserialize, Serialize};

use crate::decode::dynamic_image_to_rgb8;
use crate::error::{Result, ThumbError};
use crate::pipeline::ThumbVariant;

/// Maximum number of bytes peeked from the beginning of a JPEG file during Stage 1.
pub const JPEG_HEADER_PEEK_BYTES: usize = 128 * 1024;

/// Minimum long-edge dimension (px) for an EXIF IFD1 thumbnail to satisfy `ThumbVariant::Grid`.
pub const MIN_IFD1_GRID_LONG_EDGE: u32 = 160;

/// Threshold above which Stage 3 full JPEG reads use zero-copy `memmap2::Mmap` instead of heap `Vec`.
const MMAP_JPEG_THRESHOLD_BYTES: u64 = 1024 * 1024;

/// Maximum embedded cover-art size extracted from an MP4/MOV `covr` atom (32 MiB safety guard).
const MAX_MP4_COVR_BYTES: u64 = 32 * 1024 * 1024;

/// Maximum embedded preview size we will read from a RAW/TIFF container (64 MiB safety guard).
const MAX_EMBEDDED_PREVIEW_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum number of IFDs traversed per TIFF file (cycle/DoS guard).
const MAX_TIFF_IFDS: usize = 64;

/// Maximum number of entries allowed in a single TIFF IFD (corruption guard).
const MAX_IFD_ENTRIES: usize = 4096;

/// Which extraction stage produced the image data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionStage {
    /// Stage 1: Sub-millisecond EXIF IFD1 JPEG thumbnail peek (<=128 KB read).
    JpegIfd1,
    /// Stage 2: Embedded JPEG/preview extracted from RAW/DNG/TIFF/CR3/RAF without demosaicing.
    RawPreview,
    /// Stage 3: Full image decode fallback.
    FullDecode,
}

/// Output of the extraction stage before SIMD decode, resize, and orientation normalization.
#[derive(Debug)]
pub enum ExtractedImage {
    /// Encoded JPEG bytes ready for `zune-jpeg` SIMD decoding.
    Jpeg {
        bytes: Vec<u8>,
        orientation: u16,
        stage: ExtractionStage,
    },
    /// Memory-mapped large JPEG (> 1 MiB) for zero-copy `zune-jpeg` SIMD decoding.
    JpegMmap {
        mmap: Mmap,
        orientation: u16,
        stage: ExtractionStage,
    },
    /// Already-decoded packed RGB8 pixels (e.g. from `rawler` preview/fallback or video card).
    Rgb8 {
        width: u32,
        height: u32,
        pixels: Vec<u8>,
        orientation: u16,
        stage: ExtractionStage,
    },
    /// Non-JPEG file that should be decoded directly via the `image` crate (PNG/WebP/plain TIFF).
    FileFallback {
        orientation: u16,
        stage: ExtractionStage,
    },
}

impl ExtractedImage {
    pub fn stage(&self) -> ExtractionStage {
        match self {
            Self::Jpeg { stage, .. }
            | Self::JpegMmap { stage, .. }
            | Self::Rgb8 { stage, .. }
            | Self::FileFallback { stage, .. } => *stage,
        }
    }
}

/// Extract the fastest acceptable image source for `path` and `variant`.
///
/// - Stage 1 (JPEG): Peeks at most 128 KB for an EXIF IFD1 thumbnail when sufficient.
/// - Stage 2 (RAW/DNG/TIFF/CR3/RAF): Seeks directly to the best embedded JPEG preview without
///   reading sensor data or demosaicing, with `rawler` fallback for proprietary layouts.
/// - Stage 3: Returns full JPEG bytes or signals full decode fallback for PNG/WebP/plain TIFF.
pub fn extract_image_source(path: &Path, variant: ThumbVariant) -> Result<ExtractedImage> {
    extract_image_source_with_ffmpeg(path, variant, None)
}

/// Same as [`extract_image_source`], optionally invoking `ffmpeg` for MP4/MOV video frames.
pub fn extract_image_source_with_ffmpeg(
    path: &Path,
    variant: ThumbVariant,
    ffmpeg_path: Option<&Path>,
) -> Result<ExtractedImage> {
    let mut file = File::open(path).map_err(|e| ThumbError::io(path, e))?;
    let file_len = file
        .metadata()
        .map_err(|e| ThumbError::io(path, e))?
        .len();
    if file_len == 0 {
        return Err(ThumbError::EmptyFile {
            path: path.display().to_string(),
        });
    }

    let format_hint = PhotoFormat::from_path(path);

    // Sniff magic bytes (first 16 bytes) without consuming the whole file.
    let mut magic = [0u8; 16];
    let magic_read = read_up_to(&mut file, &mut magic).map_err(|e| ThumbError::io(path, e))?;
    let magic_slice = &magic[..magic_read];

    // Stage 1 / Stage 3 for JPEG files (either by magic or extension).
    if is_jpeg_magic(magic_slice) {
        return extract_jpeg(path, &mut file, file_len, magic_slice, variant);
    }

    // Stage 2a: Direct zero-demosaic header scanner for RAF, CR3/ISOBMFF, and TIFF-based RAW/DNG/TIFF.
    if is_raf_magic(magic_slice) {
        if let Some(extracted) = scan_raf_preview(&mut file, file_len) {
            return Ok(extracted);
        }
        return extract_via_rawler(path, variant);
    }

    if is_cr3_isobmff_magic(magic_slice) {
        if let Some(direct) = scan_cr3_isobmff_preview(&mut file, file_len) {
            // For Preview (1920px), if direct PRVW/THMB is tiny (<640px), give rawler a chance to fetch full_image.
            let long_edge = direct.dims.map(|(w, h)| w.max(h)).unwrap_or(0);
            if variant != ThumbVariant::Preview || long_edge >= 640 {
                return Ok(ExtractedImage::Jpeg {
                    bytes: direct.jpeg_bytes,
                    orientation: direct.orientation,
                    stage: ExtractionStage::RawPreview,
                });
            }
            if let Ok(from_rawler) = extract_via_rawler(path, variant) {
                return Ok(from_rawler);
            }
            return Ok(ExtractedImage::Jpeg {
                bytes: direct.jpeg_bytes,
                orientation: direct.orientation,
                stage: ExtractionStage::RawPreview,
            });
        }
        return extract_via_rawler(path, variant);
    }

    if is_tiff_like_magic(magic_slice) {
        let (preview, root_orientation) = scan_tiff_preview(&mut file, file_len, variant);
        if let Some((bytes, orientation)) = preview {
            return Ok(ExtractedImage::Jpeg {
                bytes,
                orientation,
                stage: ExtractionStage::RawPreview,
            });
        }

        // For proprietary RAW or DNG without a directly discoverable TIFF JPEG preview, try rawler.
        let is_raw = format_hint.is_some_and(PhotoFormat::is_raw)
            || is_olympus_orf_magic(magic_slice)
            || is_panasonic_rw2_magic(magic_slice);
        if is_raw {
            if let Ok(from_rawler) = extract_via_rawler(path, variant) {
                return Ok(from_rawler);
            }
        }

        // Plain TIFF (or DNG whose IFD0 is a standard image decodable by `image`): fall through to Stage 3.
        if matches!(format_hint, Some(PhotoFormat::Tiff | PhotoFormat::Dng) | None) {
            return Ok(ExtractedImage::FileFallback {
                orientation: root_orientation,
                stage: ExtractionStage::FullDecode,
            });
        }

        return Err(ThumbError::Decode {
            path: path.display().to_string(),
            reason: "No embedded preview or decodable image found in RAW/TIFF container".into(),
        });
    }

    // PNG / WebP direct Stage 3 fallback (with optional EXIF orientation sniff).
    if is_png_magic(magic_slice) || is_webp_magic(magic_slice) {
        let orientation = sniff_non_jpeg_orientation(&mut file, file_len, magic_slice);
        return Ok(ExtractedImage::FileFallback {
            orientation,
            stage: ExtractionStage::FullDecode,
        });
    }

    // MP4 / MOV / M4V: extract embedded QuickTime `covr` JPEG/PNG atom (O(1) mdat skip),
    // then optional `ffmpeg` frame grab, falling back to a crisp 320x200 Darkroom video card!
    if is_mp4_mov_magic(magic_slice, is_mp4_mov_extension(path)) {
        if let Some(cover) = scan_mp4_covr_preview(&mut file, file_len, path) {
            return Ok(cover);
        }
        if let Some(ff) = ffmpeg_path {
            if let Some(frame_jpeg) = extract_video_frame_via_ffmpeg(ff, path, variant) {
                return Ok(ExtractedImage::Jpeg {
                    bytes: frame_jpeg,
                    orientation: 1,
                    stage: ExtractionStage::RawPreview,
                });
            }
        }
        let (width, height, pixels) = render_video_card_rgb8();
        return Ok(ExtractedImage::Rgb8 {
            width,
            height,
            pixels,
            orientation: 1,
            stage: ExtractionStage::FullDecode,
        });
    }

    // Other proprietary RAWs with custom headers (e.g., X3F, MRW, CRW, IIQ) -> rawler fallback.
    if format_hint.is_some_and(PhotoFormat::is_raw) {
        return extract_via_rawler(path, variant);
    }

    // Last resort: if extension hints a standard image format, let Stage 3 validate/fail cleanly.
    if matches!(
        format_hint,
        Some(PhotoFormat::Png | PhotoFormat::Webp | PhotoFormat::Tiff | PhotoFormat::Jpeg)
    ) {
        return Ok(ExtractedImage::FileFallback {
            orientation: 1,
            stage: ExtractionStage::FullDecode,
        });
    }

    Err(ThumbError::UnsupportedFormat {
        path: path.display().to_string(),
        reason: "Unrecognized file header magic".into(),
    })
}

/// Owned or memory-mapped full JPEG buffer for Stage 3 fallback decoding.
pub(crate) enum FullJpegSource {
    Mmap(Mmap),
    Owned(Vec<u8>),
}

impl FullJpegSource {
    #[inline]
    pub(crate) fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Mmap(m) => m,
            Self::Owned(v) => v,
        }
    }
}

/// Extract Stage 3 full JPEG source directly (using `mmap` for files > 1 MiB).
pub(crate) fn read_full_jpeg_source(path: &Path) -> Result<(FullJpegSource, u16)> {
    let file = File::open(path).map_err(|e| ThumbError::io(path, e))?;
    let file_len = file
        .metadata()
        .map_err(|e| ThumbError::io(path, e))?
        .len();
    if file_len == 0 {
        return Err(ThumbError::EmptyFile {
            path: path.display().to_string(),
        });
    }

    if file_len > MMAP_JPEG_THRESHOLD_BYTES {
        // SAFETY: Read-only mapping dropped immediately after decode finishes.
        if let Ok(mmap) = unsafe { Mmap::map(&file) } {
            let peek_len = mmap.len().min(JPEG_HEADER_PEEK_BYTES);
            let exif_info = parse_jpeg_exif_header(&mmap[..peek_len]);
            return Ok((FullJpegSource::Mmap(mmap), exif_info.ifd0_orientation));
        }
    }

    drop(file);
    let bytes = std::fs::read(path).map_err(|e| ThumbError::io(path, e))?;
    if bytes.is_empty() {
        return Err(ThumbError::EmptyFile {
            path: path.display().to_string(),
        });
    }
    let peek_len = bytes.len().min(JPEG_HEADER_PEEK_BYTES);
    let exif_info = parse_jpeg_exif_header(&bytes[..peek_len]);
    Ok((FullJpegSource::Owned(bytes), exif_info.ifd0_orientation))
}

/// Extract Stage 3 full JPEG bytes directly (used as a safety fallback if Stage 1 IFD1 fails decode).
pub fn read_full_jpeg_with_orientation(path: &Path) -> Result<(Vec<u8>, u16)> {
    let bytes = std::fs::read(path).map_err(|e| ThumbError::io(path, e))?;
    if bytes.is_empty() {
        return Err(ThumbError::EmptyFile {
            path: path.display().to_string(),
        });
    }
    let peek_len = bytes.len().min(JPEG_HEADER_PEEK_BYTES);
    let exif_info = parse_jpeg_exif_header(&bytes[..peek_len]);
    Ok((bytes, exif_info.ifd0_orientation))
}

// ============================================================================
// Stage 1: JPEG Header Peek (<= 128 KB) & EXIF IFD1 Fast-Path
// ============================================================================

#[derive(Debug, Default)]
struct JpegExifHeaderInfo {
    ifd0_orientation: u16,
    ifd1_jpeg: Option<(usize, usize)>,
    ifd1_orientation: Option<u16>,
    /// Start offset of the TIFF block inside the inspected header buffer.
    tiff_base: usize,
}

fn extract_jpeg(
    path: &Path,
    file: &mut File,
    file_len: u64,
    magic_prefix: &[u8],
    variant: ThumbVariant,
) -> Result<ExtractedImage> {
    let peek_target = (file_len as usize).min(JPEG_HEADER_PEEK_BYTES);
    let mut buf = Vec::with_capacity(peek_target);
    buf.extend_from_slice(magic_prefix);

    if peek_target > buf.len() {
        let remaining = peek_target - buf.len();
        let old_len = buf.len();
        buf.resize(old_len + remaining, 0);
        let n = read_up_to(file, &mut buf[old_len..]).map_err(|e| ThumbError::io(path, e))?;
        buf.truncate(old_len + n);
    }

    let exif = parse_jpeg_exif_header(&buf);

    if let Some((rel_off, thumb_len)) = exif.ifd1_jpeg {
        if let Some(abs_start) = exif.tiff_base.checked_add(rel_off) {
            if let Some(abs_end) = abs_start.checked_add(thumb_len) {
                if abs_end <= buf.len() {
                    let thumb_slice = &buf[abs_start..abs_end];
                    if let Some((w, h)) = parse_jpeg_dimensions(thumb_slice) {
                        let long_edge = w.max(h);
                        let sufficient = match variant {
                            ThumbVariant::Grid => long_edge >= MIN_IFD1_GRID_LONG_EDGE,
                            ThumbVariant::Medium | ThumbVariant::Preview => {
                                long_edge >= variant.max_edge()
                            }
                        };
                        if sufficient {
                            let orientation = exif
                                .ifd1_orientation
                                .filter(|&o| (1..=8).contains(&o))
                                .unwrap_or(exif.ifd0_orientation);
                            return Ok(ExtractedImage::Jpeg {
                                bytes: thumb_slice.to_vec(),
                                orientation,
                                stage: ExtractionStage::JpegIfd1,
                            });
                        }
                    }
                }
            }
        }
    }

    // Stage 1 did not satisfy the requested variant -> zero-copy mmap for large JPEGs (> 1 MiB)
    // to avoid 10–50 MiB per-thread heap allocations, or finish reading small JPEGs in place.
    if file_len > MMAP_JPEG_THRESHOLD_BYTES {
        // SAFETY: Read-only mapping dropped as soon as SIMD decode completes.
        if let Ok(mmap) = unsafe { Mmap::map(&*file) } {
            return Ok(ExtractedImage::JpegMmap {
                mmap,
                orientation: exif.ifd0_orientation,
                stage: ExtractionStage::FullDecode,
            });
        }
    }

    if (buf.len() as u64) < file_len {
        let extra = (file_len as usize).saturating_sub(buf.len());
        buf.reserve(extra);
        file.read_to_end(&mut buf)
            .map_err(|e| ThumbError::io(path, e))?;
    }

    Ok(ExtractedImage::Jpeg {
        bytes: buf,
        orientation: exif.ifd0_orientation,
        stage: ExtractionStage::FullDecode,
    })
}

/// Validate whether an embedded IFD1 JPEG thumbnail is structurally complete and fits within
/// `max_edge`, allowing zero-copy pass-through with ZERO decode/resize/re-encode overhead.
///
/// Checks SOI (`0xFF 0xD8`), required baseline tables (`DQT` + `DHT`), `SOF` dimensions
/// (`1..=max_edge`), `SOS` header with non-empty scan bytes, and clean `EOI` (`0xFF 0xD9`)
/// (trimming any trailing `0x00`/`0xFF` padding bytes cameras sometimes append in EXIF IFD1).
pub fn is_valid_passthrough_jpeg(jpeg: &[u8], max_edge: u32) -> Option<&[u8]> {
    if jpeg.len() < 64 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return None;
    }

    // Trim trailing 0x00 or 0xFF pad bytes after EOI.
    let mut end = jpeg.len();
    while end > 2 && (jpeg[end - 1] == 0x00 || (jpeg[end - 1] == 0xFF && jpeg[end - 2] != 0xFF)) {
        end -= 1;
    }
    if end < 64 || jpeg[end - 2] != 0xFF || jpeg[end - 1] != 0xD9 {
        return None;
    }
    let trimmed = &jpeg[..end];

    let mut pos = 2usize;
    let mut has_dqt = false;
    let mut has_dht = false;
    let mut dims: Option<(u32, u32)> = None;
    let mut sos_data_start: Option<usize> = None;

    while pos + 1 < trimmed.len() {
        if trimmed[pos] != 0xFF {
            return None;
        }
        while pos < trimmed.len() && trimmed[pos] == 0xFF {
            pos += 1;
        }
        if pos >= trimmed.len() {
            return None;
        }
        let marker = trimmed[pos];
        pos += 1;

        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if marker == 0xD9 {
            return None; // EOI before SOS -> empty image
        }
        if pos + 2 > trimmed.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([trimmed[pos], trimmed[pos + 1]]) as usize;
        if seg_len < 2 {
            return None;
        }
        let seg_end = pos.checked_add(seg_len)?;
        if seg_end > trimmed.len() {
            return None;
        }

        match marker {
            0xDB => has_dqt = true,
            0xC4 => has_dht = true,
            0xDA => {
                // Start of Scan: verify non-empty entropy data before trailing EOI.
                sos_data_start = Some(seg_end);
                break;
            }
            m if (0xC0..=0xCF).contains(&m) && m != 0xC8 && m != 0xCC => {
                // Only pass through baseline/extended sequential/progressive 8-bit Huffman JPEGs
                // (avoid exotic lossless/arithmetic/12-bit SOFs so browsers decode 100% cleanly).
                if !matches!(m, 0xC0..=0xC2) || seg_len < 8 {
                    return None;
                }
                let precision = trimmed[pos + 2];
                if precision != 8 {
                    return None;
                }
                let h = u16::from_be_bytes([trimmed[pos + 3], trimmed[pos + 4]]) as u32;
                let w = u16::from_be_bytes([trimmed[pos + 5], trimmed[pos + 6]]) as u32;
                let comps = trimmed[pos + 7];
                if w == 0 || h == 0 || !matches!(comps, 1 | 3) {
                    return None;
                }
                dims = Some((w, h));
            }
            _ => {}
        }

        pos = seg_end;
    }

    let (w, h) = dims?;
    let scan_start = sos_data_start?;
    if !has_dqt || !has_dht || w > max_edge || h > max_edge {
        return None;
    }
    // Require at least 8 bytes of entropy-coded payload before the trailing 2-byte EOI.
    if trimmed.len().saturating_sub(2) <= scan_start + 8 {
        return None;
    }

    Some(trimmed)
}

fn parse_jpeg_exif_header(hdr: &[u8]) -> JpegExifHeaderInfo {
    let mut info = JpegExifHeaderInfo {
        ifd0_orientation: 1,
        ..Default::default()
    };
    if hdr.len() < 4 || hdr[0] != 0xFF || hdr[1] != 0xD8 {
        return info;
    }

    let mut pos = 2usize;
    while pos + 1 < hdr.len() {
        // Skip any non-marker noise or 0xFF padding bytes.
        if hdr[pos] != 0xFF {
            pos += 1;
            continue;
        }
        while pos < hdr.len() && hdr[pos] == 0xFF {
            pos += 1;
        }
        if pos >= hdr.len() {
            break;
        }
        let marker = hdr[pos];
        pos += 1;

        // Stop scanning at Start of Scan (entropy data) or End of Image.
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        // Standalone markers without length field.
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }

        if pos + 2 > hdr.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([hdr[pos], hdr[pos + 1]]) as usize;
        if seg_len < 2 {
            break;
        }
        let payload_start = pos + 2;
        let Some(seg_end) = pos.checked_add(seg_len) else {
            break;
        };
        if seg_end > hdr.len() {
            // Segment exceeds our 128 KB header peek window; stop safely.
            break;
        }

        if marker == 0xE1 {
            let payload = &hdr[payload_start..seg_end];
            if payload.len() >= 14 && &payload[..6] == b"Exif\0\0" {
                let tiff_base = payload_start + 6;
                let tiff = &hdr[tiff_base..seg_end];
                if let Some(summary) = parse_exif_tiff_block(tiff) {
                    info.ifd0_orientation = summary.ifd0_orientation;
                    info.ifd1_jpeg = summary.ifd1_jpeg;
                    info.ifd1_orientation = summary.ifd1_orientation;
                    info.tiff_base = tiff_base;
                    break;
                }
            }
        }

        pos = seg_end;
    }

    info
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Endian {
    Little,
    Big,
}

impl Endian {
    #[inline]
    fn u16(self, b: &[u8]) -> u16 {
        match self {
            Self::Little => u16::from_le_bytes([b[0], b[1]]),
            Self::Big => u16::from_be_bytes([b[0], b[1]]),
        }
    }

    #[inline]
    fn u32(self, b: &[u8]) -> u32 {
        match self {
            Self::Little => u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            Self::Big => u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
        }
    }

    #[inline]
    fn u64(self, b: &[u8]) -> u64 {
        match self {
            Self::Little => u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
            Self::Big => u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
        }
    }
}

/// Read a scalar tag value (SHORT or LONG) stored inline in a classic 12-byte TIFF IFD entry.
#[inline]
fn read_classic_ifd_scalar(endian: Endian, field_type: u16, value_bytes: &[u8; 4]) -> Option<u32> {
    match field_type {
        // BYTE / UNDEFINED
        1 | 7 => Some(u32::from(value_bytes[0])),
        // SHORT (left-aligned in BE, bytes 0..2 in both LE & BE!)
        3 => Some(u32::from(endian.u16(&value_bytes[0..2]))),
        // LONG / IFD
        4 | 13 => Some(endian.u32(value_bytes)),
        _ => None,
    }
}

struct ExifTiffSummary {
    ifd0_orientation: u16,
    ifd1_jpeg: Option<(usize, usize)>,
    ifd1_orientation: Option<u16>,
}

/// Parse IFD0 Orientation and IFD1 JPEG thumbnail pointer from an in-memory TIFF block (EXIF APP1).
fn parse_exif_tiff_block(tiff: &[u8]) -> Option<ExifTiffSummary> {
    if tiff.len() < 8 {
        return None;
    }
    let endian = match &tiff[0..2] {
        b"II" => Endian::Little,
        b"MM" => Endian::Big,
        _ => return None,
    };
    if endian.u16(&tiff[2..4]) != 42 {
        return None;
    }
    let ifd0_off = endian.u32(&tiff[4..8]) as usize;
    if ifd0_off + 2 > tiff.len() {
        return None;
    }

    let mut ifd0_orientation: u16 = 1;
    let ifd0_count = (endian.u16(&tiff[ifd0_off..ifd0_off + 2]) as usize).min(MAX_IFD_ENTRIES);
    let ifd0_entries_end = ifd0_off.checked_add(2)?.checked_add(ifd0_count * 12)?;
    if ifd0_entries_end > tiff.len() {
        return None;
    }

    for i in 0..ifd0_count {
        let e = &tiff[ifd0_off + 2 + i * 12..ifd0_off + 2 + (i + 1) * 12];
        let tag = endian.u16(&e[0..2]);
        let field_type = endian.u16(&e[2..4]);
        let count = endian.u32(&e[4..8]);
        let val: [u8; 4] = [e[8], e[9], e[10], e[11]];
        if tag == 0x0112 && count >= 1 {
            if let Some(v) = read_classic_ifd_scalar(endian, field_type, &val) {
                if (1..=8).contains(&v) {
                    ifd0_orientation = v as u16;
                }
            }
        }
    }

    let mut ifd1_thumb = None;
    let mut ifd1_orientation = None;

    if ifd0_entries_end + 4 <= tiff.len() {
        let ifd1_off = endian.u32(&tiff[ifd0_entries_end..ifd0_entries_end + 4]) as usize;
        if ifd1_off != 0 && ifd1_off != ifd0_off && ifd1_off + 2 <= tiff.len() {
            let ifd1_count =
                (endian.u16(&tiff[ifd1_off..ifd1_off + 2]) as usize).min(MAX_IFD_ENTRIES);
            if let Some(ifd1_end) = ifd1_off
                .checked_add(2)
                .and_then(|v| v.checked_add(ifd1_count * 12))
            {
                if ifd1_end <= tiff.len() {
                    let mut jpeg_off: Option<usize> = None;
                    let mut jpeg_len: Option<usize> = None;
                    for i in 0..ifd1_count {
                        let e = &tiff[ifd1_off + 2 + i * 12..ifd1_off + 2 + (i + 1) * 12];
                        let tag = endian.u16(&e[0..2]);
                        let field_type = endian.u16(&e[2..4]);
                        let count = endian.u32(&e[4..8]);
                        let val: [u8; 4] = [e[8], e[9], e[10], e[11]];
                        if count == 0 {
                            continue;
                        }
                        match tag {
                            0x0201 => {
                                jpeg_off = read_classic_ifd_scalar(endian, field_type, &val)
                                    .map(|v| v as usize);
                            }
                            0x0202 => {
                                jpeg_len = read_classic_ifd_scalar(endian, field_type, &val)
                                    .map(|v| v as usize);
                            }
                            0x0112 => {
                                if let Some(v) = read_classic_ifd_scalar(endian, field_type, &val) {
                                    if (1..=8).contains(&v) {
                                        ifd1_orientation = Some(v as u16);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    if let (Some(off), Some(len)) = (jpeg_off, jpeg_len) {
                        if len >= 64 && off.checked_add(len).is_some_and(|end| end <= tiff.len()) {
                            ifd1_thumb = Some((off, len));
                        }
                    }
                }
            }
        }
    }

    Some(ExifTiffSummary {
        ifd0_orientation,
        ifd1_jpeg: ifd1_thumb,
        ifd1_orientation,
    })
}

/// Fast zero-allocation parser for JPEG dimensions from SOF markers (`SOF0..SOF15` excluding DHT/JPG/DAC).
pub fn parse_jpeg_dimensions(jpeg: &[u8]) -> Option<(u32, u32)> {
    if jpeg.len() < 4 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return None;
    }
    let mut pos = 2usize;
    while pos + 1 < jpeg.len() {
        if jpeg[pos] != 0xFF {
            pos += 1;
            continue;
        }
        while pos < jpeg.len() && jpeg[pos] == 0xFF {
            pos += 1;
        }
        if pos >= jpeg.len() {
            break;
        }
        let marker = jpeg[pos];
        pos += 1;

        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }

        if pos + 2 > jpeg.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([jpeg[pos], jpeg[pos + 1]]) as usize;
        if seg_len < 2 {
            break;
        }

        // SOF markers: 0xC0..=0xCF except 0xC4 (DHT), 0xC8 (JPG), 0xCC (DAC).
        let is_sof =
            (0xC0..=0xCF).contains(&marker) && marker != 0xC4 && marker != 0xC8 && marker != 0xCC;
        if is_sof {
            if pos + 7 > jpeg.len() {
                return None;
            }
            let h = u16::from_be_bytes([jpeg[pos + 3], jpeg[pos + 4]]) as u32;
            let w = u16::from_be_bytes([jpeg[pos + 5], jpeg[pos + 6]]) as u32;
            if w > 0 && h > 0 {
                return Some((w, h));
            }
            return None;
        }

        pos = pos.checked_add(seg_len)?;
    }
    None
}

// ============================================================================
// Stage 2a: Direct Zero-Demosaic Header Scanners (TIFF/DNG/CR2/NEF/ARW/ORF/RW2, RAF, CR3)
// ============================================================================

#[derive(Debug, Clone)]
struct PreviewCandidate {
    offset: u64,
    length: u64,
    orientation: Option<u16>,
    width: u32,
    height: u32,
}

/// Traverse TIFF/BigTIFF/ORF/RW2 IFDs via seek-only reads and extract the best embedded JPEG preview.
///
/// Returns `(Some((jpeg_bytes, effective_orientation)), root_orientation)`.
fn scan_tiff_preview(
    file: &mut File,
    file_len: u64,
    variant: ThumbVariant,
) -> (Option<(Vec<u8>, u16)>, u16) {
    let mut root_orientation = 1u16;
    if file.seek(SeekFrom::Start(0)).is_err() {
        return (None, root_orientation);
    }

    let mut hdr = [0u8; 16];
    let n = match read_up_to(file, &mut hdr) {
        Ok(n) if n >= 8 => n,
        _ => return (None, root_orientation),
    };

    let endian = match &hdr[0..2] {
        b"II" => Endian::Little,
        b"MM" => Endian::Big,
        _ => return (None, root_orientation),
    };
    let magic = endian.u16(&hdr[2..4]);
    let is_bigtiff = magic == 43;
    let is_valid_magic = matches!(magic, 42 | 43 | 0x4F52 | 0x5352 | 0x0055);
    if !is_valid_magic {
        return (None, root_orientation);
    }

    let first_ifd_offset = if is_bigtiff {
        if n < 16 {
            return (None, root_orientation);
        }
        let offset_size = endian.u16(&hdr[4..6]);
        if offset_size != 8 {
            return (None, root_orientation);
        }
        endian.u64(&hdr[8..16])
    } else {
        u64::from(endian.u32(&hdr[4..8]))
    };

    let mut queue: VecDeque<u64> = VecDeque::new();
    let mut visited: HashSet<u64> = HashSet::new();
    if first_ifd_offset > 0 && first_ifd_offset < file_len {
        queue.push_back(first_ifd_offset);
    }

    let mut raw_candidates: Vec<(u64, u64, Option<u16>)> = Vec::new();
    let mut is_first_ifd = true;

    while let Some(ifd_off) = queue.pop_front() {
        if visited.len() >= MAX_TIFF_IFDS || !visited.insert(ifd_off) {
            continue;
        }
        if ifd_off >= file_len {
            continue;
        }
        let parsed = if is_bigtiff {
            read_bigtiff_ifd(file, file_len, endian, ifd_off)
        } else {
            read_classic_tiff_ifd(file, file_len, endian, ifd_off)
        };
        let Some(ifd) = parsed else {
            is_first_ifd = false;
            continue;
        };

        if is_first_ifd {
            if let Some(o) = ifd.orientation {
                root_orientation = o;
            }
            is_first_ifd = false;
        }

        // Push SubIFDs and next IFD in chain.
        for sub in ifd.sub_ifds {
            if sub > 0 && sub < file_len && !visited.contains(&sub) {
                queue.push_back(sub);
            }
        }
        if ifd.next_ifd > 0 && ifd.next_ifd < file_len && !visited.contains(&ifd.next_ifd) {
            queue.push_back(ifd.next_ifd);
        }

        // Candidate 1: JPEGInterchangeFormat (0x0201) + Length (0x0202).
        if let (Some(off), Some(len)) = (ifd.jpeg_interchange_offset, ifd.jpeg_interchange_len) {
            raw_candidates.push((off, len, ifd.orientation));
        }

        // Candidate 2: Panasonic RW2 JpgFromRaw (0x002E).
        if let (Some(off), Some(len)) = (ifd.panasonic_jpg_offset, ifd.panasonic_jpg_len) {
            raw_candidates.push((off, len, ifd.orientation));
        }

        // Candidate 3: Single-strip or contiguous JPEG strip (CR2 IFD0, DNG JPEG preview SubIFD, TIFF JPEG).
        // Skip IFDs whose Compression is explicitly non-JPEG (e.g. 1=uncompressed raw sensor, 5=LZW, 8=Deflate)
        // so we never even seek into multi-megabyte raw sensor strips.
        if let (Some(off), Some(len)) = (ifd.strip_offset, ifd.strip_byte_count) {
            let maybe_jpeg_comp = matches!(ifd.compression, Some(6 | 7) | None);
            if maybe_jpeg_comp && (512..=MAX_EMBEDDED_PREVIEW_BYTES).contains(&len) {
                raw_candidates.push((off, len, ifd.orientation));
            }
        }
    }

    // Deduplicate and probe candidates by peeking only the JPEG header (SOI + SOF).
    let mut seen_ranges: HashSet<(u64, u64)> = HashSet::new();
    let mut verified: Vec<PreviewCandidate> = Vec::new();
    let mut peek_buf = [0u8; 4096];

    for (off, len, orient) in raw_candidates {
        if !(64..=MAX_EMBEDDED_PREVIEW_BYTES).contains(&len) {
            continue;
        }
        if off.checked_add(len).is_none_or(|end| end > file_len) {
            continue;
        }
        if !seen_ranges.insert((off, len)) {
            continue;
        }
        if file.seek(SeekFrom::Start(off)).is_err() {
            continue;
        }
        let peek_n = (len as usize).min(peek_buf.len());
        if file.read_exact(&mut peek_buf[..peek_n]).is_err() {
            continue;
        }
        if !is_jpeg_magic(&peek_buf[..peek_n]) {
            continue;
        }

        let dims = parse_jpeg_dimensions(&peek_buf[..peek_n]).or_else(|| {
            // Embedded JPEG may have a large APP1/EXIF header before SOF; peek up to 64 KB.
            let big_n = (len as usize).min(65536);
            if big_n <= peek_n {
                return None;
            }
            let mut big = vec![0u8; big_n];
            big[..peek_n].copy_from_slice(&peek_buf[..peek_n]);
            if file.read_exact(&mut big[peek_n..]).is_ok() {
                parse_jpeg_dimensions(&big)
            } else {
                None
            }
        });

        let (width, height) = dims.unwrap_or((0, 0));
        verified.push(PreviewCandidate {
            offset: off,
            length: len,
            orientation: orient,
            width,
            height,
        });
    }

    let Some(best) = select_best_preview(&verified, variant) else {
        return (None, root_orientation);
    };

    if file.seek(SeekFrom::Start(best.offset)).is_err() {
        return (None, root_orientation);
    }
    let mut jpeg_bytes = vec![0u8; best.length as usize];
    if file.read_exact(&mut jpeg_bytes).is_err() {
        return (None, root_orientation);
    }

    // If root IFD had no explicit orientation (1), also check if the embedded JPEG carries EXIF orientation.
    let mut eff_orientation = best
        .orientation
        .filter(|&o| (1..=8).contains(&o))
        .unwrap_or(root_orientation);
    if eff_orientation == 1 && root_orientation == 1 {
        let embedded_exif =
            parse_jpeg_exif_header(&jpeg_bytes[..jpeg_bytes.len().min(JPEG_HEADER_PEEK_BYTES)]);
        if (2..=8).contains(&embedded_exif.ifd0_orientation) {
            eff_orientation = embedded_exif.ifd0_orientation;
        }
    }

    (Some((jpeg_bytes, eff_orientation)), root_orientation)
}

#[derive(Default)]
struct ParsedIfd {
    orientation: Option<u16>,
    compression: Option<u32>,
    jpeg_interchange_offset: Option<u64>,
    jpeg_interchange_len: Option<u64>,
    panasonic_jpg_offset: Option<u64>,
    panasonic_jpg_len: Option<u64>,
    strip_offset: Option<u64>,
    strip_byte_count: Option<u64>,
    sub_ifds: Vec<u64>,
    next_ifd: u64,
}

fn read_classic_tiff_ifd(
    file: &mut File,
    file_len: u64,
    endian: Endian,
    ifd_off: u64,
) -> Option<ParsedIfd> {
    file.seek(SeekFrom::Start(ifd_off)).ok()?;
    let mut cnt_buf = [0u8; 2];
    file.read_exact(&mut cnt_buf).ok()?;
    let entry_count = endian.u16(&cnt_buf) as usize;
    if entry_count == 0 || entry_count > MAX_IFD_ENTRIES {
        return None;
    }

    let body_bytes = entry_count * 12 + 4;
    if ifd_off.checked_add(2 + body_bytes as u64)? > file_len {
        // Still allow reading entries if trailing next_ifd is truncated at EOF.
        let min_bytes = entry_count * 12;
        if ifd_off.checked_add(2 + min_bytes as u64)? > file_len {
            return None;
        }
    }
    let avail = (file_len - (ifd_off + 2)).min(body_bytes as u64) as usize;
    let mut body = vec![0u8; avail];
    file.read_exact(&mut body).ok()?;

    let mut out = ParsedIfd::default();
    let mut strip_offsets_meta: Option<(u16, u32, [u8; 4])> = None;
    let mut strip_counts_meta: Option<(u16, u32, [u8; 4])> = None;
    let mut sub_ifds_meta: Option<(u16, u32, [u8; 4])> = None;

    for i in 0..entry_count {
        let e = &body[i * 12..(i + 1) * 12];
        let tag = endian.u16(&e[0..2]);
        let field_type = endian.u16(&e[2..4]);
        let count = endian.u32(&e[4..8]);
        let val: [u8; 4] = [e[8], e[9], e[10], e[11]];

        match tag {
            0x0112 if count >= 1 => {
                if let Some(v) = read_classic_ifd_scalar(endian, field_type, &val) {
                    if (1..=8).contains(&v) {
                        out.orientation = Some(v as u16);
                    }
                }
            }
            0x0103 if count >= 1 => {
                out.compression = read_classic_ifd_scalar(endian, field_type, &val);
            }
            0x0201 if count >= 1 => {
                out.jpeg_interchange_offset =
                    read_classic_ifd_scalar(endian, field_type, &val).map(u64::from);
            }
            0x0202 if count >= 1 => {
                out.jpeg_interchange_len =
                    read_classic_ifd_scalar(endian, field_type, &val).map(u64::from);
            }
            0x002E if count >= 64 => {
                // Panasonic RW2 JpgFromRaw: UNDEFINED/BYTE array stored at offset `val`.
                let off = u64::from(endian.u32(&val));
                out.panasonic_jpg_offset = Some(off);
                out.panasonic_jpg_len = Some(u64::from(count));
            }
            0x0111 if count >= 1 => {
                strip_offsets_meta = Some((field_type, count, val));
            }
            0x0117 if count >= 1 => {
                strip_counts_meta = Some((field_type, count, val));
            }
            0x014A if count >= 1 => {
                sub_ifds_meta = Some((field_type, count, val));
            }
            _ => {}
        }
    }

    if body.len() >= entry_count * 12 + 4 {
        let next_off = entry_count * 12;
        out.next_ifd = u64::from(endian.u32(&body[next_off..next_off + 4]));
    }

    // Resolve SubIFDs offsets (inline if count == 1, external array if count > 1).
    if let Some((ft, count, val)) = sub_ifds_meta {
        if count == 1 {
            if let Some(off) = read_classic_ifd_scalar(endian, ft, &val) {
                out.sub_ifds.push(u64::from(off));
            }
        } else {
            let arr_off = u64::from(endian.u32(&val));
            let n = (count as usize).min(32);
            if let Some(vals) = read_u32_or_u16_array(file, file_len, endian, ft, arr_off, n) {
                out.sub_ifds.extend(vals);
            }
        }
    }

    // Resolve StripOffsets + StripByteCounts (single strip or contiguous strips).
    if let (Some((off_ft, off_cnt, off_val)), Some((len_ft, len_cnt, len_val))) =
        (strip_offsets_meta, strip_counts_meta)
    {
        if off_cnt == 1 && len_cnt == 1 {
            out.strip_offset =
                read_classic_ifd_scalar(endian, off_ft, &off_val).map(u64::from);
            out.strip_byte_count =
                read_classic_ifd_scalar(endian, len_ft, &len_val).map(u64::from);
        } else if off_cnt == len_cnt && off_cnt <= 256 && matches!(out.compression, Some(6 | 7)) {
            let n = off_cnt as usize;
            let offs = read_u32_or_u16_array(
                file,
                file_len,
                endian,
                off_ft,
                u64::from(endian.u32(&off_val)),
                n,
            );
            let lens = read_u32_or_u16_array(
                file,
                file_len,
                endian,
                len_ft,
                u64::from(endian.u32(&len_val)),
                n,
            );
            if let (Some(offs), Some(lens)) = (offs, lens) {
                if !offs.is_empty() && is_contiguous_strips(&offs, &lens) {
                    let total: u64 = lens.iter().copied().sum();
                    out.strip_offset = Some(offs[0]);
                    out.strip_byte_count = Some(total);
                }
            }
        }
    }

    Some(out)
}

fn read_bigtiff_ifd(
    file: &mut File,
    file_len: u64,
    endian: Endian,
    ifd_off: u64,
) -> Option<ParsedIfd> {
    file.seek(SeekFrom::Start(ifd_off)).ok()?;
    let mut cnt_buf = [0u8; 8];
    file.read_exact(&mut cnt_buf).ok()?;
    let entry_count = endian.u64(&cnt_buf) as usize;
    if entry_count == 0 || entry_count > MAX_IFD_ENTRIES {
        return None;
    }

    let body_bytes = entry_count * 20 + 8;
    if ifd_off.checked_add(8 + (entry_count * 20) as u64)? > file_len {
        return None;
    }
    let avail = (file_len - (ifd_off + 8)).min(body_bytes as u64) as usize;
    let mut body = vec![0u8; avail];
    file.read_exact(&mut body).ok()?;

    let mut out = ParsedIfd::default();
    let mut sub_ifds_meta: Option<(u16, u64, [u8; 8])> = None;

    for i in 0..entry_count {
        let e = &body[i * 20..(i + 1) * 20];
        let tag = endian.u16(&e[0..2]);
        let field_type = endian.u16(&e[2..4]);
        let count = endian.u64(&e[4..12]);
        let val: [u8; 8] = [e[12], e[13], e[14], e[15], e[16], e[17], e[18], e[19]];

        let scalar = match field_type {
            1 | 7 => Some(u64::from(val[0])),
            3 => Some(u64::from(endian.u16(&val[0..2]))),
            4 | 13 => Some(u64::from(endian.u32(&val[0..4]))),
            16 | 18 => Some(endian.u64(&val)),
            _ => None,
        };

        match tag {
            0x0112 if count >= 1 => {
                if let Some(v) = scalar {
                    if (1..=8).contains(&v) {
                        out.orientation = Some(v as u16);
                    }
                }
            }
            0x0103 if count >= 1 => out.compression = scalar.map(|v| v as u32),
            0x0201 if count >= 1 => out.jpeg_interchange_offset = scalar,
            0x0202 if count >= 1 => out.jpeg_interchange_len = scalar,
            0x0111 if count == 1 => out.strip_offset = scalar,
            0x0117 if count == 1 => out.strip_byte_count = scalar,
            0x014A if count >= 1 => sub_ifds_meta = Some((field_type, count, val)),
            _ => {}
        }
    }

    if body.len() >= entry_count * 20 + 8 {
        let next_off = entry_count * 20;
        out.next_ifd = endian.u64(&body[next_off..next_off + 8]);
    }

    if let Some((ft, count, val)) = sub_ifds_meta {
        if count == 1 {
            let off = match ft {
                4 | 13 => Some(u64::from(endian.u32(&val[0..4]))),
                16 | 18 => Some(endian.u64(&val)),
                _ => None,
            };
            if let Some(o) = off {
                out.sub_ifds.push(o);
            }
        } else {
            let arr_off = endian.u64(&val);
            let elem_size: usize = match ft {
                4 | 13 => 4,
                16 | 18 => 8,
                _ => 0,
            };
            let n = (count as usize).min(32);
            if elem_size > 0
                && arr_off
                    .checked_add((n * elem_size) as u64)
                    .is_some_and(|end| end <= file_len)
                && file.seek(SeekFrom::Start(arr_off)).is_ok()
            {
                let mut raw = vec![0u8; n * elem_size];
                if file.read_exact(&mut raw).is_ok() {
                    for chunk in raw.chunks_exact(elem_size) {
                        let o = if elem_size == 4 {
                            u64::from(endian.u32(chunk))
                        } else {
                            endian.u64(chunk)
                        };
                        out.sub_ifds.push(o);
                    }
                }
            }
        }
    }

    Some(out)
}

fn read_u32_or_u16_array(
    file: &mut File,
    file_len: u64,
    endian: Endian,
    field_type: u16,
    offset: u64,
    count: usize,
) -> Option<Vec<u64>> {
    let elem_size: usize = match field_type {
        3 => 2,
        4 | 13 => 4,
        _ => return None,
    };
    let byte_len = count.checked_mul(elem_size)?;
    if offset.checked_add(byte_len as u64)? > file_len {
        return None;
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut raw = vec![0u8; byte_len];
    file.read_exact(&mut raw).ok()?;
    let mut vals = Vec::with_capacity(count);
    for chunk in raw.chunks_exact(elem_size) {
        let v = if elem_size == 2 {
            u64::from(endian.u16(chunk))
        } else {
            u64::from(endian.u32(chunk))
        };
        vals.push(v);
    }
    Some(vals)
}

fn is_contiguous_strips(offs: &[u64], lens: &[u64]) -> bool {
    if offs.len() != lens.len() || offs.is_empty() {
        return false;
    }
    for i in 0..offs.len() - 1 {
        if offs[i].checked_add(lens[i]) != Some(offs[i + 1]) {
            return false;
        }
    }
    true
}

/// Select the best preview candidate for the requested `variant`.
///
/// Strategy: pick the SMALLEST candidate whose long edge >= `variant.max_edge()` (avoids decoding
/// an 8000px full-res preview when a 1600px or 640px preview exists for a 320px Grid tile!).
/// If no candidate reaches `max_edge`, pick the LARGEST candidate available.
fn select_best_preview(
    candidates: &[PreviewCandidate],
    variant: ThumbVariant,
) -> Option<&PreviewCandidate> {
    if candidates.is_empty() {
        return None;
    }
    let target = variant.max_edge();

    let best_sufficient = candidates
        .iter()
        .filter(|c| c.width.max(c.height) >= target)
        .min_by_key(|c| (c.width.max(c.height), c.length));

    if best_sufficient.is_some() {
        return best_sufficient;
    }

    candidates
        .iter()
        .max_by_key(|c| (c.width.max(c.height), c.length))
}

/// Fast direct Fujifilm RAF embedded JPEG preview extractor (<1 ms, zero demosaic).
fn scan_raf_preview(file: &mut File, file_len: u64) -> Option<ExtractedImage> {
    if file_len < 92 {
        return None;
    }
    file.seek(SeekFrom::Start(84)).ok()?;
    let mut ptrs = [0u8; 8];
    file.read_exact(&mut ptrs).ok()?;
    let jpeg_off = u64::from(u32::from_be_bytes([ptrs[0], ptrs[1], ptrs[2], ptrs[3]]));
    let jpeg_len = u64::from(u32::from_be_bytes([ptrs[4], ptrs[5], ptrs[6], ptrs[7]]));

    if !(64..=MAX_EMBEDDED_PREVIEW_BYTES).contains(&jpeg_len)
        || jpeg_off.checked_add(jpeg_len)? > file_len
    {
        return None;
    }
    file.seek(SeekFrom::Start(jpeg_off)).ok()?;
    let mut bytes = vec![0u8; jpeg_len as usize];
    file.read_exact(&mut bytes).ok()?;
    if !is_jpeg_magic(&bytes) {
        return None;
    }
    let exif = parse_jpeg_exif_header(&bytes[..bytes.len().min(JPEG_HEADER_PEEK_BYTES)]);
    Some(ExtractedImage::Jpeg {
        bytes,
        orientation: exif.ifd0_orientation,
        stage: ExtractionStage::RawPreview,
    })
}

struct Cr3DirectPreview {
    jpeg_bytes: Vec<u8>,
    dims: Option<(u32, u32)>,
    orientation: u16,
}

/// Fast direct Canon CR3 ISOBMFF box walker: skips `mdat`, reads `CMT1` orientation and `PRVW`/`THMB` JPEG.
fn scan_cr3_isobmff_preview(file: &mut File, file_len: u64) -> Option<Cr3DirectPreview> {
    const CANON_MOOV_UUID: [u8; 16] = [
        0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a,
        0x48,
    ];
    const CANON_PRVW_UUID: [u8; 16] = [
        0xea, 0xf4, 0x2b, 0x5e, 0x1c, 0x98, 0x4b, 0x88, 0xb9, 0xfb, 0xb7, 0xdc, 0x40, 0x6e, 0x4d,
        0x16,
    ];

    let mut pos = 0u64;
    let mut orientation = 1u16;
    let mut prvw_jpeg: Option<Vec<u8>> = None;
    let mut thmb_jpeg: Option<Vec<u8>> = None;
    let mut box_count = 0usize;

    while pos + 8 <= file_len && box_count < 128 {
        box_count += 1;
        let (fourcc, header_len, box_size) = read_isobmff_box_header(file, file_len, pos)?;
        let payload_start = pos + header_len;
        let box_end = pos.checked_add(box_size)?.min(file_len);
        if box_end <= payload_start {
            break;
        }

        if &fourcc == b"moov" {
            // Walk child boxes inside `moov` to find Canon UUID (CMT1 + THMB).
            let mut cpos = payload_start;
            let mut child_guard = 0usize;
            while cpos + 8 <= box_end && child_guard < 64 {
                child_guard += 1;
                let Some((cfourcc, cheader, csize)) = read_isobmff_box_header(file, box_end, cpos)
                else {
                    break;
                };
                let cstart = cpos + cheader;
                let cend = cpos.checked_add(csize).unwrap_or(box_end).min(box_end);
                if &cfourcc == b"uuid" && cend.saturating_sub(cstart) >= 16 {
                    let mut uuid = [0u8; 16];
                    if file.seek(SeekFrom::Start(cstart)).is_ok()
                        && file.read_exact(&mut uuid).is_ok()
                        && uuid == CANON_MOOV_UUID
                    {
                        parse_canon_moov_uuid(
                            file,
                            cstart + 16,
                            cend,
                            &mut orientation,
                            &mut thmb_jpeg,
                        );
                    }
                }
                if cend <= cpos {
                    break;
                }
                cpos = cend;
            }
        } else if &fourcc == b"uuid" && box_end.saturating_sub(payload_start) >= 24 {
            let mut uuid = [0u8; 16];
            if file.seek(SeekFrom::Start(payload_start)).is_ok()
                && file.read_exact(&mut uuid).is_ok()
                && uuid == CANON_PRVW_UUID
            {
                // Inside PRVW UUID box, after 8 extra bytes (or immediate PRVW box), find PRVW child box.
                prvw_jpeg = extract_cr3_prvw_box(file, payload_start + 16, box_end);
            }
        }

        if box_end <= pos {
            break;
        }
        pos = box_end;
    }

    let chosen = prvw_jpeg.or(thmb_jpeg)?;
    let dims = parse_jpeg_dimensions(&chosen);
    Some(Cr3DirectPreview {
        jpeg_bytes: chosen,
        dims,
        orientation,
    })
}

fn read_isobmff_box_header(file: &mut File, limit: u64, pos: u64) -> Option<([u8; 4], u64, u64)> {
    if pos + 8 > limit {
        return None;
    }
    file.seek(SeekFrom::Start(pos)).ok()?;
    let mut b = [0u8; 8];
    file.read_exact(&mut b).ok()?;
    let size32 = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    let fourcc = [b[4], b[5], b[6], b[7]];
    match size32 {
        0 => Some((fourcc, 8, limit - pos)),
        1 => {
            if pos + 16 > limit {
                return None;
            }
            let mut ext = [0u8; 8];
            file.read_exact(&mut ext).ok()?;
            let size64 = u64::from_be_bytes(ext);
            if size64 < 16 {
                return None;
            }
            Some((fourcc, 16, size64))
        }
        s if s >= 8 => Some((fourcc, 8, u64::from(s))),
        _ => None,
    }
}

fn parse_canon_moov_uuid(
    file: &mut File,
    start: u64,
    end: u64,
    orientation: &mut u16,
    thmb_jpeg: &mut Option<Vec<u8>>,
) {
    let mut pos = start;
    let mut guard = 0usize;
    while pos + 8 <= end && guard < 32 {
        guard += 1;
        let Some((fourcc, hdr_len, size)) = read_isobmff_box_header(file, end, pos) else {
            break;
        };
        let pstart = pos + hdr_len;
        let pend = pos.checked_add(size).unwrap_or(end).min(end);
        let plen = pend.saturating_sub(pstart);

        if &fourcc == b"CMT1" && (8..=256 * 1024).contains(&plen) {
            let mut tiff = vec![0u8; plen as usize];
            if file.seek(SeekFrom::Start(pstart)).is_ok() && file.read_exact(&mut tiff).is_ok() {
                if let Some(summary) = parse_exif_tiff_block(&tiff) {
                    *orientation = summary.ifd0_orientation;
                }
            }
        } else if &fourcc == b"THMB" && (24..=2 * 1024 * 1024).contains(&plen) {
            let mut buf = vec![0u8; plen as usize];
            if file.seek(SeekFrom::Start(pstart)).is_ok() && file.read_exact(&mut buf).is_ok() {
                if let Some(soi) = find_jpeg_soi_prefix(&buf, 32) {
                    *thmb_jpeg = Some(buf[soi..].to_vec());
                }
            }
        }

        if pend <= pos {
            break;
        }
        pos = pend;
    }
}

fn extract_cr3_prvw_box(file: &mut File, start: u64, end: u64) -> Option<Vec<u8>> {
    // PRVW UUID box in CR3 has an 8-byte header before the `PRVW` child box (or starts directly with `PRVW`).
    for offset in [start, start.saturating_add(8)] {
        if offset + 24 > end {
            continue;
        }
        if let Some((fourcc, hdr_len, size)) = read_isobmff_box_header(file, end, offset) {
            if &fourcc == b"PRVW" {
                let pstart = offset + hdr_len;
                let pend = offset.checked_add(size)?.min(end);
                let plen = pend.saturating_sub(pstart);
                if !(16..=MAX_EMBEDDED_PREVIEW_BYTES).contains(&plen) {
                    return None;
                }
                file.seek(SeekFrom::Start(pstart)).ok()?;
                let mut buf = vec![0u8; plen as usize];
                file.read_exact(&mut buf).ok()?;
                // Standard PRVW payload: 6 unknown, 2 width, 2 height, 2 unknown, 4 jpeg_size, then JPEG.
                if let Some(soi) = find_jpeg_soi_prefix(&buf, 32) {
                    return Some(buf[soi..].to_vec());
                }
            }
        }
    }
    None
}

fn find_jpeg_soi_prefix(buf: &[u8], max_scan: usize) -> Option<usize> {
    let limit = buf.len().saturating_sub(2).min(max_scan);
    (0..=limit).find(|&i| buf[i] == 0xFF && buf[i + 1] == 0xD8 && buf[i + 2] == 0xFF)
}

// ============================================================================
// Stage 2b: `rawler` Fallback for Proprietary RAWs (CR3 full_image / RAF / X3F / MakerNotes)
// ============================================================================

pub(crate) fn extract_via_rawler(path: &Path, variant: ThumbVariant) -> Result<ExtractedImage> {
    let path_owned = path.to_path_buf();
    let outcome = std::panic::catch_unwind(move || extract_via_rawler_inner(&path_owned, variant));
    match outcome {
        Ok(res) => res,
        Err(_) => Err(ThumbError::Decode {
            path: path.display().to_string(),
            reason: "RAW decoder panicked on malformed input".into(),
        }),
    }
}

fn extract_via_rawler_inner(path: &Path, variant: ThumbVariant) -> Result<ExtractedImage> {
    let rawsource = RawSource::new(path).map_err(|e| ThumbError::io(path, e))?;
    let decoder = rawler::get_decoder(&rawsource).map_err(|e| ThumbError::Decode {
        path: path.display().to_string(),
        reason: format!("rawler decoder init failed: {e}"),
    })?;
    let params = RawDecodeParams::default();

    let orientation = decoder
        .raw_metadata(&rawsource, &params)
        .ok()
        .and_then(|md| md.exif.orientation)
        .filter(|&o| (1..=8).contains(&o))
        .unwrap_or(1);

    // Try embedded previews first (ZERO demosaicing!).
    let preview_img = match variant {
        ThumbVariant::Grid => decoder
            .preview_image(&rawsource, &params)
            .ok()
            .flatten()
            .or_else(|| decoder.full_image(&rawsource, &params).ok().flatten())
            .or_else(|| decoder.thumbnail_image(&rawsource, &params).ok().flatten()),
        ThumbVariant::Medium => {
            let p = decoder.preview_image(&rawsource, &params).ok().flatten();
            if p.as_ref().is_some_and(|img| img.width().max(img.height()) >= variant.max_edge()) {
                p
            } else {
                decoder
                    .full_image(&rawsource, &params)
                    .ok()
                    .flatten()
                    .or(p)
                    .or_else(|| decoder.thumbnail_image(&rawsource, &params).ok().flatten())
            }
        }
        ThumbVariant::Preview => decoder
            .full_image(&rawsource, &params)
            .ok()
            .flatten()
            .or_else(|| decoder.preview_image(&rawsource, &params).ok().flatten())
            .or_else(|| decoder.thumbnail_image(&rawsource, &params).ok().flatten()),
    };

    if let Some(dyn_img) = preview_img {
        let rgb = dyn_img.to_rgb8();
        let (width, height) = rgb.dimensions();
        return Ok(ExtractedImage::Rgb8 {
            width,
            height,
            pixels: rgb.into_raw(),
            orientation,
            stage: ExtractionStage::RawPreview,
        });
    }

    // Last-resort fast 2x2 Bayer quarter-res fallback ONLY when genuinely zero embedded preview exists.
    let raw = decoder
        .raw_image(&rawsource, &params, false)
        .map_err(|e| ThumbError::Decode {
            path: path.display().to_string(),
            reason: format!("No embedded preview and raw sensor decode failed: {e}"),
        })?;

    quick_bayer_preview(&raw, orientation, path)
}

/// Fast 2x2 subsampled Bayer preview (no full demosaic) used ONLY when a RAW has zero embedded preview.
fn quick_bayer_preview(
    raw: &rawler::RawImage,
    orientation: u16,
    path: &Path,
) -> Result<ExtractedImage> {
    let w = raw.width;
    let h = raw.height;
    if w < 2 || h < 2 {
        return Err(ThumbError::Decode {
            path: path.display().to_string(),
            reason: "RAW sensor dimensions too small".into(),
        });
    }

    let rawler::RawImageData::Integer(ref samples) = raw.data else {
        return Err(ThumbError::Decode {
            path: path.display().to_string(),
            reason: "Unsupported float RAW sensor data without preview".into(),
        });
    };

    let cpp = raw.cpp.max(1);
    if samples.len() < w * h * cpp {
        return Err(ThumbError::Decode {
            path: path.display().to_string(),
            reason: "Truncated RAW sensor buffer".into(),
        });
    }

    let white = raw
        .whitelevel
        .0
        .first()
        .copied()
        .filter(|&v| v > 0)
        .unwrap_or(65535) as f32;
    let black = raw.blacklevel.levels.first().map_or(0.0, |r| r.as_f32());
    let scale = 1.0 / (white - black).max(1.0);

    if cpp >= 3 {
        // Already RGB/3-channel linear raw (e.g. Linear DNG) -> fast 8-bit gamma convert.
        let mut pixels = vec![0u8; w * h * 3];
        for i in 0..(w * h) {
            for c in 0..3 {
                let v = ((samples[i * cpp + c] as f32 - black) * scale).clamp(0.0, 1.0);
                pixels[i * 3 + c] = (v.powf(1.0 / 2.2) * 255.0).round() as u8;
            }
        }
        return Ok(ExtractedImage::Rgb8 {
            width: w as u32,
            height: h as u32,
            pixels,
            orientation,
            stage: ExtractionStage::FullDecode,
        });
    }

    // 1-channel CFA: map each 2x2 quad -> 1 RGB pixel (quarter resolution, super fast).
    let out_w = w / 2;
    let out_h = h / 2;
    let mut pixels = vec![0u8; out_w * out_h * 3];
    let wb = raw.wb_coeffs;
    let wb_r = if wb[0].is_finite() && wb[0] > 0.0 { wb[0] } else { 1.0 };
    let wb_g = if wb[1].is_finite() && wb[1] > 0.0 { wb[1] } else { 1.0 };
    let wb_b = if wb[2].is_finite() && wb[2] > 0.0 { wb[2] } else { 1.0 };
    let wb_min = wb_r.min(wb_g).min(wb_b).max(0.001);
    let (nr, ng, nb) = (wb_r / wb_min, wb_g / wb_min, wb_b / wb_min);

    for oy in 0..out_h {
        let y0 = oy * 2;
        let row0 = y0 * w;
        let row1 = (y0 + 1) * w;
        for ox in 0..out_w {
            let x0 = ox * 2;
            let p00 = ((samples[row0 + x0] as f32 - black) * scale).max(0.0);
            let p01 = ((samples[row0 + x0 + 1] as f32 - black) * scale).max(0.0);
            let p10 = ((samples[row1 + x0] as f32 - black) * scale).max(0.0);
            let p11 = ((samples[row1 + x0 + 1] as f32 - black) * scale).max(0.0);

            let r = (p00 * nr).clamp(0.0, 1.0).powf(1.0 / 2.2);
            let g = (((p01 + p10) * 0.5) * ng).clamp(0.0, 1.0).powf(1.0 / 2.2);
            let b = (p11 * nb).clamp(0.0, 1.0).powf(1.0 / 2.2);

            let idx = (oy * out_w + ox) * 3;
            pixels[idx] = (r * 255.0).round() as u8;
            pixels[idx + 1] = (g * 255.0).round() as u8;
            pixels[idx + 2] = (b * 255.0).round() as u8;
        }
    }

    Ok(ExtractedImage::Rgb8 {
        width: out_w as u32,
        height: out_h as u32,
        pixels,
        orientation,
        stage: ExtractionStage::FullDecode,
    })
}

// ============================================================================
// Non-JPEG EXIF Orientation Sniffer (PNG `eXIf` / WebP `EXIF`) & Magic Helpers
// ============================================================================

fn sniff_non_jpeg_orientation(file: &mut File, file_len: u64, magic: &[u8]) -> u16 {
    if is_png_magic(magic) {
        return sniff_png_exif_orientation(file, file_len).unwrap_or(1);
    }
    if is_webp_magic(magic) {
        return sniff_webp_exif_orientation(file, file_len).unwrap_or(1);
    }
    1
}

fn sniff_png_exif_orientation(file: &mut File, file_len: u64) -> Option<u16> {
    let mut pos = 8u64;
    let mut chunks = 0usize;
    while pos + 12 <= file_len && chunks < 64 {
        chunks += 1;
        file.seek(SeekFrom::Start(pos)).ok()?;
        let mut hdr = [0u8; 8];
        file.read_exact(&mut hdr).ok()?;
        let len = u64::from(u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]));
        let tag = &hdr[4..8];
        if tag == b"eXIf" && (8..=256 * 1024).contains(&len) && pos + 8 + len <= file_len {
            let mut tiff = vec![0u8; len as usize];
            file.read_exact(&mut tiff).ok()?;
            return parse_exif_tiff_block(&tiff).map(|s| s.ifd0_orientation);
        }
        if tag == b"IEND" {
            break;
        }
        pos = pos.checked_add(12)?.checked_add(len)?;
    }
    None
}

fn sniff_webp_exif_orientation(file: &mut File, file_len: u64) -> Option<u16> {
    let mut pos = 12u64;
    let mut chunks = 0usize;
    while pos + 8 <= file_len && chunks < 64 {
        chunks += 1;
        file.seek(SeekFrom::Start(pos)).ok()?;
        let mut hdr = [0u8; 8];
        file.read_exact(&mut hdr).ok()?;
        let tag = &hdr[0..4];
        let len = u64::from(u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]));
        if tag == b"EXIF" && (8..=256 * 1024).contains(&len) && pos + 8 + len <= file_len {
            let mut payload = vec![0u8; len as usize];
            file.read_exact(&mut payload).ok()?;
            let tiff = payload.strip_prefix(b"Exif\0\0").unwrap_or(&payload);
            return parse_exif_tiff_block(tiff).map(|s| s.ifd0_orientation);
        }
        let padded = len + (len & 1);
        pos = pos.checked_add(8)?.checked_add(padded)?;
    }
    None
}

#[inline]
fn is_jpeg_magic(b: &[u8]) -> bool {
    b.len() >= 2 && b[0] == 0xFF && b[1] == 0xD8
}

#[inline]
fn is_tiff_like_magic(b: &[u8]) -> bool {
    if b.len() < 4 {
        return false;
    }
    matches!(
        &b[0..4],
        b"II\x2A\x00"
            | b"MM\x00\x2A"
            | b"II\x2B\x00"
            | b"MM\x00\x2B"
            | b"IIRO"
            | b"IIRS"
            | b"II\x55\x00"
    )
}

#[inline]
fn is_olympus_orf_magic(b: &[u8]) -> bool {
    b.len() >= 4 && matches!(&b[0..4], b"IIRO" | b"IIRS")
}

#[inline]
fn is_panasonic_rw2_magic(b: &[u8]) -> bool {
    b.len() >= 4 && &b[0..4] == b"II\x55\x00"
}

#[inline]
fn is_raf_magic(b: &[u8]) -> bool {
    b.len() >= 16 && &b[0..16] == b"FUJIFILMCCD-RAW "
}

#[inline]
fn is_cr3_isobmff_magic(b: &[u8]) -> bool {
    b.len() >= 12 && &b[4..8] == b"ftyp" && &b[8..12] == b"crx "
}

#[inline]
fn is_png_magic(b: &[u8]) -> bool {
    b.len() >= 8 && &b[0..8] == b"\x89PNG\r\n\x1a\n"
}

#[inline]
fn is_webp_magic(b: &[u8]) -> bool {
    b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP"
}

#[inline]
fn is_mp4_mov_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("mp4")
                || ext.eq_ignore_ascii_case("mov")
                || ext.eq_ignore_ascii_case("m4v")
        })
}

#[inline]
fn is_mp4_mov_magic(b: &[u8], has_video_ext: bool) -> bool {
    if b.len() < 8 {
        return false;
    }
    if &b[4..8] == b"ftyp" {
        if b.len() < 12 {
            return has_video_ext;
        }
        let brand = &b[8..12];
        // Never treat Canon CR3 (`crx `) or still HEIF/AVIF images as video containers.
        if matches!(brand, b"crx " | b"heic" | b"heix" | b"hevc" | b"mif1" | b"msf1" | b"avif" | b"avis") {
            return false;
        }
        if matches!(
            brand,
            b"isom"
                | b"iso2"
                | b"iso3"
                | b"iso4"
                | b"iso5"
                | b"iso6"
                | b"mp41"
                | b"mp42"
                | b"M4V "
                | b"M4A "
                | b"M4B "
                | b"qt  "
                | b"avc1"
                | b"mp4v"
                | b"3gp4"
                | b"3gp5"
                | b"3gp6"
                | b"MSNV"
                | b"XAVC"
                | b"f4v "
                | b"dash"
        ) {
            return true;
        }
        return has_video_ext;
    }
    // Legacy QuickTime `.mov` files may begin directly with `moov`, `mdat`, `wide`, `free`, or `skip`.
    has_video_ext && matches!(&b[4..8], b"moov" | b"mdat" | b"wide" | b"free" | b"skip" | b"pnot")
}

// ============================================================================
// MP4 / MOV Embedded QuickTime `covr` Extractor & Darkroom Video-Card Renderer
// ============================================================================

/// Walk top-level MP4/MOV boxes via seek (skipping `mdat` in O(1)) looking for an embedded
/// QuickTime `covr` JPEG or PNG atom under `moov/udta/meta/ilst/covr/data` or `moov/meta/ilst/covr/data`.
fn scan_mp4_covr_preview(file: &mut File, file_len: u64, path: &Path) -> Option<ExtractedImage> {
    let mut pos = 0u64;
    let mut guard = 0usize;
    while pos + 8 <= file_len && guard < 128 {
        guard += 1;
        let (fourcc, hdr_len, size) = read_isobmff_box_header(file, file_len, pos)?;
        let pstart = pos + hdr_len;
        let pend = pos.checked_add(size)?.min(file_len);
        if &fourcc == b"moov" && pend > pstart {
            if let Some(img) = scan_moov_for_covr(file, pstart, pend, path) {
                return Some(img);
            }
        }
        if pend <= pos {
            break;
        }
        pos = pend;
    }
    None
}

fn scan_moov_for_covr(
    file: &mut File,
    start: u64,
    end: u64,
    path: &Path,
) -> Option<ExtractedImage> {
    let mut pos = start;
    let mut guard = 0usize;
    while pos + 8 <= end && guard < 128 {
        guard += 1;
        let (fourcc, hdr_len, size) = read_isobmff_box_header(file, end, pos)?;
        let pstart = pos + hdr_len;
        let pend = pos.checked_add(size)?.min(end);
        if &fourcc == b"udta" && pend > pstart {
            if let Some(img) = scan_udta_for_covr(file, pstart, pend, path) {
                return Some(img);
            }
        } else if &fourcc == b"meta" && pend > pstart {
            if let Some(img) = scan_meta_for_covr(file, pstart, pend, path) {
                return Some(img);
            }
        }
        if pend <= pos {
            break;
        }
        pos = pend;
    }
    None
}

fn scan_udta_for_covr(
    file: &mut File,
    start: u64,
    end: u64,
    path: &Path,
) -> Option<ExtractedImage> {
    let mut pos = start;
    let mut guard = 0usize;
    while pos + 8 <= end && guard < 64 {
        guard += 1;
        let (fourcc, hdr_len, size) = read_isobmff_box_header(file, end, pos)?;
        let pstart = pos + hdr_len;
        let pend = pos.checked_add(size)?.min(end);
        if &fourcc == b"meta" && pend > pstart {
            if let Some(img) = scan_meta_for_covr(file, pstart, pend, path) {
                return Some(img);
            }
        }
        if pend <= pos {
            break;
        }
        pos = pend;
    }
    None
}

fn scan_meta_for_covr(
    file: &mut File,
    start: u64,
    end: u64,
    path: &Path,
) -> Option<ExtractedImage> {
    // ISO BMFF `meta` is a FullBox (4-byte version/flags prefix), whereas legacy QuickTime `meta`
    // omits the 4-byte prefix. Probe standard FullBox offset first, then direct offset.
    for child_start in [start.saturating_add(4), start] {
        if child_start + 8 > end {
            continue;
        }
        let mut pos = child_start;
        let mut guard = 0usize;
        while pos + 8 <= end && guard < 64 {
            guard += 1;
            let Some((fourcc, hdr_len, size)) = read_isobmff_box_header(file, end, pos) else {
                break;
            };
            let pstart = pos + hdr_len;
            let pend = pos.checked_add(size).unwrap_or(end).min(end);
            if &fourcc == b"ilst" && pend > pstart {
                if let Some(img) = scan_ilst_for_covr(file, pstart, pend, path) {
                    return Some(img);
                }
            }
            if pend <= pos {
                break;
            }
            pos = pend;
        }
    }
    None
}

fn scan_ilst_for_covr(
    file: &mut File,
    start: u64,
    end: u64,
    path: &Path,
) -> Option<ExtractedImage> {
    let mut pos = start;
    let mut guard = 0usize;
    while pos + 8 <= end && guard < 128 {
        guard += 1;
        let (fourcc, hdr_len, size) = read_isobmff_box_header(file, end, pos)?;
        let pstart = pos + hdr_len;
        let pend = pos.checked_add(size)?.min(end);
        if &fourcc == b"covr" && pend > pstart {
            if let Some(img) = extract_covr_data_box(file, pstart, pend, path) {
                return Some(img);
            }
        }
        if pend <= pos {
            break;
        }
        pos = pend;
    }
    None
}

fn extract_covr_data_box(
    file: &mut File,
    start: u64,
    end: u64,
    path: &Path,
) -> Option<ExtractedImage> {
    let mut pos = start;
    let mut guard = 0usize;
    while pos + 8 <= end && guard < 16 {
        guard += 1;
        let (fourcc, hdr_len, size) = read_isobmff_box_header(file, end, pos)?;
        let pstart = pos + hdr_len;
        let pend = pos.checked_add(size)?.min(end);
        if &fourcc == b"data" && pend.saturating_sub(pstart) > 16 {
            // `data` box body: [type_indicator: 4][locale: 4][raw image bytes...]
            let img_start = pstart + 8;
            let img_len = pend - img_start;
            if (64..=MAX_MP4_COVR_BYTES).contains(&img_len) {
                file.seek(SeekFrom::Start(img_start)).ok()?;
                let mut payload = vec![0u8; img_len as usize];
                file.read_exact(&mut payload).ok()?;
                if is_jpeg_magic(&payload) {
                    let orient = parse_jpeg_exif_header(
                        &payload[..payload.len().min(JPEG_HEADER_PEEK_BYTES)],
                    )
                    .ifd0_orientation;
                    return Some(ExtractedImage::Jpeg {
                        bytes: payload,
                        orientation: orient,
                        stage: ExtractionStage::RawPreview,
                    });
                }
                if is_png_magic(&payload) {
                    if let Ok(dyn_img) =
                        image::load_from_memory_with_format(&payload, image::ImageFormat::Png)
                    {
                        if let Ok((w, h, pixels)) = dynamic_image_to_rgb8(dyn_img, path) {
                            return Some(ExtractedImage::Rgb8 {
                                width: w,
                                height: h,
                                pixels,
                                orientation: 1,
                                stage: ExtractionStage::RawPreview,
                            });
                        }
                    }
                }
            }
        }
        if pend <= pos {
            break;
        }
        pos = pend;
    }
    None
}

/// Render a crisp 320×200 Darkroom Neutral video-card thumbnail (dark graphite frame, subtle
/// 1px border, anti-aliased circular badge, and optically centered geometric play triangle).
fn render_video_card_rgb8() -> (u32, u32, Vec<u8>) {
    const W: u32 = 320;
    const H: u32 = 200;
    const CX: f32 = 160.0;
    const CY: f32 = 100.0;
    const RING_R: f32 = 34.0;
    const RING_THICK: f32 = 1.6;

    // Optically centered equilateral-ish right-pointing play triangle inside the circle.
    let v0 = (CX - 9.5, CY - 14.5);
    let v1 = (CX - 9.5, CY + 14.5);
    let v2 = (CX + 15.5, CY);

    let mut pixels = vec![0u8; (W as usize) * (H as usize) * 3];

    let blend = |bg: [f32; 3], fg: [f32; 3], alpha: f32| -> [f32; 3] {
        let a = alpha.clamp(0.0, 1.0);
        [
            bg[0] * (1.0 - a) + fg[0] * a,
            bg[1] * (1.0 - a) + fg[1] * a,
            bg[2] * (1.0 - a) + fg[2] * a,
        ]
    };

    for y in 0..H {
        let fy = y as f32 + 0.5;
        let ny = (fy - CY) / (H as f32 * 0.5);
        let row_off = (y as usize) * (W as usize) * 3;
        for x in 0..W {
            let fx = x as f32 + 0.5;
            let nx = (fx - CX) / (W as f32 * 0.5);

            // Subtle darkroom neutral graphite radial vignette (#1A1A1E center -> #121215 edge).
            let vig = (nx * nx + ny * ny).sqrt().min(1.4) / 1.4;
            let mut col = [
                26.0 - vig * 8.0,
                26.0 - vig * 8.0,
                30.0 - vig * 9.0,
            ];

            // Subtle 1px darkroom border inset 1px (#323238).
            let is_border = (x == 1 || x == W - 2) && (1..=H - 2).contains(&y)
                || (y == 1 || y == H - 2) && (1..=W - 2).contains(&x);
            if is_border {
                col = [50.0, 50.0, 56.0];
            }

            // Anti-aliased circular badge (#24242A fill + #3F3F46 ring).
            let dist_c = ((fx - CX) * (fx - CX) + (fy - CY) * (fy - CY)).sqrt();
            let fill_alpha = (RING_R - dist_c + 0.5).clamp(0.0, 1.0);
            if fill_alpha > 0.0 {
                col = blend(col, [36.0, 36.0, 42.0], fill_alpha);
            }
            let ring_dist = (dist_c - RING_R).abs();
            let ring_alpha = (RING_THICK * 0.5 + 0.6 - ring_dist).clamp(0.0, 1.0);
            if ring_alpha > 0.0 {
                col = blend(col, [78.0, 78.0, 88.0], ring_alpha);
            }

            // Anti-aliased geometric play triangle (#E4E4E7) via signed edge distance.
            let tri_sdf = triangle_signed_distance(fx, fy, v0, v1, v2);
            let tri_alpha = (0.6 - tri_sdf).clamp(0.0, 1.0);
            if tri_alpha > 0.0 {
                col = blend(col, [228.0, 228.0, 231.0], tri_alpha);
            }

            let idx = row_off + (x as usize) * 3;
            pixels[idx] = col[0].round().clamp(0.0, 255.0) as u8;
            pixels[idx + 1] = col[1].round().clamp(0.0, 255.0) as u8;
            pixels[idx + 2] = col[2].round().clamp(0.0, 255.0) as u8;
        }
    }

    (W, H, pixels)
}

/// Signed distance to triangle `(a, b, c)` (negative inside, positive outside) for crisp AA.
#[inline]
fn triangle_signed_distance(px: f32, py: f32, a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> f32 {
    let edges = [(a, b), (b, c), (c, a)];
    let mut min_dist_sq = f32::MAX;
    let mut inside = true;

    for (p0, p1) in edges {
        let ex = p1.0 - p0.0;
        let ey = p1.1 - p0.1;
        let wx = px - p0.0;
        let wy = py - p0.1;

        // Cross product sign check (a->b->c is CCW in screen coordinates where +y is down).
        let cross = ex * wy - ey * wx;
        if cross > 0.0 {
            inside = false;
        }

        let len_sq = ex * ex + ey * ey;
        let t = ((wx * ex + wy * ey) / len_sq.max(1e-6)).clamp(0.0, 1.0);
        let dx = wx - ex * t;
        let dy = wy - ey * t;
        let d_sq = dx * dx + dy * dy;
        if d_sq < min_dist_sq {
            min_dist_sq = d_sq;
        }
    }

    let dist = min_dist_sq.sqrt();
    if inside { -dist } else { dist }
}

fn extract_video_frame_via_ffmpeg(
    ffmpeg: &Path,
    video_path: &Path,
    variant: ThumbVariant,
) -> Option<Vec<u8>> {
    let max_edge = variant.max_edge().max(320);
    // Try at 1s first (skips fade-from-black intros); fall back to 0s for sub-second clips.
    for seek in ["1", "0"] {
        if let Some(bytes) = run_ffmpeg_grab_once(ffmpeg, video_path, seek, max_edge) {
            return Some(bytes);
        }
    }
    None
}

fn run_ffmpeg_grab_once(
    ffmpeg: &Path,
    video_path: &Path,
    seek_secs: &str,
    max_edge: u32,
) -> Option<Vec<u8>> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let vf = format!("scale='min({max_edge},iw)':-2");
    let mut cmd = Command::new(ffmpeg);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-ss",
        seek_secs,
        "-i",
    ])
    .arg(video_path)
    .args([
        "-frames:v",
        "1",
        "-vf",
        &vf,
        "-q:v",
        "4",
        "-f",
        "image2pipe",
        "-vcodec",
        "mjpeg",
        "pipe:1",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().ok()?;
    let stdout = child.stdout.take()?;

    // Drain stdout on a short-lived thread so pipe buffers never deadlock.
    let reader_handle = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        let mut limited = stdout.take(16 * 1024 * 1024);
        let _ = limited.read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    let exited_ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(15));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };

    let jpeg = reader_handle.join().ok()?;
    if exited_ok && jpeg.len() >= 128 && is_jpeg_magic(&jpeg) {
        Some(jpeg)
    } else {
        None
    }
}

fn read_up_to<R: Read>(reader: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0usize;
    while total < buf.len() {
        match reader.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}
