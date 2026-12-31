use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use anyhow::{bail, Context, Result};
use chrono::{Duration, TimeZone, Utc};
use grs_core::iptc::{build_app13_payload, IptcData, PHOTOSHOP_APP13_PREFIX};
use grs_core::xmp::{serialize_xmp, XmpData, DEFAULT_EMBEDDED_XMP_PADDING, JPEG_XMP_PREFIX};
use grs_core::{discover_exiftool, EditorialInfo, HeadingRef, LocationInfo};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Deterministic corpus layout sizes matching the GeoRustSetter benchmark specification.
#[derive(Debug, Clone, Copy)]
pub struct CorpusConfig {
    pub heavy_jpeg_count: usize,
    pub ultra_jpeg_count: usize,
    pub heavy_raw_count: usize,
    pub heavy_png_count: usize,
    pub heavy_mp4_count: usize,
    pub flat_tree_regular_jpegs: usize,
    pub flat_tree_buddy_pairs: usize,
    pub track_files: usize,
    pub points_per_track: usize,
    pub verify_with_exiftool: bool,
}

impl Default for CorpusConfig {
    fn default() -> Self {
        Self {
            heavy_jpeg_count: 100,
            ultra_jpeg_count: 20,
            heavy_raw_count: 100,
            heavy_png_count: 50,
            heavy_mp4_count: 20,
            flat_tree_regular_jpegs: 600,
            flat_tree_buddy_pairs: 200, // 200 DNG + 200 JPEG = 400 files (+ 600 = 1,000 photos)
            track_files: 5,
            points_per_track: 10_000, // 5 * 10,000 = 50,000 trackpoints
            verify_with_exiftool: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirectoryCorpusStats {
    pub name: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub min_bytes: u64,
    pub max_bytes: u64,
    pub avg_bytes: u64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExifToolValidationSample {
    pub path: String,
    pub validate: String,
    pub errors: usize,
    pub warnings: usize,
    pub minor_warnings: usize,
    pub raw_warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorpusReport {
    pub out_dir: PathBuf,
    pub total_files: usize,
    pub total_bytes: u64,
    pub total_elapsed_ms: u64,
    pub directories: Vec<DirectoryCorpusStats>,
    pub track_files: usize,
    pub total_track_points: usize,
    pub validation_samples: Vec<ExifToolValidationSample>,
}

struct CameraPreset {
    make: &'static str,
    model: &'static str,
    lens: &'static str,
    focal_mm: u32,
    fnum_x10: u32,
    iso: u16,
    shutter_den: u32,
}

const CAMERA_PRESETS: &[CameraPreset] = &[
    CameraPreset {
        make: "Canon",
        model: "Canon EOS R5",
        lens: "RF24-70mm F2.8 L IS USM",
        focal_mm: 35,
        fnum_x10: 28,
        iso: 100,
        shutter_den: 500,
    },
    CameraPreset {
        make: "Canon",
        model: "Canon EOS R5",
        lens: "RF50mm F1.2 L USM",
        focal_mm: 50,
        fnum_x10: 20,
        iso: 200,
        shutter_den: 1000,
    },
    CameraPreset {
        make: "Canon",
        model: "Canon EOS R6 Mark II",
        lens: "RF70-200mm F2.8 L IS USM",
        focal_mm: 85,
        fnum_x10: 40,
        iso: 400,
        shutter_den: 320,
    },
    CameraPreset {
        make: "Canon",
        model: "Canon EOS 5D Mark IV",
        lens: "EF16-35mm f/2.8L III USM",
        focal_mm: 24,
        fnum_x10: 56,
        iso: 160,
        shutter_den: 250,
    },
];

struct RegionTrackSpec {
    file_name: &'static str,
    track_name: &'static str,
    start_lat: f64,
    start_lon: f64,
    base_ele: f64,
    city: &'static str,
    state: &'static str,
    country: &'static str,
    country_code: &'static str,
    sublocation: &'static str,
    start_epoch_secs: i64,
}

const TRACK_SPECS: &[RegionTrackSpec] = &[
    RegionTrackSpec {
        file_name: "01_europe_alps.gpx",
        track_name: "Swiss Alps Traverse — Grindelwald to Lauterbrunnen",
        start_lat: 46.6242,
        start_lon: 8.0414,
        base_ele: 1034.0,
        city: "Grindelwald",
        state: "Bern",
        country: "Switzerland",
        country_code: "CHE",
        sublocation: "Eiger North Trail",
        start_epoch_secs: 1_752_562_800, // 2025-07-15 07:00:00 UTC
    },
    RegionTrackSpec {
        file_name: "02_asia_altai.gpx",
        track_name: "Altai Expedition — Chuysky Tract & Aktru Valley",
        start_lat: 50.1156,
        start_lon: 87.9261,
        base_ele: 1780.0,
        city: "Aktash",
        state: "Altai Republic",
        country: "Russia",
        country_code: "RUS",
        sublocation: "Чуйский тракт",
        start_epoch_secs: 1_752_649_200, // 2025-07-16 07:00:00 UTC
    },
    RegionTrackSpec {
        file_name: "03_asia_tokyo.gpx",
        track_name: "Tokyo Urban Walk — Shibuya to Shinjuku & Asakusa",
        start_lat: 35.6595,
        start_lon: 139.7004,
        base_ele: 36.0,
        city: "Tokyo",
        state: "Tokyo",
        country: "Japan",
        country_code: "JPN",
        sublocation: "Shibuya Crossing",
        start_epoch_secs: 1_752_735_600, // 2025-07-17 07:00:00 UTC
    },
    RegionTrackSpec {
        file_name: "04_australia_sydney.gpx",
        track_name: "Sydney Harbour Coastal Walk — Bondi to Manly",
        start_lat: -33.8568,
        start_lon: 151.2153,
        base_ele: 18.0,
        city: "Sydney",
        state: "New South Wales",
        country: "Australia",
        country_code: "AUS",
        sublocation: "Circular Quay",
        start_epoch_secs: 1_752_822_000, // 2025-07-18 07:00:00 UTC
    },
    RegionTrackSpec {
        file_name: "05_americas_patagonia.gpx",
        track_name: "Patagonia W-Trek — Torres del Paine Circuit",
        start_lat: -50.9423,
        start_lon: -73.4068,
        base_ele: 240.0,
        city: "Puerto Natales",
        state: "Magallanes",
        country: "Chile",
        country_code: "CHL",
        sublocation: "Base Las Torres",
        start_epoch_secs: 1_752_908_400, // 2025-07-19 07:00:00 UTC
    },
];

/// Fast deterministic SplitMix64 PRNG (zero external crate overhead).
#[derive(Clone, Copy)]
struct Rng64(u64);

impl Rng64 {
    #[inline]
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    #[inline]
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// Synthesize a realistic, high-entropy photo-like RGB8 image buffer.
///
/// Combines smooth horizon/sky/landscape color gradients, multi-frequency spatial detail,
/// and deterministic high-frequency film grain/foliage texture so JPEG encoders produce
/// genuine multi-megabyte files (4–8 MB at 24 MP, 10–18 MB at 50 MP) instead of tiny solid fakes.
pub fn synthesize_realistic_rgb(width: u32, height: u32, seed: u64, grain_mask: u8) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut buf = vec![0u8; w * h * 3];

    let mut palette_rng = Rng64::new(seed);
    let p = palette_rng.next_u64();
    let sky_r = 45 + (p & 0x5F) as i32;
    let sky_g = 90 + ((p >> 8) & 0x5F) as i32;
    let sky_b = 150 + ((p >> 16) & 0x5F) as i32;
    let ground_r = 35 + ((p >> 24) & 0x4F) as i32;
    let ground_g = 60 + ((p >> 32) & 0x5F) as i32;
    let ground_b = 30 + ((p >> 40) & 0x3F) as i32;
    let horizon_y = (h * (38 + ((p >> 48) as usize % 24))) / 100;
    let half_grain = (grain_mask as i32) / 2;

    // Precompute per-column wave variation so every scene has distinct mountain ridges & light bands
    let mut col_wave = vec![0i32; w];
    let phase1 = (seed % 360) as f32 * 0.017_453;
    let phase2 = ((seed / 7) % 360) as f32 * 0.017_453;
    let inv_w = 1.0 / (w.max(1) as f32);
    for (x, slot) in col_wave.iter_mut().enumerate() {
        let fx = x as f32 * inv_w;
        let ridge = (fx * 9.0 + phase1).sin() * 28.0
            + (fx * 23.0 + phase2).cos() * 14.0
            + (fx * 61.0 + phase1 * 1.7).sin() * 7.0;
        *slot = ridge as i32;
    }

    let inv_h = 256.0 / (h.max(1) as f32);
    for y in 0..h {
        let mut rng = Rng64::new(
            seed.wrapping_mul(0x517C_C1B7_2722_0A95)
                .wrapping_add((y as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)),
        );
        let row = &mut buf[y * w * 3..(y + 1) * w * 3];
        let y_grad = (y as f32 * inv_h) as i32;
        let y_band = ((y as u32).wrapping_mul(17) ^ (y as u32 >> 3)) & 15;

        for (x, &wave) in col_wave.iter().enumerate() {
            let ridge_y = (horizon_y as i32 + wave * (h as i32 / 240).max(1)) as usize;
            let (base_r, base_g, base_b) = if y < ridge_y {
                // Sky with golden-hour vertical gradient
                (
                    sky_r + (y_grad / 3),
                    sky_g + (y_grad / 4),
                    sky_b - (y_grad / 5),
                )
            } else {
                // Mountain / foliage / urban terrain with multi-scale texture
                let tex = (((x ^ y) & 31) as i32 - 16) + (y_band as i32 - 8);
                (
                    ground_r + (y_grad / 4) + tex,
                    ground_g + (y_grad / 5) + (tex / 2),
                    ground_b + (y_grad / 6) - (tex / 2),
                )
            };

            // Fast PRNG micro-texture (3 channels packed in one u64)
            let rnd = rng.next_u64();
            let nr = ((rnd & 0xFF) as u8 & grain_mask) as i32 - half_grain;
            let ng = (((rnd >> 8) & 0xFF) as u8 & grain_mask) as i32 - half_grain;
            let nb = (((rnd >> 16) & 0xFF) as u8 & grain_mask) as i32 - half_grain;
            // Secondary mid-frequency detail so 8x8 DCT blocks stay rich
            let block_detail = ((((x >> 1) ^ (y >> 1)) & 7) as i32 - 4) * 3;

            let idx = x * 3;
            row[idx] = (base_r + nr + block_detail).clamp(0, 255) as u8;
            row[idx + 1] = (base_g + ng + block_detail).clamp(0, 255) as u8;
            row[idx + 2] = (base_b + nb - block_detail).clamp(0, 255) as u8;
        }
    }

    buf
}

fn encode_rgb_jpeg(rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity((width as usize * height as usize) / 4);
    let mut enc = JpegEncoder::new_with_quality(&mut out, quality);
    enc.encode(rgb, width, height, ExtendedColorType::Rgb8)
        .context("Failed to encode baseline JPEG")?;
    Ok(out)
}

fn encode_rgb_png_fast(rgb: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity((width as usize * height as usize) / 2);
    let enc = PngEncoder::new_with_quality(&mut out, CompressionType::Fast, PngFilterType::Sub);
    enc.write_image(rgb, width, height, ExtendedColorType::Rgb8)
        .context("Failed to encode 4K PNG")?;
    Ok(out)
}

fn mp4_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = (8 + payload.len()) as u32;
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(fourcc);
    out.extend_from_slice(payload);
    out
}

/// Write a valid ISO 14496-12 BMFF MP4 clip (`ftyp` + `moov` + `mdat`) with realistic
/// 1080p track metadata and ~10 MiB deterministic PRNG media payload.
/// Passes `ExifTool -validate` cleanly and supports pure-Rust & ExifTool ISO 6709 GPS writes.
fn write_valid_mp4_clip(
    path: &Path,
    epoch_unix_secs: i64,
    mdat_payload_bytes: usize,
    pattern_block: &[u8],
) -> Result<u64> {
    // QuickTime / ISO BMFF epoch starts 1904-01-01 (+2,082,844,800s vs Unix 1970-01-01)
    let mac_time = (epoch_unix_secs.saturating_add(2_082_844_800)) as u32;

    let mut ftyp_payload = Vec::with_capacity(16);
    ftyp_payload.extend_from_slice(b"isom");
    ftyp_payload.extend_from_slice(&0x0000_0200u32.to_be_bytes());
    ftyp_payload.extend_from_slice(b"isom");
    ftyp_payload.extend_from_slice(b"iso2");
    ftyp_payload.extend_from_slice(b"mp41");
    let ftyp = mp4_box(b"ftyp", &ftyp_payload);

    let unity_matrix: [u32; 9] = [
        0x0001_0000,
        0,
        0,
        0,
        0x0001_0000,
        0,
        0,
        0,
        0x4000_0000,
    ];

    // mvhd (version 0, 100 bytes payload)
    let mut mvhd_p = Vec::with_capacity(100);
    mvhd_p.extend_from_slice(&0u32.to_be_bytes()); // version + flags
    mvhd_p.extend_from_slice(&mac_time.to_be_bytes()); // creation_time
    mvhd_p.extend_from_slice(&mac_time.to_be_bytes()); // modification_time
    mvhd_p.extend_from_slice(&1000u32.to_be_bytes()); // timescale
    mvhd_p.extend_from_slice(&5000u32.to_be_bytes()); // duration (5.0s)
    mvhd_p.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // rate 1.0
    mvhd_p.extend_from_slice(&0x0100u16.to_be_bytes()); // volume 1.0
    mvhd_p.extend_from_slice(&[0u8; 10]); // reserved
    for m in unity_matrix {
        mvhd_p.extend_from_slice(&m.to_be_bytes());
    }
    mvhd_p.extend_from_slice(&[0u8; 24]); // pre_defined
    mvhd_p.extend_from_slice(&2u32.to_be_bytes()); // next_track_ID
    let mvhd = mp4_box(b"mvhd", &mvhd_p);

    // tkhd (version 0, flags=3 enabled+in_movie, 84 bytes payload)
    let mut tkhd_p = Vec::with_capacity(84);
    tkhd_p.extend_from_slice(&3u32.to_be_bytes()); // version=0, flags=3
    tkhd_p.extend_from_slice(&mac_time.to_be_bytes());
    tkhd_p.extend_from_slice(&mac_time.to_be_bytes());
    tkhd_p.extend_from_slice(&1u32.to_be_bytes()); // track_ID
    tkhd_p.extend_from_slice(&0u32.to_be_bytes()); // reserved
    tkhd_p.extend_from_slice(&5000u32.to_be_bytes()); // duration
    tkhd_p.extend_from_slice(&[0u8; 16]); // reserved/layer/alt_group/volume/reserved
    for m in unity_matrix {
        tkhd_p.extend_from_slice(&m.to_be_bytes());
    }
    tkhd_p.extend_from_slice(&(1920u32 << 16).to_be_bytes()); // width 1920.0
    tkhd_p.extend_from_slice(&(1080u32 << 16).to_be_bytes()); // height 1080.0
    let tkhd = mp4_box(b"tkhd", &tkhd_p);

    // mdhd (version 0, 24 bytes payload)
    let mut mdhd_p = Vec::with_capacity(24);
    mdhd_p.extend_from_slice(&0u32.to_be_bytes());
    mdhd_p.extend_from_slice(&mac_time.to_be_bytes());
    mdhd_p.extend_from_slice(&mac_time.to_be_bytes());
    mdhd_p.extend_from_slice(&30_000u32.to_be_bytes()); // timescale
    mdhd_p.extend_from_slice(&150_000u32.to_be_bytes()); // duration
    mdhd_p.extend_from_slice(&0x55C4u16.to_be_bytes()); // language 'und'
    mdhd_p.extend_from_slice(&0u16.to_be_bytes());
    let mdhd = mp4_box(b"mdhd", &mdhd_p);

    // hdlr
    let mut hdlr_p = Vec::with_capacity(37);
    hdlr_p.extend_from_slice(&0u32.to_be_bytes());
    hdlr_p.extend_from_slice(&0u32.to_be_bytes());
    hdlr_p.extend_from_slice(b"vide");
    hdlr_p.extend_from_slice(&[0u8; 12]);
    hdlr_p.extend_from_slice(b"VideoHandler\0");
    let hdlr = mp4_box(b"hdlr", &hdlr_p);

    // vmhd
    let mut vmhd_p = Vec::with_capacity(12);
    vmhd_p.extend_from_slice(&1u32.to_be_bytes()); // version=0, flags=1
    vmhd_p.extend_from_slice(&[0u8; 8]);
    let vmhd = mp4_box(b"vmhd", &vmhd_p);

    // dinf -> dref -> url
    let url_box = mp4_box(b"url ", &1u32.to_be_bytes());
    let mut dref_p = Vec::with_capacity(8 + url_box.len());
    dref_p.extend_from_slice(&0u32.to_be_bytes());
    dref_p.extend_from_slice(&1u32.to_be_bytes());
    dref_p.extend_from_slice(&url_box);
    let dinf = mp4_box(b"dinf", &mp4_box(b"dref", &dref_p));

    // stsd -> minimal avc1 visual sample entry (78 bytes payload -> 86 bytes box)
    let mut avc1_p = Vec::with_capacity(78);
    avc1_p.extend_from_slice(&[0u8; 6]); // reserved
    avc1_p.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
    avc1_p.extend_from_slice(&[0u8; 16]); // pre_defined + reserved
    avc1_p.extend_from_slice(&1920u16.to_be_bytes()); // width
    avc1_p.extend_from_slice(&1080u16.to_be_bytes()); // height
    avc1_p.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // 72 dpi horiz
    avc1_p.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // 72 dpi vert
    avc1_p.extend_from_slice(&0u32.to_be_bytes()); // reserved
    avc1_p.extend_from_slice(&1u16.to_be_bytes()); // frame_count
    avc1_p.extend_from_slice(&[0u8; 32]); // compressorname
    avc1_p.extend_from_slice(&0x0018u16.to_be_bytes()); // depth 24
    avc1_p.extend_from_slice(&0xFFFFu16.to_be_bytes()); // pre_defined = -1
    let avc1 = mp4_box(b"avc1", &avc1_p);
    let mut stsd_p = Vec::with_capacity(8 + avc1.len());
    stsd_p.extend_from_slice(&0u32.to_be_bytes());
    stsd_p.extend_from_slice(&1u32.to_be_bytes());
    stsd_p.extend_from_slice(&avc1);
    let stsd = mp4_box(b"stsd", &stsd_p);

    // stts, stsc, stsz
    let mut stts_p = Vec::with_capacity(16);
    stts_p.extend_from_slice(&0u32.to_be_bytes());
    stts_p.extend_from_slice(&1u32.to_be_bytes());
    stts_p.extend_from_slice(&1u32.to_be_bytes());
    stts_p.extend_from_slice(&150_000u32.to_be_bytes());
    let stts = mp4_box(b"stts", &stts_p);

    let mut stsc_p = Vec::with_capacity(20);
    stsc_p.extend_from_slice(&0u32.to_be_bytes());
    stsc_p.extend_from_slice(&1u32.to_be_bytes());
    stsc_p.extend_from_slice(&1u32.to_be_bytes());
    stsc_p.extend_from_slice(&1u32.to_be_bytes());
    stsc_p.extend_from_slice(&1u32.to_be_bytes());
    let stsc = mp4_box(b"stsc", &stsc_p);

    let mut stsz_p = Vec::with_capacity(12);
    stsz_p.extend_from_slice(&0u32.to_be_bytes());
    stsz_p.extend_from_slice(&(mdat_payload_bytes as u32).to_be_bytes());
    stsz_p.extend_from_slice(&1u32.to_be_bytes());
    let stsz = mp4_box(b"stsz", &stsz_p);

    // Build moov once with placeholder stco=0 to know exact moov size, then patch chunk_offset!
    let build_moov = |mdat_data_offset: u32| -> Vec<u8> {
        let mut stco_p = Vec::with_capacity(12);
        stco_p.extend_from_slice(&0u32.to_be_bytes());
        stco_p.extend_from_slice(&1u32.to_be_bytes());
        stco_p.extend_from_slice(&mdat_data_offset.to_be_bytes());
        let stco = mp4_box(b"stco", &stco_p);

        let mut stbl_p = Vec::new();
        stbl_p.extend_from_slice(&stsd);
        stbl_p.extend_from_slice(&stts);
        stbl_p.extend_from_slice(&stsc);
        stbl_p.extend_from_slice(&stsz);
        stbl_p.extend_from_slice(&stco);
        let stbl = mp4_box(b"stbl", &stbl_p);

        let mut minf_p = Vec::new();
        minf_p.extend_from_slice(&vmhd);
        minf_p.extend_from_slice(&dinf);
        minf_p.extend_from_slice(&stbl);
        let minf = mp4_box(b"minf", &minf_p);

        let mut mdia_p = Vec::new();
        mdia_p.extend_from_slice(&mdhd);
        mdia_p.extend_from_slice(&hdlr);
        mdia_p.extend_from_slice(&minf);
        let mdia = mp4_box(b"mdia", &mdia_p);

        let mut trak_p = Vec::new();
        trak_p.extend_from_slice(&tkhd);
        trak_p.extend_from_slice(&mdia);
        let trak = mp4_box(b"trak", &trak_p);

        let mut moov_p = Vec::new();
        moov_p.extend_from_slice(&mvhd);
        moov_p.extend_from_slice(&trak);
        mp4_box(b"moov", &moov_p)
    };

    let moov_probe = build_moov(0);
    let mdat_data_offset = (ftyp.len() + moov_probe.len() + 8) as u32;
    let moov = build_moov(mdat_data_offset);
    debug_assert_eq!(moov.len(), moov_probe.len());

    let mdat_box_size = (8 + mdat_payload_bytes) as u32;
    let file = File::create(path).with_context(|| format!("create MP4 {}", path.display()))?;
    let mut w = BufWriter::with_capacity(256 * 1024, file);
    w.write_all(&ftyp)?;
    w.write_all(&moov)?;
    w.write_all(&mdat_box_size.to_be_bytes())?;
    w.write_all(b"mdat")?;

    let mut remaining = mdat_payload_bytes;
    while remaining > 0 {
        let n = remaining.min(pattern_block.len());
        w.write_all(&pattern_block[..n])?;
        remaining -= n;
    }
    w.flush()?;

    Ok((ftyp.len() + moov.len() + 8 + mdat_payload_bytes) as u64)
}

/// Fast box/nearest downsample of RGB8 buffer to generate a matching 320×213 IFD1 thumbnail
/// directly from the full-res scene buffer without re-synthesizing.
fn fast_downsample_rgb(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut dst = vec![0u8; (dst_w as usize) * (dst_h as usize) * 3];
    let sw = src_w as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let step_x = (src_w as usize) / dw.max(1);
    let step_y = (src_h as usize) / dh.max(1);

    for dy in 0..dh {
        let sy = ((dy * (src_h as usize)) / dh).min(src_h as usize - 1);
        let sy2 = (sy + step_y / 2).min(src_h as usize - 1);
        for dx in 0..dw {
            let sx = ((dx * sw) / dw).min(sw - 1);
            let sx2 = (sx + step_x / 2).min(sw - 1);

            // 4-tap average for anti-aliased thumbnail look
            let i0 = (sy * sw + sx) * 3;
            let i1 = (sy * sw + sx2) * 3;
            let i2 = (sy2 * sw + sx) * 3;
            let i3 = (sy2 * sw + sx2) * 3;
            let o = (dy * dw + dx) * 3;
            for c in 0..3 {
                let sum = src[i0 + c] as u32
                    + src[i1 + c] as u32
                    + src[i2 + c] as u32
                    + src[i3 + c] as u32;
                dst[o + c] = (sum / 4) as u8;
            }
        }
    }
    dst
}

#[inline]
fn ifd_entry(tag: u16, typ: u16, cnt: u32, val: [u8; 4]) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[0..2].copy_from_slice(&tag.to_le_bytes());
    b[2..4].copy_from_slice(&typ.to_le_bytes());
    b[4..8].copy_from_slice(&cnt.to_le_bytes());
    b[8..12].copy_from_slice(&val);
    b
}

fn push_ascii_aligned(buf: &mut Vec<u8>, s: &str) -> (u32, u32) {
    if buf.len() % 2 == 1 {
        buf.push(0);
    }
    let off = buf.len() as u32;
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
    let cnt = (s.len() + 1) as u32;
    if buf.len() % 2 == 1 {
        buf.push(0);
    }
    (off, cnt)
}

fn push_rat_aligned(buf: &mut Vec<u8>, num: u32, den: u32) -> u32 {
    if buf.len() % 2 == 1 {
        buf.push(0);
    }
    let off = buf.len() as u32;
    buf.extend_from_slice(&num.to_le_bytes());
    buf.extend_from_slice(&den.to_le_bytes());
    off
}

/// Build a strictly ExifTool-`-validate`-clean EXIF TIFF block with:
/// - IFD0 (Make, Model, Orientation, XRes/YRes, Software, ModifyDate, YCbCrPositioning, ExifOffset)
/// - ExifIFD (ExposureTime, FNumber, ISO, ExifVersion 0232, DateTimeOriginal, CreateDate,
///   ComponentsConfiguration, FocalLength, Canon MakerNote [0x927C] with TIFF-relative OwnerName,
///   FlashpixVersion, ColorSpace, ExifImageWidth, ExifImageHeight, LensModel)
/// - Optional IFD1 (320×213 embedded JPEG thumbnail with Compression=6, XRes/YRes/Unit, Offset/Length)
fn build_valid_canon_exif_tiff(
    preset: &CameraPreset,
    owner_name: &str,
    datetime_exif: &str,
    width: u32,
    height: u32,
    ifd1_thumb_jpeg: Option<&[u8]>,
) -> Vec<u8> {
    let mut tiff = Vec::with_capacity(4096 + ifd1_thumb_jpeg.map_or(0, |t| t.len()));
    // TIFF Little-Endian Header
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&0x002Au16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());

    // Reserve IFD0: 10 entries -> 2 + 10*12 + 4 = 126 bytes (offset 8..134)
    const IFD0_COUNT: usize = 10;
    let ifd0_size = 2 + IFD0_COUNT * 12 + 4;
    tiff.resize(8 + ifd0_size, 0);

    let (make_off, make_cnt) = push_ascii_aligned(&mut tiff, preset.make);
    let (model_off, model_cnt) = push_ascii_aligned(&mut tiff, preset.model);
    let xres_off = push_rat_aligned(&mut tiff, 72, 1);
    let yres_off = push_rat_aligned(&mut tiff, 72, 1);
    let (sw_off, sw_cnt) = push_ascii_aligned(&mut tiff, "GeoRustSetter BenchGen 1.0");
    let (mod_off, mod_cnt) = push_ascii_aligned(&mut tiff, datetime_exif);

    // ExifIFD values
    let exp_off = push_rat_aligned(&mut tiff, 1, preset.shutter_den);
    let fnum_off = push_rat_aligned(&mut tiff, preset.fnum_x10, 10);
    let (dto_off, dto_cnt) = push_ascii_aligned(&mut tiff, datetime_exif);
    let (cd_off, cd_cnt) = push_ascii_aligned(&mut tiff, datetime_exif);
    let fl_off = push_rat_aligned(&mut tiff, preset.focal_mm, 1);
    let (lens_off, lens_cnt) = push_ascii_aligned(&mut tiff, preset.lens);

    // Canon MakerNote (tag 0x927C): 1-entry TIFF-relative IFD pointing to 32-byte ASCII OwnerName
    if tiff.len() % 2 == 1 {
        tiff.push(0);
    }
    let mn_start = tiff.len() as u32;
    let owner_abs_off = mn_start + 18;
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&ifd_entry(0x0009, 2, 32, owner_abs_off.to_le_bytes()));
    tiff.extend_from_slice(&0u32.to_le_bytes());
    let mut owner_bytes = [0u8; 32];
    let src = owner_name.as_bytes();
    let copy_len = src.len().min(31);
    owner_bytes[..copy_len].copy_from_slice(&src[..copy_len]);
    tiff.extend_from_slice(&owner_bytes);
    let mn_len = (tiff.len() as u32) - mn_start;

    // ExifIFD (strictly ascending tag order)
    if tiff.len() % 2 == 1 {
        tiff.push(0);
    }
    let exif_ifd_off = tiff.len() as u32;
    let iso_bytes = preset.iso.to_le_bytes();
    let exif_entries = [
        ifd_entry(0x829A, 5, 1, exp_off.to_le_bytes()), // ExposureTime
        ifd_entry(0x829D, 5, 1, fnum_off.to_le_bytes()), // FNumber
        ifd_entry(0x8827, 3, 1, [iso_bytes[0], iso_bytes[1], 0, 0]), // ISO
        ifd_entry(0x9000, 7, 4, *b"0232"),               // ExifVersion
        ifd_entry(0x9003, 2, dto_cnt, dto_off.to_le_bytes()), // DateTimeOriginal
        ifd_entry(0x9004, 2, cd_cnt, cd_off.to_le_bytes()), // CreateDate
        ifd_entry(0x9101, 7, 4, [1, 2, 3, 0]),           // ComponentsConfiguration
        ifd_entry(0x920A, 5, 1, fl_off.to_le_bytes()),   // FocalLength
        ifd_entry(0x927C, 7, mn_len, mn_start.to_le_bytes()), // MakerNote
        ifd_entry(0xA000, 7, 4, *b"0100"),               // FlashpixVersion
        ifd_entry(0xA001, 3, 1, [1, 0, 0, 0]),           // ColorSpace = sRGB
        ifd_entry(0xA002, 4, 1, width.to_le_bytes()),    // ExifImageWidth
        ifd_entry(0xA003, 4, 1, height.to_le_bytes()),   // ExifImageHeight
        ifd_entry(0xA434, 2, lens_cnt, lens_off.to_le_bytes()), // LensModel
    ];
    tiff.extend_from_slice(&(exif_entries.len() as u16).to_le_bytes());
    for e in &exif_entries {
        tiff.extend_from_slice(e);
    }
    tiff.extend_from_slice(&0u32.to_le_bytes());

    // Optional IFD1 (320×213 embedded JPEG thumbnail)
    let ifd1_off = if let Some(thumb) = ifd1_thumb_jpeg {
        if tiff.len() % 2 == 1 {
            tiff.push(0);
        }
        let thumb_xres_off = push_rat_aligned(&mut tiff, 72, 1);
        let thumb_yres_off = push_rat_aligned(&mut tiff, 72, 1);
        let ifd1_start = tiff.len() as u32;
        const IFD1_COUNT: usize = 6;
        let thumb_off = ifd1_start + (2 + IFD1_COUNT * 12 + 4) as u32;
        let ifd1_entries = [
            ifd_entry(0x0103, 3, 1, [6, 0, 0, 0]), // Compression = JPEG (old-style)
            ifd_entry(0x011A, 5, 1, thumb_xres_off.to_le_bytes()), // XResolution
            ifd_entry(0x011B, 5, 1, thumb_yres_off.to_le_bytes()), // YResolution
            ifd_entry(0x0128, 3, 1, [2, 0, 0, 0]), // ResolutionUnit = inches
            ifd_entry(0x0201, 4, 1, thumb_off.to_le_bytes()), // ThumbnailOffset
            ifd_entry(0x0202, 4, 1, (thumb.len() as u32).to_le_bytes()), // ThumbnailLength
        ];
        tiff.extend_from_slice(&(ifd1_entries.len() as u16).to_le_bytes());
        for e in &ifd1_entries {
            tiff.extend_from_slice(e);
        }
        tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
        debug_assert_eq!(tiff.len(), thumb_off as usize);
        tiff.extend_from_slice(thumb);
        ifd1_start
    } else {
        0u32
    };

    // Populate IFD0 at offset 8 (strictly ascending tag order)
    let ifd0_entries = [
        ifd_entry(0x010F, 2, make_cnt, make_off.to_le_bytes()), // Make
        ifd_entry(0x0110, 2, model_cnt, model_off.to_le_bytes()), // Model
        ifd_entry(0x0112, 3, 1, [1, 0, 0, 0]),                  // Orientation = Normal
        ifd_entry(0x011A, 5, 1, xres_off.to_le_bytes()),        // XResolution
        ifd_entry(0x011B, 5, 1, yres_off.to_le_bytes()),        // YResolution
        ifd_entry(0x0128, 3, 1, [2, 0, 0, 0]),                  // ResolutionUnit = inches
        ifd_entry(0x0131, 2, sw_cnt, sw_off.to_le_bytes()),     // Software
        ifd_entry(0x0132, 2, mod_cnt, mod_off.to_le_bytes()),   // ModifyDate
        ifd_entry(0x0213, 3, 1, [1, 0, 0, 0]),                  // YCbCrPositioning = Centered
        ifd_entry(0x8769, 4, 1, exif_ifd_off.to_le_bytes()),    // ExifOffset
    ];
    let mut p = 8usize;
    tiff[p..p + 2].copy_from_slice(&(ifd0_entries.len() as u16).to_le_bytes());
    p += 2;
    for e in &ifd0_entries {
        tiff[p..p + 12].copy_from_slice(e);
        p += 12;
    }
    tiff[p..p + 4].copy_from_slice(&ifd1_off.to_le_bytes());
    tiff
}

/// Assemble a complete valid JPEG with EXIF APP1 + optional padded XMP APP1 + optional IPTC APP13.
///
/// Strips any redundant JFIF APP0 when EXIF is present (or keeps cleanly after EXIF) so
/// ExifTool `-validate` reports 0 errors / 0 warnings.
pub fn assemble_jpeg_with_metadata(
    raw_jpeg: &[u8],
    exif_tiff: &[u8],
    xmp_packet: Option<&[u8]>,
    iptc_app13: Option<&[u8]>,
) -> Result<Vec<u8>> {
    if raw_jpeg.len() < 4 || raw_jpeg[0] != 0xFF || raw_jpeg[1] != 0xD8 {
        bail!("Invalid source JPEG missing SOI");
    }

    // Skip JFIF APP0 from image::JpegEncoder if present, since EXIF APP1 immediately after SOI
    // is the canonical Exif 2.32 layout and avoids JFIF/EXIF conflict warnings in ExifTool -validate.
    let mut body_start = 2usize;
    if raw_jpeg.len() >= 6 && raw_jpeg[2] == 0xFF && raw_jpeg[3] == 0xE0 {
        let app0_len = u16::from_be_bytes([raw_jpeg[4], raw_jpeg[5]]) as usize;
        if 4 + app0_len <= raw_jpeg.len() {
            body_start = 4 + app0_len;
        }
    }

    let exif_payload_len = 6 + exif_tiff.len();
    if exif_payload_len + 2 > u16::MAX as usize {
        bail!("EXIF APP1 exceeds 64KB JPEG limit ({exif_payload_len} bytes)");
    }

    let mut out = Vec::with_capacity(
        raw_jpeg.len()
            + 12
            + exif_tiff.len()
            + xmp_packet.map_or(0, |x| x.len() + 40)
            + iptc_app13.map_or(0, |i| i.len() + 8),
    );
    // SOI
    out.extend_from_slice(&[0xFF, 0xD8]);

    // APP1: EXIF
    let exif_seg_len = (exif_payload_len + 2) as u16;
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&exif_seg_len.to_be_bytes());
    out.extend_from_slice(b"Exif\0\0");
    out.extend_from_slice(exif_tiff);

