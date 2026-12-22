use super::{editing::View, theme};
use crate::i18n::Text;
use eframe::egui::{
    self, Color32, FontId, Pos2, Response, RichText, Sense, Stroke, Ui, Vec2, vec2,
};
pub(super) use lucide_icons::Icon as Glyph;

fn font(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("lucide".into()))
}

pub(super) fn glyph(icon: Glyph, size: f32) -> RichText {
    RichText::new(icon.unicode().to_string()).font(font(size))
}

pub(super) fn paint(ui: &Ui, icon: Glyph, center: Pos2, size: f32, color: Color32) {
    ui.painter().text(
        center,
        egui::Align2::CENTER_CENTER,
        icon.unicode(),
        font(size),
        color,
    );
}

pub(super) fn icon_button(ui: &mut Ui, icon: Glyph, hint: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(28., 28.), Sense::click());
    let visuals = ui.style().interact(&response);
    if response.hovered() || response.has_focus() {
        ui.painter().rect(
            rect,
            6.,
            visuals.weak_bg_fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
    }
    paint(ui, icon, rect.center(), 16., visuals.text_color());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), hint));
    response.on_hover_text(hint)
}

pub(super) fn search(ui: &mut Ui, query: &mut String, label: Text) -> egui::Response {
    let colors = theme::colors(ui);
    let mut field = ui.add(
        egui::TextEdit::singleline(query)
            .id_salt(label)
            .hint_text(label.get())
            .desired_width(f32::INFINITY)
            .margin(egui::Margin {
                left: 30,
                right: 25,
                top: 7,
                bottom: 7,
            }),
    );
    paint(
        ui,
        Glyph::Search,
        field.rect.left_center() + vec2(16., 0.),
        16.,
        colors.muted,
    );
    if !query.is_empty() {
        let p = field.rect.right_center() - vec2(13., 0.);
        let clear = ui.interact(
            egui::Rect::from_center_size(p, vec2(24., 24.)),
            field.id.with("clear"),
            Sense::click(),
        );
        clear.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, Text::ClearSearch.get())
        });
        let ink = if clear.hovered() || clear.has_focus() {
            colors.green
        } else {
            colors.muted
        };
        paint(ui, Glyph::X, p, 14., ink);
        if clear
            .on_hover_text(Text::ClearSearch.get())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
            || (field.has_focus() || field.lost_focus())
                && !egui::Popup::is_any_open(ui.ctx())
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            query.clear();
            field.mark_changed();
            field.request_focus();
        }
    }
    field
}

pub(super) fn file_label(ui: &Ui, name: &str, width: f32) -> std::sync::Arc<egui::Galley> {
    egui::WidgetText::from(name).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        width.max(1.),
        egui::TextStyle::Body,
    )
}

pub(super) fn file_icon(ui: &Ui, path: &std::path::Path) -> (Glyph, Color32) {
    let colors = theme::colors(ui);
    match path.extension().and_then(|x| x.to_str()).unwrap_or("") {
        "bib" => (Glyph::BookMarked, colors.warning),
        "cls" | "sty" => (Glyph::FileCog, colors.reference),
        "typ" => (Glyph::FileType2, colors.green),
        _ if crate::project::asset(path) => (Glyph::FileImage, colors.green),
        _ => (Glyph::FileCode2, colors.command),
    }
}

pub(super) fn view_switch(ui: &mut Ui, current: View, compact: bool) -> Option<View> {
    segmented(
        ui,
        current,
        compact,
        &[
            (View::Source, Glyph::CodeXml, Text::Source),
            (View::Split, Glyph::Columns2, Text::Split),
            (View::Proof, Glyph::BookOpen, Text::Preview),
        ],
    )
}

// Both settings rows and the header align controls to the right.
pub(super) fn segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    current: T,
    compact: bool,
    choices: &[(T, Glyph, Text)],
) -> Option<T> {
    let colors = theme::colors(ui);
    let mut choice = None;
    let width = if compact {
        36.
    } else {
        choices
            .iter()
            .map(|(_, _, label)| {
                ui.painter()
                    .layout_no_wrap(label.get().into(), FontId::proportional(13.), colors.ink)
                    .size()
                    .x
                    + 42.
            })
            .fold(if choices.len() == 2 { 80. } else { 70. }, f32::max)
            .ceil()
    };
    let total = (width + 2.) * choices.len() as f32 + 4.;
    let (frame, _) = ui.allocate_exact_size(vec2(total, 34.), Sense::hover());
    ui.painter().rect_filled(frame, 9., colors.canvas);
    let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(frame.shrink(3.)));
    ui.spacing_mut().item_spacing.x = 2.;
    for &(view, glyph, label) in choices.iter().rev() {
        let selected = current == view;
        let ink = if selected { colors.green } else { colors.muted };
        let text =
            ui.painter()
                .layout_no_wrap(label.get().to_owned(), FontId::proportional(13.), ink);
        let (rect, response) = ui.allocate_exact_size(vec2(width, 28.), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                label.get(),
            )
        });
        if selected || response.hovered() || response.has_focus() {
            let fill = if selected {
                if ui.visuals().dark_mode {
                    colors.tint
                } else {
                    colors.panel
                }
            } else {
                colors.hover
            };
            let border = if response.has_focus() {
                Stroke::new(1_f32, colors.green)
            } else {
                Stroke::NONE
            };
            ui.painter()
                .rect(rect, 6., fill, border, egui::StrokeKind::Inside);
        }
        let center = rect.center();
        if compact {
            paint(ui, glyph, center, 16., ink);
        } else {
            let x = center.x - (text.size().x + 22.) / 2.;
            paint(ui, glyph, egui::pos2(x + 8., center.y), 16., ink);
            ui.painter().galley(
                egui::pos2(x + 22., center.y - text.size().y / 2.),
                text,
                ink,
            );
        }
        if response.clicked() {
            choice = Some(view);
        }
        if compact {
            response.on_hover_text(label.get());
        }
    }
    choice
}

