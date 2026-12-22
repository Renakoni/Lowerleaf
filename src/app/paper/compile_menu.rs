//! Compile controls for the source strip and status for a bound preview.
use crate::i18n::{self, Text};
use crate::{
    app::{groups::TAB_HEIGHT, menus::Command, theme, toolbar::Icon},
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
            egui::Label::new(
                RichText::new(target.to_string_lossy().as_ref())
                    .size(13.)
                    .color(theme::colors(ui).muted),
            )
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
        .then_some(Command::Settings(crate::app::settings::Section::Compiler))
}

pub(super) fn status(ui: &mut Ui, e: &Editor) -> Option<Command> {
    let colors = theme::colors(ui);
    let active = e.compiling();
    let external = e.external_pending();
    let (icon, ink, status) = if external {
        (Icon::Retry, colors.muted, Text::WaitingExternal.get())
    } else if e.conflict {
        (Icon::Retry, colors.danger, Text::ResolveConflict.get())
    } else if active {
        (Icon::Working, colors.green, Text::Compiling.get())
    } else if e.error.is_some() {
        (Icon::Retry, colors.danger, Text::LastFailed.get())
    } else if e.pending || e.dirty() || e.pages() == 0 {
        (Icon::Play, colors.green, Text::Queued.get())
    } else {
        (Icon::Check, colors.green, Text::UpToDate.get())
    };
    let enabled = e.has_target() && !e.composing && !e.conflict && !active && !external;
    let name = e.main.to_string_lossy();
    let hint = if enabled {
        i18n::compile_hint(name, status)
    } else {
        format!("{name} · {status}")
    };
    let (rect, run) = ui.allocate_exact_size(
        vec2(27., 27.),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if (run.hovered() || run.has_focus()) && enabled {
        ui.painter().rect_filled(rect, 5., colors.tint);
    }
    let icon = if run.hovered() && enabled {
        Icon::Retry
    } else {
        icon
    };
    icon.paint(
        ui,
        rect.center(),
        if e.has_target() { ink } else { colors.muted },
    );
    run.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &hint));
    (run.on_hover_text(hint).clicked() && enabled).then_some(Command::RefreshProof)
}

pub(in crate::app) const WIDTH: f32 = 64.;

pub(in crate::app) fn source(ui: &mut Ui, e: &Editor, file: &Path) -> Option<Command> {
    let area = ui.available_rect_before_wrap();
    let rect = egui::Rect::from_min_size(
        egui::pos2(area.right() - WIDTH, area.top() + (TAB_HEIGHT - 25.) / 2.),
        vec2(56., 25.),
    );
    let (left, right) = rect.split_left_right_at_x(rect.left() + 32.);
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
    let colors = theme::colors(ui);
    let (fill, ink) = if ui.visuals().dark_mode {
        (colors.tint, colors.green)
    } else {
        (colors.green, colors.panel)
    };
    ui.painter().rect_filled(rect, 7., fill);
    for half in [&run, &arrow] {
        if half.hovered() || half.has_focus() {
            ui.painter().with_clip_rect(half.rect).rect_filled(
                rect,
                7.,
                fill.lerp_to_gamma(colors.ink, 0.12),
            );
            if half.has_focus() {
                ui.painter().rect_stroke(
                    half.rect.shrink(2.),
                    5.,
                    (1., ink),
                    egui::StrokeKind::Inside,
                );
            }
        }
    }
    ui.painter().vline(
        left.right(),
        rect.shrink(6.).y_range(),
        (1., ink.gamma_multiply(0.34)),
    );
    let icon = if busy { Icon::Working } else { Icon::Play };
    icon.paint(
        ui,
        left.center(),
        if enabled || busy {
            ink
        } else {
            ink.gamma_multiply(0.55)
        },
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
