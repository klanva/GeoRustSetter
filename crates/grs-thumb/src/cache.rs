use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, UNIX_EPOCH};

use bytes::Bytes;
use parking_lot::{Condvar, Mutex};
use redb::backends::InMemoryBackend;
use redb::{
    Database, Durability, ReadOnlyTable, ReadableDatabase, ReadableTable, ReadableTableMetadata,
    TableDefinition,
};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::error::{Result, ThumbError};
use crate::pipeline::ThumbVariant;

/// Default in-memory LRU cache capacity (128 MiB) for sub-0.01 ms UI scrolling hits.
pub const DEFAULT_RAM_CACHE_BYTES: usize = 128 * 1024 * 1024;

/// Default `redb` page cache size (32 MiB).
const DEFAULT_REDB_PAGE_CACHE_BYTES: usize = 32 * 1024 * 1024;

/// Number of queued on-demand thumbnails before triggering an immediate coalesced write batch.
const FLUSH_BATCH_SIZE: usize = 128;

/// Idle coalescing window before durably committing queued/non-durable on-demand thumbnails.
const FLUSH_IDLE_WINDOW: Duration = Duration::from_millis(75);

const THUMBS_TABLE: TableDefinition<&[u8; 32], &[u8]> = TableDefinition::new("thumbs_v1");

/// 32-byte `blake3` cache key derived from `(normalized_path, file_size, mtime_ns, variant)`.
pub type CacheKey = [u8; 32];

/// Live cache telemetry snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheStats {
    pub ram_entries: usize,
    pub ram_bytes: usize,
    pub ram_capacity_bytes: usize,
    pub disk_entries: u64,
    pub disk_stored_bytes: u64,
    pub ram_hits: u64,
    pub disk_hits: u64,
    pub misses: u64,
}

/// Normalize a path purely lexically with ZERO filesystem syscalls.
///
/// - On Windows: strips `\\?\` / `\\?\UNC\`, normalizes `/` to `\`, collapses duplicate
///   separators, resolves `.` and `..` segments, strips trailing separator (preserving `C:\` / `\`),
///   and lowercases for case-insensitive NTFS parity.
/// - On Unix: collapses duplicate `/`, resolves `.` and `..` segments, strips trailing `/`
///   (preserving `/`), preserving case sensitivity.
pub fn normalize_path_lexical(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if raw.is_empty() {
        return String::new();
    }

    #[cfg(windows)]
    {
        let stripped = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{rest}")
        } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
            rest.to_owned()
        } else {
            raw.into_owned()
        };

        let unified = if stripped.contains('/') {
            stripped.replace('/', "\\")
        } else {
            stripped
        };

        // Split Windows prefix (UNC `\\server\share`, drive `C:\` / `C:`, or rooted `\`).
        let (prefix, is_rooted, rest) = if let Some(after_unc) = unified.strip_prefix(r"\\") {
            let mut parts = after_unc.split('\\').filter(|s| !s.is_empty());
            match (parts.next(), parts.next()) {
                (Some(server), Some(share)) => {
                    let prefix_str = format!(r"\\{server}\{share}\");
                    let consumed_prefix = format!(r"\\{server}\{share}");
                    let tail = unified
                        .get(consumed_prefix.len()..)
                        .unwrap_or("")
                        .trim_start_matches('\\');
                    (prefix_str, true, tail)
                }
                _ => (r"\\".to_owned(), true, after_unc),
            }
        } else {
            let bytes = unified.as_bytes();
            if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                let rooted = bytes.get(2) == Some(&b'\\');
                let drive_prefix = if rooted {
                    format!("{}:\\", (bytes[0] as char).to_ascii_lowercase())
                } else {
                    format!("{}:", (bytes[0] as char).to_ascii_lowercase())
                };
                let tail = unified.get(2..).unwrap_or("").trim_start_matches('\\');
                (drive_prefix, rooted, tail)
            } else if let Some(tail) = unified.strip_prefix('\\') {
                ("\\".to_owned(), true, tail)
            } else {
                (String::new(), false, unified.as_str())
            }
        };

        let mut segments: Vec<&str> = Vec::new();
        for seg in rest.split('\\') {
            match seg {
                "" | "." => {}
                ".." => {
                    if let Some(&last) = segments.last() {
                        if last != ".." {
                            segments.pop();
                        } else if !is_rooted {
                            segments.push("..");
                        }
                    } else if !is_rooted {
                        segments.push("..");
                    }
                }
                other => segments.push(other),
            }
        }

        let mut out = String::with_capacity(unified.len());
        out.push_str(&prefix);
        for (idx, seg) in segments.iter().enumerate() {
            if idx > 0 {
                out.push('\\');
            }
            out.push_str(seg);
        }

        // Case-fold for case-insensitive Windows filesystems (ASCII + Unicode/Cyrillic).
        if out.is_ascii() {
            out.make_ascii_lowercase();
            out
        } else {
            out.to_lowercase()
        }
    }

    #[cfg(not(windows))]
    {
        let is_rooted = raw.starts_with('/');
        let mut segments: Vec<&str> = Vec::new();
        for seg in raw.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    if let Some(&last) = segments.last() {
                        if last != ".." {
                            segments.pop();
                        } else if !is_rooted {
                            segments.push("..");
                        }
                    } else if !is_rooted {
                        segments.push("..");
                    }
                }
                other => segments.push(other),
            }
        }

        let mut out = String::with_capacity(raw.len());
        if is_rooted {
            out.push('/');
        }
        for (idx, seg) in segments.iter().enumerate() {
            if idx > 0 {
                out.push('/');
            }
            out.push_str(seg);
        }
        out
    }
}