    // APP1: XMP (optional padded packet for InPlaceXmpIfFits tests)
    if let Some(xmp) = xmp_packet {
        let xmp_seg_len = (JPEG_XMP_PREFIX.len() + xmp.len() + 2) as u16;
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&xmp_seg_len.to_be_bytes());
        out.extend_from_slice(JPEG_XMP_PREFIX);
        out.extend_from_slice(xmp);
    }

    // APP13: IPTC-IIM inside Photoshop 3.0 8BIM block
    if let Some(app13) = iptc_app13 {
        debug_assert!(app13.starts_with(PHOTOSHOP_APP13_PREFIX));
        let iptc_seg_len = (app13.len() + 2) as u16;
        out.extend_from_slice(&[0xFF, 0xED]);
        out.extend_from_slice(&iptc_seg_len.to_be_bytes());
        out.extend_from_slice(app13);
    }

    // Remaining JPEG tables (DQT/SOF/DHT/SOS..EOI)
    out.extend_from_slice(&raw_jpeg[body_start..]);
    Ok(out)
}

/// Write a realistic multi-IFD DNG/TIFF-RAW file that:
/// - Passes `ExifTool 13.72 -validate` with 0 errors
/// - Stores valid EXIF (Make/Model/Lens/DateTimeOriginal/ISO/Shutter/Aperture) in IFD0+ExifIFD
///   within the first 4 KB (header-only scan in `grs-core`)
/// - Stores a fast 640×426 JPEG preview in IFD0 (Grid fast-path) AND a full 4K (3840×2560)
///   JPEG preview in SubIFD1 (`grs-thumb` Stage 2 zero-demosaic extraction)
/// - Stores a full uncompressed 16-bit Bayer CFA raw sensor strip in SubIFD0 (`raw_w × raw_h × 2` bytes)
///   at the end of the file so `heavy_raws/` are genuinely ~26–28 MB each!
#[allow(clippy::too_many_arguments)]
fn write_valid_multi_ifd_dng(
    path: &Path,
    preset: &CameraPreset,
    datetime_exif: &str,
    small_w: u32,
    small_h: u32,
    small_jpeg: &[u8],
    large_w: u32,
    large_h: u32,
    large_jpeg: &[u8],
    raw_w: u32,
    raw_h: u32,
    raw_pattern_block: &[u8],
) -> Result<u64> {
    let raw_bytes: u32 = raw_w
        .checked_mul(raw_h)
        .and_then(|v| v.checked_mul(2))
        .context("RAW sensor strip overflow")?;

    let mut hdr = Vec::with_capacity(4096);
    // TIFF Little-Endian Header
    hdr.extend_from_slice(b"II");
    hdr.extend_from_slice(&0x002Au16.to_le_bytes());
    hdr.extend_from_slice(&8u32.to_le_bytes());

    // Reserve IFD0: 23 entries -> 2 + 23*12 + 4 = 282 bytes (offset 8..290)
    const IFD0_COUNT: usize = 23;
    hdr.resize(8 + 2 + IFD0_COUNT * 12 + 4, 0);

    // Out-of-line values for IFD0 & SubIFDs
    let push_shorts3 = |b: &mut Vec<u8>| -> u32 {
        if b.len() % 2 == 1 {
            b.push(0);
        }
        let off = b.len() as u32;
        b.extend_from_slice(&8u16.to_le_bytes());
        b.extend_from_slice(&8u16.to_le_bytes());
        b.extend_from_slice(&8u16.to_le_bytes());
        off
    };

    let bps3_ifd0_off = push_shorts3(&mut hdr);
    let bps3_sub1_off = push_shorts3(&mut hdr);
    let (make_off, make_cnt) = push_ascii_aligned(&mut hdr, preset.make);
    let (model_off, model_cnt) = push_ascii_aligned(&mut hdr, preset.model);
    let xres_off = push_rat_aligned(&mut hdr, 72, 1);
    let yres_off = push_rat_aligned(&mut hdr, 72, 1);
    let (sw_off, sw_cnt) = push_ascii_aligned(&mut hdr, "GeoRustSetter BenchGen 1.0");
    let (mod_off, mod_cnt) = push_ascii_aligned(&mut hdr, datetime_exif);
    let (uniq_off, uniq_cnt) = push_ascii_aligned(&mut hdr, preset.model);

    // ExifIFD values
    let exp_off = push_rat_aligned(&mut hdr, 1, preset.shutter_den);
    let fnum_off = push_rat_aligned(&mut hdr, preset.fnum_x10, 10);
    let (dto_off, dto_cnt) = push_ascii_aligned(&mut hdr, datetime_exif);
    let (cd_off, cd_cnt) = push_ascii_aligned(&mut hdr, datetime_exif);
    let fl_off = push_rat_aligned(&mut hdr, preset.focal_mm, 1);
    let (lens_off, lens_cnt) = push_ascii_aligned(&mut hdr, preset.lens);

    // Reserve SubIFDs pointer array (2 * u32 = 8 bytes)
    if hdr.len() % 2 == 1 {
        hdr.push(0);
    }
    let subifds_arr_off = hdr.len() as u32;
    hdr.extend_from_slice(&[0u8; 8]);

    // Write ExifIFD (9 entries, strictly ascending)
    if hdr.len() % 2 == 1 {
        hdr.push(0);
    }
    let exif_ifd_off = hdr.len() as u32;
    let iso_bytes = preset.iso.to_le_bytes();
    let exif_entries = [
        ifd_entry(0x829A, 5, 1, exp_off.to_le_bytes()), // ExposureTime
        ifd_entry(0x829D, 5, 1, fnum_off.to_le_bytes()), // FNumber
        ifd_entry(0x8827, 3, 1, [iso_bytes[0], iso_bytes[1], 0, 0]), // ISO
        ifd_entry(0x9000, 7, 4, *b"0232"),               // ExifVersion
        ifd_entry(0x9003, 2, dto_cnt, dto_off.to_le_bytes()), // DateTimeOriginal
        ifd_entry(0x9004, 2, cd_cnt, cd_off.to_le_bytes()), // CreateDate
        ifd_entry(0x920A, 5, 1, fl_off.to_le_bytes()),   // FocalLength
        ifd_entry(0xA434, 2, lens_cnt, lens_off.to_le_bytes()), // LensModel
    ];
    hdr.extend_from_slice(&(exif_entries.len() as u16).to_le_bytes());
    for e in &exif_entries {
        hdr.extend_from_slice(e);
    }
    hdr.extend_from_slice(&0u32.to_le_bytes());

    // Reserve SubIFD0 (RAW CFA: 13 entries) and SubIFD1 (4K JPEG preview: 11 entries)
    if hdr.len() % 2 == 1 {
        hdr.push(0);
    }
    let subifd0_off = hdr.len() as u32;
    const SUB0_COUNT: usize = 13;
    hdr.resize(hdr.len() + 2 + SUB0_COUNT * 12 + 4, 0);

    let subifd1_off = hdr.len() as u32;
    const SUB1_COUNT: usize = 11;
    hdr.resize(hdr.len() + 2 + SUB1_COUNT * 12 + 4, 0);

    // Align data blobs to 4-byte boundaries
    while hdr.len() % 4 != 0 {
        hdr.push(0);
    }
    let small_off = hdr.len() as u32;
    let large_pad = (4 - (small_jpeg.len() % 4)) % 4;
    let large_off = small_off + (small_jpeg.len() + large_pad) as u32;
    let raw_pad = (4 - (large_jpeg.len() % 4)) % 4;
    let raw_off = large_off + (large_jpeg.len() + raw_pad) as u32;

    // Backpatch SubIFDs pointer array
    hdr[subifds_arr_off as usize..subifds_arr_off as usize + 4]
        .copy_from_slice(&subifd0_off.to_le_bytes());
    hdr[subifds_arr_off as usize + 4..subifds_arr_off as usize + 8]
        .copy_from_slice(&subifd1_off.to_le_bytes());

    // Populate IFD0 (strictly ascending tag order, DNG 1.4 compliant)
    let ifd0_entries = [
        ifd_entry(0x00FE, 4, 1, 1u32.to_le_bytes()), // NewSubfileType = Reduced-res preview
        ifd_entry(0x0100, 4, 1, small_w.to_le_bytes()), // ImageWidth
        ifd_entry(0x0101, 4, 1, small_h.to_le_bytes()), // ImageLength
        ifd_entry(0x0102, 3, 3, bps3_ifd0_off.to_le_bytes()), // BitsPerSample = [8, 8, 8]
        ifd_entry(0x0103, 3, 1, [7, 0, 0, 0]),       // Compression = JPEG
        ifd_entry(0x0106, 3, 1, [6, 0, 0, 0]),       // PhotometricInterpretation = YCbCr
        ifd_entry(0x010F, 2, make_cnt, make_off.to_le_bytes()), // Make
        ifd_entry(0x0110, 2, model_cnt, model_off.to_le_bytes()), // Model
        ifd_entry(0x0111, 4, 1, small_off.to_le_bytes()), // StripOffsets
        ifd_entry(0x0112, 3, 1, [1, 0, 0, 0]),       // Orientation = 1
        ifd_entry(0x0115, 3, 1, [3, 0, 0, 0]),       // SamplesPerPixel = 3
        ifd_entry(0x0116, 4, 1, small_h.to_le_bytes()), // RowsPerStrip
        ifd_entry(0x0117, 4, 1, (small_jpeg.len() as u32).to_le_bytes()), // StripByteCounts
        ifd_entry(0x011A, 5, 1, xres_off.to_le_bytes()), // XResolution
        ifd_entry(0x011B, 5, 1, yres_off.to_le_bytes()), // YResolution
        ifd_entry(0x011C, 3, 1, [1, 0, 0, 0]),       // PlanarConfiguration = Chunky
        ifd_entry(0x0128, 3, 1, [2, 0, 0, 0]),       // ResolutionUnit = inches
        ifd_entry(0x0131, 2, sw_cnt, sw_off.to_le_bytes()), // Software
        ifd_entry(0x0132, 2, mod_cnt, mod_off.to_le_bytes()), // ModifyDate
        ifd_entry(0x014A, 4, 2, subifds_arr_off.to_le_bytes()), // SubIFDs
        ifd_entry(0x8769, 4, 1, exif_ifd_off.to_le_bytes()), // ExifOffset
        ifd_entry(0xC612, 1, 4, [1, 4, 0, 0]),       // DNGVersion 1.4.0.0
        ifd_entry(0xC614, 2, uniq_cnt, uniq_off.to_le_bytes()), // UniqueCameraModel
    ];
    let mut p = 8usize;
    hdr[p..p + 2].copy_from_slice(&(ifd0_entries.len() as u16).to_le_bytes());
    p += 2;
    for e in &ifd0_entries {
        hdr[p..p + 12].copy_from_slice(e);
        p += 12;
    }
    hdr[p..p + 4].copy_from_slice(&0u32.to_le_bytes());

    // Populate SubIFD0 (Uncompressed 16-bit Bayer CFA raw sensor image)
    let sub0_entries = [
        ifd_entry(0x00FE, 4, 1, 0u32.to_le_bytes()), // NewSubfileType = Full-res RAW
        ifd_entry(0x0100, 4, 1, raw_w.to_le_bytes()), // ImageWidth
        ifd_entry(0x0101, 4, 1, raw_h.to_le_bytes()), // ImageLength
        ifd_entry(0x0102, 3, 1, [16, 0, 0, 0]),      // BitsPerSample = 16
        ifd_entry(0x0103, 3, 1, [1, 0, 0, 0]),       // Compression = Uncompressed
        ifd_entry(0x0106, 3, 1, 32803u32.to_le_bytes()), // PhotometricInterpretation = CFA
        ifd_entry(0x0111, 4, 1, raw_off.to_le_bytes()), // StripOffsets
        ifd_entry(0x0115, 3, 1, [1, 0, 0, 0]),       // SamplesPerPixel = 1
        ifd_entry(0x0116, 4, 1, raw_h.to_le_bytes()), // RowsPerStrip
        ifd_entry(0x0117, 4, 1, raw_bytes.to_le_bytes()), // StripByteCounts
        ifd_entry(0x011C, 3, 1, [1, 0, 0, 0]),       // PlanarConfiguration = 1
        ifd_entry(0x828D, 3, 2, [2, 0, 2, 0]),       // CFARepeatPatternDim = [2, 2]
        ifd_entry(0x828E, 1, 4, [0, 1, 1, 2]),       // CFAPattern = RGGB
    ];
    let mut p0 = subifd0_off as usize;
    hdr[p0..p0 + 2].copy_from_slice(&(sub0_entries.len() as u16).to_le_bytes());
    p0 += 2;
    for e in &sub0_entries {
        hdr[p0..p0 + 12].copy_from_slice(e);
        p0 += 12;
    }
    hdr[p0..p0 + 4].copy_from_slice(&0u32.to_le_bytes());

    // Populate SubIFD1 (Embedded 4K JPEG preview)
    let sub1_entries = [
        ifd_entry(0x00FE, 4, 1, 1u32.to_le_bytes()), // NewSubfileType = Reduced-res preview
        ifd_entry(0x0100, 4, 1, large_w.to_le_bytes()), // ImageWidth
        ifd_entry(0x0101, 4, 1, large_h.to_le_bytes()), // ImageLength
        ifd_entry(0x0102, 3, 3, bps3_sub1_off.to_le_bytes()), // BitsPerSample = [8, 8, 8]
        ifd_entry(0x0103, 3, 1, [7, 0, 0, 0]),       // Compression = JPEG
        ifd_entry(0x0106, 3, 1, [6, 0, 0, 0]),       // PhotometricInterpretation = YCbCr
        ifd_entry(0x0111, 4, 1, large_off.to_le_bytes()), // StripOffsets
        ifd_entry(0x0115, 3, 1, [3, 0, 0, 0]),       // SamplesPerPixel = 3
        ifd_entry(0x0116, 4, 1, large_h.to_le_bytes()), // RowsPerStrip
        ifd_entry(0x0117, 4, 1, (large_jpeg.len() as u32).to_le_bytes()), // StripByteCounts
        ifd_entry(0x011C, 3, 1, [1, 0, 0, 0]),       // PlanarConfiguration = 1
    ];
    let mut p1 = subifd1_off as usize;
    hdr[p1..p1 + 2].copy_from_slice(&(sub1_entries.len() as u16).to_le_bytes());
    p1 += 2;
    for e in &sub1_entries {
        hdr[p1..p1 + 12].copy_from_slice(e);
        p1 += 12;
    }
    hdr[p1..p1 + 4].copy_from_slice(&0u32.to_le_bytes());

    // Stream write to disk without allocating a 26 MB contiguous buffer in RAM
    let file = File::create(path).with_context(|| format!("create DNG {}", path.display()))?;
    let mut w = BufWriter::with_capacity(256 * 1024, file);
    w.write_all(&hdr)?;
    w.write_all(small_jpeg)?;
    if large_pad > 0 {
        w.write_all(&[0u8; 4][..large_pad])?;
    }
    w.write_all(large_jpeg)?;
    if raw_pad > 0 {
        w.write_all(&[0u8; 4][..raw_pad])?;
    }

    let mut remaining = raw_bytes as usize;
    while remaining > 0 {
        let n = remaining.min(raw_pattern_block.len());
        w.write_all(&raw_pattern_block[..n])?;
        remaining -= n;
    }
    w.flush()?;

    Ok(raw_off as u64 + raw_bytes as u64)
}

