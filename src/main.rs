#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod blocks;
mod draft;
mod editor;
mod live;
mod mapping;
#[cfg(test)]
mod mapping_tests;
mod project;
mod typeset;
mod ui;
#[cfg(windows)]
mod windows;
mod workspace;
mod writing;

fn main() -> eframe::Result<()> {
    let file = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    let icon = image::load_from_memory(include_bytes!("../assets/lowerleaf.ico"))
        .expect("bundled icon")
        .into_rgba8();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1180., 800.])
            .with_icon(eframe::egui::IconData {
                width: icon.width(),
                height: icon.height(),
                rgba: icon.into_raw(),
            })
            .with_min_inner_size([740., 480.])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "Lowerleaf",
        options,
        Box::new(move |cc| Ok(Box::new(ui::App::new(cc, file)))),
    )
}