/// Compute a deterministic `blake3` cache key from `(lexical_normalized_path, file_size, mtime_ns, variant_u8)`.
///
/// Performs ZERO filesystem syscalls so RAM LRU lookups complete in microseconds.
pub fn compute_cache_key(
    path: &Path,
    file_size: u64,
    mtime_ns: i64,
    variant: ThumbVariant,
) -> CacheKey {
    let normalized = normalize_path_lexical(path);
    let raw = normalized.as_bytes();
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"grs-thumb-v2\0");
    hasher.update(&(raw.len() as u64).to_le_bytes());
    hasher.update(raw);
    hasher.update(&file_size.to_le_bytes());
    hasher.update(&mtime_ns.to_le_bytes());
    hasher.update(&[variant.cache_tag()]);
    *hasher.finalize().as_bytes()
}

/// Read `(file_size, mtime_ns)` from filesystem metadata without opening the file.
pub fn file_stat_for_key(path: &Path) -> Result<(u64, i64)> {
    let meta = std::fs::metadata(path).map_err(|e| ThumbError::io(path, e))?;
    let file_size = meta.len();
    let mtime_ns = meta
        .modified()
        .ok()
        .map(|st| match st.duration_since(UNIX_EPOCH) {
            Ok(d) => i64::try_from(d.as_nanos()).unwrap_or(i64::MAX),
            Err(e) => -i64::try_from(e.duration().as_nanos()).unwrap_or(i64::MAX),
        })
        .unwrap_or(0);
    Ok((file_size, mtime_ns))
}

/// Bounded in-memory LRU cache keyed by `CacheKey` storing zero-copy `Bytes`.
struct RamLru {
    entries: HashMap<CacheKey, (Bytes, u64)>,
    order: VecDeque<(CacheKey, u64)>,
    current_bytes: usize,
    max_bytes: usize,
    next_gen: u64,
}

