use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use grs_thumb::{ThumbEngine, ThumbVariant};

/// Maximum number of grid thumbnails held in GPU memory (true LRU).
pub const MAX_GRID_GPU_TEXTURES: usize = 512;
/// Maximum number of full-resolution lightbox previews held in GPU memory (true LRU).
pub const MAX_PREVIEW_GPU_TEXTURES: usize = 8;
/// Maximum GPU texture uploads performed per UI frame to keep frame pacing smooth.
const MAX_UPLOADS_PER_FRAME: usize = 24;

/// Scheduling priority tier for thumbnail decoding (lower numeric value = higher priority).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThumbPriority {
    Preview = 0,
    VisibleGrid = 1,
    Prefetch = 2,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TexKey {
    path: PathBuf,
    variant: u8,
}

struct DecodedThumb {
    key: TexKey,
    folder_epoch: u64,
    image: Option<ColorImage>,
}

struct QueuedJob {
    key: TexKey,
    variant: ThumbVariant,
    priority: ThumbPriority,
    folder_epoch: u64,
    seq: u64,
}

struct QueueState {
    pending: Vec<QueuedJob>,
    in_flight: HashSet<TexKey>,
    active_workers: usize,
    folder_epoch: u64,
    next_seq: u64,
    shutdown: bool,
    engine: Arc<ThumbEngine>,
    ctx: Option<Context>,
}

struct SchedulerShared {
    state: Mutex<QueueState>,
    cvar: Condvar,
    tx: Sender<DecodedThumb>,
}

/// Dedicated bounded thumbnail decode worker pool separate from Rayon metadata scanning.
pub struct ThumbScheduler {
    shared: Arc<SchedulerShared>,
    workers: Vec<JoinHandle<()>>,
}

impl ThumbScheduler {
    fn new(engine: Arc<ThumbEngine>, tx: Sender<DecodedThumb>) -> Self {
        let cpus = thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let worker_count = (cpus / 2).clamp(2, 6);

        let shared = Arc::new(SchedulerShared {
            state: Mutex::new(QueueState {
                pending: Vec::new(),
                in_flight: HashSet::new(),
                active_workers: 0,
                folder_epoch: 0,
                next_seq: 0,
                shutdown: false,
                engine,
                ctx: None,
            }),
            cvar: Condvar::new(),
            tx,
        });

        let mut workers = Vec::with_capacity(worker_count);
        for idx in 0..worker_count {
            let shared_ref = Arc::clone(&shared);
            let handle = thread::Builder::new()
                .name(format!("grs-thumb-worker-{idx}"))
                .spawn(move || worker_loop(shared_ref))
                .expect("spawn thumbnail worker thread");
            workers.push(handle);
        }

        Self { shared, workers }
    }

    fn enqueue(
        &self,
        ctx: &Context,
        key: TexKey,
        variant: ThumbVariant,
        priority: ThumbPriority,
    ) {
        let mut st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.ctx.is_none() {
            st.ctx = Some(ctx.clone());
        }
        if st.in_flight.contains(&key) {
            return;
        }
        if let Some(idx) = st.pending.iter().position(|j| j.key == key) {
            if priority < st.pending[idx].priority {
                st.next_seq = st.next_seq.wrapping_add(1);
                let seq = st.next_seq;
                let epoch = st.folder_epoch;
                st.pending[idx].priority = priority;
                st.pending[idx].seq = seq;
                st.pending[idx].folder_epoch = epoch;
            }
            return;
        }
        st.next_seq = st.next_seq.wrapping_add(1);
        let epoch = st.folder_epoch;
        let seq = st.next_seq;
        st.pending.push(QueuedJob {
            key,
            variant,
            priority,
            folder_epoch: epoch,
            seq,
        });
        self.shared.cvar.notify_one();
    }

    fn bump_folder_epoch(&self) -> u64 {
        let mut st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        st.folder_epoch = st.folder_epoch.wrapping_add(1);
        st.pending.clear();
        st.folder_epoch
    }

    fn folder_epoch(&self) -> u64 {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .folder_epoch
    }

    #[allow(dead_code)]
    fn pending_count(&self) -> usize {
        let st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pending.len() + st.in_flight.len()
    }

