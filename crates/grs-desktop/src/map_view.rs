use std::collections::HashSet;
use std::path::PathBuf;

use egui::{Color32, CornerRadius, FontId, Pos2, Rect, RichText, Shape, Stroke, Ui, Vec2};
use grs_core::PhotoRecord;
use grs_geo::{cluster_viewport, BBox, ClusterOptions, GeoPin, Track};
use walkers::sources::{Attribution, OpenStreetMap, OpenTopoMap, TileUrls};
use walkers::{lat_lon, HttpOptions, HttpTiles, Map, MapMemory, Position, TileId};

use crate::coords::parse_smart_coordinates;
use crate::i18n::Texts;
use crate::theme::Palette;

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
            last_center: default_pos,
        }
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

    // Compact top controls bar
    egui::Frame::NONE
        .fill(pal.surface)
        .inner_margin(egui::Margin::symmetric(8, 5))
        .stroke(Stroke::new(1.0, pal.border))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (kind, label) in [
                    (BasemapKind::Satellite, txt.satellite()),
                    (BasemapKind::Osm, "OSM"),
                    (BasemapKind::DarkOsm, txt.dark_osm()),
                    (BasemapKind::Topo, txt.topo()),
                ] {
                    let selected = map_state.basemap == kind;
                    if ui
                        .selectable_label(selected, RichText::new(label).size(11.5))
                        .clicked()
                    {
                        map_state.basemap = kind;
                    }
                }
                ui.separator();
                if ui
                    .selectable_label(
                        !map_state.clustered,
                        RichText::new(txt.all_pins()).size(11.5),
                    )
                    .clicked()
                {
                    map_state.clustered = false;
                }
                if ui
                    .selectable_label(
                        map_state.clustered,
                        RichText::new(txt.clustered()).size(11.5),
                    )
                    .clicked()
                {
                    map_state.clustered = true;
                }
                ui.separator();
                if ui
                    .selectable_label(
                        map_state.click_to_tag,
                        RichText::new(txt.click_to_tag()).size(11.5).color(
                            if map_state.click_to_tag {
                                pal.dirty
                            } else {
                                pal.fg
                            },
                        ),
                    )
                    .clicked()
                {
                    map_state.click_to_tag = !map_state.click_to_tag;
                }
                if ui.small_button("+").clicked() {
                    let _ = map_state.memory.zoom_in();
                }
                if ui.small_button("-").clicked() {
                    let _ = map_state.memory.zoom_out();
                }
                if ui
                    .small_button(RichText::new(txt.fit_pins()).size(11.5))
                    .clicked()
                {
                    map_state.fit_photos(photos);
                }
            });
        });

    // Reserve bottom bar height (32px) so map takes exact remaining space
    let avail = ui.available_size();
    let map_h = (avail.y - 34.0).max(160.0);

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

                // Darkroom tint for Dark OSM
                if is_dark_osm {
                    painter.rect_filled(
                        rect,
                        CornerRadius::ZERO,
                        Color32::from_rgba_unmultiplied(12, 14, 22, 115),
                    );
                }

                // 1. GPX / KML / FIT / NMEA track polylines
                let track_stroke =
                    Stroke::new(2.5, Color32::from_rgba_unmultiplied(56, 189, 248, 225));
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
                                draw_fov_cone(&painter, origin, heading, fov, 72.0, pal.primary);
                            }
                        }
                    }
                }

                let pointer = ui.input(|i| i.pointer.hover_pos());
                let primary_click = response.clicked();
                let secondary_click = response.secondary_clicked();
                let mut hit_pin: Option<PathBuf> = None;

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
                            let r = (12.0 + (c.count as f32).log2() * 2.5).min(24.0);
                            painter.circle_filled(
                                screen,
                                r,
                                Color32::from_rgba_unmultiplied(14, 165, 233, 220),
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
                            draw_single_pin(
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
                            );
                        }
                    }
                } else {
                    // Draw regular pins first, then active/hovered on top!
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
                        } else {
                            draw_single_pin(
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
                            );
                        }
                    }
                    for (screen, p) in top_draw {
                        draw_single_pin(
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
                        );
                    }
                }

                // Pin click vs map click-to-tag / right-click tag
                if let Some(path) = response.dnd_release_payload::<PathBuf>() {
                    if let Some(pos) = pointer.filter(|pos| rect.contains(*pos)) {
                        let geo = projector.unproject(pos.to_vec2());
                        action.dropped_photo = Some((*path).clone());
                        action.tag_selected_at = Some((geo.y(), geo.x()));
                    }
                } else if primary_click {
                    if let Some(pin_path) = hit_pin {
                        action.clicked_photo = Some(pin_path);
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

                // 4. Clean top-left legend pill (never collides with bottom edge)
                let legend_pos = rect.min + Vec2::new(10.0, 10.0);
                let legend_rect = Rect::from_min_size(legend_pos, Vec2::new(252.0, 24.0));
                painter.rect_filled(
                    legend_rect,
                    CornerRadius::same(12),
                    Color32::from_rgba_unmultiplied(17, 17, 19, 210),
                );
                painter.rect_stroke(
                    legend_rect,
                    CornerRadius::same(12),
                    Stroke::new(1.0, Color32::from_rgb(64, 64, 72)),
                    egui::StrokeKind::Inside,
                );
                let cy = legend_rect.center().y;
                let mut x = legend_rect.min.x + 12.0;
                for (dot_col, lbl) in [
                    (pal.tagged, txt.legend_saved()),
                    (pal.dirty, txt.legend_dirty()),
                    (pal.primary, txt.legend_fov()),
                ] {
                    painter.circle_filled(Pos2::new(x, cy), 4.0, dot_col);
                    let galley = painter.layout_no_wrap(
                        lbl.to_string(),
                        FontId::proportional(10.5),
                        Color32::from_rgb(244, 244, 245),
                    );
                    let w = galley.size().x;
                    painter.galley(
                        Pos2::new(x + 8.0, cy - galley.size().y * 0.5),
                        galley,
                        Color32::WHITE,
                    );
                    x += w + 20.0;
                }

                // Subtle bottom-right attribution
                let attr_text = match map_state.basemap {
                    BasemapKind::Satellite => "© Esri World Imagery",
                    BasemapKind::Osm | BasemapKind::DarkOsm => "© OpenStreetMap",
                    BasemapKind::Topo => "© OpenTopoMap",
                };
                let attr_galley = painter.layout_no_wrap(
                    attr_text.to_string(),
                    FontId::proportional(10.0),
                    Color32::from_rgb(235, 235, 240),
                );
                let attr_rect = Rect::from_min_size(
                    Pos2::new(
                        rect.max.x - attr_galley.size().x - 14.0,
                        rect.max.y - attr_galley.size().y - 8.0,
                    ),
                    attr_galley.size() + Vec2::new(10.0, 4.0),
                );
                painter.rect_filled(
                    attr_rect,
                    CornerRadius::same(4),
                    Color32::from_rgba_unmultiplied(15, 15, 18, 180),
                );
                painter.galley(
                    attr_rect.min + Vec2::new(5.0, 2.0),
                    attr_galley,
                    Color32::WHITE,
                );
            });
    });

    // Bottom quick coordinate / Smart Paste bar
    egui::Frame::NONE
        .fill(pal.surface)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .stroke(Stroke::new(1.0, pal.border))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut map_state.quick_coord_input)
                        .desired_width((ui.available_width() - 205.0).max(100.0))
                        .font(FontId::monospace(11.5))
                        .hint_text("45.9237, 6.8694 | Google Maps URL | DMS"),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let sel_n = selected_paths.len().max(usize::from(active_path.is_some()));
                let btn_label = if sel_n > 0 {
                    format!("{} ({sel_n})", txt.t("Привязать", "Tag"))
                } else {
                    txt.t("Перейти", "Go").to_string()
                };
                if (ui.small_button(btn_label).clicked() || enter)
                    && !map_state.quick_coord_input.trim().is_empty()
                {
                    if let Some((la, lo)) = parse_smart_coordinates(&map_state.quick_coord_input) {
                        map_state.focus_lat_lon(la, lo, Some(13.0));
                        if sel_n > 0 {
                            action.tag_selected_at = Some((la, lo));
                        }
                    }
                }
                if ui.small_button(txt.open_osm()).clicked() {
                    let pos = map_state.memory.detached().unwrap_or(map_state.last_center);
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
        });

    action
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
) {
    let is_active = active_path == Some(&p.path);
    let is_hovered = hovered_path == Some(&p.path);
    let is_dirty = dirty_paths.contains(&p.path);
    let is_selected = selected_paths.contains(&p.path);

    if let Some(ptr) = pointer {
        if ptr.distance(screen) <= 10.5 {
            *hit_pin = Some(p.path.clone());
            *hovered_out = Some(p.path.clone());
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
    } else if is_hovered || is_selected {
        6.5
    } else {
        5.2
    };

    if is_active || is_hovered {
        painter.circle_filled(
            screen,
            radius + 5.0,
            Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), 70),
        );
    }
    painter.circle_filled(screen, radius, fill);
    painter.circle_stroke(
        screen,
        radius,
        Stroke::new(if is_active { 2.2 } else { 1.5 }, Color32::WHITE),
    );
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
    let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 58);
    let edge = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 190);
    painter.add(Shape::convex_polygon(pts.clone(), fill, Stroke::NONE));
    if pts.len() >= 3 {
        painter.line_segment([origin, pts[1]], Stroke::new(1.5, edge));
        painter.line_segment([origin, *pts.last().unwrap()], Stroke::new(1.5, edge));
    }
}