impl RamLru {
    fn new(max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            current_bytes: 0,
            max_bytes,
            next_gen: 0,
        }
    }

    fn get(&mut self, key: &CacheKey) -> Option<Bytes> {
        let entry = self.entries.get_mut(key)?;
        self.next_gen = self.next_gen.wrapping_add(1);
        entry.1 = self.next_gen;
        let cloned = entry.0.clone();
        self.order.push_back((*key, self.next_gen));
        self.maybe_compact_queue();
        Some(cloned)
    }

    fn insert(&mut self, key: CacheKey, value: Bytes) {
        let val_len = value.len();
        if self.max_bytes == 0 || val_len > self.max_bytes {
            return;
        }
        self.next_gen = self.next_gen.wrapping_add(1);
        let gen = self.next_gen;

        if let Some((prev, prev_gen)) = self.entries.get_mut(&key) {
            self.current_bytes = self.current_bytes.saturating_sub(prev.len());
            *prev = value;
            *prev_gen = gen;
            self.current_bytes = self.current_bytes.saturating_add(val_len);
        } else {
            self.entries.insert(key, (value, gen));
            self.current_bytes = self.current_bytes.saturating_add(val_len);
        }
        self.order.push_back((key, gen));

        while self.current_bytes > self.max_bytes {
            let Some((old_key, old_gen)) = self.order.pop_front() else {
                break;
            };
            let is_live = self
                .entries
                .get(&old_key)
                .is_some_and(|(_, cur_gen)| *cur_gen == old_gen);
            if is_live {
                if let Some((evicted, _)) = self.entries.remove(&old_key) {
                    self.current_bytes = self.current_bytes.saturating_sub(evicted.len());
                }
            }
        }
        self.maybe_compact_queue();
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.current_bytes = 0;
    }

    fn maybe_compact_queue(&mut self) {
        let threshold = self.entries.len().saturating_mul(4).saturating_add(1024);
        if self.order.len() <= threshold {
            return;
        }
        let entries = &self.entries;
        self.order
            .retain(|(k, g)| entries.get(k).is_some_and(|(_, cur_g)| cur_g == g));
    }
}

/// Shared state between callers and the background coalescing `redb` flusher thread.
struct WriteQueue {
    pending: Vec<(CacheKey, Bytes)>,
    submitted_seq: u64,
    durable_seq: u64,
    flush_requested: bool,
    clear_requested: bool,
    shutdown: bool,
    last_err: Option<String>,
}

impl WriteQueue {
    fn new() -> Self {
        Self {
            pending: Vec::with_capacity(FLUSH_BATCH_SIZE),
            submitted_seq: 0,
            durable_seq: 0,
            flush_requested: false,
            clear_requested: false,
            shutdown: false,
            last_err: None,
        }
    }
}

struct FlusherShared {
    queue: Mutex<WriteQueue>,
    wake_worker: Condvar,
    notify_waiters: Condvar,
}

/// Hoisted `redb` read snapshot shared across all `rayon` threads within a prewarm chunk.
///
/// Opens ONE `ReadTransaction` + ONE `ReadOnlyTable` per 1,024-photo batch instead of per photo.
pub struct DiskReadSnapshot {
    table: ReadOnlyTable<&'static [u8; 32], &'static [u8]>,
}

impl DiskReadSnapshot {
    #[inline]
    pub fn get(&self, key: &CacheKey) -> Result<Option<Bytes>> {
        let guard = self
            .table
            .get(key)
            .map_err(|e| ThumbError::Cache(format!("redb snapshot get: {e}")))?;
        Ok(guard.map(|v| Bytes::copy_from_slice(v.value())))
    }
}

/// Result of a two-tier cache lookup.
#[derive(Debug)]
pub enum CacheHit {
    Ram(Bytes),
    Disk(Bytes),
}

/// Two-tier thumbnail cache: bounded RAM LRU + persistent `redb` 5.0 MVCC disk blob store
/// with a dedicated background coalescing batch flusher.
pub struct ThumbCache {
    db: Arc<Database>,
    ram: Mutex<RamLru>,
    flusher: Arc<FlusherShared>,
    worker: Mutex<Option<JoinHandle<()>>>,
    ram_hits: AtomicU64,
    disk_hits: AtomicU64,
    misses: AtomicU64,
}