    fn sync_visible_window(
        &self,
        ctx: &Context,
        visible: &[PathBuf],
        prefetch: &[PathBuf],
        variant: ThumbVariant,
        skip_key: impl Fn(&TexKey) -> bool,
    ) {
        let tag = variant.cache_tag();
        let vis_set: HashSet<&Path> = visible.iter().map(PathBuf::as_path).collect();
        let pref_set: HashSet<&Path> = prefetch.iter().map(PathBuf::as_path).collect();

        let mut st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.ctx.is_none() {
            st.ctx = Some(ctx.clone());
        }
        let epoch = st.folder_epoch;

        // Drop stale queued non-preview jobs that scrolled outside the active window.
        st.pending.retain(|job| {
            if job.priority == ThumbPriority::Preview || job.key.variant != tag {
                return true;
            }
            let p = job.key.path.as_path();
            vis_set.contains(p) || pref_set.contains(p)
        });

        // Upgrade queued items that are now visible.
        for job in &mut st.pending {
            if job.key.variant == tag && vis_set.contains(job.key.path.as_path()) {
                job.priority = ThumbPriority::VisibleGrid;
            }
        }

        // Enqueue missing visible items first, then prefetch items.
        for (paths, priority) in [
            (visible, ThumbPriority::VisibleGrid),
            (prefetch, ThumbPriority::Prefetch),
        ] {
            for path in paths {
                let key = TexKey {
                    path: path.clone(),
                    variant: tag,
                };
                if skip_key(&key)
                    || st.in_flight.contains(&key)
                    || st.pending.iter().any(|j| j.key == key)
                {
                    continue;
                }
                st.next_seq = st.next_seq.wrapping_add(1);
                let seq = st.next_seq;
                st.pending.push(QueuedJob {
                    key,
                    variant,
                    priority,
                    folder_epoch: epoch,
                    seq,
                });
            }
        }

        if !st.pending.is_empty() {
            self.shared.cvar.notify_all();
        }
    }

    fn invalidate_path(&self, path: &Path) {
        let mut st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pending.retain(|j| j.key.path != path);
    }

    /// Swap the underlying `ThumbEngine`, wait briefly for in-flight workers to release the old
    /// `Arc<ThumbEngine>` so Windows closes the `thumbs.redb` file handle deterministically, and
    /// return the epoch active after the swap.
    fn swap_engine_and_drain(&self, new_engine: Arc<ThumbEngine>) -> u64 {
        let deadline = Instant::now() + Duration::from_secs(12);
        let mut st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        st.folder_epoch = st.folder_epoch.wrapping_add(1);
        st.pending.clear();
        st.engine = new_engine;
        while st.active_workers > 0 {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (guard, timeout) = self
                .shared
                .cvar
                .wait_timeout(st, deadline - now)
                .unwrap_or_else(|e| e.into_inner());
            st = guard;
            if timeout.timed_out() {
                break;
            }
        }
        st.folder_epoch
    }
}

