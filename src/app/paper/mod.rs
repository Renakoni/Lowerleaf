mod inline;
mod review;

use super::{
    editing::{View, block_id, inline_id},
    theme::{GREEN, MUTED, PANEL},
    writing,
};
use crate::{
    editor::Editor,
    tex::{self, Format},
};
use anyhow::Result;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, RichText, Sense, pos2, vec2};
use inline::{PaperLine, inline_input, select_word};
use review::{Sheet, unplaced_changes};
use std::time::Duration;

pub(super) fn proof_toolbar(ui: &mut egui::Ui, e: &mut Editor, zoom: &mut f32) -> Result<bool> {
    let mut refresh = false;
    let mut export = false;
    let mut page = e.page + 1;
    let pages = e.edition.as_ref().map_or(0, |d| d.pages.len());
    egui::Frame::new()
        .fill(PANEL)
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().button_padding = vec2(6., 2.);
                ui.spacing_mut().item_spacing.x = 4.;
                refresh = ui
                    .add(
                        egui::Button::new(RichText::new("重新排版").color(Color32::WHITE))
                            .fill(GREEN),
                    )
                    .on_hover_text("Ctrl+Enter")
                    .clicked();
                export = ui
                    .add_enabled(
                        e.reviewing
                            || !e.pending
                                && !e.dirty()
                                && e.error.is_none()
                                && !e.conflict
                                && e.inline.is_none()
                                && pages > 0,
                        egui::Button::new(if e.reviewing {
                            "导出已接受稿"
                        } else {
                            "导出 PDF"
                        }),
                    )
                    .clicked();
                ui.separator();
                let can_nav = pages > 1 && !e.pending && e.raster_ready;
                if ui
                    .add_enabled(can_nav && page > 1, egui::Button::new("‹"))
                    .on_hover_text("上一页")
                    .clicked()
                {
                    page -= 1;
                }
                if pages > 0 {
                    ui.add_enabled(
                        can_nav,
                        egui::DragValue::new(&mut page).range(1..=pages).speed(0.1),
                    )
                    .on_hover_text("输入页码");
                    ui.small(format!("/ {pages}"));
                }
                if ui
                    .add_enabled(can_nav && page < pages, egui::Button::new("›"))
                    .on_hover_text("下一页")
                    .clicked()
                {
                    page += 1;
                }
                ui.separator();
                if ui.small_button("−").clicked() {
                    *zoom = (*zoom - 0.15).max(0.55);
                }
                if ui
                    .small_button(format!("{:.0}%", *zoom * 100.))
                    .on_hover_text("适合宽度")
                    .clicked()
                {
                    *zoom = 1.;
                }
                if ui.small_button("+").clicked() {
                    *zoom = (*zoom + 0.15).min(2.5);
                }
                if e.block.is_some() && ui.small_button("完成编辑").clicked() {
                    e.block = None;
                }
            });
        });
    if refresh {
        e.refresh()?;
    }
    if page != e.page + 1 {
        e.apply()?;
        e.block = None;
        e.page = page - 1;
        e.load_page();
    }
    Ok(export)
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
    let width = (rect.right() - pos.x - rect.width() * 0.11).max(80.);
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
    let bounds = Rect::from_min_size(pos - vec2(3., 2.), vec2(width, 20.));
    let opening = b.caret.take();
    let id = block_id(e, b.range.start);
    let panel = ui.scope_builder(egui::UiBuilder::new().max_rect(bounds), |ui| {
        egui::Frame::new()
            .fill(Color32::WHITE)
            .inner_margin(3)
            .show(ui, |ui| {
                ui.set_width((width - 6.).max(60.));
                let field = writing::BlockField {
                    id,
                    focus: opening.is_some() || format.is_some(),
                    format,
                    font: Some(FontId::new(
                        (b.font_size * scale).max(5.),
                        egui::FontFamily::Name("paper".into()),
                    )),
                    caret: opening,
                };
                b.range.end = writing::edit_block(ui, e, b.range.clone(), field);
            });
    });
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

