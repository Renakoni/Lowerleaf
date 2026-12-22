use super::{
    inline::{PaperLine, inline_input, proof_layout, select_word},
    review::Sheet,
};
use crate::{
    app::{
        editing::{View, block_id, inline_id},
        writing,
    },
    editor::Editor,
    tex::{self, Format},
    typeset::mapping::Page,
};
use anyhow::Result;
use eframe::egui::{self, Color32, Pos2, Rect, pos2, vec2};

pub(super) fn block_input(
    ui: &mut egui::Ui,
    e: &mut Editor,
    pos: Pos2,
    width: f32,
    range: std::ops::Range<usize>,
    field: writing::BlockField,
) -> egui::InnerResponse<usize> {
    let bounds = Rect::from_min_size(pos - vec2(3., 2.), vec2(width + 6., 20.));
    ui.scope_builder(egui::UiBuilder::new().max_rect(bounds), |ui| {
        egui::Frame::new()
            .fill(Color32::WHITE)
            .inner_margin(3)
            .show(ui, |ui| {
                ui.set_width(width.max(60.));
                writing::edit_block(ui, e, range, field)
            })
            .inner
    })
}

fn show_block(
    ui: &mut egui::Ui,
    e: &mut Editor,
    sheet: &Sheet<'_>,
    rect: Rect,
    texture_id: egui::TextureId,
    pointer_on_page: bool,
    format: Option<Format>,
) -> bool {
    let Some(mut b) = e.block.take() else {
        return false;
    };
    let scale = sheet.scale;
    let rect = sheet.paper_at(rect, b.anchor[1]);
    let pos = rect.min + vec2(b.anchor[0], b.anchor[1]) * scale;
    ui.painter().rect_filled(
        Rect::from_min_max(
            pos2(rect.left(), pos.y - 3.),
            if sheet.extra() > 0. {
                pos2(rect.right(), rect.top() + b.anchor[2] * scale + 2.)
            } else {
                rect.right_bottom()
            },
        ),
        0.,
        Color32::WHITE,
    );
    let tail = ui.painter().add(egui::Shape::Noop);
    let opening = b.caret.take();
    let id = block_id(e, b.range.start);
    let field = writing::BlockField {
        id,
        focus: opening.is_some() || format.is_some(),
        format,
        font_size: b.font_size * scale,
        caret: opening,
    };
    let width = if b.whole_body {
        rect.width() - 2. * b.anchor[0] * scale
    } else {
        (rect.right() - pos.x - rect.width() * 0.11).max(80.) - 6.
    };
    let panel = block_input(ui, e, pos, width, b.range.clone(), field);
    b.range.end = panel.inner;
    // Move the untouched part of the proof below the live field.
    // Reuse its original pixels until TeX supplies the next page.
    let old_bottom = (rect.top() + b.anchor[2] * scale + 1.).min(rect.bottom());
    let new_bottom = panel.response.rect.bottom() + 1.;
    let height = (rect.bottom() - old_bottom).min(rect.bottom() - new_bottom);
    if height > 0. && sheet.extra() == 0. {
        let target = Rect::from_min_size(pos2(rect.left(), new_bottom), vec2(rect.width(), height));
        let top = (old_bottom - rect.top()) / rect.height();
        let uv = Rect::from_min_max(pos2(0., top), pos2(1., top + height / rect.height()));
        ui.painter().set(
            tail,
            egui::Shape::image(texture_id, target, uv, Color32::WHITE),
        );
    }
    let cancel = ui.memory(|m| m.has_focus(id))
        && !e.composing
        && ui.input(|i| {
            i.key_pressed(egui::Key::Escape)
                && !i.events.iter().any(|v| matches!(v, egui::Event::Ime(_)))
        });
    if cancel && !e.conflict {
        e.draft = b.original;
        e.edited(false);
    } else if opening.is_some()
        || !ui.input(|i| {
            i.pointer.primary_clicked()
                && i.pointer.interact_pos().is_some_and(|p| {
                    rect.contains(p) && pointer_on_page && !panel.response.rect.contains(p)
                })
        })
    {
        e.block = Some(b);
    }
    true
}

