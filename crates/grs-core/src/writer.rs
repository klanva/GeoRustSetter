use std::path::Path;
use std::time::Instant;

use rayon::prelude::*;

use crate::error::{GrsError, GrsResult};
use crate::exiftool_pool::ExifToolPool;
use crate::jpeg_writer;
use crate::model::{
    sidecar_xmp_path, BatchWriteReport, FileWriteOutcome, JpegWriteMode, MetadataPatch,
    MetadataWriteJob, PhotoFormat, PhotoRecord, RawWriteMode, WritePolicy,
};
use crate::mp4_writer;
use crate::png_writer;
use crate::scanner::read_photo_metadata;
use crate::xmp::{self, validate_patch_coords, XmpData};

/// Apply a [`MetadataPatch`] in memory onto a [`PhotoRecord`] (useful for live UI preview & undo snapshots).
pub fn apply_patch_to_record(
    record: &mut PhotoRecord,
    patch: &MetadataPatch,
    policy: &WritePolicy,
) -> GrsResult<()> {
    let mut xmp_data = XmpData::from_photo_record(record);
    xmp_data.apply_patch(patch, policy.auto_add_location_to_keywords)?;

    record.geo = xmp_data.to_geo_point();
    record.location = xmp_data.location;
    record.editorial = xmp_data.editorial;
    if xmp_data.date_created.is_some() {
        record.taken_at = xmp_data.date_created;
    }
    patch.tz_offset.clone().apply_to(&mut record.tz_offset);
    if let Some(taken) = &record.taken_at {
        record.taken_at_unix_ms =
            crate::scanner::parse_taken_at_unix_ms(taken, record.tz_offset.as_deref());
    }
    Ok(())
}

/// Apply one [`MetadataWriteJob`] according to [`WritePolicy`].
pub fn apply_metadata_one(
    job: &MetadataWriteJob,
    policy: &WritePolicy,
    exiftool: Option<&ExifToolPool>,
) -> FileWriteOutcome {
    let started = Instant::now();
    let path = &job.path;

    let res = execute_write_one(path, &job.patch, policy, exiftool);
    let elapsed_us = started.elapsed().as_micros().min(u64::MAX as u128) as u64;

    match res {
        Ok((target_written, used_sidecar, bytes_written)) => FileWriteOutcome {
            path: path.clone(),
            target_written,
            used_sidecar,
            bytes_written,
            elapsed_us,
            error: None,
        },
        Err(e) => FileWriteOutcome {
            path: path.clone(),
            target_written: path.clone(),
            used_sidecar: false,
            bytes_written: 0,
            elapsed_us,
            error: Some(e.to_string()),
        },
    }
}

