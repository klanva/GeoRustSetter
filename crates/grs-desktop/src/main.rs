#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod coords;
mod deps;
mod grid;
mod i18n;
mod inspector;
mod logging;
mod map_view;
mod paths;
mod settings;
mod sort;
mod theme;
mod thumbs;
mod win32_dwm;

use std::sync::Arc;

use app::{GeoRustSetterApp, LaunchConfig};
use logging::AppLogger;
use paths::AppPaths;
use settings::AppSettings;
use theme::{CustomThemeSeeds, Palette, ThemeKind};

fn main() -> eframe::Result<()> {
    let base_paths = AppPaths::detect();
    let settings = AppSettings::load(&base_paths);
    let effective_paths = if settings.disk_cache_enabled {
        base_paths.clone()
    } else {
        base_paths.as_memory_only()
    };
    let _ = effective_paths.ensure_dirs();

    let logger = AppLogger::new(effective_paths.logs_dir().as_deref());
    logger.install_tracing("info,nom_exif=error,walkers=warn,reqwest=warn");
    logger.push_info(
        "startup",
        format!(
            "GeoRustSetter v{} starting (mode={})",
            env!("CARGO_PKG_VERSION"),
            effective_paths.mode.as_str()
        ),
    );

    let launch = LaunchConfig::from_args_and_env();
    let initial_theme_kind = launch
        .initial_theme
        .unwrap_or_else(|| ThemeKind::from_str_loose(&settings.theme_kind));
    let initial_pal = Palette::for_kind(initial_theme_kind, &CustomThemeSeeds::default());

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("GeoRustSetter")
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([1024.0, 680.0])
        .with_drag_and_drop(true);

    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "GeoRustSetter",
        options,
        Box::new(move |cc| {
            install_windows_cyrillic_fonts(&cc.egui_ctx);
            win32_dwm::apply_native_window_chrome(
                cc,
                initial_pal.dark,
                initial_pal.caption_rgb(),
                initial_pal.text_rgb(),
                initial_pal.border_rgb(),
            );
            Ok(Box::new(GeoRustSetterApp::new(
                cc,
                launch,
                base_paths,
                effective_paths,
                settings,
                logger,
            )))
        }),
    )
}

fn load_window_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../icons/icon.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

/// Load crisp native Windows 11 Cyrillic + Monospace fonts (Segoe UI + Cascadia Mono / Consolas).
fn install_windows_cyrillic_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    for (name, path, family) in [
        (
            "win_segoe_ui",
            r"C:\Windows\Fonts\segoeui.ttf",
            egui::FontFamily::Proportional,
        ),
        (
            "win_cascadia",
            r"C:\Windows\Fonts\CascadiaMono.ttf",
            egui::FontFamily::Monospace,
        ),
        (
            "win_consolas",
            r"C:\Windows\Fonts\consola.ttf",
            egui::FontFamily::Monospace,
        ),
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert(name.to_owned(), Arc::new(egui::FontData::from_owned(bytes)));
            if let Some(vec) = fonts.families.get_mut(&family) {
                vec.insert(0, name.to_owned());
            }
        }
    }

    ctx.set_fonts(fonts);
}
