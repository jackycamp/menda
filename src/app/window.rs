//! Start the native window with the app's renderer, fonts, and defaults.

use anyhow::Result;
use eframe::egui;

use super::install_icon_font;

/// Open a native Menda window.
///
/// # Errors
///
/// Returns an error if the application or native renderer cannot start.
pub fn run_window(create: eframe::AppCreator<'_>) -> Result<()> {
    eframe::run_native(
        "Menda",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1280.0, 825.0])
                .with_min_inner_size([700.0, 520.0]),
            renderer: eframe::Renderer::Wgpu,
            ..Default::default()
        },
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            install_icon_font(&cc.egui_ctx);
            create(cc)
        }),
    )
    .map_err(|error| anyhow::anyhow!("opening the native map: {error}"))
}
