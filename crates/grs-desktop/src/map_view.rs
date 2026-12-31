use std::collections::HashSet;
use std::path::PathBuf;

use egui::{
    Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, RichText, Shape, Stroke, Ui, Vec2,
};
use grs_core::PhotoRecord;
use grs_geo::{cluster_viewport, BBox, ClusterOptions, GeoPin, Track};
use walkers::sources::{Attribution, OpenStreetMap, OpenTopoMap, TileUrls};
use walkers::{lat_lon, HttpOptions, HttpTiles, Map, MapMemory, Position, TileId};

use crate::coords::parse_smart_coordinates;
use crate::i18n::Texts;
use crate::theme::{
    draw_minus_glyph, draw_plus_glyph, pill_button, segmented_button, segmented_frame,
    small_icon_button, Palette,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BasemapKind {
    #[default]
    Satellite,
    Osm,
    DarkOsm,
    Topo,
}

/// Zero-API-key Esri World Imagery satellite tile source.
struct EsriSatellite;

impl TileUrls for EsriSatellite {
    fn tile_url(&self, tile_id: TileId) -> String {
        format!(
            "https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{}/{}/{}",
            tile_id.zoom, tile_id.y, tile_id.x
        )
    }

    fn attribution(&self) -> Attribution {
        Attribution {
            text: "Esri World Imagery",
            url: "https://www.esri.com/",
            logo_light: None,
            logo_dark: None,
        }
    }

    fn max_zoom(&self) -> u8 {
        18
    }
}

pub struct MapState {
    pub memory: MapMemory,
    pub basemap: BasemapKind,
    pub tiles_satellite: HttpTiles,
    pub tiles_osm: HttpTiles,
    pub tiles_topo: HttpTiles,
    pub clustered: bool,
    pub click_to_tag: bool,
    pub quick_coord_input: String,
    pub quick_coord_error: Option<String>,
    pub last_center: Position,
}

impl MapState {
    pub fn new(ctx: &egui::Context, cache_root: PathBuf) -> Self {
        let mut memory = MapMemory::default();
        let _ = memory.set_zoom(12.0);
        let default_pos = lat_lon(45.9237, 6.8694);
        memory.center_at(default_pos);

        let make_opts = |sub: &str| HttpOptions {
            cache: Some(cache_root.join(sub)),
            ..Default::default()
        };

        Self {
            memory,
            basemap: BasemapKind::Satellite,
            tiles_satellite: HttpTiles::with_options(EsriSatellite, make_opts("sat"), ctx.clone()),
            tiles_osm: HttpTiles::with_options(OpenStreetMap, make_opts("osm"), ctx.clone()),
            tiles_topo: HttpTiles::with_options(
                OpenTopoMap(walkers::sources::OpenTopoServer::A),
                make_opts("topo"),
                ctx.clone(),
            ),
            clustered: false,
            click_to_tag: false,
            quick_coord_input: String::new(),
            quick_coord_error: None,
            last_center: default_pos,
        }
    }

    pub fn current_center(&self) -> Position {
        self.memory.detached().unwrap_or(self.last_center)
    }

    pub fn focus_lat_lon(&mut self, lat: f64, lon: f64, min_zoom: Option<f64>) {
        let pos = lat_lon(lat, lon);
        self.last_center = pos;
        self.memory.center_at(pos);
        if let Some(z) = min_zoom {
            if self.memory.zoom() < z {
                let _ = self.memory.set_zoom(z);
            }
        }
    }

    pub fn fit_photos(&mut self, photos: &[PhotoRecord]) {
        let mut min_lat = 90.0_f64;
        let mut max_lat = -90.0_f64;
        let mut min_lon = 180.0_f64;
        let mut max_lon = -180.0_f64;
        let mut count = 0usize;
        for p in photos {
            if let Some(g) = &p.geo {
                min_lat = min_lat.min(g.lat);
                max_lat = max_lat.max(g.lat);
                min_lon = min_lon.min(g.lon);
                max_lon = max_lon.max(g.lon);
                count += 1;
            }
        }
        if count == 0 {
            return;
        }
        let clat = (min_lat + max_lat) * 0.5;
        let clon = (min_lon + max_lon) * 0.5;
        let span = (max_lat - min_lat).max(max_lon - min_lon).max(0.01);
        let zoom = (8.5 - span.log2()).clamp(2.5, 14.5);
        self.last_center = lat_lon(clat, clon);
        self.memory.center_at(self.last_center);
        let _ = self.memory.set_zoom(zoom);
    }
}

#[derive(Default)]
pub struct MapAction {
    pub clicked_photo: Option<PathBuf>,
    pub dropped_photo: Option<PathBuf>,
    pub hovered_photo: Option<PathBuf>,
    pub tag_selected_at: Option<(f64, f64)>,
}

#[allow(clippy::too_many_arguments)]
pub fn show_map_pane(
    ui: &mut Ui,
    map_state: &mut MapState,
    photos: &[PhotoRecord],
    dirty_paths: &HashSet<PathBuf>,
    selected_paths: &HashSet<PathBuf>,
    active_path: Option<&PathBuf>,
    hovered_path: Option<&PathBuf>,
    tracks: &[Track],
    pal: &Palette,
    txt: &Texts,
) -> MapAction {
    let mut action = MapAction::default();

    // Clean Top Map Control Bar
    egui::Frame::NONE
        .fill(pal.surface)
        .inner_margin(egui::Margin::symmetric(8, 5))
        .stroke(Stroke::new(1.0, pal.subtle_border))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);

                segmented_frame(pal).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (kind, label) in [
                        (BasemapKind::Satellite, txt.satellite()),
                        (BasemapKind::Osm, "OSM"),
                        (BasemapKind::DarkOsm, txt.dark_osm()),
                        (BasemapKind::Topo, txt.topo()),
                    ] {
                        if segmented_button(ui, map_state.basemap == kind, label, pal).clicked() {
                            map_state.basemap = kind;
                        }
                    }
                });

                segmented_frame(pal).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if segmented_button(ui, !map_state.clustered, txt.all_pins(), pal).clicked() {
                        map_state.clustered = false;
                    }
                    if segmented_button(ui, map_state.clustered, txt.clustered(), pal).clicked() {
                        map_state.clustered = true;
                    }
                });

                if pill_button(
                    ui,
                    map_state.click_to_tag,
                    txt.click_to_tag(),
                    pal.dirty,
                    pal,
                )
                .on_hover_text(txt.t(
                    "ЛКМ по карте привяжет выбранные фото (ПКМ работает всегда)",
                    "Left-click map to tag selected photos (right-click always tags)",
                ))
                .clicked()
                {
                    map_state.click_to_tag = !map_state.click_to_tag;
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if ui
                        .add(
                            egui::Button::new(RichText::new(txt.fit_pins()).size(11.0))
                                .min_size(Vec2::new(0.0, 24.0)),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        map_state.fit_photos(photos);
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
                        let _ = map_state.memory.zoom_in();
                    }
                    if small_icon_button(
                        ui,
                        Vec2::new(24.0, 24.0),
                        txt.t("Отдалить", "Zoom out"),
                        pal,
                        draw_minus_glyph,
                    )
                    .clicked()
                    {
                        let _ = map_state.memory.zoom_out();
                    }
                });
            });
        });

    let bottom_h = if map_state.quick_coord_error.is_some() {
        56.0
    } else {
        36.0
    };
    let avail = ui.available_size();
    let map_h = (avail.y - bottom_h).max(150.0);

    let mut zoom_to_cluster: Option<(f64, f64, f64)> = None;

    ui.allocate_ui(Vec2::new(avail.x, map_h), |ui| {
        let tiles: &mut dyn walkers::Tiles = match map_state.basemap {
            BasemapKind::Satellite => &mut map_state.tiles_satellite,
            BasemapKind::Osm | BasemapKind::DarkOsm => &mut map_state.tiles_osm,
            BasemapKind::Topo => &mut map_state.tiles_topo,
        };
        let is_dark_osm = map_state.basemap == BasemapKind::DarkOsm;
        let is_clustered = map_state.clustered;
        let click_to_tag = map_state.click_to_tag;
        let my_pos = map_state.last_center;

        Map::new(Some(tiles), &mut map_state.memory, my_pos)
            .zoom_with_ctrl(false)
            .show(ui, |ui, response, projector, map_memory| {
                let rect = projector.map_rect();
                let painter = ui.painter_at(rect);

                if is_dark_osm {
                    painter.rect_filled(
                        rect,
                        CornerRadius::ZERO,
                        Color32::from_rgba_unmultiplied(12, 14, 22, 115),
                    );
                }

                // 1. GPX / KML / FIT / NMEA track polylines
                let track_stroke =
                    Stroke::new(2.6, Color32::from_rgba_unmultiplied(56, 189, 248, 235));
                for track in tracks {
                    for seg in &track.segments {
                        if seg.points.len() < 2 {
                            continue;
                        }
                        let pts: Vec<Pos2> = seg
                            .points
                            .iter()
                            .map(|pt| projector.project(lat_lon(pt.lat, pt.lon)).to_pos2())
                            .collect();
                        painter.add(Shape::line(pts, track_stroke));
                    }
                }

                // 2. Active photo Camera FOV Azimuth Cone
                if let Some(ap) = active_path {
                    if let Some(photo) = photos.iter().find(|p| &p.path == ap) {
                        if let Some(geo) = &photo.geo {
                            if let Some(heading) = geo.heading_deg {
                                let origin = projector.project(lat_lon(geo.lat, geo.lon)).to_pos2();
                                let fov = photo.camera.horizontal_fov_deg().unwrap_or(54.0) as f64;
                                draw_fov_cone(&painter, origin, heading, fov, 76.0, pal.primary);
                            }
                        }
                    }
                }

                let pointer = ui.input(|i| i.pointer.hover_pos());
                let primary_click = response.clicked();
                let secondary_click = response.secondary_clicked();
                let mut hit_pin: Option<PathBuf> = None;
                let mut hit_cluster: Option<(f64, f64)> = None;
                let mut hovered_pin_info: Option<(Pos2, &PhotoRecord)> = None;

                // 3. Pins (All Pins default or Rust-clustered mode)
                if is_clustered {
                    let top_left = projector.unproject(rect.min.to_vec2());
                    let bot_right = projector.unproject(rect.max.to_vec2());
                    let bbox = BBox::new(
                        bot_right.y().min(top_left.y()),
                        top_left.x().min(bot_right.x()),
                        bot_right.y().max(top_left.y()),
                        top_left.x().max(bot_right.x()),
                    );
                    let mut geo_pins = Vec::new();
                    for (idx, p) in photos.iter().enumerate() {
                        if let Some(g) = &p.geo {
                            geo_pins.push(GeoPin {
                                id: idx as u64,
                                lat: g.lat,
                                lon: g.lon,
                            });
                        }
                    }
                    let opts = ClusterOptions {
                        zoom: map_memory.zoom().clamp(0.0, 22.0),
                        radius_px: 44.0,
                        max_cluster_zoom: 15.0,
                        max_member_ids: 16,
                    };
                    let clusters = cluster_viewport(&geo_pins, &bbox, &opts);
                    for c in clusters {
                        let screen = projector.project(lat_lon(c.lat, c.lon)).to_pos2();
                        if !rect.expand(24.0).contains(screen) {
                            continue;
                        }
                        if c.is_cluster {
                            let r = (13.0 + (c.count as f32).log2() * 2.5).min(24.0);
                            let is_ptr = pointer.is_some_and(|ptr| ptr.distance(screen) <= r + 3.0);
                            if is_ptr {
                                hit_cluster = Some((c.lat, c.lon));
                            }
                            if is_ptr {
                                painter.circle_filled(
                                    screen,
                                    r + 4.0,
                                    Color32::from_rgba_unmultiplied(14, 165, 233, 72),
                                );
                            }
                            painter.circle_filled(
                                screen,
                                r,
                                Color32::from_rgba_unmultiplied(14, 165, 233, 232),
                            );
                            painter.circle_stroke(screen, r, Stroke::new(2.0, Color32::WHITE));
                            painter.text(
                                screen,
                                egui::Align2::CENTER_CENTER,
                                c.count.to_string(),
                                FontId::monospace(11.0),
                                Color32::WHITE,
                            );
                        } else if let Some(p) = photos.get(c.representative_id as usize) {
                            if draw_single_pin(
                                &painter,
                                screen,
                                p,
                                dirty_paths,
                                selected_paths,
                                active_path,
                                hovered_path,
                                pal,
                                pointer,
                                &mut hit_pin,
                                &mut action.hovered_photo,
                            ) {
                                hovered_pin_info = Some((screen, p));
                            }
                        }
                    }
                } else {
                    let mut top_draw: Vec<(Pos2, &PhotoRecord)> = Vec::new();
                    for p in photos {
                        let Some(g) = &p.geo else {
                            continue;
                        };
                        let screen = projector.project(lat_lon(g.lat, g.lon)).to_pos2();
                        if !rect.expand(16.0).contains(screen) {
                            continue;
                        }
                        let is_top = active_path == Some(&p.path) || hovered_path == Some(&p.path);
                        if is_top {
                            top_draw.push((screen, p));
                        } else if draw_single_pin(
                            &painter,
                            screen,
                            p,
                            dirty_paths,
                            selected_paths,
                            active_path,
                            hovered_path,
                            pal,
                            pointer,
                            &mut hit_pin,
                            &mut action.hovered_photo,
                        ) {
                            hovered_pin_info = Some((screen, p));
                        }
                    }
                    for (screen, p) in top_draw {
                        if draw_single_pin(
                            &painter,
                            screen,
                            p,
                            dirty_paths,
                            selected_paths,
                            active_path,
                            hovered_path,
                            pal,
                            pointer,
                            &mut hit_pin,
                            &mut action.hovered_photo,
                        ) {
                            hovered_pin_info = Some((screen, p));
                        }
                    }
                }

                // Cursor feedback over map
                if response.hovered() {
                    if hit_pin.is_some() || hit_cluster.is_some() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    } else if click_to_tag {
                        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                    }
                }

                // 4. Pin Hover Tooltip Card (clamped inside map rect)
                if let Some((pin_pos, p)) = hovered_pin_info {
                    draw_pin_tooltip(&painter, rect, pin_pos, p, pal);
                }

                // 5. Pin / Cluster Click vs Drag-Drop vs Click-to-Tag
                if let Some(path) = response.dnd_release_payload::<PathBuf>() {
                    if let Some(pos) = pointer.filter(|pos| rect.contains(*pos)) {
                        let geo = projector.unproject(pos.to_vec2());
                        action.dropped_photo = Some((*path).clone());
                        action.tag_selected_at = Some((geo.y(), geo.x()));
                    }
                } else if primary_click {
                    if let Some(pin_path) = hit_pin {
                        action.clicked_photo = Some(pin_path);
                    } else if let Some((clat, clon)) = hit_cluster {
                        let next_z = (map_memory.zoom() + 2.0).min(16.0);
                        zoom_to_cluster = Some((clat, clon, next_z));
                    } else if click_to_tag {
                        if let Some(pos) = response.interact_pointer_pos() {
                            let geo = projector.unproject(pos.to_vec2());
                            action.tag_selected_at = Some((geo.y(), geo.x()));
                        }
                    }
                } else if secondary_click {
                    if let Some(pos) = response.interact_pointer_pos() {
                        let geo = projector.unproject(pos.to_vec2());
                        action.tag_selected_at = Some((geo.y(), geo.x()));
                    }
                }

                // 6. Dynamic-width Top-Left Legend Pill (never clips Russian or English text!)
                draw_dynamic_legend(&painter, rect, pal, txt);

                // Subtle bottom-right attribution
                let attr_text = match map_state.basemap {
                    BasemapKind::Satellite => "© Esri World Imagery",
                    BasemapKind::Osm | BasemapKind::DarkOsm => "© OpenStreetMap",
                    BasemapKind::Topo => "© OpenTopoMap",
                };
                let attr_galley = painter.layout_no_wrap(
                    attr_text.to_string(),
                    FontId::proportional(10.0),
                    pal.overlay_fg,
                );
                let attr_rect = Rect::from_min_size(
                    Pos2::new(
                        rect.max.x - attr_galley.size().x - 16.0,
                        rect.max.y - attr_galley.size().y - 10.0,
                    ),
                    attr_galley.size() + Vec2::new(10.0, 4.0),
                );
                painter.rect_filled(attr_rect, CornerRadius::same(4), pal.overlay_bg);
                painter.rect_stroke(
                    attr_rect,
                    CornerRadius::same(4),
                    Stroke::new(1.0, pal.overlay_border),
                    egui::StrokeKind::Inside,
                );
                painter.galley(
                    attr_rect.min + Vec2::new(5.0, 2.0),
                    attr_galley,
                    pal.overlay_fg,
                );
            });
    });

    if let Some((clat, clon, next_z)) = zoom_to_cluster {
        map_state.focus_lat_lon(clat, clon, Some(next_z));
    }

    // Bottom Smart Coordinate / Quick Jump Bar with inline validation
    egui::Frame::NONE
        .fill(pal.surface)
        .inner_margin(egui::Margin::symmetric(8, 5))
        .stroke(Stroke::new(1.0, pal.subtle_border))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
            ui.horizontal(|ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut map_state.quick_coord_input)
                        .desired_width((ui.available_width() - 154.0).max(100.0))
                        .font(FontId::monospace(11.5))
                        .hint_text("45.9237, 6.8694 | Google Maps URL | DMS"),
                );
                if resp.changed() {
                    map_state.quick_coord_error = None;
                }
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let sel_n = selected_paths.len().max(usize::from(active_path.is_some()));
                let btn_label = if sel_n > 0 {
                    format!("{} ({sel_n})", txt.t("Привязать", "Tag"))
                } else {
                    txt.t("Перейти", "Go").to_string()
                };
                if (ui
                    .add(
                        egui::Button::new(RichText::new(btn_label).size(11.5))
                            .min_size(Vec2::new(0.0, 24.0)),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                    || enter)
                    && !map_state.quick_coord_input.trim().is_empty()
                {
                    if let Some((la, lo)) = parse_smart_coordinates(&map_state.quick_coord_input) {
                        map_state.quick_coord_error = None;
                        map_state.focus_lat_lon(la, lo, Some(13.0));
                        if sel_n > 0 {
                            action.tag_selected_at = Some((la, lo));
                        }
                    } else {
                        map_state.quick_coord_error = Some(
                            txt.t(
                                "Формат не распознан — введите 45.9237, 6.8694, DMS или ссылку карты",
                                "Unrecognized format — enter 45.9237, 6.8694, DMS, or map URL",
                            )
                            .to_string(),
                        );
                    }
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new(txt.open_osm()).size(11.5))
                            .min_size(Vec2::new(0.0, 24.0)),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(txt.t("Открыть центр в OpenStreetMap", "Open in OpenStreetMap"))
                    .clicked()
                {
                    let pos = map_state.current_center();
                    let url = format!(
                        "https://www.openstreetmap.org/?mlat={:.6}&mlon={:.6}#map=14/{:.6}/{:.6}",
                        pos.y(),
                        pos.x(),
                        pos.y(),
                        pos.x()
                    );
                    let _ = open::that(url);
                }
            });
            if let Some(err) = &map_state.quick_coord_error {
                ui.label(RichText::new(err).size(10.5).color(pal.danger));
            }
        });

    action
}

