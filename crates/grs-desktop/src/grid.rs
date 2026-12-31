use std::collections::HashSet;
use std::path::PathBuf;

use egui::{Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};
use grs_core::PhotoRecord;
use grs_thumb::ThumbVariant;

use crate::i18n::Texts;
use crate::theme::Palette;
use crate::thumbs::ThumbTextureManager;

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

#[derive(Default)]
pub struct GridAction {
    pub clicked: Option<(PathBuf, bool, bool)>, // (path, ctrl, shift)
    pub double_clicked: Option<PathBuf>,
    pub hovered: Option<PathBuf>,
}

#[allow(clippy::too_many_arguments)]
pub fn show_photo_browser(
    ui: &mut Ui,
    photos: &[PhotoRecord],
    total_unfiltered: usize,
    dirty_paths: &HashSet<PathBuf>,
    selected_paths: &HashSet<PathBuf>,
    active_path: Option<&PathBuf>,
    hovered_path: Option<&PathBuf>,
    view_mode: ViewMode,
    sort_by: &mut SortBy,
    sort_desc: &mut bool,
    thumbs: &mut ThumbTextureManager,
    pal: &Palette,
    txt: &Texts,
) -> GridAction {
    let mut action = GridAction::default();

    // Header strip with clear spacing (never colliding!)
    egui::Frame::NONE
        .fill(pal.surface)
        .inner_margin(egui::Margin::symmetric(10, 5))
        .stroke(Stroke::new(1.0, pal.border))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(
                    RichText::new(format!(
                        "{}: {} / {}",
                        txt.t("Показано", "Showing"),
                        photos.len(),
                        total_unfiltered
                    ))
                    .size(11.5)
                    .strong()
                    .color(pal.fg),
                );
                let tagged = photos.iter().filter(|p| p.geo.is_some()).count();
                ui.label(
                    RichText::new(format!("● {} GPS", tagged))
                        .size(11.5)
                        .color(pal.tagged),
                );
                if !dirty_paths.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "● {} {}",
                            dirty_paths.len(),
                            txt.t("изм.", "dirty")
                        ))
                        .size(11.5)
                        .color(pal.dirty),
                    );
                }
                ui.separator();
                ui.label(
                    RichText::new(txt.t("Сортировка:", "Sort:"))
                        .size(11.5)
                        .color(pal.muted),
                );
                let sort_label = match *sort_by {
                    SortBy::FileName => txt.t("Имя файла", "Filename"),
                    SortBy::TakenAt => txt.t("Дата съёмки", "Date Taken"),
                    SortBy::FileSize => txt.t("Размер", "Size"),
                    SortBy::City => txt.t("Город", "City"),
                    SortBy::Rating => txt.t("Рейтинг", "Rating"),
                };
                egui::ComboBox::from_id_salt("grs_sort_by")
                    .selected_text(RichText::new(sort_label).size(11.5))
                    .width(108.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            sort_by,
                            SortBy::TakenAt,
                            txt.t("Дата съёмки", "Date Taken"),
                        );
                        ui.selectable_value(
                            sort_by,
                            SortBy::FileName,
                            txt.t("Имя файла", "Filename"),
                        );
                        ui.selectable_value(sort_by, SortBy::FileSize, txt.t("Размер", "Size"));
                        ui.selectable_value(sort_by, SortBy::City, txt.t("Город", "City"));
                        ui.selectable_value(sort_by, SortBy::Rating, txt.t("Рейтинг", "Rating"));
                    });
                let dir_txt = if *sort_desc { "▼" } else { "▲" };
                if ui.small_button(dir_txt).clicked() {
                    *sort_desc = !*sort_desc;
                }
            });
        });

    if photos.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.label(
                    RichText::new(txt.t(
                        "Откройте папку или выберите файлы (JPEG, PNG, MP4, RAW)",
                        "Open a folder or select files (JPEG, PNG, MP4, RAW)",
                    ))
                    .size(15.0)
                    .color(pal.muted),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(txt.t(
                        "Можно просто перетащить папку, фотографии или .GPX трек прямо в это окно",
                        "Or drag & drop a folder, photos, videos, or a .GPX track onto this window",
                    ))
                    .size(12.0)
                    .color(pal.muted),
                );
            });
        });
        return action;
    }

    match view_mode {
        ViewMode::Grid => show_virtual_grid(
            ui,
            photos,
            dirty_paths,
            selected_paths,
            active_path,
            hovered_path,
            thumbs,
            pal,
            &mut action,
        ),
        ViewMode::Table => show_virtual_table(
            ui,
            photos,
            dirty_paths,
            selected_paths,
            active_path,
            hovered_path,
            pal,
            txt,
            &mut action,
        ),
    }

    action
}

