use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use egui::{
    Color32, CornerRadius, CursorIcon, FontId, Id, Key, Margin, Pos2, Rect, RichText, Sense,
    Stroke, Ui, Vec2,
};
use grs_core::{
    apply_metadata_batch, apply_patch_to_record, classify_write_error, metadata_ctime_ns,
    metadata_mtime_ns, read_all_tags, read_photo_metadata, read_photo_metadata_with_known_sidecars,
    sidecar_lookup_key, sync_buddy_files, BuddySyncOptions, ExifToolPool, ExifToolPoolConfig,
    FieldPatch, FileWriteFailure, MetadataPatch, MetadataWriteJob, PhotoFormat, PhotoRecord,
    RawTagEntry, RawWriteMode, WritePolicy,
};
use grs_geo::{
    export_photos_csv, export_photos_gpx, export_photos_kml, load_track, simplify_track,
    sync_photos_to_tracks, GeoLang, OfflineGeocoder, Track, TrackSyncOptions,
};
use grs_index::{CatalogDb, FavoriteLocation, FileStat, NewFavoriteLocation, UndoEntry};
use grs_thumb::{ThumbEngine, ThumbVariant};
use walkdir::WalkDir;

use crate::deps::{check_dependencies, install_tool_blocking, DepsStatus, DownloadProgress, ToolKind};
use crate::grid::{
    format_file_size, show_filmstrip, show_photo_browser, FormatQuickFilter, GpsQuickFilter,
    GridAction, GridState, HoverCardConfig, PhotoContextAction, SortBy, ViewMode,
};
use crate::i18n::{Locale, Texts};
use crate::inspector::{
    show_all_tags_tab, show_inspector, show_preview_pane, InspectorAction, InspectorDraft,
};
use crate::logging::AppLogger;
use crate::map_view::{show_map_pane, BasemapKind, MapAction, MapState};
use crate::paths::{compute_cache_breakdown, AppPaths, CacheBreakdown, StorageMode};
use crate::settings::AppSettings;
use crate::sort::compare_photos;
use crate::theme::{
    draw_check_glyph, draw_close_glyph, draw_gear_glyph, draw_plus_glyph, draw_redo_glyph,
    draw_sidebar_glyph, draw_swap_glyph, draw_undo_glyph, draw_warning_glyph, dropdown_button,
    icon_toolbar_button, paint_brand_mark, question_help_button, section_heading,
    segmented_button, segmented_frame, small_icon_button, theme_sun_moon_toggle, CustomThemeSeeds,
    Palette, ThemeKind, FONT_BODY, FONT_META, FONT_SUBHEAD,
};
use crate::thumbs::ThumbTextureManager;
use crate::win32_dwm;

const TAGS_CACHE_CAPACITY: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum WorkspacePreset {
    Studio,
    #[default]
    GridSplit,
    MapFilmstrip,
}

