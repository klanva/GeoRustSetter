use std::collections::HashSet;
use std::path::PathBuf;

use egui::{
    Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, Response, RichText, Sense, Stroke, Ui,
    Vec2,
};
use grs_core::PhotoRecord;
use grs_thumb::ThumbVariant;

use crate::i18n::Texts;
use crate::theme::{
    draw_badge, draw_star_glyph, format_badge_colors, paint_brand_mark, segmented_button,
    segmented_frame, Palette,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortBy {
    FileName,
    #[default]
    TakenAt,
    FileSize,
    City,
    Rating,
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

#[derive(Default)]
pub struct GridState {
    pub marquee_start: Option<Pos2>,
    pub marquee_additive: bool,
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
}

/// Full-height Grid / Table browser (used in `GridSplit` 3-column workbench mode).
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

    // Clean 2-row filter & view header bar
    egui::Frame::NONE
        .fill(pal.surface)
        .inner_margin(egui::Margin::symmetric(10, 6))
        .stroke(Stroke::new(1.0, pal.subtle_border))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                draw_filter_strips(ui, dirty_paths, gps_filter, format_filter, pal, txt);
            });

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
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

                draw_count_chip(ui, photos.len(), total_unfiltered, pal);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    draw_sort_controls(ui, "grs_grid_sort", sort_by, sort_desc, pal, txt);
                });
            });
        });

    if photos.is_empty() {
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
                pal,
                txt,
                &mut action,
            );
        }
    }

    action
}

/// Lightroom Classic / HoudahGeo style horizontal bottom Filmstrip (used in `MapFilmstrip` mode).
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

    // Slim 1-row Filmstrip header bar (with clean top breathing room below map bar)
    egui::Frame::NONE
        .fill(pal.surface)
        .inner_margin(egui::Margin {
            left: 10,
            right: 10,
            top: 6,
            bottom: 5,
        })
        .stroke(Stroke::new(1.0, pal.subtle_border))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                draw_filter_strips(ui, dirty_paths, gps_filter, format_filter, pal, txt);
                draw_count_chip(ui, photos.len(), total_unfiltered, pal);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    draw_sort_controls(ui, "grs_strip_sort", sort_by, sort_desc, pal, txt);
                });
            });
        });

    if photos.is_empty() {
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
                    .size(12.0)
                    .color(pal.muted),
                );
                if total_unfiltered == 0 {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(txt.t("Открыть папку…", "Open Folder…"))
                                    .size(11.5)
                                    .strong()
                                    .color(pal.cta_fg),
                            )
                            .fill(pal.cta_bg)
                            .min_size(Vec2::new(0.0, 26.0)),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        action.open_folder = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(txt.t("Файлы…", "Files…")).size(11.5),
                            )
                            .min_size(Vec2::new(0.0, 26.0)),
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
    let card_w = 146.0_f32;
    let card_h = 116.0_f32;
    let thumb_h = 78.0_f32;

    egui::Frame::NONE
        .fill(pal.bg)
        .inner_margin(egui::Margin {
            left: 10,
            right: 10,
            top: 7,
            bottom: 8,
        })
        .show(ui, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("grs_filmstrip_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for photo in photos {
                            let (rect, resp) = ui.allocate_exact_size(
                                Vec2::new(card_w, card_h),
                                Sense::click_and_drag(),
                            );
                            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);

                            let is_active = active_path == Some(&photo.path);
                            let is_selected = selected_paths.contains(&photo.path);
                            let is_hovered = resp.hovered() || hovered_path == Some(&photo.path);
                            let is_dirty = dirty_paths.contains(&photo.path);

                            resp.dnd_set_drag_payload(photo.path.clone());
                            if resp.hovered() {
                                action.hovered = Some(photo.path.clone());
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

                            let img_rect = Rect::from_min_size(
                                rect.min + Vec2::new(4.0, 4.0),
                                Vec2::new(card_w - 8.0, thumb_h - 4.0),
                            );
                            painter.rect_filled(img_rect, CornerRadius::same(4), pal.bg);

                            if let Some(tex) =
                                thumbs.get_or_request(&ctx, &photo.path, ThumbVariant::Grid)
                            {
                                let tsize = tex.resolution_vec2();
                                let scale =
                                    (img_rect.width() / tsize.x).min(img_rect.height() / tsize.y);
                                let draw_rect =
                                    Rect::from_center_size(img_rect.center(), tsize * scale);
                                painter.image(
                                    tex.id(),
                                    draw_rect,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            } else {
                                painter.text(
                                    img_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    photo.format.as_str(),
                                    FontId::monospace(10.5),
                                    pal.muted,
                                );
                            }

                            draw_card_overlays(painter, img_rect, photo, is_dirty, pal);

                            // Compact 2-line footer (filename + city/coords)
                            let text_clip = Rect::from_min_max(
                                Pos2::new(rect.min.x + 6.0, img_rect.max.y + 4.0),
                                Pos2::new(rect.max.x - 6.0, rect.max.y - 3.0),
                            );
                            let tp = painter.with_clip_rect(text_clip);
                            tp.text(
                                text_clip.min,
                                egui::Align2::LEFT_TOP,
                                &photo.file_name,
                                FontId::proportional(11.0),
                                pal.fg,
                            );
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
                                text_clip.min + Vec2::new(0.0, 15.0),
                                egui::Align2::LEFT_TOP,
                                loc_line,
                                FontId::proportional(10.0),
                                loc_col,
                            );
                        }
                    });
                });
        });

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
            if !dirty_paths.is_empty() || *gps_filter == GpsQuickFilter::Dirty {
                let lbl = format!("{} ({})", txt.t("Изм.", "Dirty"), dirty_paths.len());
                if segmented_button(ui, *gps_filter == GpsQuickFilter::Dirty, &lbl, pal).clicked() {
                    *gps_filter = GpsQuickFilter::Dirty;
                }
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

fn draw_count_chip(ui: &mut Ui, shown: usize, total: usize, pal: &Palette) {
    egui::Frame::NONE
        .fill(pal.pill_bg)
        .corner_radius(CornerRadius::same(5))
        .stroke(Stroke::new(1.0, pal.subtle_border))
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!("{shown} / {total}"))
                    .font(FontId::monospace(10.5))
                    .color(pal.muted),
            );
        });
}

