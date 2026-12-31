use std::cell::RefCell;
use std::path::Path;

use bytes::Bytes;
use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ExtendedColorType};
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::{JpegDecoder, JpegScale};

use crate::error::{Result, ThumbError};
use crate::pipeline::ThumbVariant;

/// Maximum per-thread decode scratch buffer kept warm between thumbnails (32 MiB).
const MAX_RETAINED_SCRATCH_BYTES: usize = 32 * 1024 * 1024;
/// Target capacity when trimming an oversized scratch buffer after an unusually huge image.
const TRIMMED_SCRATCH_BYTES: usize = 8 * 1024 * 1024;

/// Darkroom Neutral graphite matte RGB (`#18181B`) used when compositing transparent PNG/WebP alpha.
const DARKROOM_BG_R: u32 = 24;
const DARKROOM_BG_G: u32 = 24;
const DARKROOM_BG_B: u32 = 27;

struct ThreadScratch {
    resizer: Resizer,
    decode_buf: Vec<u8>,
    resize_buf: Vec<u8>,
    orient_buf: Vec<u8>,
}

impl ThreadScratch {
    fn new() -> Self {
        Self {
            resizer: Resizer::new(),
            decode_buf: Vec::new(),
            resize_buf: Vec::new(),
            orient_buf: Vec::new(),
        }
    }

    #[inline]
    fn ensure_len(buf: &mut Vec<u8>, needed: usize) {
        if buf.len() < needed {
            buf.resize(needed, 0);
        }
    }

    #[inline]
    fn maybe_trim_decode_buf(&mut self) {
        if self.decode_buf.capacity() > MAX_RETAINED_SCRATCH_BYTES {
            self.decode_buf.clear();
            self.decode_buf.shrink_to(TRIMMED_SCRATCH_BYTES);
        }
    }
}

thread_local! {
    /// Per-thread AVX2 `Resizer` + reusable RGB8 pixel scratch buffers (eliminates heap churn
    /// across hundreds of concurrent rayon thumbnail jobs).
    static THREAD_SCRATCH: RefCell<ThreadScratch> = RefCell::new(ThreadScratch::new());
}

/// Decoded RGB8 image buffer along with original logical dimensions before any reduced-IDCT scaling.
#[derive(Debug)]
pub struct DecodedRgb8 {
    pub width: u32,
    pub height: u32,
    /// Original unscaled dimensions (used to preserve exact aspect ratio even with reduced-IDCT).
    pub orig_width: u32,
    pub orig_height: u32,
    pub pixels: Vec<u8>,
}

/// Fused zero-churn hot path: SIMD decode (`zune-jpeg` with tuned `8x/4x/2x` reduced-IDCT) ->
/// AVX2 resize (`fast_image_resize` v6.2) -> post-downscale EXIF orientation -> baseline JPEG encode,
/// reusing `thread_local!` pixel scratch buffers throughout.
pub fn decode_resize_orient_encode_jpeg(
    jpeg_bytes: &[u8],
    orientation: u16,
    variant: ThumbVariant,
    path: &Path,
) -> Result<Bytes> {
    let zune_result = THREAD_SCRATCH.with(|cell| {
        let mut scratch = cell.borrow_mut();
        let res = decode_jpeg_zune_into_scratch(jpeg_bytes, variant, &mut scratch.decode_buf);
        let outcome = match res {
            Ok((w, h, orig_w, orig_h, byte_len)) => {
                let ThreadScratch {
                    resizer,
                    decode_buf,
                    resize_buf,
                    orient_buf,
                } = &mut *scratch;
                Ok(resize_orient_encode_with_scratch(
                    w,
                    h,
                    orig_w,
                    orig_h,
                    &decode_buf[..byte_len],
                    orientation,
                    variant,
                    path,
                    resizer,
                    resize_buf,
                    orient_buf,
                ))
            }
            Err(e) => Err(e),
        };
        scratch.maybe_trim_decode_buf();
        outcome
    });

    if let Ok(encoded_res) = zune_result {
        return encoded_res;
    }

    // Fallback to `image` crate (e.g. exotic CMYK / 12-bit / arithmetic JPEGs).
    let dyn_img = image::load_from_memory_with_format(jpeg_bytes, image::ImageFormat::Jpeg)
        .map_err(|e| ThumbError::Decode {
            path: path.display().to_string(),
            reason: format!("JPEG decode failed: {e}"),
        })?;
    let (width, height, pixels) = dynamic_image_to_rgb8(dyn_img, path)?;
    resize_orient_and_encode_jpeg_slice(
        width,
        height,
        width,
        height,
        &pixels,
        orientation,
        variant,
        path,
    )
}