fn execute_write_one(
    path: &Path,
    patch: &MetadataPatch,
    policy: &WritePolicy,
    exiftool: Option<&ExifToolPool>,
) -> GrsResult<(std::path::PathBuf, bool, u64)> {
    validate_patch_coords(patch)?;

    let format = PhotoFormat::from_path(path)
        .ok_or_else(|| GrsError::UnsupportedFormat(path.display().to_string()))?;

    if format.is_jpeg() {
        match policy.jpeg_mode {
            JpegWriteMode::SurgicalSegmentSplice | JpegWriteMode::InPlaceXmpIfFits => {
                let res = jpeg_writer::write_jpeg_metadata(path, patch, policy)?;
                return Ok((path.to_path_buf(), false, res.bytes_written));
            }
            JpegWriteMode::ExifToolFallback => {
                let pool = exiftool.ok_or_else(|| {
                    GrsError::ExifTool(
                        "JpegWriteMode::ExifToolFallback requested without an ExifToolPool".into(),
                    )
                })?;
                pool.apply_patch(path, patch, policy)?;
                let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                return Ok((path.to_path_buf(), false, len));
            }
        }
    }

    if format.is_png() {
        if policy.jpeg_mode == JpegWriteMode::ExifToolFallback {
            if let Some(pool) = exiftool {
                pool.apply_patch(path, patch, policy)?;
                let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                return Ok((path.to_path_buf(), false, len));
            }
        }
        let res = png_writer::write_png_metadata(path, patch, policy)?;
        return Ok((path.to_path_buf(), false, res.bytes_written));
    }

    if format.is_video() {
        if policy.jpeg_mode == JpegWriteMode::ExifToolFallback {
            if let Some(pool) = exiftool {
                pool.apply_patch(path, patch, policy)?;
                let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                return Ok((path.to_path_buf(), false, len));
            }
        }
        match mp4_writer::write_mp4_metadata(path, patch, policy) {
            Ok(res) => return Ok((path.to_path_buf(), false, res.bytes_written)),
            Err(native_err) => {
                // Fragmented MP4 (moof/mvex/mfra), cmov, size32==0 >4GB, or unusual container:
                // cleanly fall back to persistent ExifTool when available!
                let should_fallback = matches!(
                    native_err,
                    GrsError::MalformedMetadata { .. } | GrsError::UnsupportedFormat(_)
                );
                if should_fallback {
                    if let Some(pool) = exiftool {
                        tracing::warn!(
                            path = %path.display(),
                            reason = %native_err,
                            "Native MP4 writer declined container; falling back to ExifTool"
                        );
                        pool.apply_patch(path, patch, policy)?;
                        let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                        return Ok((path.to_path_buf(), false, len));
                    }
                }
                return Err(native_err);
            }
        }
    }

    if !path.exists() {
        return Err(GrsError::Io {
            path: path.display().to_string(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "File does not exist"),
        });
    }

    // Proprietary RAWs, DNGs, TIFFs, HEIC/PNG/WebP
    let use_sidecar = if format.is_proprietary_raw() {
        policy.raw_mode == RawWriteMode::XmpSidecar
    } else if format == PhotoFormat::Dng {
        policy.dng_use_sidecar || policy.raw_mode == RawWriteMode::XmpSidecar
    } else {
        policy.raw_mode == RawWriteMode::XmpSidecar || exiftool.is_none()
    };

    if use_sidecar {
        let sidecar = sidecar_xmp_path(path);
        let mut xmp_data = if sidecar.exists() {
            xmp::read_xmp_sidecar(&sidecar).unwrap_or_default()
        } else {
            read_photo_metadata(path)
                .map(|rec| XmpData::from_photo_record(&rec))
                .unwrap_or_default()
        };
        xmp_data.apply_patch(patch, policy.auto_add_location_to_keywords)?;
        let bytes_written = xmp::write_xmp_sidecar_with_policy(
            &sidecar,
            &xmp_data,
            policy.preserve_ctime,
            policy.preserve_mtime,
        )?;
        Ok((sidecar, true, bytes_written))
    } else {
        let pool = exiftool.ok_or_else(|| {
            GrsError::ExifTool(
                "RawWriteMode::ExifToolEmbedded requested without an ExifToolPool".into(),
            )
        })?;
        pool.apply_patch(path, patch, policy)?;
        let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        Ok((path.to_path_buf(), false, len))
    }
}

/// Execute a batch of metadata write jobs in parallel across all logical CPU cores via `rayon`.
pub fn apply_metadata_batch(
    jobs: &[MetadataWriteJob],
    policy: &WritePolicy,
    exiftool: Option<&ExifToolPool>,
) -> BatchWriteReport {
    let started = Instant::now();
    let outcomes: Vec<FileWriteOutcome> = jobs
        .par_iter()
        .map(|job| apply_metadata_one(job, policy, exiftool))
        .collect();

    let total = outcomes.len();
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut total_bytes_written = 0u64;

    for o in &outcomes {
        if o.error.is_none() {
            succeeded += 1;
            total_bytes_written += o.bytes_written;
        } else {
            failed += 1;
        }
    }

    BatchWriteReport {
        total,
        succeeded,
        failed,
        total_bytes_written,
        wall_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        outcomes,
    }
}
