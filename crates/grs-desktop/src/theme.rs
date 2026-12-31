use egui::{
    Color32, CornerRadius, CursorIcon, FontId, Painter, Pos2, Rect, Response, RichText, Sense,
    Stroke, Ui, Vec2, Visuals,
};
use serde::{Deserialize, Serialize};

use crate::i18n::Texts;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeKind {
    #[default]
    Daylight,
    Darkroom,
    Oled,
    Custom,
}

impl ThemeKind {
    pub fn from_str_loose(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "darkroom" | "dark" => Self::Darkroom,
            "oled" | "obsidian" => Self::Oled,
            "custom" => Self::Custom,
            _ => Self::Daylight,
        }
    }

    pub fn as_key(self) -> &'static str {
        match self {
            Self::Daylight => "daylight",
            Self::Darkroom => "darkroom",
            Self::Oled => "oled",
            Self::Custom => "custom",
        }
    }
}

/// Calm Graphite neutral palette following `unslop` (Damir Sokolovsky, CC BY 4.0):
/// quiet chrome surfaces, 8% hairlines, deliberate neutral CTA, and one restrained optical accent.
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
    pub cta_bg: Color32,
    pub cta_fg: Color32,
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
            background: [0x14, 0x14, 0x15],
            surface: [0x0F, 0x0F, 0x10],
            foreground: [0xED, 0xED, 0xED],
            primary: [0x4F, 0x86, 0xC6],
            accent: [0x4C, 0xC3, 0x8A],
            border: [0x2E, 0x2E, 0x32],
        }
    }
}

impl Palette {
    pub fn darkroom() -> Self {
        Self {
            dark: true,
            bg: Color32::from_rgb(0x14, 0x14, 0x15),
            surface: Color32::from_rgb(0x0F, 0x0F, 0x10),
            card: Color32::from_rgb(0x19, 0x19, 0x1B),
            card_hover: Color32::from_rgb(0x23, 0x23, 0x26),
            border: Color32::from_rgb(0x2E, 0x2E, 0x32),
            subtle_border: Color32::from_rgb(0x22, 0x22, 0x25),
            fg: Color32::from_rgb(0xED, 0xED, 0xED),
            muted: Color32::from_rgb(0x94, 0x94, 0x9A),
            primary: Color32::from_rgb(0x4F, 0x86, 0xC6),
            on_primary: Color32::from_rgb(0x0F, 0x0F, 0x10),
            cta_bg: Color32::from_rgb(0xED, 0xED, 0xED),
            cta_fg: Color32::from_rgb(0x0F, 0x0F, 0x10),
            tagged: Color32::from_rgb(0x4C, 0xC3, 0x8A),
            dirty: Color32::from_rgb(0xE0, 0x9F, 0x3E),
            danger: Color32::from_rgb(0xE5, 0x48, 0x4D),
            pill_bg: Color32::from_rgb(0x19, 0x19, 0x1B),
            pill_active_bg: Color32::from_rgb(0x28, 0x28, 0x2C),
            overlay_bg: Color32::from_rgba_unmultiplied(0x14, 0x14, 0x16, 242),
            overlay_fg: Color32::from_rgb(0xED, 0xED, 0xED),
            overlay_border: Color32::from_rgb(0x34, 0x34, 0x39),
            gps_row_bg: Color32::from_rgba_unmultiplied(0x4C, 0xC3, 0x8A, 22),
            dirty_row_bg: Color32::from_rgba_unmultiplied(0xE0, 0x9F, 0x3E, 26),
            warn_row_bg: Color32::from_rgba_unmultiplied(0xE5, 0x48, 0x4D, 26),
        }
    }

