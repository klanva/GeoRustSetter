use egui::{CornerRadius, FontId, RichText, Ui};
use grs_core::{FieldPatch, MetadataPatch, PhotoRecord, RawTagEntry, RawWriteMode, WritePolicy};

use crate::coords::parse_smart_coordinates;
use crate::i18n::Texts;
use crate::theme::Palette;

#[derive(Default)]
pub struct InspectorDraft {
    pub for_path: Option<std::path::PathBuf>,
    pub lat: String,
    pub lon: String,
    pub alt: String,
    pub heading: String,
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
                    "Выберите фото для просмотра и правки всех тегов EXIF / IPTC / XMP",
                    "Select a photo to inspect and edit all EXIF / IPTC / XMP tags",
                ))
                .size(12.0)
                .color(pal.muted),
            );
        });
        return action;
    };

    if draft.for_path.as_ref() != Some(&photo.path) {
        draft.load_from(photo);
    }

    egui::ScrollArea::vertical()
        .id_salt("grs_inspector_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;

            // Header bar with filename + quick preview / video button
            ui.horizontal(|ui| {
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
                        RichText::new(txt.t("● не сохранено", "● unsaved"))
                            .size(11.0)
                            .color(pal.dirty),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if photo.format.is_video() {
                        if ui.small_button(txt.t("Плеер", "Play Video")).clicked() {
                            action.open_external_video = true;
                        }
                    } else if ui.small_button(txt.t("Просмотр", "Preview")).clicked() {
                        action.open_preview = true;
                    }
                    if selected_count > 1 {
                        ui.label(
                            RichText::new(format!(
                                "{}: {selected_count}",
                                txt.t("Выбрано", "Selected")
                            ))
                            .size(11.0)
                            .color(pal.primary),
                        );
                    }
                });
            });

            // 1. Editable GPS & Quick Actions
            egui::CollapsingHeader::new(
                RichText::new(txt.t("Координаты GPS и направление", "GPS & Orientation"))
                    .size(12.0)
                    .strong()
                    .color(pal.tagged),
            )
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("grs_gps_grid")
                    .min_col_width(108.0)
                    .num_columns(4)
                    .spacing([6.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(txt.t("Широта", "Lat"))
                                .size(11.0)
                                .color(pal.muted),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.lat)
                                .desired_width(110.0)
                                .font(FontId::monospace(11.5)),
                        );
                        ui.label(
                            RichText::new(txt.t("Долгота", "Lon"))
                                .size(11.0)
                                .color(pal.muted),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.lon)
                                .desired_width(110.0)
                                .font(FontId::monospace(11.5)),
                        );
                        ui.end_row();

                        ui.label(
                            RichText::new(txt.t("Высота (м)", "Alt (m)"))
                                .size(11.0)
                                .color(pal.muted),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.alt)
                                .desired_width(110.0)
                                .font(FontId::monospace(11.5)),
                        );
                        ui.label(
                            RichText::new(txt.t("Азимут (°)", "Heading (°)"))
                                .size(11.0)
                                .color(pal.muted),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.heading)
                                .desired_width(110.0)
                                .font(FontId::monospace(11.5)),
                        );
                        ui.end_row();
                    });

                ui.horizontal_wrapped(|ui| {
                    if ui
                        .small_button(
                            RichText::new(txt.t("Применить GPS", "Apply GPS")).color(pal.primary),
                        )
                        .clicked()
                    {
                        if let (Ok(la), Ok(lo)) = (
                            draft.lat.trim().parse::<f64>(),
                            draft.lon.trim().parse::<f64>(),
                        ) {
                            if !crate::coords::valid_lat_lon(la, lo) {
                                ui.label(
                                    RichText::new(
                                        txt.t("Неверные координаты", "Invalid coordinates"),
                                    )
                                    .color(pal.danger),
                                );
                                return;
                            }
                            let mut patch = MetadataPatch {
                                lat: FieldPatch::Set(la),
                                lon: FieldPatch::Set(lo),
                                ..Default::default()
                            };
                            if let Ok(al) = draft.alt.trim().parse::<f64>() {
                                patch.altitude_m = FieldPatch::Set(al);
                            }
                            if let Ok(hd) = draft.heading.trim().parse::<f64>() {
                                patch.heading_deg = FieldPatch::Set(hd.rem_euclid(360.0));
                            }
                            action.apply_patch = Some(patch);
                        }
                    }
                    if ui.small_button(txt.geocode_offline()).clicked() {
                        action.reverse_geocode_selected = true;
                    }
                    if ui.small_button(txt.copy_gps()).clicked() {
                        if let Some(g) = &photo.geo {
                            action.copy_gps = Some(format!("{:.6}, {:.6}", g.lat, g.lon));
                        }
                    }
                    if ui.small_button(txt.paste_gps()).clicked() {
                        // Trigger clipboard read via egui input or direct paste from lat box
                        if let Some((la, lo)) = parse_smart_coordinates(&draft.lat) {
                            draft.lat = format!("{la:.6}");
                            draft.lon = format!("{lo:.6}");
                            action.apply_patch = Some(MetadataPatch {
                                lat: FieldPatch::Set(la),
                                lon: FieldPatch::Set(lo),
                                ..Default::default()
                            });
                        }
                    }
                    if ui
                        .small_button(RichText::new(txt.clear_gps()).color(pal.danger))
                        .clicked()
                    {
                        action.apply_patch = Some(MetadataPatch::clear_geo());
                    }
                    if ui
                        .small_button(RichText::new(txt.scrub_all()).color(pal.danger))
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
            });

            // 2. IPTC / XMP Location Hierarchy
            egui::CollapsingHeader::new(
                RichText::new(txt.t("Местоположение IPTC / XMP", "IPTC / XMP Location"))
                    .size(12.0)
                    .strong()
                    .color(pal.fg),
            )
            .default_open(false)
            .show(ui, |ui| {
                egui::Grid::new("grs_loc_grid")
                    .num_columns(2)
                    .spacing([6.0, 4.0])
                    .show(ui, |ui| {
                        let w = (ui.available_width() - 95.0).max(160.0);
                        ui.label(
                            RichText::new(txt.t("Район", "Sublocation"))
                                .size(11.0)
                                .color(pal.muted),
                        );
                        ui.add(egui::TextEdit::singleline(&mut draft.sublocation).desired_width(w));
                        ui.end_row();
                        ui.label(
                            RichText::new(txt.t("Город", "City"))
                                .size(11.0)
                                .color(pal.muted),
                        );
                        ui.add(egui::TextEdit::singleline(&mut draft.city).desired_width(w));
                        ui.end_row();
                        ui.label(
                            RichText::new(txt.t("Регион", "State"))
                                .size(11.0)
                                .color(pal.muted),
                        );
                        ui.add(egui::TextEdit::singleline(&mut draft.state).desired_width(w));
                        ui.end_row();
                        ui.label(
                            RichText::new(txt.t("Страна", "Country"))
                                .size(11.0)
                                .color(pal.muted),
                        );
                        ui.add(egui::TextEdit::singleline(&mut draft.country).desired_width(w));
                        ui.end_row();
                        ui.label(
                            RichText::new(txt.t("Код (ISO)", "Code (ISO)"))
                                .size(11.0)
                                .color(pal.muted),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.country_code)
                                .desired_width(80.0)
                                .font(FontId::monospace(11.5)),
                        );
                        ui.end_row();
                    });
                if ui
                    .small_button(
                        RichText::new(txt.t("Применить адрес", "Apply Location"))
                            .color(pal.primary),
                    )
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

            // 3. Editorial, Dates, ForeignKeys & Write Policy
            egui::CollapsingHeader::new(
                RichText::new(txt.t(
                    "Описание, рейтинг, сдвиг даты и запись",
                    "Editorial, Date Shift & Write Policy",
                ))
                .size(12.0)
                .strong()
                .color(pal.fg),
            )
            .default_open(false)
            .show(ui, |ui| {
                let w = (ui.available_width() - 105.0).max(150.0);
                egui::Grid::new("grs_edit_grid")
                    .num_columns(2)
                    .spacing([6.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(txt.t("Описание", "Caption"))
                                .size(11.0)
                                .color(pal.muted),
                        );
                        ui.add(egui::TextEdit::singleline(&mut draft.caption).desired_width(w));
                        ui.end_row();
                        ui.label(
                            RichText::new(txt.t("Ключевые слова", "Keywords"))
                                .size(11.0)
                                .color(pal.muted),
                        );
                        ui.add(egui::TextEdit::singleline(&mut draft.keywords).desired_width(w));
                        ui.end_row();
                        ui.label(RichText::new("ForeignKeys").size(11.0).color(pal.muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.foreign_keys).desired_width(w),
                        );
                        ui.end_row();
                        ui.label(
                            RichText::new(txt.t("Сдвиг даты (с)", "Date shift (s)"))
                                .size(11.0)
                                .color(pal.muted),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut draft.date_shift_secs)
                                .desired_width(90.0)
                                .font(FontId::monospace(11.0))
                                .hint_text("+3600 / -120"),
                        );
                        ui.end_row();
                        ui.label(
                            RichText::new(txt.t("Рейтинг", "Rating"))
                                .size(11.0)
                                .color(pal.muted),
                        );
                        ui.horizontal(|ui| {
                            for star in 0..=5_i8 {
                                let lbl = star.to_string();
                                let col = if star > 0 && star <= draft.rating {
                                    pal.dirty
                                } else {
                                    pal.muted
                                };
                                if ui.small_button(RichText::new(lbl).color(col)).clicked() {
                                    draft.rating = star;
                                }
                            }
                        });
                        ui.end_row();
                    });
                ui.horizontal(|ui| {
                    if ui
                        .small_button(
                            RichText::new(txt.t("Применить поля", "Apply Editorial"))
                                .color(pal.primary),
                        )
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
                    ui.checkbox(&mut policy.preserve_mtime, txt.keep_mtime());
                    ui.checkbox(
                        &mut policy.create_backup,
                        txt.t("Резервная копия", "Backup"),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("RAW:").size(11.0).color(pal.muted));
                    ui.selectable_value(
                        &mut policy.raw_mode,
                        RawWriteMode::XmpSidecar,
                        txt.t("XMP-сайдкар (<1 мс)", "XMP Sidecar (<1 ms)"),
                    );
                    ui.selectable_value(
                        &mut policy.raw_mode,
                        RawWriteMode::ExifToolEmbedded,
                        txt.t("Внутрь RAW (ExifTool)", "Embed RAW (ExifTool)"),
                    );
                });
            });

            ui.separator();

            // 4. FULL HIGHLIGHTED ALL EXIF / GPS / IPTC / XMP TAGS PANEL (GeoSetter-style, expanded by default!)
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{} ({})", txt.all_tags_header(), all_tags.len()))
                        .size(12.0)
                        .strong()
                        .color(pal.fg),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.tag_search)
                            .desired_width(135.0)
                            .hint_text(txt.t("Фильтр тегов...", "Filter tags...")),
                    );
                });
            });

            let needle = draft.tag_search.trim().to_lowercase();
            let group_order = ["GPS", "Time", "Camera", "Image", "IPTC", "XMP", "File"];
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
                        .size(11.5)
                        .strong()
                        .color(g_col),
                )
                .id_salt(("grs_tag_grp", group))
                .default_open(true)
                .show(ui, |ui| {
                    for entry in items {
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
                        } else {
                            egui::Color32::TRANSPARENT
                        };
                        egui::Frame::NONE
                            .fill(row_bg)
                            .corner_radius(CornerRadius::same(3))
                            .inner_margin(egui::Margin::symmetric(5, 2))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [145.0, 15.0],
                                        egui::Label::new(
                                            RichText::new(&entry.tag)
                                                .font(FontId::monospace(10.5))
                                                .color(if is_gps { pal.tagged } else { pal.muted }),
                                        )
                                        .truncate(),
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
            }
        });

    action
}