impl WorkspacePreset {
    fn from_key(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "studio" => Self::Studio,
            "map_filmstrip" => Self::MapFilmstrip,
            _ => Self::GridSplit,
        }
    }

    fn as_key(self) -> &'static str {
        match self {
            Self::Studio => "studio",
            Self::GridSplit => "grid_split",
            Self::MapFilmstrip => "map_filmstrip",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum StudioSlot {
    #[default]
    Preview,
    Map,
    Tags,
}

impl StudioSlot {
    fn from_key(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "map" => Self::Map,
            "tags" => Self::Tags,
            _ => Self::Preview,
        }
    }

    fn as_key(self) -> &'static str {
        match self {
            Self::Preview => "preview",
            Self::Map => "map",
            Self::Tags => "tags",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Preview => Self::Map,
            Self::Map => Self::Tags,
            Self::Tags => Self::Preview,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SettingsTab {
    #[default]
    Workspace,
    HoverCard,
    CacheAndWrite,
    Components,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum LogFilter {
    #[default]
    All,
    Errors,
    Warnings,
}

#[derive(Debug, Clone, Default)]
pub struct LaunchConfig {
    pub initial_folder: Option<PathBuf>,
    pub initial_track: Option<PathBuf>,
    pub initial_theme: Option<ThemeKind>,
    pub initial_locale: Option<Locale>,
}

impl LaunchConfig {
    pub fn from_args_and_env() -> Self {
        Self::parse(std::env::args_os().nth(1), |key| std::env::var(key).ok())
    }

    fn parse(arg: Option<std::ffi::OsString>, env: impl Fn(&str) -> Option<String>) -> Self {
        let mut cfg = Self::default();
        if let Some(arg1) = arg {
            let p = PathBuf::from(arg1);
            if p.exists() {
                cfg.initial_folder = Some(p);
            }
        }
        if let Some(folder) = env("GRS_OPEN_FOLDER") {
            let p = PathBuf::from(folder.trim());
            if p.exists() {
                cfg.initial_folder = Some(p);
            }
        }
        if let Some(track) = env("GRS_OPEN_TRACK") {
            let p = PathBuf::from(track.trim());
            if p.exists() {
                cfg.initial_track = Some(p);
            }
        }
        if let Some(theme) = env("GRS_THEME") {
            cfg.initial_theme = Some(ThemeKind::from_str_loose(&theme));
        }
        if let Some(locale) = env("GRS_LOCALE") {
            cfg.initial_locale = Some(Locale::from_str_loose(&locale));
        }
        cfg
    }
}

struct ActiveScan {
    generation: u64,
    cancel: Arc<AtomicBool>,
    total: usize,
    done: usize,
    warm_hits: usize,
}

enum BgEvent {
    ScanSkeleton {
        generation: u64,
        folder: Option<PathBuf>,
        skeletons: Vec<PhotoRecord>,
        phase1_ms: u64,
    },
    ScanWarmBatch {
        generation: u64,
        records: Vec<PhotoRecord>,
    },
    ScanChunk {
        generation: u64,
        records: Vec<PhotoRecord>,
    },
    ScanFinished {
        generation: u64,
        scan_ms: u64,
        warm_hits: usize,
        total: usize,
    },
    TagsLoaded {
        path: PathBuf,
        tags: Vec<RawTagEntry>,
    },
    GeocoderReady(Arc<OfflineGeocoder>),
    TrackLoaded {
        full: Track,
        display: Track,
    },
    SaveFinished {
        updated: Vec<PhotoRecord>,
        succeeded: usize,
        failed: usize,
        wall_ms: u64,
        bytes_written: u64,
        failures: Vec<FileWriteFailure>,
    },
    DepsChecked(DepsStatus),
    ToolProgress(DownloadProgress),
    ToolFinished {
        tool: ToolKind,
        result: Result<crate::deps::ToolStatus, String>,
    },
    Toast {
        text: String,
        is_error: bool,
    },
}

#[derive(PartialEq)]
struct ViewKey {
    search: String,
    gps: GpsQuickFilter,
    format: FormatQuickFilter,
    min_rating: i8,
    nearby_origin: Option<(i32, i32)>,
    sort: SortBy,
    descending: bool,
    locale: Locale,
    data_revision: u64,
}

type DwmState = (bool, [u8; 3], [u8; 3], [u8; 3]);

pub struct GeoRustSetterApp {
    base_paths: AppPaths,
    effective_paths: AppPaths,
    settings: AppSettings,
    settings_dirty: bool,
    logger: AppLogger,

    locale: Locale,
    theme_kind: ThemeKind,
    custom_theme: CustomThemeSeeds,
    theme_applied: bool,
    last_dwm_state: Option<DwmState>,

    // Workspace layout & persisted SplitPane state
    preset: WorkspacePreset,
    show_sidebar: bool,
    right_workbench_ratio: f32,
    map_split_ratio: f32,
    filmstrip_height: f32,
    studio_top_slot: StudioSlot,
    studio_bottom_tab: StudioSlot,
    swap_grid_map_vertical: bool,
    grid_card_width: f32,
    show_ru_map_labels: bool,
    last_grid_cols: usize,
    grid_state: GridState,

    // Photo collection & incremental streaming state
    current_folder: Option<PathBuf>,
    photos: Vec<PhotoRecord>,
    photo_index: HashMap<PathBuf, usize>,
    visible: Arc<Vec<PhotoRecord>>,
    tagged_count: usize,
    data_revision: u64,
    last_view_rebuild: Instant,
    view_key: Option<ViewKey>,
    recursive: bool,
    dirty_patches: HashMap<PathBuf, MetadataPatch>,
    selected_paths: HashSet<PathBuf>,
    active_path: Option<PathBuf>,
    hovered_path: Option<PathBuf>,
    copied_patch: Option<MetadataPatch>,
    active_scan: Option<ActiveScan>,
    scan_generation_seq: u64,

    // Filters & sorting
    gps_filter: GpsQuickFilter,
    format_filter: FormatQuickFilter,
    search_text: String,
    min_rating: i8,
    nearby_50km: bool,
    nearby_origin: Option<(f64, f64, String)>,
    view_mode: ViewMode,
    sort_by: SortBy,
    sort_desc: bool,

    // Engines & persisted favorites
    catalog: Arc<CatalogDb>,
    favorites: Vec<FavoriteLocation>,
    new_favorite_name: String,
    thumbs: ThumbTextureManager,
    geocoder: Option<Arc<OfflineGeocoder>>,
    exiftool: Option<Arc<ExifToolPool>>,
    policy: WritePolicy,

    // Dependencies & installer state
    deps_status: DepsStatus,
    deps_checked: bool,
    installing_tool: Option<(ToolKind, Arc<AtomicBool>, DownloadProgress)>,

    // Map & Tracks
    map_state: MapState,
    tracks_full: Vec<Track>,
    tracks_display: Vec<Track>,

    // Inspector & 16-file LRU tags cache (zero 2-frame flicker on selection change!)
    inspector_draft: InspectorDraft,
    active_all_tags_path: Option<PathBuf>,
    active_all_tags: Vec<RawTagEntry>,
    tags_loading: bool,
    tags_cache: VecDeque<(PathBuf, Vec<RawTagEntry>)>,

    // Modals & drawers
    show_theme_modal: bool,
    show_gpx_modal: bool,
    show_preview_modal: bool,
    show_settings_modal: bool,
    settings_tab: SettingsTab,
    show_log_modal: bool,
    log_filter: LogFilter,
    log_search: String,
    error_modal_items: Option<(usize, Vec<FileWriteFailure>)>,
    cache_breakdown: CacheBreakdown,
    gpx_opts: TrackSyncOptions,
    theme_json_buf: String,

    // Background channel & status
    bg_tx: Sender<BgEvent>,
    bg_rx: Receiver<BgEvent>,
    is_saving: bool,
    last_scan_ms: u64,
    last_warm_hits: usize,
    last_save_ms: u64,
    last_save_files: usize,
    toast_msg: Option<(String, bool, Instant)>,
    pending_launch: Option<LaunchConfig>,
}

impl GeoRustSetterApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        launch: LaunchConfig,
        base_paths: AppPaths,
        effective_paths: AppPaths,
        mut settings: AppSettings,
        logger: AppLogger,
    ) -> Self {
        settings.sanitize();

        let catalog = Arc::new(if let Some(db_path) = effective_paths.catalog_db_path() {
            CatalogDb::open(&db_path)
                .unwrap_or_else(|_| CatalogDb::open_in_memory().expect("in-memory catalog"))
        } else {
            CatalogDb::open_in_memory().expect("in-memory catalog")
        });
        let favorites = catalog.list_favorites().unwrap_or_default();

        let thumb_engine = Arc::new(if let Some(tb_path) = effective_paths.thumbs_db_path() {
            ThumbEngine::open(&tb_path)
                .unwrap_or_else(|_| ThumbEngine::in_memory().expect("in-memory thumbs"))
        } else {
            ThumbEngine::in_memory().expect("in-memory thumbs")
        });

        let locale = launch
            .initial_locale
            .unwrap_or_else(|| Locale::from_str_loose(&settings.locale));
        let theme_kind = launch
            .initial_theme
            .unwrap_or_else(|| ThemeKind::from_str_loose(&settings.theme_kind));
        let custom_theme = CustomThemeSeeds::default();
        let pal = Palette::for_kind(theme_kind, &custom_theme);
        pal.apply_to_ctx(&cc.egui_ctx);

        let mut map_state = MapState::new(&cc.egui_ctx, effective_paths.map_tiles_dir());
        map_state.basemap = BasemapKind::from_key(&settings.basemap);

        let (bg_tx, bg_rx) = mpsc::channel();

        // Background load of offline GeoNames KD-tree (GRSGEO03 with Russian names)
        {
            let tx = bg_tx.clone();
            let ctx = cc.egui_ctx.clone();
            let bundled_dir = effective_paths.bundled_geonames_dir();
            let cache_bin = effective_paths.geonames_cache_path();
            rayon::spawn(move || {
                let geocoder = bundled_dir
                    .and_then(|dir| {
                        if let Some(cache) = cache_bin {
                            OfflineGeocoder::load_or_build_cache(&dir, &cache).ok()
                        } else {
                            OfflineGeocoder::from_geonames_dir(&dir).ok()
                        }
                    })
                    .unwrap_or_else(OfflineGeocoder::builtin_fallback);
                let _ = tx.send(BgEvent::GeocoderReady(Arc::new(geocoder)));
                ctx.request_repaint();
            });
        }

        // Non-blocking startup dependency check (ExifTool & FFmpeg)
        {
            let tx = bg_tx.clone();
            let ctx = cc.egui_ctx.clone();
            let paths_clone = effective_paths.clone();
            let custom_et = settings.custom_exiftool_path.clone();
            let custom_ff = settings.custom_ffmpeg_path.clone();
            std::thread::Builder::new()
                .name("grs-deps-check".into())
                .spawn(move || {
                    let st = check_dependencies(
                        &paths_clone,
                        custom_et.as_deref(),
                        custom_ff.as_deref(),
                    );
                    let _ = tx.send(BgEvent::DepsChecked(st));
                    ctx.request_repaint();
                })
                .ok();
        }

        let cache_breakdown = compute_cache_breakdown(&effective_paths);
        let policy = WritePolicy {
            preserve_mtime: settings.preserve_timestamps,
            preserve_ctime: settings.preserve_timestamps,
            create_backup: settings.create_backup,
            ..Default::default()
        };
        let preset = WorkspacePreset::from_key(&settings.workspace_preset);
        let studio_top_slot = StudioSlot::from_key(&settings.studio_top_slot);
        let studio_bottom_tab = match studio_top_slot {
            StudioSlot::Map => StudioSlot::Tags,
            _ => StudioSlot::Map,
        };
        let sort_by = SortBy::from_key(&settings.sort_by);
        let theme_json_buf = serde_json::to_string_pretty(&custom_theme).unwrap_or_default();

        Self {
            base_paths,
            effective_paths,
            locale,
            theme_kind,
            custom_theme,
            theme_applied: true,
            last_dwm_state: None,
            preset,
            show_sidebar: settings.show_sidebar,
            right_workbench_ratio: settings.right_workbench_ratio,
            map_split_ratio: settings.map_split_ratio,
            filmstrip_height: settings.filmstrip_height,
            studio_top_slot,
            studio_bottom_tab,
            swap_grid_map_vertical: settings.swap_grid_map_vertical,
            grid_card_width: settings.grid_card_width,
            show_ru_map_labels: settings.show_ru_map_labels,
            last_grid_cols: 2,
            grid_state: GridState::default(),
            current_folder: None,
            photos: Vec::new(),
            photo_index: HashMap::new(),
            visible: Arc::new(Vec::new()),
            tagged_count: 0,
            data_revision: 1,
            last_view_rebuild: Instant::now(),
            view_key: None,
            recursive: true,
            dirty_patches: HashMap::new(),
            selected_paths: HashSet::new(),
            active_path: None,
            hovered_path: None,
            copied_patch: None,
            active_scan: None,
            scan_generation_seq: 0,
            gps_filter: GpsQuickFilter::All,
            format_filter: FormatQuickFilter::All,
            search_text: String::new(),
            min_rating: 0,
            nearby_50km: false,
            nearby_origin: None,
            view_mode: ViewMode::Grid,
            sort_by,
            sort_desc: settings.sort_desc,
            catalog,
            favorites,
            new_favorite_name: String::new(),
            thumbs: ThumbTextureManager::new(thumb_engine),
            geocoder: None,
            exiftool: None,
            policy,
            deps_status: DepsStatus::default(),
            deps_checked: false,
            installing_tool: None,
            map_state,
            tracks_full: Vec::new(),
            tracks_display: Vec::new(),
            inspector_draft: InspectorDraft::default(),
            active_all_tags_path: None,
            active_all_tags: Vec::new(),
            tags_loading: false,
            tags_cache: VecDeque::new(),
            show_theme_modal: false,
            show_gpx_modal: false,
            show_preview_modal: false,
            show_settings_modal: false,
            settings_tab: SettingsTab::Workspace,
            show_log_modal: false,
            log_filter: LogFilter::All,
            log_search: String::new(),
            error_modal_items: None,
            cache_breakdown,
            gpx_opts: TrackSyncOptions::default(),
            theme_json_buf,
            bg_tx,
            bg_rx,
            is_saving: false,
            last_scan_ms: 0,
            last_warm_hits: 0,
            last_save_ms: 0,
            last_save_files: 0,
            toast_msg: None,
            pending_launch: Some(launch),
            settings,
            settings_dirty: false,
            logger,
        }
    }

    fn sync_and_save_settings(&mut self) {
        self.settings.theme_kind = self.theme_kind.as_key().to_owned();
        self.settings.locale = self.locale.as_key().to_owned();
        self.settings.workspace_preset = self.preset.as_key().to_owned();
        self.settings.right_workbench_ratio = self.right_workbench_ratio;
        self.settings.map_split_ratio = self.map_split_ratio;
        self.settings.filmstrip_height = self.filmstrip_height;
        self.settings.studio_top_slot = self.studio_top_slot.as_key().to_owned();
        self.settings.swap_grid_map_vertical = self.swap_grid_map_vertical;
        self.settings.show_sidebar = self.show_sidebar;
        self.settings.grid_card_width = self.grid_card_width;
        self.settings.basemap = self.map_state.basemap.as_key().to_owned();
        self.settings.show_ru_map_labels = self.show_ru_map_labels;
        self.settings.sort_by = self.sort_by.as_key().to_owned();
        self.settings.sort_desc = self.sort_desc;
        self.settings.preserve_timestamps = self.policy.preserve_mtime && self.policy.preserve_ctime;
        self.settings.create_backup = self.policy.create_backup;
        self.settings.sanitize();
        // Persist settings when base_paths supports disk storage (so toggling disk_cache_enabled
        // back ON from the UI works cleanly, while CLI/env MemoryOnly stays strictly zero-write).
        if self.base_paths.mode != StorageMode::MemoryOnly {
            if let Err(e) = self.settings.save(&self.base_paths) {
                self.logger
                    .push_warn("settings", format!("Failed to save settings.json: {e}"));
            }
        }
        self.settings_dirty = false;
    }

    fn mark_settings_dirty(&mut self) {
        self.settings_dirty = true;
    }

    fn mark_data_changed(&mut self) {
        self.data_revision = self.data_revision.wrapping_add(1);
    }

    fn push_toast(&mut self, text: impl Into<String>, is_error: bool) {
        let msg = text.into();
        if is_error {
            self.logger.push_error("ui", &msg);
        } else {
            self.logger.push_info("ui", &msg);
        }
        self.toast_msg = Some((msg, is_error, Instant::now()));
    }

    fn rebuild_photo_index(&mut self) {
        self.photo_index.clear();
        self.photo_index.reserve(self.photos.len());
        for (i, p) in self.photos.iter().enumerate() {
            self.photo_index.insert(p.path.clone(), i);
        }
    }

    fn pick_and_open_folder(&mut self, ctx: &egui::Context) {
        if !self.dirty_patches.is_empty() || self.is_saving {
            return;
        }
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            self.open_folder_async(ctx, dir);
        }
    }

    fn pick_and_open_files(&mut self, ctx: &egui::Context) {
        if !self.dirty_patches.is_empty() || self.is_saving {
            return;
        }
        let txt = Texts(self.locale);
        if let Some(files) = rfd::FileDialog::new()
            .add_filter(
                txt.t(
                    "Все медиа (JPEG, PNG, MP4, RAW)",
                    "All Media (JPEG, PNG, MP4, RAW)",
                ),
                &[
                    "jpg", "jpeg", "jpe", "png", "mp4", "mov", "m4v", "dng", "cr2", "cr3", "nef",
                    "arw", "raf", "orf", "rw2", "pef", "tif", "tiff", "webp", "heic", "avif",
                ],
            )
            .add_filter("JPEG", &["jpg", "jpeg", "jpe"])
            .add_filter("PNG", &["png"])
            .add_filter("MP4 / MOV", &["mp4", "mov", "m4v"])
            .add_filter(
                "RAW",
                &[
                    "dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "pef",
                ],
            )
            .pick_files()
        {
            self.open_files_async(ctx, files);
        }
    }

    fn cancel_active_scan(&mut self) {
        if let Some(scan) = self.active_scan.take() {
            scan.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// 2-phase streaming folder scan: Phase 1 emits skeleton cards in <50 ms;
    /// Phase 2a streams warm SQLite cache hits; Phase 2b parses remaining files in
    /// 64-file Rayon chunks with coalesced 256-record SQLite upserts. Never freezes the UI!
    fn open_folder_async(&mut self, ctx: &egui::Context, folder: PathBuf) {
        if !self.dirty_patches.is_empty() || self.is_saving {
            return;
        }
        self.cancel_active_scan();
        self.scan_generation_seq = self.scan_generation_seq.wrapping_add(1);
        let generation = self.scan_generation_seq;
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_scan = Some(ActiveScan {
            generation,
            cancel: Arc::clone(&cancel),
            total: 0,
            done: 0,
            warm_hits: 0,
        });

        self.current_folder = Some(folder.clone());
        self.hovered_path = None;
        self.selected_paths.clear();
        self.active_path = None;
        self.active_all_tags.clear();
        self.active_all_tags_path = None;
        self.tags_loading = false;
        self.thumbs.bump_folder_epoch();
        self.thumbs.clear_gpu();
        self.photos.clear();
        self.photo_index.clear();
        self.mark_data_changed();

        let recursive = self.recursive;
        let catalog = Arc::clone(&self.catalog);
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();

        std::thread::Builder::new()
            .name(format!("grs-scan-{generation}"))
            .spawn(move || {
                let t0 = Instant::now();
                let mut disk_files: Vec<FileStat> = Vec::new();
                let mut known_sidecars: HashSet<String> = HashSet::new();

                let walker = if recursive {
                    WalkDir::new(&folder)
                } else {
                    WalkDir::new(&folder).max_depth(1)
                };
                for entry in walker.into_iter().filter_map(|e| e.ok()) {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    if !entry.file_type().is_file() {
                        continue;
                    }
                    let p = entry.path();
                    if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                        if ext.eq_ignore_ascii_case("xmp") {
                            known_sidecars.insert(sidecar_lookup_key(p));
                            continue;
                        }
                    }
                    if PhotoFormat::from_path(p).is_none() {
                        continue;
                    }
                    if let Ok(md) = entry.metadata() {
                        let mtime_ns = metadata_mtime_ns(&md);
                        let ctime_ns = metadata_ctime_ns(&md);
                        disk_files.push(FileStat::with_ctime(
                            p.to_path_buf(),
                            md.len(),
                            mtime_ns,
                            ctime_ns,
                        ));
                    }
                }

                if cancel.load(Ordering::Relaxed) {
                    return;
                }

                let skeletons: Vec<PhotoRecord> = disk_files
                    .iter()
                    .filter_map(|f| {
                        let fmt = PhotoFormat::from_path(&f.path)?;
                        Some(PhotoRecord::skeleton_from_stat(
                            f.path.clone(),
                            f.file_size,
                            f.mtime_ns,
                            f.ctime_ns,
                            fmt,
                        ))
                    })
                    .collect();
                let total = skeletons.len();
                let phase1_ms = t0.elapsed().as_millis() as u64;
                let _ = tx.send(BgEvent::ScanSkeleton {
                    generation,
                    folder: Some(folder.clone()),
                    skeletons,
                    phase1_ms,
                });
                ctx.request_repaint();

                if cancel.load(Ordering::Relaxed) {
                    return;
                }

                let stat_ctime_map: HashMap<PathBuf, Option<i64>> = disk_files
                    .iter()
                    .map(|f| (f.path.clone(), f.ctime_ns))
                    .collect();

                let mut warm_hits = 0usize;
                let to_parse: Vec<PathBuf> = match catalog.plan_folder_delta(&folder, recursive, &disk_files) {
                    Ok(delta) => {
                        warm_hits = delta.unchanged_paths.len();
                        if !delta.removed_paths.is_empty() {
                            let _ = catalog.remove_paths(&delta.removed_paths);
                        }
                        if warm_hits > 0 {
                            let warm_set: HashSet<&PathBuf> = delta.unchanged_paths.iter().collect();
                            if let Ok(all_cached) = catalog.get_folder_photos(&folder, recursive) {
                                let warm_recs: Vec<PhotoRecord> = all_cached
                                    .into_iter()
                                    .filter(|r| warm_set.contains(&r.path))
                                    .map(|mut r| {
                                        if r.ctime_ns.is_none() {
                                            r.ctime_ns = stat_ctime_map
                                                .get(&r.path)
                                                .copied()
                                                .flatten();
                                        }
                                        r.metadata_loaded = true;
                                        r
                                    })
                                    .collect();
                                if !warm_recs.is_empty() {
                                    let _ = tx.send(BgEvent::ScanWarmBatch {
                                        generation,
                                        records: warm_recs,
                                    });
                                    ctx.request_repaint();
                                }
                            }
                        }
                        delta.to_parse
                    }
                    Err(_) => disk_files.iter().map(|f| f.path.clone()).collect(),
                };

                // Phase 2b: stream metadata parsing in 64-file Rayon chunks; coalesce SQLite upserts
                let mut pending_db: Vec<PhotoRecord> = Vec::with_capacity(256);
                for chunk in to_parse.chunks(64) {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    use rayon::prelude::*;
                    let parsed: Vec<PhotoRecord> = chunk
                        .par_iter()
                        .filter_map(|p| {
                            read_photo_metadata_with_known_sidecars(p, &known_sidecars).ok()
                        })
                        .collect();
                    if !parsed.is_empty() {
                        pending_db.extend(parsed.iter().cloned());
                        if pending_db.len() >= 256 {
                            let _ = catalog.upsert_photos(&pending_db);
                            pending_db.clear();
                        }
                        let _ = tx.send(BgEvent::ScanChunk {
                            generation,
                            records: parsed,
                        });
                        ctx.request_repaint();
                    }
                }
                if !pending_db.is_empty() && !cancel.load(Ordering::Relaxed) {
                    let _ = catalog.upsert_photos(&pending_db);
                }

                let scan_ms = t0.elapsed().as_millis() as u64;
                let _ = tx.send(BgEvent::ScanFinished {
                    generation,
                    scan_ms,
                    warm_hits,
                    total,
                });
                ctx.request_repaint();
            })
            .ok();
    }

    fn open_files_async(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        if paths.is_empty() || !self.dirty_patches.is_empty() || self.is_saving {
            return;
        }
        self.cancel_active_scan();
        self.scan_generation_seq = self.scan_generation_seq.wrapping_add(1);
        let generation = self.scan_generation_seq;
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_scan = Some(ActiveScan {
            generation,
            cancel: Arc::clone(&cancel),
            total: paths.len(),
            done: 0,
            warm_hits: 0,
        });

        self.current_folder = paths[0].parent().map(Path::to_path_buf);
        self.active_all_tags.clear();
        self.active_all_tags_path = None;
        self.hovered_path = None;
        self.selected_paths.clear();
        self.active_path = None;
        self.thumbs.bump_folder_epoch();
        self.thumbs.clear_gpu();
        self.photos.clear();
        self.photo_index.clear();
        self.mark_data_changed();

        let catalog = Arc::clone(&self.catalog);
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();

        rayon::spawn(move || {
            use rayon::prelude::*;
            let t0 = Instant::now();
            let photos: Vec<PhotoRecord> = paths
                .par_iter()
                .filter(|p| PhotoFormat::from_path(p).is_some())
                .filter_map(|p| read_photo_metadata(p).ok())
                .collect();
            let total = photos.len();
            let _ = catalog.upsert_photos(&photos);
            let _ = tx.send(BgEvent::ScanSkeleton {
                generation,
                folder: None,
                skeletons: photos,
                phase1_ms: t0.elapsed().as_millis() as u64,
            });
            let _ = tx.send(BgEvent::ScanFinished {
                generation,
                scan_ms: t0.elapsed().as_millis() as u64,
                warm_hits: 0,
                total,
            });
            ctx.request_repaint();
        });
    }

    fn load_track_async(&mut self, ctx: &egui::Context, path: PathBuf) {
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();
        rayon::spawn(move || match load_track(&path) {
            Ok(full) => {
                let display = if full.point_count() > 6_000 {
                    simplify_track(&full, 8.0)
                } else {
                    full.clone()
                };
                let _ = tx.send(BgEvent::TrackLoaded { full, display });
                ctx.request_repaint();
            }
            Err(err) => {
                let _ = tx.send(BgEvent::Toast {
                    text: format!("Track error: {err}"),
                    is_error: true,
                });
                ctx.request_repaint();
            }
        });
    }

    fn request_all_tags_if_needed(&mut self, ctx: &egui::Context) {
        if self.active_all_tags_path == self.active_path {
            return;
        }
        self.active_all_tags_path = self.active_path.clone();
        let Some(path) = self.active_path.clone() else {
            self.active_all_tags.clear();
            self.tags_loading = false;
            return;
        };

        // Check 16-file LRU cache first (instant zero-flicker switch!)
        if let Some(pos) = self.tags_cache.iter().position(|(p, _)| p == &path) {
            let entry = self.tags_cache.remove(pos).unwrap();
            self.active_all_tags = entry.1.clone();
            self.tags_cache.push_back(entry);
            self.tags_loading = false;
            return;
        }

        // Keep previous tags visible while fetching (zero 2-frame collapse!)
        self.tags_loading = true;
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();
        rayon::spawn(move || {
            if let Ok(tags) = read_all_tags(&path) {
                let _ = tx.send(BgEvent::TagsLoaded { path, tags });
                ctx.request_repaint();
            }
        });
    }

    fn select_single_photo(&mut self, ctx: &egui::Context, photo: &PhotoRecord, focus_map: bool) {
        self.selected_paths.clear();
        self.selected_paths.insert(photo.path.clone());
        self.active_path = Some(photo.path.clone());
        self.inspector_draft.load_from(photo);
        if focus_map {
            if let Some(g) = &photo.geo {
                self.map_state.focus_lat_lon(g.lat, g.lon, None);
            }
        }
        self.request_all_tags_if_needed(ctx);
    }

    fn copy_metadata_from(&mut self, path: &Path) {
        if let Some(&idx) = self.photo_index.get(path) {
            let eff = self.effective_photo(&self.photos[idx]);
            let mut p = MetadataPatch::default();
            if let Some(g) = eff.geo {
                p.lat = FieldPatch::Set(g.lat);
                p.lon = FieldPatch::Set(g.lon);
                if let Some(a) = g.altitude_m {
                    p.altitude_m = FieldPatch::Set(a);
                }
                if let Some(h) = g.heading_deg {
                    p.heading_deg = FieldPatch::Set(h);
                }
            }
            if let Some(c) = eff.location.city {
                p.city = FieldPatch::Set(c);
            }
            if let Some(s) = eff.location.state {
                p.state = FieldPatch::Set(s);
            }
            if let Some(co) = eff.location.country {
                p.country = FieldPatch::Set(co);
            }
            if let Some(cc) = eff.location.country_code {
                p.country_code = FieldPatch::Set(cc);
            }
            self.copied_patch = Some(p);
            self.push_toast(
                Texts(self.locale).t("Метаданные скопированы", "Metadata copied"),
                false,
            );
        }
    }

    fn apply_deps_status(&mut self, st: DepsStatus) {
        self.thumbs.engine().set_ffmpeg_path(st.ffmpeg.path.clone());
        if let Some(et_exe) = st.exiftool.path.clone() {
            if let Ok(pool) = ExifToolPool::new(ExifToolPoolConfig {
                executable: Some(et_exe),
                workers: 2,
                ..Default::default()
            }) {
                self.exiftool = Some(Arc::new(pool));
            }
        } else {
            self.exiftool = None;
        }
        self.logger.push_info(
            "deps",
            format!(
                "ExifTool={} ({:?}) | FFmpeg={} ({:?})",
                st.exiftool.installed,
                st.exiftool.version,
                st.ffmpeg.installed,
                st.ffmpeg.version
            ),
        );
        self.deps_status = st;
        self.deps_checked = true;
    }

    fn start_tool_install(&mut self, ctx: &egui::Context, tool: ToolKind) {
        if self.installing_tool.is_some() {
            return;
        }
        let Some(tools_dir) = self.effective_paths.tools_dir() else {
            self.push_toast(
                Texts(self.locale).t(
                    "Режим без записи на диск — включите кэш на диске для установки компонентов",
                    "Memory-only mode — enable disk cache to install components",
                ),
                true,
            );
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let initial_prog = DownloadProgress {
            tool,
            downloaded_bytes: 0,
            total_bytes: None,
            phase: Texts(self.locale)
                .t("Подготовка…", "Preparing…")
                .to_string(),
        };
        self.installing_tool = Some((tool, Arc::clone(&cancel), initial_prog));

        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name(format!("grs-install-{}", tool.folder_name()))
            .spawn(move || {
                let tx_p = tx.clone();
                let ctx_p = ctx.clone();
                let res = install_tool_blocking(tool, &tools_dir, &cancel, move |prog| {
                    let _ = tx_p.send(BgEvent::ToolProgress(prog));
                    ctx_p.request_repaint();
                });
                let _ = tx.send(BgEvent::ToolFinished { tool, result: res });
                ctx.request_repaint();
            })
            .ok();
    }

    fn recheck_deps_async(&mut self, ctx: &egui::Context) {
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();
        let paths = self.effective_paths.clone();
        let custom_et = self.settings.custom_exiftool_path.clone();
        let custom_ff = self.settings.custom_ffmpeg_path.clone();
        std::thread::spawn(move || {
            let st = check_dependencies(&paths, custom_et.as_deref(), custom_ff.as_deref());
            let _ = tx.send(BgEvent::DepsChecked(st));
            ctx.request_repaint();
        });
    }

    fn poll_bg(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.bg_rx.try_recv() {
            match ev {
                BgEvent::ScanSkeleton {
                    generation,
                    folder,
                    skeletons,
                    phase1_ms,
                } => {
                    if self
                        .active_scan
                        .as_ref()
                        .is_none_or(|s| s.generation != generation)
                    {
                        continue;
                    }
                    if let Some(f) = folder {
                        self.current_folder = Some(f);
                    }
                    if let Some(scan) = self.active_scan.as_mut() {
                        scan.total = skeletons.len();
                    }
                    self.last_scan_ms = phase1_ms;
                    self.photos = skeletons;
                    self.rebuild_photo_index();
                    self.mark_data_changed();
                    self.view_key = None;
                }
                BgEvent::ScanWarmBatch {
                    generation,
                    records,
                } => {
                    if self
                        .active_scan
                        .as_ref()
                        .is_none_or(|s| s.generation != generation)
                    {
                        continue;
                    }
                    let count = records.len();
                    for rec in records {
                        if let Some(&idx) = self.photo_index.get(&rec.path) {
                            self.photos[idx] = rec;
                        }
                    }
                    if let Some(scan) = self.active_scan.as_mut() {
                        scan.warm_hits += count;
                        scan.done += count;
                    }
                    self.mark_data_changed();
                }
                BgEvent::ScanChunk {
                    generation,
                    records,
                } => {
                    if self
                        .active_scan
                        .as_ref()
                        .is_none_or(|s| s.generation != generation)
                    {
                        continue;
                    }
                    let count = records.len();
                    for rec in records {
                        if let Some(&idx) = self.photo_index.get(&rec.path) {
                            self.photos[idx] = rec;
                        }
                    }
                    if let Some(scan) = self.active_scan.as_mut() {
                        scan.done += count;
                    }
                    self.mark_data_changed();
                }
                BgEvent::ScanFinished {
                    generation,
                    scan_ms,
                    warm_hits,
                    total,
                } => {
                    if self
                        .active_scan
                        .as_ref()
                        .is_none_or(|s| s.generation != generation)
                    {
                        continue;
                    }
                    self.active_scan = None;
                    self.last_scan_ms = scan_ms;
                    self.last_warm_hits = warm_hits;
                    self.mark_data_changed();
                    self.view_key = None;
                    self.map_state.fit_photos(&self.photos);
                    if self.active_path.is_none() && !self.photos.is_empty() {
                        if let Some(first) = self
                            .photos
                            .iter()
                            .min_by(|a, b| compare_photos(a, b, self.sort_by, self.sort_desc))
                            .cloned()
                        {
                            self.select_single_photo(ctx, &first, false);
                            if let Some(g) = &first.geo {
                                self.map_state.focus_lat_lon(g.lat, g.lon, Some(10.0));
                            }
                        }
                    }
                    self.logger.push_info(
                        "scan",
                        format!("Loaded {total} items in {scan_ms} ms ({warm_hits} warm cache)"),
                    );
                }
                BgEvent::TagsLoaded { path, tags } => {
                    if let Some(pos) = self.tags_cache.iter().position(|(p, _)| p == &path) {
                        self.tags_cache.remove(pos);
                    }
                    self.tags_cache.push_back((path.clone(), tags.clone()));
                    while self.tags_cache.len() > TAGS_CACHE_CAPACITY {
                        self.tags_cache.pop_front();
                    }
                    if self.active_path.as_ref() == Some(&path) {
                        self.active_all_tags = tags;
                        self.tags_loading = false;
                    }
                }
                BgEvent::GeocoderReady(g) => {
                    self.geocoder = Some(g);
                }
                BgEvent::TrackLoaded { full, display } => {
                    let pts = full.point_count();
                    let name = full.name.clone();
                    self.tracks_full.push(full);
                    self.tracks_display.push(display);
                    self.push_toast(
                        format!(
                            "{}: {} ({} {})",
                            Texts(self.locale).t("Загружен трек", "Loaded track"),
                            name,
                            pts,
                            Texts(self.locale).t("точек", "pts")
                        ),
                        false,
                    );
                }
                BgEvent::SaveFinished {
                    updated,
                    succeeded,
                    failed,
                    wall_ms,
                    bytes_written,
                    failures,
                } => {
                    self.is_saving = false;
                    self.last_save_ms = wall_ms;
                    self.last_save_files = succeeded;
                    let by_path: HashMap<PathBuf, PhotoRecord> =
                        updated.into_iter().map(|r| (r.path.clone(), r)).collect();
                    for p in &mut self.photos {
                        if let Some(fresh) = by_path.get(&p.path) {
                            *p = fresh.clone();
                            self.dirty_patches.remove(&p.path);
                            self.thumbs.invalidate_path(&p.path);
                            if let Some(pos) =
                                self.tags_cache.iter().position(|(k, _)| k == &p.path)
                            {
                                self.tags_cache.remove(pos);
                            }
                        }
                    }
                    self.mark_data_changed();
                    self.view_key = None;
                    self.active_all_tags_path = None;
                    self.request_all_tags_if_needed(ctx);
                    if let Some(ap) = &self.active_path {
                        if let Some(&idx) = self.photo_index.get(ap) {
                            let eff = self.effective_photo(&self.photos[idx]);
                            self.inspector_draft.load_from(&eff);
                        }
                    }
                    let mb = bytes_written as f64 / 1_048_576.0;
                    if failed > 0 {
                        for f in &failures {
                            self.logger.push_error(
                                "save",
                                format!(
                                    "{} ({}): {}",
                                    f.file_name,
                                    f.format.as_str(),
                                    f.technical_detail
                                ),
                            );
                        }
                        self.error_modal_items = Some((succeeded + failed, failures));
                    }
                    self.push_toast(
                        format!(
                            "{}: {succeeded} OK, {failed} {} · {wall_ms} {} ({mb:.2} {})",
                            Texts(self.locale).t("Сохранено", "Saved"),
                            Texts(self.locale).t("ош.", "err"),
                            Texts(self.locale).t("мс", "ms"),
                            Texts(self.locale).t("МБ", "MB")
                        ),
                        failed > 0,
                    );
                }
                BgEvent::DepsChecked(st) => {
                    self.apply_deps_status(st);
                }
                BgEvent::ToolProgress(prog) => {
                    if let Some((t, _, ref mut cur)) = self.installing_tool {
                        if t == prog.tool {
                            *cur = prog;
                        }
                    }
                }
                BgEvent::ToolFinished { tool, result } => {
                    self.installing_tool = None;
                    let txt = Texts(self.locale);
                    match result {
                        Ok(status) => {
                            self.push_toast(
                                format!(
                                    "{} {}: {}",
                                    tool.display_name(),
                                    txt.t("установлен", "installed"),
                                    status.version.as_deref().unwrap_or("OK")
                                ),
                                false,
                            );
                            let mut next = self.deps_status.clone();
                            match tool {
                                ToolKind::ExifTool => next.exiftool = status,
                                ToolKind::Ffmpeg => next.ffmpeg = status,
                            }
                            self.apply_deps_status(next);
                        }
                        Err(e) => {
                            self.push_toast(
                                format!(
                                    "{} {}: {e}",
                                    txt.t("Ошибка установки", "Install failed"),
                                    tool.display_name()
                                ),
                                true,
                            );
                        }
                    }
                }
                BgEvent::Toast { text, is_error } => {
                    self.push_toast(text, is_error);
                }
            }
        }
    }

    fn effective_photo(&self, base: &PhotoRecord) -> PhotoRecord {
        if let Some(patch) = self.dirty_patches.get(&base.path) {
            let mut cloned = base.clone();
            let _ = apply_patch_to_record(&mut cloned, patch, &self.policy);
            cloned
        } else {
            base.clone()
        }
    }

    fn target_paths(&self) -> Vec<PathBuf> {
        if !self.selected_paths.is_empty() {
            self.selected_paths.iter().cloned().collect()
        } else if let Some(ap) = &self.active_path {
            vec![ap.clone()]
        } else {
            Vec::new()
        }
    }

    fn stage_patch_for_targets(&mut self, patch: MetadataPatch) {
        self.mark_data_changed();
        self.view_key = None;
        let targets = self.target_paths();
        for path in targets {
            let entry = self.dirty_patches.entry(path).or_default();
            merge_patch(entry, &patch);
        }
        if let Some(ap) = self.active_path.clone() {
            if let Some(&idx) = self.photo_index.get(&ap) {
                let eff = self.effective_photo(&self.photos[idx]);
                self.inspector_draft.load_from(&eff);
            }
        }
    }

    fn save_dirty_async(&mut self, ctx: &egui::Context) {
        if self.is_saving || self.dirty_patches.is_empty() {
            return;
        }
        let jobs: Vec<MetadataWriteJob> = self
            .dirty_patches
            .iter()
            .map(|(path, patch)| MetadataWriteJob {
                path: path.clone(),
                patch: patch.clone(),
            })
            .collect();
        self.write_async(ctx, jobs, None);
    }

    fn replay_history(&mut self, ctx: &egui::Context, redo: bool) {
        if self.is_saving || !self.dirty_patches.is_empty() {
            return;
        }
        let batch = match self.catalog.peek_history(redo) {
            Ok(Some(batch)) => batch,
            Ok(None) => return,
            Err(e) => {
                self.push_toast(e.to_string(), true);
                return;
            }
        };
        if batch
            .entries
            .iter()
            .any(|entry| !self.photo_index.contains_key(&entry.path))
        {
            self.push_toast(
                Texts(self.locale).t(
                    "Откройте все файлы из последней операции",
                    "Open all files from the last operation",
                ),
                true,
            );
            return;
        }
        let jobs = batch
            .entries
            .iter()
            .map(|entry| MetadataWriteJob {
                path: entry.path.clone(),
                patch: if redo {
                    entry.after.clone()
                } else {
                    entry.before.clone()
                },
            })
            .collect();
        self.write_async(ctx, jobs, Some(batch));
    }

    fn write_async(
        &mut self,
        ctx: &egui::Context,
        jobs: Vec<MetadataWriteJob>,
        history: Option<grs_index::UndoBatch>,
    ) {
        self.is_saving = true;
        let before_map: HashMap<PathBuf, PhotoRecord> = self
            .photos
            .iter()
            .filter(|p| self.dirty_patches.contains_key(&p.path))
            .map(|p| (p.path.clone(), p.clone()))
            .collect();
        let policy = self.policy.clone();
        let catalog = Arc::clone(&self.catalog);
        // Always pass ExifToolPool when available so fragmented/complex MP4/MOV auto-fallback works!
        let exiftool = self.exiftool.clone();
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();

        rayon::spawn(move || {
            let report = apply_metadata_batch(&jobs, &policy, exiftool.as_deref());
            use rayon::prelude::*;
            let ok_paths: Vec<PathBuf> = report
                .outcomes
                .iter()
                .filter(|o| o.error.is_none())
                .map(|o| o.path.clone())
                .collect();
            let failures: Vec<FileWriteFailure> = report
                .outcomes
                .iter()
                .filter_map(|o| {
                    o.error.as_deref().map(|err| {
                        let fmt = PhotoFormat::from_path(&o.path).unwrap_or(PhotoFormat::Other);
                        classify_write_error(&o.path, fmt, err)
                    })
                })
                .collect();
            let updated: Vec<PhotoRecord> = ok_paths
                .par_iter()
                .filter_map(|p| read_photo_metadata(p).ok())
                .collect();
            let _ = catalog.upsert_photos(&updated);

            if let Some(batch) = history {
                if let Err(e) = catalog.finish_history(&batch, &ok_paths) {
                    let _ = tx.send(BgEvent::Toast {
                        text: e.to_string(),
                        is_error: true,
                    });
                }
            } else {
                let undo_entries: Vec<UndoEntry> = updated
                    .iter()
                    .filter_map(|after| {
                        before_map.get(&after.path).map(|before| UndoEntry {
                            path: after.path.clone(),
                            before: record_to_patch(before),
                            after: record_to_patch(after),
                        })
                    })
                    .collect();
                if !undo_entries.is_empty() {
                    let _ = catalog.push_undo_batch("Batch Save", &undo_entries);
                }
            }

            let _ = tx.send(BgEvent::SaveFinished {
                updated,
                succeeded: report.succeeded,
                failed: report.failed,
                wall_ms: report.wall_ms,
                bytes_written: report.total_bytes_written,
                failures,
            });
            ctx.request_repaint();
        });
    }

    fn run_offline_geocode(&mut self) {
        self.mark_data_changed();
        self.view_key = None;
        let Some(geocoder) = self.geocoder.clone() else {
            self.push_toast(
                Texts(self.locale).t(
                    "База городов ещё загружается…",
                    "City database still loading…",
                ),
                false,
            );
            return;
        };
        let lang = match self.locale {
            Locale::Ru => GeoLang::Ru,
            Locale::En => GeoLang::En,
        };
        let targets = self.target_paths();
        let mut matched = 0usize;
        for path in targets {
            let Some(&idx) = self.photo_index.get(&path) else {
                continue;
            };
            let eff = self.effective_photo(&self.photos[idx]);
            let Some(g) = eff.geo else {
                continue;
            };
            if let Some(place) = geocoder.reverse_geocode(g.lat, g.lon) {
                let loc = place.to_location_info_for_lang(lang);
                let patch = MetadataPatch {
                    city: loc.city.map_or(FieldPatch::Unchanged, FieldPatch::Set),
                    state: loc.state.map_or(FieldPatch::Unchanged, FieldPatch::Set),
                    country: loc.country.map_or(FieldPatch::Unchanged, FieldPatch::Set),
                    country_code: loc
                        .country_code
                        .map_or(FieldPatch::Unchanged, FieldPatch::Set),
                    ..Default::default()
                };
                let entry = self.dirty_patches.entry(path).or_default();
                merge_patch(entry, &patch);
                matched += 1;
            }
        }
        if let Some(ap) = self.active_path.clone() {
            if let Some(&idx) = self.photo_index.get(&ap) {
                let eff = self.effective_photo(&self.photos[idx]);
                self.inspector_draft.load_from(&eff);
            }
        }
        self.push_toast(
            format!(
                "{}: {matched}",
                Texts(self.locale).t("Города заполнены", "Geocoded")
            ),
            false,
        );
    }

    fn save_favorite_at(&mut self, coords: Option<(f64, f64)>) {
        let name = self.new_favorite_name.trim().to_string();
        let lang = match self.locale {
            Locale::Ru => GeoLang::Ru,
            Locale::En => GeoLang::En,
        };
        let active_eff = self
            .active_path
            .as_ref()
            .and_then(|ap| self.photo_index.get(ap))
            .map(|&idx| self.effective_photo(&self.photos[idx]));

        let (lat, lon, alt, loc) = if let Some((la, lo)) = coords {
            let geo_loc = self
                .geocoder
                .as_ref()
                .and_then(|g| g.reverse_geocode(la, lo))
                .map(|p| p.to_location_info_for_lang(lang));
            (la, lo, None, geo_loc)
        } else if let Some(ref p) = active_eff {
            if let Some(ref g) = p.geo {
                (g.lat, g.lon, g.altitude_m, Some(p.location.clone()))
            } else {
                let c = self.map_state.current_center();
                (c.y(), c.x(), None, None)
            }
        } else {
            let c = self.map_state.current_center();
            (c.y(), c.x(), None, None)
        };

        let final_name = if !name.is_empty() {
            name
        } else if let Some(city) = loc.as_ref().and_then(|l| l.city.clone()) {
            city
        } else {
            format!("{lat:.4}, {lon:.4}")
        };

        let new_fav = NewFavoriteLocation {
            name: final_name,
            lat,
            lon,
            altitude_m: alt,
            radius_m: 500.0,
            sublocation: loc.as_ref().and_then(|l| l.sublocation.clone()),
            city: loc.as_ref().and_then(|l| l.city.clone()),
            state: loc.as_ref().and_then(|l| l.state.clone()),
            country: loc.as_ref().and_then(|l| l.country.clone()),
            country_code: loc.as_ref().and_then(|l| l.country_code.clone()),
        };

        match self.catalog.create_favorite(&new_fav) {
            Ok(created) => {
                self.new_favorite_name.clear();
                self.favorites = self.catalog.list_favorites().unwrap_or_default();
                self.push_toast(
                    format!(
                        "{}: {}",
                        Texts(self.locale).t("Место сохранено", "Saved favorite"),
                        created.name
                    ),
                    false,
                );
            }
            Err(e) => self.push_toast(e.to_string(), true),
        }
    }

    fn export_visible(&mut self, visible_photos: &[PhotoRecord]) {
        let txt = Texts(self.locale);
        if let Some(save_path) = rfd::FileDialog::new()
            .set_file_name("georustsetter_export.gpx")
            .add_filter("GPX 1.1", &["gpx"])
            .add_filter("KML 2.2", &["kml"])
            .add_filter("CSV", &["csv"])
            .save_file()
        {
            let ext = save_path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("gpx")
                .to_ascii_lowercase();
            let res = std::fs::File::create(&save_path)
                .map_err(|e| e.to_string())
                .and_then(|f| {
                    let r = match ext.as_str() {
                        "kml" => export_photos_kml(visible_photos, f, "GeoRustSetter"),
                        "csv" => export_photos_csv(visible_photos, f),
                        _ => export_photos_gpx(visible_photos, f, Some("GeoRustSetter")),
                    };
                    r.map_err(|e| e.to_string())
                });
            match res {
                Ok(n) => self.push_toast(
                    format!("{}: {n} -> {}", txt.export(), save_path.display()),
                    false,
                ),
                Err(e) => self.push_toast(e, true),
            }
        }
    }

    fn wipe_all_caches(&mut self, ctx: &egui::Context) {
        let txt = Texts(self.locale);
        match self.catalog.clear_photo_cache() {
            Ok(n) => self.logger.push_info("cache", format!("Cleared {n} catalog rows")),
            Err(e) => self.logger.push_warn("cache", format!("Catalog clear error: {e}")),
        }
        let thumbs_path = self.effective_paths.thumbs_db_path();
        if let Err(e) = self.thumbs.wipe_disk_and_reopen(thumbs_path) {
            self.logger
                .push_warn("cache", format!("Thumbs clear error: {e}"));
        }
        if let Some(tiles_dir) = self.effective_paths.map_tiles_dir() {
            let _ = std::fs::remove_dir_all(&tiles_dir);
            let _ = std::fs::create_dir_all(&tiles_dir);
        }
        self.map_state
            .rebind_cache(ctx, self.effective_paths.map_tiles_dir());
        self.cache_breakdown = compute_cache_breakdown(&self.effective_paths);
        self.push_toast(
            txt.t(
                "Кэш миниатюр, каталога и тайлов очищен",
                "Thumbnail, catalog, and map tile caches cleared",
            ),
            false,
        );
    }

    fn handle_grid_action(
        &mut self,
        ctx: &egui::Context,
        visible_photos: &[PhotoRecord],
        grid_act: GridAction,
    ) -> Option<PathBuf> {
        self.last_grid_cols = grid_act.grid_cols.max(1);
        if grid_act.sort_changed {
            self.mark_data_changed();
            self.view_key = None;
            self.mark_settings_dirty();
            ctx.request_repaint();
        }
        if !grid_act.visible_paths.is_empty() {
            self.thumbs.sync_visible_window(
                ctx,
                &grid_act.visible_paths,
                &grid_act.prefetch_paths,
                ThumbVariant::Grid,
            );
        }
        if grid_act.open_folder {
            self.pick_and_open_folder(ctx);
        }
        if grid_act.select_files {
            self.pick_and_open_files(ctx);
        }
        if let Some((hits, additive)) = grid_act.marquee_select {
            if !additive {
                self.selected_paths.clear();
            }
            for p in &hits {
                self.selected_paths.insert(p.clone());
            }
            if let Some(first) = hits.first() {
                if self.active_path.as_ref() != Some(first) {
                    self.active_path = Some(first.clone());
                    if let Some(rec) = visible_photos.iter().find(|x| &x.path == first) {
                        self.inspector_draft.load_from(rec);
                    }
                    self.request_all_tags_if_needed(ctx);
                }
            }
        }
        if let Some((path, ctrl, shift)) = grid_act.clicked {
            if shift {
                if let (Some(i1), Some(i2)) = (
                    visible_photos
                        .iter()
                        .position(|p| Some(&p.path) == self.active_path.as_ref()),
                    visible_photos.iter().position(|p| p.path == path),
                ) {
                    let (lo, hi) = if i1 <= i2 { (i1, i2) } else { (i2, i1) };
                    for item in &visible_photos[lo..=hi] {
                        self.selected_paths.insert(item.path.clone());
                    }
                }
            } else if ctrl {
                if !self.selected_paths.remove(&path) {
                    self.selected_paths.insert(path.clone());
                }
            } else {
                self.selected_paths.clear();
                self.selected_paths.insert(path.clone());
            }
            self.active_path = Some(path.clone());
            if let Some(p) = visible_photos.iter().find(|x| x.path == path) {
                self.inspector_draft.load_from(p);
                if let Some(g) = &p.geo {
                    self.map_state.focus_lat_lon(g.lat, g.lon, None);
                }
            }
            self.request_all_tags_if_needed(ctx);
        }
        if let Some(dbl) = grid_act.double_clicked {
            self.active_path = Some(dbl.clone());
            if let Some(p) = visible_photos.iter().find(|x| x.path == dbl) {
                if p.format.is_video() {
                    let _ = open::that(&p.path);
                } else {
                    self.show_preview_modal = true;
                }
            }
        }
        if let Some((path, ctx_act)) = grid_act.context_action {
            if !self.selected_paths.contains(&path) {
                self.selected_paths.clear();
                self.selected_paths.insert(path.clone());
            }
            self.active_path = Some(path.clone());
            self.request_all_tags_if_needed(ctx);
            match ctx_act {
                PhotoContextAction::Preview => self.show_preview_modal = true,
                PhotoContextAction::OpenVideo => {
                    let _ = open::that(&path);
                }
                PhotoContextAction::CopyMeta => self.copy_metadata_from(&path),
                PhotoContextAction::PasteMeta => {
                    if let Some(cp) = self.copied_patch.clone() {
                        self.stage_patch_for_targets(cp);
                    }
                }
                PhotoContextAction::Geocode => self.run_offline_geocode(),
                PhotoContextAction::RevealInExplorer => {
                    #[cfg(windows)]
                    {
                        let _ = std::process::Command::new("explorer")
                            .arg(format!("/select,{}", path.display()))
                            .spawn();
                    }
                    #[cfg(not(windows))]
                    {
                        if let Some(parent) = path.parent() {
                            let _ = open::that(parent);
                        }
                    }
                }
                PhotoContextAction::ClearGps => {
                    self.stage_patch_for_targets(MetadataPatch::clear_geo());
                }
                PhotoContextAction::ScrubLocation => {
                    let mut p = MetadataPatch::clear_geo();
                    p.sublocation = FieldPatch::Clear;
                    p.city = FieldPatch::Clear;
                    p.state = FieldPatch::Clear;
                    p.country = FieldPatch::Clear;
                    p.country_code = FieldPatch::Clear;
                    self.stage_patch_for_targets(p);
                }
            }
        }
        grid_act.hovered
    }

    fn handle_map_action(&mut self, ctx: &egui::Context, map_act: MapAction) -> Option<PathBuf> {
        if map_act.settings_changed {
            self.mark_settings_dirty();
        }
        if let Some(clicked) = map_act.clicked_photo {
            if let Some(&idx) = self.photo_index.get(&clicked) {
                let eff = self.effective_photo(&self.photos[idx]);
                self.select_single_photo(ctx, &eff, false);
            }
        }
        if let Some((path, lat, lon)) = map_act.dragged_pin {
            if !self.selected_paths.contains(&path) {
                self.selected_paths.clear();
                self.selected_paths.insert(path.clone());
            }
            self.active_path = Some(path);
            self.stage_patch_for_targets(MetadataPatch {
                lat: FieldPatch::Set(lat),
                lon: FieldPatch::Set(lon),
                ..Default::default()
            });
            self.request_all_tags_if_needed(ctx);
            self.push_toast(format!("GPS -> {lat:.5}, {lon:.5}"), false);
        }
        if let Some(path) = map_act.dropped_photo {
            if !self.selected_paths.contains(&path) {
                self.selected_paths.clear();
                self.selected_paths.insert(path.clone());
            }
            self.active_path = Some(path);
            self.request_all_tags_if_needed(ctx);
        }
        if let Some((lat, lon)) = map_act.tag_selected_at {
            self.stage_patch_for_targets(MetadataPatch {
                lat: FieldPatch::Set(lat),
                lon: FieldPatch::Set(lon),
                ..Default::default()
            });
            self.push_toast(format!("GPS -> {lat:.5}, {lon:.5}"), false);
        }
        if let Some((lat, lon)) = map_act.save_favorite_at {
            self.save_favorite_at(Some((lat, lon)));
        }
        if let Some(txt_coords) = map_act.copy_coords {
            ctx.copy_text(txt_coords.clone());
            self.push_toast(
                format!("{}: {txt_coords}", Texts(self.locale).copy_gps()),
                false,
            );
        }
        map_act.hovered_photo
    }

    fn filtered_effective_photos(&self) -> Vec<PhotoRecord> {
        let needle = self.search_text.trim().to_lowercase();
        let active_geo = self
            .nearby_50km
            .then(|| self.nearby_origin.as_ref().map(|(la, lo, _)| (*la, *lo)))
            .flatten();

        let mut list: Vec<PhotoRecord> = self
            .photos
            .iter()
            .map(|p| self.effective_photo(p))
            .filter(|p| match self.gps_filter {
                GpsQuickFilter::All => true,
                GpsQuickFilter::Tagged => p.geo.is_some(),
                GpsQuickFilter::Untagged => p.geo.is_none(),
                GpsQuickFilter::Dirty => self.dirty_patches.contains_key(&p.path),
            })
            .filter(|p| match self.format_filter {
                FormatQuickFilter::All => true,
                FormatQuickFilter::Jpeg => p.format.is_jpeg(),
                FormatQuickFilter::Png => p.format.is_png(),
                FormatQuickFilter::Mp4 => p.format.is_video(),
                FormatQuickFilter::Raw => p.format.is_raw(),
            })
            .filter(|p| self.min_rating == 0 || p.editorial.rating.unwrap_or(0) >= self.min_rating)
            .filter(|p| {
                if needle.is_empty() {
                    return true;
                }
                p.file_name.to_lowercase().contains(&needle)
                    || p.location
                        .city
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&needle)
                    || p.camera
                        .model
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&needle)
            })
            .filter(|p| {
                if let Some((alat, alon)) = active_geo {
                    p.geo.as_ref().is_some_and(|g| {
                        grs_geo::haversine_distance_m(alat, alon, g.lat, g.lon) <= 50_000.0
                    })
                } else {
                    true
                }
            })
            .collect();

        list.sort_by(|a, b| compare_photos(a, b, self.sort_by, self.sort_desc));
        list
    }

    fn apply_inspector_action(&mut self, ctx: &egui::Context, insp_act: InspectorAction, txt: &Texts) {
        if insp_act.revert_active {
            if let Some(ap) = self.active_path.clone() {
                self.dirty_patches.remove(&ap);
                self.mark_data_changed();
                self.view_key = None;
                if let Some(&idx) = self.photo_index.get(&ap) {
                    self.inspector_draft.load_from(&self.photos[idx]);
                }
            }
        }
        if let Some(patch) = insp_act.apply_patch {
            self.stage_patch_for_targets(patch);
        }
        if insp_act.reverse_geocode_selected {
            self.run_offline_geocode();
        }
        if let Some(gps_txt) = insp_act.copy_gps {
            ctx.copy_text(gps_txt.clone());
            self.push_toast(format!("{}: {gps_txt}", txt.copy_gps()), false);
        }
        if insp_act.open_preview {
            self.show_preview_modal = true;
        }
        if insp_act.open_external_video {
            if let Some(ap) = &self.active_path {
                let _ = open::that(ap);
            }
        }
    }

    fn render_inspector_contents(
        &mut self,
        ctx: &egui::Context,
        ui: &mut Ui,
        visible_photos: &[PhotoRecord],
        pal: &Palette,
        txt: &Texts,
    ) {
        let active_eff = self
            .active_path
            .as_ref()
            .and_then(|ap| visible_photos.iter().find(|p| &p.path == ap).cloned());
        let is_dirty = self
            .active_path
            .as_ref()
            .is_some_and(|p| self.dirty_patches.contains_key(p));
        let insp_act = show_inspector(
            ui,
            active_eff.as_ref(),
            self.selected_paths.len(),
            is_dirty,
            &mut self.inspector_draft,
            &self.active_all_tags,
            self.tags_loading,
            &mut self.policy,
            &mut self.thumbs,
            pal,
            txt,
        );
        self.apply_inspector_action(ctx, insp_act, txt);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_studio_slot(
        &mut self,
        ctx: &egui::Context,
        ui: &mut Ui,
        slot: StudioSlot,
        visible_photos: &[PhotoRecord],
        dirty_set: &HashSet<PathBuf>,
        pal: &Palette,
        txt: &Texts,
        map_hover: &mut Option<PathBuf>,
    ) {
        match slot {
            StudioSlot::Preview => {
                let active_eff = self
                    .active_path
                    .as_ref()
                    .and_then(|ap| visible_photos.iter().find(|p| &p.path == ap).cloned());
                egui::Frame::NONE
                    .fill(pal.surface)
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        if let Some(ref photo) = active_eff {
                            let mut insp_act = InspectorAction::default();
                            show_preview_pane(
                                ui,
                                photo,
                                &mut self.inspector_draft,
                                &mut self.thumbs,
                                pal,
                                txt,
                                &mut insp_act,
                            );
                            self.apply_inspector_action(ctx, insp_act, txt);
                        } else {
                            ui.centered_and_justified(|ui| {
                                ui.label(
                                    RichText::new(txt.t("Выберите кадр для предпросмотра", "Select a photo to preview"))
                                        .size(FONT_BODY)
                                        .color(pal.muted),
                                );
                            });
                        }
                    });
            }
            StudioSlot::Map => {
                let map_act = show_map_pane(
                    ui,
                    &mut self.map_state,
                    visible_photos,
                    dirty_set,
                    &self.selected_paths,
                    self.active_path.as_ref(),
                    self.hovered_path.as_ref(),
                    &self.tracks_display,
                    self.geocoder.as_deref(),
                    self.locale,
                    &mut self.show_ru_map_labels,
                    pal,
                    txt,
                );
                let h = self.handle_map_action(ctx, map_act);
                if h.is_some() {
                    *map_hover = h;
                }
            }
            StudioSlot::Tags => {
                egui::Frame::NONE
                    .fill(pal.surface)
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        let is_dirty = self
                            .active_path
                            .as_ref()
                            .is_some_and(|p| self.dirty_patches.contains_key(p));
                        ui.horizontal(|ui| {
                            let has_q = !self.inspector_draft.tag_search.is_empty();
                            let w = (ui.available_width() - if has_q { 30.0 } else { 0.0 }).max(100.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.inspector_draft.tag_search)
                                    .desired_width(w)
                                    .font(FontId::proportional(FONT_META))
                                    .hint_text(txt.t(
                                        "Поиск тегов EXIF / IPTC / XMP…",
                                        "Filter EXIF / IPTC / XMP tags…",
                                    )),
                            );
                            if has_q
                                && small_icon_button(
                                    ui,
                                    Vec2::new(24.0, 24.0),
                                    txt.t("Очистить поиск", "Clear filter"),
                                    pal,
                                    draw_close_glyph,
                                )
                                .clicked()
                            {
                                self.inspector_draft.tag_search.clear();
                            }
                        });
                        ui.add_space(4.0);
                        let mut insp_act = InspectorAction::default();
                        show_all_tags_tab(
                            ui,
                            &mut self.inspector_draft,
                            &self.active_all_tags,
                            self.tags_loading,
                            is_dirty,
                            pal,
                            txt,
                            &mut insp_act,
                        );
                        self.apply_inspector_action(ctx, insp_act, txt);
                    });
            }
        }
    }

    fn hover_config(&self) -> HoverCardConfig {
        HoverCardConfig {
            enabled: self.settings.hover_tooltip_enabled,
            delay_ms: self.settings.hover_tooltip_delay_ms,
            compact: self.settings.hover_tooltip_compact,
        }
    }

    fn any_modal_open(&self) -> bool {
        self.show_theme_modal
            || self.show_gpx_modal
            || self.show_preview_modal
            || self.show_settings_modal
            || self.show_log_modal
            || self.error_modal_items.is_some()
    }
}

