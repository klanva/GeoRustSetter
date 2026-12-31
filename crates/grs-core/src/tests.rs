use std::path::{Path, PathBuf};
use std::process::Command;

use image::{ImageBuffer, Rgb};

use crate::buddy::{sync_buddy_files, BuddySyncDirection, BuddySyncOptions};
use crate::error::{classify_write_error, GrsError, WriteErrorKind};
use crate::exiftool_pool::{discover_exiftool, ExifToolPool};
use crate::jpeg_writer::{
    extract_jpeg_entropy_slice, read_jpeg_exif_app1_len, write_jpeg_metadata,
};
use crate::model::{
    sidecar_xmp_path, CameraInfo, FieldPatch, HeadingRef, JpegWriteMode, MetadataPatch,
    MetadataWriteJob, PhotoFormat, PhotoRecord, RawWriteMode, WritePolicy,
};
use crate::mp4_writer::write_mp4_metadata;
use crate::png_writer::{extract_png_idat_bytes, write_png_metadata};
use crate::scanner::{read_all_tags, read_photo_metadata, scan_directory};
use crate::writer::apply_metadata_batch;
use crate::xmp::{write_xmp_sidecar, XmpData};

/// Generate a valid encoded RGB JPEG in memory (no EXIF yet).
fn generate_sample_jpeg_bytes(width: u32, height: u32) -> Vec<u8> {
    let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(width, height, |x, y| {
        Rgb([
            ((x * 255) / width.max(1)) as u8,
            ((y * 255) / height.max(1)) as u8,
            (((x + y) * 127) / (width + height).max(1)) as u8,
        ])
    });
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85);
    enc.encode_image(&img).expect("encode sample jpeg");
    out
}

/// Build a Canon-style TIFF/EXIF APP1 block containing IFD0 + ExifIFD + a real Canon MakerNote
/// (tag `0x927C`) whose internal `OwnerName` tag (`0x0009`) uses a TIFF-header-relative offset!
///
/// If ANY byte before the MakerNote shifts by even 1 byte, ExifTool immediately reports a
/// MakerNotes offset error/warning and fails to decode `OwnerName`.
fn build_canon_exif_with_makernotes_and_ifd1(owner_name: &str, width: u32, height: u32) -> Vec<u8> {
    let mut tiff = Vec::new();
    // Little-endian TIFF header: II, 0x002A, IFD0 offset = 8
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&0x002Au16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());

    // Helper to build a 12-byte IFD entry
    let entry = |tag: u16, typ: u16, cnt: u32, val: [u8; 4]| -> [u8; 12] {
        let mut b = [0u8; 12];
        b[0..2].copy_from_slice(&tag.to_le_bytes());
        b[2..4].copy_from_slice(&typ.to_le_bytes());
        b[4..8].copy_from_slice(&cnt.to_le_bytes());
        b[8..12].copy_from_slice(&val);
        b
    };

    // Reserve space for IFD0 (9 entries + count + next_ifd = 2 + 9*12 + 4 = 114 bytes, offset 8..122)
    let ifd0_count = 9u16;
    let ifd0_size = 2 + (ifd0_count as usize) * 12 + 4;
    tiff.resize(8 + ifd0_size, 0);

    let push_ascii = |buf: &mut Vec<u8>, s: &str| -> (u32, u32) {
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
    };

    let push_rat = |buf: &mut Vec<u8>, n: u32, d: u32| -> u32 {
        if buf.len() % 2 == 1 {
            buf.push(0);
        }
        let off = buf.len() as u32;
        buf.extend_from_slice(&n.to_le_bytes());
        buf.extend_from_slice(&d.to_le_bytes());
        off
    };

    let (make_off, make_cnt) = push_ascii(&mut tiff, "Canon");
    let (model_off, model_cnt) = push_ascii(&mut tiff, "Canon EOS R5");
    let xres_off = push_rat(&mut tiff, 72, 1);
    let yres_off = push_rat(&mut tiff, 72, 1);
    let (mod_off, mod_cnt) = push_ascii(&mut tiff, "2024:06:15 14:30:00");

    // ExifIFD values
    let exp_off = push_rat(&mut tiff, 1, 250);
    let fnum_off = push_rat(&mut tiff, 28, 10);
    let (dto_off, dto_cnt) = push_ascii(&mut tiff, "2024:06:15 14:30:00");
    let (cd_off, cd_cnt) = push_ascii(&mut tiff, "2024:06:15 14:30:00");
    let fl_off = push_rat(&mut tiff, 50, 1);
    let (lens_off, lens_cnt) = push_ascii(&mut tiff, "RF50mm F1.2 L USM");

    // Build Canon MakerNote (TIFF-relative IFD: 1 entry -> tag 0x0009 OwnerName, 32-byte ASCII)
    if tiff.len() % 2 == 1 {
        tiff.push(0);
    }
    let mn_start = tiff.len() as u32;
    // MakerNote IFD header: 1 entry (2 + 12 + 4 = 18 bytes), followed immediately by 32-byte OwnerName
    let owner_abs_off = mn_start + 18;
    tiff.extend_from_slice(&1u16.to_le_bytes()); // 1 MakerNote entry
    tiff.extend_from_slice(&entry(0x0009, 2, 32, owner_abs_off.to_le_bytes()));
    tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
    let mut owner_bytes = [0u8; 32];
    let src_bytes = owner_name.as_bytes();
    let copy_len = src_bytes.len().min(31);
    owner_bytes[..copy_len].copy_from_slice(&src_bytes[..copy_len]);
    tiff.extend_from_slice(&owner_bytes);
    let mn_len = (tiff.len() as u32) - mn_start;

    // ExifIFD table (sorted ascending by tag ID)
    if tiff.len() % 2 == 1 {
        tiff.push(0);
    }
    let exif_ifd_off = tiff.len() as u32;
    let exif_entries = [
        entry(0x829A, 5, 1, exp_off.to_le_bytes()),         // ExposureTime
        entry(0x829D, 5, 1, fnum_off.to_le_bytes()),        // FNumber
        entry(0x8827, 3, 1, [0x90, 0x01, 0, 0]),            // ISO 400
        entry(0x9000, 7, 4, *b"0232"),                      // ExifVersion
        entry(0x9003, 2, dto_cnt, dto_off.to_le_bytes()),   // DateTimeOriginal
        entry(0x9004, 2, cd_cnt, cd_off.to_le_bytes()),     // CreateDate
        entry(0x9101, 7, 4, [1, 2, 3, 0]),                  // ComponentsConfiguration
        entry(0x920A, 5, 1, fl_off.to_le_bytes()),          // FocalLength
        entry(0x927C, 7, mn_len, mn_start.to_le_bytes()),   // MakerNote!
        entry(0xA000, 7, 4, *b"0100"),                      // FlashpixVersion
        entry(0xA001, 3, 1, [1, 0, 0, 0]),                  // ColorSpace = sRGB
        entry(0xA002, 4, 1, width.to_le_bytes()),           // ExifImageWidth
        entry(0xA003, 4, 1, height.to_le_bytes()),          // ExifImageHeight
        entry(0xA434, 2, lens_cnt, lens_off.to_le_bytes()), // LensModel
    ];
    tiff.extend_from_slice(&(exif_entries.len() as u16).to_le_bytes());
    for e in &exif_entries {
        tiff.extend_from_slice(e);
    }
    tiff.extend_from_slice(&0u32.to_le_bytes());

    // Populate IFD0 at offset 8 (strictly ascending tag order)
    let ifd0_entries = [
        entry(0x010F, 2, make_cnt, make_off.to_le_bytes()),   // Make
        entry(0x0110, 2, model_cnt, model_off.to_le_bytes()), // Model
        entry(0x0112, 3, 1, [1, 0, 0, 0]),                    // Orientation
        entry(0x011A, 5, 1, xres_off.to_le_bytes()),          // XResolution
        entry(0x011B, 5, 1, yres_off.to_le_bytes()),          // YResolution
        entry(0x0128, 3, 1, [2, 0, 0, 0]),                    // ResolutionUnit = inches
        entry(0x0132, 2, mod_cnt, mod_off.to_le_bytes()),     // ModifyDate
        entry(0x0213, 3, 1, [1, 0, 0, 0]),                    // YCbCrPositioning = Centered
        entry(0x8769, 4, 1, exif_ifd_off.to_le_bytes()),      // ExifOffset
    ];
    let mut p = 8usize;
    tiff[p..p + 2].copy_from_slice(&(ifd0_entries.len() as u16).to_le_bytes());
    p += 2;
    for e in &ifd0_entries {
        tiff[p..p + 12].copy_from_slice(e);
        p += 12;
    }
    tiff[p..p + 4].copy_from_slice(&0u32.to_le_bytes());

    tiff
}

/// Inject an EXIF APP1 block immediately after SOI (`0xFFD8`) of a generated JPEG.
fn inject_exif_into_jpeg(raw_jpeg: &[u8], tiff: &[u8]) -> Vec<u8> {
    assert_eq!(&raw_jpeg[0..2], &[0xFF, 0xD8]);
    let mut app1 = Vec::with_capacity(6 + tiff.len());
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(tiff);
    let seg_len = (app1.len() + 2) as u16;

    let mut out = Vec::with_capacity(raw_jpeg.len() + 4 + app1.len());
    out.extend_from_slice(&[0xFF, 0xD8]);
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&seg_len.to_be_bytes());
    out.extend_from_slice(&app1);
    out.extend_from_slice(&raw_jpeg[2..]);
    out
}

