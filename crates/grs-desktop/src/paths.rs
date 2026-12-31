use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Storage location mode determining whether and where GeoRustSetter writes state on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageMode {
    /// Stores all databases, caches, logs, settings, and managed tools in `<exe_dir>/data`.
    Portable,
    /// Stores all mutable data in `%LOCALAPPDATA%\GeoRustSetter` (or platform equivalent).
    Installed,
    /// Ephemeral mode: zero disk writes for databases, thumbnails, tiles, logs, or settings.
    MemoryOnly,
}

impl StorageMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Portable => "portable",
            Self::Installed => "installed",
            Self::MemoryOnly => "memory_only",
        }
    }
}

/// Resolved filesystem layout for GeoRustSetter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub mode: StorageMode,
    pub exe_dir: PathBuf,
    pub data_dir: Option<PathBuf>,
}

impl AppPaths {
    /// Auto-detect storage mode from CLI flags, environment variables, and executable directory.
    ///
    /// Precedence:
    /// 1. `--memory-only` or `GRS_NO_DISK_CACHE=1` -> `MemoryOnly`
    /// 2. `--portable` or `GRS_PORTABLE=1` or `<exe_dir>/portable.flag` -> `Portable`
    /// 3. Writable `<exe_dir>/data` directory when `<exe_dir>/Uninstall.exe` is absent -> `Portable`
    /// 4. Otherwise -> `Installed` (`%LOCALAPPDATA%\GeoRustSetter`)
    pub fn detect() -> Self {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let no_disk_cache = env_flag_enabled("GRS_NO_DISK_CACHE");
        let portable_env = env_flag_enabled("GRS_PORTABLE");
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        Self::detect_from(&args, no_disk_cache, portable_env, exe_dir)
    }

    /// Deterministic storage mode detection helper (suitable for unit tests).
    pub fn detect_from(
        args: &[String],
        no_disk_cache_env: bool,
        portable_env: bool,
        exe_dir: PathBuf,
    ) -> Self {
        if no_disk_cache_env || args.iter().any(|a| a == "--memory-only") {
            return Self {
                mode: StorageMode::MemoryOnly,
                exe_dir,
                data_dir: None,
            };
        }

        let portable_data = exe_dir.join("data");
        let explicit_portable = portable_env
            || args.iter().any(|a| a == "--portable")
            || exe_dir.join("portable.flag").exists();

        if explicit_portable {
            return Self {
                mode: StorageMode::Portable,
                exe_dir,
                data_dir: Some(portable_data),
            };
        }

        let has_uninstaller = exe_dir.join("Uninstall.exe").exists();
        if !has_uninstaller && portable_data.is_dir() && is_dir_writable(&portable_data) {
            return Self {
                mode: StorageMode::Portable,
                exe_dir,
                data_dir: Some(portable_data),
            };
        }

        let installed_root = dirs::data_local_dir()
            .unwrap_or_else(|| exe_dir.clone())
            .join("GeoRustSetter");
        Self {
            mode: StorageMode::Installed,
            exe_dir,
            data_dir: Some(installed_root),
        }
    }

    /// Create an `AppPaths` instance pinned to `MemoryOnly` while preserving `exe_dir`.
    pub fn as_memory_only(&self) -> Self {
        Self {
            mode: StorageMode::MemoryOnly,
            exe_dir: self.exe_dir.clone(),
            data_dir: None,
        }
    }

    #[inline]
    pub const fn is_memory_only(&self) -> bool {
        matches!(self.mode, StorageMode::MemoryOnly)
    }

    #[inline]
    pub fn data_dir(&self) -> Option<&Path> {
        self.data_dir.as_deref()
    }

    pub fn catalog_db_path(&self) -> Option<PathBuf> {
        self.data_dir.as_ref().map(|d| d.join("catalog.db"))
    }

    pub fn thumbs_db_path(&self) -> Option<PathBuf> {
        self.data_dir.as_ref().map(|d| d.join("thumbs.redb"))
    }

    pub fn map_tiles_dir(&self) -> Option<PathBuf> {
        self.data_dir.as_ref().map(|d| d.join("map_tiles"))
    }

    pub fn geonames_cache_path(&self) -> Option<PathBuf> {
        self.data_dir.as_ref().map(|d| d.join("geonames.grsgeo"))
    }

    pub fn settings_path(&self) -> Option<PathBuf> {
        self.data_dir.as_ref().map(|d| d.join("settings.json"))
    }