    pub fn daylight() -> Self {
        Self {
            dark: false,
            bg: Color32::from_rgb(0xF6, 0xF6, 0xF7),
            surface: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            card: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            card_hover: Color32::from_rgb(0xF1, 0xF1, 0xF3),
            border: Color32::from_rgb(0xE2, 0xE2, 0xE5),
            subtle_border: Color32::from_rgb(0xEC, 0xEC, 0xEF),
            fg: Color32::from_rgb(0x17, 0x17, 0x17),
            muted: Color32::from_rgb(0x52, 0x52, 0x58),
            primary: Color32::from_rgb(0x1E, 0x56, 0xA0),
            on_primary: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            cta_bg: Color32::from_rgb(0x17, 0x17, 0x17),
            cta_fg: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            tagged: Color32::from_rgb(0x15, 0x7A, 0x46),
            // Darkened to #9A5508 for WCAG AA (5.6:1 contrast on white)
            dirty: Color32::from_rgb(0x9A, 0x55, 0x08),
            danger: Color32::from_rgb(0xC9, 0x24, 0x24),
            pill_bg: Color32::from_rgb(0xF2, 0xF2, 0xF4),
            pill_active_bg: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            overlay_bg: Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 246),
            overlay_fg: Color32::from_rgb(0x17, 0x17, 0x17),
            overlay_border: Color32::from_rgb(0xDC, 0xDC, 0xE0),
            gps_row_bg: Color32::from_rgba_unmultiplied(0x15, 0x7A, 0x46, 16),
            dirty_row_bg: Color32::from_rgba_unmultiplied(0x9A, 0x55, 0x08, 18),
            warn_row_bg: Color32::from_rgba_unmultiplied(0xC9, 0x24, 0x24, 18),
        }
    }

    pub fn oled() -> Self {
        Self {
            dark: true,
            bg: Color32::from_rgb(0x00, 0x00, 0x00),
            surface: Color32::from_rgb(0x0A, 0x0A, 0x0B),
            card: Color32::from_rgb(0x12, 0x12, 0x14),
            card_hover: Color32::from_rgb(0x1D, 0x1D, 0x20),
            border: Color32::from_rgb(0x2B, 0x2B, 0x30),
            subtle_border: Color32::from_rgb(0x1C, 0x1C, 0x1F),
            fg: Color32::from_rgb(0xF2, 0xF2, 0xF2),
            muted: Color32::from_rgb(0x94, 0x94, 0x9A),
            primary: Color32::from_rgb(0x5A, 0x94, 0xD6),
            on_primary: Color32::from_rgb(0x00, 0x00, 0x00),
            cta_bg: Color32::from_rgb(0xF2, 0xF2, 0xF2),
            cta_fg: Color32::from_rgb(0x00, 0x00, 0x00),
            tagged: Color32::from_rgb(0x4C, 0xC3, 0x8A),
            dirty: Color32::from_rgb(0xE0, 0x9F, 0x3E),
            danger: Color32::from_rgb(0xE5, 0x48, 0x4D),
            pill_bg: Color32::from_rgb(0x12, 0x12, 0x14),
            pill_active_bg: Color32::from_rgb(0x23, 0x23, 0x27),
            overlay_bg: Color32::from_rgba_unmultiplied(0x0A, 0x0A, 0x0B, 246),
            overlay_fg: Color32::from_rgb(0xF2, 0xF2, 0xF2),
            overlay_border: Color32::from_rgb(0x34, 0x34, 0x3A),
            gps_row_bg: Color32::from_rgba_unmultiplied(0x4C, 0xC3, 0x8A, 24),
            dirty_row_bg: Color32::from_rgba_unmultiplied(0xE0, 0x9F, 0x3E, 28),
            warn_row_bg: Color32::from_rgba_unmultiplied(0xE5, 0x48, 0x4D, 28),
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
                s.surface[2].saturating_add(11),
            )
        } else {
            Color32::from_rgb(
                s.surface[0].saturating_sub(6),
                s.surface[1].saturating_sub(6),
                s.surface[2].saturating_sub(6),
            )
        };
        let card_hover = if s.dark {
            Color32::from_rgb(
                s.surface[0].saturating_add(20),
                s.surface[1].saturating_add(20),
                s.surface[2].saturating_add(22),
            )
        } else {
            Color32::from_rgb(
                s.surface[0].saturating_sub(14),
                s.surface[1].saturating_sub(14),
                s.surface[2].saturating_sub(12),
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
                s.border[0].saturating_add(12),
                s.border[1].saturating_add(12),
                s.border[2].saturating_add(12),
            )
        };
        let muted = if s.dark {
            Color32::from_rgb(0x94, 0x94, 0x9A)
        } else {
            Color32::from_rgb(0x52, 0x52, 0x58)
        };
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
            cta_bg: fg,
            cta_fg: surface,
            tagged: accent,
            dirty: if s.dark {
                Color32::from_rgb(0xE0, 0x9F, 0x3E)
            } else {
                Color32::from_rgb(0x9A, 0x55, 0x08)
            },
            danger: if s.dark {
                Color32::from_rgb(0xE5, 0x48, 0x4D)
            } else {
                Color32::from_rgb(0xC9, 0x24, 0x24)
            },
            pill_bg: card,
            pill_active_bg: if s.dark { card_hover } else { surface },
            overlay_bg: Color32::from_rgba_unmultiplied(surface.r(), surface.g(), surface.b(), 244),
            overlay_fg: fg,
            overlay_border: border,
            gps_row_bg: Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 22),
            dirty_row_bg: Color32::from_rgba_unmultiplied(0xE0, 0x9F, 0x3E, 24),
            warn_row_bg: Color32::from_rgba_unmultiplied(0xE5, 0x48, 0x4D, 24),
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

    pub fn caption_rgb(&self) -> [u8; 3] {
        [self.surface.r(), self.surface.g(), self.surface.b()]
    }

    pub fn text_rgb(&self) -> [u8; 3] {
        [self.fg.r(), self.fg.g(), self.fg.b()]
    }

    pub fn border_rgb(&self) -> [u8; 3] {
        [self.border.r(), self.border.g(), self.border.b()]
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
        visuals.window_corner_radius = CornerRadius::same(10);
        visuals.popup_shadow = if self.dark {
            egui::epaint::Shadow::NONE
        } else {
            egui::epaint::Shadow {
                offset: [0, 8],
                blur: 24,
                spread: 0,
                color: Color32::from_black_alpha(18),
            }
        };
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
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, self.border);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, self.fg);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

        visuals.widgets.active.bg_fill = self.card_hover;
        visuals.widgets.active.weak_bg_fill = self.card_hover;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, self.fg);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, self.fg);
        visuals.widgets.active.corner_radius = CornerRadius::same(6);

        let theme = if self.dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        };
        ctx.set_theme(theme);
        ctx.set_visuals_of(theme, visuals);

        // On Windows we drive the titlebar directly via `win32_dwm::apply_native_window_chrome`
        // so `winit`'s legacy SetWindowCompositionAttribute never overwrites DWM colors.
        #[cfg(not(target_os = "windows"))]
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(if self.dark {
            egui::SystemTheme::Dark
        } else {
            egui::SystemTheme::Light
        }));

        ctx.global_style_mut(|style| {
            // Strict 4px rhythm baseline
            style.spacing.item_spacing = egui::vec2(8.0, 8.0);
            style.spacing.button_padding = egui::vec2(10.0, 4.0);
            style.spacing.interact_size.y = 28.0;
        });
    }
}