fn run_exiftool_json(path: &Path, extra_args: &[&str]) -> Option<serde_json::Value> {
    use std::io::Write;
    use std::process::Stdio;

    let exe = discover_exiftool()?;
    // Use `-@ -` with UTF-8 stdin so Windows Cyrillic paths with spaces pass without ANSI mangling!
    let mut child = Command::new(exe)
        .args(["-charset", "filename=utf8", "-@", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ExifTool");

    {
        let stdin = child.stdin.as_mut().expect("exiftool stdin");
        let mut payload = String::from("-j\n-G1\n-n\n-a\n");
        for arg in extra_args {
            payload.push_str(arg);
            payload.push('\n');
        }
        payload.push_str(&path.to_string_lossy());
        payload.push('\n');
        stdin.write_all(payload.as_bytes()).expect("write args");
    }

    let output = child.wait_with_output().expect("wait ExifTool");
    assert!(
        output.status.success(),
        "ExifTool failed (status={:?}): stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("parse ExifTool JSON");
    Some(json)
}

#[test]
fn test_corrupted_and_zero_byte_jpegs() {
    let dir = tempfile::tempdir().unwrap();
    let zero_path = dir.path().join("empty.jpg");
    let garbage_path = dir.path().join("garbage.jpg");
    let truncated_path = dir.path().join("truncated.jpg");
    let valid_path = dir.path().join("valid.jpg");

    std::fs::write(&zero_path, b"").unwrap();
    std::fs::write(&garbage_path, b"THIS IS DEFINITELY NOT A JPEG").unwrap();
    std::fs::write(&truncated_path, [0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x40, 0x45, 0x78]).unwrap();
    std::fs::write(&valid_path, generate_sample_jpeg_bytes(32, 24)).unwrap();

    let rec_zero = read_photo_metadata(&zero_path).unwrap();
    assert!(rec_zero.parse_warning.is_some());
    assert_eq!(rec_zero.file_size, 0);

    let rec_garbage = read_photo_metadata(&garbage_path).unwrap();
    assert!(rec_garbage.parse_warning.is_some());

    let rec_trunc = read_photo_metadata(&truncated_path).unwrap();
    assert!(rec_trunc.parse_warning.is_some());

    let rec_valid = read_photo_metadata(&valid_path).unwrap();
    assert!(rec_valid.parse_warning.is_none());
    assert_eq!(rec_valid.camera.width, Some(32));
    assert_eq!(rec_valid.camera.height, Some(24));

    let progress_count = std::sync::atomic::AtomicUsize::new(0);
    let scanned = scan_directory(dir.path(), true, |p| {
        assert_eq!(p.total, 4);
        progress_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    })
    .unwrap();
    assert_eq!(scanned.len(), 4);
    assert_eq!(
        progress_count.load(std::sync::atomic::Ordering::Relaxed),
        4
    );

    // Writing to corrupted JPEG returns clean MalformedMetadata error instead of panicking
    let patch = MetadataPatch {
        lat: FieldPatch::Set(55.0),
        lon: FieldPatch::Set(37.0),
        ..Default::default()
    };
    let err = write_jpeg_metadata(&garbage_path, &patch, &WritePolicy::default()).unwrap_err();
    assert!(matches!(err, GrsError::MalformedMetadata { .. }));
}

#[test]
fn test_cyrillic_unicode_paths_with_spaces() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("Тест Фото");
    std::fs::create_dir_all(&sub).unwrap();
    let photo = sub.join("снимок 1.jpg");

    let raw = generate_sample_jpeg_bytes(48, 36);
    let exif = build_canon_exif_with_makernotes_and_ifd1("Иван Фотограф", 48, 36);
    std::fs::write(&photo, inject_exif_into_jpeg(&raw, &exif)).unwrap();

    let patch = MetadataPatch {
        lat: FieldPatch::Set(55.7558),
        lon: FieldPatch::Set(37.6173),
        altitude_m: FieldPatch::Set(156.4),
        sublocation: FieldPatch::Set("Красная площадь".into()),
        city: FieldPatch::Set("Москва".into()),
        state: FieldPatch::Set("Москва".into()),
        country: FieldPatch::Set("Россия".into()),
        country_code: FieldPatch::Set("RU".into()),
        title: FieldPatch::Set("Вечерний вид".into()),
        caption: FieldPatch::Set("Тестовый снимок с кириллицей".into()),
        rating: FieldPatch::Set(4),
        keywords_add: vec!["москва".into(), "архитектура".into()],
        foreign_keys_add: vec!["geonames:524901".into()],
        ..Default::default()
    };

    let report = apply_metadata_batch(
        &[MetadataWriteJob {
            path: photo.clone(),
            patch,
        }],
        &WritePolicy::default(),
        None,
    );
    assert_eq!(report.succeeded, 1);
    assert_eq!(report.failed, 0);

    let rec = read_photo_metadata(&photo).unwrap();
    assert!(rec.parse_warning.is_none());
    let geo = rec.geo.as_ref().expect("geo populated");
    assert!((geo.lat - 55.7558).abs() < 1e-5);
    assert!((geo.lon - 37.6173).abs() < 1e-5);
    assert!((geo.altitude_m.unwrap() - 156.4).abs() < 0.01);
    assert_eq!(rec.location.city.as_deref(), Some("Москва"));
    assert_eq!(rec.location.sublocation.as_deref(), Some("Красная площадь"));
    assert_eq!(rec.location.country.as_deref(), Some("Россия"));
    assert_eq!(rec.location.country_code.as_deref(), Some("RU"));
    assert_eq!(rec.editorial.title.as_deref(), Some("Вечерний вид"));
    assert_eq!(
        rec.editorial.caption.as_deref(),
        Some("Тестовый снимок с кириллицей")
    );
    assert_eq!(rec.editorial.rating, Some(4));
    assert_eq!(rec.editorial.keywords, vec!["москва", "архитектура"]);
    assert_eq!(rec.editorial.foreign_keys, vec!["geonames:524901"]);
    assert_eq!(rec.camera.crop_factor, Some(1.0)); // Canon EOS R5

    // Verify full ImageInfo tag extractor populates all 7 groups
    let all_tags = read_all_tags(&photo).unwrap();
    for expected_group in ["File", "Image", "Camera", "Time", "GPS", "IPTC", "XMP"] {
        assert!(
            all_tags.iter().any(|t| t.group == expected_group),
            "Missing tag group {expected_group} in read_all_tags"
        );
    }

    // External ExifTool verification on Cyrillic path with spaces
    if let Some(json) = run_exiftool_json(&photo, &["-all", "-validate"]) {
        let obj = &json[0];
        assert!(
            obj.get("ExifTool:Warning").is_none(),
            "ExifTool reported warning: {obj}"
        );
        assert!(
            obj.get("ExifTool:Error").is_none(),
            "ExifTool reported error: {obj}"
        );
        assert_eq!(
            obj["ExifTool:Validate"].as_str(),
            Some("0 0 0"),
            "Expected 0 errors / 0 warnings / 0 minor: {obj}"
        );
        assert_eq!(obj["XMP-photoshop:City"].as_str(), Some("Москва"));
        assert_eq!(obj["IPTC:City"].as_str(), Some("Москва"));
    }
}

#[test]
fn test_southern_western_negative_altitude_verified_with_exiftool() {
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("south_west_below_sea.jpg");
    let raw = generate_sample_jpeg_bytes(40, 30);
    std::fs::write(&photo, raw).unwrap();

    let patch = MetadataPatch {
        lat: FieldPatch::Set(-33.8688),
        lon: FieldPatch::Set(-151.2093),
        altitude_m: FieldPatch::Set(-42.5),
        heading_deg: FieldPatch::Set(215.75),
        heading_ref: FieldPatch::Set(HeadingRef::MagneticNorth),
        dest_lat: FieldPatch::Set(-33.9012),
        dest_lon: FieldPatch::Set(-151.2534),
        ..Default::default()
    };

    write_jpeg_metadata(&photo, &patch, &WritePolicy::default()).unwrap();

    let rec = read_photo_metadata(&photo).unwrap();
    let geo = rec.geo.expect("geo must be present");
    assert!((geo.lat - (-33.8688)).abs() < 1e-5, "lat={}", geo.lat);
    assert!((geo.lon - (-151.2093)).abs() < 1e-5, "lon={}", geo.lon);
    assert!(
        (geo.altitude_m.unwrap() - (-42.5)).abs() < 0.01,
        "alt={:?}",
        geo.altitude_m
    );
    assert!((geo.heading_deg.unwrap() - 215.75).abs() < 0.02);
    assert_eq!(geo.heading_ref, Some(HeadingRef::MagneticNorth));
    assert!((geo.dest_lat.unwrap() - (-33.9012)).abs() < 1e-5);
    assert!((geo.dest_lon.unwrap() - (-151.2534)).abs() < 1e-5);

    // Verify externally via ExifTool that S, W, and AltitudeRef=1 (Below Sea Level) are exact!
    if let Some(json) = run_exiftool_json(&photo, &["-all", "-validate"]) {
        let obj = &json[0];
        assert!(
            obj.get("ExifTool:Warning").is_none(),
            "ExifTool warning: {obj}"
        );
        assert!(
            obj.get("ExifTool:Error").is_none(),
            "ExifTool error: {obj}"
        );
        assert_eq!(
            obj["ExifTool:Validate"].as_str(),
            Some("0 0 0"),
            "Expected 0 errors / 0 warnings / 0 minor: {obj}"
        );
        assert_eq!(obj["GPS:GPSLatitudeRef"].as_str(), Some("S"));
        assert_eq!(obj["GPS:GPSLongitudeRef"].as_str(), Some("W"));
        assert_eq!(obj["GPS:GPSAltitudeRef"].as_i64(), Some(1));
        assert!((obj["GPS:GPSLatitude"].as_f64().unwrap() - 33.8688).abs() < 1e-4);
        assert!((obj["GPS:GPSLongitude"].as_f64().unwrap() - 151.2093).abs() < 1e-4);
        assert!((obj["GPS:GPSAltitude"].as_f64().unwrap() - 42.5).abs() < 0.01);
        assert!((obj["Composite:GPSLatitude"].as_f64().unwrap() - (-33.8688)).abs() < 1e-4);
        assert!((obj["Composite:GPSLongitude"].as_f64().unwrap() - (-151.2093)).abs() < 1e-4);
        assert!((obj["Composite:GPSAltitude"].as_f64().unwrap() - (-42.5)).abs() < 0.01);
        assert_eq!(obj["GPS:GPSImgDirectionRef"].as_str(), Some("M"));
        assert!((obj["GPS:GPSImgDirection"].as_f64().unwrap() - 215.75).abs() < 0.02);
        assert_eq!(obj["GPS:GPSDestLatitudeRef"].as_str(), Some("S"));
        assert_eq!(obj["GPS:GPSDestLongitudeRef"].as_str(), Some("W"));
        assert_eq!(obj["XMP-exif:GPSAltitudeRef"].as_i64(), Some(1));
    }
}

#[test]
fn test_jpeg_sos_eoi_identity_and_makernotes_preservation() {
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("canon_r5_makernotes.jpg");
    let raw = generate_sample_jpeg_bytes(64, 48);
    let exif = build_canon_exif_with_makernotes_and_ifd1("GeoRustSetter Pro", 64, 48);
    std::fs::write(&photo, inject_exif_into_jpeg(&raw, &exif)).unwrap();

    // Baseline SOS..EOI hash
    let sos_before = extract_jpeg_entropy_slice(&photo).unwrap();
    let hash_before = blake3::hash(&sos_before);

    // Baseline ExifTool check confirms Canon MakerNote OwnerName is valid before our write
    if let Some(json) = run_exiftool_json(&photo, &["-all", "-validate"]) {
        let obj = &json[0];
        assert_eq!(obj["Canon:OwnerName"].as_str(), Some("GeoRustSetter Pro"));
        assert!(obj.get("ExifTool:Warning").is_none(), "Baseline warning: {obj}");
        assert!(obj.get("ExifTool:Error").is_none(), "Baseline error: {obj}");
    }

    // Write #1: Add GPS + shift DateTime +1h + Location + Rating (creates GPS IFD + XMP + IPTC)
    let policy = WritePolicy {
        preserve_mtime: true,
        create_backup: true,
        ..Default::default()
    };
    let patch1 = MetadataPatch {
        lat: FieldPatch::Set(35.6762),
        lon: FieldPatch::Set(139.6503),
        altitude_m: FieldPatch::Set(40.0),
        city: FieldPatch::Set("Tokyo".into()),
        country: FieldPatch::Set("Japan".into()),
        country_code: FieldPatch::Set("JP".into()),
        rating: FieldPatch::Set(3),
        date_shift_secs: Some(3600),
        ..Default::default()
    };
    let res1 = write_jpeg_metadata(&photo, &patch1, &policy).unwrap();
    assert!(!res1.used_in_place_xmp);

    // Verify backup _original was created
    let backup = PathBuf::from(format!("{}_original", photo.display()));
    assert!(backup.exists(), "Expected backup file at {}", backup.display());

    // CRITICAL: SOS..EOI must be byte-for-byte identical!
    let sos_after1 = extract_jpeg_entropy_slice(&photo).unwrap();
    assert_eq!(blake3::hash(&sos_after1), hash_before);
    assert_eq!(sos_after1, sos_before);

    // CRITICAL: ExifTool verifies MakerNotes OwnerName intact + 0 errors + 0 warnings!
    if let Some(json) = run_exiftool_json(&photo, &["-all", "-validate"]) {
        let obj = &json[0];
        assert!(
            obj.get("ExifTool:Warning").is_none(),
            "Write #1 ExifTool warning: {obj}"
        );
        assert!(
            obj.get("ExifTool:Error").is_none(),
            "Write #1 ExifTool error: {obj}"
        );
        assert_eq!(
            obj["ExifTool:Validate"].as_str(),
            Some("0 0 0"),
            "Write #1 expected Validate=0 0 0: {obj}"
        );
        assert_eq!(obj["Canon:OwnerName"].as_str(), Some("GeoRustSetter Pro"));
        assert_eq!(
            obj["ExifIFD:DateTimeOriginal"].as_str(),
            Some("2024:06:15 15:30:00")
        );
        assert_eq!(
            obj["IFD0:ModifyDate"].as_str(),
            Some("2024:06:15 15:30:00")
        );
        assert!((obj["Composite:GPSLatitude"].as_f64().unwrap() - 35.6762).abs() < 1e-4);
    }

    // Write #2: InPlaceXmpIfFits (XMP-only change: rating + ForeignKeys)
    let size_before_inplace = std::fs::metadata(&photo).unwrap().len();
    let inplace_policy = WritePolicy {
        jpeg_mode: JpegWriteMode::InPlaceXmpIfFits,
        create_backup: false,
        ..Default::default()
    };
    let patch2 = MetadataPatch {
        rating: FieldPatch::Set(5),
        foreign_keys_add: vec!["geonames:1850147".into()],
        ..Default::default()
    };
    let res2 = write_jpeg_metadata(&photo, &patch2, &inplace_policy).unwrap();
    assert!(
        res2.used_in_place_xmp,
        "Expected InPlaceXmpIfFits to patch padded XMP segment in place"
    );
    assert_eq!(
        std::fs::metadata(&photo).unwrap().len(),
        size_before_inplace,
        "In-place XMP update must keep exact file size"
    );
    assert_eq!(blake3::hash(&extract_jpeg_entropy_slice(&photo).unwrap()), hash_before);

    // Write #3: Second GPS update (GPSInfo tag 0x8825 already exists -> updates pointer in-place!)
    let patch3 = MetadataPatch {
        lat: FieldPatch::Set(48.8566),
        lon: FieldPatch::Set(2.3522),
        ..Default::default()
    };
    write_jpeg_metadata(&photo, &patch3, &WritePolicy::default()).unwrap();
    assert_eq!(blake3::hash(&extract_jpeg_entropy_slice(&photo).unwrap()), hash_before);

    if let Some(json) = run_exiftool_json(&photo, &["-all", "-validate"]) {
        let obj = &json[0];
        assert!(
            obj.get("ExifTool:Warning").is_none(),
            "Write #3 ExifTool warning: {obj}"
        );
        assert!(
            obj.get("ExifTool:Error").is_none(),
            "Write #3 ExifTool error: {obj}"
        );
        assert_eq!(
            obj["ExifTool:Validate"].as_str(),
            Some("0 0 0"),
            "Write #3 expected Validate=0 0 0: {obj}"
        );
        assert_eq!(obj["Canon:OwnerName"].as_str(), Some("GeoRustSetter Pro"));
        assert_eq!(obj["XMP-xmp:Rating"].as_i64(), Some(5));
        assert!((obj["Composite:GPSLatitude"].as_f64().unwrap() - 48.8566).abs() < 1e-4);
    }
}

#[test]
fn test_raw_xmp_sidecar_roundtrip_including_geosetter_foreign_keys() {
    let dir = tempfile::tempdir().unwrap();
    let raw_path = dir.path().join("IMG_4242.CR3");
    let fake_raw_bytes = b"FTYP_SYNTHETIC_CR3_PAYLOAD_UNTOUCHED_BY_SIDECAR_WRITE";
    std::fs::write(&raw_path, fake_raw_bytes).unwrap();
    let raw_hash_before = blake3::hash(fake_raw_bytes);

    let patch = MetadataPatch {
        lat: FieldPatch::Set(-33.8688),
        lon: FieldPatch::Set(151.2093),
        altitude_m: FieldPatch::Set(19.5),
        city: FieldPatch::Set("Sydney".into()),
        country: FieldPatch::Set("Australia".into()),
        country_code: FieldPatch::Set("AU".into()),
        title: FieldPatch::Set("Opera House".into()),
        keywords_add: vec!["raw".into(), "australia".into()],
        rating: FieldPatch::Set(5),
        foreign_keys_add: vec!["geonames:2147714".into(), "geosetter:fav-sydney".into()],
        ..Default::default()
    };

    let policy = WritePolicy {
        raw_mode: RawWriteMode::XmpSidecar,
        ..Default::default()
    };
    let report = apply_metadata_batch(
        &[MetadataWriteJob {
            path: raw_path.clone(),
            patch,
        }],
        &policy,
        None,
    );
    assert_eq!(report.succeeded, 1);
    assert!(report.outcomes[0].used_sidecar);

    let sidecar = sidecar_xmp_path(&raw_path);
    assert!(sidecar.exists());
    // Original RAW must be 100% untouched
    assert_eq!(blake3::hash(&std::fs::read(&raw_path).unwrap()), raw_hash_before);

    // Scanner reads RAW + overrides with sidecar
    let rec = read_photo_metadata(&raw_path).unwrap();
    assert!(rec.has_sidecar_xmp);
    assert_eq!(rec.sidecar_path.as_deref(), Some(sidecar.as_path()));
    let geo = rec.geo.expect("geo from sidecar");
    assert!((geo.lat - (-33.8688)).abs() < 1e-5);
    assert!((geo.lon - 151.2093).abs() < 1e-5);
    assert!((geo.altitude_m.unwrap() - 19.5).abs() < 0.01);
    assert_eq!(rec.location.city.as_deref(), Some("Sydney"));
    assert_eq!(
        rec.editorial.foreign_keys,
        vec!["geonames:2147714", "geosetter:fav-sydney"]
    );

    // External ExifTool validation on standalone .xmp sidecar
    if let Some(json) = run_exiftool_json(&sidecar, &["-all", "-validate"]) {
        let obj = &json[0];
        assert!(obj.get("ExifTool:Error").is_none(), "XMP error: {obj}");
        assert_eq!(obj["XMP-photoshop:City"].as_str(), Some("Sydney"));
        assert_eq!(obj["XMP-xmp:Rating"].as_i64(), Some(5));
        assert!(
            obj.get("XMP-geosetter:ForeignKeys").is_some(),
            "ExifTool should read XMP-geosetter:ForeignKeys: {obj}"
        );
    }
}

#[test]
fn test_exiftool_stay_open_pool() {
    if discover_exiftool().is_none() {
        panic!("Expected ExifTool to be installed for verification");
    }

    let pool = ExifToolPool::auto(2).expect("spawn 2-worker ExifTool pool");
    let ver = pool.version().expect("query version");
    assert!(!ver.is_empty(), "ExifTool version should be non-empty");

    let dir = tempfile::tempdir().unwrap();
    let cyr_dir = dir.path().join("Пул Тест");
    std::fs::create_dir_all(&cyr_dir).unwrap();

    let mut jobs = Vec::new();
    for i in 0..4 {
        let p = cyr_dir.join(format!("фото {i}.jpg"));
        std::fs::write(&p, generate_sample_jpeg_bytes(24, 24)).unwrap();
        jobs.push(MetadataWriteJob {
            path: p,
            patch: MetadataPatch {
                lat: FieldPatch::Set(-33.8688 + i as f64 * 0.01),
                lon: FieldPatch::Set(-151.2093),
                altitude_m: FieldPatch::Set(-12.5),
                city: FieldPatch::Set(format!("Город {i}")),
                ..Default::default()
            },
        });
    }

    let policy = WritePolicy {
        jpeg_mode: JpegWriteMode::ExifToolFallback,
        ..Default::default()
    };
    let report = apply_metadata_batch(&jobs, &policy, Some(&pool));
    assert_eq!(report.succeeded, 4, "outcomes: {:?}", report.outcomes);
    assert_eq!(report.failed, 0);

    for (i, job) in jobs.iter().enumerate() {
        let rec = read_photo_metadata(&job.path).unwrap();
        let geo = rec.geo.expect("geo written via ExifTool pool");
        assert!((geo.lat - (-33.8688 + i as f64 * 0.01)).abs() < 1e-4);
        assert!((geo.lon - (-151.2093)).abs() < 1e-4);
        assert!((geo.altitude_m.unwrap() - (-12.5)).abs() < 0.05);
        assert_eq!(rec.location.city.as_deref(), Some(format!("Город {i}").as_str()));
    }
}

#[test]
fn test_buddy_sync_two_dirs_and_same_dir() {
    let dir = tempfile::tempdir().unwrap();
    let jpeg_dir = dir.path().join("jpegs");
    let raw_dir = dir.path().join("raws");
    std::fs::create_dir_all(&jpeg_dir).unwrap();
    std::fs::create_dir_all(&raw_dir).unwrap();

    // 1. Two-directory prefix match: IMG_1001_edit.jpg -> IMG_1001.NEF
    let jpg_path = jpeg_dir.join("IMG_1001_edit.jpg");
    let raw_path = raw_dir.join("IMG_1001.NEF");
    std::fs::write(&jpg_path, generate_sample_jpeg_bytes(32, 32)).unwrap();
    std::fs::write(&raw_path, b"SYNTHETIC_NEF_DATA").unwrap();

    write_jpeg_metadata(
        &jpg_path,
        &MetadataPatch {
            lat: FieldPatch::Set(51.5074),
            lon: FieldPatch::Set(-0.1278),
            city: FieldPatch::Set("London".into()),
            country: FieldPatch::Set("United Kingdom".into()),
            keywords_add: vec!["london".into()],
            foreign_keys_add: vec!["geonames:2643743".into()],
            ..Default::default()
        },
        &WritePolicy::default(),
    )
    .unwrap();

    let opts = BuddySyncOptions {
        prefix_len: Some(8), // "img_1001"
        direction: BuddySyncDirection::LeftToRight,
        ..Default::default()
    };
    let rep = sync_buddy_files(&jpeg_dir, &raw_dir, &opts).unwrap();
    assert_eq!(rep.pairs_matched, 1);
    assert_eq!(rep.files_updated, 1);
    assert_eq!(rep.files_failed, 0);

    let synced_raw = read_photo_metadata(&raw_path).unwrap();
    assert!(synced_raw.has_sidecar_xmp);
    assert!((synced_raw.geo.as_ref().unwrap().lat - 51.5074).abs() < 1e-4);
    assert_eq!(synced_raw.location.city.as_deref(), Some("London"));
    assert_eq!(synced_raw.editorial.foreign_keys, vec!["geonames:2643743"]);

    // 2. Same-directory RAW+JPEG FillMissingBothWays sync
    let mixed = dir.path().join("mixed_shoot");
    std::fs::create_dir_all(&mixed).unwrap();
    let mixed_jpg = mixed.join("DSC_0042.JPG");
    let mixed_arw = mixed.join("DSC_0042.ARW");
    std::fs::write(&mixed_jpg, generate_sample_jpeg_bytes(24, 24)).unwrap();
    std::fs::write(&mixed_arw, b"SYNTHETIC_ARW_DATA").unwrap();

    // Put GPS on ARW sidecar; sync should copy it to DSC_0042.JPG!
    apply_metadata_batch(
        &[MetadataWriteJob {
            path: mixed_arw.clone(),
            patch: MetadataPatch {
                lat: FieldPatch::Set(40.7128),
                lon: FieldPatch::Set(-74.0060),
                city: FieldPatch::Set("New York".into()),
                ..Default::default()
            },
        }],
        &WritePolicy::default(),
        None,
    );

    let rep2 = sync_buddy_files(
        &mixed,
        &mixed,
        &BuddySyncOptions {
            direction: BuddySyncDirection::FillMissingBothWays,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(rep2.pairs_matched, 1);
    assert_eq!(rep2.files_updated, 1);
    let synced_jpg = read_photo_metadata(&mixed_jpg).unwrap();
    assert!((synced_jpg.geo.as_ref().unwrap().lat - 40.7128).abs() < 1e-4);
    assert_eq!(synced_jpg.location.city.as_deref(), Some("New York"));
}

#[test]
fn test_invalid_coordinates_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("bad_coords.jpg");
    std::fs::write(&photo, generate_sample_jpeg_bytes(16, 16)).unwrap();

    let err = write_jpeg_metadata(
        &photo,
        &MetadataPatch {
            lat: FieldPatch::Set(95.5),
            lon: FieldPatch::Set(10.0),
            ..Default::default()
        },
        &WritePolicy::default(),
    )
    .unwrap_err();
    assert!(matches!(err, GrsError::InvalidCoordinates { .. }));
}

#[test]
fn test_big_endian_exif_patch_clear_geo_and_preserve_mtime() {
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("big_endian_nikon.jpg");
    let raw = generate_sample_jpeg_bytes(64, 48);

    // Build a valid Big-Endian (MM) EXIF APP1 block
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"MM");
    tiff.extend_from_slice(&0x002Au16.to_be_bytes());
    tiff.extend_from_slice(&8u32.to_be_bytes());
    let entry_be = |tag: u16, typ: u16, cnt: u32, val: [u8; 4]| -> [u8; 12] {
        let mut b = [0u8; 12];
        b[0..2].copy_from_slice(&tag.to_be_bytes());
        b[2..4].copy_from_slice(&typ.to_be_bytes());
        b[4..8].copy_from_slice(&cnt.to_be_bytes());
        b[8..12].copy_from_slice(&val);
        b
    };
    let ifd0_size = 2 + 8 * 12 + 4;
    tiff.resize(8 + ifd0_size, 0);

    let push_ascii_be = |buf: &mut Vec<u8>, s: &str| -> (u32, u32) {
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
    };
    let push_rat_be = |buf: &mut Vec<u8>, n: u32, d: u32| -> u32 {
        if buf.len() % 2 == 1 {
            buf.push(0);
        }
        let off = buf.len() as u32;
        buf.extend_from_slice(&n.to_be_bytes());
        buf.extend_from_slice(&d.to_be_bytes());
        off
    };

    let (make_off, make_cnt) = push_ascii_be(&mut tiff, "NIKON CORPORATION");
    let (model_off, model_cnt) = push_ascii_be(&mut tiff, "NIKON Z 8");
    let xres_off = push_rat_be(&mut tiff, 300, 1);
    let yres_off = push_rat_be(&mut tiff, 300, 1);
    let (dto_off, dto_cnt) = push_ascii_be(&mut tiff, "2025:01:20 09:15:00");

    if tiff.len() % 2 == 1 {
        tiff.push(0);
    }
    let exif_ifd_off = tiff.len() as u32;
    let exif_entries = [
        entry_be(0x9000, 7, 4, *b"0232"),
        entry_be(0x9003, 2, dto_cnt, dto_off.to_be_bytes()),
        entry_be(0x9101, 7, 4, [1, 2, 3, 0]),
        entry_be(0xA000, 7, 4, *b"0100"),
        entry_be(0xA001, 3, 1, [0, 1, 0, 0]),
        entry_be(0xA002, 4, 1, 64u32.to_be_bytes()),
        entry_be(0xA003, 4, 1, 48u32.to_be_bytes()),
    ];
    tiff.extend_from_slice(&(exif_entries.len() as u16).to_be_bytes());
    for e in &exif_entries {
        tiff.extend_from_slice(e);
    }
    tiff.extend_from_slice(&0u32.to_be_bytes());

    let ifd0_entries = [
        entry_be(0x010F, 2, make_cnt, make_off.to_be_bytes()),
        entry_be(0x0110, 2, model_cnt, model_off.to_be_bytes()),
        entry_be(0x0112, 3, 1, [0, 1, 0, 0]),
        entry_be(0x011A, 5, 1, xres_off.to_be_bytes()),
        entry_be(0x011B, 5, 1, yres_off.to_be_bytes()),
        entry_be(0x0128, 3, 1, [0, 2, 0, 0]),
        entry_be(0x0213, 3, 1, [0, 1, 0, 0]),
        entry_be(0x8769, 4, 1, exif_ifd_off.to_be_bytes()),
    ];
    let mut p = 8usize;
    tiff[p..p + 2].copy_from_slice(&(ifd0_entries.len() as u16).to_be_bytes());
    p += 2;
    for e in &ifd0_entries {
        tiff[p..p + 12].copy_from_slice(e);
        p += 12;
    }
    tiff[p..p + 4].copy_from_slice(&0u32.to_be_bytes());

    std::fs::write(&photo, inject_exif_into_jpeg(&raw, &tiff)).unwrap();

    // Set an explicit historical mtime and verify preserve_mtime keeps it intact
    let past_time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&photo)
        .unwrap()
        .set_modified(past_time)
        .unwrap();

    let policy = WritePolicy {
        preserve_mtime: true,
        ..Default::default()
    };
    write_jpeg_metadata(
        &photo,
        &MetadataPatch {
            lat: FieldPatch::Set(-22.9068),
            lon: FieldPatch::Set(-43.1729),
            altitude_m: FieldPatch::Set(-5.25),
            tz_offset: FieldPatch::Set("-03:00".into()),
            ..Default::default()
        },
        &policy,
    )
    .unwrap();

    let mtime_after = std::fs::metadata(&photo).unwrap().modified().unwrap();
    let diff = mtime_after
        .duration_since(past_time)
        .or_else(|_| past_time.duration_since(mtime_after))
        .unwrap();
    assert!(diff.as_secs() <= 1, "mtime was not preserved: diff={diff:?}");

    if let Some(json) = run_exiftool_json(&photo, &["-all", "-validate"]) {
        let obj = &json[0];
        assert_eq!(obj["ExifTool:Validate"].as_str(), Some("0 0 0"), "{obj}");
        assert_eq!(obj["File:ExifByteOrder"].as_str(), Some("MM"));
        assert_eq!(obj["GPS:GPSLatitudeRef"].as_str(), Some("S"));
        assert_eq!(obj["GPS:GPSLongitudeRef"].as_str(), Some("W"));
        assert_eq!(obj["GPS:GPSAltitudeRef"].as_i64(), Some(1));
        assert_eq!(obj["ExifIFD:OffsetTimeOriginal"].as_str(), Some("-03:00"));
    }

    // Now clear GPS coordinates and confirm clean removal + Validate=0 0 0
    write_jpeg_metadata(&photo, &MetadataPatch::clear_geo(), &policy).unwrap();
    let rec = read_photo_metadata(&photo).unwrap();
    assert!(rec.geo.is_none(), "GPS should be cleared");
    assert_eq!(rec.camera.crop_factor, Some(1.0)); // Nikon Z 8
    if let Some(json) = run_exiftool_json(&photo, &["-all", "-validate"]) {
        let obj = &json[0];
        assert_eq!(obj["ExifTool:Validate"].as_str(), Some("0 0 0"), "{obj}");
        assert!(obj.get("GPS:GPSLatitude").is_none());
    }
}

#[test]
fn test_header_only_scan_stops_at_sos_for_large_jpeg() {
    let dir = tempfile::tempdir().unwrap();
    let big_jpg = dir.path().join("huge_60mp_sim.jpg");
    let raw = generate_sample_jpeg_bytes(32, 32);
    let exif = build_canon_exif_with_makernotes_and_ifd1("Speed Test", 32, 32);
    let mut bytes = inject_exif_into_jpeg(&raw, &exif);
    // Append 16 MB of payload after SOS..EOI to simulate a huge JPEG body
    bytes.resize(bytes.len() + 16 * 1024 * 1024, 0xAA);
    std::fs::write(&big_jpg, &bytes).unwrap();

    let started = std::time::Instant::now();
    let rec = read_photo_metadata(&big_jpg).unwrap();
    let elapsed = started.elapsed();

    assert_eq!(rec.camera.make.as_deref(), Some("Canon"));
    assert_eq!(rec.camera.model.as_deref(), Some("Canon EOS R5"));
    assert!(
        elapsed.as_millis() < 200,
        "Header-only read took unexpectedly long ({elapsed:?})"
    );
}

#[test]
fn test_20_consecutive_jpeg_saves_zero_exif_bloat_and_inplace_header_shrink() {
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("repeat_20x.jpg");
    let raw = generate_sample_jpeg_bytes(64, 48);
    let exif = build_canon_exif_with_makernotes_and_ifd1("ZeroBloat Owner", 64, 48);
    std::fs::write(&photo, inject_exif_into_jpeg(&raw, &exif)).unwrap();

    let sos_before = extract_jpeg_entropy_slice(&photo).unwrap();
    let sos_hash = blake3::hash(&sos_before);

    // First save creates GPS IFD + padded XMP APP1 + IPTC APP13
    write_jpeg_metadata(
        &photo,
        &MetadataPatch {
            lat: FieldPatch::Set(55.7558),
            lon: FieldPatch::Set(37.6173),
            altitude_m: FieldPatch::Set(150.0),
            city: FieldPatch::Set("Moscow".into()),
            foreign_keys_replace: Some(vec!["fk-a".into(), "fk-b".into()]),
            ..Default::default()
        },
        &WritePolicy::default(),
    )
    .unwrap();

    let exif_len_after_1 = read_jpeg_exif_app1_len(&photo).unwrap().unwrap();

    // 19 more consecutive GPS + ForeignKey saves
    let mut exif_len_after_20 = exif_len_after_1;
    for i in 1..20 {
        let mode = if i % 2 == 0 {
            JpegWriteMode::InPlaceXmpIfFits
        } else {
            JpegWriteMode::SurgicalSegmentSplice
        };
        let policy = WritePolicy {
            jpeg_mode: mode,
            ..Default::default()
        };
        let res = write_jpeg_metadata(
            &photo,
            &MetadataPatch {
                lat: FieldPatch::Set(-33.0 - (i as f64) * 0.01),
                lon: FieldPatch::Set(-151.0 - (i as f64) * 0.01),
                altitude_m: FieldPatch::Set(-(i as f64) * 2.5),
                foreign_keys_replace: Some(vec![format!("fk-iter-{i}")]),
                ..Default::default()
            },
            &policy,
        )
        .unwrap();
        if mode == JpegWriteMode::InPlaceXmpIfFits {
            assert!(
                res.used_in_place_xmp,
                "Expected InPlaceXmpIfFits to shrink XMP padding and overwrite header in place at iter {i}"
            );
        }
        exif_len_after_20 = read_jpeg_exif_app1_len(&photo).unwrap().unwrap();
    }

    // EXIF APP1 size MUST stay tightly bounded (zero dead-tail leak across 20 saves!)
    assert!(
        exif_len_after_20 <= exif_len_after_1 + 64,
        "EXIF APP1 bloated across 20 saves: after_1={exif_len_after_1}, after_20={exif_len_after_20}"
    );
    assert_eq!(blake3::hash(&extract_jpeg_entropy_slice(&photo).unwrap()), sos_hash);

    // Verify ForeignKeys deletion/replacement persisted cleanly
    let rec = read_photo_metadata(&photo).unwrap();
    assert_eq!(rec.editorial.foreign_keys, vec!["fk-iter-19"]);

    // Verify deleting all ForeignKeys persists empty list
    write_jpeg_metadata(
        &photo,
        &MetadataPatch {
            foreign_keys_replace: Some(vec![]),
            ..Default::default()
        },
        &WritePolicy::default(),
    )
    .unwrap();
    let rec_cleared = read_photo_metadata(&photo).unwrap();
    assert!(
        rec_cleared.editorial.foreign_keys.is_empty(),
        "foreign_keys_replace: Some([]) must delete ForeignKeys on disk"
    );

    if let Some(json) = run_exiftool_json(&photo, &["-all", "-validate"]) {
        let obj = &json[0];
        assert_eq!(obj["ExifTool:Validate"].as_str(), Some("0 0 0"), "{obj}");
        assert_eq!(obj["Canon:OwnerName"].as_str(), Some("ZeroBloat Owner"));
        assert_eq!(obj["GPS:GPSLatitudeRef"].as_str(), Some("S"));
        assert_eq!(obj["GPS:GPSLongitudeRef"].as_str(), Some("W"));
        assert_eq!(obj["GPS:GPSAltitudeRef"].as_i64(), Some(1));
    }
}

#[test]
fn test_jpeg_preserves_lightroom_xmp_crs_and_dc_creator_on_save() {
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("lightroom_edited.jpg");
    let raw = generate_sample_jpeg_bytes(40, 30);

    let lr_xmp = br#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description rdf:about=""
      xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
      xmlns:dc="http://purl.org/dc/elements/1.1/"
      crs:Exposure2012="+1.25"
      crs:Vibrance="+18">
      <dc:creator>
        <rdf:Seq><rdf:li>Ansel Test</rdf:li></rdf:Seq>
      </dc:creator>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

    // Inject XMP APP1 into JPEG right after SOI
    let mut app1 = Vec::new();
    app1.extend_from_slice(crate::xmp::JPEG_XMP_PREFIX);
    app1.extend_from_slice(lr_xmp);
    let mut jpeg_with_lr = Vec::new();
    jpeg_with_lr.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xE1]);
    jpeg_with_lr.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
    jpeg_with_lr.extend_from_slice(&app1);
    jpeg_with_lr.extend_from_slice(&raw[2..]);
    std::fs::write(&photo, &jpeg_with_lr).unwrap();

    write_jpeg_metadata(
        &photo,
        &MetadataPatch {
            lat: FieldPatch::Set(37.7749),
            lon: FieldPatch::Set(-122.4194),
            city: FieldPatch::Set("San Francisco".into()),
            ..Default::default()
        },
        &WritePolicy::default(),
    )
    .unwrap();

    if let Some(json) = run_exiftool_json(&photo, &["-all", "-validate"]) {
        let obj = &json[0];
        assert_eq!(obj["ExifTool:Validate"].as_str(), Some("0 0 0"), "{obj}");
        // ExifTool prints `crs:Exposure2012` as string `"+1.25"` or float `1.25` depending on tag formatting
        let exp = obj["XMP-crs:Exposure2012"]
            .as_f64()
            .or_else(|| obj["XMP-crs:Exposure2012"].as_str().and_then(|s| s.parse().ok()));
        assert_eq!(exp, Some(1.25), "obj={obj}");
        let vib = obj["XMP-crs:Vibrance"]
            .as_i64()
            .or_else(|| obj["XMP-crs:Vibrance"].as_str().and_then(|s| s.parse().ok()));
        assert_eq!(vib, Some(18), "obj={obj}");
        assert_eq!(obj["XMP-dc:Creator"].as_str(), Some("Ansel Test"));
        assert_eq!(obj["XMP-photoshop:City"].as_str(), Some("San Francisco"));
    }
}

