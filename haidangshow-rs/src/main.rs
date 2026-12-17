#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;

fn main() -> eframe::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    // headless browsers / temporary profiles left by a run that crashed or was force quit
    std::thread::spawn(haidangshow::web::clean_stale_profiles);
    let options = eframe::NativeOptions {
        // our logo in the Dock / taskbar (without it eframe shows its own "e" icon)
        viewport: egui::ViewportBuilder::default()
            .with_title("Haidangshow Mixer")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1024.0, 640.0])
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/logo/icon-256.png")).unwrap_or_default()),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native("Haidangshow Mixer", options, Box::new(|cc| Ok(Box::new(haidangshow::app::App::new(cc)))))
}
