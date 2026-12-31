use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use crate::error::{GrsError, GrsResult};
use crate::model::{FieldPatch, HeadingRef, MetadataPatch, PhotoFormat, WritePolicy};
use crate::timestamps::FileTimestamps;
use crate::xmp::{format_xmp_coordinate, validate_patch_coords};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Output captured from a single persistent ExifTool command invocation.
#[derive(Debug, Clone, Default)]
pub struct ExifToolOutput {
    pub stdout: String,
    pub stderr: String,
}

/// Configuration for [`ExifToolPool`].
#[derive(Debug, Clone)]
pub struct ExifToolPoolConfig {
    /// Explicit path to `ExifTool.exe` / `exiftool`. If `None`, auto-discovery is used.
    pub executable: Option<PathBuf>,
    /// Number of persistent `-stay_open` worker processes (clamped to `>= 1`).
    pub workers: usize,
    /// Per-command execution timeout before killing and restarting the worker.
    pub timeout: Duration,
}

impl Default for ExifToolPoolConfig {
    fn default() -> Self {
        Self {
            executable: None,
            workers: 2,
            timeout: Duration::from_secs(30),
        }
    }
}

/// Auto-discover an installed `ExifTool` executable on Windows / POSIX.
///
/// Search order:
/// 1. Caller-supplied `extra_dirs` (e.g. `<data_dir>/tools/exiftool`)
/// 2. `<exe_dir>/tools/exiftool/`
/// 3. `%LOCALAPPDATA%\Programs\ExifTool\`
/// 4. `%LOCALAPPDATA%\Microsoft\WinGet\Links\`
/// 5. `PATH` (`ExifTool.exe`, `exiftool.exe`, `exiftool`)
/// 6. `C:\Program Files\ExifTool\`
pub fn discover_exiftool_in(extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    let push_dir = |out: &mut Vec<PathBuf>, dir: &Path| {
        out.push(dir.join("ExifTool.exe"));
        out.push(dir.join("exiftool.exe"));
        out.push(dir.join("exiftool"));
    };

    for dir in extra_dirs {
        push_dir(&mut candidates, dir);
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            push_dir(&mut candidates, &dir.join("tools").join("exiftool"));
            push_dir(&mut candidates, &dir.join("tools"));
        }
    }

    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let local = PathBuf::from(local_app_data);
        push_dir(&mut candidates, &local.join("Programs").join("ExifTool"));
        push_dir(&mut candidates, &local.join("Microsoft").join("WinGet").join("Links"));
    }

    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            push_dir(&mut candidates, &dir);
        }
    }

    push_dir(&mut candidates, Path::new(r"C:\Program Files\ExifTool"));

    candidates.into_iter().find(|p| p.is_file())
}

/// Auto-discover an installed `ExifTool` executable using standard search locations.
pub fn discover_exiftool() -> Option<PathBuf> {
    discover_exiftool_in(&[])
}

struct ExifToolWorker {
    exe: PathBuf,
    child: Child,
    stdin: ChildStdin,
    stdout_rx: Receiver<std::io::Result<String>>,
    stderr_buf: Arc<Mutex<Vec<String>>>,
    alive: bool,
}