/// Generate a minimal valid RGB PNG file on disk.
fn generate_sample_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(width, height, |x, y| {
        Rgb([
            ((x * 255) / width.max(1)) as u8,
            ((y * 255) / height.max(1)) as u8,
            180,
        ])
    });
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new(&mut out);
    image::ImageEncoder::write_image(enc, img.as_raw(), width, height, image::ExtendedColorType::Rgb8)
        .expect("encode sample png");
    out
}

#[test]
fn test_png_lossless_gps_write_idat_identity_and_exiftool_validate() {
    let dir = tempfile::tempdir().unwrap();
    let png_path = dir.path().join("снимок PNG 1.png");
    std::fs::write(&png_path, generate_sample_png_bytes(48, 32)).unwrap();

    let idat_before = extract_png_idat_bytes(&png_path).unwrap();
    let idat_hash = blake3::hash(&idat_before);

    let patch = MetadataPatch {
        lat: FieldPatch::Set(-33.8688),
        lon: FieldPatch::Set(-151.2093),
        altitude_m: FieldPatch::Set(-18.75),
        heading_deg: FieldPatch::Set(142.5),
        heading_ref: FieldPatch::Set(HeadingRef::TrueNorth),
        sublocation: FieldPatch::Set("Harbour".into()),
        city: FieldPatch::Set("Sydney".into()),
        state: FieldPatch::Set("NSW".into()),
        country: FieldPatch::Set("Australia".into()),
        country_code: FieldPatch::Set("AU".into()),
        title: FieldPatch::Set("PNG Test Title".into()),
        caption: FieldPatch::Set("Lossless PNG metadata".into()),
        keywords_add: vec!["png".into(), "geo".into()],
        rating: FieldPatch::Set(5),
        foreign_keys_replace: Some(vec!["geonames:2147714".into()]),
        ..Default::default()
    };

    let rep = apply_metadata_batch(
        &[MetadataWriteJob {
            path: png_path.clone(),
            patch,
        }],
        &WritePolicy::default(),
        None,
    );
    assert_eq!(rep.succeeded, 1, "outcomes={:?}", rep.outcomes);
    assert!(!rep.outcomes[0].used_sidecar);

    // IDAT pixel payload MUST be byte-for-byte identical!
    let idat_after = extract_png_idat_bytes(&png_path).unwrap();
    assert_eq!(blake3::hash(&idat_after), idat_hash);

    // Read back via grs_core::read_photo_metadata and read_all_tags
    let rec = read_photo_metadata(&png_path).unwrap();
    assert_eq!(rec.format, PhotoFormat::Png);
    assert_eq!(rec.camera.width, Some(48));
    assert_eq!(rec.camera.height, Some(32));
    let geo = rec.geo.expect("PNG geo populated");
    assert!((geo.lat - (-33.8688)).abs() < 1e-5);
    assert!((geo.lon - (-151.2093)).abs() < 1e-5);
    assert!((geo.altitude_m.unwrap() - (-18.75)).abs() < 0.01);
    assert_eq!(rec.location.city.as_deref(), Some("Sydney"));
    assert_eq!(rec.editorial.foreign_keys, vec!["geonames:2147714"]);

    let tags = read_all_tags(&png_path).unwrap();
    assert!(tags.iter().any(|t| t.group == "GPS"));
    assert!(tags.iter().any(|t| t.group == "XMP"));

    // External ExifTool validation: 0 errors, 0 warnings, 0 minor!
    if let Some(json) = run_exiftool_json(&png_path, &["-all", "-validate"]) {
        let obj = &json[0];
        assert_eq!(obj["ExifTool:Validate"].as_str(), Some("0 0 0"), "{obj}");
        assert_eq!(obj["GPS:GPSLatitudeRef"].as_str(), Some("S"));
        assert_eq!(obj["GPS:GPSLongitudeRef"].as_str(), Some("W"));
        assert_eq!(obj["GPS:GPSAltitudeRef"].as_i64(), Some(1));
        assert!((obj["Composite:GPSLatitude"].as_f64().unwrap() - (-33.8688)).abs() < 1e-4);
        assert!((obj["Composite:GPSLongitude"].as_f64().unwrap() - (-151.2093)).abs() < 1e-4);
        assert!((obj["Composite:GPSAltitude"].as_f64().unwrap() - (-18.75)).abs() < 0.02);
        assert_eq!(obj["XMP-photoshop:City"].as_str(), Some("Sydney"));
        assert_eq!(obj["XMP-geosetter:ForeignKeys"].as_str(), Some("geonames:2147714"));
    }

    // Verify a second PNG update preserves IDAT and updates GPS cleanly
    write_png_metadata(
        &png_path,
        &MetadataPatch {
            lat: FieldPatch::Set(55.7558),
            lon: FieldPatch::Set(37.6173),
            altitude_m: FieldPatch::Set(140.0),
            ..Default::default()
        },
        &WritePolicy::default(),
    )
    .unwrap();
    assert_eq!(blake3::hash(&extract_png_idat_bytes(&png_path).unwrap()), idat_hash);
    let rec2 = read_photo_metadata(&png_path).unwrap();
    assert!((rec2.geo.as_ref().unwrap().lat - 55.7558).abs() < 1e-4);
}