/// Decode JPEG bytes directly to an owned `DecodedRgb8` using pure-Rust AVX2/SSE `zune-jpeg`,
/// with seamless fallback to the `image` crate.
pub fn decode_jpeg_rgb8(
    jpeg_bytes: &[u8],
    variant: ThumbVariant,
    path: &Path,
) -> Result<DecodedRgb8> {
    let mut buf = Vec::new();
    if let Ok((w, h, orig_w, orig_h, byte_len)) =
        decode_jpeg_zune_into_scratch(jpeg_bytes, variant, &mut buf)
    {
        buf.truncate(byte_len);
        return Ok(DecodedRgb8 {
            width: w,
            height: h,
            orig_width: orig_w,
            orig_height: orig_h,
            pixels: buf,
        });
    }

    let dyn_img = image::load_from_memory_with_format(jpeg_bytes, image::ImageFormat::Jpeg)
        .map_err(|e| ThumbError::Decode {
            path: path.display().to_string(),
            reason: format!("JPEG decode failed: {e}"),
        })?;
    let (width, height, pixels) = dynamic_image_to_rgb8(dyn_img, path)?;
    Ok(DecodedRgb8 {
        width,
        height,
        orig_width: width,
        orig_height: height,
        pixels,
    })
}

fn decode_jpeg_zune_into_scratch(
    jpeg_bytes: &[u8],
    variant: ThumbVariant,
    decode_buf: &mut Vec<u8>,
) -> std::result::Result<(u32, u32, u32, u32, usize), String> {
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGB)
        .set_max_width(32768)
        .set_max_height(32768);

    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg_bytes), options);
    decoder
        .decode_headers()
        .map_err(|e| format!("zune headers: {e}"))?;

    let (orig_w, orig_h) = decoder
        .dimensions()
        .ok_or_else(|| "missing JPEG dimensions".to_string())?;
    let orig_w = orig_w as u32;
    let orig_h = orig_h as u32;
    if orig_w == 0 || orig_h == 0 {
        return Err("zero JPEG dimensions".into());
    }

    // Attempt reduced-IDCT (`1/8`, `1/4`, `1/2`) straight into reusable `decode_buf`.
    let out_cs = decoder.output_colorspace();
    if let Some(scale) = choose_idct_scale(orig_w, orig_h, variant) {
        if out_cs == Some(ColorSpace::RGB) {
            if let (Some(buf_size), Some((sw, sh))) = (
                decoder.scaled_output_buffer_size(scale),
                decoder.scaled_dimensions(scale),
            ) {
                if sw > 0 && sh > 0 && buf_size == sw * sh * 3 {
                    ThreadScratch::ensure_len(decode_buf, buf_size);
                    if decoder
                        .decode_scaled_into(scale, &mut decode_buf[..buf_size])
                        .is_ok()
                    {
                        return Ok((sw as u32, sh as u32, orig_w, orig_h, buf_size));
                    }
                    // Scaled IDCT failed for this stream -> recreate decoder cleanly for full decode.
                    let mut full_dec =
                        JpegDecoder::new_with_options(ZCursor::new(jpeg_bytes), options);
                    full_dec
                        .decode_headers()
                        .map_err(|e| format!("zune full headers: {e}"))?;
                    return decode_zune_full_into(&mut full_dec, orig_w, orig_h, decode_buf);
                }
            }
        }
    }

    decode_zune_full_into(&mut decoder, orig_w, orig_h, decode_buf)
}

