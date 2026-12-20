use crate::i18n::Text;
use eframe::egui::{self, Align2, FontId, Id, Rect, Sense, Stroke, Ui, vec2};

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Expand,
    ProjectExpand,
    Collapse,
    Up,
    Down,
    Close,
    Selection,
    Replace,
    All,
    Case,
    Word,
    Regex,
    Preserve,
}

pub(super) fn chevron(ui: &Ui, center: egui::Pos2, closed: bool, ink: egui::Color32) {
    let offsets = if closed {
        [(-2., -4.), (2., 0.), (-2., 4.)]
    } else {
        [(-4., -2.), (0., 2.), (4., -2.)]
    };
    ui.painter().add(egui::Shape::line(
        offsets
            .into_iter()
            .map(|(x, y)| center + vec2(x, y))
            .collect(),
        (1.25, ink),
    ));
}

impl Icon {
    pub(super) fn button(self, ui: &mut Ui, rect: Rect, enabled: bool, selected: bool) -> bool {
        use Icon::*;
        let hint = match self {
            Expand => Text::ExpandReplace.get(),
            ProjectExpand => Text::ExpandProjectReplace.get(),
            Collapse => Text::CollapseReplace.get(),
            Up => Text::PreviousMatch.get(),
            Down => Text::NextMatch.get(),
            Close => Text::CloseEsc.get(),
            Selection => Text::FindInSelection.get(),
            Replace => Text::ReplaceOne.get(),
            All => Text::ReplaceAllHint.get(),
            Case => Text::MatchCase.get(),
            Word => Text::WholeWords.get(),
            Regex => Text::UseRegex.get(),
            Preserve => Text::PreserveCase.get(),
        };
        let response = ui.allocate_rect(
            rect,
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, selected, hint)
        });
        let hover = enabled && (response.hovered() || response.has_focus());
        let p = ui.painter();
        if selected || hover {
            p.rect_filled(
                rect.shrink(1.),
                4.,
                if selected {
                    ui.visuals().selection.bg_fill
                } else {
                    ui.visuals().widgets.hovered.weak_bg_fill
                },
            );
        }
        let ink = if !enabled {
            ui.visuals().text_color().gamma_multiply(0.36)
        } else if selected {
            ui.visuals().hyperlink_color
        } else if hover {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().text_color()
        };
        let pt = |x, y| rect.center() + vec2(x, y);
        let line = |x, y, a, b| {
            p.line_segment([pt(x, y), pt(a, b)], Stroke::new(1.25_f32, ink));
        };
        let text = |x, y, t: &str, size| {
            p.text(
                pt(x, y),
                Align2::CENTER_CENTER,
                t,
                FontId::proportional(size),
                ink,
            );
        };
        match self {
            Expand | ProjectExpand | Collapse => {
                chevron(ui, rect.center(), !matches!(self, Collapse), ink)
            }
            Up | Down => {
                let d = if matches!(self, Up) { -1. } else { 1. };
                line(0., -6., 0., 6.);
                line(-5., d, 0., 6. * d);
                line(0., 6. * d, 5., d);
            }
            Close => {
                line(-4.5, -4.5, 4.5, 4.5);
                line(-4.5, 4.5, 4.5, -4.5);
            }
            Selection => {
                line(-6., -4., 4., -4.);
                line(-6., 0., 6., 0.);
                line(-6., 4., 1., 4.);
            }
            Case => text(0., 0., "Aa", 13.),
            Word => {
                text(0., -1., "ab", 12.);
                line(-6., 6., 6., 6.);
            }
            Regex => {
                p.circle_filled(pt(-4., 4.), 1.3, ink);
                text(2., 0., "*", 17.);
            }
            Preserve => text(0., 0., "AB", 12.),
            Replace | All => {
                let all = matches!(self, All);
                text(3., -4., if all { "ab" } else { "b" }, 9.);
                line(-6., -5., -6., 0.);
                line(-8., -2., -6., 0.);
                line(-6., 0., -4., -2.);
                p.rect_filled(
                    Rect::from_center_size(pt(1., 4.), vec2(if all { 14. } else { 9. }, 9.)),
                    2.,
                    ink,
                );
                p.text(
                    pt(1., 4.),
                    Align2::CENTER_CENTER,
                    if all { "ac" } else { "c" },
                    FontId::proportional(9.),
                    ui.visuals().panel_fill,
                );
            }
        }
        let clicked = enabled && response.clicked();
        response.on_hover_text(hint).on_hover_cursor(if enabled {
            egui::CursorIcon::PointingHand
        } else {
            egui::CursorIcon::Default
        });
        clicked
    }
}

pub(super) fn field(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    value: &mut String,
    hint: &str,
    buttons: &mut [(Icon, &mut bool)],
    focus: bool,
) -> bool {
    let stroke = ui.painter().add(egui::Shape::Noop);
    let mut input = rect.shrink2(vec2(6., 5.));
    input.max.x -= buttons.len() as f32 * 22.;
    if focus {
        ui.memory_mut(|m| m.request_focus(id));
        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(value.chars().count()),
            )));
        state.store(ui.ctx(), id);
    }
    let response = ui.put(
        input,
        egui::TextEdit::singleline(value)
            .return_key(None)
            .id(id)
            .hint_text(hint)
            .font(FontId::proportional(13.5))
            .frame(false)
            .margin(egui::Margin::ZERO)
            .desired_width(input.width()),
    );
    // The initial measurement pass of a floating area disables its children.
    // Restore keyboard ownership after TextEdit has registered the field.
    if focus {
        response.request_focus();
    }
    let border = if response.has_focus() {
        ui.visuals().hyperlink_color
    } else {
        ui.visuals().widgets.noninteractive.bg_stroke.color
    };
    ui.painter().set(
        stroke,
        egui::epaint::RectShape::new(
            rect,
            5.,
            ui.visuals().extreme_bg_color,
            Stroke::new(1_f32, border),
            egui::StrokeKind::Inside,
        ),
    );
    let mut changed = response.changed();
    let mut x = rect.right() - 13.;
    for (icon, active) in buttons.iter_mut().rev() {
        if icon.button(
            ui,
            Rect::from_center_size(egui::pos2(x, rect.center().y), vec2(22., 23.)),
            true,
            **active,
        ) {
            **active = !**active;
            changed = true;
            response.request_focus();
        }
        x -= 22.;
    }
    changed
}