/// Build a minimal valid ISO BMFF MP4 fixture (`ftyp` + `mdat` + `moov{mvhd, trak{tkhd}}`)
/// with valid `stco` offsets and 1920x1080 dimensions.
fn build_minimal_valid_mp4() -> Vec<u8> {
    fn mk_box(fcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut b = Vec::with_capacity(8 + payload.len());
        b.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        b.extend_from_slice(fcc);
        b.extend_from_slice(payload);
        b
    }

    // 1. ftyp box: isom, minor 512, compatible [isom, iso2, mp41]
    let mut ftyp_pay = Vec::new();
    ftyp_pay.extend_from_slice(b"isom");
    ftyp_pay.extend_from_slice(&512u32.to_be_bytes());
    ftyp_pay.extend_from_slice(b"isomiso2mp41");
    let ftyp = mk_box(b"ftyp", &ftyp_pay);

    // 2. mdat box with deterministic dummy media bytes
    let mdat_payload = vec![0x5Au8; 1024];
    let mdat = mk_box(b"mdat", &mdat_payload);

    // 3. mvhd (version 0, 100 bytes payload)
    let mut mvhd_pay = vec![0u8; 100];
    // creation_time = 2025-06-15 12:00:00 UTC in QuickTime epoch (1904 + unix)
    let qt_time: u32 = 2_082_844_800 + 1_749_988_800;
    mvhd_pay[4..8].copy_from_slice(&qt_time.to_be_bytes());
    mvhd_pay[8..12].copy_from_slice(&qt_time.to_be_bytes());
    mvhd_pay[12..16].copy_from_slice(&1000u32.to_be_bytes()); // timescale
    mvhd_pay[16..20].copy_from_slice(&5000u32.to_be_bytes()); // duration (5s)
    mvhd_pay[20..24].copy_from_slice(&0x0001_0000u32.to_be_bytes()); // rate 1.0
    mvhd_pay[24..26].copy_from_slice(&0x0100u16.to_be_bytes()); // volume 1.0
    // unity matrix at offset 36
    mvhd_pay[36..40].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    mvhd_pay[52..56].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    mvhd_pay[68..72].copy_from_slice(&0x4000_0000u32.to_be_bytes());
    mvhd_pay[96..100].copy_from_slice(&2u32.to_be_bytes()); // next_track_ID = 2
    let mvhd = mk_box(b"mvhd", &mvhd_pay);

    // 4. tkhd (version 0, 84 bytes payload) with 1920x1080 dimensions at offset 76..84
    let mut tkhd_pay = vec![0u8; 84];
    tkhd_pay[3] = 3; // flags: track enabled + in movie
    tkhd_pay[4..8].copy_from_slice(&qt_time.to_be_bytes());
    tkhd_pay[8..12].copy_from_slice(&qt_time.to_be_bytes());
    tkhd_pay[12..16].copy_from_slice(&1u32.to_be_bytes()); // track_ID = 1
    tkhd_pay[20..24].copy_from_slice(&5000u32.to_be_bytes()); // duration
    tkhd_pay[40..44].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    tkhd_pay[56..60].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    tkhd_pay[72..76].copy_from_slice(&0x4000_0000u32.to_be_bytes());
    tkhd_pay[76..80].copy_from_slice(&(1920u32 << 16).to_be_bytes());
    tkhd_pay[80..84].copy_from_slice(&(1080u32 << 16).to_be_bytes());
    let tkhd = mk_box(b"tkhd", &tkhd_pay);
    let trak = mk_box(b"trak", &tkhd);

    let mut moov_pay = Vec::new();
    moov_pay.extend_from_slice(&mvhd);
    moov_pay.extend_from_slice(&trak);
    let moov = mk_box(b"moov", &moov_pay);

    let mut out = Vec::new();
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&mdat);
    out.extend_from_slice(&moov);
    out
}