impl ThumbCache {
    /// Open or create a persistent `redb` cache at `cache_path`.
    pub fn open(cache_path: &Path, max_ram_bytes: usize) -> Result<Self> {
        if let Some(parent) = cache_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| ThumbError::io(parent, e))?;
            }
        }

        let db = Database::builder()
            .set_cache_size(DEFAULT_REDB_PAGE_CACHE_BYTES)
            .create(cache_path)
            .map_err(|e| ThumbError::Cache(format!("redb open {}: {e}", cache_path.display())))?;
        Self::init_with_db(db, max_ram_bytes)
    }

    /// Create an ephemeral in-memory `redb` cache (ideal for unit tests and stateless CLI runs).
    pub fn in_memory(max_ram_bytes: usize) -> Result<Self> {
        let db = Database::builder()
            .create_with_backend(InMemoryBackend::new())
            .map_err(|e| ThumbError::Cache(format!("redb in-memory init: {e}")))?;
        Self::init_with_db(db, max_ram_bytes)
    }

    fn init_with_db(db: Database, max_ram_bytes: usize) -> Result<Self> {
        // Ensure `THUMBS_TABLE` exists so lockless concurrent readers never hit TableDoesNotExist.
        let write_txn = db
            .begin_write()
            .map_err(|e| ThumbError::Cache(format!("redb begin_write init: {e}")))?;
        {
            let _table = write_txn
                .open_table(THUMBS_TABLE)
                .map_err(|e| ThumbError::Cache(format!("redb open_table init: {e}")))?;
        }
        write_txn
            .commit()
            .map_err(|e| ThumbError::Cache(format!("redb commit init: {e}")))?;

        let db = Arc::new(db);
        let flusher = Arc::new(FlusherShared {
            queue: Mutex::new(WriteQueue::new()),
            wake_worker: Condvar::new(),
            notify_waiters: Condvar::new(),
        });

        let worker_db = Arc::clone(&db);
        let worker_shared = Arc::clone(&flusher);
        let handle = thread::Builder::new()
            .name("grs-thumb-flusher".into())
            .spawn(move || flusher_loop(worker_db, worker_shared))
            .map_err(|e| ThumbError::Cache(format!("spawn flusher thread: {e}")))?;

        Ok(Self {
            db,
            ram: Mutex::new(RamLru::new(max_ram_bytes)),
            flusher,
            worker: Mutex::new(Some(handle)),
            ram_hits: AtomicU64::new(0),
            disk_hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        })
    }

    /// Fast in-memory-only lookup (RAM LRU + pending queue) that never touches disk and never
    /// increments the `misses` counter. Used for the post-lock SingleFlight double-check.
    pub fn peek_in_memory(&self, key: &CacheKey) -> Option<Bytes> {
        if let Some(bytes) = self.ram.lock().get(key) {
            self.ram_hits.fetch_add(1, Ordering::Relaxed);
            return Some(bytes);
        }
        if let Some(bytes) = self.get_pending_only(key) {
            self.ram.lock().insert(*key, bytes.clone());
            self.ram_hits.fetch_add(1, Ordering::Relaxed);
            return Some(bytes);
        }
        None
    }

    /// Look up `key` in RAM LRU first, then pending write buffer, then locklessly in `redb`.
    pub fn get(&self, key: &CacheKey) -> Result<Option<CacheHit>> {
        if let Some(bytes) = self.ram.lock().get(key) {
            self.ram_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Some(CacheHit::Ram(bytes)));
        }

        // Check in-memory coalescing write queue in case a tiny RAM LRU evicted an entry before
        // the 75ms background flush committed it to redb.
        if let Some(bytes) = self.get_pending_only(key) {
            self.ram.lock().insert(*key, bytes.clone());
            self.ram_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Some(CacheHit::Ram(bytes)));
        }

        if let Some(bytes) = self.get_disk_only(key)? {
            self.ram.lock().insert(*key, bytes.clone());
            self.disk_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Some(CacheHit::Disk(bytes)));
        }

        self.misses.fetch_add(1, Ordering::Relaxed);
        Ok(None)
    }

    /// Open a hoisted MVCC read snapshot for high-throughput batch prewarm lookups.
    pub fn open_disk_snapshot(&self) -> Result<DiskReadSnapshot> {
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| ThumbError::Cache(format!("redb begin_read snapshot: {e}")))?;
        let table = read_txn
            .open_table(THUMBS_TABLE)
            .map_err(|e| ThumbError::Cache(format!("redb open_table snapshot: {e}")))?;
        Ok(DiskReadSnapshot { table })
    }

    /// Look up `key` using RAM LRU first, then the caller-hoisted `DiskReadSnapshot`.
    pub fn get_with_snapshot(
        &self,
        key: &CacheKey,
        snapshot: &DiskReadSnapshot,
    ) -> Result<Option<CacheHit>> {
        if let Some(bytes) = self.ram.lock().get(key) {
            self.ram_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Some(CacheHit::Ram(bytes)));
        }

        if let Some(bytes) = snapshot.get(key)? {
            self.ram.lock().insert(*key, bytes.clone());
            self.disk_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Some(CacheHit::Disk(bytes)));
        }

        self.misses.fetch_add(1, Ordering::Relaxed);
        Ok(None)
    }

    fn get_pending_only(&self, key: &CacheKey) -> Option<Bytes> {
        let q = self.flusher.queue.lock();
        q.pending
            .iter()
            .rev()
            .find_map(|(k, v)| if k == key { Some(v.clone()) } else { None })
    }

    /// Lockless concurrent MVCC read from `redb`.
    fn get_disk_only(&self, key: &CacheKey) -> Result<Option<Bytes>> {
        let read_txn = self
            .db
            .begin_read()
            .map_err(|e| ThumbError::Cache(format!("redb begin_read: {e}")))?;
        let table = read_txn
            .open_table(THUMBS_TABLE)
            .map_err(|e| ThumbError::Cache(format!("redb open_table: {e}")))?;
        let guard = table
            .get(key)
            .map_err(|e| ThumbError::Cache(format!("redb get: {e}")))?;
        Ok(guard.map(|v| Bytes::copy_from_slice(v.value())))
    }

    /// Insert a single thumbnail into RAM LRU immediately (without writing to disk yet).
    pub fn put_ram_only(&self, key: CacheKey, bytes: Bytes) {
        self.ram.lock().insert(key, bytes);
    }

    /// Insert a thumbnail into RAM LRU immediately AND enqueue it onto the background coalescing
    /// `redb` batch flusher (non-blocking, ZERO fsync stall on the caller/rayon thread!).
    pub fn enqueue_put(&self, key: CacheKey, bytes: Bytes) {
        self.ram.lock().insert(key, bytes.clone());
        let mut q = self.flusher.queue.lock();
        if q.shutdown {
            return;
        }
        q.pending.push((key, bytes));
        q.submitted_seq = q.submitted_seq.wrapping_add(1);
        let len = q.pending.len();
        if len == 1 || len >= FLUSH_BATCH_SIZE {
            self.flusher.wake_worker.notify_one();
        }
    }

    /// Store a single thumbnail into both RAM LRU and persistent `redb` immediately (durable).
    pub fn put(&self, key: CacheKey, bytes: Bytes) -> Result<()> {
        self.ram.lock().insert(key, bytes.clone());
        self.put_disk_batch(&[(key, bytes)])
    }

    /// Store a batch of thumbnails into both RAM LRU and persistent `redb` in ONE single transaction.
    pub fn put_batch(&self, entries: &[(CacheKey, Bytes)]) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        {
            let mut ram = self.ram.lock();
            for (k, v) in entries {
                ram.insert(*k, v.clone());
            }
        }
        self.put_disk_batch(entries)
    }

    /// Commit a batch of `(CacheKey, Bytes)` entries to `redb` in ONE durable transaction (1 fsync!).
    pub fn put_disk_batch(&self, entries: &[(CacheKey, Bytes)]) -> Result<()> {
        commit_batch_to_db(&self.db, entries, Durability::Immediate)
    }

    /// Commit a batch with explicit `Durability` (used by `prewarm_batch` to amortize fsync across chunks).
    pub fn put_disk_batch_with_durability(
        &self,
        entries: &[(CacheKey, Bytes)],
        durability: Durability,
    ) -> Result<()> {
        commit_batch_to_db(&self.db, entries, durability)
    }

    /// Synchronously wait for all queued background thumbnail writes to commit durably to `redb`.
    pub fn flush(&self) -> Result<()> {
        let mut q = self.flusher.queue.lock();
        if q.shutdown {
            return Ok(());
        }
        let target = q.submitted_seq;
        if q.pending.is_empty() && q.durable_seq >= target && !q.clear_requested {
            return Ok(());
        }
        q.flush_requested = true;
        q.last_err = None;
        self.flusher.wake_worker.notify_one();

        while q.durable_seq < target && !q.shutdown {
            self.flusher.notify_waiters.wait(&mut q);
        }
        if let Some(err) = q.last_err.take() {
            return Err(ThumbError::Cache(err));
        }
        Ok(())
    }

    /// Wipe both RAM LRU and persistent `redb` thumbnail table (flushing/cancelling pending writes first).
    pub fn clear(&self) -> Result<()> {
        self.ram.lock().clear();

        let mut q = self.flusher.queue.lock();
        if q.shutdown {
            drop(q);
            return clear_table_in_db(&self.db);
        }
        q.pending.clear();
        q.submitted_seq = q.submitted_seq.wrapping_add(1);
        let target = q.submitted_seq;
        q.clear_requested = true;
        q.last_err = None;
        self.flusher.wake_worker.notify_one();

        while q.durable_seq < target && !q.shutdown {
            self.flusher.notify_waiters.wait(&mut q);
        }
        let err = q.last_err.take();
        drop(q);

        // Clear RAM once more in case a concurrent worker inserted while `clear` was running.
        self.ram.lock().clear();

        if let Some(msg) = err {
            return Err(ThumbError::Cache(msg));
        }
        Ok(())
    }

    /// Return current RAM + `redb` cache usage and hit/miss counters (flushing pending writes first).
    pub fn stats(&self) -> CacheStats {
        let _ = self.flush();

        let (ram_entries, ram_bytes, ram_capacity_bytes) = {
            let ram = self.ram.lock();
            (ram.entries.len(), ram.current_bytes, ram.max_bytes)
        };

        let (disk_entries, disk_stored_bytes) = self
            .db
            .begin_read()
            .ok()
            .and_then(|txn| txn.open_table(THUMBS_TABLE).ok())
            .map(|table| {
                let len = table.len().unwrap_or(0);
                let stored = table.stats().map(|s| s.stored_bytes()).unwrap_or(0);
                (len, stored)
            })
            .unwrap_or((0, 0));

        CacheStats {
            ram_entries,
            ram_bytes,
            ram_capacity_bytes,
            disk_entries,
            disk_stored_bytes,
            ram_hits: self.ram_hits.load(Ordering::Relaxed),
            disk_hits: self.disk_hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
        }
    }
}

