use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Local};
use egui::{
    Color32, CornerRadius, CursorIcon, FontId, Id, Order, Pos2, Rect, Response, RichText, Sense,
    Stroke, Ui, Vec2,
};
use grs_core::PhotoRecord;
use grs_thumb::ThumbVariant;

use crate::i18n::{Locale, Texts};
pub use crate::sort::SortBy;
use crate::theme::{
    draw_arrow_down_glyph, draw_arrow_up_glyph, draw_badge, draw_play_glyph, draw_star_glyph,
    format_badge_colors, paint_brand_mark, segmented_button, segmented_frame, Palette, FONT_BODY,
    FONT_META, FONT_SUBHEAD, FONT_TITLE,
};
use crate::thumbs::ThumbTextureManager;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GpsQuickFilter {
    #[default]
    All,
    Tagged,
    Untagged,
    Dirty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FormatQuickFilter {
    #[default]
    All,
    Jpeg,
    Png,
    Mp4,
    Raw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    Grid,
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhotoContextAction {
    Preview,
    OpenVideo,
    CopyMeta,
    PasteMeta,
    Geocode,
    RevealInExplorer,
    ClearGps,
    ScrubLocation,
}

/// Configuration for the stationary-pointer EXIF hover card.
#[derive(Debug, Clone, Copy)]
pub struct HoverCardConfig {
    pub enabled: bool,
    pub delay_ms: u32,
    pub compact: bool,
}

impl Default for HoverCardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            delay_ms: 450,
            compact: false,
        }
    }
}

/// Tracks stationary mouse dwell inside a card rect (3px deadzone) so the tooltip
/// appears calmly without flickering during browsing and dismisses immediately on
/// click, drag, marquee, scroll, popup, or pointer leave.
pub struct HoverCardTracker {
    candidate_path: Option<PathBuf>,
    candidate_rect: Rect,
    anchor_pos: Pos2,
    last_move_time: f64,
    visible: bool,
}

impl Default for HoverCardTracker {
    fn default() -> Self {
        Self {
            candidate_path: None,
            candidate_rect: Rect::NOTHING,
            anchor_pos: Pos2::ZERO,
            last_move_time: 0.0,
            visible: false,
        }
    }
}

impl HoverCardTracker {
    pub fn dismiss(&mut self) {
        self.candidate_path = None;
        self.visible = false;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_and_draw(
        &mut self,
        ctx: &egui::Context,
        hovered_card: Option<(&PhotoRecord, Rect)>,
        is_dirty: bool,
        cfg: HoverCardConfig,
        suppressed: bool,
        pal: &Palette,
        txt: &Texts,
    ) {
        if !cfg.enabled || suppressed {
            self.dismiss();
            return;
        }
        let Some((photo, rect)) = hovered_card else {
            self.dismiss();
            return;
        };

        let (ptr_pos, now, any_btn_down, scroll_sq, any_key) = ctx.input(|i| {
            (
                i.pointer.hover_pos(),
                i.time,
                i.pointer.primary_down() || i.pointer.secondary_down() || i.pointer.middle_down(),
                i.smooth_scroll_delta.length_sq(),
                i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Key {
                            pressed: true,
                            ..
                        }
                    )
                }),
            )
        });

        let Some(pos) = ptr_pos.filter(|p| rect.contains(*p)) else {
            self.dismiss();
            return;
        };

        if any_btn_down
            || scroll_sq > 0.1
            || any_key
            || egui::Popup::is_any_open(ctx)
            || egui::DragAndDrop::has_any_payload(ctx)
        {
            self.dismiss();
            return;
        }

        let same_card = self.candidate_path.as_ref() == Some(&photo.path);
        if !same_card {
            self.candidate_path = Some(photo.path.clone());
            self.candidate_rect = rect;
            self.anchor_pos = pos;
            self.last_move_time = now;
            self.visible = false;
        } else {
            self.candidate_rect = rect;
            if pos.distance(self.anchor_pos) > 3.0 {
                self.anchor_pos = pos;
                self.last_move_time = now;
                self.visible = false;
            }
        }

        let delay_s = (cfg.delay_ms.max(100) as f64) / 1000.0;
        let elapsed = (now - self.last_move_time).max(0.0);
        if elapsed < delay_s {
            let rem_ms = (((delay_s - elapsed) * 1000.0).ceil() as u64).max(16);
            ctx.request_repaint_after(Duration::from_millis(rem_ms));
            return;
        }

        self.visible = true;
        draw_hover_exif_card(ctx, photo, is_dirty, self.anchor_pos, cfg.compact, pal, txt);
    }
}

#[derive(Default)]
pub struct GridState {
    pub marquee_start: Option<Pos2>,
    pub marquee_additive: bool,
    pub hover_tracker: HoverCardTracker,
}

#[derive(Default)]
pub struct GridAction {
    pub clicked: Option<(PathBuf, bool, bool)>, // (path, ctrl, shift)
    pub double_clicked: Option<PathBuf>,
    pub hovered: Option<PathBuf>,
    pub marquee_select: Option<(Vec<PathBuf>, bool)>, // (paths, additive)
    pub context_action: Option<(PathBuf, PhotoContextAction)>,
    pub open_folder: bool,
    pub select_files: bool,
    pub grid_cols: usize,
    pub sort_changed: bool,
    pub visible_paths: Vec<PathBuf>,
    pub prefetch_paths: Vec<PathBuf>,
}

/// Full-height Grid / Table browser with pixel-stable layout and stationary hover EXIF tooltip.
#[allow(clippy::too_many_arguments)]
pub fn show_photo_browser(
    ui: &mut Ui,
    photos: &[PhotoRecord],
    total_unfiltered: usize,
    dirty_paths: &HashSet<PathBuf>,
    selected_paths: &HashSet<PathBuf>,
    active_path: Option<&PathBuf>,
    hovered_path: Option<&PathBuf>,
    has_copied: bool,
    card_width_pref: f32,
    hover_cfg: HoverCardConfig,
    modal_open: bool,
    grid_state: &mut GridState,
    gps_filter: &mut GpsQuickFilter,
    format_filter: &mut FormatQuickFilter,
    view_mode: &mut ViewMode,
    sort_by: &mut SortBy,
    sort_desc: &mut bool,
    thumbs: &mut ThumbTextureManager,
    pal: &Palette,
    txt: &Texts,
) -> GridAction {
    let mut action = GridAction {
        grid_cols: 2,
        ..Default::default()
    };

    // Clean 2-row filter & view header bar (4px rhythm, uniform 28px controls)
    egui::Frame::NONE
        .fill(pal.surface)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .stroke(Stroke::new(1.0, pal.subtle_border))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);
                draw_filter_strips(ui, dirty_paths, gps_filter, format_filter, pal, txt);
            });

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                segmented_frame(pal).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if segmented_button(ui, *view_mode == ViewMode::Grid, txt.view_grid(), pal)
                            .clicked()
                        {
                            *view_mode = ViewMode::Grid;
                        }
                        if segmented_button(
                            ui,
                            *view_mode == ViewMode::Table,
                            txt.view_table(),
                            pal,
                        )
                        .clicked()
                        {
                            *view_mode = ViewMode::Table;
                        }
                    });
                });

                draw_count_label(ui, photos.len(), total_unfiltered, pal);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if draw_sort_controls(ui, "grs_grid_sort", sort_by, sort_desc, pal, txt) {
                        action.sort_changed = true;
                    }
                });
            });
        });

    if photos.is_empty() {
        grid_state.hover_tracker.dismiss();
        show_empty_state(ui, total_unfiltered, pal, txt, &mut action);
        return action;
    }

    match *view_mode {
        ViewMode::Grid => show_virtual_grid(
            ui,
            photos,
            dirty_paths,
            selected_paths,
            active_path,
            hovered_path,
            has_copied,
            card_width_pref,
            hover_cfg,
            modal_open,
            grid_state,
            thumbs,
            pal,
            txt,
            &mut action,
        ),
        ViewMode::Table => {
            action.grid_cols = 1;
            show_virtual_table(
                ui,
                photos,
                dirty_paths,
                selected_paths,
                active_path,
                hovered_path,
                has_copied,
                hover_cfg,
                modal_open,
                grid_state,
                sort_by,
                sort_desc,
                pal,
                txt,
                &mut action,
            );
        }
    }

    action
}

