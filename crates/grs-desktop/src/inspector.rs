use std::path::PathBuf;

use egui::{
    Color32, CornerRadius, CursorIcon, FontId, Key, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};
use grs_core::{
    FieldPatch, HeadingRef, MetadataPatch, PhotoRecord, RawTagEntry, RawWriteMode, WritePolicy,
};
use grs_thumb::ThumbVariant;

use crate::coords::{parse_smart_coordinates, valid_lat_lon};
use crate::grid::format_file_size;
use crate::i18n::Texts;
use crate::theme::{
    draw_chevron_down_glyph, draw_chevron_up_glyph, draw_close_glyph, draw_minus_glyph,
    draw_play_glyph, draw_plus_glyph, draw_star_glyph, format_badge_colors, question_help_button,
    section_heading, segmented_button, segmented_frame, small_icon_button, Palette, FONT_BODY,
    FONT_META, FONT_SUBHEAD,
};
use crate::thumbs::ThumbTextureManager;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InspectorTab {
    Preview,
    #[default]
    AllTags,
    EditFields,
}

#[derive(Default)]
pub struct InspectorDraft {
    pub for_path: Option<PathBuf>,
    pub tab: InspectorTab,
    pub gps_collapsed: bool,
    pub preview_zoom: f32, // 0.0 == Fit, >0.0 == explicit zoom factor (e.g. 1.0 = 100%)
    pub preview_pan: Vec2,
    pub lat: String,
    pub lon: String,
    pub alt: String,
    pub heading: String,
    pub gps_edited: bool,
    pub gps_error: Option<String>,
    pub sublocation: String,
    pub city: String,
    pub state: String,
    pub country: String,
    pub country_code: String,
    pub loc_edited: bool,
    pub title: String,
    pub caption: String,
    pub keywords: String,
    pub foreign_keys: String,
    pub rating: i8,
    pub date_shift_secs: String,
    pub tz_offset: String,
    pub edit_edited: bool,
    pub tag_search: String,
    pub inline_edit_tag: Option<(String, String)>,
}

impl InspectorDraft {
    pub fn load_from(&mut self, p: &PhotoRecord) {
        let changed_file = self.for_path.as_ref() != Some(&p.path);
        self.for_path = Some(p.path.clone());
        if changed_file {
            self.preview_zoom = 0.0;
            self.preview_pan = Vec2::ZERO;
        }
        self.gps_edited = false;
        self.loc_edited = false;
        self.edit_edited = false;
        self.gps_error = None;
        self.inline_edit_tag = None;
        if let Some(g) = &p.geo {
            self.lat = format!("{:.6}", g.lat);
            self.lon = format!("{:.6}", g.lon);
            self.alt = g.altitude_m.map(|v| format!("{v:.1}")).unwrap_or_default();
            self.heading = g.heading_deg.map(|v| format!("{v:.1}")).unwrap_or_default();
        } else {
            self.lat.clear();
            self.lon.clear();
            self.alt.clear();
            self.heading.clear();
        }
        self.sublocation = p.location.sublocation.clone().unwrap_or_default();
        self.city = p.location.city.clone().unwrap_or_default();
        self.state = p.location.state.clone().unwrap_or_default();
        self.country = p.location.country.clone().unwrap_or_default();
        self.country_code = p.location.country_code.clone().unwrap_or_default();
        self.title = p.editorial.title.clone().unwrap_or_default();
        self.caption = p.editorial.caption.clone().unwrap_or_default();
        self.keywords = p.editorial.keywords.join(", ");
        self.foreign_keys = p.editorial.foreign_keys.join(", ");
        self.rating = p.editorial.rating.unwrap_or(0);
        self.date_shift_secs.clear();
        self.tz_offset = p.tz_offset.clone().unwrap_or_default();
    }
}

