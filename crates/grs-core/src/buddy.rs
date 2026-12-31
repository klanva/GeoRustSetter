use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error::GrsResult;
use crate::exiftool_pool::ExifToolPool;
use crate::model::{FieldPatch, MetadataPatch, MetadataWriteJob, PhotoRecord, WritePolicy};
use crate::scanner::scan_directory;
use crate::writer::apply_metadata_batch;

/// Direction for synchronizing metadata across paired buddy files (e.g. RAW ↔ JPEG).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BuddySyncDirection {
    /// Copy metadata from `left` to `right` (or from RAW to JPEG when `left == right`).
    #[default]
    LeftToRight,
    /// Copy metadata from `right` to `left` (or from JPEG to RAW when `left == right`).
    RightToLeft,
    /// Fill whichever side is missing GPS/location/editorial metadata from the populated side.
    FillMissingBothWays,
}

/// Options governing [`sync_buddy_files`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuddySyncOptions {
    pub recursive: bool,
    /// Match by exact stem when `None`, or by first `N` characters (case-insensitive) when `Some(n)`.
    pub prefix_len: Option<usize>,
    /// When `true`, only pair files whose `taken_at_unix_ms` are within `max_taken_diff_secs`.
    pub require_same_taken_date: bool,
    /// Maximum timestamp difference in seconds when `require_same_taken_date` is enabled (default: 2s).
    pub max_taken_diff_secs: i64,
    pub direction: BuddySyncDirection,
    pub copy_geo: bool,
    pub copy_location: bool,
    pub copy_editorial: bool,
    pub dry_run: bool,
    pub write_policy: WritePolicy,
}

impl Default for BuddySyncOptions {
    fn default() -> Self {
        Self {
            recursive: false,
            prefix_len: None,
            require_same_taken_date: false,
            max_taken_diff_secs: 2,
            direction: BuddySyncDirection::LeftToRight,
            copy_geo: true,
            copy_location: true,
            copy_editorial: true,
            dry_run: false,
            write_policy: WritePolicy::default(),
        }
    }
}

/// Single matched RAW ↔ JPEG buddy pair outcome.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuddyPair {
    pub left: PathBuf,
    pub right: PathBuf,
    pub source: PathBuf,
    pub target: PathBuf,
    pub applied: bool,
    pub error: Option<String>,
}

/// Summary report returned by [`sync_buddy_files`].
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BuddySyncReport {
    pub scanned_left: usize,
    pub scanned_right: usize,
    pub pairs_matched: usize,
    pub files_updated: usize,
    pub files_failed: usize,
    pub elapsed_ms: u64,
    pub pairs: Vec<BuddyPair>,
}

/// Synchronize metadata across buddy photo pairs (e.g. RAW ↔ JPEG) in parallel.
///
/// - When `left != right`, pairs files from `left` directory with files from `right` directory.
/// - When `left == right`, automatically partitions RAW files (left) against non-RAW files (right)
///   within the same folder!
pub fn sync_buddy_files(
    left: &Path,
    right: &Path,
    opts: &BuddySyncOptions,
) -> GrsResult<BuddySyncReport> {
    sync_buddy_files_with_exiftool(left, right, opts, None)
}