/// Horizontal bottom Filmstrip (used in `MapFilmstrip` mode).
#[allow(clippy::too_many_arguments)]
pub fn show_filmstrip(
    ui: &mut Ui,
    photos: &[PhotoRecord],
    total_unfiltered: usize,
    dirty_paths: &HashSet<PathBuf>,
    selected_paths: &HashSet<PathBuf>,
    active_path: Option<&PathBuf>,
    hovered_path: Option<&PathBuf>,
    has_copied: bool,
    hover_cfg: HoverCardConfig,
    modal_open: bool,
    grid_state: &mut GridState,
    gps_filter: &mut GpsQuickFilter,
    format_filter: &mut FormatQuickFilter,
    sort_by: &mut SortBy,
    sort_desc: &mut bool,
    thumbs: &mut ThumbTextureManager,
    pal: &Palette,
    txt: &Texts,
) -> GridAction {
    let mut action = GridAction {
        grid_cols: 1,
        ..Default::default()
    };
    ui.spacing_mut().item_spacing.y = 0.0;

    egui::Frame::NONE
        .fill(pal.surface)
        .inner_margin(egui::Margin::symmetric(12, 6))
        .stroke(Stroke::new(1.0, pal.subtle_border))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                draw_filter_strips(ui, dirty_paths, gps_filter, format_filter, pal, txt);
                draw_count_label(ui, photos.len(), total_unfiltered, pal);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if draw_sort_controls(ui, "grs_strip_sort", sort_by, sort_desc, pal, txt) {
                        action.sort_changed = true;
                    }
                });
            });
        });

    if photos.is_empty() {
        grid_state.hover_tracker.dismiss();
        ui.centered_and_justified(|ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if total_unfiltered > 0 {
                        txt.t(
                            "По фильтрам кадров нет — сбросьте фильтр",
                            "No photos match current filters",
                        )
                    } else {
                        txt.t(
                            "Перетащите папку с фото в окно или нажмите «Открыть»",
                            "Drop a photo folder here or click Open",
                        )
                    })
                    .size(FONT_BODY)
                    .color(pal.muted),
                );
                if total_unfiltered == 0 {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(txt.t("Открыть папку…", "Open Folder…"))
                                    .size(FONT_BODY)
                                    .strong()
                                    .color(pal.cta_fg),
                            )
                            .fill(pal.cta_bg)
                            .min_size(Vec2::new(0.0, 28.0)),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        action.open_folder = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(txt.t("Файлы…", "Files…")).size(FONT_BODY),
                            )
                            .min_size(Vec2::new(0.0, 28.0)),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        action.select_files = true;
                    }
                }
            });
        });
        return action;
    }

    let ctx = ui.ctx().clone();
    let avail_h = (ui.available_height() - 24.0).clamp(96.0, 260.0);
    let card_h = avail_h.floor();
    let thumb_h = (card_h - 42.0).max(56.0);
    let card_w = (thumb_h * 1.48).round().clamp(124.0, 220.0);
    let mut hovered_card: Option<(&PhotoRecord, Rect)> = None;

    egui::Frame::NONE
        .fill(pal.bg)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("grs_filmstrip_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let clip = ui.clip_rect().expand2(Vec2::new(card_w * 2.0, 0.0));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for photo in photos {
                            let (rect, resp) = ui.allocate_exact_size(
                                Vec2::new(card_w, card_h),
                                Sense::click_and_drag(),
                            );
                            if rect.intersects(ui.clip_rect()) {
                                action.visible_paths.push(photo.path.clone());
                            } else if rect.intersects(clip) {
                                action.prefetch_paths.push(photo.path.clone());
                                continue;
                            } else {
                                continue;
                            }
                            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);

                            let is_active = active_path == Some(&photo.path);
                            let is_selected = selected_paths.contains(&photo.path);
                            let is_hovered = resp.hovered() || hovered_path == Some(&photo.path);
                            let is_dirty = dirty_paths.contains(&photo.path);

                            if resp.dragged() {
                                resp.dnd_set_drag_payload(photo.path.clone());
                            }
                            if resp.hovered() {
                                action.hovered = Some(photo.path.clone());
                                hovered_card = Some((photo, rect));
                            }
                            if resp.double_clicked() {
                                action.double_clicked = Some(photo.path.clone());
                            } else if resp.clicked() {
                                let mods = ui.input(|i| i.modifiers);
                                action.clicked = Some((
                                    photo.path.clone(),
                                    mods.ctrl || mods.command,
                                    mods.shift,
                                ));
                            }
                            attach_photo_context_menu(
                                &resp,
                                photo,
                                has_copied,
                                txt,
                                pal,
                                &mut action,
                            );

                            let painter = ui.painter();
                            let bg = if is_active || is_selected || is_hovered {
                                pal.card_hover
                            } else {
                                pal.card
                            };
                            let border = if is_active {
                                Stroke::new(2.0, pal.primary)
                            } else if is_selected {
                                Stroke::new(1.5, pal.primary)
                            } else if is_dirty {
                                Stroke::new(1.5, pal.dirty)
                            } else if is_hovered {
                                Stroke::new(1.0, pal.muted)
                            } else {
                                Stroke::new(1.0, pal.border)
                            };
                            painter.rect(
                                rect,
                                CornerRadius::same(8),
                                bg,
                                border,
                                egui::StrokeKind::Inside,
                            );

                            let img_rect = round_rect(Rect::from_min_size(
                                rect.min + Vec2::new(4.0, 4.0),
                                Vec2::new(card_w - 8.0, thumb_h - 4.0),
                            ));
                            painter.rect_filled(img_rect, CornerRadius::same(4), pal.bg);

                            if let Some(tex) =
                                thumbs.get_or_request(&ctx, &photo.path, ThumbVariant::Grid)
                            {
                                let tsize = tex.resolution_vec2();
                                let scale =
                                    (img_rect.width() / tsize.x).min(img_rect.height() / tsize.y);
                                let draw_rect = round_rect(
                                    Rect::from_center_size(img_rect.center(), tsize * scale),
                                );
                                painter.image(
                                    tex.id(),
                                    draw_rect,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            } else {
                                draw_thumb_placeholder(painter, img_rect, photo, pal);
                            }

                            if photo.metadata_loaded {
                                draw_card_overlays(painter, img_rect, photo, is_dirty, pal);
                            }

                            let text_clip = Rect::from_min_max(
                                Pos2::new(rect.min.x + 6.0, img_rect.max.y + 4.0),
                                Pos2::new(rect.max.x - 6.0, rect.max.y - 3.0),
                            );
                            let tp = painter.with_clip_rect(text_clip);
                            tp.text(
                                text_clip.min,
                                egui::Align2::LEFT_TOP,
                                &photo.file_name,
                                FontId::proportional(FONT_META),
                                pal.fg,
                            );
                            if photo.metadata_loaded {
                                let loc_line = if let Some(city) = &photo.location.city {
                                    city.clone()
                                } else if let Some(g) = &photo.geo {
                                    format!("{:.3}, {:.3}", g.lat, g.lon)
                                } else {
                                    "—".to_string()
                                };
                                let loc_col = if is_dirty {
                                    pal.dirty
                                } else if photo.geo.is_some() {
                                    pal.tagged
                                } else {
                                    pal.muted
                                };
                                tp.text(
                                    text_clip.min + Vec2::new(0.0, 16.0),
                                    egui::Align2::LEFT_TOP,
                                    loc_line,
                                    FontId::proportional(FONT_META),
                                    loc_col,
                                );
                            } else {
                                tp.rect_filled(
                                    Rect::from_min_size(
                                        text_clip.min + Vec2::new(0.0, 19.0),
                                        Vec2::new((text_clip.width() * 0.55).max(36.0), 8.0),
                                    ),
                                    CornerRadius::same(3),
                                    pal.subtle_border,
                                );
                            }
                        }
                    });
                });
        });

    let dirty_hovered = hovered_card
        .as_ref()
        .is_some_and(|(p, _)| dirty_paths.contains(&p.path));
    grid_state.hover_tracker.update_and_draw(
        &ctx,
        hovered_card,
        dirty_hovered,
        hover_cfg,
        modal_open,
        pal,
        txt,
    );

    action
}

