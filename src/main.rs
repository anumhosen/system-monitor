#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod metrics;
mod settings;
mod tray;
mod win_taskbar;

fn main() -> eframe::Result {
    let start_minimized = std::env::args().any(|arg| arg == "--minimized");
    let icon_image = image::load_from_memory(include_bytes!("../icons/icon.png"))
        .expect("embedded application icon must be a valid PNG")
        .into_rgba8();
    let (icon_width, icon_height) = icon_image.dimensions();
    let icon = eframe::egui::IconData {
        rgba: icon_image.into_raw(),
        width: icon_width,
        height: icon_height,
    };
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("System Monitor")
            .with_inner_size([1180.0, 780.0])
            .with_min_inner_size([900.0, 620.0])
            .with_visible(!start_minimized)
            .with_transparent(true)
            .with_icon(icon),
        ..Default::default()
    };

    eframe::run_native(
        "System Monitor",
        options,
        Box::new(move |context| {
            Ok(Box::new(app::SystemMonitorApp::new(
                context,
                start_minimized,
            )?))
        }),
    )
}