#[test]
fn test_mp4_zero_copy_gps_and_xmp_roundtrip_verified_with_exiftool() {
    let dir = tempfile::tempdir().unwrap();
    let mp4_path = dir.path().join("поездка клип.mp4");
    let orig_bytes = build_minimal_valid_mp4();
    std::fs::write(&mp4_path, &orig_bytes).unwrap();

    // Find mdat span in original bytes to assert 0% mdat mutation after write
    let mdat_pos = orig_bytes.windows(4).position(|w| w == b"mdat").unwrap() - 4;
    let mdat_slice_before = orig_bytes[mdat_pos..mdat_pos + 8 + 1024].to_vec();

    let patch = MetadataPatch {
        lat: FieldPatch::Set(48.8566),
        lon: FieldPatch::Set(2.3522),
        altitude_m: FieldPatch::Set(35.5),
        city: FieldPatch::Set("Paris".into()),
        country: FieldPatch::Set("France".into()),
        country_code: FieldPatch::Set("FR".into()),
        title: FieldPatch::Set("Eiffel Clip".into()),
        keywords_add: vec!["video".into(), "paris".into()],
        foreign_keys_replace: Some(vec!["geonames:2988507".into()]),
        ..Default::default()
    };

    let rep = apply_metadata_batch(
        &[MetadataWriteJob {
            path: mp4_path.clone(),
            patch,
        }],
        &WritePolicy::default(),
        None,
    );
    assert_eq!(rep.succeeded, 1, "outcomes={:?}", rep.outcomes);
    assert!(!rep.outcomes[0].used_sidecar);

    // Verify mdat bytes stayed at exact same offset and byte-for-byte identical
    let after_bytes = std::fs::read(&mp4_path).unwrap();
    assert_eq!(
        &after_bytes[mdat_pos..mdat_pos + 8 + 1024],
        mdat_slice_before.as_slice()
    );

    // Verify grs_core::read_photo_metadata reads GPS, dimensions, date, location, and ForeignKeys
    let rec = read_photo_metadata(&mp4_path).unwrap();
    assert_eq!(rec.format, PhotoFormat::Mp4);
    assert!(rec.format.is_video());
    assert_eq!(rec.camera.width, Some(1920));
    assert_eq!(rec.camera.height, Some(1080));
    let geo = rec.geo.expect("MP4 geo populated");
    assert!((geo.lat - 48.8566).abs() < 1e-4, "lat={}", geo.lat);
    assert!((geo.lon - 2.3522).abs() < 1e-4, "lon={}", geo.lon);
    assert!((geo.altitude_m.unwrap() - 35.5).abs() < 0.05);
    assert_eq!(rec.location.city.as_deref(), Some("Paris"));
    assert_eq!(rec.editorial.title.as_deref(), Some("Eiffel Clip"));
    assert_eq!(rec.editorial.foreign_keys, vec!["geonames:2988507"]);

    let all_tags = read_all_tags(&mp4_path).unwrap();
    assert!(all_tags.iter().any(|t| t.group == "GPS"));
    assert!(all_tags.iter().any(|t| t.group == "XMP"));

    // External ExifTool verification on MP4 GPS + XMP with strict `-validate` = `0 0 0`!
    if let Some(json) = run_exiftool_json(&mp4_path, &["-all", "-validate"]) {
        let obj = &json[0];
        assert_eq!(
            obj["ExifTool:Validate"].as_str(),
            Some("0 0 0"),
            "Expected MP4 ExifTool -validate = 0 0 0: {obj}"
        );
        assert!(
            obj.get("ExifTool:Error").is_none(),
            "ExifTool error on MP4: {obj}"
        );
        assert!(
            obj.get("ExifTool:Warning").is_none(),
            "ExifTool warning on MP4: {obj}"
        );
        assert!(
            (obj["Composite:GPSLatitude"].as_f64().unwrap() - 48.8566).abs() < 1e-3,
            "ExifTool Composite:GPSLatitude mismatch: {obj}"
        );
        assert!(
            (obj["Composite:GPSLongitude"].as_f64().unwrap() - 2.3522).abs() < 1e-3,
            "ExifTool Composite:GPSLongitude mismatch: {obj}"
        );
        assert_eq!(obj["XMP-photoshop:City"].as_str(), Some("Paris"));
        assert_eq!(obj["XMP-geosetter:ForeignKeys"].as_str(), Some("geonames:2988507"));
    }

    // Second MP4 write (Southern/Western hemisphere + negative altitude) verifies zero file bloat
    let len_after_1 = std::fs::metadata(&mp4_path).unwrap().len();
    let res2 = write_mp4_metadata(
        &mp4_path,
        &MetadataPatch {
            lat: FieldPatch::Set(-33.8688),
            lon: FieldPatch::Set(-151.2093),
            altitude_m: FieldPatch::Set(-42.5),
            ..Default::default()
        },
        &WritePolicy::default(),
    )
    .unwrap();
    assert!(res2.used_zero_copy_append);
    let len_after_2 = std::fs::metadata(&mp4_path).unwrap().len();
    assert!(
        len_after_2 <= len_after_1 + 128,
        "MP4 tail bloated across repeated writes: {len_after_1} -> {len_after_2}"
    );
    let rec2 = read_photo_metadata(&mp4_path).unwrap();
    let geo2 = rec2.geo.unwrap();
    assert!((geo2.lat - (-33.8688)).abs() < 1e-4);
    assert!((geo2.lon - (-151.2093)).abs() < 1e-4);
    assert!((geo2.altitude_m.unwrap() - (-42.5)).abs() < 0.05);
}

