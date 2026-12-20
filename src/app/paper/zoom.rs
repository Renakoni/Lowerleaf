use super::BLANK_SIZE;
use crate::i18n::{self, Text};
use crate::{
    app::{preferences::Zoom, theme::GREEN, toolbar::Icon},
    editor::Editor,
};
use eframe::egui::{self, Align2, Color32, FontId, Key, Modifiers, RichText, Ui, Vec2, vec2};

const PRESETS: [u16; 10] = [25, 50, 75, 100, 125, 150, 200, 250, 300, 400];

impl Zoom {
    pub(super) fn width(self, page: Vec2, viewport: Vec2) -> f32 {
        match self {
            Self::Width => viewport.x,
            Self::Page => viewport.x.min(viewport.y * page.x / page.y),
            Self::Scale(scale) => page.x * scale,
        }
        .max(1.)
    }

    fn step(&mut self, scale: f32, direction: f32) {
        if (scale <= 0.25 && direction < 0.) || (scale >= 4. && direction > 0.) {
            return;
        }
        let next = scale * 1.12_f32.powf(direction);
        *self = Zoom::Scale(next.clamp(0.25, 4.));
    }

    pub(super) fn wheel(&mut self, ui: &Ui, page_at: impl FnOnce(Vec2) -> Vec2) -> Option<Vec2> {
        let rect = ui.available_rect_before_wrap();
        if !ui.rect_contains_pointer(rect)
            || egui::Popup::is_any_open(ui.ctx())
            || ui.memory(|m| m.top_modal_layer().is_some())
        {
            return None;
        }
        let (pointer, steps) = ui.input(|i| {
            let mut steps = 0.;
            for event in &i.events {
                if let egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                } = event
                    && (modifiers.ctrl || modifiers.command)
                {
                    steps += match unit {
                        egui::MouseWheelUnit::Point => delta.y / 40.,
                        egui::MouseWheelUnit::Line => delta.y,
                        egui::MouseWheelUnit::Page => delta.y.signum(),
                    };
                }
            }
            (i.pointer.hover_pos(), steps)
        });
        if steps == 0. {
            return None;
        }
        let pointer = pointer? - rect.min;
        let page = page_at(pointer);
        self.step(self.width(page, rect.size()) / page.x, steps.clamp(-2., 2.));
        ui.ctx().request_repaint();
        Some(pointer)
    }
}

fn page_size(e: &Editor) -> Vec2 {
    if let Some(size) = e.opening_sizes().and_then(|p| p.get(e.reading_page)) {
        return (*size).into();
    }
    if let Some(page) = e.edition.as_ref().and_then(|d| d.pages.get(e.reading_page)) {
        return page.size.into();
    }
    if e.first_page.is_some() {
        return e.first_page_size;
    }
    BLANK_SIZE
}

