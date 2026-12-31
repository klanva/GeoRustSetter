use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use parking_lot::{Condvar, Mutex, RwLock};
use rayon::prelude::*;
use redb::Durability;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::cache::{
    compute_cache_key, file_stat_for_key, CacheHit, CacheKey, CacheStats, ThumbCache,
    DEFAULT_RAM_CACHE_BYTES,
};
use crate::decode::{
    decode_file_image_rgb8, decode_resize_orient_encode_jpeg, resize_orient_and_encode_jpeg_slice,
};
use crate::error::{Result, ThumbError};
use crate::extract::{
    extract_image_source_with_ffmpeg, extract_via_rawler, is_valid_passthrough_jpeg,
    read_full_jpeg_source, ExtractedImage, ExtractionStage,
};

/// Maximum number of freshly generated thumbnails committed in one `redb` batch transaction.
const PREWARM_COMMIT_CHUNK_SIZE: usize = 1024;

/// Target thumbnail/preview resolution profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThumbVariant {
    /// 320px max edge — fast grid tiles (Box AVX2 downsample, JPEG q82, IFD1 fast-path eligible).
    Grid,
    /// 640px max edge — high-DPI grid/filmstrip tiles (Bilinear AVX2 downsample, JPEG q85).
    Medium,
    /// 1920px max edge — razor-sharp lightbox preview (Lanczos3 AVX2 downsample, JPEG q88).
    Preview,
}

impl ThumbVariant {
    /// Target maximum dimension on the longest image edge in pixels.
    #[inline]
    pub const fn max_edge(self) -> u32 {
        match self {
            Self::Grid => 320,
            Self::Medium => 640,
            Self::Preview => 1920,
        }
    }

    /// Output JPEG encoding quality (1..=100).
    #[inline]
    pub const fn jpeg_quality(self) -> u8 {
        match self {
            Self::Grid => 82,
            Self::Medium => 85,
            Self::Preview => 88,
        }
    }

    /// Stable single-byte tag mixed into `blake3` cache keys.
    #[inline]
    pub const fn cache_tag(self) -> u8 {
        match self {
            Self::Grid => 1,
            Self::Medium => 2,
            Self::Preview => 3,
        }
    }
}

/// Exact origin of a returned thumbnail (cache tier or extraction stage).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThumbOrigin {
    CacheRam,
    CacheDisk,
    GeneratedIfd1,
    GeneratedRawPreview,
    GeneratedFullDecode,
}

/// Aggregate throughput and stage breakdown for a batch prewarm run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThumbStats {
    pub cache_hits_ram: usize,
    pub cache_hits_disk: usize,
    pub generated_ifd1: usize,
    pub generated_raw_preview: usize,
    pub generated_full_decode: usize,
    pub failed: usize,
    pub elapsed_ms: u64,
}

impl ThumbStats {
    /// Total successfully served or generated thumbnails.
    pub const fn succeeded(&self) -> usize {
        self.cache_hits_ram
            + self.cache_hits_disk
            + self.generated_ifd1
            + self.generated_raw_preview
            + self.generated_full_decode
    }
}

// ============================================================================
// Single-Flight In-Progress Deduplication (eliminates duplicate concurrent decodes)
// ============================================================================

enum FlightState {
    Pending,
    Ready(std::result::Result<Bytes, String>),
}

struct FlightSlot {
    state: Mutex<FlightState>,
    cvar: Condvar,
}

impl FlightSlot {
    fn new() -> Self {
        Self {
            state: Mutex::new(FlightState::Pending),
            cvar: Condvar::new(),
        }
    }
}

#[derive(Default)]
struct SingleFlight {
    in_flight: Mutex<HashMap<CacheKey, Arc<FlightSlot>>>,
}

enum FlightAcquire {
    Leader(FlightLeaderGuard),
    Waiter(Arc<FlightSlot>),
}

struct FlightLeaderGuard {
    table: Arc<SingleFlight>,
    key: CacheKey,
    slot: Arc<FlightSlot>,
    completed: bool,
}

