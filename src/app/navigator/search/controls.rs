use crate::{
    app::{
        theme,
        toolbar::{self, Glyph},
    },
    i18n::Text,
};
use eframe::egui::{self, FontId, Id, Rect, Sense, Stroke, Ui, vec2};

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
    let icon = if closed {
        Glyph::ChevronRight
    } else {
        Glyph::ChevronDown
    };
    toolbar::paint(ui, icon, center, 15., ink);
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
        if response.has_focus() {
            p.rect_stroke(
                rect.shrink(1.),
                4.,
                (1., theme::colors(ui).green),
                egui::StrokeKind::Inside,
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
        let icon = match self {
            Expand | ProjectExpand => Glyph::ChevronRight,
            Collapse => Glyph::ChevronDown,
            Up => Glyph::ArrowUp,
            Down => Glyph::ArrowDown,
            Close => Glyph::X,
            Selection => Glyph::TextSelect,
            Case => Glyph::CaseSensitive,
            Word => Glyph::WholeWord,
            Regex => Glyph::Regex,
            Preserve => Glyph::CaseUpper,
            Replace => Glyph::Replace,
            All => Glyph::ReplaceAll,
        };
        toolbar::paint(ui, icon, rect.center(), 16., ink);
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
    let cell = if rect.width() >= 148. { 26. } else { 24. };
    let mut input = rect.shrink2(vec2(7., 5.));
    input.max.x -= buttons.len() as f32 * cell;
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
        theme::colors(ui).border
    };
    ui.painter().set(
        stroke,
        egui::epaint::RectShape::new(
            rect,
            7.,
            theme::colors(ui).panel,
            Stroke::new(1_f32, border),
            egui::StrokeKind::Inside,
        ),
    );
    let mut changed = response.changed();
    let mut x = rect.right() - 2. - cell / 2.;
    for (icon, active) in buttons.iter_mut().rev() {
        if icon.button(
            ui,
            Rect::from_center_size(egui::pos2(x, rect.center().y), vec2(cell, 26.)),
            true,
            **active,
        ) {
            **active = !**active;
            changed = true;
            response.request_focus();
        }
        x -= cell;
    }
    changed
}
