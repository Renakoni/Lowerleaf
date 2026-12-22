mod canvas;
pub(super) mod compile_menu;
mod editing;
mod inline;
mod paste;
mod presentation;
use crate::i18n::Text;
pub(super) use presentation::Presentation;
mod review;
mod selection;
pub(super) mod toolbar;
mod zoom;

use crate::{
    app::{
        editing::{View, block_id, inline_id},
        preferences::Zoom,
        review::Review,
        theme, writing,
    },
    editor::Editor,
    tex::Format,
};
use anyhow::Result;
use eframe::egui::{self, FontId};
use inline::inline_input;
use review::unplaced_changes;

// The blank LaTeX document uses A4 paper and 27 mm margins. Coordinates are PDF points.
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
) -> Result<()> {
    let id = block_id(e, range.start);
    if paste::at_cursor(ui.ctx(), e, id, true)? {
        return Ok(());
    }
    canvas::first_page(ui, e, zoom, BLANK_SIZE, |ui, e, rect| {
        let scale = rect.width() / BLANK_WIDTH;
        let pos = rect.min + egui::Vec2::splat(BLANK_MARGIN * scale);
        let field = writing::BlockField {
            id,
            focus,
            format,
            font_size: BLANK_FONT * scale,
            caret: None,
        };
        let width = rect.width() - 2. * BLANK_MARGIN * scale;
        editing::block_input(ui, e, pos, width, range, field);
    });
    Ok(())
}

pub(super) fn comparison(
    ui: &mut egui::Ui,
    e: &mut Editor,
    zoom: &mut Zoom,
    notes: &mut Review,
) -> Result<Option<super::menus::Command>> {
    let export = e.proof_ready();
    let spacing = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 0.;
    let cmd = toolbar::proof_toolbar(ui, e, zoom, export, export && !e.is_typst())?;
    ui.spacing_mut().item_spacing.y = spacing;
    page_view(ui, e, zoom, &mut View::Split, None, notes)?;
    Ok(cmd)
}

pub(super) fn page_view(
    ui: &mut egui::Ui,
    e: &mut Editor,
    zoom: &mut Zoom,
    view: &mut View,
    format: Option<Format>,
    notes: &mut Review,
) -> Result<()> {
    if e.inline.is_some() || e.block.is_some() {
        let id = crate::app::editing::active_widget_id(e, false);
        paste::at_cursor(ui.ctx(), e, id, false)?;
    }
    if e.reviewing && unplaced_changes(ui, e, view)? {
        return Ok(());
    }
    if !e.has_target() || (!e.automatic() && !e.compiling() && e.pages() == 0 && e.error.is_none())
    {
        ui.centered_and_justified(|ui| {
            ui.weak(if e.has_target() {
                if cfg!(target_os = "macos") {
                    "⌘↩"
                } else {
                    "Ctrl + Enter"
                }
            } else {
                Text::SelectPreview.get()
            })
        });
        return Ok(());
    }
    if e.is_typst() {
        if e.typst.missing_package {
            ui.horizontal_wrapped(|ui| {
                ui.label(Text::PackagesMissing.get());
                if ui
                    .button(Text::DownloadPackages.get())
                    .on_hover_text(Text::DownloadHint.get())
                    .clicked()
                    && let Err(err) = e.download_packages()
                {
                    e.error = Some(err.to_string())
                }
            });
        }
        if e.typst.proof.is_some() {
            return canvas::show(ui, e, None, zoom, view, format, notes);
        } else if e.error.is_none() {
            ui.vertical_centered(|ui| {
                ui.add_space(35.);
                ui.spinner();
            });
            return Ok(());
        }
    }
    let Some(doc) = e.edition.clone() else {
        if let Some(error) = &e.error {
            let summary = e
                .compile_log
                .entries
                .iter()
                .find(|item| item.level == crate::typeset::log::Level::Error)
                .and_then(|item| item.message.lines().next())
                .unwrap_or(Text::SeeLog.get());
            ui.add_space(ui.available_height() * 0.26);
            egui::Frame::new().inner_margin(18).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(
                        super::toolbar::glyph(super::toolbar::Glyph::FileWarning, 28.)
                            .color(theme::colors(ui).danger),
                    );
                    ui.add_space(5.);
                    ui.label(theme::title(Text::PreviewFailed.get(), 17.));
                    ui.add(egui::Label::new(summary).wrap())
                        .on_hover_text(error);
                });
            });
        } else if let Some(sizes) = e.opening_sizes() {
            // A new proof starts at page one. Rebuild its verified prefix
            // without clamping the reader's position to the first page.
            let end = sizes.len();
            if e.reading_page >= end {
                e.prefetch_opening(ui.ctx(), end - 1..end);
                return Ok(());
            }
            return canvas::show(ui, e, None, zoom, view, format, notes);
        } else if e.reading_page == 0
            && let Some(cover) = &e.first_page
        {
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
                ui.label(Text::PageContent.get());
                let width = (ui.available_width() - 65.).max(60.);
                let (changed, enter, escape) =
                    inline_input(ui, id, edit, FontId::proportional(15.), width, None);
                let done = ui
                    .add_enabled(!edit.composing, egui::Button::new(Text::Done.get()))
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
    canvas::show(ui, e, Some(&doc), zoom, view, format, notes)
}

#[cfg(test)]
mod tests;