impl FlightLeaderGuard {
    fn finish(mut self, outcome: std::result::Result<Bytes, String>) {
        self.completed = true;
        {
            let mut st = self.slot.state.lock();
            *st = FlightState::Ready(outcome);
        }
        self.table.in_flight.lock().remove(&self.key);
        self.slot.cvar.notify_all();
    }
}

impl Drop for FlightLeaderGuard {
    fn drop(&mut self) {
        if !self.completed {
            {
                let mut st = self.slot.state.lock();
                *st = FlightState::Ready(Err("in-flight thumbnail generation aborted".into()));
            }
            self.table.in_flight.lock().remove(&self.key);
            self.slot.cvar.notify_all();
        }
    }
}

impl SingleFlight {
    fn acquire(self: &Arc<Self>, key: CacheKey) -> FlightAcquire {
        let mut map = self.in_flight.lock();
        if let Some(existing) = map.get(&key) {
            return FlightAcquire::Waiter(Arc::clone(existing));
        }
        let slot = Arc::new(FlightSlot::new());
        map.insert(key, Arc::clone(&slot));
        FlightAcquire::Leader(FlightLeaderGuard {
            table: Arc::clone(self),
            key,
            slot,
            completed: false,
        })
    }
}

/// Multi-threaded SIMD thumbnail & RAW preview engine backed by a two-tier RAM + `redb` cache.
///
/// Cheaply cloneable (`Arc` internally) and safe to share across Tauri async URI handlers and
/// `rayon` worker pools without external locking. On-demand writes coalesce asynchronously into
/// batched `redb` transactions, and concurrent requests for the same `(path, variant)` are
/// deduplicated via single-flight coordination.
#[derive(Clone)]
pub struct ThumbEngine {
    cache: Arc<ThumbCache>,
    flights: Arc<SingleFlight>,
    ffmpeg_path: Arc<RwLock<Option<PathBuf>>>,
}

impl ThumbEngine {
    /// Open or create a persistent thumbnail engine backed by a `redb` file at `cache_path`
    /// with the default 128 MiB bounded RAM LRU tier.
    pub fn open(cache_path: &Path) -> Result<Self> {
        Self::open_with_ram_limit(cache_path, DEFAULT_RAM_CACHE_BYTES)
    }

    /// Open or create a persistent thumbnail engine with a custom RAM LRU byte limit.
    pub fn open_with_ram_limit(cache_path: &Path, max_ram_bytes: usize) -> Result<Self> {
        let cache = ThumbCache::open(cache_path, max_ram_bytes)?;
        Ok(Self {
            cache: Arc::new(cache),
            flights: Arc::new(SingleFlight::default()),
            ffmpeg_path: Arc::new(RwLock::new(None)),
        })
    }

    /// Create an ephemeral in-memory engine (no disk file, ideal for tests and one-shot CLI runs).
    pub fn in_memory() -> Result<Self> {
        Self::in_memory_with_ram_limit(DEFAULT_RAM_CACHE_BYTES)
    }

    /// Create an ephemeral in-memory engine with a custom RAM LRU byte limit.
    pub fn in_memory_with_ram_limit(max_ram_bytes: usize) -> Result<Self> {
        let cache = ThumbCache::in_memory(max_ram_bytes)?;
        Ok(Self {
            cache: Arc::new(cache),
            flights: Arc::new(SingleFlight::default()),
            ffmpeg_path: Arc::new(RwLock::new(None)),
        })
    }

    /// Configure (or clear) the `ffmpeg` executable used for MP4/MOV video frame extraction.
    pub fn set_ffmpeg_path(&self, path: Option<PathBuf>) {
        *self.ffmpeg_path.write() = path;
    }

    /// Return the currently configured `ffmpeg` executable, if any.
    pub fn ffmpeg_path(&self) -> Option<PathBuf> {
        self.ffmpeg_path.read().clone()
    }

    /// Fetch a cached JPEG thumbnail or generate, cache, and return it on demand.
    pub fn get_or_generate(&self, path: &Path, variant: ThumbVariant) -> Result<Bytes> {
        let (bytes, _origin) = self.get_or_generate_with_origin(path, variant)?;
        Ok(bytes)
    }