impl Drop for ThumbCache {
    fn drop(&mut self) {
        {
            let mut q = self.flusher.queue.lock();
            q.shutdown = true;
            q.flush_requested = true;
            self.flusher.wake_worker.notify_one();
        }
        if let Some(handle) = self.worker.lock().take() {
            let _ = handle.join();
        }
    }
}

fn flusher_loop(db: Arc<Database>, shared: Arc<FlusherShared>) {
    let mut has_non_durable = false;

    loop {
        let mut q = shared.queue.lock();

        // Sleep with zero CPU when completely idle and durable.
        while q.pending.is_empty()
            && !has_non_durable
            && !q.flush_requested
            && !q.clear_requested
            && !q.shutdown
        {
            shared.wake_worker.wait(&mut q);
        }

        // Coalesce burst writes up to FLUSH_BATCH_SIZE or FLUSH_IDLE_WINDOW unless immediate work requested.
        if !q.clear_requested
            && !q.flush_requested
            && !q.shutdown
            && q.pending.len() < FLUSH_BATCH_SIZE
        {
            let _ = shared.wake_worker.wait_for(&mut q, FLUSH_IDLE_WINDOW);
        }

        if q.clear_requested {
            q.pending.clear();
            let target_seq = q.submitted_seq;
            q.clear_requested = false;
            drop(q);

            let res = clear_table_in_db(&db);
            has_non_durable = false;

            let mut q = shared.queue.lock();
            if let Err(err) = res {
                warn!(error = %err, "Background thumbnail cache clear failed");
                q.last_err = Some(err.to_string());
            }
            q.durable_seq = q.durable_seq.max(target_seq);
            if q.durable_seq >= q.submitted_seq {
                q.flush_requested = false;
            }
            shared.notify_waiters.notify_all();
            continue;
        }

        let batch = std::mem::take(&mut q.pending);
        let batch_seq = q.submitted_seq;
        let is_full_burst = batch.len() >= FLUSH_BATCH_SIZE && !q.flush_requested && !q.shutdown;
        let need_durable = !is_full_burst;
        let shutting_down = q.shutdown;
        drop(q);

        if !batch.is_empty() || (has_non_durable && need_durable) {
            let durability = if need_durable {
                Durability::Immediate
            } else {
                Durability::None
            };
            let res = commit_batch_to_db(&db, &batch, durability);
            match res {
                Ok(()) => {
                    has_non_durable = !need_durable;
                    if need_durable {
                        let mut q = shared.queue.lock();
                        q.durable_seq = q.durable_seq.max(batch_seq);
                        if q.durable_seq >= q.submitted_seq {
                            q.flush_requested = false;
                        }
                        shared.notify_waiters.notify_all();
                    }
                }
                Err(err) => {
                    warn!(count = batch.len(), error = %err, "Background thumbnail flush failed");
                    let mut q = shared.queue.lock();
                    q.last_err = Some(err.to_string());
                    if need_durable {
                        q.durable_seq = q.durable_seq.max(batch_seq);
                        q.flush_requested = false;
                        shared.notify_waiters.notify_all();
                    }
                }
            }
        } else if need_durable {
            let mut q = shared.queue.lock();
            q.durable_seq = q.durable_seq.max(batch_seq);
            if q.durable_seq >= q.submitted_seq {
                q.flush_requested = false;
            }
            shared.notify_waiters.notify_all();
        }

        if shutting_down {
            let mut q = shared.queue.lock();
            if q.pending.is_empty() && !has_non_durable && !q.clear_requested {
                q.durable_seq = q.durable_seq.max(q.submitted_seq);
                shared.notify_waiters.notify_all();
                break;
            }
        }
    }
}