fn draw_filter_strips(
    ui: &mut Ui,
    dirty_paths: &HashSet<PathBuf>,
    gps_filter: &mut GpsQuickFilter,
    format_filter: &mut FormatQuickFilter,
    pal: &Palette,
    txt: &Texts,
) {
    segmented_frame(pal).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (f, lbl) in [
                (GpsQuickFilter::All, txt.filter_all()),
                (GpsQuickFilter::Tagged, txt.filter_tagged()),
                (GpsQuickFilter::Untagged, txt.filter_untagged()),
            ] {
                if segmented_button(ui, *gps_filter == f, lbl, pal).clicked() {
                    *gps_filter = f;
                }
            }
            // Fixed-presence Modified tab prevents horizontal reflow when dirty count flips 0 <-> 1
            let dirty_lbl = if dirty_paths.is_empty() {
                txt.t("Изм.", "Dirty").to_string()
            } else {
                format!("{} ({})", txt.t("Изм.", "Dirty"), dirty_paths.len())
            };
            let is_active = *gps_filter == GpsQuickFilter::Dirty;
            if segmented_button(ui, is_active, &dirty_lbl, pal).clicked() {
                *gps_filter = GpsQuickFilter::Dirty;
            }
        });
    });

    segmented_frame(pal).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (ff, lbl) in [
                (FormatQuickFilter::All, txt.t("Все", "Any")),
                (FormatQuickFilter::Jpeg, "JPG"),
                (FormatQuickFilter::Png, "PNG"),
                (FormatQuickFilter::Mp4, "MP4"),
                (FormatQuickFilter::Raw, "RAW"),
            ] {
                if segmented_button(ui, *format_filter == ff, lbl, pal).clicked() {
                    *format_filter = ff;
                }
            }
        });
    });
}

fn draw_count_label(ui: &mut Ui, shown: usize, total: usize, pal: &Palette) {
    ui.label(
        RichText::new(format!("{shown} / {total}"))
            .font(FontId::monospace(FONT_META))
            .color(pal.muted),
    );
}

fn sort_direction_tooltip(sort_by: SortBy, sort_desc: bool, txt: &Texts) -> &'static str {
    match (sort_by, sort_desc) {
        (SortBy::TakenAt, false) => txt.t(
            "Сначала старые — нажмите, чтобы показать новые",
            "Oldest first — click for newest first",
        ),
        (SortBy::TakenAt, true) => txt.t(
            "Сначала новые — нажмите, чтобы показать старые",
            "Newest first — click for oldest first",
        ),
        (SortBy::FileName, false) => txt.t("Имя А → Я", "Name A → Z"),
        (SortBy::FileName, true) => txt.t("Имя Я → А", "Name Z → A"),
        (SortBy::FileSize, false) => txt.t("Сначала малые файлы", "Smallest first"),
        (SortBy::FileSize, true) => txt.t("Сначала крупные файлы", "Largest first"),
        (SortBy::City, false) => txt.t("Город А → Я", "City A → Z"),
        (SortBy::City, true) => txt.t("Город Я → А", "City Z → A"),
        (SortBy::Rating, false) => txt.t("Рейтинг 1 → 5", "Rating 1 → 5"),
        (SortBy::Rating, true) => txt.t("Рейтинг 5 → 1", "Rating 5 → 1"),
    }
}

fn draw_sort_controls(
    ui: &mut Ui,
    id: &str,
    sort_by: &mut SortBy,
    sort_desc: &mut bool,
    pal: &Palette,
    txt: &Texts,
) -> bool {
    let mut changed = false;
    ui.spacing_mut().item_spacing.x = 4.0;
    let (dir_rect, dir_resp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
    let dir_resp = dir_resp
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(sort_direction_tooltip(*sort_by, *sort_desc, txt));
    ui.painter().rect(
        dir_rect,
        CornerRadius::same(6),
        if dir_resp.hovered() {
            pal.card_hover
        } else {
            pal.card
        },
        Stroke::new(1.0, pal.border),
        egui::StrokeKind::Inside,
    );
    if *sort_desc {
        draw_arrow_down_glyph(ui.painter(), dir_rect.shrink(6.0), pal.fg);
    } else {
        draw_arrow_up_glyph(ui.painter(), dir_rect.shrink(6.0), pal.fg);
    }
    if dir_resp.clicked() {
        *sort_desc = !*sort_desc;
        changed = true;
    }

    let prev_sort = *sort_by;
    let sort_label = match *sort_by {
        SortBy::FileName => txt.t("Имя", "Name"),
        SortBy::TakenAt => txt.t("Дата", "Date"),
        SortBy::FileSize => txt.t("Размер", "Size"),
        SortBy::City => txt.t("Город", "City"),
        SortBy::Rating => txt.t("Рейтинг", "Rating"),
    };
    egui::ComboBox::from_id_salt(id)
        .selected_text(RichText::new(sort_label).size(FONT_META))
        .width(88.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(sort_by, SortBy::TakenAt, txt.t("Дата съёмки", "Date Taken"));
            ui.selectable_value(sort_by, SortBy::FileName, txt.t("Имя файла", "Filename"));
            ui.selectable_value(sort_by, SortBy::FileSize, txt.t("Размер", "Size"));
            ui.selectable_value(sort_by, SortBy::City, txt.t("Город", "City"));
            ui.selectable_value(sort_by, SortBy::Rating, txt.t("Рейтинг", "Rating"));
        });
    if *sort_by != prev_sort {
        *sort_desc = sort_by.default_desc();
        changed = true;
    }
    changed
}