fn draw_dynamic_legend(painter: &egui::Painter, rect: Rect, pal: &Palette, txt: &Texts) {
    let entries = [
        (pal.tagged, txt.legend_saved()),
        (pal.dirty, txt.legend_dirty()),
        (pal.primary, txt.legend_fov()),
    ];
    let galleys: Vec<_> = entries
        .iter()
        .map(|(col, lbl)| {
            (
                *col,
                painter.layout_no_wrap(
                    (*lbl).to_string(),
                    FontId::proportional(10.5),
                    pal.overlay_fg,
                ),
            )
        })
        .collect();
    let total_w: f32 = 16.0
        + galleys
            .iter()
            .map(|(_, g)| 12.0 + g.size().x + 12.0)
            .sum::<f32>();
    let legend_rect = Rect::from_min_size(
        rect.min + Vec2::new(10.0, 10.0),
        Vec2::new(total_w.min(rect.width() - 20.0), 26.0),
    );
    painter.rect_filled(legend_rect, CornerRadius::same(13), pal.overlay_bg);
    painter.rect_stroke(
        legend_rect,
        CornerRadius::same(13),
        Stroke::new(1.0, pal.overlay_border),
        egui::StrokeKind::Inside,
    );
    let cy = legend_rect.center().y;
    let mut x = legend_rect.min.x + 12.0;
    let lp = painter.with_clip_rect(legend_rect.shrink2(Vec2::new(6.0, 0.0)));
    for (dot_col, galley) in galleys {
        lp.circle_filled(Pos2::new(x, cy), 4.0, dot_col);
        let w = galley.size().x;
        lp.galley(
            Pos2::new(x + 8.0, cy - galley.size().y * 0.5),
            galley,
            pal.overlay_fg,
        );
        x += w + 22.0;
    }
}