    /// Same as [`Self::get_or_generate`], also reporting which cache tier or extraction stage served it.
    pub fn get_or_generate_with_origin(
        &self,
        path: &Path,
        variant: ThumbVariant,
    ) -> Result<(Bytes, ThumbOrigin)> {
        let (file_size, mtime_ns) = file_stat_for_key(path)?;
        let key = compute_cache_key(path, file_size, mtime_ns, variant);

        if let Some(hit) = self.cache.get(&key)? {
            return Ok(match hit {
                CacheHit::Ram(b) => (b, ThumbOrigin::CacheRam),
                CacheHit::Disk(b) => (b, ThumbOrigin::CacheDisk),
            });
        }

        match self.flights.acquire(key) {
            FlightAcquire::Waiter(slot) => {
                let mut st = slot.state.lock();
                while matches!(*st, FlightState::Pending) {
                    slot.cvar.wait(&mut st);
                }
                match &*st {
                    FlightState::Ready(Ok(bytes)) => Ok((bytes.clone(), ThumbOrigin::CacheRam)),
                    FlightState::Ready(Err(reason)) => Err(ThumbError::Decode {
                        path: path.display().to_string(),
                        reason: reason.clone(),
                    }),
                    FlightState::Pending => unreachable!(),
                }
            }
            FlightAcquire::Leader(guard) => {
                // Re-check RAM/pending once after acquiring leadership (a prior leader always
                // populates RAM before releasing the in-flight slot) without double-counting misses.
                if let Some(bytes) = self.cache.peek_in_memory(&key) {
                    guard.finish(Ok(bytes.clone()));
                    return Ok((bytes, ThumbOrigin::CacheRam));
                }

                let ff = self.ffmpeg_path();
                match generate_uncached_with_ffmpeg(path, variant, ff.as_deref()) {
                    Ok((jpeg_bytes, stage)) => {
                        // Immediate RAM insert + non-blocking coalesced background redb persistence!
                        self.cache.enqueue_put(key, jpeg_bytes.clone());
                        guard.finish(Ok(jpeg_bytes.clone()));

                        let origin = match stage {
                            ExtractionStage::JpegIfd1 => ThumbOrigin::GeneratedIfd1,
                            ExtractionStage::RawPreview => ThumbOrigin::GeneratedRawPreview,
                            ExtractionStage::FullDecode => ThumbOrigin::GeneratedFullDecode,
                        };
                        Ok((jpeg_bytes, origin))
                    }
                    Err(err) => {
                        guard.finish(Err(err.to_string()));
                        Err(err)
                    }
                }
            }
        }
    }

    /// Prewarm thumbnails for `paths` across all logical CPU threads (`rayon`), using a hoisted
    /// MVCC `redb` read snapshot per chunk and committing freshly generated entries in batched
    /// transactions (amortized to 1 durable fsync for the entire batch!).
    ///
    /// Checks `cancel` cooperatively before each file; already-completed entries in the active
    /// chunk are still committed cleanly.
    pub fn prewarm_batch(
        &self,
        paths: &[PathBuf],
        variant: ThumbVariant,
        cancel: &AtomicBool,
        on_done: impl Fn(usize, usize) + Sync,
    ) -> ThumbStats {
        let start = Instant::now();
        let total = paths.len();

        // Ensure any previously enqueued background writes are visible to our hoisted snapshot.
        let _ = self.cache.flush();

        let hits_ram = AtomicUsize::new(0);
        let hits_disk = AtomicUsize::new(0);
        let gen_ifd1 = AtomicUsize::new(0);
        let gen_raw = AtomicUsize::new(0);
        let gen_full = AtomicUsize::new(0);
        let failed = AtomicUsize::new(0);
        let completed = AtomicUsize::new(0);

        let chunks: Vec<&[PathBuf]> = paths.chunks(PREWARM_COMMIT_CHUNK_SIZE).collect();
        let last_chunk_idx = chunks.len().saturating_sub(1);
        let mut has_unflushed_chunks = false;

        for (chunk_idx, chunk) in chunks.into_iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }

            // Hoist ONE MVCC ReadTransaction + ReadOnlyTable for the entire chunk!
            let snapshot = self.cache.open_disk_snapshot().ok();