pub(super) fn edit_page(
    ui: &mut egui::Ui,
    e: &mut Editor,
    view: &mut View,
    format: Option<Format>,
    page: &Page,
    sheet: &Sheet<'_>,
    rect: Rect,
    response: egui::Response,
    texture: egui::TextureId,
) -> Result<()> {
    let whole = response.rect;
    let scale = sheet.scale;
    let id = inline_id(e);
    let mut click = None;
    let (mut changed, mut enter, mut escape) = (false, false, false);
    let pointer_on_page = ui.rect_contains_pointer(whole);
    #[cfg(windows)]
    if pointer_on_page
        && e.paper_matches_source()
        && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO || i.pointer.primary_pressed())
        && let Some(doc) = &e.edition
    {
        doc.warm_navigation();
    }
    super::inline::start_block(ui, e, page, rect, id);
    if show_block(ui, e, sheet, rect, texture, pointer_on_page, format) {
        return Ok(());
    }
    let box_for = |w: &crate::typeset::mapping::Word| {
        let [x, y, r, b] = w.bounds;
        let rect = sheet.paper_at(rect, y);
        Rect::from_min_max(
            rect.min + vec2(x * scale, y * scale),
            rect.min + vec2(r * scale, b * scale),
        )
    };
    let word_at = |pos: Pos2| {
        page.words
            .iter()
            .enumerate()
            .map(|(i, w)| (i, box_for(w)))
            .filter(|(_, r)| r.contains(pos))
            .min_by(|(_, a), (_, b)| {
                (a.center().y - pos.y)
                    .abs()
                    .total_cmp(&(b.center().y - pos.y).abs())
            })
            .map(|(i, r)| (i, (pos.x - r.left()) / r.width().max(0.1)))
    };
    if e.inline.is_none() {
        if e.live_image.is_none()
            && sheet.extra() == 0.
            && let Some(echo) = &e.echo
            // A paper edit was already visible. Keep it during the short
            // hand-off to TeX instead of flashing the previous line.
            && (echo.from_paper || !e.wait_for_paragraph(ui.ctx()))
            && page.words.get(echo.words.clone()).is_some()
        {
            let words = &echo.words;
            let line = PaperLine::new(
                ui,
                page,
                words.clone(),
                sheet.paper_at(rect, page.words[words.start].bounds[1]),
                scale,
            );
            let proof = proof_layout(
                ui,
                page,
                words.clone(),
                &echo.before,
                line.font.clone(),
                scale,
            );
            let (galley, background) = line.draft(ui, texture, &proof, &echo.text);
            let at = line.field.min;
            let painted = line.ink.union(Rect::from_min_size(at, galley.size()));
            let area = [
                (painted.left() - rect.left()) / scale,
                (painted.top() - rect.top()) / scale,
                (painted.right() - rect.left()) / scale,
                (painted.bottom() - rect.top()) / scale,
            ];
            // Keep the proof legible while a wider replacement is being set.
            // Never paint half a word or cover text from a neighbouring column.
            if painted.right() <= line.field.right()
                && page.paint.get().is_some_and(|p| p.allows(area))
                && !page
                    .words
                    .iter()
                    .enumerate()
                    .any(|(i, w)| !words.contains(&i) && painted.contains(box_for(w).center()))
            {
                ui.painter().add(background);
                ui.painter().galley(at, galley, Color32::BLACK);
            }
        }
        if response.clicked()
            && e.raster_ready
            && e.paper_matches_source()
            && let Some(hit) = response.interact_pointer_pos().and_then(word_at)
        {
            click = Some(hit);
        } else if response.clicked()
            && e.raster_ready
            && !e.pending
            && !e.conflict
            && let Some(range) = tex::body(&e.draft, e.file != e.main)
            && range.is_empty()
        {
            e.block = Some(crate::editor::PaperBlock {
                range,
                whole_body: false,
                anchor: [
                    page.size[0] * 0.13,
                    page.size[1] * 0.10,
                    page.size[1] * 0.10 + 12.,
                ],
                font_size: 11.,
                caret: Some(0),
                original: e.draft.clone(),
            });
        }
    } else if let Some(edit) = &mut e.inline {
        if edit.docked && !e.reviewing {
            if response.clicked() && !edit.composing {
                enter = true;
                click = response.interact_pointer_pos().and_then(word_at);
            }
        } else {
            let mut line = PaperLine::new(
                ui,
                page,
                edit.words.clone(),
                sheet.paper_at(rect, page.words[edit.words.start].bounds[1]),
                scale,
            );
            if edit.docked {
                line.field.max.x = (line.ink.right() + 20.)
                    .max(line.field.left() + 75.)
                    .min(rect.right());
                ui.painter().rect_filled(line.field, 2., Color32::WHITE);
            }
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(line.field)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
                |ui| {
                    ui.shrink_clip_rect(line.field.union(line.ink).expand(1.));
                    ui.spacing_mut().interact_size.y = line.field.height();
                    let opening = edit.caret.is_some();
                    (changed, enter, escape) = inline_input(
                        ui,
                        id,
                        edit,
                        line.font.clone(),
                        line.field.width(),
                        Some((page, scale, &line, texture)),
                    );
                    if !opening
                        && !edit.composing
                        && ui.input(|i| {
                            i.pointer.primary_clicked()
                                && i.pointer.interact_pos().is_some_and(|p| {
                                    whole.contains(p) && pointer_on_page && !line.field.contains(p)
                                })
                        })
                    {
                        enter = true;
                        if response.clicked() {
                            click = response.interact_pointer_pos().and_then(word_at);
                        }
                    }
                },
            );
        }
    }

    if changed {
        e.inline_changed();
    }
    if escape {
        e.cancel_inline()?;
    } else if let Some((index, fraction)) = click {
        select_word(ui, e, index, fraction)?;
    } else if enter {
        e.apply()?;
    }
    // The transparent TextEdit owns the second click on an active line.
    // Observe it here without taking the selection or focus from the proof.
    if pointer_on_page
        && e.paper_matches_source()
        && e.raster_ready
        && let Some((index, _)) = ui.input(|i| {
            i.pointer
                .button_double_clicked(egui::PointerButton::Primary)
                .then(|| i.pointer.interact_pos())
                .flatten()
                .and_then(word_at)
        })
        && let Some(doc) = &e.edition
        && let Ok(hit) = doc.hit(e.page, index)
        && hit.file == e.file
        && doc.inputs.texts.get(&hit.file) == Some(&e.draft)
    {
        e.jump = hit
            .range
            .or_else(|| crate::typeset::mapping::line_range(&e.draft, hit.line));
        if e.jump.is_some() {
            *view = View::Split;
            ui.ctx().request_repaint();
        }
    }
    Ok(())
}