impl eframe::App for GeoRustSetterApp {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        if let Some(launch) = self.pending_launch.take() {
            if let Some(track) = launch.initial_track {
                self.load_track_async(&ctx, track);
            }
            if let Some(folder) = launch.initial_folder {
                if folder.is_dir() {
                    self.open_folder_async(&ctx, folder);
                } else if folder.is_file() {
                    self.open_files_async(&ctx, vec![folder]);
                }
            }
        }

        self.poll_bg(&ctx);
        self.thumbs.poll_uploads(&ctx);

        let pal = Palette::for_kind(self.theme_kind, &self.custom_theme);
        if !self.theme_applied {
            pal.apply_to_ctx(&ctx);
            self.theme_applied = true;
        }
        let dwm_key = (pal.dark, pal.caption_rgb(), pal.text_rgb(), pal.border_rgb());
        if self.last_dwm_state != Some(dwm_key) {
            win32_dwm::apply_native_window_chrome(
                frame,
                dwm_key.0,
                dwm_key.1,
                dwm_key.2,
                dwm_key.3,
            );
            self.last_dwm_state = Some(dwm_key);
        }

        let txt = Texts(self.locale);

        // OS window drag-and-drop
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() && !self.is_saving {
            if dropped.len() == 1 && dropped[0].is_dir() {
                self.open_folder_async(&ctx, dropped[0].clone());
            } else {
                let mut media = Vec::new();
                for p in dropped {
                    let ext = p
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.to_ascii_lowercase())
                        .unwrap_or_default();
                    if matches!(ext.as_str(), "gpx" | "kml" | "kmz" | "fit" | "nmea" | "log") {
                        self.load_track_async(&ctx, p);
                    } else if PhotoFormat::from_path(&p).is_some() {
                        media.push(p);
                    }
                }
                if !media.is_empty() {
                    self.open_files_async(&ctx, media);
                }
            }
        }

        // Throttled ViewKey rebuild (<=10 Hz during streaming scan, immediate on user edits/sort!)
        let nearby_key = self
            .nearby_50km
            .then(|| self.nearby_origin.as_ref().map(|(la, lo, _)| ((*la * 1000.0) as i32, (*lo * 1000.0) as i32)))
            .flatten();
        let key = ViewKey {
            search: self.search_text.clone(),
            gps: self.gps_filter,
            format: self.format_filter,
            min_rating: self.min_rating,
            nearby_origin: nearby_key,
            sort: self.sort_by,
            descending: self.sort_desc,
            locale: self.locale,
            data_revision: self.data_revision,
        };
        let streaming = self.active_scan.is_some();
        let should_rebuild = self.view_key.is_none()
            || (self.view_key.as_ref() != Some(&key)
                && (!streaming || self.last_view_rebuild.elapsed().as_millis() >= 100));
        if should_rebuild {
            self.tagged_count = self
                .photos
                .iter()
                .filter(|p| {
                    if self.dirty_patches.contains_key(&p.path) {
                        self.effective_photo(p).geo.is_some()
                    } else {
                        p.geo.is_some()
                    }
                })
                .count();
            self.visible = Arc::new(self.filtered_effective_photos());
            self.view_key = Some(key);
            self.last_view_rebuild = Instant::now();
        }
        let visible_photos = Arc::clone(&self.visible);
        let dirty_set: HashSet<PathBuf> = self.dirty_patches.keys().cloned().collect();

        // Pro Keyboard Shortcuts
        if !ctx.egui_wants_keyboard_input() && !self.is_saving {
            if ctx.input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(Key::Comma))
            {
                self.cache_breakdown = compute_cache_breakdown(&self.effective_paths);
                self.show_settings_modal = !self.show_settings_modal;
            }
            if ctx.input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(Key::S)) {
                self.save_dirty_async(&ctx);
            }
            if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::Z)) {
                self.replay_history(&ctx, false);
            }
            if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::Y)) {
                self.replay_history(&ctx, true);
            }
            if ctx.input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(Key::A)) {
                self.selected_paths = visible_photos.iter().map(|p| p.path.clone()).collect();
            }
            if ctx.input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(Key::C)) {
                if let Some(ap) = self.active_path.clone() {
                    self.copy_metadata_from(&ap);
                }
            }
            if ctx.input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(Key::V)) {
                if let Some(cp) = self.copied_patch.clone() {
                    self.stage_patch_for_targets(cp);
                }
            }
            for (k, r) in [
                (Key::Num0, 0_i8),
                (Key::Num1, 1),
                (Key::Num2, 2),
                (Key::Num3, 3),
                (Key::Num4, 4),
                (Key::Num5, 5),
            ] {
                if ctx.input(|i| !i.modifiers.any() && i.key_pressed(k))
                    && !self.target_paths().is_empty()
                {
                    self.stage_patch_for_targets(MetadataPatch {
                        rating: if r == 0 {
                            FieldPatch::Clear
                        } else {
                            FieldPatch::Set(r)
                        },
                        ..Default::default()
                    });
                }
            }
            if !visible_photos.is_empty() && !self.any_modal_open() {
                let cols = if self.preset == WorkspacePreset::MapFilmstrip {
                    1
                } else {
                    self.last_grid_cols.max(1)
                };
                let cur_idx = self
                    .active_path
                    .as_ref()
                    .and_then(|ap| visible_photos.iter().position(|p| &p.path == ap));
                let next_idx = if ctx.input(|i| i.key_pressed(Key::ArrowRight)) {
                    Some(cur_idx.map_or(0, |i| (i + 1).min(visible_photos.len() - 1)))
                } else if ctx.input(|i| i.key_pressed(Key::ArrowLeft)) {
                    Some(cur_idx.map_or(0, |i| i.saturating_sub(1)))
                } else if ctx.input(|i| i.key_pressed(Key::ArrowDown)) {
                    Some(cur_idx.map_or(0, |i| (i + cols).min(visible_photos.len() - 1)))
                } else if ctx.input(|i| i.key_pressed(Key::ArrowUp)) {
                    Some(cur_idx.map_or(0, |i| i.saturating_sub(cols)))
                } else if ctx.input(|i| i.key_pressed(Key::Home)) {
                    Some(0)
                } else if ctx.input(|i| i.key_pressed(Key::End)) {
                    Some(visible_photos.len() - 1)
                } else {
                    None
                };
                if let Some(idx) = next_idx {
                    let target = visible_photos[idx].clone();
                    if self.active_path.as_ref() != Some(&target.path) {
                        self.select_single_photo(&ctx, &target, true);
                    }
                }
            }
            if ctx.input(|i| i.key_pressed(Key::Space)) && !self.show_settings_modal {
                if let Some(&idx) = self
                    .active_path
                    .as_ref()
                    .and_then(|ap| self.photo_index.get(ap))
                {
                    let photo = &self.photos[idx];
                    if photo.format.is_video() {
                        if let Err(e) = open::that(&photo.path) {
                            self.push_toast(e.to_string(), true);
                        }
                    } else {
                        self.show_preview_modal = !self.show_preview_modal;
                    }
                }
            }
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.show_preview_modal = false;
                self.show_theme_modal = false;
                self.show_gpx_modal = false;
                self.show_settings_modal = false;
                self.show_log_modal = false;
                self.error_modal_items = None;
            }
        }

        // 1. CALM TOP APP BAR (4px grid, uniform 28px controls, single 1px bottom hairline)
        let compact_toolbar = ctx.content_rect().width() < 1280.0;
        egui::Panel::top("grs_top_toolbar")
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(pal.surface)
                    .inner_margin(Margin::symmetric(12, 8))
                    .stroke(Stroke::new(1.0, pal.border)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    let (logo_rect, _) =
                        ui.allocate_exact_size(Vec2::new(22.0, 28.0), Sense::hover());
                    paint_brand_mark(
                        ui.painter(),
                        logo_rect.center(),
                        8.5,
                        pal.fg,
                        pal.primary,
                    );
                    ui.label(
                        RichText::new("GeoRustSetter")
                            .size(FONT_SUBHEAD)
                            .strong()
                            .color(pal.fg),
                    );
                    ui.add_space(2.0);

                    if icon_toolbar_button(
                        ui,
                        true,
                        self.show_sidebar,
                        txt.t("Боковая панель", "Toggle sidebar"),
                        &pal,
                        draw_sidebar_glyph,
                    )
                    .clicked()
                    {
                        self.show_sidebar = !self.show_sidebar;
                        self.mark_settings_dirty();
                    }

                    ui.separator();

                    // Unified "Открыть" dropdown menu
                    let can_open = self.dirty_patches.is_empty() && !self.is_saving;
                    let open_btn = dropdown_button(ui, can_open, txt.open_menu(), &pal);
                    egui::Popup::menu(&open_btn).show(|ui| {
                        ui.set_min_width(204.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if draw_menu_row(
                            ui,
                            txt.t("Открыть папку…", "Open Folder…"),
                            false,
                            &pal,
                        )
                        .clicked()
                        {
                            self.pick_and_open_folder(&ctx);
                        }
                        if draw_menu_row(
                            ui,
                            txt.t("Выбрать файлы…", "Select Files…"),
                            false,
                            &pal,
                        )
                        .clicked()
                        {
                            self.pick_and_open_files(&ctx);
                        }
                        ui.separator();
                        if draw_menu_row(
                            ui,
                            txt.t("Включая подпапки", "Include Subfolders"),
                            self.recursive,
                            &pal,
                        )
                        .clicked()
                        {
                            self.recursive = !self.recursive;
                            if let Some(f) = self.current_folder.clone() {
                                self.open_folder_async(&ctx, f);
                            }
                        }
                    });

                    let hist = self.catalog.history_status().unwrap_or_default();
                    if icon_toolbar_button(
                        ui,
                        can_open && hist.can_undo,
                        false,
                        &format!("{} (Ctrl+Z)", txt.undo()),
                        &pal,
                        draw_undo_glyph,
                    )
                    .clicked()
                    {
                        self.replay_history(&ctx, false);
                    }
                    if icon_toolbar_button(
                        ui,
                        can_open && hist.can_redo,
                        false,
                        &format!("{} (Ctrl+Y)", txt.redo()),
                        &pal,
                        draw_redo_glyph,
                    )
                    .clicked()
                    {
                        self.replay_history(&ctx, true);
                    }

                    ui.separator();

                    // 3 Clean Workspace Presets: Grid+Map | Studio | Map+Strip
                    segmented_frame(&pal).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for (p, lbl) in [
                                (WorkspacePreset::GridSplit, txt.layout_grid_split()),
                                (WorkspacePreset::Studio, txt.layout_studio()),
                                (WorkspacePreset::MapFilmstrip, txt.layout_map_strip()),
                            ] {
                                if segmented_button(ui, self.preset == p, lbl, &pal).clicked() {
                                    self.preset = p;
                                    self.mark_settings_dirty();
                                }
                            }
                        });
                    });

                    ui.separator();

                    if compact_toolbar {
                        let tools_btn = dropdown_button(ui, !self.is_saving, txt.tools(), &pal);
                        egui::Popup::menu(&tools_btn).show(|ui| {
                            ui.set_min_width(196.0);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            if draw_menu_row(ui, txt.gpx_sync(), false, &pal).clicked() {
                                self.show_gpx_modal = true;
                            }
                            if draw_menu_row(ui, txt.geocode_offline(), false, &pal).clicked() {
                                self.run_offline_geocode();
                            }
                            if can_open
                                && self.current_folder.is_some()
                                && draw_menu_row(ui, txt.buddy_sync(), false, &pal).clicked()
                            {
                                if let Some(dir) = self.current_folder.clone() {
                                    match sync_buddy_files(&dir, &dir, &BuddySyncOptions::default())
                                    {
                                        Ok(rep) => {
                                            self.push_toast(
                                                format!(
                                                    "{}: {} ({} {})",
                                                    txt.buddy_sync(),
                                                    rep.files_updated,
                                                    rep.elapsed_ms,
                                                    txt.t("мс", "ms")
                                                ),
                                                false,
                                            );
                                            self.open_folder_async(&ctx, dir);
                                        }
                                        Err(e) => self.push_toast(format!("{e}"), true),
                                    }
                                }
                            }
                            if draw_menu_row(ui, txt.export(), false, &pal).clicked() {
                                self.export_visible(&visible_photos);
                            }
                            ui.separator();
                            if draw_menu_row(ui, txt.log_viewer(), false, &pal).clicked() {
                                self.show_log_modal = true;
                            }
                        });
                    } else {
                        if ui
                            .add_enabled(
                                !self.is_saving,
                                egui::Button::new(RichText::new(txt.gpx_sync()).size(FONT_META))
                                    .min_size(Vec2::new(0.0, 28.0)),
                            )
                            .on_hover_text(txt.t("Синхронизация GPX…", "GPX Track Sync…"))
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.show_gpx_modal = true;
                        }
                        if ui
                            .add_enabled(
                                !self.is_saving,
                                egui::Button::new(
                                    RichText::new(txt.geocode_offline()).size(FONT_META),
                                )
                                .min_size(Vec2::new(0.0, 28.0)),
                            )
                            .on_hover_text(txt.t(
                                "Определить города офлайн",
                                "Offline Reverse Geocode",
                            ))
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.run_offline_geocode();
                        }
                        if ui
                            .add_enabled(
                                can_open && self.current_folder.is_some(),
                                egui::Button::new(RichText::new(txt.buddy_sync()).size(FONT_META))
                                    .min_size(Vec2::new(0.0, 28.0)),
                            )
                            .on_hover_text(txt.t(
                                "Синхронизация пар RAW + JPG",
                                "Sync RAW + JPG Pairs",
                            ))
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            if let Some(dir) = self.current_folder.clone() {
                                match sync_buddy_files(&dir, &dir, &BuddySyncOptions::default()) {
                                    Ok(rep) => {
                                        self.push_toast(
                                            format!(
                                                "{}: {} ({} {})",
                                                txt.buddy_sync(),
                                                rep.files_updated,
                                                rep.elapsed_ms,
                                                txt.t("мс", "ms")
                                            ),
                                            false,
                                        );
                                        self.open_folder_async(&ctx, dir);
                                    }
                                    Err(e) => self.push_toast(format!("{e}"), true),
                                }
                            }
                        }
                        if ui
                            .add_enabled(
                                !self.is_saving,
                                egui::Button::new(RichText::new(txt.export()).size(FONT_META))
                                    .min_size(Vec2::new(0.0, 28.0)),
                            )
                            .on_hover_text(txt.t(
                                "Экспорт GPX / KML / CSV…",
                                "Export GPX / KML / CSV…",
                            ))
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.export_visible(&visible_photos);
                        }
                    }

                    // Right side: Settings gear + RU/EN + Sun/Moon + Fixed-width Save CTA
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;

                        if icon_toolbar_button(
                            ui,
                            true,
                            self.show_settings_modal,
                            &format!("{} (Ctrl+,)", txt.settings()),
                            &pal,
                            draw_gear_glyph,
                        )
                        .clicked()
                        {
                            self.cache_breakdown = compute_cache_breakdown(&self.effective_paths);
                            self.show_settings_modal = !self.show_settings_modal;
                        }

                        segmented_frame(&pal).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                if segmented_button(ui, self.locale == Locale::En, "EN", &pal)
                                    .clicked()
                                    && self.locale != Locale::En
                                {
                                    self.locale = Locale::En;
                                    self.mark_data_changed();
                                    self.mark_settings_dirty();
                                }
                                if segmented_button(ui, self.locale == Locale::Ru, "RU", &pal)
                                    .clicked()
                                    && self.locale != Locale::Ru
                                {
                                    self.locale = Locale::Ru;
                                    self.mark_data_changed();
                                    self.mark_settings_dirty();
                                }
                            });
                        });

                        if let Some(next_theme) = theme_sun_moon_toggle(
                            ui,
                            self.theme_kind == ThemeKind::Oled,
                            &pal,
                            txt.t("Светлая тема (Daylight)", "Light theme (Daylight)"),
                            txt.t("Тёмная тема (OLED)", "Dark theme (OLED)"),
                        ) {
                            if self.theme_kind != next_theme {
                                self.theme_kind = next_theme;
                                self.theme_applied = false;
                                self.mark_settings_dirty();
                            }
                        }

                        // Fixed-width Save CTA with accessible OLED disabled contrast
                        let dirty_n = self.dirty_patches.len();
                        let save_lbl = if self.is_saving {
                            txt.t("Запись…", "Saving…").to_string()
                        } else if dirty_n > 0 {
                            format!("{} ({dirty_n})", txt.save())
                        } else {
                            txt.save().to_string()
                        };
                        let enabled = dirty_n > 0 && !self.is_saving;
                        let (srect, sresp) =
                            ui.allocate_exact_size(Vec2::new(108.0, 28.0), if enabled { Sense::click() } else { Sense::hover() });
                        let sfill = if enabled {
                            if sresp.hovered() {
                                pal.fg.linear_multiply(0.88)
                            } else {
                                pal.cta_bg
                            }
                        } else {
                            pal.card
                        };
                        let sstroke = Stroke::new(1.0, if enabled { pal.cta_bg } else { pal.border });
                        let stext_col = if enabled {
                            pal.cta_fg
                        } else if pal.dark {
                            Color32::from_rgb(0x8A, 0x8A, 0x92)
                        } else {
                            pal.muted
                        };
                        ui.painter().rect(
                            srect,
                            CornerRadius::same(6),
                            sfill,
                            sstroke,
                            egui::StrokeKind::Inside,
                        );
                        ui.painter().text(
                            srect.center(),
                            egui::Align2::CENTER_CENTER,
                            &save_lbl,
                            FontId::proportional(FONT_META),
                            stext_col,
                        );
                        let sresp = sresp.on_hover_text("Ctrl+S");
                        if enabled && sresp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            self.save_dirty_async(&ctx);
                        }
                    });
                });
            });

        // 1b. OPTIONAL STARTUP DEPENDENCY BANNER (calm 36px strip, only when tool missing)
        if self.deps_checked
            && !self.deps_status.all_installed()
            && !self.settings.dismissed_dep_banner
        {
            self.render_deps_banner(&ctx, ui, &pal, &txt);
        }

        // 2. CALM BOTTOM STATUS BAR (verbose cache stats moved into Settings -> Cache)
        egui::Panel::bottom("grs_status_bar")
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(pal.surface)
                    .inner_margin(Margin::symmetric(12, 6))
                    .stroke(Stroke::new(1.0, pal.border)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let total = self.photos.len();
                    let tagged = self.tagged_count;
                    let untagged = total.saturating_sub(tagged);
                    ui.label(
                        RichText::new(format!(
                            "{total} {} · {tagged} {} · {untagged} {}",
                            txt.t("кадров", "items"),
                            txt.t("с GPS", "tagged"),
                            txt.t("без GPS", "no GPS"),
                        ))
                        .font(FontId::monospace(FONT_META))
                        .color(pal.muted),
                    );
                    if let Some(ref scan) = self.active_scan {
                        let frac = if scan.total > 0 {
                            (scan.done as f32 / scan.total as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        ui.separator();
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .desired_width(120.0)
                                .desired_height(10.0),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} {} / {}",
                                txt.t("Сканирование", "Scanning"),
                                scan.done,
                                scan.total
                            ))
                            .font(FontId::monospace(FONT_META))
                            .color(pal.fg),
                        );
                    } else if self.last_save_files > 0 {
                        ui.separator();
                        ui.label(
                            RichText::new(format!(
                                "{}: {} / {} {}",
                                txt.t("Запись", "Saved"),
                                self.last_save_files,
                                self.last_save_ms,
                                txt.t("мс", "ms")
                            ))
                            .font(FontId::monospace(FONT_META))
                            .color(pal.tagged),
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(txt.t("Журнал", "Log"))
                                        .size(FONT_META)
                                        .color(pal.muted),
                                )
                                .frame(false),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.show_log_modal = true;
                        }
                        if let Some((msg, is_err, when)) = &self.toast_msg {
                            if when.elapsed().as_secs() < 6 {
                                ui.label(
                                    RichText::new(msg)
                                        .size(FONT_META)
                                        .strong()
                                        .color(if *is_err { pal.danger } else { pal.tagged }),
                                );
                            }
                        }
                    });
                });
            });

        // 3. COLLAPSIBLE LEFT SIDEBAR (single hairline, right_to_left fix for track close button!)
        if self.show_sidebar {
            egui::Panel::left("grs_sidebar")
                .show_separator_line(false)
                .default_size(216.0)
                .size_range(188.0..=272.0)
                .frame(
                    egui::Frame::NONE
                        .fill(pal.surface)
                        .inner_margin(Margin::symmetric(12, 12))
                        .stroke(Stroke::new(1.0, pal.border)),
                )
                .show(ui, |ui| {
                    self.render_sidebar(&ctx, ui, &pal, &txt);
                });
        }

        // 4 & 5. MAIN WORKSPACE — Custom ratio-based non-snapping SplitPanes!
        let has_copied = self.copied_patch.is_some();
        let hover_cfg = self.hover_config();
        let modal_open = self.any_modal_open();
        let mut grid_hover: Option<PathBuf> = None;
        let mut map_hover: Option<PathBuf> = None;

        match self.preset {
            WorkspacePreset::MapFilmstrip => {
                // Bottom resizable filmstrip (exact height persisted in settings.json)
                let avail_h = ui.available_height().max(260.0);
                let max_strip = (avail_h * 0.45).clamp(148.0, 340.0);
                self.filmstrip_height = self.filmstrip_height.clamp(148.0, max_strip);
                let strip_h = self.filmstrip_height;

                let full_rect = ui.available_rect_before_wrap();
                let split_y = (full_rect.max.y - strip_h).round();
                let map_rect = Rect::from_min_max(full_rect.min, Pos2::new(full_rect.max.x, split_y));
                let handle_rect = Rect::from_min_max(
                    Pos2::new(full_rect.min.x, split_y - 3.0),
                    Pos2::new(full_rect.max.x, split_y + 3.0),
                );
                let strip_rect =
                    Rect::from_min_max(Pos2::new(full_rect.min.x, split_y), full_rect.max);

                // Split right inspector off map_rect
                let insp_w = (map_rect.width() * 0.28).clamp(320.0, 460.0);
                let insp_rect = Rect::from_min_max(
                    Pos2::new(map_rect.max.x - insp_w, map_rect.min.y),
                    map_rect.max,
                );
                let map_only_rect = Rect::from_min_max(
                    map_rect.min,
                    Pos2::new(map_rect.max.x - insp_w, map_rect.max.y),
                );

                // Map region
                let mut map_ui = ui.new_child(egui::UiBuilder::new().max_rect(map_only_rect).id_salt("ws_mf_map"));
                let map_act = show_map_pane(
                    &mut map_ui,
                    &mut self.map_state,
                    &visible_photos,
                    &dirty_set,
                    &self.selected_paths,
                    self.active_path.as_ref(),
                    self.hovered_path.as_ref(),
                    &self.tracks_display,
                    self.geocoder.as_deref(),
                    self.locale,
                    &mut self.show_ru_map_labels,
                    &pal,
                    &txt,
                );
                map_hover = self.handle_map_action(&ctx, map_act);

                // Inspector region
                let mut insp_ui = ui.new_child(egui::UiBuilder::new().max_rect(insp_rect).id_salt("ws_mf_insp"));
                egui::Frame::NONE
                    .fill(pal.surface)
                    .inner_margin(Margin::symmetric(12, 8))
                    .stroke(Stroke::new(1.0, pal.border))
                    .show(&mut insp_ui, |ui| {
                        self.render_inspector_contents(&ctx, ui, &visible_photos, &pal, &txt);
                    });

                // Filmstrip region
                let mut strip_ui = ui.new_child(egui::UiBuilder::new().max_rect(strip_rect).id_salt("ws_mf_strip"));
                egui::Frame::NONE
                    .fill(pal.bg)
                    .stroke(Stroke::new(1.0, pal.border))
                    .show(&mut strip_ui, |ui| {
                        let grid_act = show_filmstrip(
                            ui,
                            &visible_photos,
                            self.photos.len(),
                            &dirty_set,
                            &self.selected_paths,
                            self.active_path.as_ref(),
                            self.hovered_path.as_ref(),
                            has_copied,
                            hover_cfg,
                            modal_open,
                            &mut self.grid_state,
                            &mut self.gps_filter,
                            &mut self.format_filter,
                            &mut self.sort_by,
                            &mut self.sort_desc,
                            &mut self.thumbs,
                            &pal,
                            &txt,
                        );
                        grid_hover = self.handle_grid_action(&ctx, &visible_photos, grid_act);
                    });

                // Interactive horizontal splitter (drag up/down, double-click resets)
                if let Some(dy) = draw_splitter(ui, "grs_mf_h_split", handle_rect, true, &pal) {
                    self.filmstrip_height = (self.filmstrip_height - dy).clamp(148.0, max_strip);
                    self.mark_settings_dirty();
                } else if ui
                    .interact(handle_rect, Id::unique("grs_mf_h_split_dbl"), Sense::click())
                    .double_clicked()
                {
                    self.filmstrip_height = 196.0;
                    self.mark_settings_dirty();
                }
            }
            WorkspacePreset::GridSplit | WorkspacePreset::Studio => {
                let full_rect = ui.available_rect_before_wrap();
                let default_ratio = if self.preset == WorkspacePreset::Studio {
                    0.46
                } else {
                    0.42
                };
                let (total_w, min_right_ratio, max_right_ratio, clamped_right_ratio) =
                    safe_split_bounds(full_rect.width(), 380.0, 340.0, self.right_workbench_ratio);
                self.right_workbench_ratio = clamped_right_ratio;

                let right_w = (total_w * self.right_workbench_ratio).round();
                let split_x = (full_rect.max.x - right_w).round();

                let grid_rect =
                    Rect::from_min_max(full_rect.min, Pos2::new(split_x, full_rect.max.y));
                let right_rect =
                    Rect::from_min_max(Pos2::new(split_x, full_rect.min.y), full_rect.max);
                let v_handle_rect = Rect::from_min_max(
                    Pos2::new(split_x - 3.0, full_rect.min.y),
                    Pos2::new(split_x + 3.0, full_rect.max.y),
                );

                // LEFT / CENTER: Photo Grid (ALWAYS visible!)
                let mut grid_ui = ui.new_child(egui::UiBuilder::new().max_rect(grid_rect).id_salt("ws_gs_grid"));
                egui::Frame::NONE
                    .fill(pal.bg)
                    .show(&mut grid_ui, |ui| {
                        let grid_act = show_photo_browser(
                            ui,
                            &visible_photos,
                            self.photos.len(),
                            &dirty_set,
                            &self.selected_paths,
                            self.active_path.as_ref(),
                            self.hovered_path.as_ref(),
                            has_copied,
                            self.grid_card_width,
                            hover_cfg,
                            modal_open,
                            &mut self.grid_state,
                            &mut self.gps_filter,
                            &mut self.format_filter,
                            &mut self.view_mode,
                            &mut self.sort_by,
                            &mut self.sort_desc,
                            &mut self.thumbs,
                            &pal,
                            &txt,
                        );
                        grid_hover = self.handle_grid_action(&ctx, &visible_photos, grid_act);
                    });

                // RIGHT WORKBENCH: Vertical SplitPane (ZERO snap-back!)
                let (total_h, min_map_ratio, max_map_ratio, clamped_map_ratio) =
                    safe_split_bounds(right_rect.height(), 180.0, 200.0, self.map_split_ratio);
                self.map_split_ratio = clamped_map_ratio;

                let top_h = (total_h * self.map_split_ratio).round();
                let split_y = right_rect.min.y + top_h;
                let top_rect =
                    Rect::from_min_max(right_rect.min, Pos2::new(right_rect.max.x, split_y));
                let bot_rect =
                    Rect::from_min_max(Pos2::new(right_rect.min.x, split_y), right_rect.max);
                let h_handle_rect = Rect::from_min_max(
                    Pos2::new(right_rect.min.x, split_y - 3.0),
                    Pos2::new(right_rect.max.x, split_y + 3.0),
                );

                // Single clean hairline on left border of right workbench
                ui.painter().vline(
                    split_x,
                    right_rect.y_range(),
                    Stroke::new(1.0, pal.border),
                );

                if self.preset == WorkspacePreset::Studio {
                    let top_slot = self.studio_top_slot;
                    let bot_slot = self.studio_bottom_tab;
                    let top_hdr_h = 30.0;
                    let bot_hdr_h = 30.0;

                    // Top Slot Header + Swap Button
                    let top_hdr = Rect::from_min_size(top_rect.min, Vec2::new(top_rect.width(), top_hdr_h));
                    let top_body = Rect::from_min_max(
                        Pos2::new(top_rect.min.x + 1.0, top_rect.min.y + top_hdr_h),
                        top_rect.max,
                    );
                    let mut th_ui = ui.new_child(egui::UiBuilder::new().max_rect(top_hdr).id_salt("ws_st_th"));
                    self.render_studio_header(&mut th_ui, true, top_slot, &pal, &txt);

                    let mut tb_ui = ui.new_child(egui::UiBuilder::new().max_rect(top_body).id_salt(("ws_st_tb", top_slot as u8)));
                    self.render_studio_slot(&ctx, &mut tb_ui, top_slot, &visible_photos, &dirty_set, &pal, &txt, &mut map_hover);

                    // Bottom Slot Header (tabs + swap)
                    let bot_hdr = Rect::from_min_size(bot_rect.min, Vec2::new(bot_rect.width(), bot_hdr_h));
                    let bot_body = Rect::from_min_max(
                        Pos2::new(bot_rect.min.x + 1.0, bot_rect.min.y + bot_hdr_h),
                        bot_rect.max,
                    );
                    let mut bh_ui = ui.new_child(egui::UiBuilder::new().max_rect(bot_hdr).id_salt("ws_st_bh"));
                    self.render_studio_header(&mut bh_ui, false, bot_slot, &pal, &txt);

                    let mut bb_ui = ui.new_child(egui::UiBuilder::new().max_rect(bot_body).id_salt(("ws_st_bb", bot_slot as u8)));
                    self.render_studio_slot(&ctx, &mut bb_ui, bot_slot, &visible_photos, &dirty_set, &pal, &txt, &mut map_hover);
                } else {
                    // Grid + Map (Map & Inspector swappable!)
                    let (map_slot_rect, insp_slot_rect) = if self.swap_grid_map_vertical {
                        (bot_rect, top_rect)
                    } else {
                        (top_rect, bot_rect)
                    };
                    let map_slot_rect = Rect::from_min_max(
                        Pos2::new(map_slot_rect.min.x + 1.0, map_slot_rect.min.y),
                        map_slot_rect.max,
                    );
                    let insp_slot_rect = Rect::from_min_max(
                        Pos2::new(insp_slot_rect.min.x + 1.0, insp_slot_rect.min.y),
                        insp_slot_rect.max,
                    );

                    let mut m_ui = ui.new_child(egui::UiBuilder::new().max_rect(map_slot_rect).id_salt("ws_gs_map"));
                    let map_act = show_map_pane(
                        &mut m_ui,
                        &mut self.map_state,
                        &visible_photos,
                        &dirty_set,
                        &self.selected_paths,
                        self.active_path.as_ref(),
                        self.hovered_path.as_ref(),
                        &self.tracks_display,
                        self.geocoder.as_deref(),
                        self.locale,
                        &mut self.show_ru_map_labels,
                        &pal,
                        &txt,
                    );
                    map_hover = self.handle_map_action(&ctx, map_act);

                    let mut i_ui = ui.new_child(egui::UiBuilder::new().max_rect(insp_slot_rect).id_salt("ws_gs_insp"));
                    egui::Frame::NONE
                        .fill(pal.surface)
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(&mut i_ui, |ui| {
                            self.render_inspector_contents(&ctx, ui, &visible_photos, &pal, &txt);
                        });
                }

                // Vertical splitter (drag left/right)
                if let Some(dx) = draw_splitter(ui, "grs_v_split", v_handle_rect, false, &pal) {
                    self.right_workbench_ratio =
                        ((right_w - dx) / total_w).clamp(min_right_ratio, max_right_ratio);
                    self.mark_settings_dirty();
                } else if ui
                    .interact(v_handle_rect, Id::unique("grs_v_split_dbl"), Sense::click())
                    .double_clicked()
                {
                    self.right_workbench_ratio = default_ratio;
                    self.mark_settings_dirty();
                }

                // Horizontal splitter (drag up/down — 100% free, zero snap-back!)
                if let Some(dy) = draw_splitter(ui, "grs_h_split", h_handle_rect, true, &pal) {
                    self.map_split_ratio =
                        ((top_h + dy) / total_h).clamp(min_map_ratio, max_map_ratio);
                    self.mark_settings_dirty();
                } else if ui
                    .interact(h_handle_rect, Id::unique("grs_h_split_dbl"), Sense::click())
                    .double_clicked()
                {
                    self.map_split_ratio = 0.48;
                    self.mark_settings_dirty();
                }
            }
        }

        // Unify hovered_path cleanly (fixes bug where map overwrote grid hover!)
        self.hovered_path = grid_hover.or(map_hover);

        // 6. MODALS
        self.render_modals(&ctx, &pal, &txt);

        if self.settings_dirty {
            self.sync_and_save_settings();
        }
    }
}

