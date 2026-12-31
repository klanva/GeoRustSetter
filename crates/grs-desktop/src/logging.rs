use std::collections::VecDeque;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::Local;
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

/// Maximum log file size before rotating (5 MiB).
pub const MAX_LOG_FILE_BYTES: u64 = 5 * 1024 * 1024;
/// Maximum number of rotated backup files retained (`.log.1`, `.log.2`).
const MAX_ROTATED_FILES: usize = 2;
/// Maximum in-memory ring buffer entries retained for the UI log viewer.
pub const MAX_RING_ENTRIES: usize = 500;
/// Active log file name inside `<data_dir>/logs/`.
pub const LOG_FILE_NAME: &str = "georustsetter.log";

/// Single structured log record retained in memory for diagnostics UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub timestamp: String,
    pub level: String,
    pub target: String,
    pub message: String,
}

impl LogEntry {
    pub fn format_line(&self) -> String {
        format!(
            "{} [{}] {}: {}",
            self.timestamp, self.level, self.target, self.message
        )
    }
}

/// Zero-dependency size-rotating file writer keeping `.log`, `.log.1`, and `.log.2`.
pub struct RotatingFileWriter {
    base_path: PathBuf,
    max_bytes: u64,
    current_bytes: u64,
    file: Option<File>,
}

impl RotatingFileWriter {
    pub fn open(base_path: PathBuf, max_bytes: u64) -> io::Result<Self> {
        if let Some(parent) = base_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&base_path)?;
        let current_bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Self {
            base_path,
            max_bytes: max_bytes.max(1024),
            current_bytes,
            file: Some(file),
        })
    }

    #[allow(dead_code)]
    pub fn path(&self) -> &Path {
        &self.base_path
    }

    fn rotated_path(&self, index: usize) -> PathBuf {
        let mut s = self.base_path.as_os_str().to_os_string();
        s.push(format!(".{index}"));
        PathBuf::from(s)
    }

    fn rotate(&mut self) -> io::Result<()> {
        if let Some(mut f) = self.file.take() {
            let _ = f.flush();
        }

        for idx in (1..=MAX_ROTATED_FILES).rev() {
            let dst = self.rotated_path(idx);
            if idx == MAX_ROTATED_FILES && dst.exists() {
                let _ = fs::remove_file(&dst);
            }
            let src = if idx == 1 {
                self.base_path.clone()
            } else {
                self.rotated_path(idx - 1)
            };
            if src.exists() {
                let _ = fs::rename(&src, &dst);
            }
        }

        let new_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&self.base_path)?;
        self.current_bytes = 0;
        self.file = Some(new_file);
        Ok(())
    }
}

impl Write for RotatingFileWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.current_bytes > 0 && self.current_bytes.saturating_add(buf.len() as u64) > self.max_bytes
        {
            self.rotate()?;
        }
        if self.file.is_none() {
            let f = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.base_path)?;
            self.current_bytes = f.metadata().map(|m| m.len()).unwrap_or(0);
            self.file = Some(f);
        }
        if let Some(file) = self.file.as_mut() {
            let n = file.write(buf)?;
            self.current_bytes = self.current_bytes.saturating_add(n as u64);
            Ok(n)
        } else {
            Ok(0)
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_mut() {
            file.flush()
        } else {
            Ok(())
        }
    }
}

/// Shared in-memory ring buffer (500 entries) mirrored to a rotating log file when enabled.
#[derive(Clone)]
pub struct AppLogger {
    entries: Arc<Mutex<VecDeque<LogEntry>>>,
    file: Option<Arc<Mutex<RotatingFileWriter>>>,
    log_path: Option<PathBuf>,
}

