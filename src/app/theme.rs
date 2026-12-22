use eframe::egui::{self, Color32, FontFamily, FontId, RichText, Stroke, Ui, vec2};
use std::fs;

pub(super) const GUTTER: i8 = 5;
pub(super) const PANEL_RADIUS: u8 = 8;
pub(super) const RAIL_WIDTH: f32 = 52.;

pub(super) struct Palette {
    pub ink: Color32,
    pub muted: Color32,
    pub green: Color32,
    pub tint: Color32,
    pub danger: Color32,
    pub warning: Color32,
    pub chrome: Color32,
    pub navigation: Color32,
    pub rail: Color32,
    pub panel: Color32,
    pub source: Color32,
    pub tabs: Color32,
    pub canvas: Color32,
    pub rule: Color32,
    pub border: Color32,
    pub hover: Color32,
    pub comment: Color32,
    pub command: Color32,
    pub punctuation: Color32,
    pub reference: Color32,
    pub removed: Color32,
    pub added: Color32,
    pub search: Color32,
    pub current_match: Color32,
}

impl Palette {
    pub fn edge(&self) -> Stroke {
        Stroke::new(1_f32, self.rule)
    }
}

pub(super) const LIGHT: Palette = Palette {
    ink: Color32::from_rgb(31, 45, 46),
    muted: Color32::from_rgb(90, 106, 109),
    green: Color32::from_rgb(17, 107, 89),
    tint: Color32::from_rgb(216, 239, 230),
    danger: Color32::from_rgb(171, 56, 54),
    warning: Color32::from_rgb(145, 79, 20),
    chrome: Color32::from_rgb(244, 247, 246),
    navigation: Color32::from_rgb(241, 245, 244),
    rail: Color32::from_rgb(237, 242, 241),
    panel: Color32::from_rgb(253, 254, 254),
    source: Color32::from_rgb(251, 253, 252),
    tabs: Color32::from_rgb(232, 238, 236),
    canvas: Color32::from_rgb(229, 235, 233),
    rule: Color32::from_rgb(218, 226, 224),
    border: Color32::from_rgb(201, 212, 210),
    hover: Color32::from_rgb(231, 238, 236),
    comment: Color32::from_rgb(73, 99, 85),
    command: Color32::from_rgb(39, 84, 165),
    punctuation: Color32::from_rgb(143, 67, 26),
    reference: Color32::from_rgb(128, 62, 153),
    removed: Color32::from_rgb(253, 235, 234),
    added: Color32::from_rgb(225, 246, 234),
    search: Color32::from_rgb(214, 237, 248),
    current_match: Color32::from_rgb(255, 231, 171),
};

const DARK: Palette = Palette {
    ink: Color32::from_rgb(225, 233, 236),
    muted: Color32::from_rgb(163, 177, 182),
    green: Color32::from_rgb(139, 219, 196),
    tint: Color32::from_rgb(40, 79, 74),
    danger: Color32::from_rgb(255, 149, 144),
    warning: Color32::from_rgb(234, 187, 114),
    chrome: Color32::from_rgb(23, 26, 28),
    navigation: Color32::from_rgb(32, 35, 38),
    rail: Color32::from_rgb(30, 33, 36),
    panel: Color32::from_rgb(34, 38, 41),
    source: Color32::from_rgb(27, 30, 33),
    tabs: Color32::from_rgb(38, 42, 45),
    canvas: Color32::from_rgb(22, 25, 28),
    rule: Color32::from_rgb(52, 58, 62),
    border: Color32::from_rgb(70, 80, 85),
    hover: Color32::from_rgb(49, 56, 60),
    comment: Color32::from_rgb(146, 180, 166),
    command: Color32::from_rgb(148, 201, 255),
    punctuation: Color32::from_rgb(234, 202, 141),
    reference: Color32::from_rgb(214, 173, 245),
    removed: Color32::from_rgb(75, 42, 46),
    added: Color32::from_rgb(30, 59, 49),
    search: Color32::from_rgb(41, 70, 93),
    current_match: Color32::from_rgb(96, 73, 37),
};

pub(super) fn colors(ui: &Ui) -> &'static Palette {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

pub(super) fn current(ctx: &egui::Context) -> &'static Palette {
    match ctx.theme() {
        egui::Theme::Light => &LIGHT,
        egui::Theme::Dark => &DARK,
    }
}

pub(crate) fn fonts() -> &'static egui::FontDefinitions {
    static FONTS: std::sync::OnceLock<egui::FontDefinitions> = std::sync::OnceLock::new();
    FONTS.get_or_init(load_fonts)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn indexed_face((bytes, index): (Vec<u8>, u32)) -> egui::FontData {
    let mut data = egui::FontData::from_owned(bytes);
    data.index = index;
    data
}