fn draw_sort_controls(
    ui: &mut Ui,
    id: &str,
    sort_by: &mut SortBy,
    sort_desc: &mut bool,
    pal: &Palette,
    txt: &Texts,
) {
    ui.spacing_mut().item_spacing.x = 4.0;
    let dir_txt = if *sort_desc { "↓" } else { "↑" };
    let (dir_rect, dir_resp) = ui.allocate_exact_size(Vec2::new(24.0, 24.0), Sense::click());
    let dir_resp = dir_resp
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(txt.t("Порядок сортировки", "Toggle sort order"));
    ui.painter().rect(
        dir_rect,
        CornerRadius::same(5),
        if dir_resp.hovered() { pal.card_hover } else { pal.card },
        Stroke::new(1.0, pal.border),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        dir_rect.center(),
        egui::Align2::CENTER_CENTER,
        dir_txt,
        FontId::proportional(12.0),
        pal.fg,
    );
    if dir_resp.clicked() {
        *sort_desc = !*sort_desc;
    }

    let sort_label = match *sort_by {
        SortBy::FileName => txt.t("Имя", "Name"),
        SortBy::TakenAt => txt.t("Дата", "Date"),
        SortBy::FileSize => txt.t("Размер", "Size"),
        SortBy::City => txt.t("Город", "City"),
        SortBy::Rating => txt.t("Рейтинг", "Rating"),
    };
    egui::ComboBox::from_id_salt(id)
        .selected_text(RichText::new(sort_label).size(11.5))
        .width(72.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(sort_by, SortBy::TakenAt, txt.t("Дата съёмки", "Date Taken"));
            ui.selectable_value(sort_by, SortBy::FileName, txt.t("Имя файла", "Filename"));
            ui.selectable_value(sort_by, SortBy::FileSize, txt.t("Размер", "Size"));
            ui.selectable_value(sort_by, SortBy::City, txt.t("Город", "City"));
            ui.selectable_value(sort_by, SortBy::Rating, txt.t("Рейтинг", "Rating"));
        });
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
        ui.set_min_width(196.0);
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

    // Quiet format badge (top-right)
    let fmt_str = photo.format.as_str();
    let (pill_bg, pill_fg) = format_badge_colors(
        photo.format.is_video(),
        photo.format.is_raw(),
        photo.format.is_png(),
        pal,
    );
    let est_w = (fmt_str.len() as f32) * 6.0 + 10.0;
    draw_badge(
        painter,
        Pos2::new(img_rect.max.x - est_w - 4.0, img_rect.min.y + 4.0),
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
                    ui.add_space(10.0);
                    if total_unfiltered > 0 {
                        ui.label(
                            RichText::new(txt.t(
                                "По текущим фильтрам кадры не найдены",
                                "No photos match the current filters",
                            ))
                            .size(14.5)
                            .strong()
                            .color(pal.fg),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(txt.t(
                                "Сбросьте фильтр GPS, формата или поиска, чтобы снова увидеть папку",
                                "Reset GPS, format, or search filters to view all folder items",
                            ))
                            .size(12.0)
                            .color(pal.muted),
                        );
                    } else {
                        ui.label(
                            RichText::new(txt.t(
                                "Откройте папку с фото или видео",
                                "Open a photo or video folder",
                            ))
                            .size(15.0)
                            .strong()
                            .color(pal.fg),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(txt.t(
                                "Поддерживаются JPEG, PNG, MP4/MOV и RAW (DNG, CR2, CR3, NEF, ARW, RAF).\nМожно просто перетащить папку, файлы или .GPX трек в это окно.",
                                "Supports JPEG, PNG, MP4/MOV, and RAW (DNG, CR2, CR3, NEF, ARW, RAF).\nDrag & drop a folder, files, or a .GPX track onto this window.",
                            ))
                            .size(12.0)
                            .color(pal.muted),
                        );
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            let primary_btn = egui::Button::new(
                                RichText::new(txt.t("Открыть папку…", "Open Folder…"))
                                    .size(12.5)
                                    .strong()
                                    .color(pal.cta_fg),
                            )
                            .fill(pal.cta_bg)
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(140.0, 32.0));
                            if ui
                                .add(primary_btn)
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                action.open_folder = true;
                            }
                            let secondary_btn = egui::Button::new(
                                RichText::new(txt.t("Выбрать файлы…", "Select Files…"))
                                    .size(12.5)
                                    .color(pal.fg),
                            )
                            .fill(pal.card)
                            .stroke(Stroke::new(1.0, pal.border))
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(140.0, 32.0));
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
    let avail_w = (ui.available_width() - pad * 2.0 - 16.0).max(160.0);
    let cols = (((avail_w + gap) / (196.0 + gap)).floor() as usize).clamp(1, 6);
    action.grid_cols = cols;
    let card_w = ((avail_w - gap * (cols.saturating_sub(1) as f32)) / (cols as f32))
        .floor()
        .max(110.0);
    let thumb_h = (card_w * 0.65).round();
    let card_h = thumb_h + 62.0;
    let total_rows = photos.len().div_ceil(cols);

    let mut rendered_cards: Vec<(PathBuf, Rect)> = Vec::new();
    let mut any_card_under_ptr = false;
    let (ptr_pos, primary_pressed, primary_down, mods) = ui.input(|i| {
        (
            i.pointer.interact_pos().or_else(|| i.pointer.hover_pos()),
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.modifiers,
        )
    });

    egui::ScrollArea::vertical()
        .id_salt("grs_photo_grid_scroll")
        .auto_shrink([false, false])
        .show_rows(ui, card_h + gap, total_rows, |ui, row_range| {
            ui.add_space(pad);
            for row in row_range {
                ui.horizontal(|ui| {
                    ui.add_space(pad);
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
                        let is_hovered = resp.hovered() || hovered_path == Some(&photo.path);
                        let is_dirty = dirty_paths.contains(&photo.path);

                        if grid_state.marquee_start.is_none() {
                            resp.dnd_set_drag_payload(photo.path.clone());
                        }
                        if resp.hovered() {
                            action.hovered = Some(photo.path.clone());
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
                        attach_photo_context_menu(&resp, photo, has_copied, txt, pal, action);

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
                        let img_rect = Rect::from_min_size(
                            rect.min + Vec2::new(4.0, 4.0),
                            Vec2::new(card_w - 8.0, thumb_h - 4.0),
                        );
                        painter.rect_filled(img_rect, CornerRadius::same(6), pal.bg);

                        if let Some(tex) =
                            thumbs.get_or_request(&ctx, &photo.path, ThumbVariant::Grid)
                        {
                            let tsize = tex.resolution_vec2();
                            let scale =
                                (img_rect.width() / tsize.x).min(img_rect.height() / tsize.y);
                            let draw_rect =
                                Rect::from_center_size(img_rect.center(), tsize * scale);
                            painter.image(
                                tex.id(),
                                draw_rect,
                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        } else {
                            painter.text(
                                img_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                photo.format.as_str(),
                                FontId::monospace(11.0),
                                pal.muted,
                            );
                        }

                        draw_card_overlays(painter, img_rect, photo, is_dirty, pal);

                        let text_clip = Rect::from_min_max(
                            Pos2::new(rect.min.x + 8.0, img_rect.max.y + 6.0),
                            Pos2::new(rect.max.x - 8.0, rect.max.y - 5.0),
                        );
                        let tp = painter.with_clip_rect(text_clip);
                        tp.text(
                            text_clip.min,
                            egui::Align2::LEFT_TOP,
                            &photo.file_name,
                            FontId::proportional(12.0),
                            pal.fg,
                        );
                        let exif_line = format_exif_summary(photo);
                        tp.text(
                            text_clip.min + Vec2::new(0.0, 17.5),
                            egui::Align2::LEFT_TOP,
                            exif_line,
                            FontId::monospace(9.5),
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
                            text_clip.min + Vec2::new(0.0, 34.0),
                            egui::Align2::LEFT_TOP,
                            loc_line,
                            FontId::proportional(11.0),
                            loc_col,
                        );
                    }
                });
                ui.add_space(gap);
            }
        });

    // Desktop-style Rubber-Band / Marquee Box Selection!
    // Drag from any empty space (margin/gap/below rows) or hold Alt anywhere to draw a selection box.
    let inside_grid = ptr_pos.is_some_and(|p| viewport_rect.shrink2(Vec2::new(14.0, 2.0)).contains(p));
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
    pal: &Palette,
    txt: &Texts,
    action: &mut GridAction,
) {
    let row_h = 28.0;
    egui::Frame::NONE
        .fill(pal.card)
        .inner_margin(egui::Margin::symmetric(10, 5))
        .stroke(Stroke::new(1.0, pal.subtle_border))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_sized(
                    [20.0, 18.0],
                    egui::Label::new(RichText::new("●").size(10.0).color(pal.muted)),
                );
                ui.add_sized(
                    [160.0, 18.0],
                    egui::Label::new(
                        RichText::new(txt.t("Файл", "File"))
                            .size(11.0)
                            .strong()
                            .color(pal.fg),
                    ),
                );
                ui.add_sized(
                    [44.0, 18.0],
                    egui::Label::new(
                        RichText::new(txt.t("Тип", "Type"))
                            .size(11.0)
                            .strong()
                            .color(pal.fg),
                    ),
                );
                ui.add_sized(
                    [126.0, 18.0],
                    egui::Label::new(RichText::new("GPS").size(11.0).strong().color(pal.fg)),
                );
                ui.label(
                    RichText::new(txt.t("Город / Камера", "City / Camera"))
                        .size(11.0)
                        .strong()
                        .color(pal.fg),
                );
            });
        });

    egui::ScrollArea::vertical()
        .id_salt("grs_photo_table_scroll")
        .auto_shrink([false, false])
        .show_rows(ui, row_h, photos.len(), |ui, row_range| {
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
                resp.dnd_set_drag_payload(p.path.clone());
                if resp.hovered() {
                    action.hovered = Some(p.path.clone());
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
                let dot = Pos2::new(rect.min.x + 18.0, cy);
                if is_dirty {
                    painter.circle_filled(dot, 4.0, pal.dirty);
                } else if p.geo.is_some() {
                    painter.circle_filled(dot, 4.0, pal.tagged);
                } else {
                    painter.circle_stroke(dot, 3.5, Stroke::new(1.2, pal.muted));
                }

                let mut x = rect.min.x + 34.0;
                draw_clipped_text(
                    painter,
                    x,
                    cy,
                    156.0,
                    &p.file_name,
                    FontId::proportional(11.5),
                    pal.fg,
                );
                x += 164.0;
                draw_clipped_text(
                    painter,
                    x,
                    cy,
                    42.0,
                    p.format.as_str(),
                    FontId::monospace(10.5),
                    pal.muted,
                );
                x += 48.0;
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
                    FontId::monospace(10.5),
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
                    (rect.max.x - x - 10.0).max(40.0),
                    &tail,
                    FontId::proportional(11.0),
                    pal.muted,
                );
            }
        });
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

pub fn format_exif_summary(p: &PhotoRecord) -> String {
    let mut parts = Vec::new();
    if let Some(fl) = p.camera.focal_length_mm {
        parts.push(format!("{:.0}mm", fl));
    }
    if let Some(ap) = p.camera.aperture {
        parts.push(format!("f/{:.1}", ap));
    }
    if let Some(sh) = &p.camera.shutter {
        let s = sh.trim();
        if s.ends_with('s') {
            parts.push(s.to_string());
        } else {
            parts.push(format!("{s}s"));
        }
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
