use super::{
    navigator::Navigator,
    settings::engine_name,
    theme,
    toolbar::{self, Glyph},
};
use crate::i18n::Text;
use crate::{editor::Editor, project, typeset::log::Level};
use eframe::egui::{self, Align, Layout, RichText, Ui, vec2};

mod logs;
mod status;

#[derive(Default)]
pub(super) struct Tools {
    pub open: bool,
    pub jump: Option<(std::path::PathBuf, usize)>,
    logs: bool,
    filter: Option<Level>,
}

impl Tools {
    pub fn show_logs(&mut self) {
        self.open = true;
        self.logs = true;
        self.filter = None;
    }

    pub fn pane(&mut self, ui: &mut Ui, e: &Editor, nav: &mut Navigator) {
        let width = ui.available_width();
        ui.set_width(width);
        let header = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.spacing_mut().button_padding.x = 3.;
            let tabs = (width - 36.).clamp(0., 176.);
            for (logs, label, w) in [
                (false, Text::ProjectInfo.get(), tabs * 0.6),
                (true, Text::Logs.get(), tabs * 0.4),
            ] {
                let active = self.logs == logs;
                let text = if active {
                    theme::title(label, 14.)
                } else {
                    RichText::new(label).color(theme::colors(ui).muted)
                };
                let tab = ui.add_sized(
                    [w, super::groups::TAB_HEIGHT],
                    egui::Button::new(text).frame(false),
                );
                if tab.clicked() {
                    self.logs = logs;
                }
                if active {
                    ui.painter().hline(
                        tab.rect.x_range().shrink(8.),
                        tab.rect.bottom() - 1.,
                        (2., theme::colors(ui).green),
                    );
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(6.);
                if toolbar::icon_button(ui, Glyph::X, Text::CloseTools.get()).clicked() {
                    self.open = false;
                }
            });
        });
        let rect = header.response.rect;
        ui.painter().hline(
            rect.x_range(),
            rect.bottom(),
            ui.visuals().widgets.noninteractive.bg_stroke,
        );
        let inset = if width < 300. { 9 } else { 16 };
        egui::Frame::new().inner_margin(inset).show(ui, |ui| {
            if self.logs {
                self.log_entries(ui, e);
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("project-info")
                    .auto_shrink([false, false])
                    .show(ui, |ui| summary(ui, e, nav));
            }
        });
    }
}

fn summary(ui: &mut Ui, e: &Editor, nav: &mut Navigator) {
    let words = e.word_count();
    let [headings, figures, tables, equations] = nav.structure(e);
    let source = e.inputs.as_ref();
    let values = [
        (Text::Words, words),
        (Text::Pages, (e.pages() > 0).then(|| e.pages())),
        (Text::Headings, source.map(|_| headings)),
        (Text::Figures, source.map(|_| figures)),
        (Text::Table, source.map(|_| tables)),
        (Text::Equations, source.map(|_| equations)),
        (
            Text::SourceFiles,
            source.map(|s| {
                s.texts
                    .keys()
                    .filter(|p| project::is_tex(p) || project::is_typst(p))
                    .count()
            }),
        ),
        (Text::ProjectFiles, source.map(|s| s.paths().count())),
    ];
    ui.label(theme::title(Text::Statistics.get(), 17.));
    ui.add_space(6.);
    let width = ui.available_width();
    let gap = 8.;
    let columns = if width >= 472. {
        4
    } else if width >= 232. {
        2
    } else {
        1
    };
    let cell_width = (width + gap) / columns as f32 - gap;
    let inline = columns < 4 && cell_width >= 164.;
    let narrow = cell_width < 132.;
    let colors = theme::colors(ui);
    let fill = if ui.visuals().dark_mode {
        colors.tabs
    } else {
        colors.navigation
    };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for row in values.chunks(columns) {
            ui.columns(columns, |cells| {
                for (cell, (title, value)) in cells.iter_mut().zip(row) {
                    let text = value.map_or_else(|| "—".to_owned(), |n| n.to_string());
                    let block = egui::Frame::new()
                        .fill(fill)
                        .corner_radius(8)
                        .inner_margin(egui::Margin::symmetric(if narrow { 8 } else { 12 }, 9))
                        .show(cell, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 4.;
                            let label = RichText::new(title.get())
                                .size(if narrow { 12. } else { 13. })
                                .color(colors.muted);
                            let value = theme::title(&text, if inline { 17. } else { 20. });
                            if inline {
                                ui.horizontal(|ui| {
                                    ui.label(label);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(value);
                                    });
                                });
                            } else {
                                ui.add(egui::Label::new(label).truncate());
                                ui.label(value);
                            }
                        });
                    if *title == Text::Words {
                        block.response.on_hover_text(Text::CountHint.get());
                    }
                }
            });
        }
    });
    if e.pending || e.error.is_some() || e.dirty() || e.conflict {
        ui.weak(if words.is_some() {
            Text::LastCounts.get()
        } else {
            Text::WaitingCounts.get()
        });
    }
    ui.add_space(14.);
    ui.label(theme::title(Text::Project.get(), 17.));
    ui.add_space(4.);
    let engine = if source.is_none() {
        "—"
    } else if e.file == e.main {
        engine_name(e, &e.draft)
    } else {
        source
            .and_then(|s| s.texts.get(&e.main))
            .map_or("—", |s| engine_name(e, s))
    };
    for (name, value) in [
        (Text::MainFile.get(), e.main.to_string_lossy().into_owned()),
        (Text::Typesetter.get(), engine.to_owned()),
        (
            Text::ProjectLocation.get(),
            if e.untitled.is_some() {
                Text::Unsaved.get().to_owned()
            } else {
                project::display_path(&e.root)
            },
        ),
    ] {
        property(ui, name, &value);
    }
}

pub(super) fn property(ui: &mut Ui, label: &str, value: &str) {
    let show = |ui: &mut Ui| {
        ui.add(egui::Label::new(value).truncate());
    };
    let label = RichText::new(label).color(theme::colors(ui).muted);
    if ui.available_width() >= 330. {
        ui.horizontal(|ui| {
            ui.allocate_ui(vec2(124., 30.), |ui| {
                ui.set_min_width(124.);
                ui.label(label);
            });
            show(ui);
        });
    } else {
        ui.label(label);
        show(ui);
        ui.add_space(5.);
    }
}
