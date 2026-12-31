use egui::{
    Color32, CornerRadius, CursorIcon, FontId, Painter, Pos2, Rect, Response, RichText, Sense,
    Stroke, Ui, Vec2, Visuals,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeKind {
    #[default]
    Darkroom,
    Daylight,
    Oled,
    Custom,
}

impl ThemeKind {
    pub fn from_str_loose(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "daylight" | "light" => Self::Daylight,
            "oled" | "obsidian" => Self::Oled,
            "custom" => Self::Custom,
            _ => Self::Darkroom,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color32,
    pub surface: Color32,
    pub card: Color32,
    pub card_hover: Color32,
    pub border: Color32,
    pub subtle_border: Color32,
    pub fg: Color32,
    pub muted: Color32,
    pub primary: Color32,
    pub on_primary: Color32,
    pub tagged: Color32,
    pub dirty: Color32,
    pub danger: Color32,
    pub pill_bg: Color32,
    pub pill_active_bg: Color32,
    pub overlay_bg: Color32,
    pub overlay_fg: Color32,
    pub overlay_border: Color32,
    pub gps_row_bg: Color32,
    pub dirty_row_bg: Color32,
    pub warn_row_bg: Color32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomThemeSeeds {
    pub dark: bool,
    pub background: [u8; 3],
    pub surface: [u8; 3],
    pub foreground: [u8; 3],
    pub primary: [u8; 3],
    pub accent: [u8; 3],
    pub border: [u8; 3],
}

impl Default for CustomThemeSeeds {
    fn default() -> Self {
        Self {
            dark: true,
            background: [0x11, 0x11, 0x13],
            surface: [0x18, 0x18, 0x1B],
            foreground: [0xF4, 0xF4, 0xF5],
            primary: [0x0E, 0xA5, 0xE9],
            accent: [0x10, 0xB9, 0x81],
            border: [0x32, 0x32, 0x38],
        }
    }
}

impl Palette {
    pub fn darkroom() -> Self {
        Self {
            dark: true,
            bg: Color32::from_rgb(0x11, 0x11, 0x13),
            surface: Color32::from_rgb(0x18, 0x18, 0x1B),
            card: Color32::from_rgb(0x20, 0x20, 0x25),
            card_hover: Color32::from_rgb(0x2A, 0x2A, 0x31),
            border: Color32::from_rgb(0x32, 0x32, 0x3A),
            subtle_border: Color32::from_rgb(0x26, 0x26, 0x2C),
            fg: Color32::from_rgb(0xF4, 0xF4, 0xF5),
            muted: Color32::from_rgb(0xA1, 0xA1, 0xAA),
            primary: Color32::from_rgb(0x0E, 0xA5, 0xE9),
            on_primary: Color32::from_rgb(0x09, 0x09, 0x0B),
            tagged: Color32::from_rgb(0x10, 0xB9, 0x81),
            dirty: Color32::from_rgb(0xF5, 0x9E, 0x0B),
            danger: Color32::from_rgb(0xEF, 0x44, 0x44),
            pill_bg: Color32::from_rgb(0x22, 0x22, 0x28),
            pill_active_bg: Color32::from_rgb(0x14, 0x2D, 0x3D),
            overlay_bg: Color32::from_rgba_unmultiplied(0x14, 0x14, 0x17, 232),
            overlay_fg: Color32::from_rgb(0xF4, 0xF4, 0xF5),
            overlay_border: Color32::from_rgb(0x3F, 0x3F, 0x48),
            gps_row_bg: Color32::from_rgba_unmultiplied(0x10, 0xB9, 0x81, 28),
            dirty_row_bg: Color32::from_rgba_unmultiplied(0xF5, 0x9E, 0x0B, 32),
            warn_row_bg: Color32::from_rgba_unmultiplied(0xEF, 0x44, 0x44, 32),
        }
    }

    pub fn daylight() -> Self {
        Self {
            dark: false,
            bg: Color32::from_rgb(0xF1, 0xF5, 0xF9),
            surface: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            card: Color32::from_rgb(0xF8, 0xFA, 0xFC),
            card_hover: Color32::from_rgb(0xE2, 0xE8, 0xF0),
            border: Color32::from_rgb(0xCB, 0xD5, 0xE1),
            subtle_border: Color32::from_rgb(0xE2, 0xE8, 0xF0),
            fg: Color32::from_rgb(0x0F, 0x17, 0x2A),
            muted: Color32::from_rgb(0x47, 0x55, 0x69),
            primary: Color32::from_rgb(0x03, 0x69, 0xA1),
            on_primary: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            tagged: Color32::from_rgb(0x04, 0x78, 0x57),
            dirty: Color32::from_rgb(0xB4, 0x53, 0x09),
            danger: Color32::from_rgb(0xDC, 0x26, 0x26),
            pill_bg: Color32::from_rgb(0xF1, 0xF5, 0xF9),
            pill_active_bg: Color32::from_rgb(0xE0, 0xF2, 0xFE),
            overlay_bg: Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 236),
            overlay_fg: Color32::from_rgb(0x0F, 0x17, 0x2A),
            overlay_border: Color32::from_rgb(0xCB, 0xD5, 0xE1),
            gps_row_bg: Color32::from_rgba_unmultiplied(0x04, 0x78, 0x57, 22),
            dirty_row_bg: Color32::from_rgba_unmultiplied(0xD9, 0x77, 0x06, 26),
            warn_row_bg: Color32::from_rgba_unmultiplied(0xDC, 0x26, 0x26, 24),
        }
    }

    pub fn oled() -> Self {
        Self {
            dark: true,
            bg: Color32::from_rgb(0x00, 0x00, 0x00),
            surface: Color32::from_rgb(0x0B, 0x0B, 0x0D),
            card: Color32::from_rgb(0x14, 0x14, 0x18),
            card_hover: Color32::from_rgb(0x1F, 0x1F, 0x25),
            border: Color32::from_rgb(0x36, 0x36, 0x3E),
            subtle_border: Color32::from_rgb(0x22, 0x22, 0x28),
            fg: Color32::from_rgb(0xFA, 0xFA, 0xFA),
            muted: Color32::from_rgb(0xA1, 0xA1, 0xAA),
            primary: Color32::from_rgb(0x38, 0xBD, 0xF8),
            on_primary: Color32::from_rgb(0x00, 0x00, 0x00),
            tagged: Color32::from_rgb(0x10, 0xB9, 0x81),
            dirty: Color32::from_rgb(0xF5, 0x9E, 0x0B),
            danger: Color32::from_rgb(0xF8, 0x71, 0x71),
            pill_bg: Color32::from_rgb(0x16, 0x16, 0x1C),
            pill_active_bg: Color32::from_rgb(0x0C, 0x2A, 0x3B),
            overlay_bg: Color32::from_rgba_unmultiplied(0x0B, 0x0B, 0x0D, 236),
            overlay_fg: Color32::from_rgb(0xFA, 0xFA, 0xFA),
            overlay_border: Color32::from_rgb(0x3F, 0x3F, 0x48),
            gps_row_bg: Color32::from_rgba_unmultiplied(0x10, 0xB9, 0x81, 30),
            dirty_row_bg: Color32::from_rgba_unmultiplied(0xF5, 0x9E, 0x0B, 34),
            warn_row_bg: Color32::from_rgba_unmultiplied(0xF8, 0x71, 0x71, 34),
        }
    }

    pub fn from_custom(s: &CustomThemeSeeds) -> Self {
        let bg = Color32::from_rgb(s.background[0], s.background[1], s.background[2]);
        let surface = Color32::from_rgb(s.surface[0], s.surface[1], s.surface[2]);
        let fg = Color32::from_rgb(s.foreground[0], s.foreground[1], s.foreground[2]);
        let primary = Color32::from_rgb(s.primary[0], s.primary[1], s.primary[2]);
        let accent = Color32::from_rgb(s.accent[0], s.accent[1], s.accent[2]);
        let border = Color32::from_rgb(s.border[0], s.border[1], s.border[2]);
        let on_primary =
            if contrast_ratio(Color32::WHITE, primary) >= contrast_ratio(Color32::BLACK, primary) {
                Color32::WHITE
            } else {
                Color32::BLACK
            };
        let card = if s.dark {
            Color32::from_rgb(
                s.surface[0].saturating_add(10),
                s.surface[1].saturating_add(10),
                s.surface[2].saturating_add(12),
            )
        } else {
            Color32::from_rgb(
                s.surface[0].saturating_sub(10),
                s.surface[1].saturating_sub(10),
                s.surface[2].saturating_sub(8),
            )
        };
        let card_hover = if s.dark {
            Color32::from_rgb(
                s.surface[0].saturating_add(20),
                s.surface[1].saturating_add(20),
                s.surface[2].saturating_add(24),
            )
        } else {
            Color32::from_rgb(
                s.surface[0].saturating_sub(22),
                s.surface[1].saturating_sub(20),
                s.surface[2].saturating_sub(16),
            )
        };
        let subtle_border = if s.dark {
            Color32::from_rgb(
                s.border[0].saturating_sub(10),
                s.border[1].saturating_sub(10),
                s.border[2].saturating_sub(10),
            )
        } else {
            Color32::from_rgb(
                s.border[0].saturating_add(18),
                s.border[1].saturating_add(18),
                s.border[2].saturating_add(18),
            )
        };
        let muted = if s.dark {
            Color32::from_rgb(0xA1, 0xA1, 0xAA)
        } else {
            Color32::from_rgb(0x47, 0x55, 0x69)
        };
        let pill_active_bg = Color32::from_rgb(
            ((surface.r() as u16 * 3 + primary.r() as u16) / 4) as u8,
            ((surface.g() as u16 * 3 + primary.g() as u16) / 4) as u8,
            ((surface.b() as u16 * 3 + primary.b() as u16) / 4) as u8,
        );
        Self {
            dark: s.dark,
            bg,
            surface,
            card,
            card_hover,
            border,
            subtle_border,
            fg,
            muted,
            primary,
            on_primary,
            tagged: accent,
            dirty: if s.dark {
                Color32::from_rgb(0xF5, 0x9E, 0x0B)
            } else {
                Color32::from_rgb(0xB4, 0x53, 0x09)
            },
            danger: if s.dark {
                Color32::from_rgb(0xEF, 0x44, 0x44)
            } else {
                Color32::from_rgb(0xDC, 0x26, 0x26)
            },
            pill_bg: card,
            pill_active_bg,
            overlay_bg: Color32::from_rgba_unmultiplied(surface.r(), surface.g(), surface.b(), 234),
            overlay_fg: fg,
            overlay_border: border,
            gps_row_bg: Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 26),
            dirty_row_bg: Color32::from_rgba_unmultiplied(0xF5, 0x9E, 0x0B, 28),
            warn_row_bg: Color32::from_rgba_unmultiplied(0xEF, 0x44, 0x44, 28),
        }
    }

    pub fn for_kind(kind: ThemeKind, custom: &CustomThemeSeeds) -> Self {
        match kind {
            ThemeKind::Darkroom => Self::darkroom(),
            ThemeKind::Daylight => Self::daylight(),
            ThemeKind::Oled => Self::oled(),
            ThemeKind::Custom => Self::from_custom(custom),
        }
    }

    pub fn apply_to_ctx(&self, ctx: &egui::Context) {
        let mut visuals = if self.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        visuals.panel_fill = self.surface;
        visuals.window_fill = self.surface;
        visuals.extreme_bg_color = self.bg;
        visuals.faint_bg_color = self.card;
        visuals.override_text_color = Some(self.fg);
        visuals.window_stroke = Stroke::new(1.0, self.border);
        visuals.window_corner_radius = CornerRadius::same(8);
        visuals.selection.bg_fill = self.primary;
        visuals.selection.stroke = Stroke::new(1.0, self.on_primary);

        visuals.widgets.noninteractive.bg_fill = self.surface;
        visuals.widgets.noninteractive.weak_bg_fill = self.card;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.subtle_border);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, self.fg);
        visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

        visuals.widgets.inactive.bg_fill = self.card;
        visuals.widgets.inactive.weak_bg_fill = self.card;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, self.border);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, self.fg);
        visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

        visuals.widgets.hovered.bg_fill = self.card_hover;
        visuals.widgets.hovered.weak_bg_fill = self.card_hover;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, self.primary);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, self.fg);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

        visuals.widgets.active.bg_fill = self.primary;
        visuals.widgets.active.weak_bg_fill = self.primary;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, self.primary);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, self.on_primary);
        visuals.widgets.active.corner_radius = CornerRadius::same(6);

        let theme = if self.dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        };
        ctx.set_theme(theme);
        ctx.set_visuals_of(theme, visuals);
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(if self.dark {
            egui::SystemTheme::Dark
        } else {
            egui::SystemTheme::Light
        }));
        ctx.global_style_mut(|style| {
            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            style.spacing.button_padding = egui::vec2(10.0, 5.0);
            style.spacing.interact_size.y = 28.0;
        });
    }
}