#[allow(clippy::too_many_arguments)]
fn show_virtual_grid(
    ui: &mut Ui,
    photos: &[PhotoRecord],
    dirty_paths: &HashSet<PathBuf>,
    selected_paths: &HashSet<PathBuf>,
    active_path: Option<&PathBuf>,
    hovered_path: Option<&PathBuf>,
    thumbs: &mut ThumbTextureManager,
    pal: &Palette,
    action: &mut GridAction,
) {
    let ctx = ui.ctx().clone();
    let gap = 8.0_f32;
    let pad = 8.0_f32;
    let avail_w = (ui.available_width() - pad * 2.0 - 12.0).max(180.0);
    let cols = ((avail_w / 186.0).floor() as usize).clamp(2, 6);
    let card_w = ((avail_w - gap * (cols.saturating_sub(1) as f32)) / (cols as f32)).max(130.0);
    let thumb_h = (card_w * 0.66).round();
    let card_h = thumb_h + 56.0;
    let total_rows = photos.len().div_ceil(cols);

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
                            action.clicked =
                                Some((photo.path.clone(), mods.ctrl || mods.command, mods.shift));
                        }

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
                            Stroke::new(1.2, pal.primary)
                        } else {
                            Stroke::new(1.0, pal.border)
                        };
                        painter.rect(
                            rect,
                            CornerRadius::same(6),
                            bg,
                            border,
                            egui::StrokeKind::Inside,
                        );

                        // Thumbnail image rect
                        let img_rect = Rect::from_min_size(
                            rect.min + Vec2::new(3.0, 3.0),
                            Vec2::new(card_w - 6.0, thumb_h - 3.0),
                        );
                        painter.rect_filled(img_rect, CornerRadius::same(4), pal.bg);

                        if let Some(tex) =
                            thumbs.get_or_request(&ctx, &photo.path, ThumbVariant::Grid)
                        {
                            let tsize = tex.resolution_vec2();
                            let scale =
                                (img_rect.width() / tsize.x).min(img_rect.height() / tsize.y);
                            let draw_sz = tsize * scale;
                            let draw_rect = Rect::from_center_size(img_rect.center(), draw_sz);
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

                        // Glowing GPS status dot (top-left of thumb, GeoSetter-style!)
                        let dot_pos = img_rect.min + Vec2::new(11.0, 11.0);
                        painter.circle_filled(
                            dot_pos,
                            7.0,
                            Color32::from_rgba_unmultiplied(15, 15, 18, 175),
                        );
                        if is_dirty {
                            painter.circle_filled(dot_pos, 4.5, pal.dirty);
                        } else if photo.geo.is_some() {
                            painter.circle_filled(dot_pos, 4.5, pal.tagged);
                        } else {
                            painter.circle_stroke(
                                dot_pos,
                                4.0,
                                Stroke::new(1.4, Color32::from_rgb(160, 160, 170)),
                            );
                        }

                        // Format pill (top-right)
                        let fmt_str = photo.format.as_str();
                        let fmt_galley = painter.layout_no_wrap(
                            fmt_str.to_string(),
                            FontId::monospace(9.5),
                            Color32::WHITE,
                        );
                        let pill_sz = fmt_galley.size() + Vec2::new(8.0, 3.0);
                        let pill_rect = Rect::from_min_size(
                            Pos2::new(img_rect.max.x - pill_sz.x - 4.0, img_rect.min.y + 4.0),
                            pill_sz,
                        );
                        let pill_bg = if photo.format.is_video() {
                            Color32::from_rgba_unmultiplied(14, 165, 233, 210)
                        } else if photo.format.is_raw() {
                            Color32::from_rgba_unmultiplied(180, 83, 9, 210)
                        } else {
                            Color32::from_rgba_unmultiplied(24, 24, 27, 200)
                        };
                        painter.rect_filled(pill_rect, CornerRadius::same(3), pill_bg);
                        painter.galley(
                            pill_rect.min + Vec2::new(4.0, 1.5),
                            fmt_galley,
                            Color32::WHITE,
                        );

                        // Text metadata below thumbnail (clipped to card width)
                        let text_clip = Rect::from_min_max(
                            Pos2::new(rect.min.x + 6.0, img_rect.max.y + 3.0),
                            Pos2::new(rect.max.x - 6.0, rect.max.y - 4.0),
                        );
                        let tp = painter.with_clip_rect(text_clip);
                        tp.text(
                            text_clip.min,
                            egui::Align2::LEFT_TOP,
                            &photo.file_name,
                            FontId::proportional(11.5),
                            pal.fg,
                        );
                        let exif_line = format_exif_summary(photo);
                        tp.text(
                            text_clip.min + Vec2::new(0.0, 16.0),
                            egui::Align2::LEFT_TOP,
                            exif_line,
                            FontId::monospace(10.0),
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
                            text_clip.min + Vec2::new(0.0, 31.0),
                            egui::Align2::LEFT_TOP,
                            loc_line,
                            FontId::proportional(10.5),
                            loc_col,
                        );
                    }
                });
                ui.add_space(gap);
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn show_virtual_table(
    ui: &mut Ui,
    photos: &[PhotoRecord],
    dirty_paths: &HashSet<PathBuf>,
    selected_paths: &HashSet<PathBuf>,
    active_path: Option<&PathBuf>,
    hovered_path: Option<&PathBuf>,
    pal: &Palette,
    txt: &Texts,
    action: &mut GridAction,
) {
    let row_h = 26.0;
    egui::Frame::NONE
        .fill(pal.card)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_sized(
                    [22.0, 18.0],
                    egui::Label::new(RichText::new("●").size(10.0).color(pal.muted)),
                );
                ui.add_sized(
                    [185.0, 18.0],
                    egui::Label::new(
                        RichText::new(txt.t("Файл", "File"))
                            .size(11.0)
                            .strong()
                            .color(pal.fg),
                    ),
                );
                ui.add_sized(
                    [46.0, 18.0],
                    egui::Label::new(
                        RichText::new(txt.t("Тип", "Type"))
                            .size(11.0)
                            .strong()
                            .color(pal.fg),
                    ),
                );
                ui.add_sized(
                    [132.0, 18.0],
                    egui::Label::new(
                        RichText::new(txt.t("Дата", "Date"))
                            .size(11.0)
                            .strong()
                            .color(pal.fg),
                    ),
                );
                ui.add_sized(
                    [155.0, 18.0],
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

                let bg = if is_active || is_selected {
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
                let dot = Pos2::new(rect.min.x + 16.0, cy);
                if is_dirty {
                    painter.circle_filled(dot, 4.0, pal.dirty);
                } else if p.geo.is_some() {
                    painter.circle_filled(dot, 4.0, pal.tagged);
                } else {
                    painter.circle_stroke(dot, 3.5, Stroke::new(1.2, pal.muted));
                }

                let mut x = rect.min.x + 32.0;
                draw_clipped_text(
                    painter,
                    x,
                    cy,
                    180.0,
                    &p.file_name,
                    FontId::proportional(11.5),
                    pal.fg,
                );
                x += 188.0;
                draw_clipped_text(
                    painter,
                    x,
                    cy,
                    44.0,
                    p.format.as_str(),
                    FontId::monospace(10.5),
                    pal.muted,
                );
                x += 50.0;
                draw_clipped_text(
                    painter,
                    x,
                    cy,
                    128.0,
                    p.taken_at.as_deref().unwrap_or("—"),
                    FontId::monospace(10.5),
                    pal.muted,
                );
                x += 136.0;
                let gps_str = p
                    .geo
                    .as_ref()
                    .map(|g| format!("{:.5}, {:.5}", g.lat, g.lon))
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
                    152.0,
                    &gps_str,
                    FontId::monospace(10.5),
                    gps_col,
                );
                x += 158.0;
                let tail = format!(
                    "{} · {}",
                    p.location.city.as_deref().unwrap_or("—"),
                    p.camera.model.as_deref().unwrap_or("")
                );
                draw_clipped_text(
                    painter,
                    x,
                    cy,
                    (rect.max.x - x - 6.0).max(40.0),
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
        parts.push(format!("ISO {iso}"));
    }
    if parts.is_empty() {
        format!("{:.1} MB", p.file_size as f64 / 1_048_576.0)
    } else {
        parts.join(" · ")
    }
}