fn decode_zune_full_into(
    decoder: &mut JpegDecoder<ZCursor<&[u8]>>,
    orig_w: u32,
    orig_h: u32,
    decode_buf: &mut Vec<u8>,
) -> std::result::Result<(u32, u32, u32, u32, usize), String> {
    let expected = (orig_w as usize)
        .checked_mul(orig_h as usize)
        .and_then(|p| p.checked_mul(3))
        .ok_or_else(|| "pixel buffer overflow".to_string())?;

    if decoder.output_colorspace() == Some(ColorSpace::RGB)
        && decoder.output_buffer_size() == Some(expected)
    {
        ThreadScratch::ensure_len(decode_buf, expected);
        decoder
            .decode_into(&mut decode_buf[..expected])
            .map_err(|e| format!("zune decode_into: {e}"))?;
        let (w, h) = decoder
            .dimensions()
            .map(|(w, h)| (w as u32, h as u32))
            .unwrap_or((orig_w, orig_h));
        let actual = (w as usize)
            .checked_mul(h as usize)
            .and_then(|p| p.checked_mul(3))
            .ok_or_else(|| "pixel buffer overflow".to_string())?;
        if actual == expected {
            return Ok((w, h, w, h, actual));
        }
    }

    // Fallback path (e.g. DNL height unknown until entropy decode).
    let pixels = decoder.decode().map_err(|e| format!("zune decode: {e}"))?;
    let (w, h) = decoder
        .dimensions()
        .map(|(w, h)| (w as u32, h as u32))
        .unwrap_or((orig_w, orig_h));
    let actual = (w as usize)
        .checked_mul(h as usize)
        .and_then(|p| p.checked_mul(3))
        .ok_or_else(|| "pixel buffer overflow".to_string())?;
    if pixels.len() != actual {
        return Err(format!(
            "unexpected zune pixel length {} != {} ({:?})",
            pixels.len(),
            actual,
            decoder.output_colorspace()
        ));
    }
    ThreadScratch::ensure_len(decode_buf, actual);
    decode_buf[..actual].copy_from_slice(&pixels);
    Ok((w, h, w, h, actual))
}

/// Choose an optimal reduced-IDCT factor (`8x / 4x / 2x` thresholds) so scaled dimensions always
/// stay `>= target` while slashing 24–50 MP JPEG decode CPU and scratch RAM by 4×–16×.
#[inline]
pub(crate) fn choose_idct_scale(
    orig_w: u32,
    orig_h: u32,
    variant: ThumbVariant,
) -> Option<JpegScale> {
    let long_edge = orig_w.max(orig_h);
    let target = variant.max_edge();
    if long_edge >= target.saturating_mul(8) {
        Some(JpegScale::Eighth)
    } else if long_edge >= target.saturating_mul(4) {
        Some(JpegScale::Quarter)
    } else if long_edge >= target.saturating_mul(2) {
        Some(JpegScale::Half)
    } else {
        None
    }
}

/// Convert any `DynamicImage` into packed RGB8, compositing alpha channels cleanly over
/// Darkroom Neutral graphite (`#18181B`) so transparent PNG/WebP images look sharp on JPEG output.
pub(crate) fn dynamic_image_to_rgb8(
    dyn_img: DynamicImage,
    path: &Path,
) -> Result<(u32, u32, Vec<u8>)> {
    let (width, height, pixels) = match dyn_img {
        DynamicImage::ImageRgb8(rgb) => {
            let (w, h) = rgb.dimensions();
            (w, h, rgb.into_raw())
        }
        DynamicImage::ImageRgba8(rgba) => {
            let (w, h) = rgba.dimensions();
            let raw = rgba.into_raw();
            let pixels = composite_rgba8_on_darkroom(&raw);
            (w, h, pixels)
        }
        other if other.color().has_alpha() => {
            let rgba = other.to_rgba8();
            let (w, h) = rgba.dimensions();
            let pixels = composite_rgba8_on_darkroom(&rgba.into_raw());
            (w, h, pixels)
        }
        other => {
            let rgb = other.to_rgb8();
            let (w, h) = rgb.dimensions();
            (w, h, rgb.into_raw())
        }
    };

    if width == 0 || height == 0 {
        return Err(ThumbError::Decode {
            path: path.display().to_string(),
            reason: "Decoded image has zero dimensions".into(),
        });
    }
    Ok((width, height, pixels))
}