impl AppLogger {
    /// Construct a logger writing to `<logs_dir>/georustsetter.log`, or pure memory-only when `None`.
    pub fn new(logs_dir: Option<&Path>) -> Self {
        let (file, log_path) = match logs_dir {
            Some(dir) => {
                let path = dir.join(LOG_FILE_NAME);
                match RotatingFileWriter::open(path.clone(), MAX_LOG_FILE_BYTES) {
                    Ok(writer) => (Some(Arc::new(Mutex::new(writer))), Some(path)),
                    Err(_) => (None, None),
                }
            }
            None => (None, None),
        };
        Self {
            entries: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_RING_ENTRIES))),
            file,
            log_path,
        }
    }

    pub fn log_path(&self) -> Option<&Path> {
        self.log_path.as_deref()
    }

    pub fn push(&self, level: &str, target: &str, message: impl Into<String>) {
        let entry = LogEntry {
            timestamp: Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
            level: level.to_owned(),
            target: target.to_owned(),
            message: message.into(),
        };
        self.push_entry(entry);
    }

    pub fn push_info(&self, target: &str, message: impl Into<String>) {
        self.push("INFO", target, message);
    }

    pub fn push_warn(&self, target: &str, message: impl Into<String>) {
        self.push("WARN", target, message);
    }

    pub fn push_error(&self, target: &str, message: impl Into<String>) {
        self.push("ERROR", target, message);
    }

    fn push_entry(&self, entry: LogEntry) {
        let line = entry.format_line();
        if let Ok(mut guard) = self.entries.lock() {
            if guard.len() >= MAX_RING_ENTRIES {
                guard.pop_front();
            }
            guard.push_back(entry);
        }
        if let Some(writer) = &self.file {
            if let Ok(mut w) = writer.lock() {
                let _ = writeln!(w, "{line}");
                let _ = w.flush();
            }
        }
    }

    pub fn snapshot(&self) -> Vec<LogEntry> {
        self.entries
            .lock()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default()
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.entries.lock().map(|g| g.len()).unwrap_or(0)
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.entries.lock() {
            guard.clear();
        }
    }

    pub fn export_text(&self) -> String {
        let entries = self.snapshot();
        let mut out = String::with_capacity(entries.len() * 96);
        for e in entries {
            out.push_str(&e.format_line());
            out.push('\n');
        }
        out
    }

    /// Install global `tracing_subscriber` forwarding all events into this logger (and stderr in debug).
    pub fn install_tracing(&self, default_filter: &str) {
        let filter = EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| EnvFilter::new(default_filter));
        let layer = AppLogLayer {
            logger: self.clone(),
        };

        #[cfg(debug_assertions)]
        {
            let _ = tracing_subscriber::registry()
                .with(filter)
                .with(tracing_subscriber::fmt::layer().with_target(true))
                .with(layer)
                .try_init();
        }

        #[cfg(not(debug_assertions))]
        {
            let _ = tracing_subscriber::registry()
                .with(filter)
                .with(layer)
                .try_init();
        }
    }
}

struct AppLogLayer {
    logger: AppLogger,
}

impl<S: Subscriber> Layer<S> for AppLogLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let meta = event.metadata();
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        let msg = visitor.into_message();
        self.logger.push(meta.level().as_str(), meta.target(), msg);
    }
}

#[derive(Default)]
struct MessageVisitor {
    message: Option<String>,
    fields: Vec<String>,
}

impl MessageVisitor {
    fn into_message(self) -> String {
        match (self.message, self.fields.is_empty()) {
            (Some(msg), true) => msg,
            (Some(msg), false) => format!("{msg} | {}", self.fields.join(", ")),
            (None, false) => self.fields.join(", "),
            (None, true) => String::new(),
        }
    }
}

impl Visit for MessageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.message = Some(format!("{value:?}"));
        } else {
            self.fields.push(format!("{}={value:?}", field.name()));
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = Some(value.to_owned());
        } else {
            self.fields.push(format!("{}={value}", field.name()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "grs_logging_test_{}_{}_{}",
            name,
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn memory_only_ring_buffer_caps_at_500() {
        let logger = AppLogger::new(None);
        assert!(logger.log_path().is_none());
        for i in 0..620 {
            logger.push_info("test", format!("msg-{i}"));
        }
        let snap = logger.snapshot();
        assert_eq!(snap.len(), MAX_RING_ENTRIES);
        assert_eq!(snap.first().unwrap().message, "msg-120");
        assert_eq!(snap.last().unwrap().message, "msg-619");
        let text = logger.export_text();
        assert!(text.contains("msg-619"));
        assert!(!text.contains("msg-0\n"));
        logger.clear();
        assert!(logger.is_empty());
    }

    #[test]
    fn rotating_writer_rolls_over_backups() {
        let dir = temp_dir("rotate");
        let base = dir.join("georustsetter.log");
        let mut writer = RotatingFileWriter::open(base.clone(), 1024).unwrap();
        let line = "x".repeat(300) + "\n";
        for _ in 0..12 {
            writer.write_all(line.as_bytes()).unwrap();
        }
        writer.flush().unwrap();

        assert!(base.exists());
        assert!(dir.join("georustsetter.log.1").exists());
        assert!(dir.join("georustsetter.log.2").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn app_logger_writes_to_disk() {
        let dir = temp_dir("disk");
        let logger = AppLogger::new(Some(&dir));
        assert_eq!(logger.log_path(), Some(dir.join(LOG_FILE_NAME).as_path()));
        logger.push_info("app", "hello");
        logger.push_warn("mp4", "warning");
        logger.push_error("exif", "failure");

        let disk = fs::read_to_string(dir.join(LOG_FILE_NAME)).unwrap();
        assert!(disk.contains("[INFO] app: hello"));
        assert!(disk.contains("[WARN] mp4: warning"));
        assert!(disk.contains("[ERROR] exif: failure"));
        let _ = fs::remove_dir_all(dir);
    }
}
