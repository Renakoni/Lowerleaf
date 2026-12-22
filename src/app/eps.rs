//! One approval for an explicit set of local EPS files. Source names are
//! checkbox hints only. A filename always comes from the project snapshot.
use crate::i18n::{self, Text};
use crate::{editor::Editor, project::Inputs};
use eframe::egui;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) struct Batch {
    snapshot: Arc<Inputs>,
    files: Vec<(PathBuf, bool)>,
}

pub(super) fn multiple(inputs: &Inputs) -> bool {
    inputs
        .paths()
        .filter(|p| p.extension().is_some_and(|s| s.eq_ignore_ascii_case("eps")))
        .nth(1)
        .is_some()
}

impl Batch {
    pub(super) fn new(inputs: &Arc<Inputs>, first: &Path) -> Self {
        let refs: HashSet<_> = inputs.graphic_names().collect();
        let files = inputs
            .paths()
            .filter(|p| p.extension().is_some_and(|s| s.eq_ignore_ascii_case("eps")))
            .filter(|p| {
                let mut dest = p.with_extension("").into_os_string();
                dest.push("-eps-converted-to.pdf");
                !inputs.has_asset(Path::new(&dest))
            })
            .map(|p| (p.clone(), p == first || refs.contains(p.as_path())))
            .collect();
        Self {
            snapshot: inputs.clone(),
            files,
        }
    }

    pub(super) fn selected(&self) -> Vec<PathBuf> {
        self.files
            .iter()
            .filter(|(_, on)| *on)
            .map(|(p, _)| p.clone())
            .collect()
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, e: &mut Editor) -> bool {
        if e.pending
            || e.conflict
            || e.dirty()
            || e.reviewing
            || !e
                .inputs
                .as_ref()
                .is_some_and(|s| Arc::ptr_eq(s, &self.snapshot))
        {
            return true;
        }
        let mut close = false;
        let modal = crate::app::dialogs::dialog(ctx, "eps-figures").show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 52.).clamp(200., 420.));
            ui.heading(Text::BatchEps.get());
            ui.add_space(7.);
            ui.label(Text::EpsSelection.get());
            ui.weak(Text::EpsOutput.get());
            ui.horizontal(|ui| {
                for (label, value) in [(Text::SelectAll.get(), true), (Text::Clear.get(), false)] {
                    if ui
                        .add(egui::Button::new(label).frame_when_inactive(false))
                        .clicked()
                    {
                        for (_, on) in &mut self.files {
                            *on = value;
                        }
                    }
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height((ctx.screen_rect().height() - 274.).clamp(64., 280.))
                .show(ui, |ui| {
                    for (path, on) in &mut self.files {
                        ui.checkbox(on, path.to_string_lossy().as_ref());
                    }
                });
            ui.separator();
            let count = self.files.iter().filter(|(_, on)| *on).count();
            ui.add_space(8.);
            super::theme::actions(ui, |ui| {
                if ui
                    .add_enabled_ui(count > 0, |ui| {
                        super::theme::primary(ui, &i18n::convert_selected(count), 175.).clicked()
                    })
                    .inner
                {
                    e.prepare_figures(self.selected());
                    close = true;
                }
                close |= ui
                    .add_sized([86., 34.], egui::Button::new(Text::Cancel.get()))
                    .clicked();
            });
        });
        close || modal.should_close()
    }
}