#[derive(Default)]
pub struct InspectorAction {
    pub apply_patch: Option<MetadataPatch>,
    pub revert_active: bool,
    pub reverse_geocode_selected: bool,
    pub copy_gps: Option<String>,
    pub open_preview: bool,
    pub open_external_video: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn show_inspector(
    ui: &mut Ui,
    active_photo: Option<&PhotoRecord>,
    selected_count: usize,
    is_dirty: bool,
    draft: &mut InspectorDraft,
    all_tags: &[RawTagEntry],
    tags_loading: bool,
    policy: &mut WritePolicy,
    thumbs: &mut ThumbTextureManager,
    pal: &Palette,
    txt: &Texts,
) -> InspectorAction {
    let mut action = InspectorAction::default();
    let Some(photo) = active_photo else {
        ui.centered_and_justified(|ui| {
            ui.label(
                RichText::new(txt.t(
                    "Выберите кадр для просмотра координат и тегов EXIF / IPTC / XMP",
                    "Select a photo to inspect coordinates and EXIF / IPTC / XMP tags",
                ))
                .size(FONT_BODY)
                .color(pal.muted),
            );
        });
        return action;
    };

    if draft.for_path.as_ref() != Some(&photo.path) {
        draft.load_from(photo);
    }

    ui.spacing_mut().item_spacing.y = 8.0;

    // 1. Active Photo Summary Header — right_to_left FIRST so Label::truncate() never pushes buttons out!
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let preview_lbl = if photo.format.is_video() {
                txt.t("Плеер", "Play")
            } else {
                txt.t("Окно", "Expand")
            };
            if ui
                .add(
                    egui::Button::new(RichText::new(preview_lbl).size(FONT_META))
                        .min_size(Vec2::new(0.0, 26.0)),
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(txt.t("Открыть в полном размере (Пробел)", "Open lightbox preview (Space)"))
                .clicked()
            {
                if photo.format.is_video() {
                    action.open_external_video = true;
                } else {
                    action.open_preview = true;
                }
            }
            if is_dirty
                && ui
                    .add(
                        egui::Button::new(
                            RichText::new(txt.t("Сброс", "Revert"))
                                .size(FONT_META)
                                .color(pal.dirty),
                        )
                        .min_size(Vec2::new(0.0, 26.0)),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(txt.t(
                        "Отменить несохранённые правки этого кадра",
                        "Discard unsaved edits on this photo",
                    ))
                    .clicked()
            {
                action.revert_active = true;
            }

            // Remaining left region: format badge + truncating filename
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (fmt_bg, fmt_fg) = format_badge_colors(
                    photo.format.is_video(),
                    photo.format.is_raw(),
                    photo.format.is_png(),
                    pal,
                );
                egui::Frame::NONE
                    .fill(fmt_bg)
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(photo.format.as_str())
                                .font(FontId::monospace(FONT_META))
                                .strong()
                                .color(fmt_fg),
                        );
                    });
                ui.add(
                    egui::Label::new(
                        RichText::new(&photo.file_name)
                            .size(FONT_SUBHEAD)
                            .strong()
                            .color(pal.fg),
                    )
                    .truncate(),
                );
            });
        });
    });

    // Sub-row: vector status dot, selection count, GPS collapse toggle, star rating & `?` explainer
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (dot_rect, _) = ui.allocate_exact_size(Vec2::new(10.0, 14.0), Sense::hover());
        if is_dirty {
            ui.painter().circle_filled(dot_rect.center(), 3.5, pal.dirty);
            ui.label(
                RichText::new(txt.t("не сохранено", "unsaved"))
                    .size(FONT_META)
                    .color(pal.dirty),
            );
        } else if photo.geo.is_some() {
            ui.painter()
                .circle_filled(dot_rect.center(), 3.5, pal.tagged);
            ui.label(RichText::new("GPS").size(FONT_META).color(pal.tagged));
        } else {
            ui.painter()
                .circle_stroke(dot_rect.center(), 3.2, Stroke::new(1.2, pal.muted));
            ui.label(
                RichText::new(txt.t("без GPS", "no GPS"))
                    .size(FONT_META)
                    .color(pal.muted),
            );
        }
        if selected_count > 1 {
            ui.label(
                RichText::new(format!("· {selected_count} {}", txt.t("выбрано", "selected")))
                    .size(FONT_META)
                    .color(pal.muted),
            );
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            // Subtle `?` explainer for XMP:Rating
            question_help_button(ui, "grs_insp_rating_help", pal, txt);
            ui.spacing_mut().item_spacing.x = 1.0;
            for star in (1..=5_i8).rev() {
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(18.0, 18.0), egui::Sense::click());
                let filled = star <= draft.rating;
                draw_star_glyph(
                    ui.painter(),
                    rect.center(),
                    6.2,
                    filled,
                    if filled { pal.dirty } else { pal.border },
                );
                if resp
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(txt.t(
                        "Рейтинг XMP:Rating (клавиши 1–5, 0 сброс)",
                        "XMP:Rating (keys 1–5, 0 clear)",
                    ))
                    .clicked()
                {
                    let next = if draft.rating == star { 0 } else { star };
                    draft.rating = next;
                    action.apply_patch = Some(MetadataPatch {
                        rating: if next == 0 {
                            FieldPatch::Clear
                        } else {
                            FieldPatch::Set(next)
                        },
                        ..Default::default()
                    });
                }
            }
            if draft.tab == InspectorTab::Preview {
                ui.add_space(6.0);
                let (cr, cresp) = ui.allocate_exact_size(Vec2::new(22.0, 18.0), Sense::click());
                if cresp.hovered() {
                    ui.painter()
                        .rect_filled(cr, CornerRadius::same(4), pal.card_hover);
                }
                if draft.gps_collapsed {
                    draw_chevron_down_glyph(ui.painter(), cr.center(), pal.muted);
                } else {
                    draw_chevron_up_glyph(ui.painter(), cr.center(), pal.muted);
                }
                if cresp
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(txt.t(
                        "Свернуть / развернуть блок координат",
                        "Collapse / expand GPS fields",
                    ))
                    .clicked()
                {
                    draft.gps_collapsed = !draft.gps_collapsed;
                }
            }
        });
    });

    // 2. Direct-Edit GPS Card (collapsible while inspecting Preview)
    if !(draft.tab == InspectorTab::Preview && draft.gps_collapsed) {
        draw_gps_card(ui, photo, is_dirty, draft, pal, txt, &mut action);
    }

    // 3. Clean 3-Tab Segmented Switcher (Preview | All Tags | Location & Edit)
    ui.horizontal(|ui| {
        segmented_frame(pal).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if segmented_button(
                    ui,
                    draft.tab == InspectorTab::Preview,
                    txt.tab_preview(),
                    pal,
                )
                .clicked()
                {
                    draft.tab = InspectorTab::Preview;
                }
                let tags_lbl = if tags_loading && all_tags.is_empty() {
                    format!("{} (…)", txt.tab_all_tags())
                } else {
                    format!("{} ({})", txt.tab_all_tags(), all_tags.len())
                };
                if segmented_button(ui, draft.tab == InspectorTab::AllTags, &tags_lbl, pal)
                    .clicked()
                {
                    draft.tab = InspectorTab::AllTags;
                }
                let edit_lbl = if ui.available_width() < 120.0 {
                    txt.t("Локация", "Edit")
                } else {
                    txt.tab_edit_fields()
                };
                if segmented_button(ui, draft.tab == InspectorTab::EditFields, edit_lbl, pal)
                    .clicked()
                {
                    draft.tab = InspectorTab::EditFields;
                }
            });
        });
    });

    if draft.tab == InspectorTab::AllTags {
        ui.horizontal(|ui| {
            let has_q = !draft.tag_search.is_empty();
            let w = (ui.available_width() - if has_q { 32.0 } else { 0.0 }).max(100.0);
            ui.add(
                egui::TextEdit::singleline(&mut draft.tag_search)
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
                draft.tag_search.clear();
            }
        });
    }

    // 4. Tab Body
    match draft.tab {
        InspectorTab::Preview => {
            show_preview_pane(ui, photo, draft, thumbs, pal, txt, &mut action);
        }
        InspectorTab::AllTags => {
            show_all_tags_tab(
                ui,
                draft,
                all_tags,
                tags_loading,
                is_dirty,
                pal,
                txt,
                &mut action,
            );
        }
        InspectorTab::EditFields => {
            show_edit_fields_tab(ui, draft, policy, pal, txt, &mut action);
        }
    }

    action
}