fn attach_photo_context_menu(
    resp: &Response,
    photo: &PhotoRecord,
    has_copied: bool,
    txt: &Texts,
    pal: &Palette,
    action: &mut GridAction,
) {
    resp.context_menu(|ui| {
        ui.set_min_width(208.0);
        let preview_lbl = if photo.format.is_video() {
            txt.t("Открыть в плеере", "Open in Video Player")
        } else {
            txt.t("Просмотр (Пробел)", "Preview (Space)")
        };
        if ui.button(preview_lbl).clicked() {
            action.context_action = Some((
                photo.path.clone(),
                if photo.format.is_video() {
                    PhotoContextAction::OpenVideo
                } else {
                    PhotoContextAction::Preview
                },
            ));
            ui.close();
        }
        ui.separator();
        if ui
            .button(txt.t("Копировать метаданные (Ctrl+C)", "Copy Metadata (Ctrl+C)"))
            .clicked()
        {
            action.context_action = Some((photo.path.clone(), PhotoContextAction::CopyMeta));
            ui.close();
        }
        if ui
            .add_enabled(
                has_copied,
                egui::Button::new(txt.t("Вставить метаданные (Ctrl+V)", "Paste Metadata (Ctrl+V)")),
            )
            .clicked()
        {
            action.context_action = Some((photo.path.clone(), PhotoContextAction::PasteMeta));
            ui.close();
        }
        if ui
            .add_enabled(
                photo.geo.is_some(),
                egui::Button::new(txt.t("Определить город офлайн", "Reverse-Geocode Offline")),
            )
            .clicked()
        {
            action.context_action = Some((photo.path.clone(), PhotoContextAction::Geocode));
            ui.close();
        }
        if ui
            .button(txt.t("Показать в Проводнике", "Reveal in Explorer"))
            .clicked()
        {
            action.context_action =
                Some((photo.path.clone(), PhotoContextAction::RevealInExplorer));
            ui.close();
        }
        ui.separator();
        if ui
            .button(RichText::new(txt.clear_gps()).color(pal.danger))
            .clicked()
        {
            action.context_action = Some((photo.path.clone(), PhotoContextAction::ClearGps));
            ui.close();
        }
        if ui
            .button(
                RichText::new(txt.t("Очистить всю локацию", "Scrub All Location")).color(pal.danger),
            )
            .clicked()
        {
            action.context_action = Some((photo.path.clone(), PhotoContextAction::ScrubLocation));
            ui.close();
        }
    });
}

fn draw_thumb_placeholder(painter: &egui::Painter, img_rect: Rect, photo: &PhotoRecord, pal: &Palette) {
    if photo.format.is_video() {
        let c = img_rect.center();
        painter.circle_filled(
            c,
            16.0,
            Color32::from_rgba_unmultiplied(15, 15, 16, 175),
        );
        draw_play_glyph(painter, c, 7.5, Color32::from_rgb(237, 237, 237));
    } else if !photo.metadata_loaded {
        let pulse_box = img_rect.shrink2(Vec2::new(img_rect.width() * 0.2, img_rect.height() * 0.22));
        painter.rect_filled(pulse_box, CornerRadius::same(4), pal.subtle_border);
    } else {
        painter.text(
            img_rect.center(),
            egui::Align2::CENTER_CENTER,
            photo.format.as_str(),
            FontId::monospace(FONT_META),
            pal.muted,
        );
    }
}

fn draw_card_overlays(
    painter: &egui::Painter,
    img_rect: Rect,
    photo: &PhotoRecord,
    is_dirty: bool,
    pal: &Palette,
) {
    // Crisp GPS status dot (top-left, zero glow halo)
    let dot_pos = img_rect.min + Vec2::new(11.0, 11.0);
    painter.circle_filled(
        dot_pos,
        6.5,
        Color32::from_rgba_unmultiplied(15, 15, 16, 200),
    );
    if is_dirty {
        painter.circle_filled(dot_pos, 3.8, pal.dirty);
    } else if photo.geo.is_some() {
        painter.circle_filled(dot_pos, 3.8, pal.tagged);
    } else {
        painter.circle_stroke(
            dot_pos,
            3.6,
            Stroke::new(1.3, Color32::from_rgb(168, 168, 174)),
        );
    }

    // Video center play indicator when thumbnail is a decoded frame
    if photo.format.is_video() {
        let c = img_rect.center();
        painter.circle_filled(c, 15.0, Color32::from_rgba_unmultiplied(15, 15, 16, 170));
        draw_play_glyph(painter, c, 7.0, Color32::from_rgb(237, 237, 237));
    }

    // Quiet format badge (top-right)
    let fmt_str = photo.format.as_str();
    let (pill_bg, pill_fg) = format_badge_colors(
        photo.format.is_video(),
        photo.format.is_raw(),
        photo.format.is_png(),
        pal,
    );
    let galley = painter.layout_no_wrap(fmt_str.to_string(), FontId::monospace(FONT_META), pill_fg);
    let badge_w = galley.size().x + 8.0;
    draw_badge(
        painter,
        Pos2::new(img_rect.max.x - badge_w - 4.0, img_rect.min.y + 4.0),
        fmt_str,
        pill_bg,
        pill_fg,
    );

    // Rating stars pill (bottom-right if rated > 0)
    if let Some(rating) = photo.editorial.rating.filter(|&r| r > 0) {
        let count = rating.clamp(1, 5) as usize;
        let pill_w = count as f32 * 9.5 + 8.0;
        let pill_rect = Rect::from_min_size(
            Pos2::new(img_rect.max.x - pill_w - 4.0, img_rect.max.y - 16.0),
            Vec2::new(pill_w, 13.0),
        );
        painter.rect_filled(
            pill_rect,
            CornerRadius::same(4),
            Color32::from_rgba_unmultiplied(15, 15, 16, 200),
        );
        for s in 0..count {
            let sc = Pos2::new(
                pill_rect.min.x + 8.0 + s as f32 * 9.5,
                pill_rect.center().y,
            );
            draw_star_glyph(painter, sc, 3.8, true, pal.dirty);
        }
    }
}

fn show_empty_state(
    ui: &mut Ui,
    total_unfiltered: usize,
    pal: &Palette,
    txt: &Texts,
    action: &mut GridAction,
) {
    ui.centered_and_justified(|ui| {
        egui::Frame::NONE
            .fill(pal.surface)
            .corner_radius(CornerRadius::same(12))
            .stroke(Stroke::new(1.0, pal.border))
            .inner_margin(egui::Margin::symmetric(28, 24))
            .show(ui, |ui| {
                ui.set_max_width(420.0);
                ui.vertical_centered(|ui| {
                    let (icon_rect, _) =
                        ui.allocate_exact_size(Vec2::new(44.0, 44.0), Sense::hover());
                    paint_brand_mark(ui.painter(), icon_rect.center(), 18.0, pal.fg, pal.primary);
                    ui.add_space(12.0);
                    if total_unfiltered > 0 {
                        ui.label(
                            RichText::new(txt.t(
                                "По текущим фильтрам кадры не найдены",
                                "No photos match the current filters",
                            ))
                            .size(FONT_SUBHEAD)
                            .strong()
                            .color(pal.fg),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(txt.t(
                                "Сбросьте фильтр GPS, формата или поиска, чтобы снова увидеть папку",
                                "Reset GPS, format, or search filters to view all folder items",
                            ))
                            .size(FONT_BODY)
                            .color(pal.muted),
                        );
                    } else {
                        ui.label(
                            RichText::new(txt.t(
                                "Откройте папку с фото или видео",
                                "Open a photo or video folder",
                            ))
                            .size(FONT_TITLE)
                            .strong()
                            .color(pal.fg),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(txt.t(
                                "Поддерживаются JPEG, PNG, MP4/MOV и RAW (DNG, CR2, CR3, NEF, ARW, RAF).\nМожно просто перетащить папку, файлы или .GPX трек в это окно.",
                                "Supports JPEG, PNG, MP4/MOV, and RAW (DNG, CR2, CR3, NEF, ARW, RAF).\nDrag & drop a folder, files, or a .GPX track onto this window.",
                            ))
                            .size(FONT_BODY)
                            .color(pal.muted),
                        );
                        ui.add_space(16.0);
                        ui.horizontal(|ui| {
                            let primary_btn = egui::Button::new(
                                RichText::new(txt.t("Открыть папку…", "Open Folder…"))
                                    .size(FONT_BODY)
                                    .strong()
                                    .color(pal.cta_fg),
                            )
                            .fill(pal.cta_bg)
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(144.0, 32.0));
                            if ui
                                .add(primary_btn)
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                action.open_folder = true;
                            }
                            let secondary_btn = egui::Button::new(
                                RichText::new(txt.t("Выбрать файлы…", "Select Files…"))
                                    .size(FONT_BODY)
                                    .color(pal.fg),
                            )
                            .fill(pal.card)
                            .stroke(Stroke::new(1.0, pal.border))
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(144.0, 32.0));
                            if ui
                                .add(secondary_btn)
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                action.select_files = true;
                            }
                        });
                    }
                });
            });
    });
}

