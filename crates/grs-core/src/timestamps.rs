use std::fs::{File, FileTimes, Metadata, OpenOptions};
use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};

#[cfg(windows)]
const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;

/// Captured NTFS/POSIX file timestamps preserved across atomic temp-file replacements
/// and external ExifTool invocations.
#[derive(Debug, Clone, Copy, Default)]
pub struct FileTimestamps {
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
}

impl FileTimestamps {
    /// Capture both `created` and `modified` timestamps from already-fetched file metadata.
    pub fn from_metadata(meta: &Metadata) -> Self {
        Self {
            created: meta.created().ok(),
            modified: meta.modified().ok(),
        }
    }

    /// Capture both `created` and `modified` timestamps from a filesystem path.
    pub fn from_path(path: &Path) -> Option<Self> {
        std::fs::metadata(path).ok().map(|m| Self::from_metadata(&m))
    }

    /// Apply preserved timestamps to an open file handle.
    ///
    /// On Windows, setting `CreationTime` via `FileTimesExt::set_created` **before**
    /// `NamedTempFile::persist()` prevents `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`
    /// from overwriting the original creation timestamp with `now()`.
    pub fn apply_to_file(
        &self,
        file: &File,
        preserve_ctime: bool,
        preserve_mtime: bool,
    ) -> io::Result<()> {
        let mut any = false;
        let mut times = FileTimes::new();

        if preserve_mtime {
            if let Some(mt) = self.modified {
                times = times.set_modified(mt);
                any = true;
            }
        }

        #[cfg(windows)]
        if preserve_ctime {
            if let Some(ct) = self.created {
                times = times.set_created(ct);
                any = true;
            }
        }

        #[cfg(not(windows))]
        let _ = preserve_ctime;

        if !any {
            return Ok(());
        }
        file.set_times(times)
    }

    /// Apply preserved timestamps to a file on disk by path.
    ///
    /// On Windows, opens with `FILE_WRITE_ATTRIBUTES` (`0x0100`) only so we don't need
    /// full data-write access and won't bump `LastWriteTime`.
    pub fn apply_to_path(
        &self,
        path: &Path,
        preserve_ctime: bool,
        preserve_mtime: bool,
    ) -> io::Result<()> {
        if !preserve_ctime && !preserve_mtime {
            return Ok(());
        }
        #[cfg(windows)]
        let file = OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .open(path)?;

        #[cfg(not(windows))]
        let file = OpenOptions::new().write(true).open(path)?;

        self.apply_to_file(&file, preserve_ctime, preserve_mtime)
    }
}

/// Convert a [`SystemTime`] to signed Unix nanoseconds (saturated to `i64`).
pub fn system_time_to_unix_ns(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_nanos()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_nanos()).unwrap_or(i64::MAX),
    }
}

/// Extract `mtime_ns` from filesystem metadata (`0` if unavailable).
pub fn metadata_mtime_ns(meta: &Metadata) -> i64 {
    meta.modified().ok().map(system_time_to_unix_ns).unwrap_or(0)
}

/// Extract `ctime_ns` (creation/birth time) from filesystem metadata when supported by the OS/FS.
pub fn metadata_ctime_ns(meta: &Metadata) -> Option<i64> {
    meta.created().ok().map(system_time_to_unix_ns)
}

/// Retry an I/O operation on transient Windows `ERROR_SHARING_VIOLATION` (OS error 32)
/// caused by Explorer thumbnails, Photos app, or Defender scanning the file briefly.
pub fn retry_on_sharing_violation<T, F>(mut op: F) -> io::Result<T>
where
    F: FnMut() -> io::Result<T>,
{
    const BACKOFFS_MS: [u64; 3] = [50, 150, 300];
    let mut attempt = 0usize;
    loop {
        match op() {
            Ok(val) => return Ok(val),
            Err(err) if is_sharing_violation(&err) && attempt < BACKOFFS_MS.len() => {
                std::thread::sleep(Duration::from_millis(BACKOFFS_MS[attempt]));
                attempt += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

#[inline]
pub fn is_sharing_violation(err: &io::Error) -> bool {
    #[cfg(windows)]
    {
        err.raw_os_error() == Some(32)
    }
    #[cfg(not(windows))]
    {
        let _ = err;
        false
    }
}
