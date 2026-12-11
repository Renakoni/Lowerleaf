use eframe::egui::{self, Color32, FontId, vec2};
use std::fs;

pub(super) const INK: Color32 = Color32::from_rgb(35, 45, 42);
pub(super) const MUTED: Color32 = Color32::from_rgb(166, 181, 192);
pub(super) const GREEN: Color32 = Color32::from_rgb(30, 109, 87);
pub(super) const DESK: Color32 = Color32::from_rgb(208, 214, 218);
pub(super) const RAIL_WIDTH: f32 = 42.;
pub(super) const CHROME: Color32 = Color32::from_rgb(33, 37, 41);
pub(super) const PANEL: Color32 = Color32::from_rgb(40, 45, 49);

pub(super) fn configure(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let system_fonts = [
        "C:/Windows/Fonts/Deng.ttf",
        "C:/Windows/Fonts/msyh.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ];
    if let Some(data) = system_fonts.iter().find_map(|p| fs::read(p).ok()) {
        fonts
            .font_data
            .insert("system-cjk".into(), egui::FontData::from_owned(data).into());
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts
                .families
                .get_mut(&family)
                .unwrap()
                .push("system-cjk".into());
        }
    }
    let mut paper_fonts = Vec::new();
    if let Ok(paths) = crate::platform::command("kpsewhich")
        .args(["lmroman10-regular.otf", "FandolSong-Regular.otf"])
        .output()
    {
        for path in String::from_utf8_lossy(&paths.stdout).lines() {
            if let Ok(bytes) = fs::read(path.trim()) {
                paper_fonts.push(path.to_owned());
                fonts
                    .font_data
                    .insert(path.into(), egui::FontData::from_owned(bytes).into());
            }
        }
    }
    paper_fonts.extend(
        fonts.families[&egui::FontFamily::Proportional]
            .iter()
            .cloned(),
    );
    fonts
        .families
        .insert(egui::FontFamily::Name("paper".into()), paper_fonts);
    ctx.set_fonts(fonts);
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = PANEL;
    style.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(213, 223, 231);
    style.visuals.widgets.inactive.fg_stroke.color = Color32::from_rgb(225, 232, 237);
    style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(53, 59, 64);
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(65, 73, 79);
    style.visuals.widgets.noninteractive.bg_stroke.color = Color32::from_rgb(65, 72, 78);
    style.visuals.extreme_bg_color = Color32::from_rgb(27, 31, 35);
    style.visuals.hyperlink_color = Color32::from_rgb(134, 215, 192);
    style.visuals.text_cursor.stroke.color = Color32::from_rgb(141, 226, 199);
    style.visuals.selection.bg_fill = Color32::from_rgb(50, 99, 93);
    style.visuals.window_fill = PANEL;
    style.spacing.item_spacing = vec2(7., 5.);
    style.spacing.button_padding = vec2(10., 5.);
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(15.));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(14.));
    ctx.set_style(style);
}