/// Standalone reusable Preview widget (used in both `InspectorTab::Preview` AND `Studio` top slot!).
pub fn show_preview_pane(
    ui: &mut Ui,
    photo: &PhotoRecord,
    draft: &mut InspectorDraft,
    thumbs: &mut ThumbTextureManager,
    pal: &Palette,
    txt: &Texts,
    action: &mut InspectorAction,
) {
    let ctx = ui.ctx().clone();
    let avail = ui.available_size();
    let footer_h = 56.0;
    let stage_h = (avail.y - footer_h).max(120.0);

    // Image/video stage
    let (stage_rect, resp) =
        ui.allocate_exact_size(Vec2::new(avail.x.max(120.0), stage_h), Sense::click_and_drag());
    let painter = ui.painter_at(stage_rect);
    painter.rect_filled(stage_rect, CornerRadius::same(8), pal.bg);
    painter.rect_stroke(
        stage_rect,
        CornerRadius::same(8),
        Stroke::new(1.0, pal.subtle_border),
        egui::StrokeKind::Inside,
    );

    // Prefer crisp 1920px Preview; fall back seamlessly to Grid texture while loading (no flash!)
    let tex_preview = thumbs
        .get_or_request(&ctx, &photo.path, ThumbVariant::Preview)
        .map(|t| (t.id(), t.resolution_vec2(), false));
    let tex_info = tex_preview.or_else(|| {
        thumbs
            .get_or_request(&ctx, &photo.path, ThumbVariant::Grid)
            .map(|t| (t.id(), t.resolution_vec2(), true))
    });

    let inner = stage_rect.shrink(6.0);
    if let Some((tex_id, tsize, is_fallback)) = tex_info {
        let fit_scale = (inner.width() / tsize.x.max(1.0)).min(inner.height() / tsize.y.max(1.0));
        let zoom = if draft.preview_zoom <= 0.0 {
            fit_scale
        } else {
            draft.preview_zoom
        };

        // Mouse-wheel zoom & drag pan inside preview frame
        if resp.hovered() {
            let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll_y.abs() > 0.5 && !photo.format.is_video() {
                let factor = (1.0 + scroll_y * 0.002).clamp(0.75, 1.35);
                let max_zoom = 4.0_f32.max(fit_scale * 2.0);
                let min_zoom = (fit_scale * 0.5).min(max_zoom);
                let next = (zoom * factor).clamp(min_zoom, max_zoom);
                draft.preview_zoom = if (next - fit_scale).abs() < 0.02 {
                    0.0
                } else {
                    next
                };
            }
        }
        if resp.dragged() && draft.preview_zoom > fit_scale * 1.01 {
            draft.preview_pan += resp.drag_delta();
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        if draft.preview_zoom <= 0.0 {
            draft.preview_pan = Vec2::ZERO;
        }

        let draw_size = tsize * zoom;
        let max_pan_x = ((draw_size.x - inner.width()) * 0.5).max(0.0);
        let max_pan_y = ((draw_size.y - inner.height()) * 0.5).max(0.0);
        draft.preview_pan.x = draft.preview_pan.x.clamp(-max_pan_x, max_pan_x);
        draft.preview_pan.y = draft.preview_pan.y.clamp(-max_pan_y, max_pan_y);

        let center = inner.center() + draft.preview_pan;
        let raw_rect = Rect::from_center_size(center, draw_size);
        let draw_rect = Rect::from_min_max(
            Pos2::new(raw_rect.min.x.round(), raw_rect.min.y.round()),
            Pos2::new(raw_rect.max.x.round(), raw_rect.max.y.round()),
        );
        painter.with_clip_rect(inner).image(
            tex_id,
            draw_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );

        if is_fallback {
            painter.text(
                Pos2::new(inner.max.x - 8.0, inner.min.y + 8.0),
                egui::Align2::RIGHT_TOP,
                txt.t("HD…", "HD…"),
                FontId::monospace(FONT_META),
                pal.muted,
            );
        }
    } else {
        painter.text(
            inner.center(),
            egui::Align2::CENTER_CENTER,
            photo.format.as_str(),
            FontId::monospace(FONT_SUBHEAD),
            pal.muted,
        );
    }

    // Video Play trigger overlay
    if photo.format.is_video() {
        let play_r = 24.0;
        let c = inner.center();
        let hovered_play = resp.hovered();
        painter.circle_filled(
            c,
            play_r,
            Color32::from_rgba_unmultiplied(15, 15, 16, if hovered_play { 220 } else { 185 }),
        );
        painter.circle_stroke(
            c,
            play_r,
            Stroke::new(1.5, Color32::from_rgba_unmultiplied(240, 240, 240, 210)),
        );
        draw_play_glyph(&painter, c, 10.0, Color32::from_rgb(240, 240, 240));
        if resp.clicked() || resp.double_clicked() {
            action.open_external_video = true;
        }
    } else if resp.double_clicked() {
        action.open_preview = true;
    }

    // Bottom optical summary + compact zoom bar
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let fit_active = draft.preview_zoom <= 0.0;
        if segmented_button(ui, fit_active, txt.t("Вписать", "Fit"), pal).clicked() {
            draft.preview_zoom = 0.0;
            draft.preview_pan = Vec2::ZERO;
        }
        let is_100 = (draft.preview_zoom - 1.0).abs() < 0.01;
        if segmented_button(ui, is_100, "100%", pal).clicked() {
            draft.preview_zoom = 1.0;
            draft.preview_pan = Vec2::ZERO;
        }
        if !photo.format.is_video() {
            if small_icon_button(
                ui,
                Vec2::new(24.0, 24.0),
                txt.t("Отдалить", "Zoom out"),
                pal,
                draw_minus_glyph,
            )
            .clicked()
            {
                let cur = if draft.preview_zoom <= 0.0 { 1.0 } else { draft.preview_zoom };
                draft.preview_zoom = (cur * 0.8).max(0.2);
            }
            if small_icon_button(
                ui,
                Vec2::new(24.0, 24.0),
                txt.t("Приблизить", "Zoom in"),
                pal,
                draw_plus_glyph,
            )
            .clicked()
            {
                let cur = if draft.preview_zoom <= 0.0 { 0.5 } else { draft.preview_zoom };
                draft.preview_zoom = (cur * 1.25).min(4.0);
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let open_lbl = if photo.format.is_video() {
                txt.t("Открыть в плеере", "Open player")
            } else {
                txt.t("Полный экран", "Lightbox")
            };
            if ui
                .add(
                    egui::Button::new(RichText::new(open_lbl).size(FONT_META))
                        .min_size(Vec2::new(0.0, 24.0)),
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked()
            {
                if photo.format.is_video() {
                    action.open_external_video = true;
                } else {
                    action.open_preview = true;
                }
            }
        });
    });

    // Optical summary strip (single clean mono line)
    let mut parts: Vec<String> = Vec::new();
    if let Some(fl) = photo.camera.focal_length_mm {
        parts.push(format!("{fl:.0} {}", txt.t("мм", "mm")));
    }
    if let Some(ap) = photo.camera.aperture {
        parts.push(format!("f/{ap:.1}"));
    }
    if let Some(sh) = &photo.camera.shutter {
        let s = sh.trim().trim_end_matches('s').trim();
        parts.push(format!("{s} {}", txt.t("с", "s")));
    }
    if let Some(iso) = photo.camera.iso {
        parts.push(format!("ISO {iso}"));
    }
    if let Some((w, h)) = photo.camera.effective_dimensions() {
        parts.push(format!("{w}×{h}"));
    }
    if let Some(mp) = photo.camera.megapixels() {
        parts.push(format!("{mp:.1} {}", txt.t("МП", "MP")));
    }
    parts.push(format_file_size(photo.file_size, txt.0));
    ui.add(
        egui::Label::new(
            RichText::new(parts.join(" · "))
                .font(FontId::monospace(FONT_META))
                .color(pal.muted),
        )
        .truncate(),
    );
}

