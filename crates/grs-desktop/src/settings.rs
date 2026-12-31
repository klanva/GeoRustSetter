use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::paths::AppPaths;

/// Persistent user preferences saved atomically to `<data_dir>/settings.json`.
///
/// Struct-level `#[serde(default)]` guarantees seamless forward/backward compatibility when
/// fields are added or omitted in older `settings.json` files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme_kind: String,
    pub locale: String,
    /// One of `"studio"`, `"grid_split"`, `"map_filmstrip"`.
    pub workspace_preset: String,
    pub right_workbench_ratio: f32,
    pub map_split_ratio: f32,
    pub filmstrip_height: f32,
    /// One of `"preview"`, `"map"`, `"tags"`.
    pub studio_top_slot: String,
    pub swap_grid_map_vertical: bool,
    pub show_sidebar: bool,
    pub grid_card_width: f32,
    pub basemap: String,
    pub show_ru_map_labels: bool,
    pub sort_by: String,
    pub sort_desc: bool,
    pub hover_tooltip_enabled: bool,
    pub hover_tooltip_delay_ms: u32,
    pub hover_tooltip_compact: bool,
    pub disk_cache_enabled: bool,
    pub dismissed_dep_banner: bool,
    pub custom_exiftool_path: Option<PathBuf>,
    pub custom_ffmpeg_path: Option<PathBuf>,
    pub preserve_timestamps: bool,
    pub create_backup: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme_kind: "daylight".to_owned(),
            locale: "ru".to_owned(),
            workspace_preset: "grid_split".to_owned(),
            right_workbench_ratio: 0.42,
            map_split_ratio: 0.48,
            filmstrip_height: 196.0,
            studio_top_slot: "preview".to_owned(),
            swap_grid_map_vertical: false,
            show_sidebar: true,
            grid_card_width: 196.0,
            basemap: "osm".to_owned(),
            show_ru_map_labels: true,
            sort_by: "taken_at".to_owned(),
            sort_desc: false,
            hover_tooltip_enabled: true,
            hover_tooltip_delay_ms: 450,
            hover_tooltip_compact: false,
            disk_cache_enabled: true,
            dismissed_dep_banner: false,
            custom_exiftool_path: None,
            custom_ffmpeg_path: None,
            preserve_timestamps: true,
            create_backup: false,
        }
    }
}

impl AppSettings {
    /// Clamp numeric values and normalize unknown enum strings to safe defaults.
    pub fn sanitize(&mut self) {
        if !self.right_workbench_ratio.is_finite() {
            self.right_workbench_ratio = Self::default().right_workbench_ratio;
        }
        self.right_workbench_ratio = self.right_workbench_ratio.clamp(0.20, 0.75);

        if !self.map_split_ratio.is_finite() {
            self.map_split_ratio = Self::default().map_split_ratio;
        }
        self.map_split_ratio = self.map_split_ratio.clamp(0.15, 0.85);

        if !self.filmstrip_height.is_finite() {
            self.filmstrip_height = Self::default().filmstrip_height;
        }
        self.filmstrip_height = self.filmstrip_height.clamp(120.0, 420.0);

        if !self.grid_card_width.is_finite() {
            self.grid_card_width = Self::default().grid_card_width;
        }
        self.grid_card_width = self.grid_card_width.clamp(100.0, 480.0);

        self.hover_tooltip_delay_ms = self.hover_tooltip_delay_ms.min(3000);

        if !matches!(
            self.workspace_preset.as_str(),
            "studio" | "grid_split" | "map_filmstrip"
        ) {
            self.workspace_preset = "grid_split".to_owned();
        }
        if !matches!(self.studio_top_slot.as_str(), "preview" | "map" | "tags") {
            self.studio_top_slot = "preview".to_owned();
        }
        if !matches!(self.locale.as_str(), "ru" | "en") {
            self.locale = "ru".to_owned();
        }
    }

