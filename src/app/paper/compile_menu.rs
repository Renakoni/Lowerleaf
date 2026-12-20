//! Compile controls for the source strip and status for a bound preview.
use crate::i18n::{self, Text};
use crate::{
    app::{menus::Command, theme::GREEN, toolbar::Icon},
    editor::Editor,
    project::targets::manuscript,
};
use eframe::egui::{self, Align, Color32, Response, RichText, Sense, Ui, vec2};
use std::path::Path;

fn popup(
    button: &Response,
    width: f32,
    draw: impl FnOnce(&mut Ui) -> Option<Command>,
) -> Option<Command> {
    let mut action = None;
    egui::Popup::menu(button)
        .align(egui::RectAlign::BOTTOM_END)
        .gap(4.)
        .frame(egui::Frame::popup(&button.ctx.style()).inner_margin(6))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(width)
        .layout(egui::Layout::top_down_justified(Align::LEFT))
        .show(|ui| {
            ui.visuals_mut().selection.bg_fill = Color32::from_rgb(42, 80, 74);
            ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            ui.spacing_mut().item_spacing = vec2(3., 2.);
            ui.spacing_mut().button_padding = vec2(9., 4.);
            ui.spacing_mut().interact_size.y = 25.;
            ui.set_width(width - 12.);
            action = draw(ui);
            if action.is_some() {
                ui.close();
            }
        });
    action
}

fn options(ui: &mut Ui, e: &Editor, file: &Path) -> Option<Command> {
    let target = e.source_target(file);
    let mut auto = e.target_automatic(&target);
    let valid = !target.as_os_str().is_empty() && !e.external_pending();
    if valid {
        ui.add(
            egui::Label::new(RichText::new(target.display().to_string()).size(12.).weak())
                .truncate(),
        );
        ui.separator();
    }
    if ui
        .add_enabled(
            valid,
            egui::Checkbox::new(&mut auto, Text::AutoCompile.get()),
        )
        .on_hover_text(Text::AutoCompileHint.get())
        .changed()
    {
        return Some(Command::AutoCompile);
    }
    if ui
        .add_enabled(
            valid && !(target == e.main && e.compiling()),
            egui::Button::new(Text::CleanCompile.get()),
        )
        .clicked()
    {
        return Some(Command::CleanCompile);
    }
    ui.button(Text::CompilerSettings.get())
        .clicked()
        .then_some(Command::Settings)
}

pub(super) fn status(ui: &mut Ui, e: &Editor) -> Option<Command> {
    let active = e.compiling();
    let external = e.external_pending();
    let (icon, ink, status) = if external {
        (Icon::Retry, Color32::GRAY, Text::WaitingExternal.get())
    } else if e.conflict {
        (
            Icon::Retry,
            Color32::from_rgb(166, 71, 36),
            Text::ResolveConflict.get(),
        )
    } else if active {
        (Icon::Working, GREEN, Text::Compiling.get())
    } else if e.error.is_some() {
        (
            Icon::Retry,
            Color32::from_rgb(166, 71, 36),
            Text::LastFailed.get(),
        )
    } else if e.pending || e.dirty() || e.pages() == 0 {
        (Icon::Play, GREEN, Text::Queued.get())
    } else {
        (Icon::Check, GREEN, Text::UpToDate.get())
    };
    let enabled = e.has_target() && !e.composing && !e.conflict && !active && !external;
    let hint = if enabled {
        i18n::compile_hint(e.main.display(), status)
    } else {
        format!("{} · {}", e.main.display(), status)
    };
    let (rect, run) = ui.allocate_exact_size(
        vec2(26., 20.),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if run.hovered() && enabled {
        ui.painter()
            .rect_filled(rect, 5., Color32::from_rgb(220, 237, 229));
    }
    let icon = if run.hovered() && enabled {
        Icon::Retry
    } else {
        icon
    };
    icon.paint(
        ui,
        rect.center(),
        if e.has_target() { ink } else { Color32::GRAY },
    );
    run.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &hint));
    (run.on_hover_text(hint).clicked() && enabled).then_some(Command::RefreshProof)
}

pub(in crate::app) const WIDTH: f32 = 54.;

pub(in crate::app) fn source(ui: &mut Ui, e: &Editor, file: &Path) -> Option<Command> {
    let area = ui.available_rect_before_wrap();
    let rect = egui::Rect::from_min_size(
        egui::pos2(area.right() - WIDTH, area.top() + 4.5),
        vec2(46., 23.),
    );
    let (left, right) = rect.split_left_right_at_x(rect.left() + 27.);
    let busy = e.compiling() && e.source_target(file) == e.main;
    let external = e.external_pending();
    let enabled =
        !busy && !external && !e.composing && !e.conflict && (manuscript(file) || e.has_target());
    let run = ui.interact(
        left,
        ui.id().with("compile-now"),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let arrow = ui.interact(right, ui.id().with("compile-options"), Sense::click());
    let hovered = run.hovered() || arrow.hovered() || run.has_focus() || arrow.has_focus();
    let fill = if hovered {
        Color32::from_rgb(47, 89, 83)
    } else {
        Color32::from_rgb(38, 67, 63)
    };
    let ink = Color32::from_rgb(148, 220, 200);
    ui.painter().rect_filled(rect, 5., fill);
    ui.painter().vline(
        left.right(),
        rect.shrink(5.).y_range(),
        (1., Color32::from_rgb(71, 107, 100)),
    );
    let icon = if busy { Icon::Working } else { Icon::Play };
    icon.paint(
        ui,
        left.center(),
        if enabled || busy { ink } else { Color32::GRAY },
    );
    Icon::Down.paint(ui, right.center(), ink);
    let hint = if external {
        Text::WaitingExternal.get()
    } else if busy {
        Text::Compiling.get()
    } else {
        Text::CompilePreview.get()
    };
    run.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, hint));
    arrow.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, Text::CompileOptions.get())
    });
    let run = if enabled {
        run.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        run
    };
    let play = run.on_hover_text(hint).clicked() && enabled;
    popup(
        &arrow
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(Text::CompileOptions.get()),
        194.,
        |ui| options(ui, e, file),
    )
    .or(play.then_some(Command::Compile))
}
