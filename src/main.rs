// Don't open a console window next to the app on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod core;
mod launcher;

fn main() -> eframe::Result {
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("CrossCorrupt")
        .with_app_id("crosscorrupt")
        .with_inner_size([680.0, 560.0])
        .with_min_inner_size([560.0, 420.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native("CrossCorrupt", options, Box::new(|_cc| Ok(Box::new(app::App::default()))))
}