    pub fn logs_dir(&self) -> Option<PathBuf> {
        self.data_dir.as_ref().map(|d| d.join("logs"))
    }

    #[allow(dead_code)]
    pub fn log_file_path(&self) -> Option<PathBuf> {
        self.logs_dir().map(|d| d.join("georustsetter.log"))
    }

    pub fn tools_dir(&self) -> Option<PathBuf> {
        self.data_dir.as_ref().map(|d| d.join("tools"))
    }

    pub fn exe_tools_dir(&self) -> PathBuf {
        self.exe_dir.join("tools")
    }

    /// Locate bundled GeoNames source data next to the executable or inside `data_dir`.
    pub fn bundled_geonames_dir(&self) -> Option<PathBuf> {
        let mut candidates = vec![
            self.exe_dir.join("data").join("geonames"),
            self.exe_dir.join("geonames"),
        ];
        if let Some(d) = &self.data_dir {
            candidates.push(d.join("geonames"));
        }
        candidates.into_iter().find(|p| p.is_dir())
    }

    /// Ensure writable subdirectories exist when disk persistence is enabled.
    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        let Some(root) = &self.data_dir else {
            return Ok(());
        };
        fs::create_dir_all(root)?;
        fs::create_dir_all(root.join("logs"))?;
        fs::create_dir_all(root.join("map_tiles"))?;
        fs::create_dir_all(root.join("tools"))?;
        Ok(())
    }
}

/// Disk footprint breakdown across GeoRustSetter's data subdirectories and databases.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheBreakdown {
    pub catalog_bytes: u64,
    pub thumbs_bytes: u64,
    pub map_tiles_bytes: u64,
    pub geonames_bytes: u64,
    pub logs_bytes: u64,
    pub tools_bytes: u64,
}

impl CacheBreakdown {
    /// Combined size of regenerable caches and logs (excluding managed external tools).
    #[allow(dead_code)]
    pub const fn total_cache_bytes(&self) -> u64 {
        self.catalog_bytes
            + self.thumbs_bytes
            + self.map_tiles_bytes
            + self.geonames_bytes
            + self.logs_bytes
    }

    /// Total size including managed ExifTool/FFmpeg binaries.
    #[allow(dead_code)]
    pub const fn total_bytes(&self) -> u64 {
        self.total_cache_bytes() + self.tools_bytes
    }
}

/// Measure disk usage of each GeoRustSetter cache/data component.
///
/// Returns zeroed metrics immediately in `MemoryOnly` mode without touching the filesystem.
pub fn compute_cache_breakdown(paths: &AppPaths) -> CacheBreakdown {
    if paths.is_memory_only() {
        return CacheBreakdown::default();
    }

    let catalog_bytes = paths
        .catalog_db_path()
        .map(|base| {
            let mut sum = file_len(&base);
            let mut wal = base.clone().into_os_string();
            wal.push("-wal");
            sum += file_len(Path::new(&wal));
            let mut shm = base.into_os_string();
            shm.push("-shm");
            sum += file_len(Path::new(&shm));
            sum
        })
        .unwrap_or(0);

    let thumbs_bytes = paths.thumbs_db_path().map(|p| file_len(&p)).unwrap_or(0);
    let map_tiles_bytes = paths
        .map_tiles_dir()
        .map(|d| dir_size_bytes(&d))
        .unwrap_or(0);
    let geonames_bytes = paths
        .geonames_cache_path()
        .map(|p| file_len(&p))
        .unwrap_or(0);
    let logs_bytes = paths.logs_dir().map(|d| dir_size_bytes(&d)).unwrap_or(0);
    let tools_bytes = paths.tools_dir().map(|d| dir_size_bytes(&d)).unwrap_or(0);

    CacheBreakdown {
        catalog_bytes,
        thumbs_bytes,
        map_tiles_bytes,
        geonames_bytes,
        logs_bytes,
        tools_bytes,
    }
}