/// Same as [`sync_buddy_files`], with an optional [`ExifToolPool`] for embedded RAW writes.
pub fn sync_buddy_files_with_exiftool(
    left: &Path,
    right: &Path,
    opts: &BuddySyncOptions,
    exiftool: Option<&ExifToolPool>,
) -> GrsResult<BuddySyncReport> {
    let started = Instant::now();

    let same_dir = same_path(left, right);
    let (left_records, right_records) = if same_dir {
        let all = scan_directory(left, opts.recursive, |_| {})?;
        let mut raws = Vec::new();
        let mut non_raws = Vec::new();
        for rec in all {
            if rec.format.is_raw() {
                raws.push(rec);
            } else {
                non_raws.push(rec);
            }
        }
        (raws, non_raws)
    } else {
        let l = scan_directory(left, opts.recursive, |_| {})?;
        let r = scan_directory(right, opts.recursive, |_| {})?;
        (l, r)
    };

    let scanned_left = left_records.len();
    let scanned_right = right_records.len();

    // Index right-side files by normalized stem or N-char prefix for O(1) pairing
    let mut right_index: HashMap<String, Vec<usize>> = HashMap::with_capacity(right_records.len());
    for (idx, rec) in right_records.iter().enumerate() {
        let key = match_key(&rec.path, opts.prefix_len);
        if !key.is_empty() {
            right_index.entry(key).or_default().push(idx);
        }
    }

    let mut matched_pairs: Vec<(usize, usize)> = Vec::new();
    for (li, lrec) in left_records.iter().enumerate() {
        let key = match_key(&lrec.path, opts.prefix_len);
        if let Some(candidates) = right_index.get(&key) {
            for &ri in candidates {
                let rrec = &right_records[ri];
                if lrec.path == rrec.path {
                    continue;
                }
                if opts.require_same_taken_date
                    && !taken_dates_compatible(lrec, rrec, opts.max_taken_diff_secs)
                {
                    continue;
                }
                matched_pairs.push((li, ri));
            }
        }
    }

    // When a RAW and a JPEG share the same directory and <stem>.xmp sidecar,
    // read the JPEG's embedded-only metadata in parallel via `rayon` so sidecar tags
    // are properly embedded into the JPEG without serial I/O bottlenecks!
    let embedded_overrides: HashMap<usize, PhotoRecord> = if same_dir {
        let mut jpeg_indices: Vec<usize> = matched_pairs
            .iter()
            .filter_map(|&(li, ri)| {
                let lrec = &left_records[li];
                let rrec = &right_records[ri];
                (lrec.format.is_raw()
                    && rrec.format.is_jpeg()
                    && lrec.has_sidecar_xmp
                    && lrec.sidecar_path == rrec.sidecar_path)
                    .then_some(ri)
            })
            .collect();
        jpeg_indices.sort_unstable();
        jpeg_indices.dedup();
        jpeg_indices
            .into_par_iter()
            .filter_map(|ri| {
                crate::scanner::read_photo_metadata_embedded_only(&right_records[ri].path)
                    .ok()
                    .map(|rec| (ri, rec))
            })
            .collect()
    } else {
        HashMap::new()
    };

    let mut pairs_meta: Vec<BuddyPair> = Vec::with_capacity(matched_pairs.len());
    let mut jobs: Vec<(usize, MetadataWriteJob)> = Vec::new();

    for (li, ri) in matched_pairs {
        let lrec = &left_records[li];
        let rrec = embedded_overrides.get(&ri).unwrap_or(&right_records[ri]);

        let (src, dst) = match opts.direction {
            BuddySyncDirection::LeftToRight => (lrec, rrec),
            BuddySyncDirection::RightToLeft => (rrec, lrec),
            BuddySyncDirection::FillMissingBothWays => {
                let l_score = metadata_richness(lrec);
                let r_score = metadata_richness(rrec);
                if l_score >= r_score {
                    (lrec, rrec)
                } else {
                    (rrec, lrec)
                }
            }
        };

        let patch = build_sync_patch(src, dst, opts);
        let pair_idx = pairs_meta.len();
        pairs_meta.push(BuddyPair {
            left: lrec.path.clone(),
            right: rrec.path.clone(),
            source: src.path.clone(),
            target: dst.path.clone(),
            applied: false,
            error: None,
        });

        if let Some(p) = patch {
            if !opts.dry_run {
                jobs.push((
                    pair_idx,
                    MetadataWriteJob {
                        path: dst.path.clone(),
                        patch: p,
                    },
                ));
            }
        }
    }

    let mut files_updated = 0usize;
    let mut files_failed = 0usize;

    if !jobs.is_empty() {
        let write_jobs: Vec<MetadataWriteJob> = jobs.iter().map(|(_, j)| j.clone()).collect();
        let batch = apply_metadata_batch(&write_jobs, &opts.write_policy, exiftool);
        for ((pair_idx, _), outcome) in jobs.into_iter().zip(batch.outcomes) {
            if let Some(err) = outcome.error {
                pairs_meta[pair_idx].error = Some(err);
                files_failed += 1;
            } else {
                pairs_meta[pair_idx].applied = true;
                files_updated += 1;
            }
        }
    }

    Ok(BuddySyncReport {
        scanned_left,
        scanned_right,
        pairs_matched: pairs_meta.len(),
        files_updated,
        files_failed,
        elapsed_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        pairs: pairs_meta,
    })
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

fn match_key(path: &Path, prefix_len: Option<usize>) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match prefix_len {
        Some(n) if n > 0 => stem.chars().take(n).collect(),
        _ => stem,
    }
}

