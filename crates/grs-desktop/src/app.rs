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

use crate::grid::{show_photo_browser, FormatQuickFilter, GpsQuickFilter, SortBy, ViewMode};
use crate::i18n::{Locale, Texts};
use crate::inspector::{show_inspector, InspectorDraft};
use crate::map_view::{show_map_pane, MapState};
use crate::theme::{
    contrast_ratio, draw_close_glyph, draw_plus_glyph, draw_redo_glyph, draw_sidebar_glyph,
    draw_undo_glyph, icon_toolbar_button, paint_brand_mark, pill_button, section_heading,
    segmented_button, segmented_frame, small_icon_button, CustomThemeSeeds, Palette, ThemeKind,
};
use crate::thumbs::ThumbTextureManager;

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

    // Layout state
    show_sidebar: bool,
    map_split_ratio: f32,
    last_grid_cols: usize,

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
            show_sidebar: true,
            map_split_ratio: 0.41,
            last_grid_cols: 3,
            current_folder: None,
            visible: Arc::new(Vec::new()),
            tagged_count: 0,
            view_key: None,
            recursive: false,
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

    fn save_current_favorite(&mut self) {
        let name = self.new_favorite_name.trim().to_string();
        let active_eff = self
            .active_path
            .as_ref()
            .and_then(|ap| self.photos.iter().find(|p| &p.path == ap))
            .map(|p| self.effective_photo(p));

        let (lat, lon, alt, loc) = if let Some(ref p) = active_eff {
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

        // Execute deferred startup launch args once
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

        // Handle OS window drag-and-drop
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

        // Global keyboard shortcuts & full arrow-key grid/table navigation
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
            if !visible_photos.is_empty() && !self.show_theme_modal && !self.show_gpx_modal {
                let cols = self.last_grid_cols.max(1);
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

        // 1. CLEAN SINGLE-ROW TOP APP BAR (Zero clutter, clear visual hierarchy!)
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
                        9.0,
                        pal.primary,
                        pal.tagged,
                    );
                    ui.label(
                        RichText::new("GeoRustSetter")
                            .size(14.0)
                            .strong()
                            .color(pal.fg),
                    );
                    ui.add_space(2.0);

                    // Collapsible Sidebar toggle
                    if icon_toolbar_button(
                        ui,
                        true,
                        self.show_sidebar,
                        txt.t("Боковая панель фильтров и избранного", "Toggle sidebar"),
                        &pal,
                        draw_sidebar_glyph,
                    )
                    .clicked()
                    {
                        self.show_sidebar = !self.show_sidebar;
                    }

                    ui.separator();

                    // File & History Group
                    let can_open = self.dirty_patches.is_empty() && !self.is_busy;
                    if ui
                        .add_enabled(
                            can_open,
                            egui::Button::new(RichText::new(txt.open_folder()).size(12.0))
                                .min_size(Vec2::new(0.0, 26.0)),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.pick_and_open_folder(&ctx);
                    }
                    if ui
                        .add_enabled(
                            can_open,
                            egui::Button::new(RichText::new(txt.select_files()).size(12.0))
                                .min_size(Vec2::new(0.0, 26.0)),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.pick_and_open_files(&ctx);
                    }
                    if ui
                        .add_enabled_ui(can_open, |ui| {
                            pill_button(ui, self.recursive, txt.flat_mode(), pal.primary, &pal)
                        })
                        .inner
                        .clicked()
                    {
                        self.recursive = !self.recursive;
                        if let Some(f) = self.current_folder.clone() {
                            self.open_folder_async(&ctx, f);
                        }
                    }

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

                    // Workflow Tools Group
                    if ui
                        .add(
                            egui::Button::new(RichText::new(txt.gpx_sync()).size(12.0))
                                .min_size(Vec2::new(0.0, 26.0)),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.show_gpx_modal = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(RichText::new(txt.geocode_offline()).size(12.0))
                                .min_size(Vec2::new(0.0, 26.0)),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(txt.t(
                            "Офлайн-геокодирование городов по координатам (<1 мкс/кадр)",
                            "Offline reverse geocoding (<1 µs/photo)",
                        ))
                        .clicked()
                    {
                        self.run_offline_geocode();
                    }
                    if ui
                        .add_enabled(
                            can_open && self.current_folder.is_some(),
                            egui::Button::new(RichText::new(txt.buddy_sync()).size(12.0))
                                .min_size(Vec2::new(0.0, 26.0)),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(txt.t(
                            "Синхронизация GPS между парами RAW + JPEG",
                            "Sync GPS between RAW + JPEG buddy pairs",
                        ))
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
                    if ui
                        .add(
                            egui::Button::new(RichText::new(txt.export()).size(12.0))
                                .min_size(Vec2::new(0.0, 26.0)),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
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
                                        "kml" => {
                                            export_photos_kml(&visible_photos, f, "GeoRustSetter")
                                        }
                                        "csv" => export_photos_csv(&visible_photos, f),
                                        _ => export_photos_gpx(
                                            &visible_photos,
                                            f,
                                            Some("GeoRustSetter"),
                                        ),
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

                    // Right-aligned Primary Save CTA + Theme + RU/EN Segmented Switch
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;

                        segmented_frame(&pal).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            if segmented_button(ui, self.locale == Locale::En, "EN", &pal).clicked()
                            {
                                self.locale = Locale::En;
                            }
                            if segmented_button(ui, self.locale == Locale::Ru, "RU", &pal).clicked()
                            {
                                self.locale = Locale::Ru;
                            }
                        });

                        if ui
                            .add(
                                egui::Button::new(RichText::new(txt.theme()).size(12.0))
                                    .min_size(Vec2::new(0.0, 26.0)),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.show_theme_modal = !self.show_theme_modal;
                        }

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
                                .color(if dirty_n > 0 {
                                    pal.on_primary
                                } else {
                                    pal.muted
                                }),
                        )
                        .fill(if dirty_n > 0 { pal.primary } else { pal.card })
                        .stroke(Stroke::new(
                            1.0,
                            if dirty_n > 0 { pal.primary } else { pal.border },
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

        // 2. BOTTOM TELEMETRY STATUS BAR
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

        // 3. COLLAPSIBLE LEFT NAVIGATOR SIDEBAR
        if self.show_sidebar {
            egui::Panel::left("grs_sidebar")
                .default_size(224.0)
                .size_range(190.0..=280.0)
                .frame(
                    egui::Frame::NONE
                        .fill(pal.surface)
                        .inner_margin(Margin::symmetric(10, 10))
                        .stroke(Stroke::new(1.0, pal.border)),
                )
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("grs_sidebar_scroll")
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 8.0;

                            // Search with inline clear button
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

                            ui.separator();

                            // Library Facets with live right-aligned counts
                            section_heading(ui, txt.t("Библиотека", "Library"), &pal);
                            if let Some(dir) = &self.current_folder {
                                ui.label(
                                    RichText::new(
                                        dir.file_name()
                                            .unwrap_or(dir.as_os_str())
                                            .to_string_lossy(),
                                    )
                                    .font(FontId::monospace(11.0))
                                    .color(pal.primary),
                                )
                                .on_hover_text(dir.display().to_string());
                            }
                            let total_n = self.photos.len();
                            let tagged_n = self.tagged_count;
                            let untagged_n = total_n.saturating_sub(tagged_n);
                            let dirty_n = self.dirty_patches.len();

                            for (facet, label, count, dot_col) in [
                                (GpsQuickFilter::All, txt.t("Все кадры", "All Photos"), total_n, pal.primary),
                                (GpsQuickFilter::Tagged, txt.filter_tagged(), tagged_n, pal.tagged),
                                (GpsQuickFilter::Untagged, txt.filter_untagged(), untagged_n, pal.muted),
                                (GpsQuickFilter::Dirty, txt.filter_dirty(), dirty_n, pal.dirty),
                            ] {
                                let active = self.gps_filter == facet;
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 26.0),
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
                                    Stroke::new(1.0, pal.primary)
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
                                    3.5,
                                    dot_col,
                                );
                                ui.painter().text(
                                    egui::pos2(rect.min.x + 22.0, cy),
                                    egui::Align2::LEFT_CENTER,
                                    label,
                                    FontId::proportional(11.5),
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

                            ui.separator();

                            // Rating & Proximity Filters (horizontal segmented strip, zero tofu!)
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

                            ui.separator();

                            // Batch & Clipboard 2x2 Action Grid
                            section_heading(ui, txt.t("Пакетно", "Batch"), &pal);
                            let half_w = ((ui.available_width() - 6.0) * 0.5).max(76.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(txt.t("Выбрать все", "Select All"))
                                                .size(11.0),
                                        )
                                        .min_size(Vec2::new(half_w, 25.0)),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    self.selected_paths =
                                        visible_photos.iter().map(|p| p.path.clone()).collect();
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(txt.t("Снять", "Clear")).size(11.0),
                                        )
                                        .min_size(Vec2::new(half_w, 25.0)),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    self.selected_paths.clear();
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(txt.t("Копир. теги", "Copy Meta"))
                                                .size(11.0),
                                        )
                                        .min_size(Vec2::new(half_w, 25.0)),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    if let Some(ap) = &self.active_path {
                                        if let Some(base) =
                                            self.photos.iter().find(|p| &p.path == ap)
                                        {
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
                                                txt.t("Метаданные скопированы", "Metadata copied"),
                                                false,
                                            );
                                        }
                                    }
                                }
                                if ui
                                    .add_enabled(
                                        self.copied_patch.is_some(),
                                        egui::Button::new(
                                            RichText::new(txt.t("Вставить", "Paste")).size(11.0),
                                        )
                                        .min_size(Vec2::new(half_w, 25.0)),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    if let Some(cp) = self.copied_patch.clone() {
                                        self.stage_patch_for_targets(cp);
                                    }
                                }
                            });

                            ui.separator();

                            // Saved Favorites (persisted in SQLite CatalogDb!)
                            section_heading(ui, txt.t("Избранные места", "Favorites"), &pal);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                let w = (ui.available_width() - 31.0).max(90.0);
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.new_favorite_name)
                                        .desired_width(w)
                                        .hint_text(txt.t("Название места...", "Place name...")),
                                );
                                let enter = resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(Key::Enter));
                                if small_icon_button(
                                    ui,
                                    Vec2::new(24.0, 24.0),
                                    txt.t(
                                        "Сохранить текущую точку/фото в избранное",
                                        "Save active photo or map center as favorite",
                                    ),
                                    &pal,
                                    draw_plus_glyph,
                                )
                                .clicked()
                                    || enter
                                {
                                    self.save_current_favorite();
                                }
                            });

                            if self.favorites.is_empty() {
                                ui.label(
                                    RichText::new(txt.t(
                                        "Сохраните точку — 1 клик привяжет кадры",
                                        "Save a spot to tag selected photos in 1 click",
                                    ))
                                    .size(10.5)
                                    .color(pal.muted),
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
                                                    RichText::new(&fav.name).size(11.0),
                                                )
                                                .min_size(Vec2::new(btn_w, 23.0)),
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
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("×")
                                                        .size(11.0)
                                                        .color(pal.muted),
                                                )
                                                .min_size(Vec2::new(20.0, 23.0)),
                                            )
                                            .on_hover_cursor(CursorIcon::PointingHand)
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

                            ui.separator();

                            // GPX Tracks List with Load + Remove (inline header + button!)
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
                                ui.label(
                                    RichText::new(txt.t(
                                        "Перетащите .gpx/.kml/.fit в окно",
                                        "Drop .gpx/.kml/.fit onto window",
                                    ))
                                    .size(10.5)
                                    .color(pal.muted),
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
                                                .color(pal.primary),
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

        // 4. RIGHT WORKBENCH PANEL (Interactive Map + Draggable Splitter + 2-Tab Inspector)
        egui::Panel::right("grs_right_workbench")
            .default_size(565.0)
            .size_range(440.0..=780.0)
            .frame(
                egui::Frame::NONE
                    .fill(pal.bg)
                    .inner_margin(Margin::ZERO)
                    .stroke(Stroke::new(1.0, pal.border)),
            )
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let total_h = ui.available_height().max(320.0);
                let splitter_h = 10.0_f32;
                let map_pane_h = (total_h * self.map_split_ratio)
                    .clamp(210.0, (total_h - 240.0).max(210.0));

                ui.allocate_ui(Vec2::new(ui.available_width(), map_pane_h), |ui| {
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
                    self.hovered_path = map_act.hovered_photo;
                    if let Some(clicked) = map_act.clicked_photo {
                        if let Some(base) = self.photos.iter().find(|p| p.path == clicked).cloned()
                        {
                            let eff = self.effective_photo(&base);
                            self.select_single_photo(&ctx, &eff, false);
                        }
                    }
                    if let Some(path) = map_act.dropped_photo {
                        if !self.selected_paths.contains(&path) {
                            self.selected_paths.clear();
                            self.selected_paths.insert(path.clone());
                        }
                        self.active_path = Some(path);
                        self.request_all_tags_if_needed(&ctx);
                    }
                    if let Some((lat, lon)) = map_act.tag_selected_at {
                        self.stage_patch_for_targets(MetadataPatch {
                            lat: FieldPatch::Set(lat),
                            lon: FieldPatch::Set(lon),
                            ..Default::default()
                        });
                        self.push_toast(format!("GPS -> {lat:.5}, {lon:.5}"), false);
                    }
                });

                // Interactive Horizontal Drag Splitter (Map <-> Inspector)
                let (split_rect, split_resp) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), splitter_h),
                    Sense::drag(),
                );
                let split_resp = split_resp.on_hover_cursor(CursorIcon::ResizeVertical);
                if split_resp.dragged() {
                    let dy = split_resp.drag_delta().y;
                    self.map_split_ratio =
                        (self.map_split_ratio + dy / total_h).clamp(0.28, 0.72);
                }
                let split_bg = if split_resp.hovered() || split_resp.dragged() {
                    pal.pill_active_bg
                } else {
                    pal.bg
                };
                ui.painter()
                    .rect_filled(split_rect, CornerRadius::ZERO, split_bg);
                let grip_w = 44.0_f32;
                let grip_rect = egui::Rect::from_center_size(
                    split_rect.center(),
                    Vec2::new(grip_w, 3.5),
                );
                ui.painter().rect_filled(
                    grip_rect,
                    CornerRadius::same(2),
                    if split_resp.hovered() || split_resp.dragged() {
                        pal.primary
                    } else {
                        pal.muted
                    },
                );

                // Metadata Inspector taking exact remaining height
                let insp_h = ui.available_height().max(120.0);
                ui.allocate_ui(Vec2::new(ui.available_width(), insp_h), |ui| {
                    egui::Frame::NONE
                        .fill(pal.surface)
                        .inner_margin(Margin::symmetric(12, 10))
                        .stroke(Stroke::new(1.0, pal.border))
                        .show(ui, |ui| {
                            let active_eff = self.active_path.as_ref().and_then(|ap| {
                                visible_photos.iter().find(|p| &p.path == ap).cloned()
                            });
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
                            if let Some(patch) = insp_act.apply_patch {
                                self.stage_patch_for_targets(patch);
                            }
                            if insp_act.reverse_geocode_selected {
                                self.run_offline_geocode();
                            }
                            if let Some(gps_txt) = insp_act.copy_gps {
                                ctx.copy_text(gps_txt.clone());
                                self.push_toast(
                                    format!("{}: {gps_txt}", txt.copy_gps()),
                                    false,
                                );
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
                });
            });

        // 5. CENTRAL VIRTUALIZED PHOTO BROWSER (GRID / TABLE)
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
                    &mut self.gps_filter,
                    &mut self.format_filter,
                    &mut self.view_mode,
                    &mut self.sort_by,
                    &mut self.sort_desc,
                    &mut self.thumbs,
                    &pal,
                    &txt,
                );
                self.last_grid_cols = grid_act.grid_cols.max(1);
                if grid_act.open_folder {
                    self.pick_and_open_folder(&ctx);
                }
                if grid_act.select_files {
                    self.pick_and_open_files(&ctx);
                }
                if grid_act.hovered.is_some() {
                    self.hovered_path = grid_act.hovered;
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
                    self.request_all_tags_if_needed(&ctx);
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
            });

        // 6. MODALS
        if self.show_theme_modal {
            let mut open_win = true;
            egui::Window::new(txt.t("Темы оформления (WCAG AA)", "Theme Engine (WCAG AA)"))
                .open(&mut open_win)
                .collapsible(false)
                .resizable(false)
                .default_width(400.0)
                .show(&ctx, |ui| {
                    segmented_frame(&pal).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for (kind, name) in [
                            (ThemeKind::Darkroom, "Darkroom"),
                            (ThemeKind::Daylight, "Daylight"),
                            (ThemeKind::Oled, "OLED"),
                            (ThemeKind::Custom, txt.t("JSON", "JSON")),
                        ] {
                            if segmented_button(ui, self.theme_kind == kind, name, &pal).clicked() {
                                self.theme_kind = kind;
                                self.theme_applied = false;
                            }
                        }
                    });
                    ui.add_space(8.0);
                    let fg_bg = contrast_ratio(pal.fg, pal.bg);
                    let btn_cr = contrast_ratio(pal.on_primary, pal.primary);
                    ui.label(
                        RichText::new(format!(
                            "WCAG 2.1: текст/фон {fg_bg:.2}:1 · кнопка {btn_cr:.2}:1 ({})",
                            if fg_bg >= 4.5 && btn_cr >= 4.5 {
                                "AA PASS"
                            } else {
                                "CHECK"
                            }
                        ))
                        .font(FontId::monospace(11.0))
                        .color(pal.tagged),
                    );
                    if self.theme_kind == ThemeKind::Custom {
                        ui.add_space(6.0);
                        ui.add(
                            egui::TextEdit::multiline(&mut self.theme_json_buf)
                                .font(FontId::monospace(10.5))
                                .desired_rows(8)
                                .desired_width(f32::INFINITY),
                        );
                        if ui
                            .button(txt.t("Применить JSON", "Apply JSON"))
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            if let Ok(parsed) =
                                serde_json::from_str::<CustomThemeSeeds>(&self.theme_json_buf)
                            {
                                self.custom_theme = parsed;
                                self.theme_applied = false;
                            }
                        }
                    }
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
                                .color(pal.on_primary),
                            )
                            .fill(pal.primary),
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