#[test]
fn test_tiff_embedded_xmp_and_bounded_raw_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let dng_path = dir.path().join("embedded_xmp.dng");

    let xmp_xml = crate::xmp::serialize_xmp(
        &crate::xmp::XmpData {
            lat: Some(35.6762),
            lon: Some(139.6503),
            location: crate::model::LocationInfo {
                city: Some("Tokyo".into()),
                ..Default::default()
            },
            ..Default::default()
        },
        0,
    )
    .unwrap();

    // Minimal Little-Endian TIFF with IFD0 tag 0x02BC (XMLPacket) + 8 MB trailing sensor strip
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&0x002Au16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());
    let xmp_off = (8 + 2 + 12 + 4) as u32;
    tiff.extend_from_slice(&1u16.to_le_bytes()); // 1 IFD0 entry
    tiff.extend_from_slice(&0x02BCu16.to_le_bytes()); // XMLPacket
    tiff.extend_from_slice(&1u16.to_le_bytes()); // BYTE
    tiff.extend_from_slice(&(xmp_xml.len() as u32).to_le_bytes());
    tiff.extend_from_slice(&xmp_off.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
    tiff.extend_from_slice(&xmp_xml);
    // Append 8 MB dummy sensor payload to verify bounded reader skips it!
    tiff.resize(tiff.len() + 8 * 1024 * 1024, 0xCC);
    std::fs::write(&dng_path, &tiff).unwrap();

    let rec = read_photo_metadata(&dng_path).unwrap();
    assert_eq!(rec.format, PhotoFormat::Dng);
    let geo = rec.geo.expect("DNG embedded XMP GPS parsed");
    assert!((geo.lat - 35.6762).abs() < 1e-4);
    assert!((geo.lon - 139.6503).abs() < 1e-4);
    assert_eq!(rec.location.city.as_deref(), Some("Tokyo"));
}

