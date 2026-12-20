use super::{navigator::Navigator, settings::engine_name};
use crate::i18n::Text;
use crate::{editor::Editor, project, typeset::log::Level};
use eframe::egui::{self, Align2, FontId, Rect, RichText, Ui, vec2};

mod logs;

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
            let tabs = (width - 30.).clamp(0., 138.);
            for (logs, label, w) in [
                (false, Text::ProjectInfo.get(), tabs * 0.6),
                (true, Text::Logs.get(), tabs * 0.4),
            ] {
                let active = self.logs == logs;
                let text = if active {
                    RichText::new(label).strong()
                } else {
                    RichText::new(label).weak()
                };
                let tab = ui.add_sized([w, 38.], egui::Button::new(text).frame(false));
                if tab.clicked() {
                    self.logs = logs;
                }
                if active {
                    ui.painter().hline(
                        tab.rect.x_range().shrink(8.),
                        tab.rect.bottom() - 1.,
                        (2., ui.visuals().hyperlink_color),
                    );
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_sized(
                        [30., 30.],
                        egui::Button::new(RichText::new("×").size(18.)).frame(false),
                    )
                    .on_hover_text(Text::CloseTools.get())
                    .clicked()
                {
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
    let counts = e.edition.as_ref().map(|doc| doc.word_counts());
    let [headings, figures, tables, equations] = nav.structure(e);
    let source = e.inputs.as_ref();
    let values = [
        (Text::HanCount.get(), counts.map(|n| n.1)),
        (Text::OtherWords.get(), counts.map(|n| n.0)),
        (Text::Pages.get(), (e.pages() > 0).then(|| e.pages())),
        (Text::Headings.get(), source.map(|_| headings)),
        (Text::Figures.get(), source.map(|_| figures)),
        (Text::Table.get(), source.map(|_| tables)),
        (Text::Equations.get(), source.map(|_| equations)),
        (
            Text::SourceFiles.get(),
            source.map(|s| {
                s.texts
                    .keys()
                    .filter(|p| project::is_tex(p) || project::is_typst(p))
                    .count()
            }),
        ),
        (Text::ProjectFiles.get(), source.map(|s| s.paths().count())),
    ];
    ui.label(RichText::new(Text::Statistics.get()).size(17.).strong());
    ui.add_space(6.);
    let width = ui.available_width();
    let columns = if width >= 388. {
        3
    } else if width >= 192. {
        2
    } else {
        1
    };
    let gap = 8.;
    let card = (width + gap) / columns as f32 - gap;
    let pad = if card < 120. { 12. } else { 17. };
    for row in values.chunks(columns) {
        let (_, area) = ui.allocate_space(vec2(width, 82.));
        for (col, (title, value)) in row.iter().enumerate() {
            let origin = area.min + vec2(col as f32 * (card + gap), 0.);
            let rect = Rect::from_min_size(origin, vec2(card, area.height()));
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 8., ui.visuals().extreme_bg_color);
            painter.text(
                origin + vec2(pad, 15.),
                Align2::LEFT_TOP,
                title,
                FontId::proportional(12.),
                ui.visuals().text_color(),
            );
            let text = value.map_or_else(|| "—".to_owned(), |n| n.to_string());
            painter.text(
                origin + vec2(pad, 39.),
                Align2::LEFT_TOP,
                text,
                FontId::proportional(20.),
                ui.visuals().strong_text_color(),
            );
        }
        ui.add_space(gap - ui.spacing().item_spacing.y);
    }
    if e.pending || e.error.is_some() || e.dirty() {
        ui.weak(if e.is_typst() {
            Text::LastPageCount.get()
        } else if counts.is_some() {
            Text::LastCounts.get()
        } else {
            Text::WaitingCounts.get()
        });
    }
    ui.add_space(14.);
    ui.label(RichText::new(Text::Project.get()).size(17.).strong());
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
        (Text::MainFile.get(), e.main.display().to_string()),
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
        ui.label(RichText::new(name).weak().size(12.));
        ui.add(egui::Label::new(&value).truncate())
            .on_hover_text(value);
        ui.add_space(5.);
    }
}