#[inline]
fn composite_rgba8_on_darkroom(rgba: &[u8]) -> Vec<u8> {
    let pixel_count = rgba.len() / 4;
    let mut rgb = Vec::with_capacity(pixel_count * 3);
    for px in rgba.as_chunks::<4>().0 {
        let a = u32::from(px[3]);
        if a == 255 {
            rgb.push(px[0]);
            rgb.push(px[1]);
            rgb.push(px[2]);
        } else if a == 0 {
            rgb.push(DARKROOM_BG_R as u8);
            rgb.push(DARKROOM_BG_G as u8);
            rgb.push(DARKROOM_BG_B as u8);
        } else {
            let inv = 255 - a;
            let r = (u32::from(px[0]) * a + DARKROOM_BG_R * inv + 127) / 255;
            let g = (u32::from(px[1]) * a + DARKROOM_BG_G * inv + 127) / 255;
            let b = (u32::from(px[2]) * a + DARKROOM_BG_B * inv + 127) / 255;
            rgb.push(r as u8);
            rgb.push(g as u8);
            rgb.push(b as u8);
        }
    }
    rgb
}

/// Decode a non-JPEG file (PNG, WebP, plain TIFF) into packed RGB8 via the `image` crate.
pub fn decode_file_image_rgb8(path: &Path) -> Result<DecodedRgb8> {
    let dyn_img = image::open(path).map_err(|e| ThumbError::Decode {
        path: path.display().to_string(),
        reason: format!("Image decode failed: {e}"),
    })?;
    let (width, height, pixels) = dynamic_image_to_rgb8(dyn_img, path)?;
    Ok(DecodedRgb8 {
        width,
        height,
        orig_width: width,
        orig_height: height,
        pixels,
    })
}

/// Compute aspect-ratio-preserving target dimensions bounded by `max_edge` (never upscales).
pub fn fit_dimensions(orig_w: u32, orig_h: u32, max_edge: u32) -> (u32, u32) {
    if orig_w == 0 || orig_h == 0 || max_edge == 0 {
        return (orig_w.max(1), orig_h.max(1));
    }
    if orig_w <= max_edge && orig_h <= max_edge {
        return (orig_w, orig_h);
    }
    if orig_w >= orig_h {
        let dst_w = max_edge;
        let dst_h = ((u64::from(orig_h) * u64::from(max_edge) + u64::from(orig_w) / 2)
            / u64::from(orig_w))
        .max(1) as u32;
        (dst_w, dst_h)
    } else {
        let dst_h = max_edge;
        let dst_w = ((u64::from(orig_w) * u64::from(max_edge) + u64::from(orig_h) / 2)
            / u64::from(orig_h))
        .max(1) as u32;
        (dst_w, dst_h)
    }
}

/// Resize packed RGB8 pixels using AVX2 `fast_image_resize` v6.2, then apply EXIF orientation
/// (post-downscale so rotation takes microseconds!), and encode as compact RGB8 JPEG bytes.
pub fn resize_orient_and_encode_jpeg(
    decoded: DecodedRgb8,
    orientation: u16,
    variant: ThumbVariant,
    path: &Path,
) -> Result<Bytes> {
    resize_orient_and_encode_jpeg_slice(
        decoded.width,
        decoded.height,
        decoded.orig_width,
        decoded.orig_height,
        &decoded.pixels,
        orientation,
        variant,
        path,
    )
}