#[allow(clippy::too_many_arguments)]
fn show_virtual_grid(
    ui: &mut Ui,
    photos: &[PhotoRecord],
    dirty_paths: &HashSet<PathBuf>,
    selected_paths: &HashSet<PathBuf>,
    active_path: Option<&PathBuf>,
    hovered_path: Option<&PathBuf>,
    has_copied: bool,
    card_width_pref: f32,
    hover_cfg: HoverCardConfig,
    modal_open: bool,
    grid_state: &mut GridState,
    thumbs: &mut ThumbTextureManager,
    pal: &Palette,
    txt: &Texts,
    action: &mut GridAction,
) {
    let ctx = ui.ctx().clone();
    let viewport_rect = ui.available_rect_before_wrap();
    let gap = 12.0_f32;
    let pad = 12.0_f32;
    let target_card_w = card_width_pref.clamp(140.0, 320.0);
    let avail_w = (ui.available_width() - pad * 2.0 - 16.0).max(160.0);
    let cols = (((avail_w + gap) / (target_card_w + gap)).floor() as usize).clamp(1, 8);
    action.grid_cols = cols;
    let card_w = ((avail_w - gap * (cols.saturating_sub(1) as f32)) / (cols as f32))
        .floor()
        .max(110.0);
    let thumb_h = (card_w * 0.65).round();
    let card_h = thumb_h + 64.0;
    let total_rows = photos.len().div_ceil(cols);

    let mut rendered_cards: Vec<(PathBuf, Rect)> = Vec::new();
    let mut hovered_card: Option<(&PhotoRecord, Rect)> = None;
    let mut any_card_under_ptr = false;
    let (ptr_pos, primary_pressed, primary_down, mods) = ui.input(|i| {
        (
            i.pointer.interact_pos().or_else(|| i.pointer.hover_pos()),
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.modifiers,
        )
    });

    // Padding placed OUTSIDE ScrollArea::show_rows so row height math matches 1:1 with zero jump!
    egui::Frame::NONE
        .fill(pal.bg)
        .inner_margin(egui::Margin {
            left: pad as i8,
            right: 4,
            top: pad as i8,
            bottom: pad as i8,
        })
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("grs_photo_grid_scroll")
                .auto_shrink([false, false])
                .show_rows(ui, card_h, total_rows, |ui, row_range| {
                    ui.spacing_mut().item_spacing.y = gap;
                    // Prefetch ±2 rows around visible range
                    let pf_start = row_range.start.saturating_sub(2) * cols;
                    let pf_end = ((row_range.end + 2) * cols).min(photos.len());
                    let vis_start = row_range.start * cols;
                    let vis_end = (row_range.end * cols).min(photos.len());
                    for (i, photo_item) in photos.iter().enumerate().take(pf_end).skip(pf_start) {
                        if i >= vis_start && i < vis_end {
                            action.visible_paths.push(photo_item.path.clone());
                        } else {
                            action.prefetch_paths.push(photo_item.path.clone());
                        }
                    }

                    for row in row_range {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for col in 0..cols {
                                let idx = row * cols + col;
                                if idx >= photos.len() {
                                    break;
                                }
                                let photo = &photos[idx];
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(card_w, card_h),
                                    Sense::click_and_drag(),
                                );
                                rendered_cards.push((photo.path.clone(), rect));
                                if ptr_pos.is_some_and(|p| rect.contains(p)) {
                                    any_card_under_ptr = true;
                                }
                                let resp = resp.on_hover_cursor(CursorIcon::PointingHand);

                                let is_active = active_path == Some(&photo.path);
                                let is_selected = selected_paths.contains(&photo.path);
                                let is_hovered =
                                    resp.hovered() || hovered_path == Some(&photo.path);
                                let is_dirty = dirty_paths.contains(&photo.path);

                                if grid_state.marquee_start.is_none() && resp.dragged() {
                                    resp.dnd_set_drag_payload(photo.path.clone());
                                }
                                if resp.hovered() {
                                    action.hovered = Some(photo.path.clone());
                                    hovered_card = Some((photo, rect));
                                }
                                if grid_state.marquee_start.is_none() {
                                    if resp.double_clicked() {
                                        action.double_clicked = Some(photo.path.clone());
                                    } else if resp.clicked() {
                                        action.clicked = Some((
                                            photo.path.clone(),
                                            mods.ctrl || mods.command,
                                            mods.shift,
                                        ));
                                    }
                                }
                                attach_photo_context_menu(
                                    &resp,
                                    photo,
                                    has_copied,
                                    txt,
                                    pal,
                                    action,
                                );

                                let painter = ui.painter();
                                let bg = if is_active || is_selected || is_hovered {
                                    pal.card_hover
                                } else {
                                    pal.card
                                };
                                let border = if is_active {
                                    Stroke::new(2.0, pal.primary)
                                } else if is_selected {
                                    Stroke::new(1.5, pal.primary)
                                } else if is_dirty {
                                    Stroke::new(1.5, pal.dirty)
                                } else if is_hovered {
                                    Stroke::new(1.0, pal.muted)
                                } else {
                                    Stroke::new(1.0, pal.border)
                                };
                                painter.rect(
                                    rect,
                                    CornerRadius::same(10),
                                    bg,
                                    border,
                                    egui::StrokeKind::Inside,
                                );

                                // Nested radius: 10px card - 4px inset = 6px thumbnail radius
                                let img_rect = round_rect(Rect::from_min_size(
                                    rect.min + Vec2::new(4.0, 4.0),
                                    Vec2::new(card_w - 8.0, thumb_h - 4.0),
                                ));
                                painter.rect_filled(img_rect, CornerRadius::same(6), pal.bg);

                                if let Some(tex) =
                                    thumbs.get_or_request(&ctx, &photo.path, ThumbVariant::Grid)
                                {
                                    let tsize = tex.resolution_vec2();
                                    let scale = (img_rect.width() / tsize.x)
                                        .min(img_rect.height() / tsize.y);
                                    let draw_rect = round_rect(
                                        Rect::from_center_size(img_rect.center(), tsize * scale),
                                    );
                                    painter.image(
                                        tex.id(),
                                        draw_rect,
                                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                        Color32::WHITE,
                                    );
                                } else {
                                    draw_thumb_placeholder(painter, img_rect, photo, pal);
                                }

                                if photo.metadata_loaded {
                                    draw_card_overlays(painter, img_rect, photo, is_dirty, pal);
                                }

                                let text_clip = Rect::from_min_max(
                                    Pos2::new(rect.min.x + 8.0, img_rect.max.y + 6.0),
                                    Pos2::new(rect.max.x - 8.0, rect.max.y - 6.0),
                                );
                                let tp = painter.with_clip_rect(text_clip);
                                tp.text(
                                    text_clip.min,
                                    egui::Align2::LEFT_TOP,
                                    &photo.file_name,
                                    FontId::proportional(FONT_BODY),
                                    pal.fg,
                                );
                                if photo.metadata_loaded {
                                    let exif_line = format_exif_summary(photo);
                                    tp.text(
                                        text_clip.min + Vec2::new(0.0, 18.0),
                                        egui::Align2::LEFT_TOP,
                                        exif_line,
                                        FontId::monospace(FONT_META),
                                        pal.muted,
                                    );
                                    let loc_line = if let Some(city) = &photo.location.city {
                                        city.clone()
                                    } else if let Some(g) = &photo.geo {
                                        format!("{:.4}, {:.4}", g.lat, g.lon)
                                    } else {
                                        "—".to_string()
                                    };
                                    let loc_col = if is_dirty {
                                        pal.dirty
                                    } else if photo.geo.is_some() {
                                        pal.tagged
                                    } else {
                                        pal.muted
                                    };
                                    tp.text(
                                        text_clip.min + Vec2::new(0.0, 35.0),
                                        egui::Align2::LEFT_TOP,
                                        loc_line,
                                        FontId::proportional(FONT_META),
                                        loc_col,
                                    );
                                } else {
                                    tp.rect_filled(
                                        Rect::from_min_size(
                                            text_clip.min + Vec2::new(0.0, 22.0),
                                            Vec2::new((text_clip.width() * 0.65).max(40.0), 8.0),
                                        ),
                                        CornerRadius::same(3),
                                        pal.subtle_border,
                                    );
                                    tp.rect_filled(
                                        Rect::from_min_size(
                                            text_clip.min + Vec2::new(0.0, 38.0),
                                            Vec2::new((text_clip.width() * 0.45).max(32.0), 8.0),
                                        ),
                                        CornerRadius::same(3),
                                        pal.subtle_border,
                                    );
                                }
                            }
                        });
                    }
                });
        });

    // Desktop-style Rubber-Band / Marquee Box Selection
    let inside_grid =
        ptr_pos.is_some_and(|p| viewport_rect.shrink2(Vec2::new(14.0, 2.0)).contains(p));
    if grid_state.marquee_start.is_none()
        && primary_pressed
        && inside_grid
        && (!any_card_under_ptr || mods.alt)
    {
        grid_state.marquee_start = ptr_pos;
        grid_state.marquee_additive = mods.ctrl || mods.command;
    }

    if let Some(start) = grid_state.marquee_start {
        if primary_down {
            if let Some(cur) = ptr_pos {
                let sel_rect = Rect::from_two_pos(start, cur);
                if sel_rect.width() > 4.0 || sel_rect.height() > 4.0 {
                    let hits: Vec<PathBuf> = rendered_cards
                        .iter()
                        .filter(|(_, r)| sel_rect.intersects(*r))
                        .map(|(p, _)| p.clone())
                        .collect();
                    action.marquee_select = Some((hits, grid_state.marquee_additive));

                    let p = ui.painter_at(viewport_rect);
                    p.rect(
                        sel_rect,
                        CornerRadius::same(3),
                        Color32::from_rgba_unmultiplied(
                            pal.primary.r(),
                            pal.primary.g(),
                            pal.primary.b(),
                            38,
                        ),
                        Stroke::new(1.5, pal.primary),
                        egui::StrokeKind::Inside,
                    );
                }
            }
        } else {
            grid_state.marquee_start = None;
        }
    }

    let dirty_hovered = hovered_card
        .as_ref()
        .is_some_and(|(p, _)| dirty_paths.contains(&p.path));
    grid_state.hover_tracker.update_and_draw(
        &ctx,
        hovered_card,
        dirty_hovered,
        hover_cfg,
        modal_open || grid_state.marquee_start.is_some(),
        pal,
        txt,
    );
}