fn draw_gps_card(
    ui: &mut Ui,
    photo: &PhotoRecord,
    is_dirty: bool,
    draft: &mut InspectorDraft,
    pal: &Palette,
    txt: &Texts,
    action: &mut InspectorAction,
) {
    egui::Frame::NONE
        .fill(pal.card)
        .corner_radius(CornerRadius::same(8))
        .stroke(Stroke::new(
            1.0,
            if is_dirty { pal.dirty } else { pal.border },
        ))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            let avail_w = ui.available_width();
            let lbl_w = 52.0_f32;
            let field_w = ((avail_w - lbl_w * 2.0 - 24.0) * 0.5).max(68.0);

            let mut commit_gps = false;
            ui.horizontal(|ui| {
                ui.add_sized(
                    [lbl_w, 24.0],
                    egui::Label::new(
                        RichText::new(txt.t("Широта", "Lat"))
                            .size(FONT_META)
                            .color(pal.muted),
                    ),
                );
                let r_lat = ui.add(
                    egui::TextEdit::singleline(&mut draft.lat)
                        .desired_width(field_w)
                        .font(FontId::monospace(FONT_META))
                        .hint_text("45.923700"),
                );
                ui.add_sized(
                    [lbl_w, 24.0],
                    egui::Label::new(
                        RichText::new(txt.t("Долгота", "Lon"))
                            .size(FONT_META)
                            .color(pal.muted),
                    ),
                );
                let r_lon = ui.add(
                    egui::TextEdit::singleline(&mut draft.lon)
                        .desired_width(field_w)
                        .font(FontId::monospace(FONT_META))
                        .hint_text("6.869400"),
                );
                if r_lat.changed() || r_lon.changed() {
                    draft.gps_edited = true;
                    draft.gps_error = None;
                }
                if (r_lat.lost_focus() || r_lon.lost_focus())
                    && (draft.gps_edited || ui.input(|i| i.key_pressed(Key::Enter)))
                {
                    commit_gps = true;
                }
            });

            ui.horizontal(|ui| {
                ui.add_sized(
                    [lbl_w, 24.0],
                    egui::Label::new(
                        RichText::new(txt.t("Высота", "Alt (m)"))
                            .size(FONT_META)
                            .color(pal.muted),
                    ),
                );
                let r_alt = ui.add(
                    egui::TextEdit::singleline(&mut draft.alt)
                        .desired_width(field_w)
                        .font(FontId::monospace(FONT_META))
                        .hint_text("m"),
                );
                ui.add_sized(
                    [lbl_w, 24.0],
                    egui::Label::new(
                        RichText::new(txt.t("Азимут", "Head °"))
                            .size(FONT_META)
                            .color(pal.muted),
                    ),
                );
                let r_hd = ui.add(
                    egui::TextEdit::singleline(&mut draft.heading)
                        .desired_width(field_w)
                        .font(FontId::monospace(FONT_META))
                        .hint_text("0..360"),
                );
                if r_alt.changed() || r_hd.changed() {
                    draft.gps_edited = true;
                }
                if (r_alt.lost_focus() || r_hd.lost_focus())
                    && (draft.gps_edited || ui.input(|i| i.key_pressed(Key::Enter)))
                {
                    commit_gps = true;
                }
            });

            if commit_gps && draft.gps_edited {
                draft.gps_edited = false;
                if draft.lat.trim().is_empty() && draft.lon.trim().is_empty() {
                    draft.gps_error = None;
                    action.apply_patch = Some(MetadataPatch::clear_geo());
                } else if let (Ok(la), Ok(lo)) = (
                    draft.lat.trim().parse::<f64>(),
                    draft.lon.trim().parse::<f64>(),
                ) {
                    if valid_lat_lon(la, lo) {
                        draft.gps_error = None;
                        let mut patch = MetadataPatch {
                            lat: FieldPatch::Set(la),
                            lon: FieldPatch::Set(lo),
                            ..Default::default()
                        };
                        if let Ok(al) = draft.alt.trim().parse::<f64>() {
                            patch.altitude_m = FieldPatch::Set(al);
                        } else if draft.alt.trim().is_empty() {
                            patch.altitude_m = FieldPatch::Clear;
                        }
                        if let Ok(hd) = draft.heading.trim().parse::<f64>() {
                            patch.heading_deg = FieldPatch::Set(hd.rem_euclid(360.0));
                        } else if draft.heading.trim().is_empty() {
                            patch.heading_deg = FieldPatch::Clear;
                        }
                        action.apply_patch = Some(patch);
                    } else {
                        draft.gps_error = Some(
                            txt.t(
                                "Широта -90..90, долгота -180..180",
                                "Lat must be -90..90, lon -180..180",
                            )
                            .to_string(),
                        );
                    }
                } else {
                    draft.gps_error = Some(
                        txt.t("Неверный формат координат", "Invalid coordinate format")
                            .to_string(),
                    );
                }
            }

            if let Some(err) = &draft.gps_error {
                ui.label(RichText::new(err).size(FONT_META).color(pal.danger));
            }

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                if ui
                    .add(
                        egui::Button::new(RichText::new(txt.geocode_offline()).size(FONT_META))
                            .min_size(Vec2::new(0.0, 24.0)),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(txt.t(
                        "Заполнить город и страну по координатам офлайн (GeoNames)",
                        "Fill city & country from coordinates offline (GeoNames)",
                    ))
                    .clicked()
                {
                    action.reverse_geocode_selected = true;
                }

                if ui
                    .add_enabled(
                        photo.geo.is_some(),
                        egui::Button::new(RichText::new(txt.copy_gps()).size(FONT_META))
                            .min_size(Vec2::new(0.0, 24.0)),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                {
                    if let Some(g) = &photo.geo {
                        action.copy_gps = Some(format!("{:.6}, {:.6}", g.lat, g.lon));
                    }
                }

                if ui
                    .add(
                        egui::Button::new(RichText::new(txt.paste_gps()).size(FONT_META))
                            .min_size(Vec2::new(0.0, 24.0)),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(txt.t(
                        "Умная вставка из буфера обмена (десятичные, DMS, Google Maps / OSM)",
                        "Smart Paste from clipboard (decimal, DMS, Google Maps / OSM)",
                    ))
                    .clicked()
                {
                    let raw_text = read_os_clipboard().unwrap_or_else(|| draft.lat.clone());
                    if let Some((la, lo)) = parse_smart_coordinates(&raw_text) {
                        draft.lat = format!("{la:.6}");
                        draft.lon = format!("{lo:.6}");
                        draft.gps_error = None;
                        draft.gps_edited = false;
                        action.apply_patch = Some(MetadataPatch {
                            lat: FieldPatch::Set(la),
                            lon: FieldPatch::Set(lo),
                            ..Default::default()
                        });
                    } else {
                        draft.gps_error = Some(
                            txt.t(
                                "В буфере обмена нет координат",
                                "No valid coordinates in clipboard",
                            )
                            .to_string(),
                        );
                    }
                }

                if ui
                    .add_enabled(
                        photo.geo.is_some(),
                        egui::Button::new(
                            RichText::new(txt.clear_gps())
                                .size(FONT_META)
                                .color(pal.danger),
                        )
                        .min_size(Vec2::new(0.0, 24.0)),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                {
                    draft.gps_error = None;
                    draft.gps_edited = false;
                    action.apply_patch = Some(MetadataPatch::clear_geo());
                }
            });
        });
}