impl ExifToolWorker {
    fn spawn(exe: &Path) -> GrsResult<Self> {
        let mut cmd = Command::new(exe);
        cmd.args([
            "-stay_open",
            "True",
            "-@",
            "-",
            "-common_args",
            "-charset",
            "filename=utf8",
            "-charset",
            "exif=utf8",
            "-charset",
            "iptc=utf8",
            "-charset",
            "xmp=utf8",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = cmd.spawn().map_err(|e| {
            GrsError::ExifTool(format!("Failed to spawn ExifTool at {}: {e}", exe.display()))
        })?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| GrsError::ExifTool("Failed to acquire ExifTool stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| GrsError::ExifTool("Failed to acquire ExifTool stdout".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| GrsError::ExifTool("Failed to acquire ExifTool stderr".into()))?;

        let (tx, stdout_rx) = mpsc::channel();
        thread::Builder::new()
            .name("grs-exiftool-stdout".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => {
                            if tx.send(Ok(line.clone())).is_err() {
                                break;
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            break;
                        }
                    }
                }
            })
            .map_err(|e| GrsError::ExifTool(format!("Failed to spawn stdout reader: {e}")))?;

        let stderr_buf = Arc::new(Mutex::new(Vec::<String>::new()));
        let stderr_buf_clone = Arc::clone(&stderr_buf);
        thread::Builder::new()
            .name("grs-exiftool-stderr".into())
            .spawn(move || {
                let mut reader = BufReader::new(stderr);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => {
                            let trimmed = line.trim_end_matches(['\r', '\n']).to_string();
                            if !trimmed.is_empty() {
                                stderr_buf_clone.lock().push(trimmed);
                            }
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|e| GrsError::ExifTool(format!("Failed to spawn stderr reader: {e}")))?;

        Ok(Self {
            exe: exe.to_path_buf(),
            child,
            stdin,
            stdout_rx,
            stderr_buf,
            alive: true,
        })
    }

    fn restart(&mut self) -> GrsResult<()> {
        self.terminate();
        let fresh = Self::spawn(&self.exe)?;
        *self = fresh;
        Ok(())
    }

    fn terminate(&mut self) {
        if self.alive {
            let _ = self.stdin.write_all(b"-stay_open\nFalse\n");
            let _ = self.stdin.flush();
            self.alive = false;
        }
        // Wait briefly for clean exit, then force kill if needed
        let deadline = Instant::now() + Duration::from_millis(250);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    return;
                }
            }
        }
    }

    fn execute_once(
        &mut self,
        args: &[String],
        seq: u64,
        timeout: Duration,
    ) -> GrsResult<ExifToolOutput> {
        self.stderr_buf.lock().clear();

        for arg in args {
            // Each argument on its own UTF-8 line — safe for spaces, quotes, and Cyrillic paths
            let sanitized = arg.replace(['\r', '\n'], " ");
            self.stdin
                .write_all(sanitized.as_bytes())
                .and_then(|_| self.stdin.write_all(b"\n"))
                .map_err(|e| {
                    self.alive = false;
                    GrsError::ExifTool(format!("Failed writing to ExifTool stdin: {e}"))
                })?;
        }

        let sentinel = format!("{{ready{seq}}}");
        let exec_cmd = format!("-execute{seq}\n");
        self.stdin
            .write_all(exec_cmd.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| {
                self.alive = false;
                GrsError::ExifTool(format!("Failed flushing ExifTool stdin: {e}"))
            })?;

        let deadline = Instant::now() + timeout;
        let mut stdout = String::new();

        loop {
            let now = Instant::now();
            if now >= deadline {
                self.alive = false;
                return Err(GrsError::ExifTool(format!(
                    "ExifTool timed out after {}ms",
                    timeout.as_millis()
                )));
            }
            let wait = deadline - now;
            match self.stdout_rx.recv_timeout(wait) {
                Ok(Ok(line)) => {
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    if trimmed == sentinel {
                        break;
                    }
                    if let Some(before) = trimmed.strip_suffix(&sentinel) {
                        if !before.is_empty() {
                            stdout.push_str(before);
                            stdout.push('\n');
                        }
                        break;
                    }
                    stdout.push_str(trimmed);
                    stdout.push('\n');
                }
                Ok(Err(e)) => {
                    self.alive = false;
                    return Err(GrsError::ExifTool(format!(
                        "Error reading ExifTool stdout: {e}"
                    )));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    self.alive = false;
                    return Err(GrsError::ExifTool(format!(
                        "ExifTool timed out after {}ms",
                        timeout.as_millis()
                    )));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.alive = false;
                    return Err(GrsError::ExifTool(
                        "ExifTool worker exited unexpectedly".into(),
                    ));
                }
            }
        }

        let stderr_lines = self.stderr_buf.lock().drain(..).collect::<Vec<_>>();
        Ok(ExifToolOutput {
            stdout,
            stderr: stderr_lines.join("\n"),
        })
    }
}

impl Drop for ExifToolWorker {
    fn drop(&mut self) {
        self.terminate();
    }
}