            let to_commit: Vec<(CacheKey, Bytes)> = chunk
                .par_iter()
                .filter_map(|path| {
                    if cancel.load(Ordering::Relaxed) {
                        return None;
                    }

                    let (file_size, mtime_ns) = match file_stat_for_key(path) {
                        Ok(s) => s,
                        Err(_) => {
                            failed.fetch_add(1, Ordering::Relaxed);
                            let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
                            on_done(done, total);
                            return None;
                        }
                    };
                    let key = compute_cache_key(path, file_size, mtime_ns, variant);

                    let lookup = match snapshot.as_ref() {
                        Some(snap) => self.cache.get_with_snapshot(&key, snap),
                        None => self.cache.get(&key),
                    };

                    match lookup {
                        Ok(Some(CacheHit::Ram(_))) => {
                            hits_ram.fetch_add(1, Ordering::Relaxed);
                            let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
                            on_done(done, total);
                            return None;
                        }
                        Ok(Some(CacheHit::Disk(_))) => {
                            hits_disk.fetch_add(1, Ordering::Relaxed);
                            let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
                            on_done(done, total);
                            return None;
                        }
                        Ok(None) | Err(_) => {}
                    }

                    if cancel.load(Ordering::Relaxed) {
                        return None;
                    }

                    let ff = self.ffmpeg_path();
                    match generate_uncached_with_ffmpeg(path, variant, ff.as_deref()) {
                        Ok((bytes, stage)) => {
                            self.cache.put_ram_only(key, bytes.clone());
                            match stage {
                                ExtractionStage::JpegIfd1 => {
                                    gen_ifd1.fetch_add(1, Ordering::Relaxed);
                                }
                                ExtractionStage::RawPreview => {
                                    gen_raw.fetch_add(1, Ordering::Relaxed);
                                }
                                ExtractionStage::FullDecode => {
                                    gen_full.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                            let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
                            on_done(done, total);
                            Some((key, bytes))
                        }
                        Err(_) => {
                            failed.fetch_add(1, Ordering::Relaxed);
                            let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
                            on_done(done, total);
                            None
                        }
                    }
                })
                .collect();

            // Release read snapshot before committing write transaction.
            drop(snapshot);

            if !to_commit.is_empty() {
                let is_final = chunk_idx == last_chunk_idx || cancel.load(Ordering::Relaxed);
                let durability = if is_final {
                    Durability::Immediate
                } else {
                    Durability::None
                };
                if let Err(err) = self
                    .cache
                    .put_disk_batch_with_durability(&to_commit, durability)
                {
                    warn!(count = to_commit.len(), error = %err, "Failed to commit prewarm thumbnail batch");
                } else {
                    has_unflushed_chunks = !is_final;
                }
            }
        }

        // If earlier chunks committed with Durability::None and the final chunk was empty or
        // skipped on cancellation, seal all prior commits with ONE durable checkpoint.
        if has_unflushed_chunks {
            if let Err(err) = self
                .cache
                .put_disk_batch_with_durability(&[], Durability::Immediate)
            {
                warn!(error = %err, "Failed to seal prewarm durability checkpoint");
            }
        }

        ThumbStats {
            cache_hits_ram: hits_ram.load(Ordering::Relaxed),
            cache_hits_disk: hits_disk.load(Ordering::Relaxed),
            generated_ifd1: gen_ifd1.load(Ordering::Relaxed),
            generated_raw_preview: gen_raw.load(Ordering::Relaxed),
            generated_full_decode: gen_full.load(Ordering::Relaxed),
            failed: failed.load(Ordering::Relaxed),
            elapsed_ms: start.elapsed().as_millis() as u64,
        }
    }

    /// Synchronously flush all queued background on-demand cache writes durably to `redb`.
    pub fn flush(&self) -> Result<()> {
        self.cache.flush()
    }

    /// Clear all cached thumbnails from both RAM LRU and persistent `redb`.
    pub fn clear_cache(&self) -> Result<()> {
        self.cache.clear()
    }

    /// Return current RAM + disk cache statistics (flushing any pending writes first).
    pub fn cache_stats(&self) -> CacheStats {
        self.cache.stats()
    }
}

