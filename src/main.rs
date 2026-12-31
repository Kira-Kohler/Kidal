#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio_router;
mod audio_sources;
mod auth;
mod editor;
mod emoji;
mod game_catalog;
mod library;
mod medal_api;
mod medal_bridge;
mod medal_links;
mod medal_registration;
mod medal_settings;
mod microphone;
mod platform;
mod player;
mod prepared_clip;
mod process_audio;
mod recorder;
mod theme;

const USER_AGENT: &str = concat!("Kidal/", env!("CARGO_PKG_VERSION"));
const MEDAL_USER_AGENT: &str = concat!(
    "Kidal/",
    env!("CARGO_PKG_VERSION"),
    " (Windows; string_id_v2)"
);

fn main() -> eframe::Result {
    let background = std::env::args_os().skip(1).any(|arg| arg == "--tray");
    let Some(_instance) = platform::tray::Instance::acquire(background) else {
        return Ok(());
    };
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Kidal")
            .with_visible(!background)
            .with_inner_size([1320.0, 850.0])
            .with_min_inner_size([1000.0, 680.0])
            .with_decorations(false)
            .with_icon(theme::app_icon()),
        renderer: eframe::Renderer::Glow,
        multisampling: 0,
        vsync: true,
        ..Default::default()
    };
    eframe::run_native(
        "Kidal",
        options,
        Box::new(move |cc| Ok(Box::new(app::MedalApp::new(cc, background)))),
    )
}