impl Drop for ThumbScheduler {
    fn drop(&mut self) {
        {
            let mut st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            st.shutdown = true;
            st.pending.clear();
            self.shared.cvar.notify_all();
        }
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

fn pop_next_job(pending: &mut Vec<QueuedJob>) -> Option<QueuedJob> {
    if pending.is_empty() {
        return None;
    }
    let best_idx = pending
        .iter()
        .enumerate()
        .min_by_key(|(_, j)| (j.priority, std::cmp::Reverse(j.seq)))
        .map(|(idx, _)| idx)?;
    Some(pending.swap_remove(best_idx))
}

fn worker_loop(shared: Arc<SchedulerShared>) {
    loop {
        let (job, engine, ctx) = {
            let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if st.shutdown {
                    return;
                }
                if let Some(job) = pop_next_job(&mut st.pending) {
                    if job.folder_epoch != st.folder_epoch {
                        continue;
                    }
                    st.in_flight.insert(job.key.clone());
                    st.active_workers += 1;
                    break (job, Arc::clone(&st.engine), st.ctx.clone());
                }
                st = shared.cvar.wait(st).unwrap_or_else(|e| e.into_inner());
            }
        };

        let decoded = engine
            .get_or_generate(&job.key.path, job.variant)
            .ok()
            .and_then(|bytes| decode_jpeg_to_color_image(&bytes));

        // Drop our Arc<ThumbEngine> BEFORE notifying drain waiters so the Windows
        // `thumbs.redb` file handle is guaranteed closed before unlink.
        drop(engine);

        let send_result = {
            let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            st.in_flight.remove(&job.key);
            st.active_workers = st.active_workers.saturating_sub(1);
            let still_current = job.folder_epoch == st.folder_epoch;
            if st.active_workers == 0 {
                shared.cvar.notify_all();
            }
            still_current
        };

        if send_result {
            let _ = shared.tx.send(DecodedThumb {
                key: job.key,
                folder_epoch: job.folder_epoch,
                image: decoded,
            });
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        }
    }
}

/// Generation-stamped O(1) amortized LRU texture cache.
struct LruTextureCache<V> {
    map: HashMap<TexKey, (V, u64)>,
    order: VecDeque<(TexKey, u64)>,
    cap: usize,
    clock: u64,
}

impl<V> LruTextureCache<V> {
    fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            cap,
            clock: 0,
        }
    }

    #[inline]
    fn contains(&self, key: &TexKey) -> bool {
        self.map.contains_key(key)
    }

    fn get_and_touch(&mut self, key: &TexKey) -> Option<&V> {
        if !self.map.contains_key(key) {
            return None;
        }
        self.clock = self.clock.wrapping_add(1);
        let gen = self.clock;
        if let Some(entry) = self.map.get_mut(key) {
            entry.1 = gen;
        }
        self.order.push_back((key.clone(), gen));
        if self.order.len() > self.map.len().saturating_mul(4).saturating_add(128) {
            let map = &self.map;
            self.order
                .retain(|(k, g)| map.get(k).is_some_and(|(_, cur)| cur == g));
        }
        self.map.get(key).map(|(v, _)| v)
    }

    fn insert(&mut self, key: TexKey, value: V) {
        self.clock = self.clock.wrapping_add(1);
        let gen = self.clock;
        self.map.insert(key.clone(), (value, gen));
        self.order.push_back((key, gen));

        while self.map.len() > self.cap {
            let Some((old_key, old_gen)) = self.order.pop_front() else {
                break;
            };
            let is_live = self
                .map
                .get(&old_key)
                .is_some_and(|(_, cur_gen)| *cur_gen == old_gen);
            if is_live {
                self.map.remove(&old_key);
            }
        }
    }

    fn remove_path(&mut self, path: &Path) {
        self.map.retain(|k, _| k.path != path);
        self.order.retain(|(k, _)| k.path != path);
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    #[inline]
    fn len(&self) -> usize {
        self.map.len()
    }
}

/// Non-blocking true-LRU GPU texture manager fed by a dedicated priority-aware `ThumbScheduler`.
pub struct ThumbTextureManager {
    engine: Arc<ThumbEngine>,
    scheduler: ThumbScheduler,
    rx: Receiver<DecodedThumb>,
    grid_textures: LruTextureCache<TextureHandle>,
    preview_textures: LruTextureCache<TextureHandle>,
    failed: HashSet<TexKey>,
}

impl ThumbTextureManager {
    pub fn new(engine: Arc<ThumbEngine>) -> Self {
        let (tx, rx) = mpsc::channel();
        let scheduler = ThumbScheduler::new(Arc::clone(&engine), tx);
        Self {
            engine,
            scheduler,
            rx,
            grid_textures: LruTextureCache::new(MAX_GRID_GPU_TEXTURES),
            preview_textures: LruTextureCache::new(MAX_PREVIEW_GPU_TEXTURES),
            failed: HashSet::new(),
        }
    }

    pub fn engine(&self) -> &Arc<ThumbEngine> {
        &self.engine
    }

    /// Drain newly decoded thumbnails from background workers and upload them to GPU textures.
    pub fn poll_uploads(&mut self, ctx: &Context) {
        let current_epoch = self.scheduler.folder_epoch();
        let mut uploaded = 0usize;
        while uploaded < MAX_UPLOADS_PER_FRAME {
            let Ok(item) = self.rx.try_recv() else {
                break;
            };
            if item.folder_epoch != current_epoch {
                continue;
            }
            if let Some(color_img) = item.image {
                let name = format!("grs-tex:{}:{}", item.key.variant, item.key.path.display());
                let handle = ctx.load_texture(name, color_img, TextureOptions::LINEAR);
                if item.key.variant == ThumbVariant::Preview.cache_tag() {
                    self.preview_textures.insert(item.key, handle);
                } else {
                    self.grid_textures.insert(item.key, handle);
                }
                uploaded += 1;
            } else {
                self.failed.insert(item.key);
            }
        }
    }

    /// Return a cached GPU texture (updating LRU recency) or enqueue an async decode.
    pub fn get_or_request(
        &mut self,
        ctx: &Context,
        path: &Path,
        variant: ThumbVariant,
    ) -> Option<&TextureHandle> {
        let priority = if variant == ThumbVariant::Preview {
            ThumbPriority::Preview
        } else {
            ThumbPriority::VisibleGrid
        };
        self.get_or_request_with_priority(ctx, path, variant, priority)
    }

