mod canvas;
mod editing;
mod inline;
mod review;
pub(super) mod toolbar;

use crate::{
    app::{
        editing::{View, inline_id},
        review::Review,
    },
    editor::Editor,
    tex::Format,
};
use anyhow::Result;
use eframe::egui::{self, FontId};
use inline::inline_input;
use review::unplaced_changes;

pub(super) fn page_view(
    ui: &mut egui::Ui,
    e: &mut Editor,
    zoom: f32,
    view: &mut View,
    format: Option<Format>,
    notes: &mut Review,
) -> Result<()> {
    if e.reviewing && unplaced_changes(ui, e, view)? {
        return Ok(());
    }
    let Some(doc) = e.edition.clone() else {
        if let Some(cover) = &e.first_page
            && e.error.is_none()
        {
            let width = (ui.available_width() - 36.).clamp(160., 850.) * zoom;
            let size = cover.size_vec2() * (width / cover.size_vec2().x);
            egui::ScrollArea::both().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.small("首轮预览 · 正在完成引用与排版");
                    ui.image((cover.id(), size));
                });
            });
            return Ok(());
        }
        ui.add_space(35.);
        ui.vertical_centered(|ui| {
            if let Some(error) = &e.error {
                ui.strong(error.lines().next().unwrap_or("无法完成排版预览"));
                ui.label("详细信息见下方日志");
            } else {
                ui.spinner();
                ui.label("正在编译第一页…");
            }
        });
        return Ok(());
    };
    let id = inline_id(e);
    if !e.reviewing
        && let Some(edit) = &mut e.inline
        && edit.docked
    {
        let (changed, enter, escape) = ui
            .horizontal(|ui| {
                ui.label("页面文字");
                let width = (ui.available_width() - 65.).max(60.);
                let (changed, enter, escape) =
                    inline_input(ui, id, edit, FontId::proportional(15.), width);
                let done = ui
                    .add_enabled(!edit.composing, egui::Button::new("完成"))
                    .clicked();
                (changed, enter || done, escape)
            })
            .inner;
        if changed {
            e.inline_changed();
        }
        if escape {
            e.cancel_inline()?;
        } else if enter {
            e.apply()?;
        }
    }
    canvas::show(ui, e, &doc, zoom, view, format, notes)
}