/// Unified 4-step typography scale (`11.0 / 12.0 / 13.5 / 15.0`).
pub const FONT_META: f32 = 11.0;
pub const FONT_BODY: f32 = 12.0;
pub const FONT_SUBHEAD: f32 = 13.5;
pub const FONT_TITLE: f32 = 15.0;

/// Flat geometric compass-pin mark in quiet primary ink (zero glow, zero gradient).
pub fn paint_brand_mark(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    ink: Color32,
    accent: Color32,
) {
    painter.circle_stroke(center, radius, Stroke::new(1.5, ink));
    let tick_in = radius * 0.65;
    let tick_out = radius + 1.2;
    for (dx, dy) in [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)] {
        painter.line_segment(
            [
                center + Vec2::new(dx * tick_in, dy * tick_in),
                center + Vec2::new(dx * tick_out, dy * tick_out),
            ],
            Stroke::new(1.2, ink),
        );
    }
    let needle = radius * 0.54;
    painter.add(egui::Shape::convex_polygon(
        vec![
            center + Vec2::new(0.0, -needle),
            center + Vec2::new(needle * 0.40, 0.0),
            center + Vec2::new(0.0, needle),
            center + Vec2::new(-needle * 0.40, 0.0),
        ],
        Color32::TRANSPARENT,
        Stroke::new(1.2, ink),
    ));
    painter.circle_filled(center, (radius * 0.22).max(2.0), accent);
}

/// Quiet neutral segmented toggle (raised surface + hairline border, 22px inside 28px track).
pub fn segmented_button(ui: &mut Ui, active: bool, label: &str, pal: &Palette) -> Response {
    let fill = if active {
        pal.pill_active_bg
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if active {
        Stroke::new(1.0, pal.border)
    } else {
        Stroke::new(1.0, Color32::TRANSPARENT)
    };
    let text_col = if active { pal.fg } else { pal.muted };
    let text = if active {
        RichText::new(label).size(FONT_META).strong().color(text_col)
    } else {
        RichText::new(label).size(FONT_META).color(text_col)
    };
    let btn = egui::Button::new(text)
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(5))
        .min_size(Vec2::new(0.0, 22.0));
    ui.add(btn).on_hover_cursor(CursorIcon::PointingHand)
}