#[allow(clippy::too_many_arguments)]
fn show_virtual_table(
    ui: &mut Ui,
    photos: &[PhotoRecord],
    dirty_paths: &HashSet<PathBuf>,
    selected_paths: &HashSet<PathBuf>,
    active_path: Option<&PathBuf>,
    hovered_path: Option<&PathBuf>,
    has_copied: bool,
    hover_cfg: HoverCardConfig,
    modal_open: bool,
    grid_state: &mut GridState,
    sort_by: &mut SortBy,
    sort_desc: &mut bool,
    pal: &Palette,
    txt: &Texts,
    action: &mut GridAction,
) {
    let ctx = ui.ctx().clone();
    let row_h = 28.0;
    let mut hovered_card: Option<(&PhotoRecord, Rect)> = None;

    egui::Frame::NONE
        .fill(pal.card)
        .inner_margin(egui::Margin::symmetric(12, 6))
        .stroke(Stroke::new(1.0, pal.subtle_border))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.allocate_exact_size(Vec2::new(16.0, 20.0), Sense::hover());
                let cols = [
                    (164.0, txt.t("Файл", "File"), Some(SortBy::FileName)),
                    (48.0, txt.t("Тип", "Type"), None),
                    (74.0, txt.t("Размер", "Size"), Some(SortBy::FileSize)),
                    (124.0, txt.t("Дата", "Date"), Some(SortBy::TakenAt)),
                    (124.0, "GPS", None),
                    (120.0, txt.t("Город", "City"), Some(SortBy::City)),
                ];
                for (w, lbl, key) in cols {
                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new(w, 20.0),
                        if key.is_some() {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    );
                    let active = key.is_some_and(|k| k == *sort_by);
                    let text_col = if active || resp.hovered() {
                        pal.fg
                    } else {
                        pal.muted
                    };
                    let galley = ui.painter().layout_no_wrap(
                        lbl.to_string(),
                        FontId::proportional(FONT_META),
                        text_col,
                    );
                    let gx = rect.min.x;
                    ui.painter().galley(
                        Pos2::new(gx, rect.center().y - galley.size().y * 0.5),
                        galley.clone(),
                        text_col,
                    );
                    if active {
                        let icon_r = Rect::from_center_size(
                            Pos2::new(gx + galley.size().x + 8.0, rect.center().y),
                            Vec2::new(12.0, 12.0),
                        );
                        if *sort_desc {
                            draw_arrow_down_glyph(ui.painter(), icon_r, pal.primary);
                        } else {
                            draw_arrow_up_glyph(ui.painter(), icon_r, pal.primary);
                        }
                    }
                    if let Some(k) = key {
                        let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                        if resp.clicked() {
                            if *sort_by == k {
                                *sort_desc = !*sort_desc;
                            } else {
                                *sort_by = k;
                                *sort_desc = k.default_desc();
                            }
                            action.sort_changed = true;
                        }
                    }
                }
            });
        });

    egui::ScrollArea::vertical()
        .id_salt("grs_photo_table_scroll")
        .auto_shrink([false, false])
        .show_rows(ui, row_h, photos.len(), |ui, row_range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for idx in row_range {
                let p = &photos[idx];
                let is_active = active_path == Some(&p.path);
                let is_selected = selected_paths.contains(&p.path);
                let is_dirty = dirty_paths.contains(&p.path);
                let (rect, resp) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), row_h),
                    Sense::click_and_drag(),
                );
                let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                let is_hovered = resp.hovered() || hovered_path == Some(&p.path);
                if resp.dragged() {
                    resp.dnd_set_drag_payload(p.path.clone());
                }
                if resp.hovered() {
                    action.hovered = Some(p.path.clone());
                    hovered_card = Some((p, rect));
                }
                if resp.double_clicked() {
                    action.double_clicked = Some(p.path.clone());
                } else if resp.clicked() {
                    let mods = ui.input(|i| i.modifiers);
                    action.clicked = Some((p.path.clone(), mods.ctrl || mods.command, mods.shift));
                }
                attach_photo_context_menu(&resp, p, has_copied, txt, pal, action);

                let bg = if is_active {
                    pal.pill_active_bg
                } else if is_selected {
                    pal.card_hover
                } else if is_hovered {
                    pal.card
                } else if idx % 2 == 0 {
                    pal.bg
                } else {
                    pal.surface
                };
                let painter = ui.painter();
                painter.rect_filled(rect, CornerRadius::ZERO, bg);
                if is_active {
                    painter.rect_stroke(
                        rect,
                        CornerRadius::ZERO,
                        Stroke::new(1.5, pal.primary),
                        egui::StrokeKind::Inside,
                    );
                }

                let cy = rect.center().y;
                let dot = Pos2::new(rect.min.x + 20.0, cy);
                if is_dirty {
                    painter.circle_filled(dot, 3.8, pal.dirty);
                } else if p.geo.is_some() {
                    painter.circle_filled(dot, 3.8, pal.tagged);
                } else {
                    painter.circle_stroke(dot, 3.4, Stroke::new(1.2, pal.muted));
                }

                let mut x = rect.min.x + 34.0;
                draw_clipped_text(
                    painter,
                    x,
                    cy,
                    164.0,
                    &p.file_name,
                    FontId::proportional(FONT_META),
                    pal.fg,
                );
                x += 170.0;
                draw_clipped_text(
                    painter,
                    x,
                    cy,
                    48.0,
                    p.format.as_str(),
                    FontId::monospace(FONT_META),
                    pal.muted,
                );
                x += 54.0;
                draw_clipped_text(
                    painter,
                    x,
                    cy,
                    74.0,
                    &format_file_size(p.file_size, txt.0),
                    FontId::monospace(FONT_META),
                    pal.muted,
                );
                x += 80.0;
                let date_str = p
                    .taken_at
                    .as_deref()
                    .map(|s| format_exif_datetime(s, txt.0))
                    .unwrap_or_else(|| "—".to_string());
                draw_clipped_text(
                    painter,
                    x,
                    cy,
                    124.0,
                    &date_str,
                    FontId::monospace(FONT_META),
                    pal.muted,
                );
                x += 130.0;
                let gps_str = p
                    .geo
                    .as_ref()
                    .map(|g| format!("{:.4}, {:.4}", g.lat, g.lon))
                    .unwrap_or_else(|| "—".to_string());
                let gps_col = if is_dirty {
                    pal.dirty
                } else if p.geo.is_some() {
                    pal.tagged
                } else {
                    pal.muted
                };
                draw_clipped_text(
                    painter,
                    x,
                    cy,
                    124.0,
                    &gps_str,
                    FontId::monospace(FONT_META),
                    gps_col,
                );
                x += 130.0;
                let tail = match (&p.location.city, &p.camera.model) {
                    (Some(c), Some(m)) => format!("{c} · {m}"),
                    (Some(c), None) => c.clone(),
                    (None, Some(m)) => m.clone(),
                    (None, None) => "—".to_string(),
                };
                draw_clipped_text(
                    painter,
                    x,
                    cy,
                    (rect.max.x - x - 12.0).max(40.0),
                    &tail,
                    FontId::proportional(FONT_META),
                    pal.muted,
                );
            }
        });

    let dirty_hovered = hovered_card
        .as_ref()
        .is_some_and(|(p, _)| dirty_paths.contains(&p.path));
    grid_state.hover_tracker.update_and_draw(
        &ctx,
        hovered_card,
        dirty_hovered,
        hover_cfg,
        modal_open,
        pal,
        txt,
    );
}