impl GeoRustSetterApp {
    fn render_studio_header(
        &mut self,
        ui: &mut Ui,
        is_top: bool,
        current: StudioSlot,
        pal: &Palette,
        txt: &Texts,
    ) {
        egui::Frame::NONE
            .fill(pal.card)
            .stroke(Stroke::new(1.0, pal.subtle_border))
            .inner_margin(Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (slot, lbl) in [
                        (StudioSlot::Preview, txt.tab_preview()),
                        (StudioSlot::Map, txt.t("Карта", "Map")),
                        (StudioSlot::Tags, txt.t("EXIF и теги", "EXIF & Tags")),
                    ] {
                        if segmented_button(ui, current == slot, lbl, pal).clicked() {
                            if is_top {
                                self.studio_top_slot = slot;
                            } else {
                                self.studio_bottom_tab = slot;
                            }
                            self.mark_settings_dirty();
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if small_icon_button(
                            ui,
                            Vec2::new(22.0, 22.0),
                            txt.t("Поменять верх и низ", "Swap top & bottom panes"),
                            pal,
                            draw_swap_glyph,
                        )
                        .clicked()
                        {
                            std::mem::swap(&mut self.studio_top_slot, &mut self.studio_bottom_tab);
                            if self.studio_top_slot == self.studio_bottom_tab {
                                self.studio_bottom_tab = self.studio_top_slot.next();
                            }
                            self.mark_settings_dirty();
                        }
                    });
                });
            });
    }

    fn render_deps_banner(&mut self, ctx: &egui::Context, ui: &mut Ui, pal: &Palette, txt: &Texts) {
        let missing_et = !self.deps_status.exiftool.installed;
        let missing_ff = !self.deps_status.ffmpeg.installed;
        let names = match (missing_et, missing_ff) {
            (true, true) => "ExifTool и FFmpeg",
            (true, false) => "ExifTool",
            (false, true) => "FFmpeg",
            (false, false) => return,
        };
        let detail = match (missing_et, missing_ff) {
            (true, true) => txt.t(
                "Основные JPEG/PNG/XMP работают сразу. Для RAW-записи, сложных MP4 и кадров видео установите компоненты.",
                "Core JPEG/PNG/XMP work out of the box. Install components for RAW embedding, complex MP4, and video thumbnails.",
            ),
            (true, false) => txt.t(
                "Нужен для прямой записи внутрь RAW и сложных MP4/MOV.",
                "Required for embedded RAW writes and complex MP4/MOV containers.",
            ),
            (false, true) => txt.t(
                "Нужен для генерации кадров-превью из видео MP4/MOV.",
                "Required for extracting preview frames from MP4/MOV videos.",
            ),
            (false, false) => "",
        };

        egui::Panel::top("grs_deps_banner")
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(pal.card)
                    .inner_margin(Margin::symmetric(12, 6))
                    .stroke(Stroke::new(1.0, pal.subtle_border)),
            )
            .show(ui, |ui| {
                let rect = ui.max_rect();
                ui.painter().vline(
                    rect.min.x - 12.0,
                    rect.y_range(),
                    Stroke::new(3.0, pal.dirty),
                );
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if let Some((tool, ref cancel, ref prog)) = self.installing_tool {
                        let frac = prog
                            .total_bytes
                            .filter(|&t| t > 0)
                            .map(|t| (prog.downloaded_bytes as f32 / t as f32).clamp(0.0, 1.0))
                            .unwrap_or(0.0);
                        ui.label(
                            RichText::new(format!(
                                "{} {} ({})…",
                                txt.t("Установка", "Installing"),
                                tool.display_name(),
                                prog.phase
                            ))
                            .size(FONT_META)
                            .strong()
                            .color(pal.fg),
                        );
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .desired_width(180.0)
                                .desired_height(10.0),
                        );
                        if ui
                            .button(RichText::new(txt.t("Отмена", "Cancel")).size(FONT_META))
                            .clicked()
                        {
                            cancel.store(true, Ordering::Relaxed);
                        }
                    } else {
                        ui.label(
                            RichText::new(format!(
                                "{} {names}. {detail}",
                                txt.t("Не найдены компоненты:", "Missing components:")
                            ))
                            .size(FONT_META)
                            .color(pal.fg),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if small_icon_button(
                                ui,
                                Vec2::new(22.0, 22.0),
                                txt.t("Скрыть уведомление", "Dismiss notice"),
                                pal,
                                draw_close_glyph,
                            )
                            .clicked()
                            {
                                self.settings.dismissed_dep_banner = true;
                                self.mark_settings_dirty();
                            }
                            if ui
                                .button(RichText::new(txt.settings()).size(FONT_META))
                                .clicked()
                            {
                                self.settings_tab = SettingsTab::Components;
                                self.show_settings_modal = true;
                            }
                            let target = if missing_et {
                                ToolKind::ExifTool
                            } else {
                                ToolKind::Ffmpeg
                            };
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!(
                                            "{} {}",
                                            txt.t("Установить", "Install"),
                                            target.display_name()
                                        ))
                                        .size(FONT_META)
                                        .strong()
                                        .color(pal.cta_fg),
                                    )
                                    .fill(pal.cta_bg)
                                    .min_size(Vec2::new(0.0, 24.0)),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.start_tool_install(ctx, target);
                            }
                        });
                    }
                });
            });
    }

    fn render_sidebar(&mut self, ctx: &egui::Context, ui: &mut Ui, pal: &Palette, txt: &Texts) {
        egui::ScrollArea::vertical()
            .id_salt("grs_sidebar_scroll")
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;

                // Search
                section_heading(ui, txt.t("Поиск", "Search"), pal);
                ui.horizontal(|ui| {
                    let has_q = !self.search_text.is_empty();
                    let w = (ui.available_width() - if has_q { 30.0 } else { 0.0 }).max(100.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.search_text)
                            .desired_width(w)
                            .hint_text(txt.t("Файл, город, камера…", "File, city, camera…")),
                    );
                    if has_q
                        && small_icon_button(
                            ui,
                            Vec2::new(24.0, 24.0),
                            txt.t("Очистить поиск", "Clear search"),
                            pal,
                            draw_close_glyph,
                        )
                        .clicked()
                    {
                        self.search_text.clear();
                    }
                });

                ui.add_space(8.0);

                // Library Facets
                section_heading(ui, txt.t("Библиотека", "Library"), pal);
                if let Some(dir) = &self.current_folder {
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                dir.file_name()
                                    .unwrap_or(dir.as_os_str())
                                    .to_string_lossy(),
                            )
                            .font(FontId::monospace(FONT_META))
                            .color(pal.fg),
                        )
                        .truncate(),
                    )
                    .on_hover_text(dir.display().to_string());
                }
                let total_n = self.photos.len();
                let tagged_n = self.tagged_count;
                let untagged_n = total_n.saturating_sub(tagged_n);
                let dirty_n = self.dirty_patches.len();

                for (facet, label, count, dot_col) in [
                    (
                        GpsQuickFilter::All,
                        txt.t("Все кадры", "All Photos"),
                        total_n,
                        pal.primary,
                    ),
                    (GpsQuickFilter::Tagged, txt.filter_tagged(), tagged_n, pal.tagged),
                    (
                        GpsQuickFilter::Untagged,
                        txt.filter_untagged(),
                        untagged_n,
                        pal.muted,
                    ),
                    (GpsQuickFilter::Dirty, txt.filter_dirty(), dirty_n, pal.dirty),
                ] {
                    let active = self.gps_filter == facet;
                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 28.0),
                        Sense::click(),
                    );
                    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                    let bg = if active {
                        pal.pill_active_bg
                    } else if resp.hovered() {
                        pal.card_hover
                    } else {
                        Color32::TRANSPARENT
                    };
                    let stroke = if active {
                        Stroke::new(1.0, pal.border)
                    } else {
                        Stroke::NONE
                    };
                    ui.painter().rect(
                        rect,
                        CornerRadius::same(6),
                        bg,
                        stroke,
                        egui::StrokeKind::Inside,
                    );
                    let cy = rect.center().y;
                    ui.painter()
                        .circle_filled(Pos2::new(rect.min.x + 11.0, cy), 3.2, dot_col);
                    ui.painter().text(
                        Pos2::new(rect.min.x + 22.0, cy),
                        egui::Align2::LEFT_CENTER,
                        label,
                        FontId::proportional(FONT_BODY),
                        if active { pal.fg } else { pal.muted },
                    );
                    ui.painter().text(
                        Pos2::new(rect.max.x - 8.0, cy),
                        egui::Align2::RIGHT_CENTER,
                        count.to_string(),
                        FontId::monospace(FONT_META),
                        if active { pal.fg } else { pal.muted },
                    );
                    if resp.clicked() {
                        self.gps_filter = facet;
                    }
                }

                ui.add_space(8.0);
                ui.separator();

                // Rating & Radius (+ `?` explainer for XMP:Rating)
                ui.horizontal(|ui| {
                    section_heading(ui, txt.t("Рейтинг и радиус", "Rating & Radius"), pal);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        question_help_button(ui, "grs_sidebar_rating_help", pal, txt);
                    });
                });
                segmented_frame(pal).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for (r, lbl) in [
                            (0_i8, txt.t("Все", "Any")),
                            (3_i8, "3+"),
                            (4_i8, "4+"),
                            (5_i8, "5"),
                        ] {
                            if segmented_button(ui, self.min_rating == r, lbl, pal).clicked() {
                                self.min_rating = r;
                            }
                        }
                    });
                });
                let prev_nearby = self.nearby_50km;
                ui.checkbox(
                    &mut self.nearby_50km,
                    txt.t("Рядом (≤ 50 км)", "Nearby (≤ 50 km)"),
                );
                if self.nearby_50km != prev_nearby {
                    if self.nearby_50km {
                        self.nearby_origin = self
                            .active_path
                            .as_ref()
                            .and_then(|ap| self.photo_index.get(ap))
                            .and_then(|&i| {
                                let eff = self.effective_photo(&self.photos[i]);
                                eff.geo.map(|g| {
                                    let lbl = eff
                                        .location
                                        .city
                                        .unwrap_or_else(|| format!("{:.2}, {:.2}", g.lat, g.lon));
                                    (g.lat, g.lon, lbl)
                                })
                            });
                    } else {
                        self.nearby_origin = None;
                    }
                    self.mark_data_changed();
                }
                if let Some((_, _, ref origin_lbl)) = self.nearby_origin {
                    ui.label(
                        RichText::new(format!("≤ 50 {} — {origin_lbl}", txt.t("км", "km")))
                            .size(FONT_META)
                            .color(pal.muted),
                    );
                }

                ui.add_space(8.0);
                ui.separator();

                // Saved Favorites
                section_heading(ui, txt.t("Избранные места", "Favorites"), pal);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let w = (ui.available_width() - 32.0).max(90.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.new_favorite_name)
                            .desired_width(w)
                            .hint_text(txt.t("Название места…", "Place name…")),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if small_icon_button(
                        ui,
                        Vec2::new(24.0, 24.0),
                        txt.t(
                            "Сохранить текущую точку в избранное",
                            "Save current spot as favorite",
                        ),
                        pal,
                        draw_plus_glyph,
                    )
                    .clicked()
                        || enter
                    {
                        self.save_favorite_at(None);
                    }
                });

                if self.favorites.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(txt.t(
                                "Сохраните точку — 1 клик привяжет кадры",
                                "Save a spot to tag photos in 1 click",
                            ))
                            .size(FONT_META)
                            .color(pal.muted),
                        )
                        .wrap(),
                    );
                } else {
                    let mut apply_fav: Option<FavoriteLocation> = None;
                    let mut delete_fav_id: Option<i64> = None;
                    for fav in &self.favorites {
                        ui.horizontal(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if small_icon_button(
                                    ui,
                                    Vec2::new(20.0, 20.0),
                                    txt.t("Удалить", "Delete"),
                                    pal,
                                    draw_close_glyph,
                                )
                                .clicked()
                                {
                                    delete_fav_id = Some(fav.id);
                                }
                                let btn_w = ui.available_width().max(80.0);
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(&fav.name).size(FONT_META),
                                        )
                                        .min_size(Vec2::new(btn_w, 24.0)),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text(format!("{:.4}, {:.4}", fav.lat, fav.lon))
                                    .clicked()
                                {
                                    apply_fav = Some(fav.clone());
                                }
                            });
                        });
                    }
                    if let Some(fav) = apply_fav {
                        self.map_state.focus_lat_lon(fav.lat, fav.lon, Some(13.0));
                        if !self.target_paths().is_empty() {
                            self.stage_patch_for_targets(fav.to_metadata_patch());
                            self.push_toast(
                                format!("{}: {}", txt.t("Привязано", "Tagged"), fav.name),
                                false,
                            );
                        }
                    }
                    if let Some(id) = delete_fav_id {
                        let _ = self.catalog.delete_favorite(id);
                        self.favorites = self.catalog.list_favorites().unwrap_or_default();
                    }
                }

                ui.add_space(8.0);
                ui.separator();

                // GPX Tracks List (right_to_left FIRST so close button never clips/pushes sidebar!)
                ui.horizontal(|ui| {
                    section_heading(ui, txt.t("Треки GPX", "GPX Tracks"), pal);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if small_icon_button(
                            ui,
                            Vec2::new(22.0, 22.0),
                            txt.t("Загрузить GPS-трек", "Load GPS track"),
                            pal,
                            draw_plus_glyph,
                        )
                        .clicked()
                        {
                            if let Some(f) = rfd::FileDialog::new()
                                .add_filter(
                                    "GPS Tracks",
                                    &["gpx", "kml", "kmz", "fit", "nmea", "log"],
                                )
                                .pick_file()
                            {
                                self.load_track_async(ctx, f);
                            }
                        }
                    });
                });
                if self.tracks_full.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(txt.t(
                                "Перетащите .gpx / .kml / .fit в окно",
                                "Drop .gpx / .kml / .fit onto window",
                            ))
                            .size(FONT_META)
                            .color(pal.muted),
                        )
                        .wrap(),
                    );
                } else {
                    let mut remove_track_idx: Option<usize> = None;
                    for (i, tr) in self.tracks_full.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if small_icon_button(
                                    ui,
                                    Vec2::new(20.0, 20.0),
                                    txt.t("Убрать трек", "Remove track"),
                                    pal,
                                    draw_close_glyph,
                                )
                                .clicked()
                                {
                                    remove_track_idx = Some(i);
                                }
                                ui.with_layout(
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        let (dr, _) = ui.allocate_exact_size(
                                            Vec2::new(8.0, 14.0),
                                            Sense::hover(),
                                        );
                                        ui.painter()
                                            .circle_filled(dr.center(), 2.5, pal.primary);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!(
                                                    "{} ({})",
                                                    tr.name,
                                                    tr.point_count()
                                                ))
                                                .size(FONT_META)
                                                .color(pal.fg),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );
                            });
                        });
                    }
                    if let Some(idx) = remove_track_idx {
                        self.tracks_full.remove(idx);
                        self.tracks_display.remove(idx);
                    }
                }
            });
    }

    fn render_modals(&mut self, ctx: &egui::Context, pal: &Palette, txt: &Texts) {
        // A. Custom Theme JSON Modal
        if self.show_theme_modal {
            let mut open_win = true;
            egui::Window::new(txt.t("Своя тема (JSON)", "Custom Theme (JSON)"))
                .open(&mut open_win)
                .collapsible(false)
                .resizable(false)
                .default_width(380.0)
                .show(ctx, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.theme_json_buf)
                            .font(FontId::monospace(FONT_META))
                            .desired_rows(9)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(8.0);
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(txt.t("Применить", "Apply"))
                                    .strong()
                                    .color(pal.cta_fg),
                            )
                            .fill(pal.cta_bg),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        if let Ok(parsed) =
                            serde_json::from_str::<CustomThemeSeeds>(&self.theme_json_buf)
                        {
                            self.custom_theme = parsed;
                            self.theme_kind = ThemeKind::Custom;
                            self.theme_applied = false;
                            self.mark_settings_dirty();
                        }
                    }
                });
            if !open_win {
                self.show_theme_modal = false;
            }
        }

        // B. GPX Track Sync Modal
        if self.show_gpx_modal {
            let mut open_win = true;
            egui::Window::new(txt.t("Синхронизация с GPS-треком", "GPS Track Sync"))
                .open(&mut open_win)
                .collapsible(false)
                .resizable(false)
                .default_width(380.0)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .button(txt.t("Загрузить трек…", "Load Track…"))
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            if let Some(f) = rfd::FileDialog::new()
                                .add_filter(
                                    "GPS Tracks",
                                    &["gpx", "kml", "kmz", "fit", "nmea", "log"],
                                )
                                .pick_file()
                            {
                                self.load_track_async(ctx, f);
                            }
                        }
                        ui.label(format!(
                            "{}: {}",
                            txt.t("Треков", "Tracks"),
                            self.tracks_full.len()
                        ));
                    });
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(txt.t("Макс. разрыв (с):", "Max gap (s):"));
                        ui.add(
                            egui::DragValue::new(&mut self.gpx_opts.max_diff_secs)
                                .range(10..=86400),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label(txt.t("Сдвиг часов камеры (с):", "Camera clock offset (s):"));
                        ui.add(
                            egui::DragValue::new(&mut self.gpx_opts.camera_clock_offset_secs)
                                .range(-86400..=86400),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label(txt.t("Часовой пояс (с):", "Timezone offset (s):"));
                        ui.add(
                            egui::DragValue::new(&mut self.gpx_opts.timezone_offset_secs)
                                .range(-50400..=50400),
                        );
                    });
                    ui.checkbox(
                        &mut self.gpx_opts.interpolate,
                        txt.t("Интерполяция точек", "Interpolate trackpoints"),
                    );
                    ui.checkbox(
                        &mut self.gpx_opts.compute_heading,
                        txt.t("Вычислить азимут камеры", "Derive camera heading"),
                    );
                    ui.add_space(8.0);
                    if ui
                        .add_enabled(
                            !self.tracks_full.is_empty() && !self.photos.is_empty(),
                            egui::Button::new(
                                RichText::new(
                                    txt.t("Привязать фото к треку", "Sync Photos to Tracks"),
                                )
                                .strong()
                                .color(pal.cta_fg),
                            )
                            .fill(pal.cta_bg),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        let inputs: Vec<(PathBuf, i64)> = self
                            .photos
                            .iter()
                            .filter_map(|p| p.taken_at_unix_ms.map(|ts| (p.path.clone(), ts)))
                            .collect();
                        let matches =
                            sync_photos_to_tracks(&inputs, &self.tracks_full, &self.gpx_opts);
                        let mut count = 0usize;
                        for m in matches {
                            if let Some(g) = m.geo {
                                self.mark_data_changed();
                                self.view_key = None;
                                let entry = self.dirty_patches.entry(m.path).or_default();
                                entry.lat = FieldPatch::Set(g.lat);
                                entry.lon = FieldPatch::Set(g.lon);
                                if let Some(a) = g.altitude_m {
                                    entry.altitude_m = FieldPatch::Set(a);
                                }
                                if let Some(h) = g.heading_deg {
                                    entry.heading_deg = FieldPatch::Set(h);
                                }
                                count += 1;
                            }
                        }
                        self.push_toast(
                            format!("{}: {count} / {}", txt.gpx_sync(), inputs.len()),
                            false,
                        );
                        self.show_gpx_modal = false;
                    }
                });
            if !open_win {
                self.show_gpx_modal = false;
            }
        }

        // C. Full-Size Lightbox Preview Modal
        if self.show_preview_modal {
            if let Some(ap) = self.active_path.clone() {
                let mut open_win = true;
                egui::Window::new(ap.file_name().and_then(|s| s.to_str()).unwrap_or("Preview"))
                    .open(&mut open_win)
                    .collapsible(false)
                    .default_size([960.0, 660.0])
                    .show(ctx, |ui| {
                        if let Some(tex) =
                            self.thumbs.get_or_request(ctx, &ap, ThumbVariant::Preview)
                        {
                            let avail = ui.available_size();
                            let ts = tex.resolution_vec2();
                            let sc = (avail.x / ts.x).min(avail.y / ts.y).min(1.0);
                            ui.centered_and_justified(|ui| {
                                ui.image((tex.id(), ts * sc));
                            });
                        } else {
                            ui.centered_and_justified(|ui| {
                                ui.spinner();
                            });
                        }
                    });
                if !open_win {
                    self.show_preview_modal = false;
                }
            }
        }

        // D. Human-Readable Save Error Modal
        if let Some((total, failures)) = self.error_modal_items.clone() {
            let mut open_win = true;
            let mut close_now = false;
            let mut open_log = false;
            egui::Window::new(txt.t("Ошибки сохранения", "Save Errors"))
                .open(&mut open_win)
                .collapsible(false)
                .resizable(false)
                .default_width(520.0)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.horizontal(|ui| {
                        let (ir, _) = ui.allocate_exact_size(Vec2::new(20.0, 20.0), Sense::hover());
                        draw_warning_glyph(ui.painter(), ir.center(), 8.0, pal.danger);
                        ui.label(
                            RichText::new(format!(
                                "{} {} {} {total} {}",
                                txt.t("Не удалось сохранить", "Failed to save"),
                                failures.len(),
                                txt.t("из", "of"),
                                txt.t("файлов", "files")
                            ))
                            .size(FONT_SUBHEAD)
                            .strong()
                            .color(pal.fg),
                        );
                    });

                    egui::ScrollArea::vertical()
                        .id_salt("grs_err_modal_scroll")
                        .max_height(260.0)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 8.0;
                            for f in &failures {
                                egui::Frame::NONE
                                    .fill(pal.card)
                                    .stroke(Stroke::new(1.0, pal.border))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::symmetric(12, 8))
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing.y = 4.0;
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(f.format.as_str())
                                                    .font(FontId::monospace(FONT_META))
                                                    .color(pal.muted),
                                            );
                                            ui.label(
                                                RichText::new(&f.file_name)
                                                    .size(FONT_BODY)
                                                    .strong()
                                                    .color(pal.fg),
                                            );
                                        });
                                        let summary = match self.locale {
                                            Locale::Ru => &f.summary_ru,
                                            Locale::En => &f.summary_en,
                                        };
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(summary)
                                                    .size(FONT_META)
                                                    .color(pal.fg),
                                            )
                                            .wrap(),
                                        );
                                        egui::CollapsingHeader::new(
                                            RichText::new(txt.t(
                                                "Технические подробности",
                                                "Technical details",
                                            ))
                                            .size(FONT_META)
                                            .color(pal.muted),
                                        )
                                        .id_salt(("err_detail", &f.path))
                                        .show(ui, |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&f.technical_detail)
                                                        .font(FontId::monospace(FONT_META))
                                                        .color(pal.muted),
                                                )
                                                .wrap(),
                                            );
                                            if ui
                                                .button(
                                                    RichText::new(txt.t("Копировать", "Copy"))
                                                        .size(FONT_META),
                                                )
                                                .clicked()
                                            {
                                                ctx.copy_text(f.technical_detail.clone());
                                            }
                                        });
                                    });
                            }
                        });

                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui
                            .button(RichText::new(txt.t("Открыть журнал", "Open Log")).size(FONT_META))
                            .clicked()
                        {
                            open_log = true;
                        }
                        if ui
                            .button(
                                RichText::new(txt.t("Настройки → Компоненты", "Settings → Components"))
                                    .size(FONT_META),
                            )
                            .clicked()
                        {
                            self.settings_tab = SettingsTab::Components;
                            self.show_settings_modal = true;
                            close_now = true;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(txt.t("Закрыть", "Close"))
                                            .size(FONT_META)
                                            .strong()
                                            .color(pal.cta_fg),
                                    )
                                    .fill(pal.cta_bg)
                                    .min_size(Vec2::new(88.0, 28.0)),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                close_now = true;
                            }
                        });
                    });
                });
            if open_log {
                self.show_log_modal = true;
                self.error_modal_items = None;
            } else if !open_win || close_now {
                self.error_modal_items = None;
            }
        }

        // E. Settings Modal (4 clean tabs)
        if self.show_settings_modal {
            self.render_settings_modal(ctx, pal, txt);
        }

        // F. Activity Log Viewer Modal
        if self.show_log_modal {
            self.render_log_modal(ctx, pal, txt);
        }
    }

    fn render_settings_modal(&mut self, ctx: &egui::Context, pal: &Palette, txt: &Texts) {
        let mut open_win = true;
        egui::Window::new(txt.settings())
            .open(&mut open_win)
            .collapsible(false)
            .resizable(false)
            .default_width(560.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(536.0);
                ui.spacing_mut().item_spacing.y = 12.0;

                // Tab bar
                segmented_frame(pal).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for (t, lbl) in [
                            (SettingsTab::Workspace, txt.t("Рабочая область", "Workspace")),
                            (SettingsTab::HoverCard, txt.t("Подсказка EXIF", "Hover EXIF")),
                            (SettingsTab::CacheAndWrite, txt.t("Кэш и запись", "Cache & Write")),
                            (SettingsTab::Components, txt.t("Компоненты", "Components")),
                        ] {
                            if segmented_button(ui, self.settings_tab == t, lbl, pal).clicked() {
                                self.settings_tab = t;
                                if t == SettingsTab::CacheAndWrite {
                                    self.cache_breakdown =
                                        compute_cache_breakdown(&self.effective_paths);
                                }
                            }
                        }
                    });
                });

                match self.settings_tab {
                    SettingsTab::Workspace => {
                        section_heading(ui, txt.t("Пресет раскладки", "Workspace preset"), pal);
                        segmented_frame(pal).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                for (p, lbl) in [
                                    (WorkspacePreset::GridSplit, txt.layout_grid_split()),
                                    (WorkspacePreset::Studio, txt.layout_studio()),
                                    (WorkspacePreset::MapFilmstrip, txt.layout_map_strip()),
                                ] {
                                    if segmented_button(ui, self.preset == p, lbl, pal).clicked() {
                                        self.preset = p;
                                        self.mark_settings_dirty();
                                    }
                                }
                            });
                        });

                        if ui
                            .checkbox(
                                &mut self.show_sidebar,
                                txt.t("Показывать боковую панель", "Show left sidebar"),
                            )
                            .changed()
                        {
                            self.mark_settings_dirty();
                        }
                        if ui
                            .checkbox(
                                &mut self.swap_grid_map_vertical,
                                txt.t(
                                    "В режиме «Сетка + Карта» поменять карту и инспектор местами",
                                    "Swap map and inspector vertically in Grid + Map",
                                ),
                            )
                            .changed()
                        {
                            self.mark_settings_dirty();
                        }
                        if ui
                            .checkbox(
                                &mut self.show_ru_map_labels,
                                txt.t(
                                    "Русские подписи городов поверх карты (офлайн)",
                                    "Offline Russian city labels on map",
                                ),
                            )
                            .changed()
                        {
                            self.mark_settings_dirty();
                        }

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(txt.t("Размер карточек в сетке:", "Grid card size:"))
                                    .size(FONT_META)
                                    .color(pal.muted),
                            );
                            segmented_frame(pal).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    for (w, lbl) in [
                                        (156.0_f32, txt.t("Мелкий", "Small")),
                                        (196.0, txt.t("Средний", "Medium")),
                                        (248.0, txt.t("Крупный", "Large")),
                                    ] {
                                        let active = (self.grid_card_width - w).abs() < 12.0;
                                        if segmented_button(ui, active, lbl, pal).clicked() {
                                            self.grid_card_width = w;
                                            self.mark_settings_dirty();
                                        }
                                    }
                                });
                            });
                        });

                        ui.horizontal(|ui| {
                            if ui
                                .button(
                                    RichText::new(txt.t("Сбросить пропорции", "Reset proportions"))
                                        .size(FONT_META),
                                )
                                .clicked()
                            {
                                self.right_workbench_ratio = 0.42;
                                self.map_split_ratio = 0.48;
                                self.filmstrip_height = 196.0;
                                self.mark_settings_dirty();
                            }
                            if ui
                                .button(
                                    RichText::new(txt.t("Своя тема (JSON)…", "Custom Theme (JSON)…"))
                                        .size(FONT_META),
                                )
                                .clicked()
                            {
                                self.show_theme_modal = true;
                            }
                        });
                    }
                    SettingsTab::HoverCard => {
                        if ui
                            .checkbox(
                                &mut self.settings.hover_tooltip_enabled,
                                txt.t(
                                    "Показывать карточку EXIF при остановке курсора",
                                    "Show EXIF card on stationary hover",
                                ),
                            )
                            .changed()
                        {
                            self.mark_settings_dirty();
                        }

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(txt.t("Задержка показа:", "Hover delay:"))
                                    .size(FONT_META)
                                    .color(pal.muted),
                            );
                            segmented_frame(pal).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    for ms in [250_u32, 450, 700, 1000] {
                                        let lbl = format!("{ms} {}", txt.t("мс", "ms"));
                                        if segmented_button(
                                            ui,
                                            self.settings.hover_tooltip_delay_ms == ms,
                                            &lbl,
                                            pal,
                                        )
                                        .clicked()
                                        {
                                            self.settings.hover_tooltip_delay_ms = ms;
                                            self.mark_settings_dirty();
                                        }
                                    }
                                });
                            });
                        });

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(txt.t("Режим полей:", "Field density:"))
                                    .size(FONT_META)
                                    .color(pal.muted),
                            );
                            segmented_frame(pal).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    if segmented_button(
                                        ui,
                                        !self.settings.hover_tooltip_compact,
                                        txt.t("Полный (12 + GPS)", "Full (12 + GPS)"),
                                        pal,
                                    )
                                    .clicked()
                                    {
                                        self.settings.hover_tooltip_compact = false;
                                        self.mark_settings_dirty();
                                    }
                                    if segmented_button(
                                        ui,
                                        self.settings.hover_tooltip_compact,
                                        txt.t("Краткий", "Compact"),
                                        pal,
                                    )
                                    .clicked()
                                    {
                                        self.settings.hover_tooltip_compact = true;
                                        self.mark_settings_dirty();
                                    }
                                });
                            });
                        });
                    }
                    SettingsTab::CacheAndWrite => {
                        let mode_lbl = match self.effective_paths.mode {
                            StorageMode::Portable => txt.t("Портативный (рядом с exe)", "Portable (beside exe)"),
                            StorageMode::Installed => txt.t("Установленный (LocalAppData)", "Installed (LocalAppData)"),
                            StorageMode::MemoryOnly => txt.t("Только в памяти (без записи кэша)", "Memory-only (no disk cache)"),
                        };
                        ui.label(
                            RichText::new(format!(
                                "{}: {mode_lbl}",
                                txt.t("Режим хранения", "Storage mode")
                            ))
                            .size(FONT_META)
                            .color(pal.fg),
                        );

                        if ui
                            .checkbox(
                                &mut self.settings.disk_cache_enabled,
                                txt.t(
                                    "Хранить кэш миниатюр, каталога и тайлов на диске (перезапуск)",
                                    "Persist thumbnail, catalog & tile caches on disk (restart)",
                                ),
                            )
                            .changed()
                        {
                            self.mark_settings_dirty();
                        }

                        egui::Frame::NONE
                            .fill(pal.card)
                            .stroke(Stroke::new(1.0, pal.border))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                let b = &self.cache_breakdown;
                                let kv = |ui: &mut Ui, k: &str, v: String| {
                                    ui.horizontal(|ui| {
                                        ui.add_sized(
                                            [200.0, 16.0],
                                            egui::Label::new(
                                                RichText::new(k).size(FONT_META).color(pal.muted),
                                            ),
                                        );
                                        ui.label(
                                            RichText::new(v)
                                                .font(FontId::monospace(FONT_META))
                                                .color(pal.fg),
                                        );
                                    });
                                };
                                kv(
                                    ui,
                                    txt.t("Миниатюры (thumbs.redb)", "Thumbnails (thumbs.redb)"),
                                    format_file_size(b.thumbs_bytes, self.locale),
                                );
                                kv(
                                    ui,
                                    txt.t("Каталог (catalog.db)", "Catalog (catalog.db)"),
                                    format_file_size(b.catalog_bytes, self.locale),
                                );
                                kv(
                                    ui,
                                    txt.t("Тайлы карты", "Map tiles"),
                                    format_file_size(b.map_tiles_bytes, self.locale),
                                );
                                kv(
                                    ui,
                                    txt.t("Геокодер (geonames.grsgeo)", "Geocoder cache"),
                                    format_file_size(b.geonames_bytes, self.locale),
                                );
                                kv(
                                    ui,
                                    txt.t("Журнал и потоки", "Logs & threads"),
                                    format!(
                                        "{} · {} GPU · {} thr",
                                        format_file_size(b.logs_bytes, self.locale),
                                        self.thumbs.cached_count(),
                                        rayon::current_num_threads()
                                    ),
                                );
                            });

                        ui.horizontal(|ui| {
                            if ui
                                .button(
                                    RichText::new(txt.t("Очистить кэш", "Clear Cache"))
                                        .size(FONT_META)
                                        .color(pal.danger),
                                )
                                .clicked()
                            {
                                self.wipe_all_caches(ctx);
                            }
                            if let Some(dir) = self.effective_paths.data_dir() {
                                let d = dir.to_path_buf();
                                if ui
                                    .button(
                                        RichText::new(txt.t("Открыть папку данных", "Open data folder"))
                                            .size(FONT_META),
                                    )
                                    .clicked()
                                {
                                    let _ = open::that(d);
                                }
                            }
                            if ui
                                .button(RichText::new(txt.log_viewer()).size(FONT_META))
                                .clicked()
                            {
                                self.show_log_modal = true;
                            }
                        });

                        ui.separator();
                        let mut keep_both = self.policy.preserve_mtime && self.policy.preserve_ctime;
                        if ui.checkbox(&mut keep_both, txt.keep_dates()).changed() {
                            self.policy.preserve_mtime = keep_both;
                            self.policy.preserve_ctime = keep_both;
                            self.mark_settings_dirty();
                        }
                        if ui
                            .checkbox(
                                &mut self.policy.create_backup,
                                txt.t("Создавать резервную копию при записи", "Create backup on write"),
                            )
                            .changed()
                        {
                            self.mark_settings_dirty();
                        }
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("RAW:").size(FONT_META).color(pal.muted));
                            segmented_frame(pal).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    if segmented_button(
                                        ui,
                                        self.policy.raw_mode == RawWriteMode::XmpSidecar,
                                        txt.t("XMP (<1 мс)", "XMP (<1 ms)"),
                                        pal,
                                    )
                                    .clicked()
                                    {
                                        self.policy.raw_mode = RawWriteMode::XmpSidecar;
                                    }
                                    if segmented_button(
                                        ui,
                                        self.policy.raw_mode == RawWriteMode::ExifToolEmbedded,
                                        txt.t("Внутрь RAW", "Embed RAW"),
                                        pal,
                                    )
                                    .clicked()
                                    {
                                        self.policy.raw_mode = RawWriteMode::ExifToolEmbedded;
                                    }
                                });
                            });
                        });
                    }
                    SettingsTab::Components => {
                        let tools = [
                            (
                                ToolKind::ExifTool,
                                self.deps_status.exiftool.clone(),
                                txt.t(
                                    "Запись внутрь RAW/DNG и сложных MP4/MOV",
                                    "Embedded RAW/DNG & complex MP4/MOV writes",
                                ),
                            ),
                            (
                                ToolKind::Ffmpeg,
                                self.deps_status.ffmpeg.clone(),
                                txt.t(
                                    "Извлечение кадров-превью из видео",
                                    "Video frame thumbnail extraction",
                                ),
                            ),
                        ];
                        let mut install_req: Option<ToolKind> = None;
                        let mut recheck_req = false;
                        for (kind, status, desc) in tools {
                            let is_inst = status.installed;
                            let ver = status.version.clone().unwrap_or_else(|| "—".to_string());
                            let path_str = status
                                .path
                                .as_ref()
                                .map(|p| p.display().to_string())
                                .unwrap_or_else(|| txt.t("Не найден", "Not found").to_string());
                            egui::Frame::NONE
                                .fill(pal.card)
                                .stroke(Stroke::new(1.0, pal.border))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::symmetric(12, 8))
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    ui.horizontal(|ui| {
                                        let (dr, _) = ui.allocate_exact_size(
                                            Vec2::new(10.0, 14.0),
                                            Sense::hover(),
                                        );
                                        ui.painter().circle_filled(
                                            dr.center(),
                                            3.5,
                                            if is_inst { pal.tagged } else { pal.dirty },
                                        );
                                        ui.label(
                                            RichText::new(kind.display_name())
                                                .size(FONT_BODY)
                                                .strong()
                                                .color(pal.fg),
                                        );
                                        ui.label(
                                            RichText::new(ver)
                                                .font(FontId::monospace(FONT_META))
                                                .color(pal.muted),
                                        );
                                    });
                                    ui.label(
                                        RichText::new(desc).size(FONT_META).color(pal.muted),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(path_str)
                                                .font(FontId::monospace(FONT_META))
                                                .color(pal.muted),
                                        )
                                        .truncate(),
                                    );
                                    ui.horizontal(|ui| {
                                        if self
                                            .installing_tool
                                            .as_ref()
                                            .is_some_and(|(k, _, _)| *k == kind)
                                        {
                                            let (_, cancel, prog) =
                                                self.installing_tool.as_ref().unwrap();
                                            let frac = prog
                                                .total_bytes
                                                .filter(|&t| t > 0)
                                                .map(|t| {
                                                    (prog.downloaded_bytes as f32 / t as f32)
                                                        .clamp(0.0, 1.0)
                                                })
                                                .unwrap_or(0.0);
                                            ui.add(
                                                egui::ProgressBar::new(frac)
                                                    .desired_width(180.0)
                                                    .desired_height(10.0),
                                            );
                                            if ui.button(txt.t("Отмена", "Cancel")).clicked() {
                                                cancel.store(true, Ordering::Relaxed);
                                            }
                                        } else {
                                            if ui
                                                .add_enabled(
                                                    self.installing_tool.is_none(),
                                                    egui::Button::new(
                                                        RichText::new(if is_inst {
                                                            txt.t("Обновить", "Reinstall")
                                                        } else {
                                                            txt.t("Установить", "Install")
                                                        })
                                                        .size(FONT_META),
                                                    ),
                                                )
                                                .clicked()
                                            {
                                                install_req = Some(kind);
                                            }
                                            if ui
                                                .button(
                                                    RichText::new(txt.t("Указать путь…", "Browse…"))
                                                        .size(FONT_META),
                                                )
                                                .clicked()
                                            {
                                                if let Some(file) = rfd::FileDialog::new()
                                                    .add_filter("Executable", &["exe"])
                                                    .pick_file()
                                                {
                                                    match kind {
                                                        ToolKind::ExifTool => {
                                                            self.settings.custom_exiftool_path =
                                                                Some(file);
                                                        }
                                                        ToolKind::Ffmpeg => {
                                                            self.settings.custom_ffmpeg_path =
                                                                Some(file);
                                                        }
                                                    }
                                                    self.mark_settings_dirty();
                                                    recheck_req = true;
                                                }
                                            }
                                        }
                                    });
                                });
                        }
                        if let Some(tool) = install_req {
                            self.start_tool_install(ctx, tool);
                        }
                        if recheck_req {
                            self.recheck_deps_async(ctx);
                        }
                        if ui
                            .button(RichText::new(txt.t("Проверить снова", "Re-check")).size(FONT_META))
                            .clicked()
                        {
                            self.recheck_deps_async(ctx);
                        }
                    }
                }
            });
        if !open_win {
            self.show_settings_modal = false;
        }
    }

    fn render_log_modal(&mut self, ctx: &egui::Context, pal: &Palette, txt: &Texts) {
        let mut open_win = true;
        egui::Window::new(txt.log_viewer())
            .open(&mut open_win)
            .collapsible(false)
            .default_size([720.0, 440.0])
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.horizontal(|ui| {
                    segmented_frame(pal).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for (f, lbl) in [
                                (LogFilter::All, txt.t("Все", "All")),
                                (LogFilter::Errors, txt.t("Ошибки", "Errors")),
                                (LogFilter::Warnings, txt.t("Предупреждения", "Warnings")),
                            ] {
                                if segmented_button(ui, self.log_filter == f, lbl, pal).clicked() {
                                    self.log_filter = f;
                                }
                            }
                        });
                    });
                    ui.add(
                        egui::TextEdit::singleline(&mut self.log_search)
                            .desired_width(180.0)
                            .hint_text(txt.t("Фильтр…", "Filter…")),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(RichText::new(txt.t("Очистить", "Clear")).size(FONT_META))
                            .clicked()
                        {
                            self.logger.clear();
                        }
                        if ui
                            .button(RichText::new(txt.t("Копировать", "Copy")).size(FONT_META))
                            .clicked()
                        {
                            ctx.copy_text(self.logger.export_text());
                        }
                        if let Some(lp) = self.logger.log_path().map(Path::to_path_buf) {
                            if ui
                                .button(RichText::new(txt.t("Файл лога", "Open file")).size(FONT_META))
                                .clicked()
                            {
                                let _ = open::that(lp);
                            }
                        }
                    });
                });

                let needle = self.log_search.trim().to_lowercase();
                let entries = self.logger.snapshot();
                egui::Frame::NONE
                    .fill(pal.bg)
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("grs_log_viewer_scroll")
                            .auto_shrink([false, false])
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                for e in entries.iter().filter(|e| {
                                    let lvl_ok = match self.log_filter {
                                        LogFilter::All => true,
                                        LogFilter::Errors => e.level.eq_ignore_ascii_case("ERROR"),
                                        LogFilter::Warnings => {
                                            e.level.eq_ignore_ascii_case("WARN")
                                                || e.level.eq_ignore_ascii_case("ERROR")
                                        }
                                    };
                                    lvl_ok
                                        && (needle.is_empty()
                                            || e.message.to_lowercase().contains(&needle)
                                            || e.target.to_lowercase().contains(&needle))
                                }) {
                                    let col = if e.level.eq_ignore_ascii_case("ERROR") {
                                        pal.danger
                                    } else if e.level.eq_ignore_ascii_case("WARN") {
                                        pal.dirty
                                    } else {
                                        pal.muted
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(e.format_line())
                                                .font(FontId::monospace(FONT_META))
                                                .color(col),
                                        )
                                        .wrap(),
                                    );
                                }
                            });
                    });
            });
        if !open_win {
            self.show_log_modal = false;
        }
    }
}