#[cfg(windows)]
#[test]
fn test_windows_preserves_both_ctime_and_mtime_across_all_writers() {
    use std::os::windows::fs::FileTimesExt;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    // Distinct historical CreationTime (2019-03-15) and LastWriteTime (2021-07-20)
    let ctime_orig = UNIX_EPOCH + Duration::from_secs(1_552_636_800);
    let mtime_orig = UNIX_EPOCH + Duration::from_secs(1_626_790_500);

    let set_both = |p: &Path| {
        let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
        let times = std::fs::FileTimes::new()
            .set_created(ctime_orig)
            .set_modified(mtime_orig);
        f.set_times(times).unwrap();
    };
    let assert_preserved = |label: &str, p: &Path| {
        let md = std::fs::metadata(p).unwrap();
        let ct = md.created().unwrap();
        let mt = md.modified().unwrap();
        let c_diff = ct
            .duration_since(ctime_orig)
            .or_else(|e| Ok::<_, ()>(e.duration()))
            .unwrap();
        let m_diff = mt
            .duration_since(mtime_orig)
            .or_else(|e| Ok::<_, ()>(e.duration()))
            .unwrap();
        assert!(
            c_diff <= Duration::from_secs(2),
            "{label}: CreationTime shifted by {c_diff:?} (expected {ctime_orig:?}, got {ct:?})"
        );
        assert!(
            m_diff <= Duration::from_secs(2),
            "{label}: LastWriteTime shifted by {m_diff:?} (expected {mtime_orig:?}, got {mt:?})"
        );
    };

    let dir = tempfile::tempdir().unwrap();
    let patch = MetadataPatch {
        lat: FieldPatch::Set(48.8566),
        lon: FieldPatch::Set(2.3522),
        city: FieldPatch::Set("Paris".into()),
        ..Default::default()
    };
    let default_policy = WritePolicy::default();
    assert!(default_policy.preserve_ctime);
    assert!(default_policy.preserve_mtime);

    // 1. JPEG atomic splice
    let jpg = dir.path().join("splice_ts.jpg");
    std::fs::write(&jpg, generate_sample_jpeg_bytes(64, 48)).unwrap();
    set_both(&jpg);
    write_jpeg_metadata(&jpg, &patch, &default_policy).unwrap();
    assert_preserved("JPEG splice", &jpg);

    // 2. JPEG InPlaceXmpIfFits (second write fits inside 2048B padding)
    let inplace_policy = WritePolicy {
        jpeg_mode: JpegWriteMode::InPlaceXmpIfFits,
        ..Default::default()
    };
    write_jpeg_metadata(
        &jpg,
        &MetadataPatch {
            city: FieldPatch::Set("Lyon".into()),
            ..Default::default()
        },
        &inplace_policy,
    )
    .unwrap();
    assert_preserved("JPEG in-place", &jpg);

    // 3. PNG atomic splice
    let png = dir.path().join("png_ts.png");
    let mut png_bytes = Vec::new();
    image::DynamicImage::new_rgb8(16, 16)
        .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .unwrap();
    std::fs::write(&png, &png_bytes).unwrap();
    set_both(&png);
    write_png_metadata(&png, &patch, &default_policy).unwrap();
    assert_preserved("PNG", &png);

    // 4. MP4 zero-copy append
    let mp4 = dir.path().join("video_ts.mp4");
    std::fs::write(&mp4, build_minimal_valid_mp4()).unwrap();
    set_both(&mp4);
    write_mp4_metadata(&mp4, &patch, &default_policy).unwrap();
    assert_preserved("MP4", &mp4);

    // 5. Existing XMP sidecar overwrite
    let xmp_path = dir.path().join("sidecar_ts.xmp");
    write_xmp_sidecar(&xmp_path, &XmpData::default()).unwrap();
    set_both(&xmp_path);
    write_xmp_sidecar(
        &xmp_path,
        &XmpData {
            lat: Some(55.7558),
            lon: Some(37.6173),
            ..Default::default()
        },
    )
    .unwrap();
    assert_preserved("XMP sidecar", &xmp_path);

    // 6. ExifTool write (if installed)
    if let Ok(pool) = ExifToolPool::auto(1) {
        let jpg_et = dir.path().join("exiftool_ts.jpg");
        std::fs::write(&jpg_et, generate_sample_jpeg_bytes(64, 48)).unwrap();
        set_both(&jpg_et);
        pool.apply_patch(&jpg_et, &patch, &default_policy).unwrap();
        assert_preserved("ExifTool", &jpg_et);
    }
    let _ = SystemTime::now();
}