/// Crisp geometric compass-pin vector brand mark (zero emoji, theme-aware).
pub fn paint_brand_mark(painter: &Painter, center: Pos2, radius: f32, primary: Color32, tagged: Color32) {
    painter.circle_stroke(center, radius, Stroke::new(1.6, primary));
    // Compass cardinal ticks
    let tick_in = radius * 0.62;
    let tick_out = radius + 1.5;
    for (dx, dy) in [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)] {
        painter.line_segment(
            [
                center + Vec2::new(dx * tick_in, dy * tick_in),
                center + Vec2::new(dx * tick_out, dy * tick_out),
            ],
            Stroke::new(1.3, primary),
        );
    }
    // Inner diamond needle + emerald center core
    let needle = radius * 0.56;
    painter.add(egui::Shape::convex_polygon(
        vec![
            center + Vec2::new(0.0, -needle),
            center + Vec2::new(needle * 0.42, 0.0),
            center + Vec2::new(0.0, needle),
            center + Vec2::new(-needle * 0.42, 0.0),
        ],
        Color32::from_rgba_unmultiplied(primary.r(), primary.g(), primary.b(), 64),
        Stroke::new(1.2, primary),
    ));
    painter.circle_filled(center, (radius * 0.22).max(2.0), tagged);
}

/// Clean segmented toggle pill with stable bounds and pointer cursor (zero layout shift).
pub fn segmented_button(ui: &mut Ui, active: bool, label: &str, pal: &Palette) -> Response {
    let fill = if active {
        pal.pill_active_bg
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if active {
        Stroke::new(1.0, pal.primary)
    } else {
        Stroke::new(1.0, Color32::TRANSPARENT)
    };
    let text_col = if active {
        if pal.dark {
            pal.fg
        } else {
            pal.primary
        }
    } else {
        pal.muted
    };
    let btn = egui::Button::new(RichText::new(label).size(11.5).strong().color(text_col))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(5))
        .min_size(Vec2::new(0.0, 24.0));
    ui.add(btn).on_hover_cursor(CursorIcon::PointingHand)
}

