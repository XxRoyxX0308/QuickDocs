// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use quickdocs::{app::QuickDocs, store::Store};

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("QuickDocs")
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([1040.0, 620.0])
            .with_icon(quickdocs::app::icon(64)),
        // The app does this by itself, as it can also paste files.
        clipboard_shortcuts: false,
        ..Default::default()
    };
    // Windows passes the file here when somebody chooses "Open with".
    let file = std::env::args_os().nth(1);
    eframe::run_native(
        "QuickDocs",
        options,
        Box::new(|cc| {
            let mut app = QuickDocs::new(&cc.egui_ctx, Store::default_dir().map(Store::new));
            if let Some(file) = file {
                app.open(file.into());
            }
            Ok(Box::new(app))
        }),
    )
}
