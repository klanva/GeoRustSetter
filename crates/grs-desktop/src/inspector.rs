use egui::{CornerRadius, CursorIcon, FontId, RichText, Stroke, Ui, Vec2};
use grs_core::{FieldPatch, MetadataPatch, PhotoRecord, RawTagEntry, RawWriteMode, WritePolicy};

use crate::coords::{parse_smart_coordinates, valid_lat_lon};
use crate::i18n::Texts;
use crate::theme::{
    draw_star_glyph, format_badge_colors, section_heading, segmented_button, segmented_frame,
    Palette,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InspectorTab {
    #[default]
    AllTags,
    EditFields,
}

#[derive(Default)]
pub struct InspectorDraft {
    pub for_path: Option<std::path::PathBuf>,
    pub tab: InspectorTab,
    pub lat: String,
    pub lon: String,
    pub alt: String,
    pub heading: String,
    pub gps_error: Option<String>,
    pub sublocation: String,
    pub city: String,
    pub state: String,
    pub country: String,
    pub country_code: String,
    pub caption: String,
    pub keywords: String,
    pub foreign_keys: String,
    pub rating: i8,
    pub date_shift_secs: String,
    pub tag_search: String,
}

impl InspectorDraft {
    pub fn load_from(&mut self, p: &PhotoRecord) {
        self.for_path = Some(p.path.clone());
        self.gps_error = None;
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
        self.caption = p.editorial.caption.clone().unwrap_or_default();
        self.keywords = p.editorial.keywords.join(", ");
        self.foreign_keys = p.editorial.foreign_keys.join(", ");
        self.rating = p.editorial.rating.unwrap_or(0);
        self.date_shift_secs.clear();
    }
}

#[derive(Default)]
pub struct InspectorAction {
    pub apply_patch: Option<MetadataPatch>,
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
    policy: &mut WritePolicy,
    pal: &Palette,
    txt: &Texts,
) -> InspectorAction {
    let mut action = InspectorAction::default();
    let Some(photo) = active_photo else {
        ui.centered_and_justified(|ui| {
            ui.label(
                RichText::new(txt.t(
                    "Выберите кадр для просмотра координат и всех тегов EXIF / IPTC / XMP",
                    "Select a photo to inspect coordinates and all EXIF / IPTC / XMP tags",
                ))
                .size(12.5)
                .color(pal.muted),
            );
        });
        return action;
    };

    if draft.for_path.as_ref() != Some(&photo.path) {
        draft.load_from(photo);
    }

    ui.spacing_mut().item_spacing.y = 6.0;

    // 1. Active Photo Summary Header
    ui.horizontal(|ui| {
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
                        .font(FontId::monospace(10.0))
                        .strong()
                        .color(fmt_fg),
                );
            });

        ui.add(
            egui::Label::new(
                RichText::new(&photo.file_name)
                    .size(13.0)
                    .strong()
                    .color(pal.fg),
            )
            .truncate(),
        );

        if is_dirty {
            ui.label(
                RichText::new(txt.t("● изм.", "● dirty"))
                    .size(11.0)
                    .strong()
                    .color(pal.dirty),
            );
        } else if photo.geo.is_some() {
            ui.label(RichText::new("● GPS").size(11.0).color(pal.tagged));
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let preview_lbl = if photo.format.is_video() {
                txt.t("Плеер", "Play")
            } else {
                txt.t("Просмотр", "Preview")
            };
            if ui
                .button(RichText::new(preview_lbl).size(11.5))
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked()
            {
                if photo.format.is_video() {
                    action.open_external_video = true;
                } else {
                    action.open_preview = true;
                }
            }
            if selected_count > 1 {
                egui::Frame::NONE
                    .fill(pal.pill_active_bg)
                    .corner_radius(CornerRadius::same(4))
                    .stroke(Stroke::new(1.0, pal.primary))
                    .inner_margin(egui::Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("{selected_count} {}", txt.t("выбр.", "sel")))
                                .size(10.5)
                                .strong()
                                .color(if pal.dark { pal.fg } else { pal.primary }),
                        );
                    });
            }
        });
    });

    // 2. Always-Visible Responsive GPS Quick-Edit Card (never overflows horizontally!)
    egui::Frame::NONE
        .fill(pal.card)
        .corner_radius(CornerRadius::same(8))
        .stroke(Stroke::new(
            1.0,
            if is_dirty { pal.dirty } else { pal.border },
        ))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
            let avail_w = ui.available_width();
            let lbl_w = 54.0_f32;
            let field_w = ((avail_w - lbl_w * 2.0 - 22.0) * 0.5).max(86.0);

            ui.horizontal(|ui| {
                ui.add_sized(
                    [lbl_w, 22.0],
                    egui::Label::new(
                        RichText::new(txt.t("Широта", "Lat"))
                            .size(11.0)
                            .color(pal.muted),
                    ),
                );
                let r_lat = ui.add(
                    egui::TextEdit::singleline(&mut draft.lat)
                        .desired_width(field_w)
                        .font(FontId::monospace(11.5))
                        .hint_text("45.923700"),
                );
                ui.add_sized(
                    [lbl_w, 22.0],
                    egui::Label::new(
                        RichText::new(txt.t("Долгота", "Lon"))
                            .size(11.0)
                            .color(pal.muted),
                    ),
                );
                let r_lon = ui.add(
                    egui::TextEdit::singleline(&mut draft.lon)
                        .desired_width(field_w)
                        .font(FontId::monospace(11.5))
                        .hint_text("6.869400"),
                );
                if r_lat.changed() || r_lon.changed() {
                    draft.gps_error = None;
                }
            });

            ui.horizontal(|ui| {
                ui.add_sized(
                    [lbl_w, 22.0],
                    egui::Label::new(
                        RichText::new(txt.t("Высота", "Alt (m)"))
                            .size(11.0)
                            .color(pal.muted),
                    ),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut draft.alt)
                        .desired_width(field_w)
                        .font(FontId::monospace(11.5))
                        .hint_text("m"),
                );
                ui.add_sized(
                    [lbl_w, 22.0],
                    egui::Label::new(
                        RichText::new(txt.t("Азимут", "Head °"))
                            .size(11.0)
                            .color(pal.muted),
                    ),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut draft.heading)
                        .desired_width(field_w)
                        .font(FontId::monospace(11.5))
                        .hint_text("0..360"),
                );
            });

            if let Some(err) = &draft.gps_error {
                ui.label(RichText::new(err).size(11.0).color(pal.danger));
            }

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
                let apply_btn = egui::Button::new(
                    RichText::new(txt.t("Применить", "Apply"))
                        .size(11.5)
                        .strong()
                        .color(pal.on_primary),
                )
                .fill(pal.primary)
                .corner_radius(CornerRadius::same(5))
                .min_size(Vec2::new(0.0, 24.0));

                if ui
                    .add(apply_btn)
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                {
                    match (
                        draft.lat.trim().parse::<f64>(),
                        draft.lon.trim().parse::<f64>(),
                    ) {
                        (Ok(la), Ok(lo)) if valid_lat_lon(la, lo) => {
                            draft.gps_error = None;
                            let mut patch = MetadataPatch {
                                lat: FieldPatch::Set(la),
                                lon: FieldPatch::Set(lo),
                                ..Default::default()
                            };
                            if let Ok(al) = draft.alt.trim().parse::<f64>() {
                                patch.altitude_m = FieldPatch::Set(al);
                            } else if draft.alt.trim().is_empty() {
                                patch.altitude_m = FieldPatch::Unchanged;
                            }
                            if let Ok(hd) = draft.heading.trim().parse::<f64>() {
                                patch.heading_deg = FieldPatch::Set(hd.rem_euclid(360.0));
                            }
                            action.apply_patch = Some(patch);
                        }
                        _ => {
                            draft.gps_error = Some(
                                txt.t(
                                    "Неверные координаты: широта -90..90, долгота -180..180",
                                    "Invalid coordinates: lat -90..90, lon -180..180",
                                )
                                .to_string(),
                            );
                        }
                    }
                }

                if ui
                    .add(
                        egui::Button::new(RichText::new(txt.geocode_offline()).size(11.5))
                            .min_size(Vec2::new(0.0, 24.0)),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(txt.t(
                        "Определить город и страну офлайн (<1 мкс)",
                        "Reverse-geocode city & country offline (<1 µs)",
                    ))
                    .clicked()
                {
                    action.reverse_geocode_selected = true;
                }

                if ui
                    .add_enabled(
                        photo.geo.is_some(),
                        egui::Button::new(RichText::new(txt.copy_gps()).size(11.5))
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
                        egui::Button::new(RichText::new(txt.paste_gps()).size(11.5))
                            .min_size(Vec2::new(0.0, 24.0)),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(txt.t(
                        "Умная вставка из буфера обмена (десятичные, DMS, Google Maps / OSM URL)",
                        "Smart Paste from clipboard (decimal, DMS, Google Maps / OSM URL)",
                    ))
                    .clicked()
                {
                    let raw_text = read_os_clipboard().unwrap_or_else(|| draft.lat.clone());
                    if let Some((la, lo)) = parse_smart_coordinates(&raw_text) {
                        draft.lat = format!("{la:.6}");
                        draft.lon = format!("{lo:.6}");
                        draft.gps_error = None;
                        action.apply_patch = Some(MetadataPatch {
                            lat: FieldPatch::Set(la),
                            lon: FieldPatch::Set(lo),
                            ..Default::default()
                        });
                    } else {
                        draft.gps_error = Some(
                            txt.t(
                                "В буфере обмена не найдены координаты",
                                "No valid coordinates found in clipboard",
                            )
                            .to_string(),
                        );
                    }
                }

                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(txt.clear_gps())
                                .size(11.5)
                                .color(pal.danger),
                        )
                        .min_size(Vec2::new(0.0, 24.0)),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                {
                    draft.gps_error = None;
                    action.apply_patch = Some(MetadataPatch::clear_geo());
                }

                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(txt.scrub_all())
                                .size(11.5)
                                .color(pal.danger),
                        )
                        .min_size(Vec2::new(0.0, 24.0)),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(txt.t(
                        "Стереть GPS и все поля адреса IPTC/XMP (приватность)",
                        "Clear GPS and all IPTC/XMP location fields (privacy scrub)",
                    ))
                    .clicked()
                {
                    draft.gps_error = None;
                    let mut p = MetadataPatch::clear_geo();
                    p.sublocation = FieldPatch::Clear;
                    p.city = FieldPatch::Clear;
                    p.state = FieldPatch::Clear;
                    p.country = FieldPatch::Clear;
                    p.country_code = FieldPatch::Clear;
                    action.apply_patch = Some(p);
                }
            });
        });

    // 3. Clean 2-Tab Segmented Switcher (All Tags default + Location & Editorial)
    ui.horizontal(|ui| {
        segmented_frame(pal).show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let tags_lbl = format!("{} ({})", txt.tab_all_tags(), all_tags.len());
            if segmented_button(ui, draft.tab == InspectorTab::AllTags, &tags_lbl, pal).clicked() {
                draft.tab = InspectorTab::AllTags;
            }
            if segmented_button(
                ui,
                draft.tab == InspectorTab::EditFields,
                txt.tab_edit_fields(),
                pal,
            )
            .clicked()
            {
                draft.tab = InspectorTab::EditFields;
            }
        });

        if draft.tab == InspectorTab::AllTags {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !draft.tag_search.is_empty()
                    && ui
                        .small_button("×")
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                {
                    draft.tag_search.clear();
                }
                ui.add(
                    egui::TextEdit::singleline(&mut draft.tag_search)
                        .desired_width(145.0)
                        .font(FontId::proportional(11.5))
                        .hint_text(txt.t("Поиск тегов...", "Filter tags...")),
                );
            });
        }
    });

    // 4. Active Tab Content (generous full remaining scroll area!)
    match draft.tab {
        InspectorTab::AllTags => {
            show_all_tags_tab(ui, all_tags, is_dirty, &draft.tag_search, pal, txt);
        }
        InspectorTab::EditFields => {
            show_edit_fields_tab(ui, draft, policy, pal, txt, &mut action);
        }
    }

    action
}