/// Interactive non-snapping splitter handle returning drag delta along the split axis.
fn draw_splitter(
    ui: &mut Ui,
    id_salt: &str,
    hit_rect: Rect,
    horizontal: bool,
    pal: &Palette,
) -> Option<f32> {
    let resp = ui.interact(hit_rect, Id::unique(id_salt), Sense::drag());
    let active = resp.hovered() || resp.dragged();
    let painter = ui.painter();
    if active {
        ui.ctx().set_cursor_icon(if horizontal {
            CursorIcon::ResizeVertical
        } else {
            CursorIcon::ResizeHorizontal
        });
        let c = hit_rect.center();
        if horizontal {
            painter.hline(hit_rect.x_range(), c.y, Stroke::new(2.0, pal.primary));
            painter.hline(
                (c.x - 14.0)..=(c.x + 14.0),
                c.y,
                Stroke::new(3.0, pal.fg),
            );
        } else {
            painter.vline(c.x, hit_rect.y_range(), Stroke::new(2.0, pal.primary));
            painter.vline(
                c.x,
                (c.y - 14.0)..=(c.y + 14.0),
                Stroke::new(3.0, pal.fg),
            );
        }
    } else if horizontal {
        painter.hline(
            hit_rect.x_range(),
            hit_rect.center().y,
            Stroke::new(1.0, pal.border),
        );
    }
    if resp.dragged() {
        Some(if horizontal {
            resp.drag_delta().y
        } else {
            resp.drag_delta().x
        })
    } else {
        None
    }
}