pub(super) fn control(
    ui: &mut Ui,
    zoom: &mut Zoom,
    e: &Editor,
    viewport: Vec2,
    can_present: bool,
) -> bool {
    let page = page_size(e);
    let scale = zoom.width(page, viewport) / page.x;
    let percent = (scale * 100.).round() as i32;
    let label = format!("{percent}%");
    let mut present = false;
    let (plus, minus) = if !e.compilation.comparing && ui.memory(|m| m.top_modal_layer().is_none())
    {
        ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::Plus)
                    || i.consume_key(Modifiers::COMMAND, Key::Equals),
                i.consume_key(Modifiers::COMMAND, Key::Minus),
            )
        })
    } else {
        (false, false)
    };
    // The proof toolbar lays out its controls from right to left.
    if Icon::ZoomIn
        .button(ui, "", Text::ZoomInHint.get(), false)
        .clicked()
        || plus
    {
        zoom.step(scale, 1.);
    }
    let id = ui.make_persistent_id("zoom-menu");
    let (rect, button) = ui.allocate_exact_size(vec2(58., 20.), egui::Sense::click());
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    if button.hovered() || button.has_focus() || egui::Popup::is_id_open(ui.ctx(), id) {
        ui.painter()
            .rect_filled(rect, 5., Color32::from_rgb(230, 238, 233));
    }
    let ink = ui.visuals().widgets.inactive.fg_stroke.color;
    ui.painter().text(
        rect.center() - vec2(6., 0.),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.),
        ink,
    );
    let p = rect.right_center() - vec2(10., 0.);
    ui.painter().add(egui::Shape::line(
        vec![p - vec2(3., 1.5), p + vec2(0., 1.5), p + vec2(3., -1.5)],
        (1.35, ink),
    ));
    let button = button
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(i18n::zoom_hint(percent));
    if button.clicked() {
        egui::Popup::toggle_id(ui.ctx(), id);
        ui.data_mut(|d| d.insert_temp(id, percent.to_string()));
    }
    if Icon::ZoomOut
        .button(ui, "", Text::ZoomOutHint.get(), false)
        .clicked()
        || minus
    {
        zoom.step(scale, -1.);
    }
    // Popup creates a new layer with the app's dark defaults before drawing its children.
    let frame = egui::Frame::popup(ui.style())
        .fill(super::toolbar::SURFACE)
        .stroke(egui::Stroke::new(1_f32, Color32::from_rgb(205, 214, 209)))
        .corner_radius(8)
        .inner_margin(6);
    egui::Popup::from_response(&button)
        .frame(frame)
        .id(id)
        .open_memory(None)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .layout(egui::Layout::top_down_justified(egui::Align::LEFT))
        .align(egui::RectAlign::BOTTOM_START)
        .width(156.)
        .show(|ui| {
            *ui.visuals_mut() = egui::Visuals::light();
            ui.visuals_mut().override_text_color = Some(ink);
            ui.visuals_mut().selection.bg_fill = Color32::from_rgb(222, 239, 231);
            ui.visuals_mut().widgets.hovered.weak_bg_fill = Color32::from_rgb(236, 242, 238);
            ui.spacing_mut().item_spacing = vec2(4., 2.);
            ui.spacing_mut().button_padding = vec2(10., 4.);
            ui.spacing_mut().interact_size.y = 24.;
            ui.set_width(144.);
            let mut input = ui.data_mut(|d| d.get_temp::<String>(id).unwrap_or_default());
            let mut choice = None;
            ui.horizontal(|ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut input)
                        .desired_width(64.)
                        .char_limit(5),
                );
                ui.label("%");
                let value = input.trim().trim_end_matches('%').parse::<u16>().ok();
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if ui
                    .add_enabled(
                        value.is_some(),
                        egui::Button::new(RichText::new(Text::ApplyZoom.get()).color(GREEN))
                            .frame(false),
                    )
                    .clicked()
                    || enter
                {
                    choice = value.map(|n| Zoom::Scale(n.clamp(25, 400) as f32 / 100.));
                }
            });
            ui.data_mut(|d| d.insert_temp(id, input));
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height((ui.ctx().screen_rect().height() - 156.).clamp(100., 368.))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                        let mut row = |ui: &mut Ui, mode, label| {
                            if ui
                                .selectable_label(*zoom == mode, RichText::new(label).size(13.))
                                .clicked()
                            {
                                choice = Some(mode);
                            }
                        };
                        row(ui, Zoom::Width, Text::FitWidth.get().to_owned());
                        row(ui, Zoom::Page, Text::FitWholePage.get().to_owned());
                        ui.separator();
                        present = ui
                            .add_enabled(
                                can_present,
                                egui::Button::selectable(
                                    false,
                                    RichText::new(Text::Presentation.get()).size(13.),
                                )
                                .shortcut_text("F5"),
                            )
                            .on_disabled_hover_text(Text::WaitToPresent.get())
                            .clicked();
                        ui.separator();
                        for n in PRESETS {
                            row(ui, Zoom::Scale(n as f32 / 100.), format!("{n}%"));
                        }
                    });
                });
            if let Some(mode) = choice {
                *zoom = mode;
            }
            if present || choice.is_some() {
                egui::Popup::close_id(ui.ctx(), id);
            }
        });
    present
}