fn draw_clipped_text(
    painter: &egui::Painter,
    x: f32,
    cy: f32,
    w: f32,
    text: &str,
    font: FontId,
    color: Color32,
) {
    let clip = Rect::from_min_size(Pos2::new(x, cy - 10.0), Vec2::new(w, 20.0));
    painter.with_clip_rect(clip).text(
        Pos2::new(x, cy),
        egui::Align2::LEFT_CENTER,
        text,
        font,
        color,
    );
}

fn round_rect(r: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(r.min.x.round(), r.min.y.round()),
        Pos2::new(r.max.x.round(), r.max.y.round()),
    )
}

fn draw_hover_exif_card(
    ctx: &egui::Context,
    p: &PhotoRecord,
    is_dirty: bool,
    anchor: Pos2,
    compact: bool,
    pal: &Palette,
    txt: &Texts,
) {
    let card_w = if compact { 288.0 } else { 336.0 };
    let screen = ctx.content_rect().shrink(8.0);
    let est_h = if compact { 148.0 } else { 312.0 };
    let mut x = anchor.x + 16.0;
    let mut y = anchor.y + 18.0;
    if x + card_w > screen.max.x {
        x = (anchor.x - card_w - 12.0).max(screen.min.x);
    }
    if y + est_h > screen.max.y {
        y = (anchor.y - est_h - 12.0).max(screen.min.y);
    }

    let shadow = if pal.dark {
        egui::epaint::Shadow::NONE
    } else {
        egui::epaint::Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(22),
        }
    };

    egui::Area::new(Id::unique("grs_hover_exif_card"))
        .order(Order::Tooltip)
        .interactable(false)
        .fixed_pos(Pos2::new(x, y))
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(pal.overlay_bg)
                .stroke(Stroke::new(1.0, pal.overlay_border))
                .corner_radius(CornerRadius::same(8))
                .shadow(shadow)
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(card_w - 24.0);
                    ui.spacing_mut().item_spacing.y = 4.0;

                    // Header row: filename + quiet format tag
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (bg, fg) = format_badge_colors(
                                p.format.is_video(),
                                p.format.is_raw(),
                                p.format.is_png(),
                                pal,
                            );
                            egui::Frame::NONE
                                .fill(bg)
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(egui::Margin::symmetric(5, 1))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(p.format.as_str())
                                            .font(FontId::monospace(FONT_META))
                                            .color(fg),
                                    );
                                });
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&p.file_name)
                                                .size(FONT_BODY)
                                                .strong()
                                                .color(pal.overlay_fg),
                                        )
                                        .truncate(),
                                    );
                                },
                            );
                        });
                    });

                    ui.separator();

                    let key_w = if compact { 108.0 } else { 148.0 };
                    let row = |ui: &mut Ui, label: &str, value: &str, val_col: Color32, mono: bool| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.add_sized(
                                [key_w, 16.0],
                                egui::Label::new(
                                    RichText::new(label).size(FONT_META).color(pal.muted),
                                ),
                            );
                            let rt = if mono {
                                RichText::new(value)
                                    .font(FontId::monospace(FONT_META))
                                    .color(val_col)
                            } else {
                                RichText::new(value).size(FONT_META).color(val_col)
                            };
                            ui.add(egui::Label::new(rt).truncate());
                        });
                    };

                    let taken = p
                        .taken_at
                        .as_deref()
                        .map(|s| format_exif_datetime(s, txt.0))
                        .unwrap_or_else(|| "—".to_string());
                    let aperture = p
                        .camera
                        .aperture
                        .map(|f| format!("f/{f:.1}"))
                        .unwrap_or_else(|| "—".to_string());
                    let focal = match (p.camera.focal_length_mm, p.camera.focal_length_35mm) {
                        (Some(fl), Some(f35)) if (fl - f35).abs() > 1.0 => {
                            format!("{fl:.1} {} ({f35:.0})", txt.t("мм", "mm"))
                        }
                        (Some(fl), _) => format!("{fl:.1} {}", txt.t("мм", "mm")),
                        _ => "—".to_string(),
                    };
                    let shutter = p
                        .camera
                        .shutter
                        .as_deref()
                        .map(|s| format_shutter_display(s, txt.0))
                        .unwrap_or_else(|| "—".to_string());
                    let iso = p
                        .camera
                        .iso
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "—".to_string());
                    let dims = p
                        .camera
                        .effective_dimensions()
                        .map(|(w, h)| format!("{w} × {h}"))
                        .unwrap_or_else(|| "—".to_string());
                    let mp = p
                        .camera
                        .megapixels()
                        .map(|m| format!("{m:.1} {}", txt.t("МП", "MP")))
                        .unwrap_or_else(|| "—".to_string());
                    let file_size = format_file_size(p.file_size, txt.0);
                    let created = format_unix_ns(
                        p.ctime_ns
                            .filter(|&v| v > 0)
                            .or_else(|| (p.mtime_ns > 0).then_some(p.mtime_ns)),
                        txt.0,
                    );
                    let make = p.camera.make.as_deref().unwrap_or("—");
                    let model = p.camera.model.as_deref().unwrap_or("—");

                    row(ui, txt.t("Дата съёмки", "Date taken"), &taken, pal.overlay_fg, true);
                    if compact {
                        let exp = format!("{aperture} · {shutter} · ISO {iso}");
                        row(ui, txt.t("Экспозиция", "Exposure"), &exp, pal.overlay_fg, true);
                        row(ui, txt.t("Размер файла", "File size"), &file_size, pal.overlay_fg, true);
                    } else {
                        row(ui, txt.t("Диафрагма", "Aperture"), &aperture, pal.overlay_fg, true);
                        row(ui, txt.t("Фокусное расстояние", "Focal length"), &focal, pal.overlay_fg, true);
                        row(ui, txt.t("Выдержка", "Shutter speed"), &shutter, pal.overlay_fg, true);
                        row(ui, "ISO", &iso, pal.overlay_fg, true);
                        row(ui, txt.t("Размер изображения", "Dimensions"), &dims, pal.overlay_fg, true);
                        row(ui, txt.t("Размер файла", "File size"), &file_size, pal.overlay_fg, true);
                        row(ui, txt.t("Дата создания файла", "File created"), &created, pal.overlay_fg, true);
                        row(ui, txt.t("Разрешение (МП)", "Resolution (MP)"), &mp, pal.overlay_fg, true);
                        row(ui, txt.t("Производство", "Make"), make, pal.overlay_fg, false);
                        row(ui, txt.t("Модель", "Model"), model, pal.overlay_fg, false);
                    }

                    ui.separator();

                    let (dot_col, gps_text) = if is_dirty {
                        if let Some(g) = &p.geo {
                            let c = p.location.city.as_deref().unwrap_or("");
                            let txt_v = if c.is_empty() {
                                format!("{:.5}, {:.5}", g.lat, g.lon)
                            } else {
                                format!("{c} · {:.4}, {:.4}", g.lat, g.lon)
                            };
                            (pal.dirty, txt_v)
                        } else {
                            (pal.dirty, txt.t("Изменено (GPS удалён)", "Modified (GPS cleared)").to_string())
                        }
                    } else if let Some(g) = &p.geo {
                        let c = p.location.city.as_deref().unwrap_or("");
                        let txt_v = if c.is_empty() {
                            format!("{:.5}, {:.5}", g.lat, g.lon)
                        } else {
                            format!("{c} · {:.4}, {:.4}", g.lat, g.lon)
                        };
                        (pal.tagged, txt_v)
                    } else {
                        (pal.muted, txt.t("Координаты не заданы", "No GPS coordinates").to_string())
                    };

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (dr, _) = ui.allocate_exact_size(Vec2::new(10.0, 14.0), Sense::hover());
                        if dot_col == pal.muted {
                            ui.painter()
                                .circle_stroke(dr.center(), 3.2, Stroke::new(1.2, dot_col));
                        } else {
                            ui.painter().circle_filled(dr.center(), 3.5, dot_col);
                        }
                        ui.add(
                            egui::Label::new(
                                RichText::new(gps_text)
                                    .font(FontId::monospace(FONT_META))
                                    .color(dot_col),
                            )
                            .truncate(),
                        );
                    });
                });
        });
}

