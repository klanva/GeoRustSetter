use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use egui::{CornerRadius, CursorIcon, FontId, Key, Margin, RichText, Sense, Stroke, Ui, Vec2};
use grs_core::{
    apply_metadata_batch, apply_patch_to_record, read_all_tags, read_photo_metadata,
    sync_buddy_files, BuddySyncOptions, ExifToolPool, FieldPatch, MetadataPatch, MetadataWriteJob,
    PhotoFormat, PhotoRecord, RawTagEntry, WritePolicy,
};
use grs_geo::{
    export_photos_csv, export_photos_gpx, export_photos_kml, load_track, simplify_track,
    sync_photos_to_tracks, OfflineGeocoder, Track, TrackSyncOptions,
};
use grs_index::{CatalogDb, FavoriteLocation, FileStat, NewFavoriteLocation, UndoEntry};
use grs_thumb::{ThumbEngine, ThumbVariant};
use walkdir::WalkDir;

use crate::grid::{
    show_filmstrip, show_photo_browser, FormatQuickFilter, GpsQuickFilter, GridAction, GridState,
    PhotoContextAction, SortBy, ViewMode,
};
use crate::i18n::{Locale, Texts};
use crate::inspector::{show_inspector, InspectorDraft};
use crate::map_view::{show_map_pane, MapAction, MapState};
use crate::theme::{
    draw_check_glyph, draw_close_glyph, draw_plus_glyph, draw_redo_glyph, draw_sidebar_glyph,
    draw_undo_glyph, dropdown_button, icon_toolbar_button, paint_brand_mark, section_heading,
    segmented_button, segmented_frame, small_icon_button, CustomThemeSeeds, Palette, ThemeKind,
};
use crate::thumbs::ThumbTextureManager;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum WorkspaceLayout {
    #[default]
    MapFilmstrip,
    GridSplit,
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

enum BgEvent {
    FolderLoaded {
        folder: Option<PathBuf>,
        photos: Vec<PhotoRecord>,
        scan_ms: u64,
        warm_hits: usize,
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
    nearby: bool,
    center: Option<PathBuf>,
    sort: SortBy,
    descending: bool,
    dirty_count: usize,
}

pub struct GeoRustSetterApp {
    locale: Locale,
    theme_kind: ThemeKind,
    custom_theme: CustomThemeSeeds,
    theme_applied: bool,

    // Workspace layout state (Lightroom Map + Filmstrip default!)
    layout: WorkspaceLayout,
    show_sidebar: bool,
    last_grid_cols: usize,
    grid_state: GridState,

    current_folder: Option<PathBuf>,
    visible: Arc<Vec<PhotoRecord>>,
    tagged_count: usize,
    view_key: Option<ViewKey>,
    recursive: bool,
    photos: Vec<PhotoRecord>,
    dirty_patches: HashMap<PathBuf, MetadataPatch>,
    selected_paths: HashSet<PathBuf>,
    active_path: Option<PathBuf>,
    hovered_path: Option<PathBuf>,
    copied_patch: Option<MetadataPatch>,

    // Filters & View
    gps_filter: GpsQuickFilter,
    format_filter: FormatQuickFilter,
    search_text: String,
    min_rating: i8,
    nearby_50km: bool,
    view_mode: ViewMode,
    sort_by: SortBy,
    sort_desc: bool,

    // Engines & Persisted Favorites
    catalog: Arc<CatalogDb>,
    favorites: Vec<FavoriteLocation>,
    new_favorite_name: String,
    thumbs: ThumbTextureManager,
    geocoder: Option<Arc<OfflineGeocoder>>,
    exiftool: Option<Arc<ExifToolPool>>,
    policy: WritePolicy,

    // Map & Tracks
    map_state: MapState,
    tracks_full: Vec<Track>,
    tracks_display: Vec<Track>,

    // Inspector & All Tags
    inspector_draft: InspectorDraft,
    active_all_tags_path: Option<PathBuf>,
    active_all_tags: Vec<RawTagEntry>,

    // Dialogs
    show_theme_modal: bool,
    show_gpx_modal: bool,
    show_preview_modal: bool,
    gpx_opts: TrackSyncOptions,
    theme_json_buf: String,

    // Background channel & telemetry
    bg_tx: Sender<BgEvent>,
    bg_rx: Receiver<BgEvent>,
    is_busy: bool,
    last_scan_ms: u64,
    last_warm_hits: usize,
    last_save_ms: u64,
    last_save_files: usize,
    toast_msg: Option<(String, bool, Instant)>,
    pending_launch: Option<LaunchConfig>,
}

impl GeoRustSetterApp {
    pub fn new(cc: &eframe::CreationContext<'_>, launch: LaunchConfig) -> Self {
        let data_dir = dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("GeoRustSetter");
        let _ = std::fs::create_dir_all(&data_dir);

        let catalog = Arc::new(
            CatalogDb::open(&data_dir.join("catalog.db"))
                .unwrap_or_else(|_| CatalogDb::open_in_memory().expect("in-memory catalog")),
        );
        let favorites = catalog.list_favorites().unwrap_or_default();
        let thumb_engine = Arc::new(
            ThumbEngine::open(&data_dir.join("thumbs.redb"))
                .unwrap_or_else(|_| ThumbEngine::in_memory().expect("in-memory thumbs")),
        );

        let locale = launch.initial_locale.unwrap_or(Locale::Ru);
        let theme_kind = launch.initial_theme.unwrap_or(ThemeKind::Darkroom);
        let custom_theme = CustomThemeSeeds::default();
        let pal = Palette::for_kind(theme_kind, &custom_theme);
        pal.apply_to_ctx(&cc.egui_ctx);

        let map_state = MapState::new(&cc.egui_ctx, data_dir.join("map_tiles"));
        let (bg_tx, bg_rx) = mpsc::channel();

        // Background load of offline GeoNames KD-tree (70,308 cities, <20 ms from cache)
        {
            let tx = bg_tx.clone();
            let ctx = cc.egui_ctx.clone();
            let cache_bin = data_dir.join("geonames.grsgeo");
            rayon::spawn(move || {
                let geocoder = find_geonames_dir()
                    .and_then(|dir| OfflineGeocoder::load_or_build_cache(&dir, &cache_bin).ok())
                    .unwrap_or_else(OfflineGeocoder::builtin_fallback);
                let _ = tx.send(BgEvent::GeocoderReady(Arc::new(geocoder)));
                ctx.request_repaint();
            });
        }

        let theme_json_buf = serde_json::to_string_pretty(&custom_theme).unwrap_or_default();

        Self {
            locale,
            theme_kind,
            custom_theme,
            theme_applied: true,
            layout: WorkspaceLayout::MapFilmstrip,
            show_sidebar: true,
            last_grid_cols: 1,
            grid_state: GridState::default(),
            current_folder: None,
            visible: Arc::new(Vec::new()),
            tagged_count: 0,
            view_key: None,
            recursive: true,
            photos: Vec::new(),
            dirty_patches: HashMap::new(),
            selected_paths: HashSet::new(),
            active_path: None,
            hovered_path: None,
            copied_patch: None,
            gps_filter: GpsQuickFilter::All,
            format_filter: FormatQuickFilter::All,
            search_text: String::new(),
            min_rating: 0,
            nearby_50km: false,
            view_mode: ViewMode::Grid,
            sort_by: SortBy::TakenAt,
            sort_desc: false,
            catalog,
            favorites,
            new_favorite_name: String::new(),
            thumbs: ThumbTextureManager::new(thumb_engine),
            geocoder: None,
            exiftool: None,
            policy: WritePolicy::default(),
            map_state,
            tracks_full: Vec::new(),
            tracks_display: Vec::new(),
            inspector_draft: InspectorDraft::default(),
            active_all_tags_path: None,
            active_all_tags: Vec::new(),
            show_theme_modal: false,
            show_gpx_modal: false,
            show_preview_modal: false,
            gpx_opts: TrackSyncOptions::default(),
            theme_json_buf,
            bg_tx,
            bg_rx,
            is_busy: false,
            last_scan_ms: 0,
            last_warm_hits: 0,
            last_save_ms: 0,
            last_save_files: 0,
            toast_msg: None,
            pending_launch: Some(launch),
        }
    }

    fn push_toast(&mut self, text: impl Into<String>, is_error: bool) {
        self.toast_msg = Some((text.into(), is_error, Instant::now()));
    }

    fn pick_and_open_folder(&mut self, ctx: &egui::Context) {
        if !self.dirty_patches.is_empty() || self.is_busy {
            return;
        }
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            self.open_folder_async(ctx, dir);
        }
    }

    fn pick_and_open_files(&mut self, ctx: &egui::Context) {
        if !self.dirty_patches.is_empty() || self.is_busy {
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

    fn open_folder_async(&mut self, ctx: &egui::Context, folder: PathBuf) {
        if !self.dirty_patches.is_empty() || self.is_busy {
            return;
        }
        self.is_busy = true;
        self.current_folder = Some(folder.clone());
        self.hovered_path = None;
        self.selected_paths.clear();
        self.active_path = None;
        self.active_all_tags.clear();
        self.active_all_tags_path = None;

        let recursive = self.recursive;
        let catalog = Arc::clone(&self.catalog);
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();

        rayon::spawn(move || {
            let t0 = Instant::now();
            let mut disk_files = Vec::new();
            let walker = if recursive {
                WalkDir::new(&folder)
            } else {
                WalkDir::new(&folder).max_depth(1)
            };
            for entry in walker.into_iter().filter_map(|e| e.ok()) {
                if !entry.file_type().is_file() {
                    continue;
                }
                let p = entry.path();
                if PhotoFormat::from_path(p).is_none() {
                    continue;
                }
                if let Ok(md) = entry.metadata() {
                    let mtime_ns = md
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos() as i64)
                        .unwrap_or(0);
                    disk_files.push(FileStat::new(p.to_path_buf(), md.len(), mtime_ns));
                }
            }

            let mut warm_hits = 0usize;
            let photos = match catalog.plan_folder_delta(&folder, recursive, &disk_files) {
                Ok(delta) => {
                    warm_hits = delta.unchanged_paths.len();
                    if !delta.removed_paths.is_empty() {
                        let _ = catalog.remove_paths(&delta.removed_paths);
                    }
                    if !delta.to_parse.is_empty() {
                        use rayon::prelude::*;
                        let parsed: Vec<PhotoRecord> = delta
                            .to_parse
                            .par_iter()
                            .filter_map(|p| read_photo_metadata(p).ok())
                            .collect();
                        let _ = catalog.upsert_photos(&parsed);
                    }
                    catalog
                        .get_folder_photos(&folder, recursive)
                        .unwrap_or_default()
                }
                Err(_) => {
                    use rayon::prelude::*;
                    disk_files
                        .par_iter()
                        .filter_map(|f| read_photo_metadata(&f.path).ok())
                        .collect()
                }
            };

            let scan_ms = t0.elapsed().as_millis() as u64;
            let _ = tx.send(BgEvent::FolderLoaded {
                folder: Some(folder),
                photos,
                scan_ms,
                warm_hits,
            });
            ctx.request_repaint();
        });
    }

    fn open_files_async(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        if paths.is_empty() || !self.dirty_patches.is_empty() || self.is_busy {
            return;
        }
        self.is_busy = true;
        self.current_folder = paths[0].parent().map(Path::to_path_buf);
        self.active_all_tags.clear();
        self.active_all_tags_path = None;
        self.hovered_path = None;
        self.selected_paths.clear();
        self.active_path = None;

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
            let _ = catalog.upsert_photos(&photos);
            let _ = tx.send(BgEvent::FolderLoaded {
                folder: None,
                photos,
                scan_ms: t0.elapsed().as_millis() as u64,
                warm_hits: 0,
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
        self.active_all_tags.clear();
        let Some(path) = self.active_path.clone() else {
            return;
        };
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
        if let Some(base) = self.photos.iter().find(|p| p.path == path) {
            let eff = self.effective_photo(base);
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

    fn poll_bg(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.bg_rx.try_recv() {
            match ev {
                BgEvent::FolderLoaded {
                    folder,
                    photos,
                    scan_ms,
                    warm_hits,
                } => {
                    self.is_busy = false;
                    if let Some(f) = folder {
                        self.current_folder = Some(f);
                    }
                    self.last_scan_ms = scan_ms;
                    self.last_warm_hits = warm_hits;
                    self.photos = photos;
                    self.thumbs.clear_gpu();
                    self.view_key = None;
                    self.map_state.fit_photos(&self.photos);
                    if let Some(first) = self
                        .photos
                        .iter()
                        .find(|p| {
                            p.format.is_jpeg()
                                && p.geo.as_ref().is_some_and(|g| g.heading_deg.is_some())
                        })
                        .or_else(|| self.photos.iter().find(|p| p.geo.is_some()))
                        .or_else(|| self.photos.first())
                        .cloned()
                    {
                        self.active_path = Some(first.path.clone());
                        self.selected_paths.insert(first.path.clone());
                        self.inspector_draft.load_from(&first);
                        if let Some(g) = &first.geo {
                            self.map_state.focus_lat_lon(g.lat, g.lon, Some(10.0));
                        }
                    }
                    self.request_all_tags_if_needed(ctx);
                }
                BgEvent::TagsLoaded { path, tags } => {
                    if self.active_path.as_ref() == Some(&path) {
                        self.active_all_tags = tags;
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
                } => {
                    self.is_busy = false;
                    self.view_key = None;
                    self.last_save_ms = wall_ms;
                    self.last_save_files = succeeded;
                    let by_path: HashMap<PathBuf, PhotoRecord> =
                        updated.into_iter().map(|r| (r.path.clone(), r)).collect();
                    for p in &mut self.photos {
                        if let Some(fresh) = by_path.get(&p.path) {
                            *p = fresh.clone();
                            self.dirty_patches.remove(&p.path);
                        }
                    }
                    self.active_all_tags_path = None;
                    self.request_all_tags_if_needed(ctx);
                    if let Some(ap) = &self.active_path {
                        if let Some(p) = self.photos.iter().find(|x| &x.path == ap) {
                            self.inspector_draft.load_from(p);
                        }
                    }
                    let mb = bytes_written as f64 / 1_048_576.0;
                    self.push_toast(
                        format!(
                            "{}: {succeeded} OK, {failed} err · {wall_ms} ms ({mb:.2} MB)",
                            Texts(self.locale).t("Сохранено", "Saved")
                        ),
                        failed > 0,
                    );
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
        self.view_key = None;
        let targets = self.target_paths();
        for path in targets {
            let entry = self.dirty_patches.entry(path).or_default();
            merge_patch(entry, &patch);
        }
        if let Some(ap) = self.active_path.clone() {
            if let Some(base) = self.photos.iter().find(|p| p.path == ap) {
                let eff = self.effective_photo(base);
                self.inspector_draft.load_from(&eff);
            }
        }
    }

    fn save_dirty_async(&mut self, ctx: &egui::Context) {
        if self.is_busy || self.dirty_patches.is_empty() {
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
        if self.is_busy || !self.dirty_patches.is_empty() {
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
        let open: HashSet<_> = self.photos.iter().map(|p| &p.path).collect();
        if batch
            .entries
            .iter()
            .any(|entry| !open.contains(&entry.path))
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
        self.is_busy = true;
        let before_map: HashMap<PathBuf, PhotoRecord> = self
            .photos
            .iter()
            .filter(|p| self.dirty_patches.contains_key(&p.path))
            .map(|p| (p.path.clone(), p.clone()))
            .collect();
        let policy = self.policy.clone();
        let catalog = Arc::clone(&self.catalog);
        let exiftool = if policy.raw_mode == grs_core::RawWriteMode::ExifToolEmbedded {
            if self.exiftool.is_none() {
                self.exiftool = ExifToolPool::auto(4).ok().map(Arc::new);
            }
            self.exiftool.clone()
        } else {
            None
        };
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
            });
            ctx.request_repaint();
        });
    }

    fn run_offline_geocode(&mut self) {
        self.view_key = None;
        let Some(geocoder) = self.geocoder.clone() else {
            self.push_toast(
                Texts(self.locale).t(
                    "База городов ещё загружается...",
                    "City database still loading...",
                ),
                false,
            );
            return;
        };
        let targets = self.target_paths();
        let mut matched = 0usize;
        for path in targets {
            let Some(base) = self.photos.iter().find(|p| p.path == path) else {
                continue;
            };
            let eff = self.effective_photo(base);
            let Some(g) = eff.geo else {
                continue;
            };
            if let Some(place) = geocoder.reverse_geocode(g.lat, g.lon) {
                let loc = place.to_location_info();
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
            if let Some(base) = self.photos.iter().find(|p| p.path == ap) {
                let eff = self.effective_photo(base);
                self.inspector_draft.load_from(&eff);
            }
        }
        self.push_toast(
            format!(
                "{}: {matched} (<1 мкс/кадр офлайн)",
                Texts(self.locale).t("Города заполнены", "Geocoded")
            ),
            false,
        );
    }

    fn save_favorite_at(&mut self, coords: Option<(f64, f64)>) {
        let name = self.new_favorite_name.trim().to_string();
        let active_eff = self
            .active_path
            .as_ref()
            .and_then(|ap| self.photos.iter().find(|p| &p.path == ap))
            .map(|p| self.effective_photo(p));

        let (lat, lon, alt, loc) = if let Some((la, lo)) = coords {
            let geo_loc = self
                .geocoder
                .as_ref()
                .and_then(|g| g.reverse_geocode(la, lo))
                .map(|p| p.to_location_info());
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

    fn handle_grid_action(
        &mut self,
        ctx: &egui::Context,
        visible_photos: &[PhotoRecord],
        grid_act: GridAction,
    ) {
        self.last_grid_cols = grid_act.grid_cols.max(1);
        if grid_act.open_folder {
            self.pick_and_open_folder(ctx);
        }
        if grid_act.select_files {
            self.pick_and_open_files(ctx);
        }
        if grid_act.hovered.is_some() {
            self.hovered_path = grid_act.hovered;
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
    }

    fn handle_map_action(&mut self, ctx: &egui::Context, map_act: MapAction) {
        self.hovered_path = map_act.hovered_photo;
        if let Some(clicked) = map_act.clicked_photo {
            if let Some(base) = self.photos.iter().find(|p| p.path == clicked).cloned() {
                let eff = self.effective_photo(&base);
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
    }

    fn filtered_effective_photos(&self) -> Vec<PhotoRecord> {
        let needle = self.search_text.trim().to_lowercase();
        let active_geo = if self.nearby_50km {
            self.active_path
                .as_ref()
                .and_then(|ap| self.photos.iter().find(|p| &p.path == ap))
                .and_then(|p| self.effective_photo(p).geo)
        } else {
            None
        };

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
                if let Some(ref ag) = active_geo {
                    p.geo.as_ref().is_some_and(|g| {
                        grs_geo::haversine_distance_m(ag.lat, ag.lon, g.lat, g.lon) <= 50_000.0
                    })
                } else {
                    true
                }
            })
            .collect();

        list.sort_by(|a, b| {
            let ord = match self.sort_by {
                SortBy::FileName => a.file_name.cmp(&b.file_name),
                SortBy::TakenAt => a.taken_at_unix_ms.cmp(&b.taken_at_unix_ms),
                SortBy::FileSize => a.file_size.cmp(&b.file_size),
                SortBy::City => a.location.city.cmp(&b.location.city),
                SortBy::Rating => a.editorial.rating.cmp(&b.editorial.rating),
            };
            if self.sort_desc {
                ord.reverse()
            } else {
                ord
            }
        });
        list
    }
}

impl eframe::App for GeoRustSetterApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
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
        let txt = Texts(self.locale);

        // OS window drag-and-drop
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() && !self.is_busy {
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

        if self.is_busy {
            ui.disable();
        }

        let key = ViewKey {
            search: self.search_text.clone(),
            gps: self.gps_filter,
            format: self.format_filter,
            min_rating: self.min_rating,
            nearby: self.nearby_50km,
            center: self.nearby_50km.then(|| self.active_path.clone()).flatten(),
            sort: self.sort_by,
            descending: self.sort_desc,
            dirty_count: self.dirty_patches.len(),
        };
        if self.view_key.as_ref() != Some(&key) {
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
        }
        let visible_photos = Arc::clone(&self.visible);
        let dirty_set: HashSet<PathBuf> = self.dirty_patches.keys().cloned().collect();

        // Pro Keyboard Shortcuts (Lightroom / Photo Mechanic standard!)
        if !ctx.egui_wants_keyboard_input() && !self.is_busy {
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
            // Instant 0..5 star rating keys (Lightroom standard!)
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
            if !visible_photos.is_empty() && !self.show_theme_modal && !self.show_gpx_modal {
                let cols = if self.layout == WorkspaceLayout::MapFilmstrip {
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
            if ctx.input(|i| i.key_pressed(Key::Space)) {
                if let Some(photo) = self
                    .photos
                    .iter()
                    .find(|p| Some(&p.path) == self.active_path.as_ref())
                {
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
            }
        }

        // 1. CALM TOP APP BAR (Lightroom / HoudahGeo / Unslop)
        egui::Panel::top("grs_top_toolbar")
            .frame(
                egui::Frame::NONE
                    .fill(pal.surface)
                    .inner_margin(Margin::symmetric(12, 8))
                    .stroke(Stroke::new(1.0, pal.border)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    // Brand Mark + Wordmark
                    let (logo_rect, _) =
                        ui.allocate_exact_size(Vec2::new(22.0, 22.0), Sense::hover());
                    paint_brand_mark(
                        ui.painter(),
                        logo_rect.center(),
                        8.5,
                        pal.fg,
                        pal.primary,
                    );
                    ui.label(
                        RichText::new("GeoRustSetter")
                            .size(14.0)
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
                    }

                    ui.separator();

                    // Unified "Открыть" dropdown menu (Folder, Files, Subfolders toggle!)
                    let can_open = self.dirty_patches.is_empty() && !self.is_busy;
                    let open_btn = dropdown_button(ui, can_open, txt.open_menu(), &pal);
                    egui::Popup::menu(&open_btn).show(|ui| {
                        ui.set_min_width(196.0);
                        ui.spacing_mut().item_spacing.y = 3.0;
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

                    // Workspace Mode Switcher (Lightroom Map + Filmstrip vs 3-Column Grid + Map)
                    segmented_frame(&pal).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            if segmented_button(
                                ui,
                                self.layout == WorkspaceLayout::MapFilmstrip,
                                txt.layout_map_strip(),
                                &pal,
                            )
                            .clicked()
                            {
                                self.layout = WorkspaceLayout::MapFilmstrip;
                            }
                            if segmented_button(
                                ui,
                                self.layout == WorkspaceLayout::GridSplit,
                                txt.layout_grid_split(),
                                &pal,
                            )
                            .clicked()
                            {
                                self.layout = WorkspaceLayout::GridSplit;
                            }
                        });
                    });

                    // Unified "Инструменты" dropdown (GPX Sync, Offline Geocode, Buddy Sync, Export)
                    let tools_btn = dropdown_button(ui, !self.is_busy, txt.tools_menu(), &pal);
                    egui::Popup::menu(&tools_btn).show(|ui| {
                        ui.set_min_width(220.0);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        if draw_menu_row(
                            ui,
                            txt.t("Синхронизация GPX…", "GPX Track Sync…"),
                            false,
                            &pal,
                        )
                        .clicked()
                        {
                            self.show_gpx_modal = true;
                        }
                        if draw_menu_row(
                            ui,
                            txt.t("Определить города офлайн", "Offline Reverse Geocode"),
                            false,
                            &pal,
                        )
                        .clicked()
                        {
                            self.run_offline_geocode();
                        }
                        if ui
                            .add_enabled_ui(can_open && self.current_folder.is_some(), |ui| {
                                draw_menu_row(
                                    ui,
                                    txt.t("Синхронизация пар RAW + JPG", "Sync RAW + JPG Pairs"),
                                    false,
                                    &pal,
                                )
                            })
                            .inner
                            .clicked()
                        {
                            if let Some(dir) = self.current_folder.clone() {
                                match sync_buddy_files(&dir, &dir, &BuddySyncOptions::default()) {
                                    Ok(rep) => {
                                        self.push_toast(
                                            format!(
                                                "{}: {} ({} ms)",
                                                txt.buddy_sync(),
                                                rep.files_updated,
                                                rep.elapsed_ms
                                            ),
                                            false,
                                        );
                                        self.open_folder_async(&ctx, dir);
                                    }
                                    Err(e) => self.push_toast(format!("{e}"), true),
                                }
                            }
                        }
                        ui.separator();
                        if draw_menu_row(
                            ui,
                            txt.t("Экспорт GPX / KML / CSV…", "Export GPX / KML / CSV…"),
                            false,
                            &pal,
                        )
                        .clicked()
                        {
                            self.export_visible(&visible_photos);
                        }
                    });

                    // Right-aligned Primary Save CTA + Theme dropdown + RU/EN toggle
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;

                        segmented_frame(&pal).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                if segmented_button(ui, self.locale == Locale::En, "EN", &pal)
                                    .clicked()
                                {
                                    self.locale = Locale::En;
                                }
                                if segmented_button(ui, self.locale == Locale::Ru, "RU", &pal)
                                    .clicked()
                                {
                                    self.locale = Locale::Ru;
                                }
                            });
                        });

                        let theme_btn = dropdown_button(ui, true, txt.theme(), &pal);
                        egui::Popup::menu(&theme_btn).show(|ui| {
                            ui.set_min_width(172.0);
                            ui.spacing_mut().item_spacing.y = 3.0;
                            for (kind, name, sw_bg, sw_accent) in [
                                (
                                    ThemeKind::Darkroom,
                                    "Darkroom",
                                    egui::Color32::from_rgb(0x14, 0x14, 0x15),
                                    egui::Color32::from_rgb(0x4F, 0x86, 0xC6),
                                ),
                                (
                                    ThemeKind::Daylight,
                                    "Daylight",
                                    egui::Color32::from_rgb(0xF6, 0xF6, 0xF7),
                                    egui::Color32::from_rgb(0x17, 0x17, 0x17),
                                ),
                                (
                                    ThemeKind::Oled,
                                    "OLED",
                                    egui::Color32::from_rgb(0x00, 0x00, 0x00),
                                    egui::Color32::from_rgb(0xF2, 0xF2, 0xF2),
                                ),
                            ] {
                                let active = self.theme_kind == kind;
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width().max(164.0), 28.0),
                                    Sense::click(),
                                );
                                let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                                let bg = if resp.hovered() {
                                    pal.card_hover
                                } else if active {
                                    pal.pill_active_bg
                                } else {
                                    egui::Color32::TRANSPARENT
                                };
                                ui.painter().rect_filled(rect, CornerRadius::same(5), bg);
                                let sw_c = egui::pos2(rect.min.x + 15.0, rect.center().y);
                                ui.painter().circle_filled(sw_c, 6.0, sw_bg);
                                ui.painter().circle_filled(sw_c, 2.5, sw_accent);
                                ui.painter().circle_stroke(
                                    sw_c,
                                    6.0,
                                    Stroke::new(1.0, pal.border),
                                );
                                ui.painter().text(
                                    egui::pos2(rect.min.x + 29.0, rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    name,
                                    FontId::proportional(12.0),
                                    pal.fg,
                                );
                                if active {
                                    draw_check_glyph(
                                        ui.painter(),
                                        egui::pos2(rect.max.x - 13.0, rect.center().y),
                                        pal.fg,
                                    );
                                }
                                if resp.clicked() {
                                    self.theme_kind = kind;
                                    self.theme_applied = false;
                                }
                            }
                            ui.separator();
                            if draw_menu_row(
                                ui,
                                txt.t("Своя тема (JSON)…", "Custom JSON…"),
                                self.theme_kind == ThemeKind::Custom,
                                &pal,
                            )
                            .clicked()
                            {
                                self.theme_kind = ThemeKind::Custom;
                                self.show_theme_modal = true;
                            }
                        });

                        let dirty_n = self.dirty_patches.len();
                        let save_lbl = if dirty_n > 0 {
                            format!("{} ({dirty_n})", txt.save())
                        } else {
                            txt.save().to_string()
                        };
                        let save_btn = egui::Button::new(
                            RichText::new(save_lbl)
                                .size(12.0)
                                .strong()
                                .color(if dirty_n > 0 { pal.cta_fg } else { pal.muted }),
                        )
                        .fill(if dirty_n > 0 { pal.cta_bg } else { pal.card })
                        .stroke(Stroke::new(
                            1.0,
                            if dirty_n > 0 { pal.cta_bg } else { pal.border },
                        ))
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(0.0, 26.0));
                        if ui
                            .add_enabled(dirty_n > 0 && !self.is_busy, save_btn)
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text("Ctrl+S")
                            .clicked()
                        {
                            self.save_dirty_async(&ctx);
                        }
                    });
                });
            });

        // 2. BOTTOM STATUS BAR
        egui::Panel::bottom("grs_status_bar")
            .frame(
                egui::Frame::NONE
                    .fill(pal.surface)
                    .inner_margin(Margin::symmetric(12, 5))
                    .stroke(Stroke::new(1.0, pal.border)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let threads = rayon::current_num_threads();
                    let stats = self.thumbs.engine().cache_stats();
                    ui.label(
                        RichText::new(format!(
                            "Rust Native · {threads} {} · {}: {} · {}: {} {} ({} {}) · {} redb: {}",
                            txt.t("потоков", "threads"),
                            txt.t("Кадров", "Photos"),
                            self.photos.len(),
                            txt.t("Скан", "Scan"),
                            self.last_scan_ms,
                            txt.t("мс", "ms"),
                            self.last_warm_hits,
                            txt.t("из кэша", "cached"),
                            txt.t("кэш", "cache"),
                            stats.ram_hits + stats.disk_hits,
                        ))
                        .font(FontId::monospace(10.5))
                        .color(pal.muted),
                    );
                    if self.last_save_files > 0 {
                        ui.separator();
                        ui.label(
                            RichText::new(format!(
                                "{}: {} / {} {}",
                                txt.t("Запись", "Last Save"),
                                self.last_save_files,
                                self.last_save_ms,
                                txt.t("мс", "ms")
                            ))
                            .font(FontId::monospace(10.5))
                            .color(pal.tagged),
                        );
                    }
                    if let Some((msg, is_err, when)) = &self.toast_msg {
                        if when.elapsed().as_secs() < 6 {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(msg)
                                            .size(11.0)
                                            .strong()
                                            .color(if *is_err {
                                                pal.danger
                                            } else {
                                                pal.tagged
                                            }),
                                    );
                                },
                            );
                        }
                    }
                });
            });

        // 3. FOCUSED COLLAPSIBLE LEFT SIDEBAR (Library, Filters, Favorites, Tracks)
        if self.show_sidebar {
            egui::Panel::left("grs_sidebar")
                .default_size(216.0)
                .size_range(185.0..=270.0)
                .frame(
                    egui::Frame::NONE
                        .fill(pal.surface)
                        .inner_margin(Margin::symmetric(12, 12))
                        .stroke(Stroke::new(1.0, pal.border)),
                )
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("grs_sidebar_scroll")
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 8.0;

                            // Search
                            section_heading(ui, txt.t("Поиск", "Search"), &pal);
                            ui.horizontal(|ui| {
                                let has_q = !self.search_text.is_empty();
                                let w = (ui.available_width() - if has_q { 28.0 } else { 0.0 })
                                    .max(100.0);
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.search_text)
                                        .desired_width(w)
                                        .hint_text(txt.t(
                                            "Файл, город, камера...",
                                            "File, city, camera...",
                                        )),
                                );
                                if has_q
                                    && ui
                                        .add(
                                            egui::Button::new("×")
                                                .min_size(Vec2::new(22.0, 22.0)),
                                        )
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .clicked()
                                {
                                    self.search_text.clear();
                                }
                            });

                            ui.add_space(4.0);

                            // Library Facets
                            section_heading(ui, txt.t("Библиотека", "Library"), &pal);
                            if let Some(dir) = &self.current_folder {
                                ui.label(
                                    RichText::new(
                                        dir.file_name()
                                            .unwrap_or(dir.as_os_str())
                                            .to_string_lossy(),
                                    )
                                    .font(FontId::monospace(11.0))
                                    .color(pal.fg),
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
                                    egui::Color32::TRANSPARENT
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
                                ui.painter().circle_filled(
                                    egui::pos2(rect.min.x + 11.0, cy),
                                    3.2,
                                    dot_col,
                                );
                                ui.painter().text(
                                    egui::pos2(rect.min.x + 22.0, cy),
                                    egui::Align2::LEFT_CENTER,
                                    label,
                                    FontId::proportional(12.0),
                                    if active { pal.fg } else { pal.muted },
                                );
                                ui.painter().text(
                                    egui::pos2(rect.max.x - 8.0, cy),
                                    egui::Align2::RIGHT_CENTER,
                                    count.to_string(),
                                    FontId::monospace(11.0),
                                    if active { pal.fg } else { pal.muted },
                                );
                                if resp.clicked() {
                                    self.gps_filter = facet;
                                }
                            }

                            ui.add_space(4.0);
                            ui.separator();

                            // Rating & Radius
                            section_heading(ui, txt.t("Рейтинг и радиус", "Rating & Radius"), &pal);
                            segmented_frame(&pal).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    for (r, lbl) in [
                                        (0_i8, txt.t("Все", "Any")),
                                        (3_i8, "3+"),
                                        (4_i8, "4+"),
                                        (5_i8, "5"),
                                    ] {
                                        if segmented_button(ui, self.min_rating == r, lbl, &pal)
                                            .clicked()
                                        {
                                            self.min_rating = r;
                                        }
                                    }
                                });
                            });
                            ui.checkbox(
                                &mut self.nearby_50km,
                                txt.t("Рядом (≤ 50 км)", "Nearby (≤ 50 km)"),
                            );

                            ui.add_space(4.0);
                            ui.separator();

                            // Saved Favorites (persisted in SQLite)
                            section_heading(ui, txt.t("Избранные места", "Favorites"), &pal);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                let w = (ui.available_width() - 31.0).max(90.0);
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.new_favorite_name)
                                        .desired_width(w)
                                        .hint_text(txt.t("Название места...", "Place name...")),
                                );
                                let enter =
                                    resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                                if small_icon_button(
                                    ui,
                                    Vec2::new(24.0, 24.0),
                                    txt.t(
                                        "Сохранить текущую точку в избранное",
                                        "Save current spot as favorite",
                                    ),
                                    &pal,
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
                                        .size(11.0)
                                        .color(pal.muted),
                                    )
                                    .wrap(),
                                );
                            } else {
                                let mut apply_fav: Option<FavoriteLocation> = None;
                                let mut delete_fav_id: Option<i64> = None;
                                for fav in &self.favorites {
                                    ui.horizontal(|ui| {
                                        let btn_w = (ui.available_width() - 26.0).max(90.0);
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(&fav.name).size(11.5),
                                                )
                                                .min_size(Vec2::new(btn_w, 24.0)),
                                            )
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .on_hover_text(format!(
                                                "{:.4}, {:.4}",
                                                fav.lat, fav.lon
                                            ))
                                            .clicked()
                                        {
                                            apply_fav = Some(fav.clone());
                                        }
                                        if small_icon_button(
                                            ui,
                                            Vec2::new(20.0, 20.0),
                                            txt.t("Удалить", "Delete"),
                                            &pal,
                                            draw_close_glyph,
                                        )
                                        .clicked()
                                        {
                                            delete_fav_id = Some(fav.id);
                                        }
                                    });
                                }
                                if let Some(fav) = apply_fav {
                                    self.map_state.focus_lat_lon(fav.lat, fav.lon, Some(13.0));
                                    if !self.target_paths().is_empty() {
                                        self.stage_patch_for_targets(fav.to_metadata_patch());
                                        self.push_toast(
                                            format!(
                                                "{}: {}",
                                                txt.t("Привязано", "Tagged"),
                                                fav.name
                                            ),
                                            false,
                                        );
                                    }
                                }
                                if let Some(id) = delete_fav_id {
                                    let _ = self.catalog.delete_favorite(id);
                                    self.favorites =
                                        self.catalog.list_favorites().unwrap_or_default();
                                }
                            }

                            ui.add_space(4.0);
                            ui.separator();

                            // GPX Tracks List
                            ui.horizontal(|ui| {
                                section_heading(ui, txt.t("Треки GPX", "GPX Tracks"), &pal);
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if small_icon_button(
                                            ui,
                                            Vec2::new(22.0, 22.0),
                                            txt.t("Загрузить GPS-трек", "Load GPS track"),
                                            &pal,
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
                                                self.load_track_async(&ctx, f);
                                            }
                                        }
                                    },
                                );
                            });
                            if self.tracks_full.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(txt.t(
                                            "Перетащите .gpx / .kml / .fit в окно",
                                            "Drop .gpx / .kml / .fit onto window",
                                        ))
                                        .size(11.0)
                                        .color(pal.muted),
                                    )
                                    .wrap(),
                                );
                            } else {
                                let mut remove_track_idx: Option<usize> = None;
                                for (i, tr) in self.tracks_full.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!(
                                                    "• {} ({})",
                                                    tr.name,
                                                    tr.point_count()
                                                ))
                                                .size(11.0)
                                                .color(pal.fg),
                                            )
                                            .truncate(),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if small_icon_button(
                                                    ui,
                                                    Vec2::new(20.0, 20.0),
                                                    txt.t("Убрать трек", "Remove track"),
                                                    &pal,
                                                    draw_close_glyph,
                                                )
                                                .clicked()
                                                {
                                                    remove_track_idx = Some(i);
                                                }
                                            },
                                        );
                                    });
                                }
                                if let Some(idx) = remove_track_idx {
                                    self.tracks_full.remove(idx);
                                    self.tracks_display.remove(idx);
                                }
                            }
                        });
                });
        }

        // 4. FULL-HEIGHT RIGHT METADATA INSPECTOR (100% viewport height in BOTH modes!)
        egui::Panel::right("grs_inspector")
            .default_size(368.0)
            .size_range(310.0..=500.0)
            .frame(
                egui::Frame::NONE
                    .fill(pal.surface)
                    .inner_margin(Margin::symmetric(12, 10))
                    .stroke(Stroke::new(1.0, pal.border)),
            )
            .show(ui, |ui| {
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
                    &mut self.policy,
                    &pal,
                    &txt,
                );
                if insp_act.revert_active {
                    if let Some(ap) = self.active_path.clone() {
                        self.dirty_patches.remove(&ap);
                        self.view_key = None;
                        if let Some(base) = self.photos.iter().find(|p| p.path == ap) {
                            self.inspector_draft.load_from(base);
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
            });

        // 5. MAIN CANVAS — Mode A (Lightroom Map + Bottom Filmstrip) OR Mode B (3-Column Full-Height Split)
        let has_copied = self.copied_patch.is_some();
        match self.layout {
            WorkspaceLayout::MapFilmstrip => {
                egui::Panel::bottom("grs_filmstrip")
                    .exact_size(200.0)
                    .frame(
                        egui::Frame::NONE
                            .fill(pal.bg)
                            .inner_margin(Margin::ZERO)
                            .stroke(Stroke::new(1.0, pal.border)),
                    )
                    .show(ui, |ui| {
                        let grid_act = show_filmstrip(
                            ui,
                            &visible_photos,
                            self.photos.len(),
                            &dirty_set,
                            &self.selected_paths,
                            self.active_path.as_ref(),
                            self.hovered_path.as_ref(),
                            has_copied,
                            &mut self.gps_filter,
                            &mut self.format_filter,
                            &mut self.sort_by,
                            &mut self.sort_desc,
                            &mut self.thumbs,
                            &pal,
                            &txt,
                        );
                        self.handle_grid_action(&ctx, &visible_photos, grid_act);
                    });

                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(pal.bg))
                    .show(ui, |ui| {
                        let map_act = show_map_pane(
                            ui,
                            &mut self.map_state,
                            &visible_photos,
                            &dirty_set,
                            &self.selected_paths,
                            self.active_path.as_ref(),
                            self.hovered_path.as_ref(),
                            &self.tracks_display,
                            &pal,
                            &txt,
                        );
                        self.handle_map_action(&ctx, map_act);
                    });
            }
            WorkspaceLayout::GridSplit => {
                egui::Panel::right("grs_map_split")
                    .default_size(450.0)
                    .size_range(320.0..=760.0)
                    .frame(
                        egui::Frame::NONE
                            .fill(pal.bg)
                            .inner_margin(Margin::ZERO)
                            .stroke(Stroke::new(1.0, pal.border)),
                    )
                    .show(ui, |ui| {
                        let map_act = show_map_pane(
                            ui,
                            &mut self.map_state,
                            &visible_photos,
                            &dirty_set,
                            &self.selected_paths,
                            self.active_path.as_ref(),
                            self.hovered_path.as_ref(),
                            &self.tracks_display,
                            &pal,
                            &txt,
                        );
                        self.handle_map_action(&ctx, map_act);
                    });

                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(pal.bg))
                    .show(ui, |ui| {
                        let grid_act = show_photo_browser(
                            ui,
                            &visible_photos,
                            self.photos.len(),
                            &dirty_set,
                            &self.selected_paths,
                            self.active_path.as_ref(),
                            self.hovered_path.as_ref(),
                            has_copied,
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
                        self.handle_grid_action(&ctx, &visible_photos, grid_act);
                    });
            }
        }

        // 6. MODALS (Custom JSON Theme editor, GPX Sync, Lightbox Preview)
        if self.show_theme_modal {
            let mut open_win = true;
            egui::Window::new(txt.t("Своя тема (JSON)", "Custom Theme (JSON)"))
                .open(&mut open_win)
                .collapsible(false)
                .resizable(false)
                .default_width(380.0)
                .show(&ctx, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.theme_json_buf)
                            .font(FontId::monospace(10.5))
                            .desired_rows(9)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let apply = egui::Button::new(
                            RichText::new(txt.t("Применить", "Apply"))
                                .strong()
                                .color(pal.cta_fg),
                        )
                        .fill(pal.cta_bg);
                        if ui
                            .add(apply)
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            if let Ok(parsed) =
                                serde_json::from_str::<CustomThemeSeeds>(&self.theme_json_buf)
                            {
                                self.custom_theme = parsed;
                                self.theme_kind = ThemeKind::Custom;
                                self.theme_applied = false;
                            }
                        }
                    });
                });
            if !open_win {
                self.show_theme_modal = false;
            }
        }

        if self.show_gpx_modal {
            let mut open_win = true;
            egui::Window::new(txt.t("Синхронизация с GPS-треком", "GPS Track Sync"))
                .open(&mut open_win)
                .collapsible(false)
                .resizable(false)
                .default_width(370.0)
                .show(&ctx, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .button(txt.t("Загрузить трек...", "Load Track..."))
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
                                self.load_track_async(&ctx, f);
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
                    ui.add_space(6.0);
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

        if self.show_preview_modal {
            if let Some(ap) = self.active_path.clone() {
                let mut open_win = true;
                egui::Window::new(ap.file_name().and_then(|s| s.to_str()).unwrap_or("Preview"))
                    .open(&mut open_win)
                    .collapsible(false)
                    .default_size([960.0, 660.0])
                    .show(&ctx, |ui| {
                        if let Some(tex) =
                            self.thumbs.get_or_request(&ctx, &ap, ThumbVariant::Preview)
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
        egui::pos2(rect.min.x + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.0),
        pal.fg,
    );
    if checked {
        draw_check_glyph(
            ui.painter(),
            egui::pos2(rect.max.x - 13.0, rect.center().y),
            pal.fg,
        );
    }
    resp
}

fn find_geonames_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("data").join("geonames"));
            if let Some(p1) = dir.parent() {
                candidates.push(p1.join("data").join("geonames"));
                if let Some(p2) = p1.parent() {
                    candidates.push(p2.join("data").join("geonames"));
                }
            }
        }
    }
    candidates.push(PathBuf::from("data/geonames"));
    candidates
        .into_iter()
        .find(|d| d.join("cities5000.txt").exists())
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

#[cfg(test)]
mod tests {
    use super::*;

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
