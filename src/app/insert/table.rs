use super::Target;
use crate::i18n::Text;
use crate::{app::editing::disk_offset, editor::Editor, typeset::mapping};
use anyhow::Result;
use eframe::egui;
use std::path::PathBuf;

pub struct PaperTable {
    file: PathBuf,
    epoch: u64,
    start: usize,
    expected: String,
    table_bytes: usize,
    cells: Vec<String>,
    cols: usize,
    focus: bool,
    crlf: bool,
}

impl PaperTable {
    fn tex(&self) -> (String, usize) {
        let cols = self.cols;
        let columns = format!("|{}", "l|".repeat(cols));
        let mut table =
            format!("\n\n\\begin{{center}}\n\\begin{{tabular}}{{{columns}}}\n\\hline\n");
        let first_cell = table.len();
        for row in self.cells.chunks(cols) {
            for (i, cell) in row.iter().enumerate() {
                if i > 0 {
                    table.push_str(" & ");
                }
                table.push_str(&mapping::escape_text(cell));
            }
            table.push_str(" \\\\\n\\hline\n");
        }
        table.push_str("\\end{tabular}\n\\end{center}\n\n");
        let table = if self.crlf {
            table.replace('\n', "\r\n")
        } else {
            table
        };
        let caret = disk_offset(&table, first_cell);
        (table, caret)
    }
    pub fn show(&mut self, ui: &mut egui::Ui, e: &mut Editor) -> Result<(bool, bool)> {
        if self.file != e.file
            || e.edit_epoch != self.epoch
            || e.conflict
            || !e.paper_cursor
            || self.expected != e.draft
        {
            return Ok((false, false));
        }
        let opening = std::mem::take(&mut self.focus);
        let mut changed = false;
        let mut done = false;
        let panel = ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.label(crate::app::theme::title(Text::Table.get(), 14.));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    done = crate::app::theme::primary(ui, Text::Done.get(), 76.).clicked();
                });
            });
            egui::ScrollArea::both()
                .id_salt("current-table")
                .max_height(180.)
                .show(ui, |ui| {
                    egui::Grid::new(("paper-table", &e.root, &self.file, self.epoch, self.start))
                        .num_columns(self.cols)
                        .min_col_width(90.)
                        .spacing([4., 4.])
                        .show(ui, |ui| {
                            for (i, cell) in self.cells.iter_mut().enumerate() {
                                let field = ui.add(
                                    egui::TextEdit::singleline(cell)
                                        .desired_width(90.)
                                        .margin(egui::Margin::symmetric(7, 6)),
                                );
                                if i == 0 && opening {
                                    field.request_focus();
                                }
                                changed |= field.changed();
                                if (i + 1) % self.cols == 0 {
                                    ui.end_row();
                                }
                            }
                        });
                });
        });
        let finished_ime = ui.input(|i| {
            i.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Ime(egui::ImeEvent::Commit(_) | egui::ImeEvent::Disabled)
                )
            })
        });
        let mut written = false;
        if !e.composing && (changed || finished_ime) {
            let range = self.start..self.start + self.table_bytes;
            let target = Target {
                file: self.file.clone(),
                root: e.root.clone(),
                source: self.expected.clone(),
                range: range.clone(),
                paper: true,
            };
            target.valid(e)?;
            let after = self.tex().0;
            let before = &self.expected[range];
            if before != after {
                let (old, new) = mapping::changed_bytes(before, &after);
                target.splice(
                    ui.ctx(),
                    e,
                    self.start + old.start..self.start + old.end,
                    &after[new],
                    None,
                );
                self.table_bytes = after.len();
                self.expected.clone_from(&e.draft);
                written = true;
            }
        }
        Ok((
            e.composing || (!done && (opening || !panel.response.clicked_elsewhere())),
            written,
        ))
    }
}

impl Target {
    pub fn insert_table(
        &self,
        ctx: &egui::Context,
        e: &mut Editor,
        rows: usize,
        cols: usize,
    ) -> Result<Option<PaperTable>> {
        self.valid(e)?;
        if e.typst_source() {
            self.typst_table(ctx, e, rows, cols)?;
            return Ok(None);
        }
        let at = self.block_insertion(e)?;
        let mut table = PaperTable {
            file: e.file.clone(),
            epoch: e.edit_epoch,
            start: at,
            expected: String::new(),
            table_bytes: 0,
            cells: vec![String::new(); rows * cols],
            cols,
            focus: true,
            crlf: self.source.contains("\r\n"),
        };
        let (text, first_cell) = table.tex();
        self.splice(ctx, e, at..at, &text, None);
        if self.paper {
            table.expected = e.draft.clone();
            table.table_bytes = text.len();
            Ok(Some(table))
        } else {
            self.source_selection(ctx, e, at + first_cell..at + first_cell);
            Ok(None)
        }
    }
}