#[cfg(any(windows, target_os = "macos"))]
fn prefer_system_faces(
    fonts: &mut egui::FontDefinitions,
    dir: &std::path::Path,
    body: &str,
    code: &str,
) {
    for (name, family) in [
        (body, FontFamily::Proportional),
        (code, FontFamily::Monospace),
    ] {
        if let Ok(bytes) = fs::read(dir.join(name)) {
            fonts
                .font_data
                .insert(name.into(), egui::FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, name.into());
        }
    }
}

fn load_fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    #[cfg(windows)]
    let system_font = std::env::var_os("WINDIR").and_then(|dir| {
        let fonts = std::path::Path::new(&dir).join("Fonts");
        ["msyh.ttc", "Deng.ttf", "simsun.ttc"]
            .iter()
            .find_map(|name| fs::read(fonts.join(name)).ok())
    });
    #[cfg(target_os = "linux")]
    let system_font = crate::platform::linux::chinese_font().and_then(|font| {
        let bytes = fs::read(&font.file).ok()?;
        ttf_parser::Face::parse(&bytes, font.index)
            .ok()?
            .glyph_index('中')?;
        Some(indexed_face((bytes, font.index)))
    });
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let system_font = [
        "/System/Library/Fonts/PingFang.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ]
    .iter()
    .find_map(|path| fs::read(path).ok());
    #[cfg(target_os = "macos")]
    let system_font = crate::platform::mac_font::ping_fang()
        .or_else(|| crate::platform::mac_font::face("STHeitiSC-Light"))
        .map(indexed_face);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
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
    // Keep UI font changes out of the PDF editing fallback chain.
    let mut heading = Vec::new();
    #[cfg(windows)]
    if let Some(dir) = std::env::var_os("WINDIR") {
        let dir = std::path::Path::new(&dir).join("Fonts");
        prefer_system_faces(&mut fonts, &dir, "segoeui.ttf", "CascadiaMono.ttf");
        for name in ["seguisb.ttf", "msyhbd.ttc"] {
            if let Ok(bytes) = fs::read(dir.join(name)) {
                fonts
                    .font_data
                    .insert(name.into(), egui::FontData::from_owned(bytes).into());
                heading.push(name.to_owned());
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        use crate::platform::mac_font::{face, outline};
        prefer_system_faces(
            &mut fonts,
            std::path::Path::new("/System/Library/Fonts"),
            "SFNS.ttf",
            "Menlo.ttc",
        );
        let latin = outline("HelveticaNeue-Medium", 'A');
        let chinese = face("PingFangSC-Semibold").or_else(|| face("STHeitiSC-Medium"));
        for (name, face) in [("heading-latin", latin), ("heading-sc", chinese)] {
            if let Some(data) = face {
                fonts
                    .font_data
                    .insert(name.into(), indexed_face(data).into());
                heading.push(name.into());
            }
        }
    }
    heading.extend(fonts.families[&FontFamily::Proportional].iter().cloned());
    fonts
        .families
        .insert(FontFamily::Name("heading".into()), heading);
    fonts.font_data.insert(
        "lucide".into(),
        egui::FontData::from_static(lucide_icons::LUCIDE_FONT_BYTES)
            .tweak(egui::FontTweak {
                // Align the icon strokes with Segoe UI and YaHei, including at 150% DPI.
                y_offset_factor: 0.06,
                ..Default::default()
            })
            .into(),
    );
    fonts
        .families
        .insert(FontFamily::Name("lucide".into()), vec!["lucide".into()]);
    fonts
}

pub(super) fn heading(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("heading".into()))
}

pub(super) fn title(text: &str, size: f32) -> RichText {
    RichText::new(text).font(heading(size))
}

pub(super) fn configure(ctx: &egui::Context) {
    ctx.set_fonts(fonts().clone());
    for (mode, colors) in [(egui::Theme::Light, &LIGHT), (egui::Theme::Dark, &DARK)] {
        ctx.style_mut_of(mode, |style| {
            configure_style(style, mode.default_visuals(), colors)
        });
    }
}

pub(super) fn apply(ctx: &egui::Context, dark: bool) {
    ctx.set_theme(egui::Theme::from_dark_mode(dark));
    let window = if dark {
        egui::SystemTheme::Dark
    } else {
        egui::SystemTheme::Light
    };
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(window));
}

