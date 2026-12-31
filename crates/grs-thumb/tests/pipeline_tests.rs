use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, SystemTime};

use grs_thumb::{
    apply_orientation_rgb8, compute_cache_key, fit_dimensions, normalize_path_lexical,
    parse_jpeg_dimensions, ThumbEngine, ThumbOrigin, ThumbVariant,
};
use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageBuffer, Rgb, RgbImage, Rgba, RgbaImage};
use tempfile::TempDir;

// ============================================================================
// Synthetic Binary Fixture Builders (JPEG, EXIF APP1 + IFD1, Multi-IFD DNG/TIFF, RAF, CR3)
// ============================================================================

/// Encode an RGB buffer to baseline JPEG bytes.
fn encode_jpeg(img: &RgbImage, quality: u8) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut out, quality);
    enc.encode(
        img.as_raw(),
        img.width(),
        img.height(),
        ExtendedColorType::Rgb8,
    )
    .expect("encode JPEG");
    out
}

/// Create a vivid quadrant test image so rotations/orientations are unambiguously verifiable:
/// - Top-Left:     RED   (240, 20, 20)
/// - Top-Right:    GREEN (20, 220, 20)
/// - Bottom-Left:  BLUE  (20, 20, 240)
/// - Bottom-Right: YELLOW(240, 220, 20)
fn make_quadrant_image(w: u32, h: u32) -> RgbImage {
    ImageBuffer::from_fn(w, h, |x, y| {
        let right = x >= w / 2;
        let bottom = y >= h / 2;
        match (right, bottom) {
            (false, false) => Rgb([240, 20, 20]),
            (true, false) => Rgb([20, 220, 20]),
            (false, true) => Rgb([20, 20, 240]),
            (true, true) => Rgb([240, 220, 20]),
        }
    })
}

/// Create a fast gradient image of arbitrary resolution (even 4K / 8K!).
fn make_gradient_image(w: u32, h: u32) -> RgbImage {
    let mut buf = vec![0u8; (w as usize) * (h as usize) * 3];
    for y in 0..h {
        let gy = ((y * 255) / h.max(1)) as u8;
        let row_start = (y as usize) * (w as usize) * 3;
        for x in 0..w {
            let gx = ((x * 255) / w.max(1)) as u8;
            let idx = row_start + (x as usize) * 3;
            buf[idx] = gx;
            buf[idx + 1] = gy;
            buf[idx + 2] = gx.wrapping_add(gy) / 2;
        }
    }
    RgbImage::from_raw(w, h, buf).expect("valid gradient image")
}