    /// Load settings from `<data_dir>/settings.json`, returning defaults in `MemoryOnly` mode.
    pub fn load(paths: &AppPaths) -> Self {
        let Some(path) = paths.settings_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    /// Load settings from an explicit file path, returning sanitized defaults on missing or invalid JSON.
    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&raw) {
            Ok(mut settings) => {
                settings.sanitize();
                settings
            }
            Err(err) => {
                warn!(path = %path.display(), error = %err, "Failed to parse settings.json; using defaults");
                Self::default()
            }
        }
    }

    /// Atomically persist settings to `<data_dir>/settings.json` (no-op in `MemoryOnly` mode).
    pub fn save(&self, paths: &AppPaths) -> std::io::Result<()> {
        let Some(path) = paths.settings_path() else {
            return Ok(());
        };
        self.save_to(&path)
    }

    /// Atomically persist settings to an explicit file path via temporary file + rename.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }

        let mut clean = self.clone();
        clean.sanitize();
        let json = serde_json::to_vec_pretty(&clean)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

        let mut tmp_name = path.as_os_str().to_os_string();
        tmp_name.push(format!(".{}.tmp", std::process::id()));
        let tmp_path = PathBuf::from(tmp_name);

        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(&json)?;
        file.sync_all()?;
        drop(file);

        if let Err(err) = fs::rename(&tmp_path, path) {
            // On older filesystems or restrictive NTFS conditions, remove target and retry once.
            if path.exists() {
                let _ = fs::remove_file(path);
                fs::rename(&tmp_path, path)?;
            } else {
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::StorageMode;

    fn temp_dir(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "grs_settings_test_{}_{}_{}",
            name,
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn round_trip_save_and_load() {
        let dir = temp_dir("rt");
        let path = dir.join("settings.json");

        let settings = AppSettings {
            theme_kind: "oled".to_owned(),
            locale: "en".to_owned(),
            workspace_preset: "studio".to_owned(),
            right_workbench_ratio: 0.37,
            map_split_ratio: 0.55,
            filmstrip_height: 224.0,
            studio_top_slot: "map".to_owned(),
            swap_grid_map_vertical: true,
            show_sidebar: false,
            grid_card_width: 240.0,
            basemap: "sat".to_owned(),
            show_ru_map_labels: false,
            sort_by: "file_name".to_owned(),
            sort_desc: true,
            hover_tooltip_enabled: false,
            hover_tooltip_delay_ms: 800,
            hover_tooltip_compact: true,
            disk_cache_enabled: false,
            dismissed_dep_banner: true,
            custom_exiftool_path: Some(PathBuf::from(r"C:\Tools\exiftool.exe")),
            custom_ffmpeg_path: Some(PathBuf::from(r"C:\Tools\ffmpeg.exe")),
            preserve_timestamps: false,
            create_backup: true,
        };

        settings.save_to(&path).expect("save settings");
        let loaded = AppSettings::load_from(&path);
        assert_eq!(loaded, settings);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn partial_json_fills_defaults() {
        let dir = temp_dir("partial");
        let path = dir.join("settings.json");
        fs::write(&path, r#"{"theme_kind":"darkroom","sort_desc":true}"#).unwrap();

        let loaded = AppSettings::load_from(&path);
        assert_eq!(loaded.theme_kind, "darkroom");
        assert!(loaded.sort_desc);
        assert_eq!(loaded.locale, "ru");
        assert_eq!(loaded.workspace_preset, "grid_split");
        assert!(loaded.preserve_timestamps);
        assert!(!loaded.create_backup);
        assert_eq!(loaded.hover_tooltip_delay_ms, 450);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn invalid_json_falls_back_to_default() {
        let dir = temp_dir("invalid");
        let path = dir.join("settings.json");
        fs::write(&path, b"{not json").unwrap();

        let loaded = AppSettings::load_from(&path);
        assert_eq!(loaded, AppSettings::default());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn sanitize_clamps_out_of_range_values() {
        let mut s = AppSettings {
            right_workbench_ratio: 9.0,
            map_split_ratio: f32::NAN,
            filmstrip_height: 10.0,
            grid_card_width: 9999.0,
            hover_tooltip_delay_ms: 99_999,
            workspace_preset: "bogus".to_owned(),
            studio_top_slot: "bogus".to_owned(),
            locale: "zz".to_owned(),
            ..Default::default()
        };
        s.sanitize();
        assert_eq!(s.right_workbench_ratio, 0.75);
        assert_eq!(s.map_split_ratio, 0.48);
        assert_eq!(s.filmstrip_height, 120.0);
        assert_eq!(s.grid_card_width, 480.0);
        assert_eq!(s.hover_tooltip_delay_ms, 3000);
        assert_eq!(s.workspace_preset, "grid_split");
        assert_eq!(s.studio_top_slot, "preview");
        assert_eq!(s.locale, "ru");
    }

    #[test]
    fn memory_only_does_not_write() {
        let dir = temp_dir("mem");
        let paths = AppPaths {
            mode: StorageMode::MemoryOnly,
            exe_dir: dir.clone(),
            data_dir: None,
        };
        let s = AppSettings {
            theme_kind: "oled".to_owned(),
            ..Default::default()
        };
        s.save(&paths).expect("memory-only save is no-op");
        assert!(!dir.join("settings.json").exists());
        assert_eq!(AppSettings::load(&paths), AppSettings::default());
        let _ = fs::remove_dir_all(dir);
    }
}