fn env_flag_enabled(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".grs_probe_{}", std::process::id()));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn dir_size_bytes(dir: &Path) -> u64 {
    if !dir.is_dir() {
        return 0;
    }
    walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "grs_paths_test_{}_{}_{}",
            name,
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).expect("create temp dir");
        base
    }

    #[test]
    fn memory_only_wins_precedence() {
        let dir = temp_dir("mem");
        fs::write(dir.join("portable.flag"), b"").unwrap();
        let args = vec!["--memory-only".to_owned(), "--portable".to_owned()];
        let paths = AppPaths::detect_from(&args, false, true, dir.clone());
        assert_eq!(paths.mode, StorageMode::MemoryOnly);
        assert!(paths.data_dir.is_none());
        assert!(paths.catalog_db_path().is_none());
        assert!(paths.thumbs_db_path().is_none());
        assert!(paths.settings_path().is_none());
        assert_eq!(compute_cache_breakdown(&paths), CacheBreakdown::default());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn memory_only_env_disables_disk() {
        let dir = temp_dir("mem_env");
        let paths = AppPaths::detect_from(&[], true, false, dir.clone());
        assert_eq!(paths.mode, StorageMode::MemoryOnly);
        assert!(paths.is_memory_only());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn portable_flag_file_activates_portable() {
        let dir = temp_dir("flag");
        fs::write(dir.join("portable.flag"), b"").unwrap();
        fs::write(dir.join("Uninstall.exe"), b"").unwrap();
        let paths = AppPaths::detect_from(&[], false, false, dir.clone());
        assert_eq!(paths.mode, StorageMode::Portable);
        assert_eq!(paths.data_dir.as_deref(), Some(dir.join("data").as_path()));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn writable_data_dir_without_uninstaller_is_portable() {
        let dir = temp_dir("auto_portable");
        fs::create_dir_all(dir.join("data")).unwrap();
        let paths = AppPaths::detect_from(&[], false, false, dir.clone());
        assert_eq!(paths.mode, StorageMode::Portable);
        assert_eq!(
            paths.catalog_db_path(),
            Some(dir.join("data").join("catalog.db"))
        );
        assert_eq!(
            paths.thumbs_db_path(),
            Some(dir.join("data").join("thumbs.redb"))
        );
        assert_eq!(
            paths.map_tiles_dir(),
            Some(dir.join("data").join("map_tiles"))
        );
        assert_eq!(
            paths.geonames_cache_path(),
            Some(dir.join("data").join("geonames.grsgeo"))
        );
        assert_eq!(
            paths.settings_path(),
            Some(dir.join("data").join("settings.json"))
        );
        assert_eq!(paths.logs_dir(), Some(dir.join("data").join("logs")));
        assert_eq!(paths.tools_dir(), Some(dir.join("data").join("tools")));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn data_dir_with_uninstaller_is_installed() {
        let dir = temp_dir("installed");
        fs::create_dir_all(dir.join("data")).unwrap();
        fs::write(dir.join("Uninstall.exe"), b"").unwrap();
        let paths = AppPaths::detect_from(&[], false, false, dir.clone());
        assert_eq!(paths.mode, StorageMode::Installed);
        assert!(paths
            .data_dir
            .as_ref()
            .is_some_and(|p| p.ends_with("GeoRustSetter")));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn cache_breakdown_sums_components() {
        let dir = temp_dir("breakdown");
        let data = dir.join("data");
        fs::create_dir_all(data.join("map_tiles/osm")).unwrap();
        fs::create_dir_all(data.join("logs")).unwrap();
        fs::create_dir_all(data.join("tools/exiftool")).unwrap();
        fs::write(data.join("catalog.db"), vec![1u8; 100]).unwrap();
        fs::write(data.join("catalog.db-wal"), vec![2u8; 40]).unwrap();
        fs::write(data.join("thumbs.redb"), vec![3u8; 250]).unwrap();
        fs::write(data.join("map_tiles/osm/tile.png"), vec![4u8; 80]).unwrap();
        fs::write(data.join("geonames.grsgeo"), vec![5u8; 60]).unwrap();
        fs::write(data.join("logs/georustsetter.log"), vec![6u8; 30]).unwrap();
        fs::write(data.join("tools/exiftool/exiftool.exe"), vec![7u8; 500]).unwrap();

        let paths = AppPaths {
            mode: StorageMode::Portable,
            exe_dir: dir.clone(),
            data_dir: Some(data),
        };
        let bd = compute_cache_breakdown(&paths);
        assert_eq!(bd.catalog_bytes, 140);
        assert_eq!(bd.thumbs_bytes, 250);
        assert_eq!(bd.map_tiles_bytes, 80);
        assert_eq!(bd.geonames_bytes, 60);
        assert_eq!(bd.logs_bytes, 30);
        assert_eq!(bd.tools_bytes, 500);
        assert_eq!(bd.total_cache_bytes(), 560);
        assert_eq!(bd.total_bytes(), 1060);
        let _ = fs::remove_dir_all(dir);
    }
}