fn commit_batch_to_db(
    db: &Database,
    entries: &[(CacheKey, Bytes)],
    durability: Durability,
) -> Result<()> {
    let mut write_txn = db
        .begin_write()
        .map_err(|e| ThumbError::Cache(format!("redb begin_write: {e}")))?;
    write_txn
        .set_durability(durability)
        .map_err(|e| ThumbError::Cache(format!("redb set_durability: {e}")))?;
    if !entries.is_empty() {
        let mut table = write_txn
            .open_table(THUMBS_TABLE)
            .map_err(|e| ThumbError::Cache(format!("redb open_table: {e}")))?;
        for (key, value) in entries {
            table
                .insert(key, value.as_ref())
                .map_err(|e| ThumbError::Cache(format!("redb insert: {e}")))?;
        }
    }
    write_txn
        .commit()
        .map_err(|e| ThumbError::Cache(format!("redb commit: {e}")))?;
    Ok(())
}

fn clear_table_in_db(db: &Database) -> Result<()> {
    let mut write_txn = db
        .begin_write()
        .map_err(|e| ThumbError::Cache(format!("redb begin_write clear: {e}")))?;
    write_txn
        .set_durability(Durability::Immediate)
        .map_err(|e| ThumbError::Cache(format!("redb set_durability clear: {e}")))?;
    let _ = write_txn
        .delete_table(THUMBS_TABLE)
        .map_err(|e| ThumbError::Cache(format!("redb delete_table: {e}")))?;
    {
        let _table = write_txn
            .open_table(THUMBS_TABLE)
            .map_err(|e| ThumbError::Cache(format!("redb recreate table: {e}")))?;
    }
    write_txn
        .commit()
        .map_err(|e| ThumbError::Cache(format!("redb commit clear: {e}")))?;
    Ok(())
}
