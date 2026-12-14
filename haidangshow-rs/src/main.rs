#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;

fn main() -> eframe::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Haidangshow Mixer").with_inner_size([1440.0, 900.0]).with_min_inner_size([1024.0, 640.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native("Haidangshow Mixer", options, Box::new(|cc| Ok(Box::new(haidangshow::app::App::new(cc)))))
}