#[test]
fn test_mp4_eof_size_zero_mdat_and_trailing_zero_pad() {
    fn mk_box(fcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut b = Vec::with_capacity(8 + payload.len());
        b.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        b.extend_from_slice(fcc);
        b.extend_from_slice(payload);
        b
    }

    // ftyp + moov (before mdat) + size32==0 mdat (extending to EOF) + wait: test separate trailing zeros too!
    let mut ftyp_pay = Vec::new();
    ftyp_pay.extend_from_slice(b"qt  ");
    ftyp_pay.extend_from_slice(&0u32.to_be_bytes());
    ftyp_pay.extend_from_slice(b"qt  ");
    let ftyp = mk_box(b"ftyp", &ftyp_pay);

    let mut mvhd_pay = vec![0u8; 100];
    mvhd_pay[12..16].copy_from_slice(&1000u32.to_be_bytes());
    let moov = mk_box(b"moov", &mk_box(b"mvhd", &mvhd_pay));

    // EOF-extending mdat (size32 == 0)
    let mut mdat_eof = Vec::new();
    mdat_eof.extend_from_slice(&0u32.to_be_bytes());
    mdat_eof.extend_from_slice(b"mdat");
    mdat_eof.extend_from_slice(&vec![0x77u8; 512]);

    let mut bytes = Vec::new();
    bytes.extend_from_slice(&ftyp);
    bytes.extend_from_slice(&moov);
    bytes.extend_from_slice(&mdat_eof);

    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("size_zero_mdat.mov");
    std::fs::write(&p, &bytes).unwrap();

    write_mp4_metadata(
        &p,
        &MetadataPatch {
            lat: FieldPatch::Set(27.9158),
            lon: FieldPatch::Set(34.3299),
            ..Default::default()
        },
        &WritePolicy::default(),
    )
    .unwrap();

    let rec = read_photo_metadata(&p).unwrap();
    let g = rec.geo.expect("size32==0 mdat video should retain readable moov & GPS");
    assert!((g.lat - 27.9158).abs() < 1e-4);
    assert!((g.lon - 34.3299).abs() < 1e-4);

    // Append 64 bytes of trailing zero padding and re-save: must trim zeros and keep GPS readable!
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(&[0u8; 64]).unwrap();
    }
    write_mp4_metadata(
        &p,
        &MetadataPatch {
            lat: FieldPatch::Set(55.7558),
            lon: FieldPatch::Set(37.6173),
            ..Default::default()
        },
        &WritePolicy::default(),
    )
    .unwrap();
    let rec2 = read_photo_metadata(&p).unwrap();
    let g2 = rec2.geo.expect("trailing zeros trimmed cleanly");
    assert!((g2.lat - 55.7558).abs() < 1e-4);
}

#[test]
fn test_mp4_preserves_mdir_meta_and_declines_fragmented_moof() {
    fn mk_box(fcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut b = Vec::with_capacity(8 + payload.len());
        b.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        b.extend_from_slice(fcc);
        b.extend_from_slice(payload);
        b
    }

    // 1. mdir preservation
    let mut ftyp_pay = Vec::new();
    ftyp_pay.extend_from_slice(b"isom");
    ftyp_pay.extend_from_slice(&512u32.to_be_bytes());
    ftyp_pay.extend_from_slice(b"isommp42");
    let ftyp = mk_box(b"ftyp", &ftyp_pay);
    let mdat = mk_box(b"mdat", &vec![0x11u8; 256]);
    let mut hdlr_pay = vec![0u8; 25];
    hdlr_pay[8..12].copy_from_slice(b"mdir");
    let ilst_marker = mk_box(b"\xa9too", &mk_box(b"data", b"\x00\x00\x00\x01\x00\x00\x00\x00GRS-TEST-MDIR"));
    let mut meta_pay = vec![0u8; 4]; // FullBox
    meta_pay.extend_from_slice(&mk_box(b"hdlr", &hdlr_pay));
    meta_pay.extend_from_slice(&mk_box(b"ilst", &ilst_marker));
    let mut moov_pay = mk_box(b"mvhd", &[0u8; 100]);
    moov_pay.extend_from_slice(&mk_box(b"meta", &meta_pay));
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&ftyp);
    bytes.extend_from_slice(&mdat);
    bytes.extend_from_slice(&mk_box(b"moov", &moov_pay));

    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("mdir.mp4");
    std::fs::write(&p, &bytes).unwrap();
    write_mp4_metadata(
        &p,
        &MetadataPatch {
            lat: FieldPatch::Set(48.8566),
            lon: FieldPatch::Set(2.3522),
            ..Default::default()
        },
        &WritePolicy::default(),
    )
    .unwrap();
    let after = std::fs::read(&p).unwrap();
    assert!(
        after.windows(b"GRS-TEST-MDIR".len()).any(|w| w == b"GRS-TEST-MDIR"),
        "Existing mdir moov/meta payload must survive GPS write!"
    );

    // 2. Fragmented MP4 (`moof`) declined cleanly so writer.rs routes to ExifTool fallback
    let mut frag = Vec::new();
    frag.extend_from_slice(&ftyp);
    frag.extend_from_slice(&mk_box(b"moov", &mk_box(b"mvhd", &[0u8; 100])));
    frag.extend_from_slice(&mk_box(b"moof", &[0u8; 16]));
    let fp = dir.path().join("frag.mp4");
    std::fs::write(&fp, &frag).unwrap();
    let err = write_mp4_metadata(
        &fp,
        &MetadataPatch {
            lat: FieldPatch::Set(1.0),
            lon: FieldPatch::Set(2.0),
            ..Default::default()
        },
        &WritePolicy::default(),
    )
    .unwrap_err();
    let failure = classify_write_error(&fp, PhotoFormat::Mp4, &err.to_string());
    assert_eq!(failure.kind, WriteErrorKind::UnsupportedVideoContainer);
}

#[test]
fn test_classify_write_error_variants() {
    let p = Path::new("clip.mp4");
    assert_eq!(
        classify_write_error(p, PhotoFormat::Mp4, "I/O error (os error 32) sharing violation").kind,
        WriteErrorKind::FileLocked
    );
    assert_eq!(
        classify_write_error(p, PhotoFormat::Mp4, "Access is denied (os error 5)").kind,
        WriteErrorKind::ReadOnly
    );
    assert_eq!(
        classify_write_error(p, PhotoFormat::Mp4, "ExifTool executable not found").kind,
        WriteErrorKind::ExifToolMissing
    );
    assert_eq!(
        classify_write_error(p, PhotoFormat::Mp4, "0 image files updated").kind,
        WriteErrorKind::ExifToolFailed
    );
    assert_eq!(
        classify_write_error(p, PhotoFormat::Mp4, "not enough space (os error 112)").kind,
        WriteErrorKind::DiskFull
    );
}

#[test]
fn test_camera_info_megapixels_and_effective_dimensions_and_v01_backcompat() {
    let mut cam = CameraInfo {
        width: Some(6000),
        height: Some(4000),
        orientation: 6,
        ..Default::default()
    };
    assert_eq!(cam.effective_dimensions(), Some((4000, 6000)));
    assert!((cam.megapixels().unwrap() - 24.0).abs() < 0.01);
    cam.orientation = 1;
    assert_eq!(cam.effective_dimensions(), Some((6000, 4000)));

    let skel = PhotoRecord::skeleton_from_stat(
        PathBuf::from("IMG_0001.JPG"),
        1234,
        100,
        Some(90),
        PhotoFormat::Jpeg,
    );
    assert!(!skel.metadata_loaded);
    assert_eq!(skel.ctime_ns, Some(90));

    // Legacy v0.1.0 JSON without `ctime_ns` and `metadata_loaded` must deserialize cleanly.
    let mut val = serde_json::to_value(&skel).unwrap();
    val.as_object_mut().unwrap().remove("ctime_ns");
    val.as_object_mut().unwrap().remove("metadata_loaded");
    let loaded: PhotoRecord = serde_json::from_value(val).unwrap();
    assert_eq!(loaded.ctime_ns, None);
    assert!(loaded.metadata_loaded);
}

#[test]
fn test_scanner_parse_taken_at_unix_ms_formats_and_non_ascii_safety() {
    use crate::scanner::parse_taken_at_unix_ms;
    assert_eq!(
        parse_taken_at_unix_ms("2025-07-15T20:20:30+0300", None),
        parse_taken_at_unix_ms("2025-07-15T20:20:30+03:00", None)
    );
    assert_eq!(
        parse_taken_at_unix_ms("2025:07:15 20:20:30+03:00", None),
        parse_taken_at_unix_ms("2025-07-15T17:20:30Z", None)
    );
    let ms_frac = parse_taken_at_unix_ms("2025:07:15 20:20:30.456", None).unwrap();
    let ms_base = parse_taken_at_unix_ms("2025:07:15 20:20:30", None).unwrap();
    assert_eq!(ms_frac - ms_base, 456);
    assert!(parse_taken_at_unix_ms("2025:07:15 20:20:30.123456+0300", None).is_some());
    // Must never panic on non-ASCII strings >= 25 bytes
    assert!(parse_taken_at_unix_ms("Дата съёмки неизвестна совсем", None).is_none());
}