pub(super) fn page_view(
    ui: &mut egui::Ui,
    e: &mut Editor,
    zoom: &mut f32,
    view: &mut View,
    format: Option<Format>,
    notes: &mut crate::app::review::Review,
) -> Result<()> {
    if e.reviewing && unplaced_changes(ui, e, view)? {
        return Ok(());
    }
    let Some(doc) = e.edition.clone() else {
        if let Some(cover) = &e.first_page
            && e.error.is_none()
        {
            let width = (ui.available_width() - 36.).clamp(160., 850.) * *zoom;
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
    let page = &doc.pages[e.page];
    let fit = (ui.available_width() - 36.).clamp(160., 850.);
    let size = vec2(fit * *zoom, fit * *zoom * page.size[1] / page.size[0]);
    let mut click = None;
    let mut enter = false;
    let mut escape = false;
    let mut changed = false;
    let id = inline_id(e);
    if !e.reviewing
        && let Some(edit) = &mut e.inline
        && edit.docked
    {
        ui.horizontal(|ui| {
            ui.label("页面文字");
            let width = (ui.available_width() - 65.).max(60.);
            (changed, enter, escape) = inline_input(ui, id, edit, FontId::proportional(15.), width);
            enter |= ui
                .add_enabled(!edit.composing, egui::Button::new("完成"))
                .clicked();
        });
    }
    let annotations = if e.reviewing {
        notes.paper_notes(&doc, e.page)
    } else {
        Vec::new()
    };
    let sheet = Sheet::new(ui, &doc, e, size.x);
    let mut decision = None;
    let mut paper = Rect::NOTHING;
    egui::ScrollArea::both()
        .id_salt(("paper-scroll", e.page))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(12.);
            ui.horizontal_top(|ui| {
                ui.add_space(((ui.available_width() - size.x) * 0.5 - 5.).max(5.));
                let (whole, response) =
                    ui.allocate_exact_size(size + vec2(0., sheet.extra()), Sense::click());
                let rect = Rect::from_min_size(whole.min, size);
                paper = rect;
                if response.clicked() {
                    e.paper_cursor = true;
                }
                ui.painter().rect_filled(
                    whole.translate(vec2(1., 2.)),
                    0.,
                    Color32::from_gray(195),
                );
                ui.painter().rect_filled(whole, 0., Color32::WHITE);
                let Some(texture) = &e.texture else {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "正在绘制页面…",
                        FontId::proportional(14.),
                        MUTED,
                    );
                    return;
                };
                decision = sheet.paint(ui, e, &doc, rect, texture.id());
                let scale = sheet.scale;
                if let Some((p, b, time)) = e.highlight
                    && p == e.page
                    && time.elapsed() < Duration::from_secs(4)
                {
                    let rect = sheet.paper_at(rect, b[1]);
                    let area = Rect::from_min_max(
                        rect.min + vec2(b[0], b[1]) * scale,
                        rect.min + vec2(b[2], b[3]) * scale,
                    );
                    ui.painter().rect_filled(
                        area.expand(2.),
                        2.,
                        Color32::from_rgba_unmultiplied(37, 157, 127, 65),
                    );
                    if time.elapsed() < Duration::from_millis(450) {
                        ui.scroll_to_rect(area, Some(egui::Align::Center));
                    }
                }
                for (index, b) in &annotations {
                    let origin = sheet.paper_at(rect, b[1]).min;
                    notes.underline(
                        ui,
                        *index,
                        Rect::from_min_max(
                            origin + vec2(b[0], b[1]) * scale,
                            origin + vec2(b[2], b[3]) * scale,
                        ),
                    );
                }
                if response.clicked() {
                    notes.caret_screen = response.interact_pointer_pos();
                }
                let pointer_on_page = ui.rect_contains_pointer(whole);
                if show_block(ui, e, &sheet, rect, texture.id(), pointer_on_page, format) {
                    return;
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
                    if let Some((old, new, ink)) = &e.live_image {
                        let bounds = |b: &[f32; 4]| {
                            Rect::from_min_max(
                                rect.min + vec2(b[0], b[1]) * scale,
                                rect.min + vec2(b[2], b[3]) * scale,
                            )
                        };
                        ui.painter().rect_filled(bounds(old), 0., Color32::WHITE);
                        ui.painter().image(
                            ink.id(),
                            bounds(new),
                            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                            Color32::WHITE,
                        );
                    } else if sheet.extra() == 0.
                        && let Some((words, t)) = &e.echo
                        && page.words.get(words.clone()).is_some()
                    {
                        let line = PaperLine::new(
                            ui,
                            page,
                            words.clone(),
                            sheet.paper_at(rect, page.words[words.start].bounds[1]),
                            scale,
                        );
                        let galley =
                            ui.painter()
                                .layout_no_wrap(t.clone(), line.font, Color32::BLACK);
                        let at = pos2(line.ink.left(), line.ink.center().y - galley.size().y * 0.5);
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
                            && !page.words.iter().enumerate().any(|(i, w)| {
                                !words.contains(&i) && painted.contains(box_for(w).center())
                            })
                        {
                            ui.painter().rect_filled(line.ink, 0., Color32::WHITE);
                            ui.painter().galley(at, galley, Color32::BLACK);
                        }
                    }
                    if let Some(pos) = response
                        .interact_pointer_pos()
                        .or_else(|| response.hover_pos())
                        && let Some(hit) = word_at(pos)
                    {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                        if response.clicked() && e.raster_ready && !e.pending {
                            click = Some(hit);
                        }
                    } else if response.clicked()
                        && e.raster_ready
                        && !e.pending
                        && !e.conflict
                        && let Some(range) = tex::body(&e.draft, e.file != e.main)
                        && range.is_empty()
                    {
                        e.block = Some(crate::editor::PaperBlock {
                            range,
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
                        return;
                    }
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
                    let mask = ui.painter().add(egui::Shape::Noop);
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(line.field)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                        |ui| {
                            ui.shrink_clip_rect(line.field.expand(1.));
                            let opening = edit.caret.is_some();
                            (changed, enter, escape) =
                                inline_input(ui, id, edit, line.font.clone(), line.field.width());
                            if edit.text != edit.proof_text {
                                ui.painter().set(
                                    mask,
                                    egui::Shape::rect_filled(line.ink, 0., Color32::WHITE),
                                );
                            }
                            if !opening
                                && !edit.composing
                                && ui.input(|i| {
                                    i.pointer.primary_clicked()
                                        && i.pointer.interact_pos().is_some_and(|p| {
                                            whole.contains(p)
                                                && pointer_on_page
                                                && !line.field.contains(p)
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
            });
            ui.add_space(16.);
        });
    if let Some((c, accept)) = decision {
        e.decide(&c, accept)?;
        return Ok(());
    }
    if changed {
        e.inline_changed();
    }
    if escape {
        e.cancel_inline()?;
    } else if let Some((index, fraction)) = click {
        select_word(ui, e, view, page, paper, index, fraction)?;
    } else if enter {
        e.apply()?;
    }
    Ok(())
}
