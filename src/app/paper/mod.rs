mod canvas;
mod editing;
mod inline;
mod review;
pub(super) mod toolbar;
mod zoom;

use crate::{
    app::{
        editing::{View, block_id, inline_id},
        preferences::Zoom,
        review::Review,
        writing,
    },
    editor::Editor,
    tex::Format,
};
use anyhow::Result;
use eframe::egui::{self, FontId};
use inline::inline_input;
use review::unplaced_changes;

// templates/blank.tex uses A4 paper and 27 mm margins. Coordinates are PDF points.
const BLANK_WIDTH: f32 = 210. * 72. / 25.4;
const BLANK_SIZE: egui::Vec2 = egui::vec2(BLANK_WIDTH, 297. * 72. / 25.4);
pub(super) const BLANK_MARGIN: f32 = 27. * 72. / 25.4;
pub(super) const BLANK_FONT: f32 = 11.;

pub(super) fn blank_page(
    ui: &mut egui::Ui,
    e: &mut Editor,
    range: std::ops::Range<usize>,
    zoom: &mut Zoom,
    focus: bool,
    format: Option<Format>,
) {
    canvas::first_page(ui, e, zoom, BLANK_SIZE, |ui, e, rect| {
        let scale = rect.width() / BLANK_WIDTH;
        let pos = rect.min + egui::Vec2::splat(BLANK_MARGIN * scale);
        let field = writing::BlockField {
            id: block_id(e, range.start),
            focus,
            format,
            font_size: BLANK_FONT * scale,
            caret: None,
        };
        let width = rect.width() - 2. * BLANK_MARGIN * scale;
        editing::block_input(ui, e, pos, width, range, field);
    });
}

pub(super) fn page_view(
    ui: &mut egui::Ui,
    e: &mut Editor,
    zoom: &mut Zoom,
    view: &mut View,
    format: Option<Format>,
    notes: &mut Review,
) -> Result<()> {
    if e.reviewing && unplaced_changes(ui, e, view)? {
        return Ok(());
    }
    let Some(doc) = e.edition.clone() else {
        if let Some(error) = &e.error {
            ui.add_space(35.);
            ui.vertical_centered(|ui| {
                ui.strong(error.lines().next().unwrap_or("无法完成排版预览"));
                ui.label("详细信息见下方日志");
            });
        } else if let Some(cover) = &e.first_page {
            let texture = cover.id();
            canvas::first_page(ui, e, zoom, e.first_page_size, |ui, _, rect| {
                ui.painter().image(
                    texture,
                    rect,
                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                    egui::Color32::WHITE,
                );
            });
        }
        return Ok(());
    };
    e.present_preview(ui.ctx());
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
