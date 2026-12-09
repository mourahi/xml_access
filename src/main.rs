#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod arabic;
mod db;
mod xml;

use eframe::egui;

fn main() -> Result<(), eframe::Error> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([760.0, 480.0])
            .with_title("massar_xml"),
        ..Default::default()
    };
    eframe::run_native(
        "massar_xml",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    )
}