/// Quiet toggle button with dedicated left indicator dot lane (zero overlap with text).
pub fn pill_button(
    ui: &mut Ui,
    active: bool,
    label: &str,
    accent: Color32,
    pal: &Palette,
) -> Response {
    let font = FontId::proportional(FONT_META);
    let text_col = if active { pal.fg } else { pal.muted };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, text_col);
    let dot_lane = if active { 14.0 } else { 0.0 };
    let w = (galley.size().x + 20.0 + dot_lane).ceil();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::click());
    let fill = if active {
        pal.pill_active_bg
    } else if resp.hovered() {
        pal.card_hover
    } else {
        pal.card
    };
    let stroke = if active {
        Stroke::new(1.0, if pal.dark { accent } else { pal.border })
    } else {
        Stroke::new(1.0, pal.border)
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(6),
        fill,
        stroke,
        egui::StrokeKind::Inside,
    );
    let mut text_x = rect.min.x + 10.0;
    if active {
        ui.painter()
            .circle_filled(Pos2::new(rect.min.x + 11.0, rect.center().y), 3.0, accent);
        text_x += 10.0;
    }
    ui.painter().galley(
        Pos2::new(text_x, rect.center().y - galley.size().y * 0.5),
        galley,
        text_col,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Sentence-case section heading (per `unslop`: no uppercase tracked labels).
pub fn section_heading(ui: &mut Ui, title: &str, pal: &Palette) {
    ui.label(RichText::new(title).size(FONT_META).strong().color(pal.muted));
}

/// Painted crisp vector icon button for the top toolbar (`28×28px`, 4px grid).
pub fn icon_toolbar_button(
    ui: &mut Ui,
    enabled: bool,
    active: bool,
    tooltip: &str,
    pal: &Palette,
    draw_icon: impl FnOnce(&Painter, Rect, Color32),
) -> Response {
    let size = Vec2::new(28.0, 28.0);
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
    let stroke = Stroke::new(1.0, pal.border);
    let icon_col = if !enabled {
        Color32::from_rgba_unmultiplied(pal.muted.r(), pal.muted.g(), pal.muted.b(), 145)
    } else if active {
        pal.fg
    } else {
        pal.muted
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
    painter.rect_stroke(
        r,
        CornerRadius::same(2),
        Stroke::new(1.4, col),
        egui::StrokeKind::Inside,
    );
    let x = r.min.x + r.width() * 0.36;
    painter.line_segment(
        [Pos2::new(x, r.min.y + 1.0), Pos2::new(x, r.max.y - 1.0)],
        Stroke::new(1.4, col),
    );
}

pub fn draw_plus_glyph(painter: &Painter, r: Rect, col: Color32) {
    let c = r.center();
    let arm = (r.width().min(r.height()) * 0.38).max(4.0);
    painter.line_segment(
        [Pos2::new(c.x - arm, c.y), Pos2::new(c.x + arm, c.y)],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [Pos2::new(c.x, c.y - arm), Pos2::new(c.x, c.y + arm)],
        Stroke::new(1.4, col),
    );
}

pub fn draw_minus_glyph(painter: &Painter, r: Rect, col: Color32) {
    let c = r.center();
    let arm = (r.width().min(r.height()) * 0.38).max(4.0);
    painter.line_segment(
        [Pos2::new(c.x - arm, c.y), Pos2::new(c.x + arm, c.y)],
        Stroke::new(1.4, col),
    );
}

pub fn draw_close_glyph(painter: &Painter, r: Rect, col: Color32) {
    let c = r.center();
    let arm = (r.width().min(r.height()) * 0.32).max(3.5);
    painter.line_segment(
        [
            Pos2::new(c.x - arm, c.y - arm),
            Pos2::new(c.x + arm, c.y + arm),
        ],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [
            Pos2::new(c.x + arm, c.y - arm),
            Pos2::new(c.x - arm, c.y + arm),
        ],
        Stroke::new(1.4, col),
    );
}

pub fn draw_chevron_down_glyph(painter: &Painter, center: Pos2, col: Color32) {
    let left = Pos2::new(center.x - 3.2, center.y - 1.5);
    let mid = Pos2::new(center.x, center.y + 1.8);
    let right = Pos2::new(center.x + 3.2, center.y - 1.5);
    painter.line_segment([left, mid], Stroke::new(1.4, col));
    painter.line_segment([mid, right], Stroke::new(1.4, col));
}

pub fn draw_chevron_up_glyph(painter: &Painter, center: Pos2, col: Color32) {
    let left = Pos2::new(center.x - 3.2, center.y + 1.5);
    let mid = Pos2::new(center.x, center.y - 1.8);
    let right = Pos2::new(center.x + 3.2, center.y + 1.5);
    painter.line_segment([left, mid], Stroke::new(1.4, col));
    painter.line_segment([mid, right], Stroke::new(1.4, col));
}

pub fn draw_arrow_up_glyph(painter: &Painter, r: Rect, col: Color32) {
    let c = r.center();
    let h = (r.height() * 0.36).max(4.0);
    let w = (r.width() * 0.28).max(3.0);
    painter.line_segment(
        [Pos2::new(c.x, c.y + h), Pos2::new(c.x, c.y - h)],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [Pos2::new(c.x - w, c.y - h + w), Pos2::new(c.x, c.y - h)],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [Pos2::new(c.x + w, c.y - h + w), Pos2::new(c.x, c.y - h)],
        Stroke::new(1.4, col),
    );
}

pub fn draw_arrow_down_glyph(painter: &Painter, r: Rect, col: Color32) {
    let c = r.center();
    let h = (r.height() * 0.36).max(4.0);
    let w = (r.width() * 0.28).max(3.0);
    painter.line_segment(
        [Pos2::new(c.x, c.y - h), Pos2::new(c.x, c.y + h)],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [Pos2::new(c.x - w, c.y + h - w), Pos2::new(c.x, c.y + h)],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [Pos2::new(c.x + w, c.y + h - w), Pos2::new(c.x, c.y + h)],
        Stroke::new(1.4, col),
    );
}

pub fn draw_question_glyph(painter: &Painter, center: Pos2, col: Color32) {
    painter.text(
        center + Vec2::new(0.0, 0.2),
        egui::Align2::CENTER_CENTER,
        "?",
        FontId::proportional(FONT_META),
        col,
    );
}

pub fn draw_gear_glyph(painter: &Painter, r: Rect, col: Color32) {
    let c = r.center();
    let outer = (r.width().min(r.height()) * 0.44).max(5.5);
    let inner = outer * 0.72;
    let hole = outer * 0.34;
    painter.circle_stroke(c, inner, Stroke::new(1.4, col));
    painter.circle_stroke(c, hole, Stroke::new(1.2, col));
    for i in 0..8 {
        let a = (i as f32) * std::f32::consts::FRAC_PI_4;
        let dir = Vec2::new(a.cos(), a.sin());
        painter.line_segment([c + dir * inner, c + dir * outer], Stroke::new(1.6, col));
    }
}

pub fn draw_swap_glyph(painter: &Painter, r: Rect, col: Color32) {
    let c = r.center();
    let dx = (r.width() * 0.38).max(4.5);
    let dy = (r.height() * 0.22).max(2.6);
    // Top arrow pointing right
    painter.line_segment(
        [Pos2::new(c.x - dx, c.y - dy), Pos2::new(c.x + dx, c.y - dy)],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [
            Pos2::new(c.x + dx - 2.6, c.y - dy - 2.4),
            Pos2::new(c.x + dx, c.y - dy),
        ],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [
            Pos2::new(c.x + dx - 2.6, c.y - dy + 2.4),
            Pos2::new(c.x + dx, c.y - dy),
        ],
        Stroke::new(1.4, col),
    );
    // Bottom arrow pointing left
    painter.line_segment(
        [Pos2::new(c.x + dx, c.y + dy), Pos2::new(c.x - dx, c.y + dy)],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [
            Pos2::new(c.x - dx + 2.6, c.y + dy - 2.4),
            Pos2::new(c.x - dx, c.y + dy),
        ],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [
            Pos2::new(c.x - dx + 2.6, c.y + dy + 2.4),
            Pos2::new(c.x - dx, c.y + dy),
        ],
        Stroke::new(1.4, col),
    );
}

pub fn draw_play_glyph(painter: &Painter, center: Pos2, radius: f32, col: Color32) {
    let pts = vec![
        center + Vec2::new(-radius * 0.55, -radius * 0.78),
        center + Vec2::new(radius * 0.85, 0.0),
        center + Vec2::new(-radius * 0.55, radius * 0.78),
    ];
    painter.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
}

pub fn draw_warning_glyph(painter: &Painter, center: Pos2, radius: f32, col: Color32) {
    let pts = vec![
        center + Vec2::new(0.0, -radius),
        center + Vec2::new(radius * 0.95, radius * 0.8),
        center + Vec2::new(-radius * 0.95, radius * 0.8),
    ];
    painter.add(egui::Shape::closed_line(pts, Stroke::new(1.5, col)));
    painter.line_segment(
        [
            center + Vec2::new(0.0, -radius * 0.35),
            center + Vec2::new(0.0, radius * 0.25),
        ],
        Stroke::new(1.5, col),
    );
    painter.circle_filled(center + Vec2::new(0.0, radius * 0.52), 1.1, col);
}

pub fn draw_check_glyph(painter: &Painter, center: Pos2, col: Color32) {
    let p1 = Pos2::new(center.x - 3.5, center.y + 0.2);
    let p2 = Pos2::new(center.x - 1.0, center.y + 2.8);
    let p3 = Pos2::new(center.x + 3.8, center.y - 2.6);
    painter.line_segment([p1, p2], Stroke::new(1.4, col));
    painter.line_segment([p2, p3], Stroke::new(1.4, col));
}

/// Subtle circular `?` explainer button that opens a calm `XMP:Rating` popover on click.
pub fn question_help_button(ui: &mut Ui, id_salt: &str, pal: &Palette, txt: &Texts) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(18.0, 18.0), Sense::click());
    let hovered = resp.hovered();
    let fill = if hovered {
        pal.card_hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(9),
        fill,
        Stroke::new(1.0, pal.border),
        egui::StrokeKind::Inside,
    );
    draw_question_glyph(
        ui.painter(),
        rect.center(),
        if hovered { pal.fg } else { pal.muted },
    );
    let resp = resp
        .on_hover_text(txt.t("О рейтинге XMP:Rating", "About XMP:Rating"))
        .on_hover_cursor(CursorIcon::Help);

    let popup_id = ui.make_persistent_id(id_salt);
    egui::Popup::from_toggle_button_response(&resp)
        .id(popup_id)
        .show(|ui| {
            ui.set_min_width(268.0);
            ui.set_max_width(292.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(
                RichText::new(txt.t("Рейтинг фото (XMP:Rating)", "Photo Rating (XMP:Rating)"))
                    .size(FONT_BODY)
                    .strong()
                    .color(pal.fg),
            );
            ui.add(
                egui::Label::new(
                    RichText::new(txt.t(
                        "Оценка 0–5 звёзд сохраняется в стандартный тег XMP:Rating без пересжатия изображения. Читается в Adobe Lightroom, Bridge, digiKam, FastStone и Проводнике Windows.",
                        "0–5 star rating is written to the standard XMP:Rating tag without re-encoding pixels. Compatible with Adobe Lightroom, Bridge, digiKam, FastStone, and Windows Explorer.",
                    ))
                    .size(FONT_META)
                    .color(pal.muted),
                )
                .wrap(),
            );
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                draw_keycap(ui, "1–5", pal);
                ui.label(
                    RichText::new(txt.t("задать", "set"))
                        .size(FONT_META)
                        .color(pal.muted),
                );
                ui.add_space(4.0);
                draw_keycap(ui, "0", pal);
                ui.label(
                    RichText::new(txt.t("сбросить", "clear"))
                        .size(FONT_META)
                        .color(pal.muted),
                );
            });
            ui.label(
                RichText::new(txt.t(
                    "Повторный клик по активной звезде снимает оценку.",
                    "Clicking the active star again clears the rating.",
                ))
                .size(FONT_META)
                .color(pal.muted),
            );
        });
}