fn configure_style(style: &mut egui::Style, mut v: egui::Visuals, colors: &Palette) {
    let w = &mut v.widgets;
    for state in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        state.corner_radius = 7.into();
        state.expansion = 0.;
        state.fg_stroke = Stroke::new(1.4_f32, colors.ink);
        state.bg_stroke = Stroke::new(1_f32, colors.border);
    }
    w.noninteractive.bg_stroke = colors.edge();
    w.noninteractive.bg_fill = colors.navigation;
    w.noninteractive.weak_bg_fill = colors.chrome;
    w.inactive.bg_fill = colors.canvas;
    w.inactive.weak_bg_fill = colors.panel;
    w.hovered.bg_fill = colors.hover;
    w.hovered.weak_bg_fill = colors.hover;
    w.hovered.bg_stroke = Stroke::new(1_f32, colors.border.lerp_to_gamma(colors.ink, 0.28));
    for state in [&mut w.active, &mut w.open] {
        state.bg_fill = colors.tint;
        state.weak_bg_fill = colors.tint;
        state.bg_stroke = Stroke::new(1_f32, colors.green);
        state.fg_stroke.color = colors.green;
    }
    v.weak_text_color = Some(colors.muted);
    v.hyperlink_color = colors.green;
    v.error_fg_color = colors.danger;
    v.warn_fg_color = colors.warning;
    v.text_cursor.stroke.color = colors.green;
    v.selection.bg_fill = colors.tint;
    v.selection.stroke = Stroke::new(1_f32, colors.green);
    v.faint_bg_color = colors.chrome;
    v.extreme_bg_color = colors.navigation;
    v.text_edit_bg_color = Some(colors.panel);
    v.code_bg_color = colors.navigation;
    v.window_corner_radius = 14.into();
    v.window_highlight_topmost = false;
    v.menu_corner_radius = 10.into();
    v.panel_fill = colors.panel;
    v.window_fill = colors.panel;
    v.window_stroke = colors.edge();
    v.popup_shadow = egui::Shadow {
        offset: [0, 5],
        blur: 22,
        spread: 0,
        color: Color32::from_black_alpha(36),
    };
    v.window_shadow = egui::Shadow {
        offset: [0, 12],
        blur: 42,
        spread: 2,
        color: Color32::from_black_alpha(48),
    };
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    style.visuals = v;
    style.animation_time = 0.14;
    style.spacing.item_spacing = vec2(7., 5.);
    style.spacing.button_padding = vec2(11., 5.);
    style.spacing.interact_size.y = 28.;
    style.spacing.menu_margin = egui::Margin::same(6);
    style.spacing.window_margin = egui::Margin::same(20);
    style
        .text_styles
        .insert(egui::TextStyle::Small, FontId::proportional(12.5));
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(14.));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(14.));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, heading(19.));
}

pub(super) fn actions<R>(ui: &mut Ui, draw: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 34.),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 10.;
            draw(ui)
        },
    )
}

pub(super) fn danger_action<'a>(ui: &mut Ui, label: impl egui::IntoAtoms<'a>) -> egui::Response {
    let colors = colors(ui);
    ui.scope(|ui| {
        ui.visuals_mut().override_text_color = Some(colors.danger);
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.hovered.weak_bg_fill = colors.danger.lerp_to_gamma(colors.panel, 0.93);
        widgets.hovered.bg_stroke = Stroke::NONE;
        widgets.active.weak_bg_fill = colors.danger.lerp_to_gamma(colors.panel, 0.90);
        widgets.active.bg_stroke = Stroke::new(1_f32, colors.danger);
        ui.add(
            egui::Button::new(label)
                .min_size(vec2(0., 34.))
                .frame_when_inactive(false),
        )
    })
    .inner
}

pub(super) fn primary(ui: &mut Ui, text: &str, width: f32) -> egui::Response {
    filled(ui, text, width, colors(ui).green)
}

pub(super) fn filled(ui: &mut Ui, text: &str, width: f32, color: Color32) -> egui::Response {
    let colors = colors(ui);
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.weak_bg_fill = color;
        w.hovered.weak_bg_fill = color.lerp_to_gamma(colors.ink, 0.18);
        w.active.weak_bg_fill = color.lerp_to_gamma(colors.ink, 0.28);
        let label = RichText::new(text).font(heading(14.)).color(colors.panel);
        let response = ui.add_sized([width, 34.], egui::Button::new(label).stroke(Stroke::NONE));
        if response.has_focus() {
            ui.painter().rect_stroke(
                response.rect.expand(2.),
                9.,
                (1., color),
                egui::StrokeKind::Outside,
            );
        }
        response
    })
    .inner
}

pub(super) fn modal(ctx: &egui::Context, id: egui::Id, padding: i8) -> egui::Modal {
    egui::Modal::new(id)
        .backdrop_color(if ctx.theme() == egui::Theme::Dark {
            Color32::from_black_alpha(128)
        } else {
            Color32::from_rgba_unmultiplied(14, 33, 32, 95)
        })
        .frame(egui::Frame::window(&ctx.style()).inner_margin(padding))
}