fn draw_menu_row(ui: &mut Ui, label: &str, checked: bool, pal: &Palette) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().max(180.0), 28.0),
        Sense::click(),
    );
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(5), pal.card_hover);
    }
    ui.painter().text(
        Pos2::new(rect.min.x + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(FONT_BODY),
        pal.fg,
    );
    if checked {
        draw_check_glyph(
            ui.painter(),
            Pos2::new(rect.max.x - 13.0, rect.center().y),
            pal.fg,
        );
    }
    resp
}

fn record_to_patch(r: &PhotoRecord) -> MetadataPatch {
    let mut p = MetadataPatch::default();
    match &r.geo {
        Some(g) => {
            p.lat = FieldPatch::Set(g.lat);
            p.lon = FieldPatch::Set(g.lon);
            p.altitude_m = g.altitude_m.map_or(FieldPatch::Clear, FieldPatch::Set);
            p.heading_deg = g.heading_deg.map_or(FieldPatch::Clear, FieldPatch::Set);
            p.heading_ref = g.heading_ref.map_or(FieldPatch::Clear, FieldPatch::Set);
            p.dest_lat = g.dest_lat.map_or(FieldPatch::Clear, FieldPatch::Set);
            p.dest_lon = g.dest_lon.map_or(FieldPatch::Clear, FieldPatch::Set);
        }
        None => {
            p.lat = FieldPatch::Clear;
            p.lon = FieldPatch::Clear;
            p.altitude_m = FieldPatch::Clear;
            p.heading_deg = FieldPatch::Clear;
            p.heading_ref = FieldPatch::Clear;
            p.dest_lat = FieldPatch::Clear;
            p.dest_lon = FieldPatch::Clear;
        }
    }
    p.sublocation = r
        .location
        .sublocation
        .clone()
        .map_or(FieldPatch::Clear, FieldPatch::Set);
    p.city = r
        .location
        .city
        .clone()
        .map_or(FieldPatch::Clear, FieldPatch::Set);
    p.state = r
        .location
        .state
        .clone()
        .map_or(FieldPatch::Clear, FieldPatch::Set);
    p.country = r
        .location
        .country
        .clone()
        .map_or(FieldPatch::Clear, FieldPatch::Set);
    p.country_code = r
        .location
        .country_code
        .clone()
        .map_or(FieldPatch::Clear, FieldPatch::Set);
    p.caption = r
        .editorial
        .caption
        .clone()
        .map_or(FieldPatch::Clear, FieldPatch::Set);
    p.title = r
        .editorial
        .title
        .clone()
        .map_or(FieldPatch::Clear, FieldPatch::Set);
    p.rating = r
        .editorial
        .rating
        .map_or(FieldPatch::Clear, FieldPatch::Set);
    p.keywords_replace = Some(r.editorial.keywords.clone());
    p.foreign_keys_replace = Some(r.editorial.foreign_keys.clone());
    p
}