#[allow(clippy::too_many_arguments)]
pub fn show_all_tags_tab(
    ui: &mut Ui,
    draft: &mut InspectorDraft,
    all_tags: &[RawTagEntry],
    tags_loading: bool,
    is_dirty: bool,
    pal: &Palette,
    txt: &Texts,
    action: &mut InspectorAction,
) {
    let needle = draft.tag_search.trim().to_lowercase();
    let group_order = ["GPS", "Time", "Camera", "Image", "IPTC", "XMP", "File"];

    egui::ScrollArea::vertical()
        .id_salt("grs_all_tags_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let mut rendered_any = false;

            for group in group_order {
                let items: Vec<&RawTagEntry> = all_tags
                    .iter()
                    .filter(|t| t.group.eq_ignore_ascii_case(group))
                    .filter(|t| {
                        needle.is_empty()
                            || t.tag.to_lowercase().contains(&needle)
                            || t.value.to_lowercase().contains(&needle)
                    })
                    .collect();
                if items.is_empty() {
                    continue;
                }
                rendered_any = true;
                let group_title = match group {
                    "GPS" => txt.t("GPS — Координаты", "GPS"),
                    "Time" => txt.t("Время и дата", "Time"),
                    "Camera" => txt.t("Камера и оптика", "Camera"),
                    "Image" => txt.t("Изображение", "Image"),
                    "IPTC" => "IPTC",
                    "XMP" => "XMP",
                    _ => txt.t("Файл", "File"),
                };
                let g_col = if group == "GPS" { pal.tagged } else { pal.fg };
                egui::CollapsingHeader::new(
                    RichText::new(format!("{group_title} ({})", items.len()))
                        .size(FONT_META)
                        .strong()
                        .color(g_col),
                )
                .id_salt(("grs_tag_grp", group))
                .default_open(true)
                .show(ui, |ui| {
                    // Measure width INSIDE CollapsingHeader to eliminate +6px/frame auto-expansion!
                    let inner_w = ui.available_width().max(160.0);
                    let tag_col_w = (inner_w * 0.40).clamp(112.0, 172.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (idx, entry) in items.iter().enumerate() {
                        let is_gps = group == "GPS"
                            || entry.tag.to_ascii_lowercase().contains("gps")
                            || entry.tag.to_ascii_lowercase().contains("location");
                        let is_warn = entry.tag.to_ascii_lowercase().contains("warn");
                        let editable = is_editable_tag(&entry.tag);
                        let is_editing = draft
                            .inline_edit_tag
                            .as_ref()
                            .is_some_and(|(k, _)| k == &entry.tag);

                        let row_bg = if is_warn {
                            pal.warn_row_bg
                        } else if is_dirty && is_gps {
                            pal.dirty_row_bg
                        } else if is_gps {
                            pal.gps_row_bg
                        } else if idx % 2 == 1 {
                            pal.card
                        } else {
                            Color32::TRANSPARENT
                        };
                        egui::Frame::NONE
                            .fill(row_bg)
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(egui::Margin::symmetric(8, 2))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(tag_col_w, 16.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.set_max_width(tag_col_w);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&entry.tag)
                                                        .font(FontId::monospace(FONT_META))
                                                        .color(if is_gps {
                                                            pal.tagged
                                                        } else {
                                                            pal.muted
                                                        }),
                                                )
                                                .truncate(),
                                            );
                                        },
                                    );

                                    if is_editing {
                                        let mut commit_val: Option<String> = None;
                                        let mut cancel = false;
                                        if let Some((_, ref mut buf)) = draft.inline_edit_tag {
                                            let r = ui.add(
                                                egui::TextEdit::singleline(buf)
                                                    .desired_width(ui.available_width().max(80.0))
                                                    .font(FontId::monospace(FONT_META)),
                                            );
                                            if !r.has_focus() && !r.lost_focus() {
                                                r.request_focus();
                                            }
                                            if ui.input(|i| i.key_pressed(Key::Escape)) {
                                                cancel = true;
                                            } else if r.lost_focus()
                                                || ui.input(|i| i.key_pressed(Key::Enter))
                                            {
                                                commit_val = Some(buf.clone());
                                            }
                                        }
                                        if cancel {
                                            draft.inline_edit_tag = None;
                                        } else if let Some(val) = commit_val {
                                            if let Some(patch) =
                                                build_patch_for_tag(&entry.tag, &val)
                                            {
                                                action.apply_patch = Some(patch);
                                            }
                                            draft.inline_edit_tag = None;
                                        }
                                    } else if editable {
                                        let val_col = if is_dirty && is_gps {
                                            pal.dirty
                                        } else {
                                            pal.fg
                                        };
                                        let resp = ui
                                            .add(
                                                egui::Label::new(
                                                    RichText::new(&entry.value)
                                                        .font(FontId::monospace(FONT_META))
                                                        .color(val_col),
                                                )
                                                .wrap()
                                                .sense(Sense::click()),
                                            )
                                            .on_hover_cursor(CursorIcon::Text)
                                            .on_hover_text(txt.t(
                                                "Нажмите, чтобы изменить значение тега",
                                                "Click to edit this tag value inline",
                                            ));
                                        if resp.clicked() {
                                            draft.inline_edit_tag =
                                                Some((entry.tag.clone(), entry.value.clone()));
                                        }
                                    } else {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&entry.value)
                                                    .font(FontId::monospace(FONT_META))
                                                    .color(if is_dirty && is_gps {
                                                        pal.dirty
                                                    } else {
                                                        pal.fg
                                                    }),
                                            )
                                            .wrap(),
                                        );
                                    }
                                });
                            });
                    }
                });
            }

            if !rendered_any {
                ui.add_space(16.0);
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new(if tags_loading || all_tags.is_empty() {
                            txt.t("Загрузка метаданных…", "Loading metadata tags…")
                        } else {
                            txt.t("Совпадений не найдено", "No matching tags")
                        })
                        .size(FONT_BODY)
                        .color(pal.muted),
                    );
                });
            }
        });
}

