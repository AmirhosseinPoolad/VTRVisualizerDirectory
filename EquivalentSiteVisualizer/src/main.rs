mod app;
mod arch;
mod bg;
mod graph;

use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    let path = std::env::args_os().nth(1).map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("VTR Equivalent Sites Visualizer")
            .with_inner_size([1400.0, 900.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "VTR Equivalent Sites Visualizer",
        options,
        Box::new(move |cc| Ok(Box::new(app::VizApp::new(&cc.egui_ctx, path)))),
    )
}
