//! One approval for an explicit set of local EPS files. Source names are
//! checkbox hints only. A filename always comes from the project snapshot.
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
        let modal = egui::Modal::new("eps-figures".into()).show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 52.).clamp(200., 420.));
            ui.heading("批量转换 EPS 插图");
            ui.label("已按源码中的文件名预选。请只勾选可信的插图。");
            ui.weak("使用本机 epstopdf，转换结果仅保存在排版副本中。");
            ui.horizontal(|ui| {
                for (label, value) in [("全选", true), ("清空", false)] {
                    if ui.button(label).clicked() {
                        for (_, on) in &mut self.files {
                            *on = value;
                        }
                    }
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height((ctx.screen_rect().height() - 218.).clamp(64., 280.))
                .show(ui, |ui| {
                    for (path, on) in &mut self.files {
                        ui.checkbox(on, path.to_string_lossy().as_ref());
                    }
                });
            ui.separator();
            let count = self.files.iter().filter(|(_, on)| *on).count();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        count > 0,
                        egui::Button::new(format!("转换选中的 {count} 张")),
                    )
                    .clicked()
                {
                    e.prepare_figures(self.selected());
                    close = true;
                }
                close |= ui.button("取消").clicked();
            });
        });
        close || modal.should_close()
    }
}