fn taken_dates_compatible(a: &PhotoRecord, b: &PhotoRecord, max_diff_secs: i64) -> bool {
    match (a.taken_at_unix_ms, b.taken_at_unix_ms) {
        (Some(ta), Some(tb)) => (ta - tb).abs() <= max_diff_secs.saturating_mul(1000),
        _ => false,
    }
}

fn metadata_richness(rec: &PhotoRecord) -> usize {
    let mut score = 0;
    if let Some(g) = &rec.geo {
        score += 10;
        if g.altitude_m.is_some() {
            score += 2;
        }
        if g.heading_deg.is_some() {
            score += 2;
        }
    }
    if rec.location.city.is_some() {
        score += 2;
    }
    if rec.location.country.is_some() {
        score += 2;
    }
    if rec.location.sublocation.is_some() {
        score += 1;
    }
    if rec.editorial.title.is_some() {
        score += 1;
    }
    if rec.editorial.caption.is_some() {
        score += 1;
    }
    score += rec.editorial.keywords.len();
    score += rec.editorial.foreign_keys.len();
    score
}

fn build_sync_patch(
    src: &PhotoRecord,
    dst: &PhotoRecord,
    opts: &BuddySyncOptions,
) -> Option<MetadataPatch> {
    let mut patch = MetadataPatch::default();
    let mut changed = false;

    let only_fill_missing = opts.direction == BuddySyncDirection::FillMissingBothWays;

    if opts.copy_geo {
        if let Some(g) = &src.geo {
            if !only_fill_missing || dst.geo.is_none() {
                patch.lat = FieldPatch::Set(g.lat);
                patch.lon = FieldPatch::Set(g.lon);
                if let Some(alt) = g.altitude_m {
                    patch.altitude_m = FieldPatch::Set(alt);
                }
                if let Some(dir) = g.heading_deg {
                    patch.heading_deg = FieldPatch::Set(dir);
                }
                if let Some(r) = g.heading_ref {
                    patch.heading_ref = FieldPatch::Set(r);
                }
                if let Some(dlat) = g.dest_lat {
                    patch.dest_lat = FieldPatch::Set(dlat);
                }
                if let Some(dlon) = g.dest_lon {
                    patch.dest_lon = FieldPatch::Set(dlon);
                }
                changed = true;
            }
        }
    }

    if opts.copy_location {
        if let Some(v) = &src.location.sublocation {
            if !only_fill_missing || dst.location.sublocation.is_none() {
                patch.sublocation = FieldPatch::Set(v.clone());
                changed = true;
            }
        }
        if let Some(v) = &src.location.city {
            if !only_fill_missing || dst.location.city.is_none() {
                patch.city = FieldPatch::Set(v.clone());
                changed = true;
            }
        }
        if let Some(v) = &src.location.state {
            if !only_fill_missing || dst.location.state.is_none() {
                patch.state = FieldPatch::Set(v.clone());
                changed = true;
            }
        }
        if let Some(v) = &src.location.country {
            if !only_fill_missing || dst.location.country.is_none() {
                patch.country = FieldPatch::Set(v.clone());
                changed = true;
            }
        }
        if let Some(v) = &src.location.country_code {
            if !only_fill_missing || dst.location.country_code.is_none() {
                patch.country_code = FieldPatch::Set(v.clone());
                changed = true;
            }
        }
    }

    if opts.copy_editorial {
        if let Some(v) = &src.editorial.title {
            if !only_fill_missing || dst.editorial.title.is_none() {
                patch.title = FieldPatch::Set(v.clone());
                changed = true;
            }
        }
        if let Some(v) = &src.editorial.caption {
            if !only_fill_missing || dst.editorial.caption.is_none() {
                patch.caption = FieldPatch::Set(v.clone());
                changed = true;
            }
        }
        if let Some(v) = src.editorial.rating {
            if !only_fill_missing || dst.editorial.rating.is_none() {
                patch.rating = FieldPatch::Set(v);
                changed = true;
            }
        }
        if !src.editorial.keywords.is_empty()
            && (!only_fill_missing || dst.editorial.keywords.is_empty())
        {
            patch.keywords_replace = Some(src.editorial.keywords.clone());
            changed = true;
        }
        if !src.editorial.foreign_keys.is_empty()
            && (!only_fill_missing || dst.editorial.foreign_keys.is_empty())
        {
            patch.foreign_keys_add = src.editorial.foreign_keys.clone();
            changed = true;
        }
    }

    changed.then_some(patch)
}