/// Execute the full multi-stage extract -> SIMD decode -> AVX2 resize -> orient -> encode pipeline.
pub fn generate_uncached(path: &Path, variant: ThumbVariant) -> Result<(Bytes, ExtractionStage)> {
    generate_uncached_with_ffmpeg(path, variant, None)
}

/// Same as [`generate_uncached`], with an optional `ffmpeg` executable for video frame extraction.
pub fn generate_uncached_with_ffmpeg(
    path: &Path,
    variant: ThumbVariant,
    ffmpeg_path: Option<&Path>,
) -> Result<(Bytes, ExtractionStage)> {
    let extracted = extract_image_source_with_ffmpeg(path, variant, ffmpeg_path)?;
    let stage = extracted.stage();

    match extracted {
        ExtractedImage::Jpeg {
            bytes,
            orientation,
            stage: ExtractionStage::JpegIfd1,
        } => {
            // Fast zero-copy IFD1 pass-through when already upright and within target bounds!
            if orientation <= 1 {
                if let Some(trimmed) = is_valid_passthrough_jpeg(&bytes, variant.max_edge()) {
                    let out = if trimmed.len() == bytes.len() {
                        Bytes::from(bytes)
                    } else {
                        Bytes::copy_from_slice(trimmed)
                    };
                    return Ok((out, ExtractionStage::JpegIfd1));
                }
            }

            // Decode IFD1 thumbnail (needs resize or orientation); if IFD1 payload is malformed,
            // fall back cleanly to Stage 3 full JPEG!
            match decode_resize_orient_encode_jpeg(&bytes, orientation, variant, path) {
                Ok(encoded) => Ok((encoded, ExtractionStage::JpegIfd1)),
                Err(_) => {
                    let (full_src, full_orient) = read_full_jpeg_source(path)?;
                    let encoded = decode_resize_orient_encode_jpeg(
                        full_src.as_bytes(),
                        full_orient,
                        variant,
                        path,
                    )?;
                    Ok((encoded, ExtractionStage::FullDecode))
                }
            }
        }
        ExtractedImage::Jpeg {
            bytes,
            orientation,
            stage: ExtractionStage::RawPreview,
        } => match decode_resize_orient_encode_jpeg(&bytes, orientation, variant, path) {
            Ok(encoded) => Ok((encoded, ExtractionStage::RawPreview)),
            Err(first_err) => {
                // If an embedded RAW preview JPEG was truncated/corrupted, try rawler fallback.
                if let Ok(ExtractedImage::Rgb8 {
                    width,
                    height,
                    pixels,
                    orientation: raw_orient,
                    stage: raw_stage,
                }) = extract_via_rawler(path, variant)
                {
                    let encoded = resize_orient_and_encode_jpeg_slice(
                        width,
                        height,
                        width,
                        height,
                        &pixels,
                        raw_orient,
                        variant,
                        path,
                    )?;
                    return Ok((encoded, raw_stage));
                }
                Err(first_err)
            }
        },
        ExtractedImage::Jpeg {
            bytes,
            orientation,
            stage,
        } => {
            let encoded = decode_resize_orient_encode_jpeg(&bytes, orientation, variant, path)?;
            Ok((encoded, stage))
        }
        ExtractedImage::JpegMmap {
            mmap,
            orientation,
            stage,
        } => {
            let encoded = decode_resize_orient_encode_jpeg(&mmap, orientation, variant, path)?;
            // `mmap` drops immediately here, releasing the OS file mapping handle before returning.
            Ok((encoded, stage))
        }
        ExtractedImage::Rgb8 {
            width,
            height,
            pixels,
            orientation,
            stage,
        } => {
            let encoded = resize_orient_and_encode_jpeg_slice(
                width,
                height,
                width,
                height,
                &pixels,
                orientation,
                variant,
                path,
            )?;
            Ok((encoded, stage))
        }
        ExtractedImage::FileFallback { orientation, .. } => {
            let decoded = decode_file_image_rgb8(path)?;
            let encoded = resize_orient_and_encode_jpeg_slice(
                decoded.width,
                decoded.height,
                decoded.orig_width,
                decoded.orig_height,
                &decoded.pixels,
                orientation,
                variant,
                path,
            )?;
            Ok((encoded, stage))
        }
    }
}