fn draw_pin_tooltip(
    painter: &egui::Painter,
    map_rect: Rect,
    pin_pos: Pos2,
    p: &PhotoRecord,
    pal: &Palette,
) {
    let line1 = p.file_name.clone();
    let mut sub = Vec::new();
    if let Some(city) = &p.location.city {
        sub.push(city.clone());
    }
    if let Some(g) = &p.geo {
        if sub.is_empty() {
            sub.push(format!("{:.5}, {:.5}", g.lat, g.lon));
        }
        if let Some(alt) = g.altitude_m {
            sub.push(format!("{alt:.0} m"));
        }
        if let Some(hd) = g.heading_deg {
            sub.push(format!("{hd:.0}°"));
        }
    }
    let line2 = sub.join(" · ");

    let g1 = painter.layout_no_wrap(line1, FontId::proportional(11.5), pal.overlay_fg);
    let g2 = painter.layout_no_wrap(line2, FontId::monospace(10.0), pal.muted);

    let box_w = g1.size().x.max(g2.size().x) + 18.0;
    let box_h = g1.size().y + g2.size().y + 14.0;
    let mut min_x = pin_pos.x - box_w * 0.5;
    let mut min_y = pin_pos.y - box_h - 14.0;
    if min_y < map_rect.min.y + 42.0 {
        min_y = pin_pos.y + 14.0;
    }
    min_x = min_x.clamp(map_rect.min.x + 8.0, (map_rect.max.x - box_w - 8.0).max(map_rect.min.x + 8.0));
    let tip_rect = Rect::from_min_size(Pos2::new(min_x, min_y), Vec2::new(box_w, box_h));

    painter.rect_filled(tip_rect, CornerRadius::same(7), pal.overlay_bg);
    painter.rect_stroke(
        tip_rect,
        CornerRadius::same(7),
        Stroke::new(1.0, pal.primary),
        egui::StrokeKind::Inside,
    );
    painter.galley(tip_rect.min + Vec2::new(9.0, 6.0), g1, pal.overlay_fg);
    painter.galley(tip_rect.min + Vec2::new(9.0, 22.0), g2, pal.muted);
}