fn merge_patch(dst: &mut MetadataPatch, src: &MetadataPatch) {
    macro_rules! merge_fp {
        ($field:ident) => {
            if !matches!(src.$field, FieldPatch::Unchanged) {
                dst.$field = src.$field.clone();
            }
        };
    }
    merge_fp!(lat);
    merge_fp!(lon);
    merge_fp!(altitude_m);
    merge_fp!(heading_deg);
    merge_fp!(heading_ref);
    merge_fp!(dest_lat);
    merge_fp!(dest_lon);
    merge_fp!(sublocation);
    merge_fp!(city);
    merge_fp!(state);
    merge_fp!(country);
    merge_fp!(country_code);
    merge_fp!(caption);
    merge_fp!(title);
    merge_fp!(rating);
    merge_fp!(tz_offset);
    if src.keywords_replace.is_some() {
        dst.keywords_replace = src.keywords_replace.clone();
    }
    if src.foreign_keys_replace.is_some() {
        dst.foreign_keys_replace = src.foreign_keys_replace.clone();
    }
    if src.date_shift_secs.is_some() {
        dst.date_shift_secs = src.date_shift_secs;
    }
}

/// Panic-proof split ratio bounds for any window size including minimized `0×0`.
fn safe_split_bounds(
    raw_total: f32,
    min_primary: f32,
    min_secondary: f32,
    current_ratio: f32,
) -> (f32, f32, f32, f32) {
    let total = raw_total.max(min_primary + min_secondary).max(1.0);
    let min_ratio = (min_primary / total).clamp(0.15, 0.85);
    let max_ratio = ((total - min_secondary) / total).clamp(min_ratio, 0.85);
    let clamped = if current_ratio.is_finite() {
        current_ratio.clamp(min_ratio, max_ratio)
    } else {
        (min_ratio + max_ratio) * 0.5
    };
    (total, min_ratio, max_ratio, clamped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_split_bounds_never_panics_on_zero_or_tiny_sizes() {
        for raw in [0.0_f32, -50.0, 100.0, 500.0, 700.0, 720.0, 1440.0, 3840.0] {
            let (total, lo, hi, val) = safe_split_bounds(raw, 380.0, 340.0, 0.42);
            assert!(total >= 720.0);
            assert!(lo <= hi);
            assert!((lo..=hi).contains(&val));

            let (th, tlo, thi, tval) = safe_split_bounds(raw, 180.0, 200.0, 0.48);
            assert!(th >= 380.0);
            assert!(tlo <= thi);
            assert!((tlo..=thi).contains(&tval));
        }
        let (_, lo, hi, val) = safe_split_bounds(0.0, 380.0, 340.0, f32::NAN);
        assert!((lo..=hi).contains(&val));
    }

    #[test]
    fn launch_config_prefers_existing_env_paths_and_reads_language_and_theme() {
        let arg = std::env::current_dir().unwrap();
        let config = LaunchConfig::parse(Some(arg.clone().into()), |key| match key {
            "GRS_OPEN_FOLDER" => Some(" src ".into()),
            "GRS_OPEN_TRACK" => Some("missing-track.gpx".into()),
            "GRS_LOCALE" => Some("en".into()),
            "GRS_THEME" => Some("daylight".into()),
            _ => None,
        });
        assert_eq!(config.initial_folder, Some(PathBuf::from("src")));
        assert!(config.initial_track.is_none());
        assert_eq!(config.initial_locale, Some(Locale::En));
        assert_eq!(config.initial_theme, Some(ThemeKind::Daylight));
        let fallback = LaunchConfig::parse(Some(arg.clone().into()), |_| None);
        assert_eq!(fallback.initial_folder, Some(arg));
    }
}