/// Compact pill button for secondary toolbar / filter controls with explicit pointer cursor.
pub fn pill_button(ui: &mut Ui, active: bool, label: &str, accent: Color32, pal: &Palette) -> Response {
    let fill = if active {
        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), if pal.dark { 42 } else { 30 })
    } else {
        pal.card
    };
    let stroke = if active {
        Stroke::new(1.0, accent)
    } else {
        Stroke::new(1.0, pal.border)
    };
    let text_col = if active {
        if pal.dark { pal.fg } else { accent }
    } else {
        pal.fg
    };
    let btn = egui::Button::new(RichText::new(label).size(11.5).color(text_col))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6))
        .min_size(Vec2::new(0.0, 26.0));
    ui.add(btn).on_hover_cursor(CursorIcon::PointingHand)
}

/// Consistent section micro-heading for sidebar and inspector groups.
pub fn section_heading(ui: &mut Ui, title: &str, pal: &Palette) {
    ui.label(
        RichText::new(title.to_uppercase())
            .size(10.0)
            .strong()
            .color(pal.muted),
    );
}

/// Painted crisp vector icon button for the top toolbar (sidebar / undo / redo).
pub fn icon_toolbar_button(
    ui: &mut Ui,
    enabled: bool,
    active: bool,
    tooltip: &str,
    pal: &Palette,
    draw_icon: impl FnOnce(&Painter, Rect, Color32),
) -> Response {
    let size = Vec2::new(28.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(
        size,
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hovered = enabled && resp.hovered();
    let fill = if active {
        pal.pill_active_bg
    } else if hovered {
        pal.card_hover
    } else {
        pal.card
    };
    let stroke = if active || hovered {
        Stroke::new(1.0, pal.primary)
    } else {
        Stroke::new(1.0, pal.border)
    };
    let icon_col = if !enabled {
        Color32::from_rgba_unmultiplied(pal.muted.r(), pal.muted.g(), pal.muted.b(), 155)
    } else if active {
        pal.primary
    } else {
        pal.fg
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(6),
        fill,
        stroke,
        egui::StrokeKind::Inside,
    );
    draw_icon(ui.painter(), rect.shrink(6.0), icon_col);
    let resp = resp.on_hover_text(tooltip);
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

pub fn draw_sidebar_glyph(painter: &Painter, r: Rect, col: Color32) {
    painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.3, col), egui::StrokeKind::Inside);
    let x = r.min.x + r.width() * 0.36;
    painter.line_segment([Pos2::new(x, r.min.y + 1.0), Pos2::new(x, r.max.y - 1.0)], Stroke::new(1.3, col));
}

pub fn draw_plus_glyph(painter: &Painter, r: Rect, col: Color32) {
    let c = r.center();
    let arm = (r.width().min(r.height()) * 0.38).max(4.0);
    painter.line_segment([Pos2::new(c.x - arm, c.y), Pos2::new(c.x + arm, c.y)], Stroke::new(1.6, col));
    painter.line_segment([Pos2::new(c.x, c.y - arm), Pos2::new(c.x, c.y + arm)], Stroke::new(1.6, col));
}

pub fn draw_minus_glyph(painter: &Painter, r: Rect, col: Color32) {
    let c = r.center();
    let arm = (r.width().min(r.height()) * 0.38).max(4.0);
    painter.line_segment([Pos2::new(c.x - arm, c.y), Pos2::new(c.x + arm, c.y)], Stroke::new(1.6, col));
}

pub fn draw_close_glyph(painter: &Painter, r: Rect, col: Color32) {
    let c = r.center();
    let arm = (r.width().min(r.height()) * 0.32).max(3.5);
    painter.line_segment(
        [Pos2::new(c.x - arm, c.y - arm), Pos2::new(c.x + arm, c.y + arm)],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [Pos2::new(c.x + arm, c.y - arm), Pos2::new(c.x - arm, c.y + arm)],
        Stroke::new(1.4, col),
    );
}

pub fn small_icon_button(
    ui: &mut Ui,
    size: Vec2,
    tooltip: &str,
    pal: &Palette,
    draw_icon: impl FnOnce(&Painter, Rect, Color32),
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    let fill = if hovered { pal.card_hover } else { pal.card };
    let stroke = if hovered {
        Stroke::new(1.0, pal.primary)
    } else {
        Stroke::new(1.0, pal.border)
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(5),
        fill,
        stroke,
        egui::StrokeKind::Inside,
    );
    draw_icon(ui.painter(), rect.shrink(4.0), pal.fg);
    resp.on_hover_text(tooltip)
        .on_hover_cursor(CursorIcon::PointingHand)
}

pub fn draw_undo_glyph(painter: &Painter, r: Rect, col: Color32) {
    let mid_y = r.center().y;
    let tip = Pos2::new(r.min.x + 1.5, mid_y - 1.5);
    painter.line_segment([tip, Pos2::new(tip.x + 4.0, tip.y - 3.5)], Stroke::new(1.5, col));
    painter.line_segment([tip, Pos2::new(tip.x + 4.0, tip.y + 3.5)], Stroke::new(1.5, col));
    painter.line_segment([tip, Pos2::new(r.max.x - 3.0, mid_y - 1.5)], Stroke::new(1.5, col));
    painter.line_segment([Pos2::new(r.max.x - 3.0, mid_y - 1.5), Pos2::new(r.max.x - 1.0, mid_y + 1.5)], Stroke::new(1.5, col));
    painter.line_segment([Pos2::new(r.max.x - 1.0, mid_y + 1.5), Pos2::new(r.max.x - 4.0, r.max.y - 1.5)], Stroke::new(1.5, col));
    painter.line_segment([Pos2::new(r.max.x - 4.0, r.max.y - 1.5), Pos2::new(r.min.x + 4.5, r.max.y - 1.5)], Stroke::new(1.5, col));
}

pub fn draw_redo_glyph(painter: &Painter, r: Rect, col: Color32) {
    let mid_y = r.center().y;
    let tip = Pos2::new(r.max.x - 1.5, mid_y - 1.5);
    painter.line_segment([tip, Pos2::new(tip.x - 4.0, tip.y - 3.5)], Stroke::new(1.5, col));
    painter.line_segment([tip, Pos2::new(tip.x - 4.0, tip.y + 3.5)], Stroke::new(1.5, col));
    painter.line_segment([tip, Pos2::new(r.min.x + 3.0, mid_y - 1.5)], Stroke::new(1.5, col));
    painter.line_segment([Pos2::new(r.min.x + 3.0, mid_y - 1.5), Pos2::new(r.min.x + 1.0, mid_y + 1.5)], Stroke::new(1.5, col));
    painter.line_segment([Pos2::new(r.min.x + 1.0, mid_y + 1.5), Pos2::new(r.min.x + 4.0, r.max.y - 1.5)], Stroke::new(1.5, col));
    painter.line_segment([Pos2::new(r.min.x + 4.0, r.max.y - 1.5), Pos2::new(r.max.x - 4.5, r.max.y - 1.5)], Stroke::new(1.5, col));
}

pub fn draw_star_glyph(painter: &Painter, center: Pos2, radius: f32, filled: bool, col: Color32) {
    let mut pts = Vec::with_capacity(10);
    for i in 0..10 {
        let angle = -std::f32::consts::FRAC_PI_2 + (i as f32) * std::f32::consts::PI / 5.0;
        let r = if i % 2 == 0 { radius } else { radius * 0.45 };
        pts.push(center + Vec2::new(angle.cos() * r, angle.sin() * r));
    }
    if filled {
        // Fan triangulation from center for crisp concave star fill
        for i in 0..10 {
            let next = (i + 1) % 10;
            painter.add(egui::Shape::convex_polygon(
                vec![center, pts[i], pts[next]],
                col,
                Stroke::NONE,
            ));
        }
    } else {
        let mut closed = pts;
        closed.push(closed[0]);
        painter.add(egui::Shape::line(closed, Stroke::new(1.1, col)));
    }
}

/// Reusable subtle segmented container strip.
pub fn segmented_frame(pal: &Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(pal.pill_bg)
        .corner_radius(CornerRadius::same(7))
        .stroke(Stroke::new(1.0, pal.subtle_border))
        .inner_margin(egui::Margin::same(2))
}

/// Small format badge helper for consistent color coding across Grid, Table, and Inspector.
pub fn format_badge_colors(is_video: bool, is_raw: bool, is_png: bool, pal: &Palette) -> (Color32, Color32) {
    if is_video {
        (Color32::from_rgba_unmultiplied(14, 165, 233, 220), Color32::WHITE)
    } else if is_raw {
        (Color32::from_rgba_unmultiplied(180, 83, 9, 220), Color32::WHITE)
    } else if is_png {
        (Color32::from_rgba_unmultiplied(16, 185, 129, 210), Color32::WHITE)
    } else if pal.dark {
        (Color32::from_rgba_unmultiplied(32, 32, 38, 220), Color32::from_rgb(235, 235, 240))
    } else {
        (Color32::from_rgba_unmultiplied(15, 23, 42, 200), Color32::WHITE)
    }
}

pub fn draw_badge(painter: &Painter, pos: Pos2, text: &str, bg: Color32, fg: Color32) -> Rect {
    let galley = painter.layout_no_wrap(text.to_string(), FontId::monospace(9.5), fg);
    let sz = galley.size() + Vec2::new(8.0, 4.0);
    let rect = Rect::from_min_size(pos, sz);
    painter.rect_filled(rect, CornerRadius::same(4), bg);
    painter.galley(rect.min + Vec2::new(4.0, 2.0), galley, fg);
    rect
}

pub fn relative_luminance(c: Color32) -> f64 {
    fn channel(v: u8) -> f64 {
        let s = (v as f64) / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

pub fn contrast_ratio(a: Color32, b: Color32) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtin_themes_meet_wcag_aa() {
        for pal in [Palette::darkroom(), Palette::daylight(), Palette::oled()] {
            assert!(
                contrast_ratio(pal.fg, pal.bg) >= 12.0,
                "fg/bg contrast too low"
            );
            assert!(
                contrast_ratio(pal.fg, pal.surface) >= 12.0,
                "fg/surface contrast too low"
            );
            assert!(
                contrast_ratio(pal.muted, pal.surface) >= 4.5,
                "muted/surface contrast too low"
            );
            assert!(
                contrast_ratio(pal.on_primary, pal.primary) >= 4.5,
                "on_primary/primary contrast too low"
            );
            assert!(
                contrast_ratio(pal.tagged, pal.surface) >= 4.5,
                "tagged/surface contrast too low"
            );
            assert!(
                contrast_ratio(pal.overlay_fg, pal.overlay_bg) >= 10.0,
                "overlay contrast too low"
            );
        }
    }
}
