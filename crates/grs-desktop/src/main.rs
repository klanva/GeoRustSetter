#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod coords;
mod grid;
mod i18n;
mod inspector;
mod map_view;
mod theme;
mod thumbs;

use std::sync::Arc;

use app::{GeoRustSetterApp, LaunchConfig};
use tracing_subscriber::EnvFilter;

fn main() -> eframe::Result<()> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,nom_exif=error,walkers=warn"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();

    let launch = LaunchConfig::from_args_and_env();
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
            Ok(Box::new(GeoRustSetterApp::new(cc, launch)))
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