fn format_exif_datetime(epoch_secs: i64) -> String {
    let dt = Utc
        .timestamp_opt(epoch_secs, 0)
        .single()
        .unwrap_or_else(|| Utc.timestamp_opt(1_752_562_800, 0).unwrap());
    dt.format("%Y:%m:%d %H:%M:%S").to_string()
}

fn format_iso_utc(epoch_secs: i64) -> String {
    let dt = Utc
        .timestamp_opt(epoch_secs, 0)
        .single()
        .unwrap_or_else(|| Utc.timestamp_opt(1_752_562_800, 0).unwrap());
    dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn track_point_at(spec: &RegionTrackSpec, idx: usize) -> (f64, f64, f64, i64) {
    let t = idx as f64;
    // Smooth winding mountain/coastal path at ~1.5 m/s walking/cycling speed (1 Hz)
    let lat = spec.start_lat + t * 0.000_014 + (t * 0.0045).sin() * 0.0032;
    let lon = spec.start_lon + t * 0.000_019 + (t * 0.0031).cos() * 0.0041;
    let ele = spec.base_ele + (t * 0.0025).sin() * 145.0 + (t * 0.017).cos() * 18.0;
    let ts = spec.start_epoch_secs + idx as i64;
    (lat, lon, ele, ts)
}

fn generate_tracks(tracks_dir: &Path, cfg: &CorpusConfig) -> Result<(DirectoryCorpusStats, usize)> {
    let started = Instant::now();
    fs::create_dir_all(tracks_dir)?;

    let mut total_bytes = 0u64;
    let mut min_bytes = u64::MAX;
    let mut max_bytes = 0u64;
    let mut total_points = 0usize;

    let count = cfg.track_files.min(TRACK_SPECS.len());
    for spec in &TRACK_SPECS[..count] {
        let path = tracks_dir.join(spec.file_name);
        let file = File::create(&path)?;
        let mut w = BufWriter::with_capacity(256 * 1024, file);
        writeln!(w, r#"<?xml version="1.0" encoding="UTF-8"?>"#)?;
        writeln!(
            w,
            r#"<gpx version="1.1" creator="GeoRustSetter BenchGen 1.0" xmlns="http://www.topografix.com/GPX/1/1">"#
        )?;
        writeln!(w, "  <trk><name>{}</name><trkseg>", spec.track_name)?;

        for i in 0..cfg.points_per_track {
            let (lat, lon, ele, ts) = track_point_at(spec, i);
            let dt = Utc.timestamp_opt(ts, 0).single().unwrap();
            writeln!(
                w,
                r#"    <trkpt lat="{lat:.6}" lon="{lon:.6}"><ele>{ele:.1}</ele><time>{}</time></trkpt>"#,
                dt.format("%Y-%m-%dT%H:%M:%SZ")
            )?;
        }

        writeln!(w, "  </trkseg></trk>")?;
        writeln!(w, "</gpx>")?;
        w.flush()?;

        let sz = fs::metadata(&path)?.len();
        total_bytes += sz;
        min_bytes = min_bytes.min(sz);
        max_bytes = max_bytes.max(sz);
        total_points += cfg.points_per_track;
    }

    let avg_bytes = if count > 0 {
        total_bytes / count as u64
    } else {
        0
    };
    Ok((
        DirectoryCorpusStats {
            name: "tracks".into(),
            file_count: count,
            total_bytes,
            min_bytes: if count > 0 { min_bytes } else { 0 },
            max_bytes,
            avg_bytes,
            elapsed_ms: started.elapsed().as_millis() as u64,
        },
        total_points,
    ))
}

fn summarize_sizes(name: &str, sizes: &[u64], elapsed_ms: u64) -> DirectoryCorpusStats {
    let total_bytes: u64 = sizes.iter().sum();
    let min_bytes = sizes.iter().copied().min().unwrap_or(0);
    let max_bytes = sizes.iter().copied().max().unwrap_or(0);
    let avg_bytes = if sizes.is_empty() {
        0
    } else {
        total_bytes / sizes.len() as u64
    };
    DirectoryCorpusStats {
        name: name.into(),
        file_count: sizes.len(),
        total_bytes,
        min_bytes,
        max_bytes,
        avg_bytes,
        elapsed_ms,
    }
}

/// Validate a sample file using external `ExifTool 13.72 -validate`.
pub fn validate_file_with_exiftool(path: &Path) -> Result<ExifToolValidationSample> {
    let exe = discover_exiftool().context("ExifTool 13.x executable not found for validation")?;
    let mut child = Command::new(&exe)
        .args(["-charset", "filename=utf8", "-@", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn {}", exe.display()))?;

    {
        let stdin = child.stdin.as_mut().context("exiftool stdin")?;
        let payload = format!(
            "-j\n-G1\n-n\n-validate\n-warning\n-error\n{}\n",
            path.display()
        );
        stdin.write_all(payload.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!(
            "ExifTool -validate exited {:?}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).context("parse ExifTool -validate JSON")?;
    let obj = &json[0];
    let validate_str = obj
        .get("ExifTool:Validate")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();

    let parts: Vec<usize> = validate_str
        .split_whitespace()
        .filter_map(|p| p.parse::<usize>().ok())
        .collect();
    let (errors, warnings, minor_warnings) = if parts.len() >= 3 {
        (parts[0], parts[1], parts[2])
    } else {
        (1, 0, 0)
    };

    let mut raw_warnings = Vec::new();
    if let Some(map) = obj.as_object() {
        for (k, v) in map {
            if k.contains("Warning") || k.contains("Error") {
                raw_warnings.push(format!("{k}: {v}"));
            }
        }
    }

    Ok(ExifToolValidationSample {
        path: path.display().to_string(),
        validate: validate_str,
        errors,
        warnings,
        minor_warnings,
        raw_warnings,
    })
}

/// Generate the complete deterministic heavy photo benchmark corpus under `out_dir`.
pub fn generate_corpus(out_dir: &Path, cfg: CorpusConfig) -> Result<CorpusReport> {
    let total_started = Instant::now();
    fs::create_dir_all(out_dir)?;

    let heavy_jpegs_dir = out_dir.join("heavy_jpegs");
    let ultra_jpegs_dir = out_dir.join("ultra_jpegs");
    let heavy_raws_dir = out_dir.join("heavy_raws");
    let heavy_pngs_dir = out_dir.join("heavy_pngs");
    let heavy_mp4s_dir = out_dir.join("heavy_mp4s");
    let flat_tree_dir = out_dir.join("flat_tree");
    let tracks_dir = out_dir.join("tracks");

    for d in [
        &heavy_jpegs_dir,
        &ultra_jpegs_dir,
        &heavy_raws_dir,
        &heavy_pngs_dir,
        &heavy_mp4s_dir,
        &flat_tree_dir,
        &tracks_dir,
    ] {
        if d.exists() {
            fs::remove_dir_all(d)?;
        }
        fs::create_dir_all(d)?;
    }

    let mut directories = Vec::new();

    // ------------------------------------------------------------------------
    // 1. tracks/ (5 GPX 1.1 files totaling 50,000 realistic 1 Hz trackpoints)
    // ------------------------------------------------------------------------
    eprintln!(
        "[corpus] Generating {} GPX tracks ({} pts total)...",
        cfg.track_files,
        cfg.track_files * cfg.points_per_track
    );
    let (track_stats, total_track_points) = generate_tracks(&tracks_dir, &cfg)?;
    directories.push(track_stats);

    // ------------------------------------------------------------------------
    // 2. heavy_jpegs/ (100 × 24 MP [6000×4000], ~4–8 MB each, Canon MakerNotes + IFD1 320×213 + IPTC + XMP)
    // ------------------------------------------------------------------------
    eprintln!(
        "[corpus] Generating {} × 24 MP [6000×4000] heavy JPEGs (12-thread parallel)...",
        cfg.heavy_jpeg_count
    );
    let t_heavy = Instant::now();
    let heavy_done = AtomicU64::new(0);
    let heavy_sizes: Vec<u64> = (0..cfg.heavy_jpeg_count)
        .into_par_iter()
        .map(|i| -> Result<u64> {
            let preset = &CAMERA_PRESETS[i % CAMERA_PRESETS.len()];
            let spec = &TRACK_SPECS[i % TRACK_SPECS.len()];
            let seed = 0x1000_0000_u64 + i as u64;
            let rgb = synthesize_realistic_rgb(6000, 4000, seed, 0x1F);
            // Quality 88 + ±16 PRNG micro-texture yields realistic ~4.5–6.5 MB 24 MP JPEGs
            let full_jpeg = encode_rgb_jpeg(&rgb, 6000, 4000, 88)?;
            let thumb_rgb = fast_downsample_rgb(&rgb, 6000, 4000, 320, 213);
            let thumb_jpeg = encode_rgb_jpeg(&thumb_rgb, 320, 213, 76)?;
            drop(rgb);

            let epoch = spec.start_epoch_secs + (i as i64) * 35;
            let dt_exif = format_exif_datetime(epoch);
            let owner = format!("GeoRustSetter Bench {:03}", i + 1);
            let tiff =
                build_valid_canon_exif_tiff(preset, &owner, &dt_exif, 6000, 4000, Some(&thumb_jpeg));

            let iptc = IptcData {
                title: Some(format!("Heavy Scene {:03}", i + 1)),
                caption: Some(format!("24 MP benchmark capture — {}", spec.track_name)),
                keywords: vec!["landscape".into(), "benchmark".into(), spec.country.into()],
                sublocation: None,
                city: Some(spec.city.into()),
                state: None,
                country_code: Some(spec.country_code.into()),
                country: Some(spec.country.into()),
                is_utf8: true,
            };
            let app13 = build_app13_payload(&iptc, None, true);

            let xmp_data = XmpData {
                date_created: Some(format_iso_utc(epoch)),
                location: LocationInfo {
                    city: iptc.city.clone(),
                    country: iptc.country.clone(),
                    country_code: iptc.country_code.clone(),
                    ..Default::default()
                },
                editorial: EditorialInfo {
                    title: iptc.title.clone(),
                    caption: iptc.caption.clone(),
                    keywords: iptc.keywords.clone(),
                    rating: Some(((i % 5) + 1) as i8),
                    foreign_keys: vec![],
                },
                ..Default::default()
            };
            let xmp_bytes = serialize_xmp(&xmp_data, DEFAULT_EMBEDDED_XMP_PADDING)?;

            let final_jpeg =
                assemble_jpeg_with_metadata(&full_jpeg, &tiff, Some(&xmp_bytes), Some(&app13))?;
            let path = heavy_jpegs_dir.join(format!("IMG_24MP_{:04}.jpg", i + 1));
            fs::write(&path, &final_jpeg)?;

            let done = heavy_done.fetch_add(1, Ordering::Relaxed) + 1;
            if done % 25 == 0 || done as usize == cfg.heavy_jpeg_count {
                eprintln!("[corpus]   heavy_jpegs: {done}/{}", cfg.heavy_jpeg_count);
            }
            Ok(final_jpeg.len() as u64)
        })
        .collect::<Result<Vec<_>>>()?;
    directories.push(summarize_sizes(
        "heavy_jpegs",
        &heavy_sizes,
        t_heavy.elapsed().as_millis() as u64,
    ));

    // ------------------------------------------------------------------------
    // 3. ultra_jpegs/ (20 × 50 MP [8688×5792], ~10–18 MB each, EXIF + MakerNotes, NO IFD1!)
    // ------------------------------------------------------------------------
    eprintln!(
        "[corpus] Generating {} × 50 MP [8688×5792] ultra JPEGs (NO IFD1)...",
        cfg.ultra_jpeg_count
    );
    let t_ultra = Instant::now();
    let ultra_sizes: Vec<u64> = (0..cfg.ultra_jpeg_count)
        .into_par_iter()
        .map(|i| -> Result<u64> {
            let preset = &CAMERA_PRESETS[i % CAMERA_PRESETS.len()];
            let spec = &TRACK_SPECS[i % TRACK_SPECS.len()];
            let seed = 0x2000_0000_u64 + i as u64;
            let rgb = synthesize_realistic_rgb(8688, 5792, seed, 0x1F);
            // Quality 89 + ±16 micro-texture yields ~11–16 MB 50 MP JPEGs
            let full_jpeg = encode_rgb_jpeg(&rgb, 8688, 5792, 89)?;
            drop(rgb);

            let epoch = spec.start_epoch_secs + 4000 + (i as i64) * 60;
            let dt_exif = format_exif_datetime(epoch);
            let owner = format!("Ultra 50MP Owner {:02}", i + 1);
            // Explicitly NO IFD1 thumbnail to test full-frame SIMD decode speed!
            let tiff = build_valid_canon_exif_tiff(preset, &owner, &dt_exif, 8688, 5792, None);

            let final_jpeg = assemble_jpeg_with_metadata(&full_jpeg, &tiff, None, None)?;
            let path = ultra_jpegs_dir.join(format!("IMG_50MP_{:04}.jpg", i + 1));
            fs::write(&path, &final_jpeg)?;
            Ok(final_jpeg.len() as u64)
        })
        .collect::<Result<Vec<_>>>()?;
    directories.push(summarize_sizes(
        "ultra_jpegs",
        &ultra_sizes,
        t_ultra.elapsed().as_millis() as u64,
    ));

    // ------------------------------------------------------------------------
    // 4. heavy_raws/ (100 × ~26.5–28 MB multi-IFD DNGs with EXIF + 640px & 4K JPEG previews + 24 MiB raw strip)
    // ------------------------------------------------------------------------
    eprintln!(
        "[corpus] Generating {} × ~27 MB multi-IFD DNG/RAW files (~2.7 GB)...",
        cfg.heavy_raw_count
    );
    let t_raw = Instant::now();
    // Shared 1 MiB high-entropy 16-bit Bayer CFA sensor noise block (streamed 24× per DNG)
    let mut raw_block = vec![0u8; 1024 * 1024];
    let mut raw_rng = Rng64::new(0xDEAD_BEEF_CAFE_BABE);
    for chunk in raw_block.as_chunks_mut::<8>().0 {
        chunk.copy_from_slice(&raw_rng.next_u64().to_le_bytes());
    }

    let raw_done = AtomicU64::new(0);
    let raw_sizes: Vec<u64> = (0..cfg.heavy_raw_count)
        .into_par_iter()
        .map(|i| -> Result<u64> {
            let preset = &CAMERA_PRESETS[i % CAMERA_PRESETS.len()];
            let spec = &TRACK_SPECS[i % TRACK_SPECS.len()];
            let seed = 0x3000_0000_u64 + i as u64;

            // Embedded 4K JPEG preview (3840×2560, ~1.4–2.2 MB) + small IFD0 preview (640×426)
            let rgb_4k = synthesize_realistic_rgb(3840, 2560, seed, 0x1F);
            let large_jpeg = encode_rgb_jpeg(&rgb_4k, 3840, 2560, 86)?;
            let rgb_small = fast_downsample_rgb(&rgb_4k, 3840, 2560, 640, 426);
            let small_jpeg = encode_rgb_jpeg(&rgb_small, 640, 426, 80)?;
            drop(rgb_4k);

            let epoch = spec.start_epoch_secs + 1200 + (i as i64) * 45;
            let dt_exif = format_exif_datetime(epoch);
            let path = heavy_raws_dir.join(format!("RAW_DNG_{:04}.dng", i + 1));

            // 4096 × 3072 × 2 bytes = 25,165,824 bytes (24.0 MiB) raw sensor strip + ~1.8 MB previews = ~27 MB!
            let sz = write_valid_multi_ifd_dng(
                &path,
                preset,
                &dt_exif,
                640,
                426,
                &small_jpeg,
                3840,
                2560,
                &large_jpeg,
                4096,
                3072,
                &raw_block,
            )?;

            let done = raw_done.fetch_add(1, Ordering::Relaxed) + 1;
            if done % 25 == 0 || done as usize == cfg.heavy_raw_count {
                eprintln!("[corpus]   heavy_raws: {done}/{}", cfg.heavy_raw_count);
            }
            Ok(sz)
        })
        .collect::<Result<Vec<_>>>()?;
    directories.push(summarize_sizes(
        "heavy_raws",
        &raw_sizes,
        t_raw.elapsed().as_millis() as u64,
    ));

    // ------------------------------------------------------------------------
    // 4b. heavy_pngs/ (50 × 4K [3840×2160] realistic RGB PNGs for lossless PNG chunk write B4)
    // ------------------------------------------------------------------------
    eprintln!(
        "[corpus] Generating {} × 4K [3840×2160] heavy PNGs (12-thread parallel)...",
        cfg.heavy_png_count
    );
    let t_png = Instant::now();
    let png_sizes: Vec<u64> = (0..cfg.heavy_png_count)
        .into_par_iter()
        .map(|i| -> Result<u64> {
            let seed = 0x5000_0000_u64 + i as u64;
            // Realistic gradient + moderate texture yields ~10–14 MB 4K PNGs
            let rgb = synthesize_realistic_rgb(3840, 2160, seed, 0x0F);
            let png_bytes = encode_rgb_png_fast(&rgb, 3840, 2160)?;
            drop(rgb);
            let path = heavy_pngs_dir.join(format!("IMG_4K_{:04}.png", i + 1));
            fs::write(&path, &png_bytes)?;
            Ok(png_bytes.len() as u64)
        })
        .collect::<Result<Vec<_>>>()?;
    directories.push(summarize_sizes(
        "heavy_pngs",
        &png_sizes,
        t_png.elapsed().as_millis() as u64,
    ));

    // ------------------------------------------------------------------------
    // 4c. heavy_mp4s/ (20 × 10 MiB valid ISO BMFF MP4 clips for ISO 6709 GPS read/write B4)
    // ------------------------------------------------------------------------
    eprintln!(
        "[corpus] Generating {} × 10 MiB valid ISO BMFF MP4 clips...",
        cfg.heavy_mp4_count
    );
    let t_mp4 = Instant::now();
    let mp4_sizes: Vec<u64> = (0..cfg.heavy_mp4_count)
        .into_par_iter()
        .map(|i| -> Result<u64> {
            let spec = &TRACK_SPECS[i % TRACK_SPECS.len()];
            let epoch = spec.start_epoch_secs + 2400 + (i as i64) * 90;
            let path = heavy_mp4s_dir.join(format!("CLIP_1080P_{:04}.mp4", i + 1));
            write_valid_mp4_clip(&path, epoch, 10 * 1024 * 1024, &raw_block)
        })
        .collect::<Result<Vec<_>>>()?;
    directories.push(summarize_sizes(
        "heavy_mp4s",
        &mp4_sizes,
        t_mp4.elapsed().as_millis() as u64,
    ));

    // ------------------------------------------------------------------------
    // 5. flat_tree/ (10 nested subfolders, 1,000 mixed JPEGs + DNGs incl. Cyrillic + 200 buddy pairs across 5 subfolders)
    // ------------------------------------------------------------------------
    eprintln!(
        "[corpus] Generating flat_tree/ ({} regular JPEGs + {} RAW↔JPEG buddy pairs across 10 nested subfolders)...",
        cfg.flat_tree_regular_jpegs, cfg.flat_tree_buddy_pairs
    );
    let t_flat = Instant::now();

    // 5 regular nested subfolders (including Cyrillic folder/file names!)
    let regular_subdirs: &[(&str, &str, usize)] = &[
        ("Поездка_Алтай", "кадр", 1),
        ("Альпы_2025/День_01_Гриндельвальд", "альпы", 0),
        ("Asia/Tokyo_Shibuya/NightWalk", "shibuya", 2),
        ("Oceania/Sydney_Harbour/Coastal", "harbour", 3),
        ("Americas/Patagonia/Torres_del_Paine", "torres", 4),
    ];

    // 5 nested buddy subfolders (each holds 40 RAW+XMP + 40 matching untagged JPEGs = 200 buddy pairs!)
    let buddy_subdirs: &[(&str, &str, usize)] = &[
        ("buddy_pairs/01_alps_raw_jpeg", "ALPS_BUDDY", 0),
        ("buddy_pairs/02_Поездка_Алтай_пары", "АЛТАЙ_ПАРА", 1),
        ("buddy_pairs/03_tokyo_raw_jpeg", "TOKYO_BUDDY", 2),
        ("buddy_pairs/04_sydney_raw_jpeg", "SYDNEY_BUDDY", 3),
        ("buddy_pairs/05_patagonia_raw_jpeg", "PATAG_BUDDY", 4),
    ];

    for (rel, _, _) in regular_subdirs.iter().chain(buddy_subdirs.iter()) {
        fs::create_dir_all(flat_tree_dir.join(rel))?;
    }

    // Build small template pool of 16 realistic 1200×800 JPEGs + matching 320×213 IFD1 thumbs
    // so 1,000 flat_tree files generate in ~1–2s while every file still gets unique EXIF/IPTC/XMP!
    let flat_templates: Vec<(Vec<u8>, Vec<u8>)> = (0..16usize)
        .into_par_iter()
        .map(|k| -> Result<(Vec<u8>, Vec<u8>)> {
            let rgb = synthesize_realistic_rgb(1200, 800, 0x4000_0000_u64 + k as u64, 0x1F);
            let main_jpg = encode_rgb_jpeg(&rgb, 1200, 800, 84)?;
            let thumb_rgb = fast_downsample_rgb(&rgb, 1200, 800, 320, 213);
            let thumb_jpg = encode_rgb_jpeg(&thumb_rgb, 320, 213, 75)?;
            Ok((main_jpg, thumb_jpg))
        })
        .collect::<Result<Vec<_>>>()?;

    // 5a. 600 regular JPEGs spread evenly across the 5 regular nested subfolders (timestamps match GPX tracks!)
    let regular_sizes: Vec<u64> = (0..cfg.flat_tree_regular_jpegs)
        .into_par_iter()
        .map(|i| -> Result<u64> {
            let sub_idx = i % regular_subdirs.len();
            let (rel_dir, prefix, track_idx) = regular_subdirs[sub_idx];
            let local_num = (i / regular_subdirs.len()) + 1;
            let spec = &TRACK_SPECS[track_idx % TRACK_SPECS.len()];
            let preset = &CAMERA_PRESETS[i % CAMERA_PRESETS.len()];
            let (main_jpg, thumb_jpg) = &flat_templates[i % flat_templates.len()];

            // Place timestamp cleanly inside the 10,000-second GPX track window
            // (shifted by -12s camera clock drift so B5 sync tests drift compensation!)
            let pt_idx = ((local_num * 71) % (cfg.points_per_track.saturating_sub(200).max(1))) + 50;
            let (lat, lon, ele, track_ts) = track_point_at(spec, pt_idx);
            let camera_ts = track_ts - 12; // 12s camera clock lag!
            let dt_exif = format_exif_datetime(camera_ts);

            let owner = format!("FlatTree Photographer {:03}", (i % 10) + 1);
            let tiff =
                build_valid_canon_exif_tiff(preset, &owner, &dt_exif, 1200, 800, Some(thumb_jpg));

            // Make half already geotagged (useful for B3 filter tests) and half untagged
            let mut xmp_data = XmpData {
                date_created: Some(format_iso_utc(camera_ts)),
                editorial: EditorialInfo {
                    title: Some(format!("{prefix} {local_num:03}")),
                    caption: Some(format!("Flat-mode capture in {}", spec.city)),
                    keywords: vec![spec.city.into(), "expedition".into()],
                    rating: Some(((i % 5) + 1) as i8),
                    foreign_keys: vec![],
                },
                ..Default::default()
            };
            if i % 2 == 0 {
                xmp_data.lat = Some(lat);
                xmp_data.lon = Some(lon);
                xmp_data.altitude_m = Some(ele);
                xmp_data.location = LocationInfo {
                    sublocation: Some(spec.sublocation.into()),
                    city: Some(spec.city.into()),
                    state: Some(spec.state.into()),
                    country: Some(spec.country.into()),
                    country_code: Some(spec.country_code.into()),
                };
            }
            let xmp_bytes = serialize_xmp(&xmp_data, 512)?;

            let final_jpeg = assemble_jpeg_with_metadata(main_jpg, &tiff, Some(&xmp_bytes), None)?;
            let file_name = format!("{prefix} {local_num:03}.jpg");
            let path = flat_tree_dir.join(rel_dir).join(file_name);
            fs::write(&path, &final_jpeg)?;
            Ok(final_jpeg.len() as u64)
        })
        .collect::<Result<Vec<_>>>()?;

    // 5b. 200 buddy RAW↔JPEG pairs across 5 nested subfolders (= 400 photo files + 200 .xmp sidecars!)
    // Each RAW (.dng) has a rich .xmp sidecar with GPS+location+editorial; its paired JPEG has
    // matching stem & DateTimeOriginal (within 1s) WITHOUT GPS so B6 buddy sync populates all 200 JPEGs!
    let buddy_sizes: Vec<u64> = (0..cfg.flat_tree_buddy_pairs)
        .into_par_iter()
        .map(|i| -> Result<Vec<u64>> {
            let sub_idx = i % buddy_subdirs.len();
            let (rel_dir, prefix, track_idx) = buddy_subdirs[sub_idx];
            let local_num = (i / buddy_subdirs.len()) + 1;
            let spec = &TRACK_SPECS[track_idx % TRACK_SPECS.len()];
            let preset = &CAMERA_PRESETS[i % CAMERA_PRESETS.len()];
            let (main_jpg, thumb_jpg) = &flat_templates[(i + 5) % flat_templates.len()];

            let pt_idx = ((local_num * 137) % (cfg.points_per_track.saturating_sub(200).max(1))) + 80;
            let (lat, lon, ele, track_ts) = track_point_at(spec, pt_idx);
            let camera_ts = track_ts - 12;
            let dt_exif = format_exif_datetime(camera_ts);

            let stem = format!("{prefix}_{local_num:04}");
            let dir = flat_tree_dir.join(rel_dir);
            let dng_path = dir.join(format!("{stem}.dng"));
            let xmp_path = dir.join(format!("{stem}.xmp"));
            let jpg_path = dir.join(format!("{stem}.jpg"));

            // Compact ~1.5 MB DNG (1024×768×2 = 1.5 MiB CFA strip + embedded 1200×800 preview)
            let dng_sz = write_valid_multi_ifd_dng(
                &dng_path,
                preset,
                &dt_exif,
                320,
                213,
                thumb_jpg,
                1200,
                800,
                main_jpg,
                1024,
                768,
                &raw_block,
            )?;

            // Sidecar .xmp on the RAW with full GPS + location + editorial + GeoSetter ForeignKey!
            let sidecar_xmp = XmpData {
                lat: Some(lat),
                lon: Some(lon),
                altitude_m: Some(ele),
                heading_deg: Some(((i * 37) % 360) as f64),
                heading_ref: Some(HeadingRef::TrueNorth),
                date_created: Some(format_iso_utc(camera_ts)),
                location: LocationInfo {
                    sublocation: Some(spec.sublocation.into()),
                    city: Some(spec.city.into()),
                    state: Some(spec.state.into()),
                    country: Some(spec.country.into()),
                    country_code: Some(spec.country_code.into()),
                },
                editorial: EditorialInfo {
                    title: Some(format!("Buddy RAW {stem}")),
                    caption: Some(format!("Synced buddy pair — {}", spec.city)),
                    keywords: vec!["buddy-sync".into(), spec.country.into(), "raw-master".into()],
                    rating: Some(5),
                    foreign_keys: vec![format!("geonames:bench_{track_idx}_{local_num}")],
                },
                ..Default::default()
            };
            grs_core::write_xmp_sidecar(&xmp_path, &sidecar_xmp)?;

            // Matching untagged JPEG with identical stem & DateTimeOriginal (+1s within tolerance)
            let jpg_dt = format_exif_datetime(camera_ts + 1);
            let owner = format!("Buddy JPEG {:03}", i + 1);
            let tiff =
                build_valid_canon_exif_tiff(preset, &owner, &jpg_dt, 1200, 800, Some(thumb_jpg));
            let jpg_bytes = assemble_jpeg_with_metadata(main_jpg, &tiff, None, None)?;
            fs::write(&jpg_path, &jpg_bytes)?;

            Ok(vec![dng_sz, jpg_bytes.len() as u64])
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();

    let mut all_flat_sizes = regular_sizes;
    all_flat_sizes.extend(buddy_sizes);
    directories.push(summarize_sizes(
        "flat_tree",
        &all_flat_sizes,
        t_flat.elapsed().as_millis() as u64,
    ));

    // ------------------------------------------------------------------------
    // 6. Validate representative samples via ExifTool 13.72 -validate
    // ------------------------------------------------------------------------
    let mut validation_samples = Vec::new();
    if cfg.verify_with_exiftool && discover_exiftool().is_some() {
        let mut sample_paths = Vec::new();
        if cfg.heavy_jpeg_count > 0 {
            sample_paths.push(heavy_jpegs_dir.join("IMG_24MP_0001.jpg"));
        }
        if cfg.ultra_jpeg_count > 0 {
            sample_paths.push(ultra_jpegs_dir.join("IMG_50MP_0001.jpg"));
        }
        if cfg.heavy_raw_count > 0 {
            sample_paths.push(heavy_raws_dir.join("RAW_DNG_0001.dng"));
        }
        if cfg.heavy_png_count > 0 {
            sample_paths.push(heavy_pngs_dir.join("IMG_4K_0001.png"));
        }
        if cfg.heavy_mp4_count > 0 {
            sample_paths.push(heavy_mp4s_dir.join("CLIP_1080P_0001.mp4"));
        }
        if cfg.flat_tree_regular_jpegs > 0 {
            sample_paths.push(flat_tree_dir.join("Поездка_Алтай").join("кадр 001.jpg"));
        }

        for sp in &sample_paths {
            if sp.is_file() {
                let sample = validate_file_with_exiftool(sp)?;
                eprintln!(
                    "[corpus] ExifTool -validate {}: {} (errors={}, warnings={}, minor={})",
                    sp.file_name().unwrap_or_default().to_string_lossy(),
                    sample.validate,
                    sample.errors,
                    sample.warnings,
                    sample.minor_warnings
                );
                if sample.errors > 0 {
                    bail!(
                        "Generated corpus sample {} failed ExifTool -validate with {} errors: {:?}",
                        sp.display(),
                        sample.errors,
                        sample.raw_warnings
                    );
                }
                validation_samples.push(sample);
            }
        }
    }

    let total_files: usize = directories.iter().map(|d| d.file_count).sum();
    let total_bytes: u64 = directories.iter().map(|d| d.total_bytes).sum();
    let report = CorpusReport {
        out_dir: out_dir.to_path_buf(),
        total_files,
        total_bytes,
        total_elapsed_ms: total_started.elapsed().as_millis() as u64,
        directories,
        track_files: cfg.track_files.min(TRACK_SPECS.len()),
        total_track_points,
        validation_samples,
    };

    // Persist manifest inside corpus dir for reproducibility
    let manifest_path = out_dir.join("corpus_manifest.json");
    fs::write(&manifest_path, serde_json::to_string_pretty(&report)?)?;

    // Touch Duration import to keep chrono helpers crisp
    let _ = Duration::seconds(0);

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use grs_core::read_photo_metadata;
    use grs_thumb::{ThumbEngine, ThumbOrigin, ThumbVariant};

    #[test]
    fn test_corpus_sample_jpeg_and_dng_pass_exiftool_validate_and_grs_pipelines() {
        let dir = tempfile::tempdir().unwrap();
        let report = generate_corpus(
            dir.path(),
            CorpusConfig {
                heavy_jpeg_count: 1,
                ultra_jpeg_count: 1,
                heavy_raw_count: 1,
                heavy_png_count: 1,
                heavy_mp4_count: 1,
                flat_tree_regular_jpegs: 2,
                flat_tree_buddy_pairs: 1,
                track_files: 1,
                points_per_track: 100,
                verify_with_exiftool: true,
            },
        )
        .expect("generate mini corpus");

        // All validated samples must have 0 errors
        for s in &report.validation_samples {
            assert_eq!(s.errors, 0, "ExifTool errors on {}: {:?}", s.path, s.raw_warnings);
        }

        // Check heavy 24 MP JPEG size is genuinely multi-megabyte (4..12 MB) and triggers IFD1 fast-path!
        let heavy_jpg = dir.path().join("heavy_jpegs").join("IMG_24MP_0001.jpg");
        let heavy_sz = fs::metadata(&heavy_jpg).unwrap().len();
        assert!(
            heavy_sz >= 3_000_000,
            "24 MP heavy JPEG should be multi-megabyte, got {heavy_sz} bytes"
        );
        let rec_jpg = read_photo_metadata(&heavy_jpg).unwrap();
        assert!(rec_jpg.parse_warning.is_none(), "warning: {:?}", rec_jpg.parse_warning);
        assert_eq!(rec_jpg.camera.width, Some(6000));
        assert_eq!(rec_jpg.camera.height, Some(4000));
        assert_eq!(rec_jpg.camera.make.as_deref(), Some("Canon"));

        let engine = ThumbEngine::in_memory().unwrap();
        let (_, grid_origin) = engine
            .get_or_generate_with_origin(&heavy_jpg, ThumbVariant::Grid)
            .unwrap();
        assert_eq!(grid_origin, ThumbOrigin::GeneratedIfd1);

        // Check ultra 50 MP JPEG has NO IFD1 -> triggers full SIMD decode
        let ultra_jpg = dir.path().join("ultra_jpegs").join("IMG_50MP_0001.jpg");
        let ultra_sz = fs::metadata(&ultra_jpg).unwrap().len();
        assert!(
            ultra_sz >= 8_000_000,
            "50 MP ultra JPEG should be >=8 MB, got {ultra_sz} bytes"
        );
        let (_, ultra_origin) = engine
            .get_or_generate_with_origin(&ultra_jpg, ThumbVariant::Grid)
            .unwrap();
        assert_eq!(ultra_origin, ThumbOrigin::GeneratedFullDecode);

        // Check DNG size (~26+ MB), header-only metadata scan, and Stage 2 RAW preview extraction!
        let heavy_dng = dir.path().join("heavy_raws").join("RAW_DNG_0001.dng");
        let dng_sz = fs::metadata(&heavy_dng).unwrap().len();
        assert!(
            dng_sz >= 25_000_000,
            "Heavy DNG should be >=25 MB, got {dng_sz} bytes"
        );
        let rec_dng = read_photo_metadata(&heavy_dng).unwrap();
        assert!(rec_dng.parse_warning.is_none(), "DNG warning: {:?}", rec_dng.parse_warning);
        assert_eq!(rec_dng.camera.make.as_deref(), Some("Canon"));
        assert!(rec_dng.taken_at.is_some());

        let (_, raw_grid_origin) = engine
            .get_or_generate_with_origin(&heavy_dng, ThumbVariant::Grid)
            .unwrap();
        assert_eq!(raw_grid_origin, ThumbOrigin::GeneratedRawPreview);
        let (_, raw_prev_origin) = engine
            .get_or_generate_with_origin(&heavy_dng, ThumbVariant::Preview)
            .unwrap();
        assert_eq!(raw_prev_origin, ThumbOrigin::GeneratedRawPreview);
    }
}
