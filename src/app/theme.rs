use eframe::egui::{self, Color32, FontId, vec2};
use std::fs;

pub(super) const INK: Color32 = Color32::from_rgb(35, 45, 42);
pub(super) const GREEN: Color32 = Color32::from_rgb(30, 109, 87);
pub(super) const RAIL_WIDTH: f32 = 42.;
pub(super) const CHROME: Color32 = Color32::from_rgb(24, 27, 30);
pub(super) const NAVIGATION: Color32 = Color32::from_rgb(31, 34, 37);
pub(super) const GUTTER: i8 = 4;
pub(super) const PANEL_EDGE: egui::Stroke = egui::Stroke {
    width: 1.,
    color: Color32::from_rgb(47, 51, 54),
};
pub(super) const PANEL_RADIUS: u8 = 7;
pub(super) const PANEL: Color32 = Color32::from_rgb(37, 41, 44);
pub(super) const SOURCE: Color32 = Color32::from_rgb(27, 30, 33);

pub(crate) fn fonts() -> &'static egui::FontDefinitions {
    static FONTS: std::sync::OnceLock<egui::FontDefinitions> = std::sync::OnceLock::new();
    FONTS.get_or_init(load_fonts)
}

fn load_fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    #[cfg(windows)]
    let system_font = std::env::var_os("WINDIR").and_then(|dir| {
        let fonts = std::path::Path::new(&dir).join("Fonts");
        ["Deng.ttf", "msyh.ttc", "simsun.ttc"]
            .iter()
            .find_map(|name| fs::read(fonts.join(name)).ok())
    });
    #[cfg(target_os = "linux")]
    let system_font = crate::platform::linux::chinese_font().and_then(|font| {
        let bytes = fs::read(&font.file).ok()?;
        ttf_parser::Face::parse(&bytes, font.index)
            .ok()?
            .glyph_index('中')?;
        let mut data = egui::FontData::from_owned(bytes);
        data.index = font.index;
        Some(data)
    });
    #[cfg(not(any(windows, target_os = "linux")))]
    let system_font = [
        "/System/Library/Fonts/PingFang.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ]
    .iter()
    .find_map(|path| fs::read(path).ok());
    #[cfg(not(target_os = "linux"))]
    let system_font = system_font.map(egui::FontData::from_owned);
    let mut paper_fonts = Vec::new();
    #[cfg(windows)]
    let mut lookup = crate::typeset::lookup();
    #[cfg(not(windows))]
    let mut lookup = crate::platform::command("kpsewhich");
    lookup.args(["lmroman10-regular.otf", "FandolSong-Regular.otf"]);
    #[cfg(target_os = "linux")]
    lookup.arg("YinshuiSong-Regular.ttf");
    if let Ok(paths) = lookup.output() {
        // Keep Latin Modern and one CJK paper face when both sets are installed.
        for path in String::from_utf8_lossy(&paths.stdout).lines().take(2) {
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
    // On systems without a Chinese UI font, reuse the face already loaded for paper.
    let cjk = if let Some(data) = system_font {
        fonts.font_data.insert("system-cjk".into(), data.into());
        paper_fonts.push("system-cjk".into());
        Some("system-cjk")
    } else {
        paper_fonts
            .iter()
            .find(|name| {
                name.ends_with("FandolSong-Regular.otf")
                    || name.ends_with("YinshuiSong-Regular.ttf")
            })
            .map(String::as_str)
    };
    if let Some(name) = cjk {
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            // Full-width punctuation should use the CJK face before emoji fallback.
            let faces = fonts.families.get_mut(&family).unwrap();
            let index = faces
                .iter()
                .position(|face| face.contains("Emoji"))
                .unwrap_or(faces.len());
            faces.insert(index, name.into());
        }
    }
    fonts
        .families
        .insert(egui::FontFamily::Name("paper".into()), paper_fonts);
    fonts
}

pub(super) fn configure(ctx: &egui::Context) {
    ctx.set_fonts(fonts().clone());
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    let widgets = &mut style.visuals.widgets;
    for w in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        w.corner_radius = 5.into();
        w.expansion = 0.;
    }
    widgets.inactive.weak_bg_fill = Color32::from_rgb(48, 53, 57);
    widgets.hovered.weak_bg_fill = Color32::from_rgb(58, 65, 69);
    widgets.active.weak_bg_fill = Color32::from_rgb(69, 78, 82);
    widgets.hovered.bg_stroke = egui::Stroke::NONE;
    widgets.active.bg_stroke = egui::Stroke::NONE;
    style.visuals.window_corner_radius = 8.into();
    style.visuals.menu_corner_radius = 7.into();
    style.visuals.panel_fill = PANEL;
    style.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(213, 223, 231);
    style.visuals.widgets.inactive.fg_stroke.color = Color32::from_rgb(225, 232, 237);
    style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(53, 59, 64);
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(65, 73, 79);
    style.visuals.widgets.noninteractive.bg_stroke.color = Color32::from_rgb(65, 72, 78);
    style.visuals.extreme_bg_color = Color32::from_rgb(27, 31, 35);
    style.visuals.hyperlink_color = Color32::from_rgb(134, 215, 192);
    style.visuals.text_cursor.stroke.color = Color32::from_rgb(141, 226, 199);
    style.visuals.selection.bg_fill = Color32::from_rgb(44, 83, 79);
    style.visuals.selection.stroke.color = Color32::from_rgb(160, 226, 206);
    style.visuals.window_fill = PANEL;
    style.spacing.item_spacing = vec2(7., 5.);
    style.spacing.button_padding = vec2(10., 5.);
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(14.));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(14.));
    ctx.set_style(style);
}