#[cfg(windows)]
pub(super) fn overleaf_mark(ui: &Ui, center: Pos2, points: f32, ink: Color32) {
    let id = egui::Id::new("overleaf-mark");
    let icon = ui
        .data(|d| d.get_temp::<egui::TextureHandle>(id))
        .unwrap_or_else(|| {
            let tree = resvg::usvg::Tree::from_data(
                include_bytes!("../../assets/overleaf.svg"),
                &Default::default(),
                &Default::default(),
            )
            .unwrap();
            let mut pixels = resvg::tiny_skia::Pixmap::new(48, 48).unwrap();
            resvg::render(
                &tree,
                resvg::tiny_skia::Transform::from_scale(2., 2.),
                &mut pixels.as_mut(),
            );
            let image = egui::ColorImage::from_rgba_premultiplied([48, 48], pixels.data());
            let texture = ui.ctx().load_texture("overleaf", image, Default::default());
            ui.data_mut(|d| d.insert_temp(id, texture.clone()));
            texture
        });
    let size = Vec2::splat(points);
    egui::Image::new((icon.id(), size))
        .tint(ink)
        .paint_at(ui, egui::Rect::from_center_size(center, size));
}

#[derive(Clone, Copy)]
pub(super) enum Icon {
    #[cfg(not(windows))]
    Sidebar,
    #[cfg(windows)]
    Overleaf,
    Check,
    Retry,
    Working,
    Play,
    Down,
    Back,
    Previous,
    Next,
    ZoomOut,
    ZoomIn,
    Download,
    Locate,
}

impl Icon {
    pub fn button(self, ui: &mut Ui, label: &str, description: &str, selected: bool) -> Response {
        let text = ui.painter().layout_no_wrap(
            label.to_owned(),
            FontId::proportional(13.),
            Color32::PLACEHOLDER,
        );
        #[cfg(windows)]
        let rail = matches!(self, Self::Overleaf);
        #[cfg(not(windows))]
        let rail = matches!(self, Self::Sidebar);
        let width = if rail {
            theme::RAIL_WIDTH - 14.
        } else if label.is_empty() {
            27.
        } else {
            25. + text.size().x
        };
        let (rect, response) =
            ui.allocate_exact_size(vec2(width, if rail { 34. } else { 27. }), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Button,
                ui.is_enabled(),
                selected,
                if description.is_empty() {
                    label
                } else {
                    description
                },
            )
        });
        let visuals = ui.style().interact_selectable(&response, selected);
        ui.painter().rect(
            rect,
            visuals.corner_radius,
            if response.hovered() || response.has_focus() || selected {
                visuals.weak_bg_fill
            } else {
                Color32::TRANSPARENT
            },
            if response.has_focus() {
                Stroke::new(1_f32, theme::colors(ui).green)
            } else {
                Stroke::NONE
            },
            egui::StrokeKind::Inside,
        );
        let center = if label.is_empty() {
            rect.center()
        } else {
            egui::pos2(rect.left() + 11., rect.center().y)
        };
        self.paint(
            ui,
            center,
            if rail {
                theme::colors(ui).green
            } else {
                visuals.text_color()
            },
        );
        if !label.is_empty() {
            let pos = egui::pos2(center.x + 10., center.y - text.size().y / 2.);
            ui.painter().galley(pos, text, visuals.text_color());
        }
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if description.is_empty() {
            response
        } else {
            response.on_hover_text(description)
        }
    }

    pub(super) fn paint(self, ui: &Ui, center: Pos2, ink: Color32) {
        let painter = ui.painter();
        let icon = match self {
            #[cfg(not(windows))]
            Self::Sidebar => Glyph::PanelLeft,
            #[cfg(windows)]
            Self::Overleaf => {
                overleaf_mark(ui, center, 24., ink);
                return;
            }
            Self::Play => {
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        center + vec2(-4., -6.),
                        center + vec2(6., 0.),
                        center + vec2(-4., 6.),
                    ],
                    ink,
                    Stroke::NONE,
                ));
                return;
            }
            Self::Working => {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(70));
                let start = ui.input(|i| i.time.rem_euclid(1.) as f32) * std::f32::consts::TAU;
                let arc = (0..=24)
                    .map(|i| center + Vec2::angled(start + i as f32 * 0.2) * 6.)
                    .collect();
                painter.add(egui::Shape::line(arc, Stroke::new(1.7_f32, ink)));
                return;
            }
            Self::Check => Glyph::CircleCheck,
            Self::Retry => Glyph::RefreshCw,
            Self::Down => Glyph::ChevronDown,
            Self::Back => Glyph::Undo2,
            Self::Previous => Glyph::ChevronLeft,
            Self::Next => Glyph::ChevronRight,
            Self::ZoomOut => Glyph::Minus,
            Self::ZoomIn => Glyph::Plus,
            Self::Download => Glyph::Download,
            Self::Locate => Glyph::LocateFixed,
        };
        paint(ui, icon, center, 16., ink);
    }
}