#[allow(clippy::too_many_arguments)]
fn draw_single_pin(
    painter: &egui::Painter,
    screen: Pos2,
    p: &PhotoRecord,
    dirty_paths: &HashSet<PathBuf>,
    selected_paths: &HashSet<PathBuf>,
    active_path: Option<&PathBuf>,
    hovered_path: Option<&PathBuf>,
    pal: &Palette,
    pointer: Option<Pos2>,
    hit_pin: &mut Option<PathBuf>,
    hovered_out: &mut Option<PathBuf>,
) -> bool {
    let is_active = active_path == Some(&p.path);
    let is_hovered = hovered_path == Some(&p.path);
    let is_dirty = dirty_paths.contains(&p.path);
    let is_selected = selected_paths.contains(&p.path);

    let mut ptr_hit = false;
    if let Some(ptr) = pointer {
        if ptr.distance(screen) <= 11.0 {
            *hit_pin = Some(p.path.clone());
            *hovered_out = Some(p.path.clone());
            ptr_hit = true;
        }
    }

    let fill = if is_active {
        pal.primary
    } else if is_dirty {
        pal.dirty
    } else {
        pal.tagged
    };
    let radius = if is_active {
        7.5
    } else if is_hovered || is_selected || ptr_hit {
        6.5
    } else {
        5.2
    };

    if is_active || is_hovered || ptr_hit {
        painter.circle_filled(
            screen,
            radius + 5.5,
            Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), 74),
        );
    }
    painter.circle_filled(screen, radius, fill);
    painter.circle_stroke(
        screen,
        radius,
        Stroke::new(if is_active { 2.2 } else { 1.5 }, Color32::WHITE),
    );
    ptr_hit
}

fn draw_fov_cone(
    painter: &egui::Painter,
    origin: Pos2,
    heading_deg: f64,
    fov_deg: f64,
    radius_px: f32,
    color: Color32,
) {
    let half = fov_deg.clamp(12.0, 110.0) * 0.5;
    let steps = 16usize;
    let mut pts = Vec::with_capacity(steps + 2);
    pts.push(origin);
    for i in 0..=steps {
        let deg = heading_deg - half + (fov_deg * (i as f64) / (steps as f64));
        let rad = (deg - 90.0).to_radians();
        pts.push(Pos2::new(
            origin.x + radius_px * (rad.cos() as f32),
            origin.y + radius_px * (rad.sin() as f32),
        ));
    }
    let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 62);
    let edge = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 200);
    painter.add(Shape::convex_polygon(pts.clone(), fill, Stroke::NONE));
    if pts.len() >= 3 {
        painter.line_segment([origin, pts[1]], Stroke::new(1.6, edge));
        painter.line_segment([origin, *pts.last().unwrap()], Stroke::new(1.6, edge));
    }
}
