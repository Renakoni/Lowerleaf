use super::Tools;
use crate::{editor::Editor, typeset::log::Level};
use eframe::egui::{self, Color32, RichText, Ui};

impl Tools {
    pub(super) fn log_entries(&mut self, ui: &mut Ui, e: &Editor) {
        let log = &e.compile_log;
        let count = |level| {
            log.entries
                .iter()
                .filter(|item| item.level == level)
                .count()
        };
        let errors = count(Level::Error);
        // Startup failures and errors processing the PDF may have no TeX diagnostic.
        let failure = e.error.as_deref().filter(|_| errors == 0);
        let extra = usize::from(failure.is_some());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().button_padding = egui::vec2(5., 4.);
            ui.spacing_mut().item_spacing.x = 3.;
            for (filter, name, n) in [
                (None, "全部", log.entries.len() + extra),
                (Some(Level::Error), "错误", errors + extra),
                (Some(Level::Warning), "警告", count(Level::Warning)),
                (Some(Level::Info), "信息", count(Level::Info)),
            ] {
                let label = RichText::new(format!("{name} {n}")).size(13.);
                ui.selectable_value(&mut self.filter, filter, label);
            }
        });
        ui.add_space(6.);
        if e.pending {
            ui.weak(if log.raw.is_empty() {
                "正在排版…"
            } else {
                "正在排版，下方为上次排版日志。"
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
                    diagnostic(ui, Level::Error, summary, shown);
                    shown += 1;
                }
                for item in &log.entries {
                    if self.filter.is_none_or(|f| f == item.level) {
                        diagnostic(ui, item.level, &item.message, shown);
                        shown += 1;
                    }
                }
                if shown == 0 && !e.pending {
                    ui.weak("没有匹配的日志");
                }
                if self.filter.is_none() {
                    let raw = if log.raw.is_empty() {
                        e.error.as_deref().unwrap_or_default()
                    } else {
                        &log.raw
                    };
                    if !raw.is_empty() {
                        ui.add_space(5.);
                        egui::CollapsingHeader::new("原始日志")
                            .id_salt(("raw-log", &e.root))
                            .show_unindented(ui, |ui| raw_log(ui, raw));
                    }
                }
            });
    }
}

fn diagnostic(ui: &mut Ui, level: Level, message: &str, index: usize) {
    let color = match level {
        Level::Error => Color32::from_rgb(251, 153, 140),
        Level::Warning => Color32::from_rgb(234, 194, 121),
        Level::Info => ui.visuals().hyperlink_color,
    };
    let title = message.lines().next().unwrap_or_default();
    let fill = ui.visuals().extreme_bg_color;
    egui::Frame::new()
        .fill(fill)
        .corner_radius(7.)
        .inner_margin(7)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let state = egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                ui.make_persistent_id((index, title)),
                index == 0 && level == Level::Error,
            );
            let mut clicked = false;
            let mut header = state.show_header(ui, |ui| {
                clicked = ui
                    .add(
                        egui::Label::new(RichText::new(title).size(13.).color(color))
                            .truncate()
                            .selectable(false)
                            .sense(egui::Sense::click()),
                    )
                    .clicked();
            });
            if clicked {
                header.toggle();
            }
            header.body_unindented(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(message).monospace().size(12.))
                        .wrap()
                        .selectable(true),
                );
            });
        });
}

fn raw_log(ui: &mut Ui, raw: &str) {
    if ui.small_button("复制原始日志").clicked() {
        ui.ctx().copy_text(raw.to_owned());
    }
    let lines: Vec<_> = raw.lines().collect();
    ui.spacing_mut().item_spacing.y = 2.;
    let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::ScrollArea::both()
        .max_height(360.)
        .auto_shrink([false, true])
        .show_rows(ui, row_height, lines.len(), |ui, range| {
            for line in &lines[range] {
                ui.add(
                    egui::Label::new(RichText::new(*line).monospace())
                        .extend()
                        .selectable(true),
                );
            }
        });
}
