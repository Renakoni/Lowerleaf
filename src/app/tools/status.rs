use super::{Tools, logs::diagnostics};
use crate::{
    app::{
        App,
        insert::Target,
        theme,
        toolbar::{self, Glyph},
    },
    editor::Editor,
    i18n::{self, Text},
    project,
};
use eframe::egui::{self, Align, Layout, RichText, Ui, vec2};

impl Tools {
    // Reserve the bar before the side panels. Fill the right side after drawing
    // the editor, so the cursor and the status text move in the same frame.
    pub(in crate::app) fn status_bar(&mut self, ctx: &egui::Context, e: &Editor) -> Ui {
        egui::TopBottomPanel::bottom("status")
            .exact_height(28.)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::current(ctx).chrome)
                    .inner_margin(egui::Margin {
                        left: 10,
                        right: 16,
                        top: 2,
                        bottom: 0,
                    }),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().interact_size.y = 23.;
                ui.spacing_mut().button_padding = vec2(5., 2.);
                ui.spacing_mut().item_spacing.x = 2.;
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    self.build_status(ui, e);
                    // Match the text baseline of the diagnostics button.
                    let details = ui.available_rect_before_wrap().translate(vec2(0., -1.));
                    ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(details)
                            .layout(Layout::right_to_left(Align::Center)),
                    )
                })
                .inner
            })
            .inner
    }

    fn build_status(&mut self, ui: &mut Ui, e: &Editor) {
        let colors = theme::colors(ui);
        let (errors, warnings, _) = diagnostics(e);
        let error = if errors > 0 {
            colors.danger
        } else {
            colors.muted
        };
        let warning = if warnings > 0 {
            colors.warning
        } else {
            colors.muted
        };
        let mut content = egui::Atoms::new((
            toolbar::glyph(Glyph::CircleX, 15.).color(error),
            RichText::new(format!("{errors} ")).size(13.).color(error),
            toolbar::glyph(Glyph::TriangleAlert, 15.).color(warning),
            RichText::new(warnings.to_string()).size(13.).color(warning),
        ));
        if e.eps_progress.is_none() && e.error.is_some() {
            let status = if e.pages() > 0 {
                Text::LastGood
            } else {
                Text::LastFailed
            };
            content.push_right(RichText::new(status.get()).size(13.).color(colors.danger));
        }
        let response = ui.add(egui::Button::new(content).frame_when_inactive(false));
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                format!(
                    "{} {errors}, {} {warnings}, {}",
                    Text::ErrorLogs.get(),
                    Text::WarningLogs.get(),
                    Text::ShowLog.get()
                ),
            )
        });
        if response.on_hover_text(Text::ShowLog.get()).clicked() {
            self.show_logs();
        }
        if let Some((i, n)) = e.eps_progress {
            ui.label(RichText::new(i18n::eps_progress(i, n)).size(13.));
        }
    }
}

impl App {
    pub(in crate::app) fn document_status(&self, ui: &mut Ui) {
        let Some(e) = &self.editor else { return };
        ui.spacing_mut().item_spacing.x = 18.;
        let ink = theme::colors(ui).muted;
        let label = |ui: &mut Ui, text: &str| {
            ui.add(egui::Label::new(RichText::new(text).size(13.).color(ink)).extend())
        };
        if let Some(path) = &self.groups.resource {
            if let Some(ext) = path.extension() {
                label(ui, &ext.to_string_lossy().to_uppercase());
            }
        } else if Target::on_paper(e, self.view, self.blank_start) {
            if e.has_target() {
                label(ui, if e.is_typst() { "Typst" } else { "LaTeX" });
            }
            if let Some(words) = e.word_count() {
                label(ui, &i18n::status_words(words)).on_hover_text(Text::CountHint.get());
            }
        } else if let Some((line, column)) = self.source_position {
            let ext = e.file.extension().and_then(|x| x.to_str()).unwrap_or("");
            let kind = if project::is_typst(&e.file) {
                "Typst"
            } else if project::is_tex(&e.file) {
                "LaTeX"
            } else if ext.eq_ignore_ascii_case("bib") {
                "BibTeX"
            } else {
                ext
            };
            label(ui, kind);
            if ui.available_width() >= 270. {
                if let Some((first, _)) = e.draft.split_once('\n') {
                    label(ui, if first.ends_with('\r') { "CRLF" } else { "LF" });
                }
                label(
                    ui,
                    if e.draft.starts_with('\u{feff}') {
                        "UTF-8 BOM"
                    } else {
                        "UTF-8"
                    },
                );
            }
            label(ui, &i18n::line_column(line, column));
        }
        // A top panel would move the editor away from the system candidate
        // window. The hint lasts only until the preedit ends.
        #[cfg(target_os = "macos")]
        if crate::platform::macos::input_prompt(e.composing) {
            let prompt = RichText::new(Text::FinishIme.get())
                .size(13.)
                .color(theme::colors(ui).green);
            ui.add(egui::Label::new(prompt).truncate());
        }
    }
}