    /// Return a cached GPU texture (updating LRU recency) or enqueue an async decode with explicit priority.
    pub fn get_or_request_with_priority(
        &mut self,
        ctx: &Context,
        path: &Path,
        variant: ThumbVariant,
        priority: ThumbPriority,
    ) -> Option<&TextureHandle> {
        let key = TexKey {
            path: path.to_path_buf(),
            variant: variant.cache_tag(),
        };
        let is_preview = variant == ThumbVariant::Preview;
        let has = if is_preview {
            self.preview_textures.contains(&key)
        } else {
            self.grid_textures.contains(&key)
        };
        if has {
            return if is_preview {
                self.preview_textures.get_and_touch(&key)
            } else {
                self.grid_textures.get_and_touch(&key)
            };
        }
        if !self.failed.contains(&key) {
            self.scheduler.enqueue(ctx, key, variant, priority);
        }
        None
    }

    /// Cancel all queued decodes from the previous folder and advance `folder_epoch`.
    pub fn bump_folder_epoch(&mut self) -> u64 {
        self.failed.clear();
        self.scheduler.bump_folder_epoch()
    }

    #[allow(dead_code)]
    pub fn folder_epoch(&self) -> u64 {
        self.scheduler.folder_epoch()
    }

    /// Align the scheduler queue with the currently visible viewport window and prefetch margin.
    pub fn sync_visible_window(
        &mut self,
        ctx: &Context,
        visible: &[PathBuf],
        prefetch: &[PathBuf],
        variant: ThumbVariant,
    ) {
        let grid = &self.grid_textures;
        let preview = &self.preview_textures;
        let failed = &self.failed;
        self.scheduler
            .sync_visible_window(ctx, visible, prefetch, variant, |key| {
                grid.contains(key) || preview.contains(key) || failed.contains(key)
            });
    }

    /// Evict all cached GPU variants and failure markers for `path` (e.g., after file write/rotate).
    pub fn invalidate_path(&mut self, path: &Path) {
        self.grid_textures.remove_path(path);
        self.preview_textures.remove_path(path);
        self.failed.retain(|k| k.path != path);
        self.scheduler.invalidate_path(path);
    }

    /// Alias for [`Self::invalidate_path`].
    #[allow(dead_code)]
    pub fn evict_path(&mut self, path: &Path) {
        self.invalidate_path(path);
    }

    /// Total GPU textures currently retained across grid and preview LRU caches.
    pub fn cached_count(&self) -> usize {
        self.grid_textures.len() + self.preview_textures.len()
    }

    #[allow(dead_code)]
    pub fn grid_cached_count(&self) -> usize {
        self.grid_textures.len()
    }

    #[allow(dead_code)]
    pub fn pending_count(&self) -> usize {
        self.scheduler.pending_count()
    }

    /// Clear all cached GPU textures and failure markers (does not touch disk cache).
    pub fn clear_gpu(&mut self) {
        self.grid_textures.clear();
        self.preview_textures.clear();
        self.failed.clear();
    }

    /// Replace the active `ThumbEngine` cleanly, waiting for worker threads to release the old handle.
    #[allow(dead_code)]
    pub fn set_engine(&mut self, new_engine: Arc<ThumbEngine>) {
        self.clear_gpu();
        self.scheduler.swap_engine_and_drain(Arc::clone(&new_engine));
        self.engine = new_engine;
    }

    /// Reopen the thumbnail engine at `cache_path` (or in-memory when `None`), deterministically
    /// releasing the previous Windows `thumbs.redb` file handle first.
    #[allow(dead_code)]
    pub fn reopen_engine(&mut self, cache_path: Option<PathBuf>) -> grs_thumb::Result<()> {
        let placeholder = Arc::new(ThumbEngine::in_memory()?);
        self.clear_gpu();
        self.scheduler
            .swap_engine_and_drain(Arc::clone(&placeholder));
        self.engine = placeholder;
        // Drain stale decoded messages produced by the old engine.
        while self.rx.try_recv().is_ok() {}

        let next = match cache_path {
            Some(p) => Arc::new(ThumbEngine::open(&p)?),
            None => Arc::new(ThumbEngine::in_memory()?),
        };
        self.scheduler.swap_engine_and_drain(Arc::clone(&next));
        self.engine = next;
        Ok(())
    }