fn show_all_tags_tab(
    ui: &mut Ui,
    all_tags: &[RawTagEntry],
    is_dirty: bool,
    search: &str,
    pal: &Palette,
    txt: &Texts,
) {
    let needle = search.trim().to_lowercase();
    let group_order = ["GPS", "Time", "Camera", "Image", "IPTC", "XMP", "File"];

    egui::ScrollArea::vertical()
        .id_salt("grs_all_tags_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            let mut rendered_any = false;
            let avail_row_w = ui.available_width();
            let tag_col_w = (avail_row_w * 0.40).clamp(140.0, 210.0);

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
                let g_col = if group == "GPS" {
                    pal.tagged
                } else {
                    pal.primary
                };
                egui::CollapsingHeader::new(
                    RichText::new(format!("{group_title}  ({})", items.len()))
                        .size(11.5)
                        .strong()
                        .color(g_col),
                )
                .id_salt(("grs_tag_grp", group))
                .default_open(true)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (idx, entry) in items.iter().enumerate() {
                        let is_gps = group == "GPS"
                            || entry.tag.to_ascii_lowercase().contains("gps")
                            || entry.tag.to_ascii_lowercase().contains("location");
                        let is_warn = entry.tag.to_ascii_lowercase().contains("warn");
                        let row_bg = if is_warn {
                            pal.warn_row_bg
                        } else if is_dirty && is_gps {
                            pal.dirty_row_bg
                        } else if is_gps {
                            pal.gps_row_bg
                        } else if idx % 2 == 1 {
                            pal.card
                        } else {
                            egui::Color32::TRANSPARENT
                        };
                        egui::Frame::NONE
                            .fill(row_bg)
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(egui::Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.set_min_width((avail_row_w - 28.0).max(200.0));
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 10.0;
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(tag_col_w, 16.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.set_min_width(tag_col_w);
                                            ui.set_max_width(tag_col_w);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&entry.tag)
                                                        .font(FontId::monospace(10.5))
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
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&entry.value)
                                                .font(FontId::monospace(10.5))
                                                .color(if is_dirty && is_gps {
                                                    pal.dirty
                                                } else {
                                                    pal.fg
                                                }),
                                        )
                                        .wrap(),
                                    );
                                });
                            });
                    }
                });
                ui.add_space(4.0);
            }

            if !rendered_any {
                ui.add_space(18.0);
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new(if all_tags.is_empty() {
                            txt.t("Загрузка метаданных...", "Loading metadata tags...")
                        } else {
                            txt.t("Совпадений не найдено", "No matching tags")
                        })
                        .size(12.0)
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
            ui.spacing_mut().item_spacing.y = 10.0;
            let lbl_w = 96.0_f32;
            let field_w = (ui.available_width() - lbl_w - 34.0).max(140.0);

            // Section A: IPTC / XMP Location Hierarchy
            egui::Frame::NONE
                .fill(pal.card)
                .corner_radius(CornerRadius::same(8))
                .stroke(Stroke::new(1.0, pal.border))
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    section_heading(
                        ui,
                        txt.t("Местоположение IPTC / XMP", "IPTC / XMP Location"),
                        pal,
                    );
                    for (label, value, width) in [
                        (txt.t("Район", "Sublocation"), &mut draft.sublocation, field_w),
                        (txt.t("Город", "City"), &mut draft.city, field_w),
                        (txt.t("Регион", "State"), &mut draft.state, field_w),
                        (txt.t("Страна", "Country"), &mut draft.country, field_w),
                        (txt.t("Код (ISO)", "Country Code"), &mut draft.country_code, 84.0),
                    ] {
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [lbl_w, 22.0],
                                egui::Label::new(
                                    RichText::new(label).size(11.5).color(pal.muted),
                                ),
                            );
                            ui.add(
                                egui::TextEdit::singleline(value)
                                    .desired_width(width)
                                    .font(FontId::proportional(11.5)),
                            );
                        });
                    }
                    if ui
                        .button(
                            RichText::new(txt.t("Применить адрес", "Apply Location"))
                                .size(11.5)
                                .color(pal.primary),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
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
                });

            // Section B: Editorial, Keywords, Rating & Date Shift
            egui::Frame::NONE
                .fill(pal.card)
                .corner_radius(CornerRadius::same(8))
                .stroke(Stroke::new(1.0, pal.border))
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    section_heading(
                        ui,
                        txt.t("Описание, рейтинг и дата", "Editorial, Rating & Date"),
                        pal,
                    );
                    for (label, value, hint) in [
                        (txt.t("Описание", "Caption"), &mut draft.caption, ""),
                        (
                            txt.t("Теги / слова", "Keywords"),
                            &mut draft.keywords,
                            "alps, winter, portrait",
                        ),
                        ("ForeignKeys", &mut draft.foreign_keys, "ID-1, ID-2"),
                        (
                            txt.t("Сдвиг даты (с)", "Date shift (s)"),
                            &mut draft.date_shift_secs,
                            "+3600 / -120",
                        ),
                    ] {
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [lbl_w, 22.0],
                                egui::Label::new(
                                    RichText::new(label).size(11.5).color(pal.muted),
                                ),
                            );
                            ui.add(
                                egui::TextEdit::singleline(value)
                                    .desired_width(field_w)
                                    .hint_text(hint),
                            );
                        });
                    }

                    // Interactive vector star rating row
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [lbl_w, 22.0],
                            egui::Label::new(
                                RichText::new(txt.t("Рейтинг", "Rating"))
                                    .size(11.5)
                                    .color(pal.muted),
                            ),
                        );
                        for star in 1..=5_i8 {
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::new(22.0, 22.0), egui::Sense::click());
                            let filled = star <= draft.rating;
                            draw_star_glyph(
                                ui.painter(),
                                rect.center(),
                                7.5,
                                filled,
                                if filled { pal.dirty } else { pal.muted },
                            );
                            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                draft.rating = if draft.rating == star { 0 } else { star };
                            }
                        }
                        if draft.rating > 0
                            && ui
                                .small_button("×")
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                        {
                            draft.rating = 0;
                        }
                    });

                    if ui
                        .button(
                            RichText::new(txt.t("Применить поля", "Apply Editorial"))
                                .size(11.5)
                                .color(pal.primary),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        let split_list = |s: &str| -> Vec<String> {
                            s.split(',')
                                .map(|v| v.trim().to_string())
                                .filter(|v| !v.is_empty())
                                .collect()
                        };
                        let mut p = MetadataPatch {
                            caption: if draft.caption.trim().is_empty() {
                                FieldPatch::Clear
                            } else {
                                FieldPatch::Set(draft.caption.trim().to_string())
                            },
                            rating: if draft.rating == 0 {
                                FieldPatch::Clear
                            } else {
                                FieldPatch::Set(draft.rating)
                            },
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

            // Section C: Lossless Write Policy
            egui::Frame::NONE
                .fill(pal.card)
                .corner_radius(CornerRadius::same(8))
                .stroke(Stroke::new(1.0, pal.border))
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    section_heading(ui, txt.t("Политика записи", "Write Policy"), pal);
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut policy.preserve_mtime, txt.keep_mtime());
                        ui.checkbox(
                            &mut policy.create_backup,
                            txt.t("Резервная копия", "Backup"),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("RAW:").size(11.5).color(pal.muted));
                        segmented_frame(pal).show(ui, |ui| {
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