/// Small keyboard keycap badge.
pub fn draw_keycap(ui: &mut Ui, key: &str, pal: &Palette) {
    egui::Frame::NONE
        .fill(pal.card)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(
                RichText::new(key)
                    .font(FontId::monospace(FONT_META))
                    .color(pal.fg),
            );
        });
}

/// Clean button with painted vector down-chevron (`28px` height).
pub fn dropdown_button(ui: &mut Ui, enabled: bool, label: &str, pal: &Palette) -> Response {
    let font = FontId::proportional(FONT_BODY);
    let text_col = if enabled { pal.fg } else { pal.muted };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, text_col);
    let w = (galley.size().x + 28.0).ceil();
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(w, 28.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hovered = enabled && resp.hovered();
    let fill = if hovered { pal.card_hover } else { pal.card };
    ui.painter().rect(
        rect,
        CornerRadius::same(6),
        fill,
        Stroke::new(1.0, pal.border),
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(
        Pos2::new(rect.min.x + 10.0, rect.center().y - galley.size().y * 0.5),
        galley,
        text_col,
    );
    draw_chevron_down_glyph(
        ui.painter(),
        Pos2::new(rect.max.x - 10.5, rect.center().y + 0.5),
        if enabled { pal.muted } else { pal.border },
    );
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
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
    let stroke = Stroke::new(1.0, pal.border);
    ui.painter().rect(
        rect,
        CornerRadius::same(6),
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
    painter.line_segment(
        [tip, Pos2::new(tip.x + 4.0, tip.y - 3.5)],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [tip, Pos2::new(tip.x + 4.0, tip.y + 3.5)],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [tip, Pos2::new(r.max.x - 3.0, mid_y - 1.5)],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [
            Pos2::new(r.max.x - 3.0, mid_y - 1.5),
            Pos2::new(r.max.x - 1.0, mid_y + 1.5),
        ],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [
            Pos2::new(r.max.x - 1.0, mid_y + 1.5),
            Pos2::new(r.max.x - 4.0, r.max.y - 1.5),
        ],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [
            Pos2::new(r.max.x - 4.0, r.max.y - 1.5),
            Pos2::new(r.min.x + 4.5, r.max.y - 1.5),
        ],
        Stroke::new(1.4, col),
    );
}

pub fn draw_redo_glyph(painter: &Painter, r: Rect, col: Color32) {
    let mid_y = r.center().y;
    let tip = Pos2::new(r.max.x - 1.5, mid_y - 1.5);
    painter.line_segment(
        [tip, Pos2::new(tip.x - 4.0, tip.y - 3.5)],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [tip, Pos2::new(tip.x - 4.0, tip.y + 3.5)],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [tip, Pos2::new(r.min.x + 3.0, mid_y - 1.5)],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [
            Pos2::new(r.min.x + 3.0, mid_y - 1.5),
            Pos2::new(r.min.x + 1.0, mid_y + 1.5),
        ],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [
            Pos2::new(r.min.x + 1.0, mid_y + 1.5),
            Pos2::new(r.min.x + 4.0, r.max.y - 1.5),
        ],
        Stroke::new(1.4, col),
    );
    painter.line_segment(
        [
            Pos2::new(r.min.x + 4.0, r.max.y - 1.5),
            Pos2::new(r.max.x - 4.5, r.max.y - 1.5),
        ],
        Stroke::new(1.4, col),
    );
}

pub fn draw_star_glyph(painter: &Painter, center: Pos2, radius: f32, filled: bool, col: Color32) {
    let mut pts = Vec::with_capacity(10);
    for i in 0..10 {
        let angle = -std::f32::consts::FRAC_PI_2 + (i as f32) * std::f32::consts::PI / 5.0;
        let r = if i % 2 == 0 { radius } else { radius * 0.45 };
        pts.push(center + Vec2::new(angle.cos() * r, angle.sin() * r));
    }
    if filled {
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

/// Crisp vector sun glyph (zero Unicode tofu).
pub fn draw_sun_glyph(painter: &Painter, center: Pos2, col: Color32) {
    painter.circle_filled(center, 2.7, col);
    for i in 0..8 {
        let a = (i as f32) * std::f32::consts::FRAC_PI_4;
        let dir = Vec2::new(a.cos(), a.sin());
        painter.line_segment(
            [center + dir * 4.3, center + dir * 6.1],
            Stroke::new(1.25, col),
        );
    }
}

/// Crisp vector crescent moon glyph (zero Unicode tofu).
pub fn draw_moon_glyph(painter: &Painter, center: Pos2, col: Color32, cutout_bg: Color32) {
    let r = 5.3;
    painter.circle_filled(center, r, col);
    painter.circle_filled(center + Vec2::new(r * 0.48, -r * 0.32), r * 0.82, cutout_bg);
}

/// Compact segmented Sun (Daylight) / Moon (OLED) theme switcher matching `28px` toolbar height.
pub fn theme_sun_moon_toggle(
    ui: &mut Ui,
    is_oled: bool,
    pal: &Palette,
    tip_daylight: &str,
    tip_oled: &str,
) -> Option<ThemeKind> {
    let mut picked = None;
    segmented_frame(pal).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let items = if ui.layout().main_dir() == egui::Direction::LeftToRight {
                [
                    (ThemeKind::Daylight, !is_oled, true, tip_daylight),
                    (ThemeKind::Oled, is_oled, false, tip_oled),
                ]
            } else {
                [
                    (ThemeKind::Oled, is_oled, false, tip_oled),
                    (ThemeKind::Daylight, !is_oled, true, tip_daylight),
                ]
            };

            for (target_kind, active, is_sun, tip) in items {
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(26.0, 22.0), Sense::click());
                let resp = resp
                    .on_hover_text(tip)
                    .on_hover_cursor(CursorIcon::PointingHand);
                let bg = if active {
                    pal.pill_active_bg
                } else if resp.hovered() {
                    pal.card_hover
                } else {
                    Color32::TRANSPARENT
                };
                let effective_bg = if bg == Color32::TRANSPARENT {
                    pal.pill_bg
                } else {
                    bg
                };
                let stroke = if active {
                    Stroke::new(1.0, pal.border)
                } else {
                    Stroke::NONE
                };
                ui.painter().rect(
                    rect,
                    CornerRadius::same(5),
                    bg,
                    stroke,
                    egui::StrokeKind::Inside,
                );
                let col = if active { pal.fg } else { pal.muted };
                if is_sun {
                    draw_sun_glyph(ui.painter(), rect.center(), col);
                } else {
                    draw_moon_glyph(ui.painter(), rect.center(), col, effective_bg);
                }
                if resp.clicked() {
                    picked = Some(target_kind);
                }
            }
        });
    });
    picked
}