fn show_edit_fields_tab(
    ui: &mut Ui,
    draft: &mut InspectorDraft,
    policy: &mut WritePolicy,
    pal: &Palette,
    txt: &Texts,
    action: &mut InspectorAction,
) {
    egui::ScrollArea::vertical()
        .id_salt("grs_edit_fields_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;

            // Section A: IPTC / XMP Location
            egui::Frame::NONE
                .fill(pal.card)
                .corner_radius(CornerRadius::same(8))
                .stroke(Stroke::new(1.0, pal.border))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    let lbl_w = 92.0_f32;
                    let field_w = (ui.available_width() - lbl_w - 8.0).max(100.0);
                    section_heading(
                        ui,
                        txt.t("Местоположение IPTC / XMP", "IPTC / XMP Location"),
                        pal,
                    );
                    let mut commit_loc = false;
                    for (label, value, width) in [
                        (txt.t("Район", "Sublocation"), &mut draft.sublocation, field_w),
                        (txt.t("Город", "City"), &mut draft.city, field_w),
                        (txt.t("Регион", "State"), &mut draft.state, field_w),
                        (txt.t("Страна", "Country"), &mut draft.country, field_w),
                        (txt.t("Код (ISO)", "Country Code"), &mut draft.country_code, 76.0),
                    ] {
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [lbl_w, 24.0],
                                egui::Label::new(
                                    RichText::new(label).size(FONT_META).color(pal.muted),
                                ),
                            );
                            let r = ui.add(
                                egui::TextEdit::singleline(value)
                                    .desired_width(width)
                                    .font(FontId::proportional(FONT_META)),
                            );
                            if r.changed() {
                                draft.loc_edited = true;
                            }
                            if r.lost_focus() && draft.loc_edited {
                                commit_loc = true;
                            }
                        });
                    }
                    if commit_loc {
                        draft.loc_edited = false;
                        let to_patch = |s: &str| {
                            let t = s.trim();
                            if t.is_empty() {
                                FieldPatch::Clear
                            } else {
                                FieldPatch::Set(t.to_string())
                            }
                        };
                        action.apply_patch = Some(MetadataPatch {
                            sublocation: to_patch(&draft.sublocation),
                            city: to_patch(&draft.city),
                            state: to_patch(&draft.state),
                            country: to_patch(&draft.country),
                            country_code: to_patch(&draft.country_code),
                            ..Default::default()
                        });
                    }

                    if ui
                        .button(
                            RichText::new(txt.t("Очистить всю локацию", "Scrub All Location"))
                                .size(FONT_META)
                                .color(pal.danger),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        let mut p = MetadataPatch::clear_geo();
                        p.sublocation = FieldPatch::Clear;
                        p.city = FieldPatch::Clear;
                        p.state = FieldPatch::Clear;
                        p.country = FieldPatch::Clear;
                        p.country_code = FieldPatch::Clear;
                        action.apply_patch = Some(p);
                    }
                });

            // Section B: Editorial, Keywords & Date Shift
            egui::Frame::NONE
                .fill(pal.card)
                .corner_radius(CornerRadius::same(8))
                .stroke(Stroke::new(1.0, pal.border))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    let lbl_w = 92.0_f32;
                    let field_w = (ui.available_width() - lbl_w - 8.0).max(100.0);
                    section_heading(
                        ui,
                        txt.t("Описание, теги и дата", "Editorial, Keywords & Date"),
                        pal,
                    );
                    let mut commit_edit = false;
                    for (label, value, hint) in [
                        (txt.t("Заголовок", "Title"), &mut draft.title, ""),
                        (txt.t("Описание", "Caption"), &mut draft.caption, ""),
                        (
                            txt.t("Ключевые слова", "Keywords"),
                            &mut draft.keywords,
                            "alps, winter",
                        ),
                        ("ForeignKeys", &mut draft.foreign_keys, "ID-1, ID-2"),
                        (
                            txt.t("Сдвиг даты (с)", "Date shift (s)"),
                            &mut draft.date_shift_secs,
                            "+3600 / -120",
                        ),
                        (
                            txt.t("Часовой пояс", "Timezone"),
                            &mut draft.tz_offset,
                            "+03:00",
                        ),
                    ] {
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [lbl_w, 24.0],
                                egui::Label::new(
                                    RichText::new(label).size(FONT_META).color(pal.muted),
                                ),
                            );
                            let r = ui.add(
                                egui::TextEdit::singleline(value)
                                    .desired_width(field_w)
                                    .font(FontId::proportional(FONT_META))
                                    .hint_text(hint),
                            );
                            if r.changed() {
                                draft.edit_edited = true;
                            }
                            if r.lost_focus() && draft.edit_edited {
                                commit_edit = true;
                            }
                        });
                    }
                    if commit_edit {
                        draft.edit_edited = false;
                        let split_list = |s: &str| -> Vec<String> {
                            s.split(',')
                                .map(|v| v.trim().to_string())
                                .filter(|v| !v.is_empty())
                                .collect()
                        };
                        let to_opt = |s: &str| {
                            let t = s.trim();
                            if t.is_empty() {
                                FieldPatch::Clear
                            } else {
                                FieldPatch::Set(t.to_string())
                            }
                        };
                        let mut p = MetadataPatch {
                            title: to_opt(&draft.title),
                            caption: to_opt(&draft.caption),
                            tz_offset: to_opt(&draft.tz_offset),
                            keywords_replace: Some(split_list(&draft.keywords)),
                            foreign_keys_replace: Some(split_list(&draft.foreign_keys)),
                            ..Default::default()
                        };
                        if let Ok(sec) = draft.date_shift_secs.trim().parse::<i64>() {
                            if sec != 0 {
                                p.date_shift_secs = Some(sec);
                            }
                        }
                        action.apply_patch = Some(p);
                    }
                });

            // Section C: Lossless Write Policy (single toggle drives BOTH mtime & ctime!)
            egui::Frame::NONE
                .fill(pal.card)
                .corner_radius(CornerRadius::same(8))
                .stroke(Stroke::new(1.0, pal.border))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    section_heading(ui, txt.t("Политика записи", "Write Policy"), pal);
                    let mut keep_both = policy.preserve_mtime && policy.preserve_ctime;
                    if ui.checkbox(&mut keep_both, txt.keep_dates()).changed() {
                        policy.preserve_mtime = keep_both;
                        policy.preserve_ctime = keep_both;
                    }
                    ui.checkbox(
                        &mut policy.create_backup,
                        txt.t("Создавать резервную копию", "Create backup file"),
                    );
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("RAW:").size(FONT_META).color(pal.muted));
                        segmented_frame(pal).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                if segmented_button(
                                    ui,
                                    policy.raw_mode == RawWriteMode::XmpSidecar,
                                    txt.t("XMP (<1 мс)", "XMP (<1 ms)"),
                                    pal,
                                )
                                .clicked()
                                {
                                    policy.raw_mode = RawWriteMode::XmpSidecar;
                                }
                                if segmented_button(
                                    ui,
                                    policy.raw_mode == RawWriteMode::ExifToolEmbedded,
                                    txt.t("Внутрь RAW", "Embed RAW"),
                                    pal,
                                )
                                .clicked()
                                {
                                    policy.raw_mode = RawWriteMode::ExifToolEmbedded;
                                }
                            });
                        });
                    });
                });
        });
}

