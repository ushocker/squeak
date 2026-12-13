// No console window next to the app on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod macro_editor;
mod mouse_view;
mod panels;
#[cfg(windows)]
mod tray;

use eframe::egui;

fn main() -> eframe::Result {
    #[cfg(windows)]
    let hidden = std::env::args().any(|arg| arg == squeak_core::startup::HIDDEN);
    // Two copies would both set up the mouse, and play each macro twice.
    #[cfg(windows)]
    let Some(only) = squeak_core::startup::Only::claim(!hidden) else { return Ok(()) };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("squeak")
            .with_inner_size([1180.0, 720.0])
            .with_min_inner_size([980.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "squeak",
        options,
        Box::new(move |cc| {
            app::style(&cc.egui_ctx);
            let store = squeak_core::store::Store::open()?;
            // Only for troubleshooting, so it's fine without.
            let _ = squeak_core::log::start(&store.log());
            let mut app = app::App::new(store, Some(squeak_core::keeper::spawn));
            app.start(&cc.egui_ctx);
            #[cfg(windows)]
            {
                app.start_hidden(hidden);
                only.on_reopened(app.reopener(&cc.egui_ctx));
            }
            Ok(Box::new(app))
        }),
    )
}
