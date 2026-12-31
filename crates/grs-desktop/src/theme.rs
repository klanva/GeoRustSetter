use egui::{Color32, CornerRadius, Stroke, Visuals};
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
    pub fg: Color32,
    pub muted: Color32,
    pub primary: Color32,
    pub on_primary: Color32,
    pub tagged: Color32,
    pub dirty: Color32,
    pub danger: Color32,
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
            card: Color32::from_rgb(0x20, 0x20, 0x24),
            card_hover: Color32::from_rgb(0x29, 0x29, 0x2F),
            border: Color32::from_rgb(0x32, 0x32, 0x38),
            fg: Color32::from_rgb(0xF4, 0xF4, 0xF5),
            muted: Color32::from_rgb(0xA1, 0xA1, 0xAA),
            primary: Color32::from_rgb(0x0E, 0xA5, 0xE9),
            on_primary: Color32::from_rgb(0x09, 0x09, 0x0B),
            tagged: Color32::from_rgb(0x10, 0xB9, 0x81),
            dirty: Color32::from_rgb(0xF5, 0x9E, 0x0B),
            danger: Color32::from_rgb(0xEF, 0x44, 0x44),
            gps_row_bg: Color32::from_rgba_unmultiplied(0x10, 0xB9, 0x81, 28),
            dirty_row_bg: Color32::from_rgba_unmultiplied(0xF5, 0x9E, 0x0B, 32),
            warn_row_bg: Color32::from_rgba_unmultiplied(0xEF, 0x44, 0x44, 32),
        }
    }

    pub fn daylight() -> Self {
        Self {
            dark: false,
            bg: Color32::from_rgb(0xF8, 0xFA, 0xFC),
            surface: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            card: Color32::from_rgb(0xF1, 0xF5, 0xF9),
            card_hover: Color32::from_rgb(0xE2, 0xE8, 0xF0),
            border: Color32::from_rgb(0xCB, 0xD5, 0xE1),
            fg: Color32::from_rgb(0x0F, 0x17, 0x2A),
            muted: Color32::from_rgb(0x47, 0x55, 0x69),
            primary: Color32::from_rgb(0x03, 0x69, 0xA1),
            on_primary: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            tagged: Color32::from_rgb(0x04, 0x78, 0x57),
            dirty: Color32::from_rgb(0xB4, 0x53, 0x09),
            danger: Color32::from_rgb(0xDC, 0x26, 0x26),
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
            card: Color32::from_rgb(0x14, 0x14, 0x17),
            card_hover: Color32::from_rgb(0x1E, 0x1E, 0x23),
            border: Color32::from_rgb(0x36, 0x36, 0x3D),
            fg: Color32::from_rgb(0xFA, 0xFA, 0xFA),
            muted: Color32::from_rgb(0xA1, 0xA1, 0xAA),
            primary: Color32::from_rgb(0x38, 0xBD, 0xF8),
            on_primary: Color32::from_rgb(0x00, 0x00, 0x00),
            tagged: Color32::from_rgb(0x10, 0xB9, 0x81),
            dirty: Color32::from_rgb(0xF5, 0x9E, 0x0B),
            danger: Color32::from_rgb(0xF8, 0x71, 0x71),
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
        let muted = if s.dark {
            Color32::from_rgb(0xA1, 0xA1, 0xAA)
        } else {
            Color32::from_rgb(0x47, 0x55, 0x69)
        };
        Self {
            dark: s.dark,
            bg,
            surface,
            card,
            card_hover,
            border,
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
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.border);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, self.fg);
        visuals.widgets.noninteractive.corner_radius = CornerRadius::same(5);

        visuals.widgets.inactive.bg_fill = self.card;
        visuals.widgets.inactive.weak_bg_fill = self.card;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, self.border);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, self.fg);
        visuals.widgets.inactive.corner_radius = CornerRadius::same(5);

        visuals.widgets.hovered.bg_fill = self.card_hover;
        visuals.widgets.hovered.weak_bg_fill = self.card_hover;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, self.primary);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, self.fg);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(5);

        visuals.widgets.active.bg_fill = self.primary;
        visuals.widgets.active.weak_bg_fill = self.primary;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, self.primary);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, self.on_primary);
        visuals.widgets.active.corner_radius = CornerRadius::same(5);

        let theme = if self.dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        };
        ctx.set_theme(theme);
        ctx.set_visuals_of(theme, visuals);
        ctx.global_style_mut(|style| {
            style.spacing.item_spacing = egui::vec2(6.0, 5.0);
            style.spacing.button_padding = egui::vec2(8.0, 4.0);
            style.spacing.interact_size.y = 24.0;
        });
    }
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
        }
    }
}