fn read_os_clipboard() -> Option<String> {
    let mut cb = arboard::Clipboard::new().ok()?;
    let text = cb.get_text().ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn canonical_tag_key(tag: &str) -> String {
    let lower = tag.trim().to_ascii_lowercase();
    lower.rsplit(':').next().unwrap_or(&lower).to_string()
}

fn is_editable_tag(tag: &str) -> bool {
    matches!(
        canonical_tag_key(tag).as_str(),
        "gpslatitude"
            | "gpslongitude"
            | "gpsaltitude"
            | "gpsimgdirection"
            | "gpsimgdirectionref"
            | "sublocation"
            | "location"
            | "city"
            | "state"
            | "province-state"
            | "country"
            | "country-primarylocationname"
            | "countrycode"
            | "country-primarylocationcode"
            | "title"
            | "objectname"
            | "caption"
            | "caption-abstract"
            | "description"
            | "imagedescription"
            | "keywords"
            | "subject"
            | "rating"
            | "foreignkeys"
            | "offsettimeoriginal"
            | "offsettime"
            | "tzoffset"
    )
}

fn parse_flexible_num(raw: &str) -> Option<f64> {
    let first = raw.split_whitespace().next()?;
    if let Some((a, b)) = first.split_once('/') {
        let num = a.trim().parse::<f64>().ok()?;
        let den = b.trim().parse::<f64>().ok()?;
        if den.abs() > 1e-12 {
            return Some(num / den);
        }
    }
    first.parse::<f64>().ok()
}

fn build_patch_for_tag(tag: &str, raw_value: &str) -> Option<MetadataPatch> {
    let trimmed = raw_value.trim();
    let to_str_patch = |s: &str| {
        if s.is_empty() {
            FieldPatch::Clear
        } else {
            FieldPatch::Set(s.to_string())
        }
    };
    let mut p = MetadataPatch::default();
    match canonical_tag_key(tag).as_str() {
        "gpslatitude" => {
            if trimmed.is_empty() {
                p.lat = FieldPatch::Clear;
            } else {
                let v = parse_flexible_num(trimmed)?;
                if !(-90.0..=90.0).contains(&v) {
                    return None;
                }
                p.lat = FieldPatch::Set(v);
            }
        }
        "gpslongitude" => {
            if trimmed.is_empty() {
                p.lon = FieldPatch::Clear;
            } else {
                let v = parse_flexible_num(trimmed)?;
                if !(-180.0..=180.0).contains(&v) {
                    return None;
                }
                p.lon = FieldPatch::Set(v);
            }
        }
        "gpsaltitude" => {
            if trimmed.is_empty() {
                p.altitude_m = FieldPatch::Clear;
            } else {
                p.altitude_m = FieldPatch::Set(parse_flexible_num(trimmed)?);
            }
        }
        "gpsimgdirection" => {
            if trimmed.is_empty() {
                p.heading_deg = FieldPatch::Clear;
            } else {
                p.heading_deg = FieldPatch::Set(parse_flexible_num(trimmed)?.rem_euclid(360.0));
            }
        }
        "gpsimgdirectionref" => {
            let up = trimmed.to_ascii_uppercase();
            if up.starts_with('M') {
                p.heading_ref = FieldPatch::Set(HeadingRef::MagneticNorth);
            } else if up.starts_with('T') {
                p.heading_ref = FieldPatch::Set(HeadingRef::TrueNorth);
            } else {
                return None;
            }
        }
        "sublocation" | "location" => p.sublocation = to_str_patch(trimmed),
        "city" => p.city = to_str_patch(trimmed),
        "state" | "province-state" => p.state = to_str_patch(trimmed),
        "country" | "country-primarylocationname" => p.country = to_str_patch(trimmed),
        "countrycode" | "country-primarylocationcode" => p.country_code = to_str_patch(trimmed),
        "title" | "objectname" => p.title = to_str_patch(trimmed),
        "caption" | "caption-abstract" | "description" | "imagedescription" => {
            p.caption = to_str_patch(trimmed);
        }
        "keywords" | "subject" => {
            p.keywords_replace = Some(
                trimmed
                    .split(',')
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                    .collect(),
            );
        }
        "foreignkeys" => {
            p.foreign_keys_replace = Some(
                trimmed
                    .split(',')
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                    .collect(),
            );
        }
        "rating" => {
            let r = trimmed.parse::<i8>().ok()?.clamp(0, 5);
            p.rating = if r == 0 {
                FieldPatch::Clear
            } else {
                FieldPatch::Set(r)
            };
        }
        "offsettimeoriginal" | "offsettime" | "tzoffset" => {
            p.tz_offset = to_str_patch(trimmed);
        }
        _ => return None,
    }
    Some(p)
}