/// Zero-copy slice variant of [`resize_orient_and_encode_jpeg`] using `thread_local!` scratch buffers.
#[allow(clippy::too_many_arguments)]
pub fn resize_orient_and_encode_jpeg_slice(
    width: u32,
    height: u32,
    orig_width: u32,
    orig_height: u32,
    pixels: &[u8],
    orientation: u16,
    variant: ThumbVariant,
    path: &Path,
) -> Result<Bytes> {
    THREAD_SCRATCH.with(|cell| {
        let mut scratch = cell.borrow_mut();
        let ThreadScratch {
            resizer,
            resize_buf,
            orient_buf,
            ..
        } = &mut *scratch;
        resize_orient_encode_with_scratch(
            width,
            height,
            orig_width,
            orig_height,
            pixels,
            orientation,
            variant,
            path,
            resizer,
            resize_buf,
            orient_buf,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn resize_orient_encode_with_scratch(
    src_w: u32,
    src_h: u32,
    orig_w: u32,
    orig_h: u32,
    src_pixels: &[u8],
    orientation: u16,
    variant: ThumbVariant,
    path: &Path,
    resizer: &mut Resizer,
    resize_buf: &mut Vec<u8>,
    orient_buf: &mut Vec<u8>,
) -> Result<Bytes> {
    let (dst_w, dst_h) = fit_dimensions(orig_w, orig_h, variant.max_edge());
    let dst_bytes = (dst_w as usize)
        .checked_mul(dst_h as usize)
        .and_then(|p| p.checked_mul(3))
        .ok_or_else(|| ThumbError::Resize {
            path: path.display().to_string(),
            reason: "target pixel buffer overflow".into(),
        })?;

    let resized_slice: &[u8] = if src_w == dst_w && src_h == dst_h {
        src_pixels
    } else {
        let src = ImageRef::new(src_w, src_h, src_pixels, PixelType::U8x3).map_err(|e| {
            ThumbError::Resize {
                path: path.display().to_string(),
                reason: format!("src ImageRef: {e}"),
            }
        })?;
        ThreadScratch::ensure_len(resize_buf, dst_bytes);
        let mut dst = Image::from_slice_u8(dst_w, dst_h, &mut resize_buf[..dst_bytes], PixelType::U8x3)
            .map_err(|e| ThumbError::Resize {
                path: path.display().to_string(),
                reason: format!("dst Image: {e}"),
            })?;
        let options = resize_options_for_variant(variant);
        resizer
            .resize(&src, &mut dst, &options)
            .map_err(|e| ThumbError::Resize {
                path: path.display().to_string(),
                reason: format!("fast_image_resize: {e}"),
            })?;
        &resize_buf[..dst_bytes]
    };

    // Apply EXIF orientation AFTER downscaling directly into reusable `orient_buf`.
    if (2..=8).contains(&orientation) {
        ThreadScratch::ensure_len(orient_buf, dst_bytes);
        let (final_w, final_h) = apply_orientation_rgb8_into(
            dst_w,
            dst_h,
            resized_slice,
            &mut orient_buf[..dst_bytes],
            orientation,
        );
        encode_rgb8_jpeg(
            final_w,
            final_h,
            &orient_buf[..dst_bytes],
            variant.jpeg_quality(),
        )
    } else {
        encode_rgb8_jpeg(dst_w, dst_h, resized_slice, variant.jpeg_quality())
    }
}

#[inline]
fn resize_options_for_variant(variant: ThumbVariant) -> ResizeOptions {
    let alg = match variant {
        ThumbVariant::Grid => ResizeAlg::Convolution(FilterType::Box),
        ThumbVariant::Medium => ResizeAlg::Convolution(FilterType::Bilinear),
        ThumbVariant::Preview => ResizeAlg::Convolution(FilterType::Lanczos3),
    };
    ResizeOptions::new().resize_alg(alg)
}

/// Apply EXIF Orientation (1..=8) to packed RGB8 pixels.
///
/// Follows EXIF 2.32 / TIFF tag `0x0112`:
/// - `1`: Normal (no-op, zero copy)
/// - `2`: Flip horizontal
/// - `3`: Rotate 180°
/// - `4`: Flip vertical
/// - `5`: Transpose (swap X/Y)
/// - `6`: Rotate 90° clockwise
/// - `7`: Transverse (rotate 90° CW + flip vertical)
/// - `8`: Rotate 270° clockwise (90° counter-clockwise)
pub fn apply_orientation_rgb8(
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    orientation: u16,
) -> (u32, u32, Vec<u8>) {
    let w = width as usize;
    let h = height as usize;
    if orientation <= 1 || orientation > 8 || w == 0 || h == 0 || pixels.len() < w * h * 3 {
        return (width, height, pixels);
    }

    let mut out = vec![0u8; w * h * 3];
    let (new_w, new_h) = apply_orientation_rgb8_into(width, height, &pixels, &mut out, orientation);
    (new_w, new_h, out)
}

/// Write EXIF-oriented RGB8 pixels into a preallocated `out` slice (zero heap allocation).
fn apply_orientation_rgb8_into(
    width: u32,
    height: u32,
    pixels: &[u8],
    out: &mut [u8],
    orientation: u16,
) -> (u32, u32) {
    let w = width as usize;
    let h = height as usize;
    let total = w * h * 3;
    if w == 0 || h == 0 || pixels.len() < total || out.len() < total {
        return (width, height);
    }

    match orientation {
        2 => {
            // Flip horizontal
            for y in 0..h {
                let row = y * w;
                for x in 0..w {
                    let s = (row + x) * 3;
                    let d = (row + (w - 1 - x)) * 3;
                    out[d..d + 3].copy_from_slice(&pixels[s..s + 3]);
                }
            }
            (width, height)
        }
        3 => {
            // Rotate 180°
            for y in 0..h {
                let srow = y * w;
                let drow = (h - 1 - y) * w;
                for x in 0..w {
                    let s = (srow + x) * 3;
                    let d = (drow + (w - 1 - x)) * 3;
                    out[d..d + 3].copy_from_slice(&pixels[s..s + 3]);
                }
            }
            (width, height)
        }
        4 => {
            // Flip vertical (row copy!)
            let row_bytes = w * 3;
            for y in 0..h {
                let s = y * row_bytes;
                let d = (h - 1 - y) * row_bytes;
                out[d..d + row_bytes].copy_from_slice(&pixels[s..s + row_bytes]);
            }
            (width, height)
        }
        5 => {
            // Transpose: dst[y'=x][x'=y] = src[y][x], new dims = (h, w)
            let new_w = h;
            for y in 0..h {
                let srow = y * w;
                for x in 0..w {
                    let s = (srow + x) * 3;
                    let d = (x * new_w + y) * 3;
                    out[d..d + 3].copy_from_slice(&pixels[s..s + 3]);
                }
            }
            (height, width)
        }
        6 => {
            // Rotate 90° CW: dst[y'=x][x'=h-1-y] = src[y][x], new dims = (h, w)
            let new_w = h;
            for y in 0..h {
                let srow = y * w;
                let dx = h - 1 - y;
                for x in 0..w {
                    let s = (srow + x) * 3;
                    let d = (x * new_w + dx) * 3;
                    out[d..d + 3].copy_from_slice(&pixels[s..s + 3]);
                }
            }
            (height, width)
        }
        7 => {
            // Transverse: dst[y'=w-1-x][x'=h-1-y] = src[y][x], new dims = (h, w)
            let new_w = h;
            for y in 0..h {
                let srow = y * w;
                let dx = h - 1 - y;
                for x in 0..w {
                    let s = (srow + x) * 3;
                    let dy = w - 1 - x;
                    let d = (dy * new_w + dx) * 3;
                    out[d..d + 3].copy_from_slice(&pixels[s..s + 3]);
                }
            }
            (height, width)
        }
        8 => {
            // Rotate 270° CW (90° CCW): dst[y'=w-1-x][x'=y] = src[y][x], new dims = (h, w)
            let new_w = h;
            for y in 0..h {
                let srow = y * w;
                for x in 0..w {
                    let s = (srow + x) * 3;
                    let dy = w - 1 - x;
                    let d = (dy * new_w + y) * 3;
                    out[d..d + 3].copy_from_slice(&pixels[s..s + 3]);
                }
            }
            (height, width)
        }
        _ => {
            out[..total].copy_from_slice(&pixels[..total]);
            (width, height)
        }
    }
}

/// Encode RGB8 pixel buffer into crisp baseline JPEG bytes wrapped in zero-copy `Bytes`.
pub fn encode_rgb8_jpeg(width: u32, height: u32, pixels: &[u8], quality: u8) -> Result<Bytes> {
    let estimated = ((width as usize).saturating_mul(height as usize) / 6).max(4096);
    let mut out = Vec::with_capacity(estimated);
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
    encoder
        .encode(pixels, width, height, ExtendedColorType::Rgb8)
        .map_err(|e| ThumbError::Encode(e.to_string()))?;
    Ok(Bytes::from(out))
}