/// Thread-safe pool of persistent `ExifTool -stay_open True -@ -` processes.
pub struct ExifToolPool {
    exe: PathBuf,
    timeout: Duration,
    worker_count: usize,
    seq: AtomicU64,
    idle: Mutex<Vec<ExifToolWorker>>,
    available: Condvar,
}

impl ExifToolPool {
    /// Start a new persistent ExifTool pool with explicit configuration.
    pub fn new(config: ExifToolPoolConfig) -> GrsResult<Self> {
        let exe = match config.executable {
            Some(p) if p.is_file() => p,
            Some(p) => {
                return Err(GrsError::ExifTool(format!(
                    "Configured ExifTool executable not found: {}",
                    p.display()
                )));
            }
            None => discover_exiftool().ok_or_else(|| {
                GrsError::ExifTool(
                    "ExifTool executable not found in Local Programs or PATH".into(),
                )
            })?,
        };

        let worker_count = config.workers.max(1);
        let mut workers = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            workers.push(ExifToolWorker::spawn(&exe)?);
        }

        Ok(Self {
            exe,
            timeout: config.timeout,
            worker_count,
            seq: AtomicU64::new(1),
            idle: Mutex::new(workers),
            available: Condvar::new(),
        })
    }

    /// Convenience constructor using auto-discovered ExifTool and `workers` persistent processes.
    pub fn auto(workers: usize) -> GrsResult<Self> {
        Self::new(ExifToolPoolConfig {
            workers,
            ..Default::default()
        })
    }

    /// Path to the resolved ExifTool executable.
    pub fn executable(&self) -> &Path {
        &self.exe
    }

    /// Number of worker processes in the pool.
    pub fn worker_count(&self) -> usize {
        self.worker_count
    }

    fn checkout(&self) -> ExifToolWorker {
        let mut guard = self.idle.lock();
        loop {
            if let Some(worker) = guard.pop() {
                return worker;
            }
            self.available.wait(&mut guard);
        }
    }

    fn checkin(&self, worker: ExifToolWorker) {
        let mut guard = self.idle.lock();
        guard.push(worker);
        self.available.notify_one();
    }

    /// Execute an arbitrary list of ExifTool arguments on an available worker.
    ///
    /// Automatically restarts the worker if it died or timed out.
    pub fn execute(&self, args: &[String]) -> GrsResult<ExifToolOutput> {
        self.execute_with_timeout(args, self.timeout)
    }

    /// Execute an arbitrary list of ExifTool arguments with an explicit per-call timeout.
    pub fn execute_with_timeout(
        &self,
        args: &[String],
        timeout: Duration,
    ) -> GrsResult<ExifToolOutput> {
        let mut worker = self.checkout();
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);

        let res = if !worker.alive {
            worker.restart()?;
            worker.execute_once(args, seq, timeout)
        } else {
            match worker.execute_once(args, seq, timeout) {
                Ok(out) => Ok(out),
                Err(first_err) => {
                    // Attempt transparent restart + single retry when a worker died unexpectedly
                    if !worker.alive && worker.restart().is_ok() {
                        let retry_seq = self.seq.fetch_add(1, Ordering::Relaxed);
                        worker.execute_once(args, retry_seq, timeout)
                    } else {
                        Err(first_err)
                    }
                }
            }
        };

        if !worker.alive {
            let _ = worker.restart();
        }
        self.checkin(worker);
        res
    }

    /// Query the running ExifTool version string (e.g. `"13.72"`).
    pub fn version(&self) -> GrsResult<String> {
        let out = self.execute(&["-ver".into()])?;
        Ok(out.stdout.trim().to_string())
    }

    /// Apply a [`MetadataPatch`] directly to `path` via the persistent ExifTool pool.
    pub fn apply_patch(
        &self,
        path: &Path,
        patch: &MetadataPatch,
        policy: &WritePolicy,
    ) -> GrsResult<ExifToolOutput> {
        validate_patch_coords(patch)?;

        let orig_timestamps = FileTimestamps::from_path(path);
        let file_len_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);

        let mut args: Vec<String> = Vec::with_capacity(40);
        if !policy.create_backup {
            args.push("-overwrite_original".into());
        }
        if policy.preserve_mtime {
            args.push("-P".into());
        }

        let is_video = PhotoFormat::from_path(path).is_some_and(PhotoFormat::is_video);
        if is_video {
            args.push("-api".into());
            args.push("LargeFileSupport=1".into());
            match (patch.lat.clone(), patch.lon.clone()) {
                (FieldPatch::Set(lat), FieldPatch::Set(lon)) => {
                    let alt = match patch.altitude_m {
                        FieldPatch::Set(a) => Some(a),
                        _ => None,
                    };
                    let coords = match alt {
                        Some(a) => format!("{lat:.6}, {lon:.6}, {a:.3}"),
                        None => format!("{lat:.6}, {lon:.6}"),
                    };
                    args.push(format!("-Keys:GPSCoordinates={coords}"));
                    args.push(format!("-UserData:GPSCoordinates={coords}"));
                    args.push(format!("-QuickTime:GPSCoordinates={coords}"));
                    args.push(format!(
                        "-XMP-exif:GPSLatitude={}",
                        format_xmp_coordinate(lat, true)
                    ));
                    args.push(format!(
                        "-XMP-exif:GPSLongitude={}",
                        format_xmp_coordinate(lon, false)
                    ));
                    if let Some(a) = alt {
                        let ref_val = if a < 0.0 { "1" } else { "0" };
                        args.push(format!("-XMP-exif:GPSAltitude={:.3}", a.abs()));
                        args.push(format!("-XMP-exif:GPSAltitudeRef#={ref_val}"));
                    }
                }
                (FieldPatch::Clear, _) | (_, FieldPatch::Clear) => {
                    args.push("-Keys:GPSCoordinates=".into());
                    args.push("-UserData:GPSCoordinates=".into());
                    args.push("-QuickTime:GPSCoordinates=".into());
                    args.push("-XMP-exif:GPSLatitude=".into());
                    args.push("-XMP-exif:GPSLongitude=".into());
                    args.push("-XMP-exif:GPSAltitude=".into());
                    args.push("-XMP-exif:GPSAltitudeRef=".into());
                }
                _ => {}
            }
        }

        // GPS coordinates (unsigned magnitude + hemisphere ref for EXIF; XMP-exif coordinate)
        if !is_video {
            match patch.lat {
                FieldPatch::Unchanged => {}
                FieldPatch::Set(lat) => {
                    let hemi = if lat < 0.0 { "S" } else { "N" };
                    args.push(format!("-EXIF:GPSLatitude={:.8}", lat.abs()));
                    args.push(format!("-EXIF:GPSLatitudeRef={hemi}"));
                    args.push(format!(
                        "-XMP-exif:GPSLatitude={}",
                        format_xmp_coordinate(lat, true)
                    ));
                }
                FieldPatch::Clear => {
                    args.push("-EXIF:GPSLatitude=".into());
                    args.push("-EXIF:GPSLatitudeRef=".into());
                    args.push("-XMP-exif:GPSLatitude=".into());
                }
            }
            match patch.lon {
                FieldPatch::Unchanged => {}
                FieldPatch::Set(lon) => {
                    let hemi = if lon < 0.0 { "W" } else { "E" };
                    args.push(format!("-EXIF:GPSLongitude={:.8}", lon.abs()));
                    args.push(format!("-EXIF:GPSLongitudeRef={hemi}"));
                    args.push(format!(
                        "-XMP-exif:GPSLongitude={}",
                        format_xmp_coordinate(lon, false)
                    ));
                }
                FieldPatch::Clear => {
                    args.push("-EXIF:GPSLongitude=".into());
                    args.push("-EXIF:GPSLongitudeRef=".into());
                    args.push("-XMP-exif:GPSLongitude=".into());
                }
            }
            match patch.altitude_m {
                FieldPatch::Unchanged => {}
                FieldPatch::Set(alt) => {
                    let ref_val = if alt < 0.0 { "1" } else { "0" };
                    args.push(format!("-EXIF:GPSAltitude={:.3}", alt.abs()));
                    args.push(format!("-EXIF:GPSAltitudeRef#={ref_val}"));
                    args.push(format!("-XMP-exif:GPSAltitude={:.3}", alt.abs()));
                    args.push(format!("-XMP-exif:GPSAltitudeRef#={ref_val}"));
                }
                FieldPatch::Clear => {
                    args.push("-EXIF:GPSAltitude=".into());
                    args.push("-EXIF:GPSAltitudeRef=".into());
                    args.push("-XMP-exif:GPSAltitude=".into());
                    args.push("-XMP-exif:GPSAltitudeRef=".into());
                }
            }
        }
        match patch.heading_deg {
            FieldPatch::Unchanged => {}
            FieldPatch::Set(dir) => {
                let norm = dir.rem_euclid(360.0);
                let ref_str = match patch.heading_ref {
                    FieldPatch::Set(r) => r.as_exif_str(),
                    _ => HeadingRef::TrueNorth.as_exif_str(),
                };
                if !is_video {
                    args.push(format!("-EXIF:GPSImgDirection={norm:.2}"));
                    args.push(format!("-EXIF:GPSImgDirectionRef={ref_str}"));
                }
                args.push(format!("-XMP-exif:GPSImgDirection={norm:.2}"));
                args.push(format!("-XMP-exif:GPSImgDirectionRef={ref_str}"));
            }
            FieldPatch::Clear => {
                if !is_video {
                    args.push("-EXIF:GPSImgDirection=".into());
                    args.push("-EXIF:GPSImgDirectionRef=".into());
                }
                args.push("-XMP-exif:GPSImgDirection=".into());
                args.push("-XMP-exif:GPSImgDirectionRef=".into());
            }
        }
        if let FieldPatch::Set(dlat) = patch.dest_lat {
            let hemi = if dlat < 0.0 { "S" } else { "N" };
            if !is_video {
                args.push(format!("-EXIF:GPSDestLatitude={:.8}", dlat.abs()));
                args.push(format!("-EXIF:GPSDestLatitudeRef={hemi}"));
            }
            args.push(format!(
                "-XMP-exif:GPSDestLatitude={}",
                format_xmp_coordinate(dlat, true)
            ));
        } else if matches!(patch.dest_lat, FieldPatch::Clear) {
            if !is_video {
                args.push("-EXIF:GPSDestLatitude=".into());
                args.push("-EXIF:GPSDestLatitudeRef=".into());
            }
            args.push("-XMP-exif:GPSDestLatitude=".into());
        }
        if let FieldPatch::Set(dlon) = patch.dest_lon {
            let hemi = if dlon < 0.0 { "W" } else { "E" };
            if !is_video {
                args.push(format!("-EXIF:GPSDestLongitude={:.8}", dlon.abs()));
                args.push(format!("-EXIF:GPSDestLongitudeRef={hemi}"));
            }
            args.push(format!(
                "-XMP-exif:GPSDestLongitude={}",
                format_xmp_coordinate(dlon, false)
            ));
        } else if matches!(patch.dest_lon, FieldPatch::Clear) {
            if !is_video {
                args.push("-EXIF:GPSDestLongitude=".into());
                args.push("-EXIF:GPSDestLongitudeRef=".into());
            }
            args.push("-XMP-exif:GPSDestLongitude=".into());
        }

        let write_iptc = !is_video && policy.write_dual_iptc_xmp;

        // Location (XMP + dual IPTC for still images only)
        push_field_patch(
            &mut args,
            &patch.sublocation,
            &["-XMP-iptcCore:Location"],
            write_iptc.then_some("-IPTC:Sub-location"),
        );
        push_field_patch(
            &mut args,
            &patch.city,
            &["-XMP-photoshop:City"],
            write_iptc.then_some("-IPTC:City"),
        );
        push_field_patch(
            &mut args,
            &patch.state,
            &["-XMP-photoshop:State"],
            write_iptc.then_some("-IPTC:Province-State"),
        );
        push_field_patch(
            &mut args,
            &patch.country,
            &["-XMP-photoshop:Country"],
            write_iptc.then_some("-IPTC:Country-PrimaryLocationName"),
        );
        push_field_patch(
            &mut args,
            &patch.country_code,
            &["-XMP-iptcCore:CountryCode"],
            write_iptc.then_some("-IPTC:Country-PrimaryLocationCode"),
        );

        // Editorial
        push_field_patch(
            &mut args,
            &patch.title,
            &["-XMP-dc:Title"],
            write_iptc.then_some("-IPTC:ObjectName"),
        );
        push_field_patch(
            &mut args,
            &patch.caption,
            &["-XMP-dc:Description"],
            write_iptc.then_some("-IPTC:Caption-Abstract"),
        );
        match patch.rating {
            FieldPatch::Unchanged => {}
            FieldPatch::Set(r) => args.push(format!("-XMP-xmp:Rating={r}")),
            FieldPatch::Clear => args.push("-XMP-xmp:Rating=".into()),
        }

        if let Some(repl) = &patch.keywords_replace {
            args.push("-XMP-dc:Subject=".into());
            if write_iptc {
                args.push("-IPTC:Keywords=".into());
            }
            for kw in repl {
                args.push(format!("-XMP-dc:Subject+={kw}"));
                if write_iptc {
                    args.push(format!("-IPTC:Keywords+={kw}"));
                }
            }
        }
        for kw in &patch.keywords_add {
            args.push(format!("-XMP-dc:Subject+={kw}"));
            if write_iptc {
                args.push(format!("-IPTC:Keywords+={kw}"));
            }
        }
        for kw in &patch.keywords_remove {
            args.push(format!("-XMP-dc:Subject-={kw}"));
            if write_iptc {
                args.push(format!("-IPTC:Keywords-={kw}"));
            }
        }

        if write_iptc && policy.iptc_utf8 {
            args.push("-IPTC:CodedCharacterSet=UTF8".into());
        }

        if let Some(shift) = patch.date_shift_secs {
            if shift != 0 {
                let op = if shift > 0 { "+=" } else { "-=" };
                let abs = shift.unsigned_abs();
                let h = abs / 3600;
                let m = (abs % 3600) / 60;
                let s = abs % 60;
                args.push(format!("-AllDates{op}0:0:0 {h:02}:{m:02}:{s:02}"));
            }
        }

        args.push(path.to_string_lossy().into_owned());
        let timeout = if is_video {
            let file_mb = file_len_bytes / (1024 * 1024);
            Duration::from_secs((file_mb / 8).clamp(60, 600))
        } else {
            self.timeout
        };
        let out = self.execute_with_timeout(&args, timeout)?;
        if out.stderr.contains("Error:") || out.stdout.contains("0 image files updated") {
            let mut detail = String::new();
            if !out.stderr.trim().is_empty() {
                detail.push_str(out.stderr.trim());
            }
            if !out.stdout.trim().is_empty() {
                if !detail.is_empty() {
                    detail.push('\n');
                }
                detail.push_str(out.stdout.trim());
            }
            if detail.is_empty() {
                detail.push_str("ExifTool failed without diagnostic output");
            }
            return Err(GrsError::ExifTool(detail));
        }

        // Explicitly restore BOTH CreationTime and LastWriteTime after ExifTool finishes
        // (ExifTool `-P` relies on Perl utime() which doesn't preserve CreationTime on all FS).
        if let Some(ts) = orig_timestamps {
            let _ = ts.apply_to_path(path, policy.preserve_ctime, policy.preserve_mtime);
        }
        Ok(out)
    }
}

fn push_field_patch(
    args: &mut Vec<String>,
    fp: &FieldPatch<String>,
    xmp_tags: &[&str],
    iptc_tag: Option<&str>,
) {
    match fp {
        FieldPatch::Unchanged => {}
        FieldPatch::Set(val) => {
            for t in xmp_tags {
                args.push(format!("{t}={val}"));
            }
            if let Some(it) = iptc_tag {
                args.push(format!("{it}={val}"));
            }
        }
        FieldPatch::Clear => {
            for t in xmp_tags {
                args.push(format!("{t}="));
            }
            if let Some(it) = iptc_tag {
                args.push(format!("{it}="));
            }
        }
    }
}