    /// Release the Windows `thumbs.redb` file handle, delete `cache_path` from disk if provided,
    /// and reopen a fresh empty engine.
    pub fn wipe_disk_and_reopen(&mut self, cache_path: Option<PathBuf>) -> grs_thumb::Result<()> {
        let placeholder = Arc::new(ThumbEngine::in_memory()?);
        self.clear_gpu();
        self.scheduler
            .swap_engine_and_drain(Arc::clone(&placeholder));
        self.engine = placeholder;
        while self.rx.try_recv().is_ok() {}

        if let Some(ref p) = cache_path {
            remove_file_with_retry(p)?;
        }

        let next = match cache_path {
            Some(p) => Arc::new(ThumbEngine::open(&p)?),
            None => Arc::new(ThumbEngine::in_memory()?),
        };
        self.scheduler.swap_engine_and_drain(Arc::clone(&next));
        self.engine = next;
        Ok(())
    }
}

fn remove_file_with_retry(path: &Path) -> grs_thumb::Result<()> {
    let delays_ms = [0u64, 40, 100, 200, 400];
    let mut last_err = None;
    for delay in delays_ms {
        if delay > 0 {
            thread::sleep(Duration::from_millis(delay));
        }
        match std::fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => {
                let retryable = matches!(err.raw_os_error(), Some(32) | Some(33) | Some(5));
                last_err = Some(err);
                if !retryable {
                    break;
                }
            }
        }
    }
    Err(grs_thumb::ThumbError::Io {
        path: path.display().to_string(),
        source: last_err
            .unwrap_or_else(|| std::io::Error::other("failed to remove thumbnail cache file")),
    })
}

fn decode_jpeg_to_color_image(bytes: &[u8]) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let rgb = img.to_rgb8();
    let (w, h) = rgb.dimensions();
    Some(ColorImage::from_rgb([w as usize, h as usize], rgb.as_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str) -> TexKey {
        TexKey {
            path: PathBuf::from(name),
            variant: 1,
        }
    }

    #[test]
    fn lru_touch_on_hit_evicts_least_recently_used() {
        let mut lru = LruTextureCache::new(3);
        lru.insert(key("a"), 1);
        lru.insert(key("b"), 2);
        lru.insert(key("c"), 3);

        // Touch "a" so "b" becomes least recently used.
        assert_eq!(lru.get_and_touch(&key("a")), Some(&1));

        lru.insert(key("d"), 4);
        assert!(lru.contains(&key("a")));
        assert!(!lru.contains(&key("b")));
        assert!(lru.contains(&key("c")));
        assert!(lru.contains(&key("d")));
        assert_eq!(lru.len(), 3);
    }

    #[test]
    fn lru_remove_path_and_clear() {
        let mut lru = LruTextureCache::new(4);
        lru.insert(
            TexKey {
                path: PathBuf::from("photo.jpg"),
                variant: 1,
            },
            10,
        );
        lru.insert(
            TexKey {
                path: PathBuf::from("photo.jpg"),
                variant: 3,
            },
            30,
        );
        lru.insert(key("other.jpg"), 20);

        lru.remove_path(Path::new("photo.jpg"));
        assert_eq!(lru.len(), 1);
        assert!(lru.contains(&key("other.jpg")));

        lru.clear();
        assert_eq!(lru.len(), 0);
    }

    #[test]
    fn scheduler_pops_preview_then_visible_then_prefetch_lifo() {
        let mut q = vec![
            QueuedJob {
                key: key("pref_old"),
                variant: ThumbVariant::Grid,
                priority: ThumbPriority::Prefetch,
                folder_epoch: 0,
                seq: 1,
            },
            QueuedJob {
                key: key("vis_old"),
                variant: ThumbVariant::Grid,
                priority: ThumbPriority::VisibleGrid,
                folder_epoch: 0,
                seq: 2,
            },
            QueuedJob {
                key: key("vis_new"),
                variant: ThumbVariant::Grid,
                priority: ThumbPriority::VisibleGrid,
                folder_epoch: 0,
                seq: 3,
            },
            QueuedJob {
                key: key("preview"),
                variant: ThumbVariant::Preview,
                priority: ThumbPriority::Preview,
                folder_epoch: 0,
                seq: 0,
            },
        ];

        assert_eq!(pop_next_job(&mut q).unwrap().key, key("preview"));
        assert_eq!(pop_next_job(&mut q).unwrap().key, key("vis_new"));
        assert_eq!(pop_next_job(&mut q).unwrap().key, key("vis_old"));
        assert_eq!(pop_next_job(&mut q).unwrap().key, key("pref_old"));
        assert!(pop_next_job(&mut q).is_none());
    }
}