fn format_shutter_display(raw: &str, locale: Locale) -> String {
    let trimmed = raw.trim().trim_end_matches('s').trim_end_matches('с').trim();
    if trimmed.is_empty() {
        return "—".to_string();
    }
    match locale {
        Locale::Ru => format!("{trimmed} с"),
        Locale::En => format!("{trimmed} s"),
    }
}

fn format_exif_datetime(raw: &str, locale: Locale) -> String {
    let s = raw.trim();
    // Handle `YYYY:MM:DD HH:MM:SS` or `YYYY-MM-DDTHH:MM:SS`
    if s.len() >= 19 && s.is_ascii() {
        let bytes = s.as_bytes();
        let y = &s[0..4];
        let mo = &s[5..7];
        let d = &s[8..10];
        let hms = &s[11..19];
        if bytes[4] == b':' || bytes[4] == b'-' {
            return match locale {
                Locale::Ru => format!("{d}.{mo}.{y} {hms}"),
                Locale::En => format!("{y}-{mo}-{d} {hms}"),
            };
        }
    }
    s.to_string()
}

fn format_unix_ns(ns: Option<i64>, locale: Locale) -> String {
    let Some(v) = ns else {
        return "—".to_string();
    };
    let secs = v.div_euclid(1_000_000_000);
    let nsecs = v.rem_euclid(1_000_000_000) as u32;
    let Some(dt_utc) = DateTime::from_timestamp(secs, nsecs) else {
        return "—".to_string();
    };
    let dt_local: DateTime<Local> = dt_utc.into();
    match locale {
        Locale::Ru => dt_local.format("%d.%m.%Y %H:%M:%S").to_string(),
        Locale::En => dt_local.format("%Y-%m-%d %H:%M:%S").to_string(),
    }
}

pub fn format_file_size(bytes: u64, locale: Locale) -> String {
    if bytes < 1024 {
        return format!("{bytes} {}", locale.pick("Б", "B"));
    }
    let kb = bytes / 1024;
    if kb < 10_240 {
        let kb_str = format_thousands(kb);
        return format!("{kb_str} {}", locale.pick("КБ", "KB"));
    }
    let mb = bytes as f64 / 1_048_576.0;
    format!("{mb:.1} {}", locale.pick("МБ", "MB"))
}

fn format_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

pub fn format_exif_summary(p: &PhotoRecord) -> String {
    let mut parts = Vec::new();
    if let Some(fl) = p.camera.focal_length_mm {
        parts.push(format!("{:.0}mm", fl));
    }
    if let Some(ap) = p.camera.aperture {
        parts.push(format!("f/{:.1}", ap));
    }
    if let Some(sh) = &p.camera.shutter {
        let s = sh.trim().trim_end_matches('s').trim();
        parts.push(format!("{s}s"));
    }
    if let Some(iso) = p.camera.iso {
        parts.push(format!("ISO{iso}"));
    }
    if parts.is_empty() {
        format!("{:.1} MB", p.file_size as f64 / 1_048_576.0)
    } else {
        parts.join(" · ")
    }
}