/// Build an EXIF APP1 payload (`Exif\0\0` + TIFF header + IFD0 [Orientation] + optional IFD1 [JPEG thumb]).
fn build_exif_app1_segment(
    orientation: u16,
    ifd1_thumb_jpeg: Option<&[u8]>,
    big_endian: bool,
) -> Vec<u8> {
    let mut tiff = Vec::new();
    let push_u16 = |buf: &mut Vec<u8>, v: u16| {
        if big_endian {
            buf.extend_from_slice(&v.to_be_bytes());
        } else {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    };
    let push_u32 = |buf: &mut Vec<u8>, v: u32| {
        if big_endian {
            buf.extend_from_slice(&v.to_be_bytes());
        } else {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    };
    let push_short_entry = |buf: &mut Vec<u8>, tag: u16, val: u16| {
        push_u16(buf, tag);
        push_u16(buf, 3); // SHORT
        push_u32(buf, 1);
        push_u16(buf, val); // Left-aligned in both LE and BE TIFF!
        push_u16(buf, 0);
    };
    let push_long_entry = |buf: &mut Vec<u8>, tag: u16, val: u32| {
        push_u16(buf, tag);
        push_u16(buf, 4); // LONG
        push_u32(buf, 1);
        push_u32(buf, val);
    };

    // TIFF Header (8 bytes)
    if big_endian {
        tiff.extend_from_slice(b"MM");
    } else {
        tiff.extend_from_slice(b"II");
    }
    push_u16(&mut tiff, 42);
    push_u32(&mut tiff, 8); // IFD0 starts at offset 8

    // IFD0: 1 entry (Orientation 0x0112) => 2 + 12 + 4 = 18 bytes => ends at offset 26
    push_u16(&mut tiff, 1);
    push_short_entry(&mut tiff, 0x0112, orientation);

    if let Some(thumb) = ifd1_thumb_jpeg {
        let ifd1_off = 26u32;
        push_u32(&mut tiff, ifd1_off);

        // IFD1 at offset 26: 2 entries (0x0201 offset, 0x0202 len) => 2 + 24 + 4 = 30 bytes => thumb at 56
        let thumb_off = ifd1_off + 2 + 2 * 12 + 4;
        push_u16(&mut tiff, 2);
        push_long_entry(&mut tiff, 0x0201, thumb_off);
        push_long_entry(&mut tiff, 0x0202, thumb.len() as u32);
        push_u32(&mut tiff, 0); // No IFD2
        assert_eq!(tiff.len(), thumb_off as usize);
        tiff.extend_from_slice(thumb);
    } else {
        push_u32(&mut tiff, 0); // No IFD1
    }

    // Wrap into JPEG APP1 marker segment: 0xFF 0xE1 [len_be] "Exif\0\0" [tiff]
    let payload_len = 6 + tiff.len();
    let seg_len = (payload_len + 2) as u16;
    let mut seg = Vec::with_capacity(2 + seg_len as usize);
    seg.extend_from_slice(&[0xFF, 0xE1]);
    seg.extend_from_slice(&seg_len.to_be_bytes());
    seg.extend_from_slice(b"Exif\0\0");
    seg.extend_from_slice(&tiff);
    seg
}

/// Inject an APP1 segment immediately after JPEG SOI (`0xFF 0xD8`).
fn inject_app1_into_jpeg(jpeg: &[u8], app1_seg: &[u8]) -> Vec<u8> {
    assert!(jpeg.len() >= 2 && jpeg[0] == 0xFF && jpeg[1] == 0xD8);
    let mut out = Vec::with_capacity(jpeg.len() + app1_seg.len());
    out.extend_from_slice(&jpeg[..2]);
    out.extend_from_slice(app1_seg);
    out.extend_from_slice(&jpeg[2..]);
    out
}

/// Build a synthetic multi-IFD TIFF/DNG file containing:
/// - IFD0: Orientation + huge fake uncompressed raw sensor strip (e.g. 20 MB of non-JPEG bytes) + SubIFDs pointer
/// - SubIFD 0: small embedded JPEG preview (e.g. 400x300) via `JPEGInterchangeFormat`
/// - SubIFD 1: large embedded JPEG preview (e.g. 1600x1200) via `Compression=7` + `StripOffsets`/`StripByteCounts`
fn write_synthetic_multi_ifd_dng(
    path: &Path,
    orientation: u16,
    small_preview_jpeg: &[u8],
    large_preview_jpeg: &[u8],
    fake_raw_payload_bytes: usize,
) {
    let mut buf = Vec::new();
    let push_u16 = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_le_bytes());
    let push_u32 = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
    let push_entry = |b: &mut Vec<u8>, tag: u16, ft: u16, cnt: u32, val: u32| {
        push_u16(b, tag);
        push_u16(b, ft);
        push_u32(b, cnt);
        push_u32(b, val);
    };

    // Layout plan:
    // 0..8:      TIFF LE header (IFD0 at 8)
    // 8..74:     IFD0 (5 entries: Orientation, Compression=1, StripOffsets, StripByteCounts, SubIFDs[2]) + next=0
    //            size = 2 + 5*12 + 4 = 66 -> ends at 74
    // 74..82:    SubIFDs offset array [subifd0_off, subifd1_off] (8 bytes) -> ends at 82
    // 82..112:   SubIFD 0 (2 entries: 0x0201, 0x0202) + next=0 (2 + 24 + 4 = 30 bytes) -> ends at 112
    // 112..154:  SubIFD 1 (3 entries: Compression=7, StripOffsets, StripByteCounts) + next=0 (2 + 36 + 4 = 42 bytes) -> ends at 154
    // 154..:     small_preview_jpeg
    // ...:       large_preview_jpeg
    // ...:       fake_raw_payload_bytes (zeros/pattern representing raw CFA sensor data)
    let subifds_arr_off = 74u32;
    let subifd0_off = 82u32;
    let subifd1_off = 112u32;
    let small_off = 154u32;
    let large_off = small_off + small_preview_jpeg.len() as u32;
    let raw_off = large_off + large_preview_jpeg.len() as u32;

    // Header
    buf.extend_from_slice(b"II");
    push_u16(&mut buf, 42);
    push_u32(&mut buf, 8);

    // IFD0 (5 entries, sorted by tag)
    push_u16(&mut buf, 5);
    push_entry(&mut buf, 0x0103, 3, 1, 1); // Compression = Uncompressed (raw)
    push_entry(&mut buf, 0x0111, 4, 1, raw_off); // StripOffsets -> huge raw payload
    push_entry(&mut buf, 0x0112, 3, 1, u32::from(orientation)); // Orientation
    push_entry(&mut buf, 0x0117, 4, 1, fake_raw_payload_bytes as u32); // StripByteCounts
    push_entry(&mut buf, 0x014A, 4, 2, subifds_arr_off); // SubIFDs (2 offsets)
    push_u32(&mut buf, 0);
    assert_eq!(buf.len(), subifds_arr_off as usize);

    // SubIFDs array
    push_u32(&mut buf, subifd0_off);
    push_u32(&mut buf, subifd1_off);
    assert_eq!(buf.len(), subifd0_off as usize);

    // SubIFD 0: JPEGInterchangeFormat (small preview)
    push_u16(&mut buf, 2);
    push_entry(&mut buf, 0x0201, 4, 1, small_off);
    push_entry(&mut buf, 0x0202, 4, 1, small_preview_jpeg.len() as u32);
    push_u32(&mut buf, 0);
    assert_eq!(buf.len(), subifd1_off as usize);

    // SubIFD 1: Compression=7 + StripOffsets/StripByteCounts (large preview)
    push_u16(&mut buf, 3);
    push_entry(&mut buf, 0x0103, 3, 1, 7); // Compression = JPEG
    push_entry(&mut buf, 0x0111, 4, 1, large_off);
    push_entry(&mut buf, 0x0117, 4, 1, large_preview_jpeg.len() as u32);
    push_u32(&mut buf, 0);
    assert_eq!(buf.len(), small_off as usize);

    buf.extend_from_slice(small_preview_jpeg);
    assert_eq!(buf.len(), large_off as usize);
    buf.extend_from_slice(large_preview_jpeg);
    assert_eq!(buf.len(), raw_off as usize);

    let mut f = File::create(path).expect("create DNG");
    f.write_all(&buf).expect("write DNG header & previews");
    // Write fake raw payload in chunks without keeping an extra copy in `buf`.
    let chunk = vec![0x5Au8; 64 * 1024];
    let mut left = fake_raw_payload_bytes;
    while left > 0 {
        let n = left.min(chunk.len());
        f.write_all(&chunk[..n]).expect("write raw payload");
        left -= n;
    }
    f.flush().expect("flush DNG");
}

/// Build a synthetic Fujifilm RAF container with embedded JPEG + large fake sensor body.
fn write_synthetic_raf(path: &Path, preview_jpeg: &[u8], fake_raw_bytes: usize) {
    let mut hdr = vec![0u8; 160];
    hdr[..16].copy_from_slice(b"FUJIFILMCCD-RAW ");
    let jpeg_off = 160u32;
    let jpeg_len = preview_jpeg.len() as u32;
    hdr[84..88].copy_from_slice(&jpeg_off.to_be_bytes());
    hdr[88..92].copy_from_slice(&jpeg_len.to_be_bytes());

    let mut f = File::create(path).expect("create RAF");
    f.write_all(&hdr).unwrap();
    f.write_all(preview_jpeg).unwrap();
    f.write_all(&vec![0xAAu8; fake_raw_bytes]).unwrap();
}

/// Build a synthetic Canon CR3 ISOBMFF file with `ftyp` + `moov/uuid(CMT1)` + `uuid(PRVW)` + fake `mdat`.
fn write_synthetic_cr3(path: &Path, orientation: u16, preview_jpeg: &[u8], fake_mdat_bytes: usize) {
    const CANON_MOOV_UUID: [u8; 16] = [
        0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a,
        0x48,
    ];
    const CANON_PRVW_UUID: [u8; 16] = [
        0xea, 0xf4, 0x2b, 0x5e, 0x1c, 0x98, 0x4b, 0x88, 0xb9, 0xfb, 0xb7, 0xdc, 0x40, 0x6e, 0x4d,
        0x16,
    ];

    let wrap_box = |fourcc: &[u8; 4], payload: &[u8]| -> Vec<u8> {
        let size = (8 + payload.len()) as u32;
        let mut b = Vec::with_capacity(size as usize);
        b.extend_from_slice(&size.to_be_bytes());
        b.extend_from_slice(fourcc);
        b.extend_from_slice(payload);
        b
    };

    // 1. ftyp box
    let ftyp = wrap_box(b"ftyp", b"crx \x00\x00\x00\x01crx isom");

    // 2. CMT1 TIFF block carrying Orientation
    let exif_seg = build_exif_app1_segment(orientation, None, false);
    let cmt1_tiff = &exif_seg[10..]; // skip 0xFF 0xE1 [len:2] "Exif\0\0"
    let cmt1_box = wrap_box(b"CMT1", cmt1_tiff);

    let mut moov_uuid_payload = Vec::new();
    moov_uuid_payload.extend_from_slice(&CANON_MOOV_UUID);
    moov_uuid_payload.extend_from_slice(&cmt1_box);
    let moov_uuid_box = wrap_box(b"uuid", &moov_uuid_payload);
    let moov_box = wrap_box(b"moov", &moov_uuid_box);

    // 3. Top-level PRVW uuid box
    let mut prvw_payload = vec![0u8; 16];
    prvw_payload[12..16].copy_from_slice(&(preview_jpeg.len() as u32).to_be_bytes());
    prvw_payload.extend_from_slice(preview_jpeg);
    let prvw_box = wrap_box(b"PRVW", &prvw_payload);

    let mut prvw_uuid_payload = Vec::new();
    prvw_uuid_payload.extend_from_slice(&CANON_PRVW_UUID);
    prvw_uuid_payload.extend_from_slice(&[0u8; 8]); // Canon 8-byte UUID header
    prvw_uuid_payload.extend_from_slice(&prvw_box);
    let prvw_uuid_box = wrap_box(b"uuid", &prvw_uuid_payload);

    // 4. Huge fake mdat box
    let mdat_size = (8 + fake_mdat_bytes) as u32;
    let mut f = File::create(path).expect("create CR3");
    f.write_all(&ftyp).unwrap();
    f.write_all(&moov_box).unwrap();
    f.write_all(&prvw_uuid_box).unwrap();
    f.write_all(&mdat_size.to_be_bytes()).unwrap();
    f.write_all(b"mdat").unwrap();
    f.write_all(&vec![0x33u8; fake_mdat_bytes]).unwrap();
}

fn decode_output_rgb(jpeg_bytes: &[u8]) -> RgbImage {
    image::load_from_memory_with_format(jpeg_bytes, image::ImageFormat::Jpeg)
        .expect("output must be valid baseline JPEG")
        .to_rgb8()
}

// ============================================================================
// Required Tests (a) through (h) + Comprehensive Edge-Case Tests
// ============================================================================

#[test]
fn test_a_4k_and_8k_jpeg_generation_and_exact_aspect_ratio() {
    let dir = TempDir::new().unwrap();
    let engine = ThumbEngine::in_memory().unwrap();

    // 4K 16:9 (3840x2160) -> Grid: 320x180, Medium: 640x360, Preview: 1920x1080
    let img_4k = make_gradient_image(3840, 2160);
    let path_4k = dir.path().join("photo_4k.jpg");
    fs::write(&path_4k, encode_jpeg(&img_4k, 85)).unwrap();

    let (grid_bytes, grid_origin) = engine
        .get_or_generate_with_origin(&path_4k, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(grid_origin, ThumbOrigin::GeneratedFullDecode);
    assert_eq!(parse_jpeg_dimensions(&grid_bytes), Some((320, 180)));

    let med_bytes = engine
        .get_or_generate(&path_4k, ThumbVariant::Medium)
        .unwrap();
    assert_eq!(parse_jpeg_dimensions(&med_bytes), Some((640, 360)));

    let prev_bytes = engine
        .get_or_generate(&path_4k, ThumbVariant::Preview)
        .unwrap();
    assert_eq!(parse_jpeg_dimensions(&prev_bytes), Some((1920, 1080)));

    // 8K 16:9 (7680x4320) -> exercises 1/8 reduced-IDCT for Grid and 1/2 reduced-IDCT for Preview!
    let img_8k = make_gradient_image(7680, 4320);
    let path_8k = dir.path().join("photo_8k.jpg");
    fs::write(&path_8k, encode_jpeg(&img_8k, 80)).unwrap();

    let grid_8k = engine
        .get_or_generate(&path_8k, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(parse_jpeg_dimensions(&grid_8k), Some((320, 180)));

    let prev_8k = engine
        .get_or_generate(&path_8k, ThumbVariant::Preview)
        .unwrap();
    assert_eq!(parse_jpeg_dimensions(&prev_8k), Some((1920, 1080)));

    // Portrait 2:3 (2000x3000) -> Grid: 213x320 (exact aspect ratio)
    let img_portrait = make_gradient_image(2000, 3000);
    let path_portrait = dir.path().join("portrait.jpg");
    fs::write(&path_portrait, encode_jpeg(&img_portrait, 85)).unwrap();
    let grid_p = engine
        .get_or_generate(&path_portrait, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(parse_jpeg_dimensions(&grid_p), Some((213, 320)));
}

#[test]
fn test_b_jpeg_embedded_ifd1_fast_path_hit_and_fallback_when_too_small() {
    let dir = TempDir::new().unwrap();
    let engine = ThumbEngine::in_memory().unwrap();

    // Main image is solid BLUE (1200x800); IFD1 thumbnail is solid RED (240x160 >= 160px).
    let main_blue = RgbImage::from_pixel(1200, 800, Rgb([15, 25, 235]));
    let thumb_red = RgbImage::from_pixel(240, 160, Rgb([235, 20, 20]));

    let main_jpeg = encode_jpeg(&main_blue, 85);
    let thumb_jpeg = encode_jpeg(&thumb_red, 85);
    let app1 = build_exif_app1_segment(1, Some(&thumb_jpeg), false);
    let combined = inject_app1_into_jpeg(&main_jpeg, &app1);

    let path = dir.path().join("with_ifd1_240.jpg");
    fs::write(&path, &combined).unwrap();

    // Grid MUST hit Stage 1 IFD1 fast-path and yield RED 240x160 (never upscaled!).
    let (grid_bytes, grid_origin) = engine
        .get_or_generate_with_origin(&path, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(grid_origin, ThumbOrigin::GeneratedIfd1);
    let grid_rgb = decode_output_rgb(&grid_bytes);
    assert_eq!(grid_rgb.dimensions(), (240, 160));
    let center = grid_rgb.get_pixel(120, 80);
    assert!(
        center[0] > 200 && center[2] < 50,
        "Expected RED pixel from IFD1 fast-path, got {:?}",
        center
    );

    // Preview (1920px) MUST NOT use tiny 240x160 IFD1; it falls through to Stage 3 BLUE 1200x800!
    let (prev_bytes, prev_origin) = engine
        .get_or_generate_with_origin(&path, ThumbVariant::Preview)
        .unwrap();
    assert_eq!(prev_origin, ThumbOrigin::GeneratedFullDecode);
    let prev_rgb = decode_output_rgb(&prev_bytes);
    assert_eq!(prev_rgb.dimensions(), (1200, 800));
    let center_prev = prev_rgb.get_pixel(600, 400);
    assert!(
        center_prev[2] > 200 && center_prev[0] < 50,
        "Expected BLUE pixel from full decode, got {:?}",
        center_prev
    );

    // Also test Big-Endian EXIF APP1 with tiny 120x80 (<160px) IFD1 -> MUST fall through to Stage 3!
    let tiny_thumb = encode_jpeg(&RgbImage::from_pixel(120, 80, Rgb([235, 20, 20])), 85);
    let app1_tiny_be = build_exif_app1_segment(1, Some(&tiny_thumb), true);
    let path_tiny = dir.path().join("with_tiny_ifd1_be.jpg");
    fs::write(&path_tiny, inject_app1_into_jpeg(&main_jpeg, &app1_tiny_be)).unwrap();

    let (tiny_grid_bytes, tiny_origin) = engine
        .get_or_generate_with_origin(&path_tiny, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(tiny_origin, ThumbOrigin::GeneratedFullDecode);
    let tiny_rgb = decode_output_rgb(&tiny_grid_bytes);
    assert_eq!(tiny_rgb.dimensions(), (320, 213));
    assert!(tiny_rgb.get_pixel(160, 106)[2] > 200);
}

#[test]
fn test_c_multi_ifd_dng_tiff_embedded_preview_zero_demosaic() {
    let dir = TempDir::new().unwrap();
    let engine = ThumbEngine::in_memory().unwrap();

    // Small SubIFD preview (480x320, GREEN) vs Large SubIFD preview (1600x1067, RED) + 16 MB fake raw strip.
    let small_img = RgbImage::from_pixel(480, 320, Rgb([20, 220, 30]));
    let large_img = RgbImage::from_pixel(1600, 1067, Rgb([230, 25, 25]));
    let small_jpeg = encode_jpeg(&small_img, 85);
    let large_jpeg = encode_jpeg(&large_img, 85);

    let dng_path = dir.path().join("synthetic_60mp.dng");
    write_synthetic_multi_ifd_dng(&dng_path, 1, &small_jpeg, &large_jpeg, 16 * 1024 * 1024);

    // Grid (320px) should pick the smallest sufficient SubIFD preview (480x320 GREEN -> 320x213)
    // WITHOUT reading the 16 MB fake sensor strip or demosaicing!
    let (grid_bytes, grid_origin) = engine
        .get_or_generate_with_origin(&dng_path, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(grid_origin, ThumbOrigin::GeneratedRawPreview);
    let grid_rgb = decode_output_rgb(&grid_bytes);
    assert_eq!(grid_rgb.dimensions(), (320, 213));
    let px = grid_rgb.get_pixel(160, 106);
    assert!(
        px[1] > 180 && px[0] < 60,
        "Grid should select smallest >=320px preview (GREEN), got {:?}",
        px
    );

    // Preview (1920px) should pick the largest preview (1600x1067 RED)!
    let (prev_bytes, prev_origin) = engine
        .get_or_generate_with_origin(&dng_path, ThumbVariant::Preview)
        .unwrap();
    assert_eq!(prev_origin, ThumbOrigin::GeneratedRawPreview);
    let prev_rgb = decode_output_rgb(&prev_bytes);
    assert_eq!(prev_rgb.dimensions(), (1600, 1067));
    let px_p = prev_rgb.get_pixel(800, 533);
    assert!(
        px_p[0] > 190 && px_p[1] < 60,
        "Preview should select largest preview (RED), got {:?}",
        px_p
    );

    // Also verify direct Fujifilm RAF and Canon CR3 ISOBMFF fast-path scanners!
    let raf_path = dir.path().join("fuji_test.raf");
    write_synthetic_raf(&raf_path, &small_jpeg, 2 * 1024 * 1024);
    let (raf_bytes, raf_origin) = engine
        .get_or_generate_with_origin(&raf_path, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(raf_origin, ThumbOrigin::GeneratedRawPreview);
    assert_eq!(parse_jpeg_dimensions(&raf_bytes), Some((320, 213)));

    let cr3_path = dir.path().join("canon_test.cr3");
    write_synthetic_cr3(&cr3_path, 6, &encode_jpeg(&make_quadrant_image(640, 400), 90), 2 * 1024 * 1024);
    let (cr3_bytes, cr3_origin) = engine
        .get_or_generate_with_origin(&cr3_path, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(cr3_origin, ThumbOrigin::GeneratedRawPreview);
    // Orientation 6 (90° CW) swaps 320x200 -> 200x320!
    assert_eq!(parse_jpeg_dimensions(&cr3_bytes), Some((200, 320)));
}

#[test]
fn test_d_exif_orientation_6_rotation_90_cw_and_all_8_orientations() {
    let dir = TempDir::new().unwrap();
    let engine = ThumbEngine::in_memory().unwrap();

    // Landscape 640x320 image with distinct color quadrants + EXIF Orientation = 6 (Rotate 90° CW):
    // Before rotation:
    //   TL = RED,    TR = GREEN
    //   BL = BLUE,   BR = YELLOW
    // After 90° CW rotation (now portrait 160x320):
    //   TL = BLUE,   TR = RED
    //   BL = YELLOW, BR = GREEN
    let quad = make_quadrant_image(640, 320);
    let raw_jpeg = encode_jpeg(&quad, 95);
    let app1_orient6 = build_exif_app1_segment(6, None, false);
    let oriented_jpeg = inject_app1_into_jpeg(&raw_jpeg, &app1_orient6);

    let path = dir.path().join("orient6.jpg");
    fs::write(&path, &oriented_jpeg).unwrap();

    let thumb_bytes = engine.get_or_generate(&path, ThumbVariant::Grid).unwrap();
    let rgb = decode_output_rgb(&thumb_bytes);
    assert_eq!(
        rgb.dimensions(),
        (160, 320),
        "Orientation 6 must swap landscape 320x160 to portrait 160x320"
    );

    // Check quadrant centers well away from edges/seams (avoid JPEG 8x8 block ringing).
    let tl = rgb.get_pixel(40, 80); // Should be BLUE
    let tr = rgb.get_pixel(120, 80); // Should be RED
    let bl = rgb.get_pixel(40, 240); // Should be YELLOW
    let br = rgb.get_pixel(120, 240); // Should be GREEN

    assert!(tl[2] > 200 && tl[0] < 60 && tl[1] < 60, "TL expected BLUE, got {:?}", tl);
    assert!(tr[0] > 200 && tr[1] < 60 && tr[2] < 60, "TR expected RED, got {:?}", tr);
    assert!(bl[0] > 200 && bl[1] > 180 && bl[2] < 60, "BL expected YELLOW, got {:?}", bl);
    assert!(br[1] > 180 && br[0] < 60 && br[2] < 60, "BR expected GREEN, got {:?}", br);

    // Also verify Big-Endian EXIF Orientation 6 works identically!
    let path_be = dir.path().join("orient6_be.jpg");
    let app1_be = build_exif_app1_segment(6, None, true);
    fs::write(&path_be, inject_app1_into_jpeg(&raw_jpeg, &app1_be)).unwrap();
    let rgb_be = decode_output_rgb(&engine.get_or_generate(&path_be, ThumbVariant::Grid).unwrap());
    assert_eq!(rgb_be.dimensions(), (160, 320));
    assert!(rgb_be.get_pixel(120, 80)[0] > 200);

    // Unit-verify exact pixel coordinates for all 8 EXIF orientations on a tiny 3x2 RGB grid.
    let pixels = vec![
        1, 0, 0, 2, 0, 0, 3, 0, 0, // row 0: [1, 2, 3]
        4, 0, 0, 5, 0, 0, 6, 0, 0, // row 1: [4, 5, 6]
    ];
    let r_channel = |v: &[u8]| v.as_chunks::<3>().0.iter().map(|p| p[0]).collect::<Vec<u8>>();

    assert_eq!(apply_orientation_rgb8(3, 2, pixels.clone(), 1).0, 3);
    assert_eq!(r_channel(&apply_orientation_rgb8(3, 2, pixels.clone(), 2).2), vec![3, 2, 1, 6, 5, 4]);
    assert_eq!(r_channel(&apply_orientation_rgb8(3, 2, pixels.clone(), 3).2), vec![6, 5, 4, 3, 2, 1]);
    assert_eq!(r_channel(&apply_orientation_rgb8(3, 2, pixels.clone(), 4).2), vec![4, 5, 6, 1, 2, 3]);
    let (w5, h5, p5) = apply_orientation_rgb8(3, 2, pixels.clone(), 5);
    assert_eq!((w5, h5), (2, 3));
    assert_eq!(r_channel(&p5), vec![1, 4, 2, 5, 3, 6]);
    let (w6, h6, p6) = apply_orientation_rgb8(3, 2, pixels.clone(), 6);
    assert_eq!((w6, h6), (2, 3));
    assert_eq!(r_channel(&p6), vec![4, 1, 5, 2, 6, 3]);
    let (w7, h7, p7) = apply_orientation_rgb8(3, 2, pixels.clone(), 7);
    assert_eq!((w7, h7), (2, 3));
    assert_eq!(r_channel(&p7), vec![6, 3, 5, 2, 4, 1]);
    let (w8, h8, p8) = apply_orientation_rgb8(3, 2, pixels, 8);
    assert_eq!((w8, h8), (2, 3));
    assert_eq!(r_channel(&p8), vec![3, 6, 2, 5, 1, 4]);
}

#[test]
fn test_e_redb_disk_cache_persistence_reopen_and_mtime_invalidation() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("cache_dir").join("thumbs.redb");
    let photo_path = dir.path().join("cached_photo.jpg");

    let red_jpeg = encode_jpeg(&RgbImage::from_pixel(640, 480, Rgb([230, 20, 20])), 85);
    fs::write(&photo_path, &red_jpeg).unwrap();

    // 1. Cold open -> generate -> RAM hit -> verify stats -> close (drop).
    let first_bytes = {
        let engine = ThumbEngine::open(&db_path).unwrap();
        let (bytes1, origin1) = engine
            .get_or_generate_with_origin(&photo_path, ThumbVariant::Grid)
            .unwrap();
        assert_eq!(origin1, ThumbOrigin::GeneratedFullDecode);

        let (bytes2, origin2) = engine
            .get_or_generate_with_origin(&photo_path, ThumbVariant::Grid)
            .unwrap();
        assert_eq!(origin2, ThumbOrigin::CacheRam);
        assert_eq!(bytes1, bytes2);

        let st = engine.cache_stats();
        assert_eq!(st.ram_entries, 1);
        assert_eq!(st.disk_entries, 1);
        assert_eq!(st.ram_hits, 1);
        assert_eq!(st.misses, 1);
        bytes1
    };

    // 2. Reopen same redb file (empty RAM) -> MUST hit disk cache (`CacheDisk`), then promote to RAM!
    {
        let engine = ThumbEngine::open(&db_path).unwrap();
        let (bytes_disk, origin_disk) = engine
            .get_or_generate_with_origin(&photo_path, ThumbVariant::Grid)
            .unwrap();
        assert_eq!(origin_disk, ThumbOrigin::CacheDisk);
        assert_eq!(bytes_disk, first_bytes);

        let (_, origin_ram) = engine
            .get_or_generate_with_origin(&photo_path, ThumbVariant::Grid)
            .unwrap();
        assert_eq!(origin_ram, ThumbOrigin::CacheRam);

        // 3. Invalidate via mtime change ONLY (even with identical file content/size!)
        let f = fs::OpenOptions::new().write(true).open(&photo_path).unwrap();
        let future_mtime = SystemTime::now() + Duration::from_secs(60);
        f.set_modified(future_mtime).unwrap();
        drop(f);

        let (_, origin_after_mtime) = engine
            .get_or_generate_with_origin(&photo_path, ThumbVariant::Grid)
            .unwrap();
        assert_eq!(
            origin_after_mtime,
            ThumbOrigin::GeneratedFullDecode,
            "mtime bump must invalidate both RAM and redb cache entries"
        );

        // 4. Replace image with GREEN + new mtime -> verify regenerated pixels are GREEN!
        let green_jpeg = encode_jpeg(&RgbImage::from_pixel(640, 480, Rgb([20, 220, 20])), 85);
        fs::write(&photo_path, &green_jpeg).unwrap();
        let f2 = fs::OpenOptions::new().write(true).open(&photo_path).unwrap();
        f2.set_modified(SystemTime::now() + Duration::from_secs(120)).unwrap();
        drop(f2);

        let (green_thumb, origin_green) = engine
            .get_or_generate_with_origin(&photo_path, ThumbVariant::Grid)
            .unwrap();
        assert_eq!(origin_green, ThumbOrigin::GeneratedFullDecode);
        let rgb = decode_output_rgb(&green_thumb);
        assert!(rgb.get_pixel(160, 120)[1] > 190);

        // 5. clear_cache wipes both RAM and disk cleanly.
        engine.clear_cache().unwrap();
        let st_cleared = engine.cache_stats();
        assert_eq!(st_cleared.ram_entries, 0);
        assert_eq!(st_cleared.ram_bytes, 0);
        assert_eq!(st_cleared.disk_entries, 0);
    }
}

#[test]
fn test_f_corrupted_and_zero_byte_files_graceful_error_no_panic() {
    let dir = TempDir::new().unwrap();
    let engine = ThumbEngine::in_memory().unwrap();

    let zero_jpg = dir.path().join("empty.jpg");
    fs::write(&zero_jpg, b"").unwrap();

    let garbage_jpg = dir.path().join("corrupt.jpg");
    fs::write(&garbage_jpg, b"\xFF\xD8\xFF\xE1\x00\x04BAD_DATA_NO_EOI").unwrap();

    let garbage_dng = dir.path().join("corrupt.dng");
    fs::write(&garbage_dng, b"II\x2A\x00\xFF\xFF\xFF\x7Fcorrupt_ifd_offset").unwrap();

    let garbage_cr3 = dir.path().join("corrupt.cr3");
    fs::write(&garbage_cr3, b"\x00\x00\x00\x14ftypcrx \x00\x00\x00\x00BROKEN").unwrap();

    let unknown_ext = dir.path().join("random.bin");
    fs::write(&unknown_ext, b"not an image at all").unwrap();

    let missing = dir.path().join("does_not_exist.jpg");

    for bad in [&zero_jpg, &garbage_jpg, &garbage_dng, &garbage_cr3, &unknown_ext, &missing] {
        let res = engine.get_or_generate(bad, ThumbVariant::Grid);
        assert!(res.is_err(), "Expected clean Err for {:?}, got Ok", bad);
    }

    // Corrupted IFD1 thumbnail inside an otherwise valid JPEG MUST gracefully fall back to Stage 3!
    let valid_jpeg = encode_jpeg(&RgbImage::from_pixel(640, 480, Rgb([30, 180, 220])), 85);
    // Fake IFD1 thumbnail with valid SOI+SOF0 (320x240) header followed by corrupt entropy garbage!
    let mut bad_ifd1 = vec![
        0xFF, 0xD8, // SOI
        0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0xF0, 0x01, 0x40, // SOF0: 320x240
        0x03, 0x01, 0x11, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01,
        0xFF, 0xDA, 0x00, 0x0C, 0x03, 0x01, 0x00, 0x02, 0x11, 0x03, 0x11, 0x00, 0x3F, 0x00,
    ];
    bad_ifd1.extend_from_slice(&[0xDE; 80]);
    let app1_bad_ifd1 = build_exif_app1_segment(1, Some(&bad_ifd1), false);
    let resilient_path = dir.path().join("bad_ifd1_good_main.jpg");
    fs::write(&resilient_path, inject_app1_into_jpeg(&valid_jpeg, &app1_bad_ifd1)).unwrap();

    let (bytes, origin) = engine
        .get_or_generate_with_origin(&resilient_path, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(origin, ThumbOrigin::GeneratedFullDecode);
    assert_eq!(parse_jpeg_dimensions(&bytes), Some((320, 240)));
}

#[test]
fn test_g_cyrillic_unicode_paths_and_spaces() {
    let dir = TempDir::new().unwrap();
    let cyr_dir = dir.path().join("Тест Фото 2026").join("Камера Снимки");
    fs::create_dir_all(&cyr_dir).unwrap();

    let db_path = cyr_dir.join("кэш миниатюр.redb");
    let jpg_path = cyr_dir.join("снимок №1 (Москва).jpg");
    let png_path = cyr_dir.join("кадр №2.png");

    let img = make_quadrant_image(800, 600);
    fs::write(&jpg_path, encode_jpeg(&img, 85)).unwrap();
    img.save(&png_path).unwrap();

    let engine = ThumbEngine::open(&db_path).unwrap();
    let b1 = engine.get_or_generate(&jpg_path, ThumbVariant::Grid).unwrap();
    assert_eq!(parse_jpeg_dimensions(&b1), Some((320, 240)));

    let b2 = engine.get_or_generate(&png_path, ThumbVariant::Grid).unwrap();
    assert_eq!(parse_jpeg_dimensions(&b2), Some((320, 240)));

    // Verify persistence across reopen with Cyrillic DB path and Cyrillic photo paths.
    drop(engine);
    let engine2 = ThumbEngine::open(&db_path).unwrap();
    let (_, origin_jpg) = engine2
        .get_or_generate_with_origin(&jpg_path, ThumbVariant::Grid)
        .unwrap();
    let (_, origin_png) = engine2
        .get_or_generate_with_origin(&png_path, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(origin_jpg, ThumbOrigin::CacheDisk);
    assert_eq!(origin_png, ThumbOrigin::CacheDisk);
}

#[test]
fn test_h_parallel_batch_prewarm_and_atomic_cancellation() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("batch.redb");

    // Generate 36 real 1280x960 JPEGs + 2 corrupted files so batch takes enough work to test cancellation cleanly.
    let base_jpeg = encode_jpeg(&make_gradient_image(1280, 960), 85);
    let mut paths: Vec<PathBuf> = Vec::with_capacity(38);
    for i in 0..36 {
        let p = dir.path().join(format!("img_{i:03}.jpg"));
        fs::write(&p, &base_jpeg).unwrap();
        paths.push(p);
    }
    let bad_p = dir.path().join("broken_01.jpg");
    fs::write(&bad_p, b"").unwrap();
    paths.push(bad_p);

    // 1. Pre-cancelled flag -> processes 0 files immediately!
    let engine = ThumbEngine::open(&db_path).unwrap();
    let cancel_now = AtomicBool::new(true);
    let cb_count = AtomicUsize::new(0);
    let stats_zero = engine.prewarm_batch(&paths, ThumbVariant::Grid, &cancel_now, |_, _| {
        cb_count.fetch_add(1, Ordering::Relaxed);
    });
    assert_eq!(stats_zero.succeeded(), 0);
    assert_eq!(stats_zero.failed, 0);
    assert_eq!(cb_count.load(Ordering::Relaxed), 0);

    // 2. Mid-flight cancellation: cancel as soon as 3 items complete!
    let cancel_mid = AtomicBool::new(false);
    let stats_mid = engine.prewarm_batch(&paths, ThumbVariant::Grid, &cancel_mid, |done, _total| {
        if done >= 3 {
            cancel_mid.store(true, Ordering::SeqCst);
        }
    });
    let processed_mid = stats_mid.succeeded() + stats_mid.failed;
    assert!(
        processed_mid >= 3 && processed_mid < paths.len(),
        "Expected mid-flight cancel to stop early (processed {} of {})",
        processed_mid,
        paths.len()
    );

    // 3. Full uncancelled prewarm finishes remaining items (hitting RAM cache for already-done ones!)
    let cancel_none = AtomicBool::new(false);
    let final_done = AtomicUsize::new(0);
    let stats_full = engine.prewarm_batch(&paths, ThumbVariant::Grid, &cancel_none, |done, total| {
        assert_eq!(total, paths.len());
        final_done.fetch_max(done, Ordering::Relaxed);
    });
    assert_eq!(final_done.load(Ordering::Relaxed), paths.len());
    assert_eq!(stats_full.succeeded(), 36);
    assert_eq!(stats_full.failed, 1);
    assert!(
        stats_full.cache_hits_ram >= 1,
        "Expected already-warmed items from cancelled run to hit RAM cache"
    );

    // 4. Reopen disk DB and run prewarm again -> ALL 36 valid files MUST hit `redb` disk cache!
    drop(engine);
    let engine2 = ThumbEngine::open(&db_path).unwrap();
    let stats_warm = engine2.prewarm_batch(&paths, ThumbVariant::Grid, &cancel_none, |_, _| {});
    assert_eq!(stats_warm.cache_hits_disk, 36);
    assert_eq!(stats_warm.generated_full_decode, 0);
    assert_eq!(stats_warm.failed, 1);
}

#[test]
fn test_bonus_ram_lru_eviction_and_fit_dimensions() {
    assert_eq!(fit_dimensions(3840, 2160, 320), (320, 180));
    assert_eq!(fit_dimensions(200, 100, 320), (200, 100)); // Never upscale
    assert_eq!(fit_dimensions(1000, 2000, 640), (320, 640));

    // Tiny RAM cap (10 KB) forces eviction while redb still keeps all entries on disk.
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("lru.redb");
    let engine = ThumbEngine::open_with_ram_limit(&db_path, 10 * 1024).unwrap();

    for i in 0..8 {
        let p = dir.path().join(format!("lru_{i}.jpg"));
        let img = make_gradient_image(640, 480);
        fs::write(&p, encode_jpeg(&img, 90)).unwrap();
        let _ = engine.get_or_generate(&p, ThumbVariant::Grid).unwrap();
    }

    let stats = engine.cache_stats();
    assert!(
        stats.ram_bytes <= 10 * 1024,
        "RAM cache exceeded bound: {} > 10240",
        stats.ram_bytes
    );
    assert_eq!(stats.disk_entries, 8);
}

#[test]
fn test_bonus_grayscale_jpeg_and_plain_tiff_and_webp() {
    let dir = TempDir::new().unwrap();
    let engine = ThumbEngine::in_memory().unwrap();

    // 1. Grayscale 1-channel JPEG -> must decode cleanly to RGB8 JPEG thumbnail.
    let gray_img = image::GrayImage::from_fn(800, 600, |x, y| {
        image::Luma([((x + y) % 256) as u8])
    });
    let mut gray_bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut gray_bytes, 85)
        .encode(gray_img.as_raw(), 800, 600, ExtendedColorType::L8)
        .unwrap();
    let gray_path = dir.path().join("mono.jpg");
    fs::write(&gray_path, &gray_bytes).unwrap();
    let gray_thumb = engine.get_or_generate(&gray_path, ThumbVariant::Grid).unwrap();
    assert_eq!(parse_jpeg_dimensions(&gray_thumb), Some((320, 240)));

    // 2. Plain uncompressed RGB TIFF (no embedded JPEG preview) -> falls back to Stage 3 cleanly.
    let tiff_path = dir.path().join("plain.tif");
    let quad = make_quadrant_image(640, 480);
    quad.save_with_format(&tiff_path, image::ImageFormat::Tiff).unwrap();
    let (tiff_thumb, tiff_origin) = engine
        .get_or_generate_with_origin(&tiff_path, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(tiff_origin, ThumbOrigin::GeneratedFullDecode);
    assert_eq!(parse_jpeg_dimensions(&tiff_thumb), Some((320, 240)));

    // 3. WebP image -> falls back to Stage 3 cleanly.
    let webp_path = dir.path().join("sample.webp");
    quad.save_with_format(&webp_path, image::ImageFormat::WebP).unwrap();
    let (webp_thumb, webp_origin) = engine
        .get_or_generate_with_origin(&webp_path, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(webp_origin, ThumbOrigin::GeneratedFullDecode);
    assert_eq!(parse_jpeg_dimensions(&webp_thumb), Some((320, 240)));
}

// ============================================================================
// P0/P1 Optimization Wave (#23) & PNG/MP4 Addendum (#30) Verification Tests
// ============================================================================

#[test]
fn test_opt_zero_copy_ifd1_passthrough_and_orientation_guard() {
    let dir = TempDir::new().unwrap();
    let engine = ThumbEngine::in_memory().unwrap();

    let main_blue = encode_jpeg(&RgbImage::from_pixel(1200, 800, Rgb([15, 25, 235])), 85);
    let thumb_red = encode_jpeg(&RgbImage::from_pixel(240, 160, Rgb([235, 20, 20])), 85);

    // 1. Upright IFD1 (orientation=1, 240x160 <= 320px) + trailing 0x00 EXIF padding ->
    //    MUST pass through zero-copy (byte-identical to `thumb_red` after trimming 0x00 padding)!
    let mut padded_thumb = thumb_red.clone();
    padded_thumb.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]);
    let app1_ok = build_exif_app1_segment(1, Some(&padded_thumb), false);
    let p_pass = dir.path().join("ifd1_passthrough.jpg");
    fs::write(&p_pass, inject_app1_into_jpeg(&main_blue, &app1_ok)).unwrap();

    let (out_bytes, origin) = engine
        .get_or_generate_with_origin(&p_pass, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(origin, ThumbOrigin::GeneratedIfd1);
    assert_eq!(
        out_bytes.as_ref(),
        thumb_red.as_slice(),
        "Zero-copy IFD1 pass-through must return exact embedded JPEG bytes without re-encoding"
    );

    // 2. Rotated IFD1 (orientation=6, 240x160) MUST NOT bypass rotation -> rotated to 160x240!
    let quad_thumb = encode_jpeg(&make_quadrant_image(240, 160), 92);
    let app1_rot = build_exif_app1_segment(6, Some(&quad_thumb), false);
    let p_rot = dir.path().join("ifd1_orient6.jpg");
    fs::write(&p_rot, inject_app1_into_jpeg(&main_blue, &app1_rot)).unwrap();

    let (rot_bytes, rot_origin) = engine
        .get_or_generate_with_origin(&p_rot, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(rot_origin, ThumbOrigin::GeneratedIfd1);
    assert_eq!(parse_jpeg_dimensions(&rot_bytes), Some((160, 240)));
}

#[test]
fn test_opt_coalesced_background_flusher_and_persistence() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("coalesced.redb");

    // Create 150 distinct small JPEGs (> FLUSH_BATCH_SIZE=128) to exercise both Durability::None
    // burst batching AND Durability::Immediate final sealing on flush() + Drop!
    let base_jpeg = encode_jpeg(&make_gradient_image(400, 300), 80);
    let mut paths = Vec::with_capacity(150);
    for i in 0..150 {
        let p = dir.path().join(format!("burst_{i:03}.jpg"));
        fs::write(&p, &base_jpeg).unwrap();
        paths.push(p);
    }

    {
        let engine = ThumbEngine::open(&db_path).unwrap();
        // Fire all 150 on-demand `get_or_generate` calls concurrently across threads!
        let handles: Vec<_> = (0..6)
            .map(|t| {
                let eng = engine.clone();
                let slice: Vec<PathBuf> = paths[t * 25..(t + 1) * 25].to_vec();
                std::thread::spawn(move || {
                    for p in slice {
                        let b = eng.get_or_generate(&p, ThumbVariant::Grid).unwrap();
                        assert_eq!(parse_jpeg_dimensions(&b), Some((320, 240)));
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }

        // Explicit flush guarantees durability even before Drop.
        engine.flush().unwrap();
        let st = engine.cache_stats();
        assert_eq!(st.disk_entries, 150);
    }

    // Reopen database fresh (empty RAM) -> all 150 MUST hit persistent redb disk cache!
    let reopened = ThumbEngine::open(&db_path).unwrap();
    for p in &paths {
        let (_, origin) = reopened
            .get_or_generate_with_origin(p, ThumbVariant::Grid)
            .unwrap();
        assert_eq!(origin, ThumbOrigin::CacheDisk);
    }
}

#[test]
fn test_opt_single_flight_dedup_concurrent_requests() {
    let dir = TempDir::new().unwrap();
    let engine = ThumbEngine::in_memory().unwrap();

    // Use a 4K JPEG so decode takes long enough for all 8 barrier-released threads to collide.
    let img_4k = make_gradient_image(3840, 2160);
    let path = dir.path().join("single_flight_4k.jpg");
    fs::write(&path, encode_jpeg(&img_4k, 88)).unwrap();

    let n_threads = 8usize;
    let barrier = Arc::new(Barrier::new(n_threads));
    let handles: Vec<_> = (0..n_threads)
        .map(|_| {
            let eng = engine.clone();
            let p = path.clone();
            let b = Arc::clone(&barrier);
            std::thread::spawn(move || {
                b.wait();
                eng.get_or_generate_with_origin(&p, ThumbVariant::Preview)
                    .unwrap()
            })
        })
        .collect();

    let mut results = Vec::with_capacity(n_threads);
    for h in handles {
        results.push(h.join().unwrap());
    }

    let first_bytes = &results[0].0;
    assert_eq!(parse_jpeg_dimensions(first_bytes), Some((1920, 1080)));
    let generated_count = results
        .iter()
        .filter(|(_, origin)| *origin == ThumbOrigin::GeneratedFullDecode)
        .count();
    let coalesced_count = results
        .iter()
        .filter(|(_, origin)| *origin == ThumbOrigin::CacheRam)
        .count();

    assert_eq!(
        generated_count, 1,
        "Single-flight must decode exactly once across {n_threads} concurrent callers (got {generated_count})"
    );
    assert_eq!(coalesced_count, n_threads - 1);
    for (bytes, _) in &results {
        assert_eq!(bytes, first_bytes);
    }
}

#[test]
fn test_opt_lexical_path_key_normalization_zero_syscalls() {
    // Paths do NOT exist on disk -> proves compute_cache_key performs ZERO fs::canonicalize I/O!
    #[cfg(windows)]
    {
        let p1 = Path::new(r"C:\NonExistent\Dir\Sub\..\Photo.JPG");
        let p2 = Path::new(r"c:/nonexistent/dir/photo.jpg");
        let p3 = Path::new(r"\\?\C:\NonExistent\Dir\\.\Photo.JPG");
        assert_eq!(normalize_path_lexical(p1), normalize_path_lexical(p2));
        assert_eq!(normalize_path_lexical(p1), normalize_path_lexical(p3));
        assert_eq!(
            compute_cache_key(p1, 12345, 999999, ThumbVariant::Grid),
            compute_cache_key(p2, 12345, 999999, ThumbVariant::Grid)
        );
        assert_eq!(
            compute_cache_key(p1, 12345, 999999, ThumbVariant::Grid),
            compute_cache_key(p3, 12345, 999999, ThumbVariant::Grid)
        );
        // Cyrillic case-folding parity on Windows
        let c1 = Path::new(r"D:\Фото\Москва\Снимок 1.JPG");
        let c2 = Path::new(r"d:/фото/москва/снимок 1.jpg");
        assert_eq!(
            compute_cache_key(c1, 500, 100, ThumbVariant::Preview),
            compute_cache_key(c2, 500, 100, ThumbVariant::Preview)
        );
    }

    // Different variant or size/mtime must produce distinct keys.
    let base = Path::new(r"C:\NonExistent\a.jpg");
    assert_ne!(
        compute_cache_key(base, 100, 1, ThumbVariant::Grid),
        compute_cache_key(base, 100, 1, ThumbVariant::Preview)
    );
    assert_ne!(
        compute_cache_key(base, 100, 1, ThumbVariant::Grid),
        compute_cache_key(base, 100, 2, ThumbVariant::Grid)
    );
}

#[test]
fn test_opt_large_mmap_jpeg_and_clean_handle_release() {
    let dir = TempDir::new().unwrap();
    let engine = ThumbEngine::in_memory().unwrap();

    // Generate a high-entropy 3200x2400 JPEG > 1 MiB so Stage 3 uses `ExtractedImage::JpegMmap`!
    let (w, h) = (3200u32, 2400u32);
    let mut raw = vec![0u8; (w as usize) * (h as usize) * 3];
    let mut state: u32 = 0x1234_5678;
    for b in &mut raw {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *b = (state >> 24) as u8;
    }
    let noisy = RgbImage::from_raw(w, h, raw).unwrap();
    let jpeg = encode_jpeg(&noisy, 92);
    assert!(
        jpeg.len() > 1024 * 1024,
        "Expected noisy 3200x2400 JPEG > 1 MiB to trigger mmap path, got {} bytes",
        jpeg.len()
    );

    let path = dir.path().join("big_mmap.jpg");
    fs::write(&path, &jpeg).unwrap();

    let grid = engine.get_or_generate(&path, ThumbVariant::Grid).unwrap();
    let med = engine.get_or_generate(&path, ThumbVariant::Medium).unwrap();
    let prev = engine.get_or_generate(&path, ThumbVariant::Preview).unwrap();

    assert_eq!(parse_jpeg_dimensions(&grid), Some((320, 240)));
    assert_eq!(parse_jpeg_dimensions(&med), Some((640, 480)));
    assert_eq!(parse_jpeg_dimensions(&prev), Some((1920, 1440)));

    // Immediately deleting the source file on Windows proves the `Mmap` handle was dropped cleanly!
    fs::remove_file(&path).expect("mmap handle must be released before get_or_generate returns");
}

#[test]
fn test_addendum_png_rgb_and_rgba_darkroom_composite() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("png_cache.redb");

    // 1. Opaque RGB8 PNG (800x600)
    let rgb_png_path = dir.path().join("opaque_rgb.png");
    make_quadrant_image(800, 600)
        .save_with_format(&rgb_png_path, image::ImageFormat::Png)
        .unwrap();

    // 2. RGBA8 PNG (640x480): left half fully transparent (255,0,0,0), right half opaque GREEN (20,220,30,255)
    let rgba_img = RgbaImage::from_fn(640, 480, |x, _| {
        if x < 320 {
            Rgba([255, 0, 0, 0])
        } else {
            Rgba([20, 220, 30, 255])
        }
    });
    let rgba_png_path = dir.path().join("transparent_rgba.png");
    rgba_img
        .save_with_format(&rgba_png_path, image::ImageFormat::Png)
        .unwrap();

    {
        let engine = ThumbEngine::open(&db_path).unwrap();

        let (rgb_thumb, orig1) = engine
            .get_or_generate_with_origin(&rgb_png_path, ThumbVariant::Grid)
            .unwrap();
        assert_eq!(orig1, ThumbOrigin::GeneratedFullDecode);
        assert_eq!(parse_jpeg_dimensions(&rgb_thumb), Some((320, 240)));

        let (rgba_thumb, orig2) = engine
            .get_or_generate_with_origin(&rgba_png_path, ThumbVariant::Grid)
            .unwrap();
        assert_eq!(orig2, ThumbOrigin::GeneratedFullDecode);
        let decoded = decode_output_rgb(&rgba_thumb);
        assert_eq!(decoded.dimensions(), (320, 240));

        // Transparent left half must composite onto darkroom graphite (~24,24,27), NOT bright red!
        let left_px = decoded.get_pixel(80, 120);
        assert!(
            left_px[0] < 45 && left_px[1] < 45 && left_px[2] < 45,
            "Transparent RGBA pixel should composite on darkroom graphite, got {:?}",
            left_px
        );
        // Opaque right half must remain vivid green.
        let right_px = decoded.get_pixel(240, 120);
        assert!(
            right_px[1] > 180 && right_px[0] < 60,
            "Opaque RGBA pixel should remain GREEN, got {:?}",
            right_px
        );

        engine.flush().unwrap();
    }

    // Reopen redb cache -> both PNG thumbnails hit disk cache!
    let engine2 = ThumbEngine::open(&db_path).unwrap();
    let (_, hit1) = engine2
        .get_or_generate_with_origin(&rgb_png_path, ThumbVariant::Grid)
        .unwrap();
    let (_, hit2) = engine2
        .get_or_generate_with_origin(&rgba_png_path, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(hit1, ThumbOrigin::CacheDisk);
    assert_eq!(hit2, ThumbOrigin::CacheDisk);
}

fn wrap_isobmff_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = (8 + payload.len()) as u32;
    let mut b = Vec::with_capacity(size as usize);
    b.extend_from_slice(&size.to_be_bytes());
    b.extend_from_slice(fourcc);
    b.extend_from_slice(payload);
    b
}

#[test]
fn test_addendum_mp4_mov_covr_and_darkroom_video_card() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("video_cache.redb");
    let engine = ThumbEngine::open(&db_path).unwrap();

    // 1. Minimal MP4 without `covr` atom -> crisp 320x200 darkroom video-card JPEG!
    let plain_mp4 = dir.path().join("clip_no_cover.mp4");
    {
        let ftyp = wrap_isobmff_box(b"ftyp", b"isom\x00\x00\x02\x00isomiso2mp41");
        let mvhd = wrap_isobmff_box(b"mvhd", &[0u8; 32]);
        let moov = wrap_isobmff_box(b"moov", &mvhd);
        let mdat = wrap_isobmff_box(b"mdat", &[0x11u8; 1024]);
        let mut f = File::create(&plain_mp4).unwrap();
        f.write_all(&ftyp).unwrap();
        f.write_all(&moov).unwrap();
        f.write_all(&mdat).unwrap();
    }

    let card_grid = engine
        .get_or_generate(&plain_mp4, ThumbVariant::Grid)
        .unwrap();
    let card_rgb = decode_output_rgb(&card_grid);
    assert_eq!(card_rgb.dimensions(), (320, 200));
    // Outer frame should be dark graphite; center play triangle should be crisp light grey (#E4E4E7)!
    let bg_px = card_rgb.get_pixel(24, 24);
    let play_px = card_rgb.get_pixel(158, 100);
    assert!(
        bg_px[0] < 40 && bg_px[1] < 40 && bg_px[2] < 45,
        "Video card background should be dark graphite, got {:?}",
        bg_px
    );
    assert!(
        play_px[0] > 180 && play_px[1] > 180 && play_px[2] > 180,
        "Video card center play triangle should be bright light grey, got {:?}",
        play_px
    );

    // Preview variant also succeeds cleanly on MP4 without error.
    let card_prev = engine
        .get_or_generate(&plain_mp4, ThumbVariant::Preview)
        .unwrap();
    assert_eq!(parse_jpeg_dimensions(&card_prev), Some((320, 200)));

    // 2. MP4 WITH embedded QuickTime `moov/udta/meta/ilst/covr/data` JPEG cover art + 2 MiB `mdat`!
    let covr_mp4 = dir.path().join("clip_with_jpeg_covr.mp4");
    {
        let ftyp = wrap_isobmff_box(b"ftyp", b"mp42\x00\x00\x00\x00mp42isom");
        let cover_jpeg = encode_jpeg(&RgbImage::from_pixel(640, 360, Rgb([235, 30, 30])), 90);
        let mut data_payload = Vec::with_capacity(8 + cover_jpeg.len());
        data_payload.extend_from_slice(&13u32.to_be_bytes()); // type = JPEG (13)
        data_payload.extend_from_slice(&0u32.to_be_bytes()); // locale
        data_payload.extend_from_slice(&cover_jpeg);
        let data_box = wrap_isobmff_box(b"data", &data_payload);
        let covr_box = wrap_isobmff_box(b"covr", &data_box);
        let ilst_box = wrap_isobmff_box(b"ilst", &covr_box);
        let mut meta_payload = vec![0u8; 4]; // FullBox version + flags
        meta_payload.extend_from_slice(&ilst_box);
        let meta_box = wrap_isobmff_box(b"meta", &meta_payload);
        let udta_box = wrap_isobmff_box(b"udta", &meta_box);
        let moov_box = wrap_isobmff_box(b"moov", &udta_box);

        // Place 2 MiB `mdat` BEFORE `moov` to prove O(1) box skipping works!
        let mdat_size = (8 + 2 * 1024 * 1024) as u32;
        let mut f = File::create(&covr_mp4).unwrap();
        f.write_all(&ftyp).unwrap();
        f.write_all(&mdat_size.to_be_bytes()).unwrap();
        f.write_all(b"mdat").unwrap();
        f.write_all(&vec![0x22u8; 2 * 1024 * 1024]).unwrap();
        f.write_all(&moov_box).unwrap();
    }

    let (covr_bytes, covr_origin) = engine
        .get_or_generate_with_origin(&covr_mp4, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(covr_origin, ThumbOrigin::GeneratedRawPreview);
    let covr_rgb = decode_output_rgb(&covr_bytes);
    assert_eq!(covr_rgb.dimensions(), (320, 180));
    let cpx = covr_rgb.get_pixel(160, 90);
    assert!(
        cpx[0] > 200 && cpx[1] < 60 && cpx[2] < 60,
        "Expected RED JPEG cover extracted from MP4 covr atom, got {:?}",
        cpx
    );

    // 3. MOV WITH embedded `moov/meta/ilst/covr/data` PNG cover art (no `udta` wrapper)
    let covr_mov = dir.path().join("clip_with_png_covr.mov");
    {
        let ftyp = wrap_isobmff_box(b"ftyp", b"qt  \x20\x05\x03\x00qt  ");
        let mut png_bytes = Vec::new();
        let blue_img = RgbImage::from_pixel(480, 320, Rgb([20, 30, 235]));
        blue_img
            .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();
        let mut data_payload = Vec::with_capacity(8 + png_bytes.len());
        data_payload.extend_from_slice(&14u32.to_be_bytes()); // type = PNG (14)
        data_payload.extend_from_slice(&0u32.to_be_bytes());
        data_payload.extend_from_slice(&png_bytes);
        let data_box = wrap_isobmff_box(b"data", &data_payload);
        let covr_box = wrap_isobmff_box(b"covr", &data_box);
        let ilst_box = wrap_isobmff_box(b"ilst", &covr_box);
        let meta_box = wrap_isobmff_box(b"meta", &ilst_box); // Non-FullBox QuickTime meta
        let moov_box = wrap_isobmff_box(b"moov", &meta_box);
        let mut f = File::create(&covr_mov).unwrap();
        f.write_all(&ftyp).unwrap();
        f.write_all(&moov_box).unwrap();
    }

    let (mov_bytes, mov_origin) = engine
        .get_or_generate_with_origin(&covr_mov, ThumbVariant::Grid)
        .unwrap();
    assert_eq!(mov_origin, ThumbOrigin::GeneratedRawPreview);
    let mov_rgb = decode_output_rgb(&mov_bytes);
    assert_eq!(mov_rgb.dimensions(), (320, 213));
    assert!(mov_rgb.get_pixel(160, 106)[2] > 200);

    // 4. Corrupt garbage `.mp4` must return clean Err without panicking.
    let bad_mp4 = dir.path().join("corrupt.mp4");
    fs::write(&bad_mp4, b"THIS_IS_NOT_AN_MP4_CONTAINER").unwrap();
    assert!(engine.get_or_generate(&bad_mp4, ThumbVariant::Grid).is_err());
}