/// Reusable quiet segmented container track (`7px` outer, `2px` pad, `5px` inner -> `28px` total height).
pub fn segmented_frame(pal: &Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(pal.pill_bg)
        .corner_radius(CornerRadius::same(7))
        .stroke(Stroke::new(1.0, pal.subtle_border))
        .inner_margin(egui::Margin::same(2))
}

/// Quiet neutral format badge so photographs carry the color, never neon pills.
pub fn format_badge_colors(
    _is_video: bool,
    _is_raw: bool,
    _is_png: bool,
    _pal: &Palette,
) -> (Color32, Color32) {
    (
        Color32::from_rgba_unmultiplied(15, 15, 16, 212),
        Color32::from_rgb(237, 237, 237),
    )
}

pub fn draw_badge(painter: &Painter, pos: Pos2, text: &str, bg: Color32, fg: Color32) -> Rect {
    let galley = painter.layout_no_wrap(text.to_string(), FontId::monospace(FONT_META), fg);
    let sz = galley.size() + Vec2::new(8.0, 2.0);
    let rect = Rect::from_min_size(pos, sz);
    painter.rect_filled(rect, CornerRadius::same(4), bg);
    painter.galley(rect.min + Vec2::new(4.0, 1.0), galley, fg);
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
    fn wcag_contrast_passes_aa_for_key_pairs() {
        for (name, pal) in [
            ("daylight", Palette::daylight()),
            ("darkroom", Palette::darkroom()),
            ("oled", Palette::oled()),
        ] {
            assert!(
                contrast_ratio(pal.fg, pal.bg) >= 12.0,
                "{name} fg/bg contrast"
            );
            assert!(
                contrast_ratio(pal.fg, pal.surface) >= 12.0,
                "{name} fg/surface contrast"
            );
            assert!(
                contrast_ratio(pal.muted, pal.surface) >= 4.5,
                "{name} muted/surface contrast"
            );
            assert!(
                contrast_ratio(pal.dirty, pal.surface) >= 4.5,
                "{name} dirty/surface contrast"
            );
            assert!(
                contrast_ratio(pal.danger, pal.surface) >= 4.5,
                "{name} danger/surface contrast"
            );
            assert!(
                contrast_ratio(pal.tagged, pal.surface) >= 4.5,
                "{name} tagged/surface contrast"
            );
            assert!(
                contrast_ratio(pal.cta_fg, pal.cta_bg) >= 12.0,
                "{name} cta contrast"
            );
            assert!(
                contrast_ratio(pal.overlay_fg, pal.overlay_bg) >= 10.0,
                "{name} overlay contrast"
            );
        }
    }
}
