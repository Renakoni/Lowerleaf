use super::Tools;
use crate::app::{
    theme,
    toolbar::{self, Glyph, Icon},
};
use crate::i18n::{self, Text};
use crate::{editor::Editor, typeset::log::Level};
use eframe::egui::{self, Color32, RichText, Ui};

pub(super) fn diagnostics(e: &Editor) -> (usize, usize, Option<&str>) {
    let mut errors = 0;
    let mut warnings = 0;
    for item in &e.compile_log.entries {
        match item.level {
            Level::Error => errors += 1,
            Level::Warning => warnings += 1,
            Level::Info => {}
        }
    }
    // Startup failures and errors processing the PDF may have no TeX diagnostic.
    let failure = e.error.as_deref().filter(|_| errors == 0);
    (errors + usize::from(failure.is_some()), warnings, failure)
}

impl Tools {
    pub(super) fn log_entries(&mut self, ui: &mut Ui, e: &Editor) {
        let log = &e.compile_log;
        let (errors, warnings, failure) = diagnostics(e);
        let total = log.entries.len() + usize::from(failure.is_some());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().button_padding = egui::vec2(5., 4.);
            ui.spacing_mut().item_spacing.x = 3.;
            for (filter, name, n) in [
                (None, Text::AllLogs.get(), total),
                (Some(Level::Error), Text::ErrorLogs.get(), errors),
                (Some(Level::Warning), Text::WarningLogs.get(), warnings),
                (
                    Some(Level::Info),
                    Text::InfoLogsFilter.get(),
                    total - errors - warnings,
                ),
            ] {
                let label = RichText::new(format!("{name} {n}")).size(13.);
                ui.selectable_value(&mut self.filter, filter, label);
            }
        });
        ui.add_space(6.);
        if e.pending {
            ui.weak(if log.raw.is_empty() {
                Text::CompilingEllipsis.get()
            } else {
                Text::PreviousLog.get()
            });
        }
        egui::ScrollArea::vertical()
            .id_salt(("logs", &e.root, self.filter))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut shown = 0;
                if let Some(error) = failure
                    && self.filter.is_none_or(|f| f == Level::Error)
                {
                    let summary = if log.raw.is_empty() {
                        error.split("\n\n").next().unwrap_or(error)
                    } else {
                        error
                    };
                    diagnostic(ui, Level::Error, summary, shown, None, false);
                    shown += 1;
                }
                for item in &log.entries {
                    if self.filter.is_none_or(|f| f == item.level) {
                        if diagnostic(
                            ui,
                            item.level,
                            &item.message,
                            shown,
                            item.location.as_ref(),
                            !e.pending && !e.dirty() && !e.conflict && !e.composing,
                        ) {
                            self.jump = item.location.clone();
                        }
                        shown += 1;
                    }
                }
                if shown == 0 && !e.pending {
                    ui.horizontal(|ui| {
                        ui.label(
                            toolbar::glyph(Glyph::ListChecks, 16.).color(theme::colors(ui).muted),
                        );
                        ui.weak(if self.filter.is_none() {
                            Text::NoDiagnostics.get()
                        } else {
                            Text::NoLogs.get()
                        });
                    });
                }
                if self.filter.is_none() {
                    let raw = if log.raw.is_empty() {
                        e.error.as_deref().unwrap_or_default()
                    } else {
                        &log.raw
                    };
                    if !raw.is_empty() {
                        raw_log(ui, raw, log.duplicate_targets, &e.root);
                    }
                }
            });
    }
}

fn raw_log(ui: &mut Ui, raw: &str, duplicate_targets: usize, root: &std::path::Path) {
    entry(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let state = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            ui.make_persistent_id(("raw-log", root)),
            false,
        );
        let mut clicked = false;
        let mut header = state.show_header(ui, |ui| {
            clicked = ui
                .add(
                    egui::Label::new(theme::title(Text::RawLogs.get(), 14.))
                        .selectable(false)
                        .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if toolbar::icon_button(ui, Glyph::Copy, Text::CopyRaw.get()).clicked() {
                    ui.ctx().copy_text(raw.to_owned());
                }
            });
        });
        if clicked {
            header.toggle();
        }
        header.body_unindented(|ui| {
            ui.separator();
            log_text(ui, raw);
        });
        if duplicate_targets > 0 {
            ui.weak(i18n::duplicate_links(duplicate_targets));
        }
    });
}

fn diagnostic(
    ui: &mut Ui,
    level: Level,
    message: &str,
    index: usize,
    location: Option<&(std::path::PathBuf, usize)>,
    can_jump: bool,
) -> bool {
    let mut jump = false;
    let color = match level {
        Level::Error => crate::app::theme::colors(ui).danger,
        Level::Warning => theme::colors(ui).warning,
        Level::Info => theme::colors(ui).command,
    };
    let (title, detail) = message.split_once('\n').unwrap_or((message, ""));
    entry(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let mut clicked = false;
        let mut heading = |ui: &mut Ui| {
            let reserve = if location.is_some() {
                27. + ui.spacing().item_spacing.x
            } else {
                0.
            };
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - reserve).max(1.));
                ui.spacing_mut().item_spacing.y = 3.;
                let label =
                    egui::Label::new(RichText::new(title).size(14.).strong().color(color)).wrap();
                if detail.is_empty() {
                    ui.add(label.selectable(true));
                } else {
                    clicked = ui
                        .add(label.selectable(false).sense(egui::Sense::click()))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked();
                }
                if let Some((file, line)) = location {
                    let range = message
                        .split_once("lines ")
                        .and_then(|(_, v)| {
                            v.split(|c: char| !c.is_ascii_digit() && c != '-').next()
                        })
                        .filter(|s| s.starts_with(&line.to_string()))
                        .map(|s| s.replace("--", "–"))
                        .unwrap_or_else(|| line.to_string());
                    let label = RichText::new(format!("{} · {range}", file.display())).size(13.);
                    jump = ui
                        .add_enabled(
                            can_jump,
                            egui::Button::new(label.color(theme::colors(ui).muted))
                                .frame_when_inactive(false)
                                .truncate(),
                        )
                        .on_hover_text(Text::LogLocation.get())
                        .clicked();
                }
            });
            if location.is_some() {
                jump |= ui
                    .add_enabled_ui(can_jump, |ui| {
                        ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                        Icon::Locate
                            .button(ui, "", Text::LogLocation.get(), false)
                            .clicked()
                    })
                    .inner;
            }
        };
        if detail.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(ui.spacing().indent);
                heading(ui);
            });
        } else {
            let state = egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                ui.make_persistent_id((index, title, location)),
                index == 0 && level == Level::Error,
            );
            let mut header = state.show_header(ui, heading);
            if clicked {
                header.toggle();
            }
            header.body_unindented(|ui| {
                ui.separator();
                log_text(ui, detail);
            });
        }
    });
    jump
}

fn entry(ui: &Ui) -> egui::Frame {
    egui::Frame::new()
        .fill(ui.visuals().panel_fill)
        .inner_margin(egui::Margin::symmetric(0, 5))
}

fn log_text(ui: &mut Ui, text: &str) {
    // One scroll area for the entire pane, even with Raw logs expanded.
    egui::Frame::new()
        .fill(crate::app::theme::colors(ui).navigation)
        .corner_radius(4.)
        .inner_margin(8)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(RichText::new(text).monospace().size(13.))
                    .wrap()
                    .selectable(true),
            );
        });
}
