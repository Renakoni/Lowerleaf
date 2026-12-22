use super::{editing::edit_page, review::Sheet};
use crate::i18n::{self, Text};
use crate::{
    app::{editing::View, preferences::Zoom, review::Review},
    editor::Editor,
    tex::Format,
    typeset::Edition,
};
use anyhow::Result;
use eframe::egui::{self, Color32, Rect, Sense, Vec2, pos2, vec2};
use std::{sync::Arc, time::Duration};

const GAP: f32 = 4.;

// An editable sheet always represents white paper, including during preedit.
fn paper_ink(ui: &mut egui::Ui) {
    if ui.visuals().dark_mode {
        *ui.visuals_mut() = ui.ctx().style_of(egui::Theme::Light).visuals.clone();
    }
}

fn sheet(ui: &egui::Ui, rect: Rect) {
    let edge = egui::Stroke::new(1_f32, crate::app::theme::colors(ui).border);
    ui.painter()
        .rect(rect, 0., Color32::WHITE, edge, egui::StrokeKind::Outside);
}

fn scroll_area(ui: &egui::Ui, e: &Editor) -> (egui::Id, egui::ScrollArea) {
    let id = ui.make_persistent_id(("paper-scroll", &e.root, &e.main));
    (
        id,
        egui::ScrollArea::both()
            .id_salt(id)
            .auto_shrink([false, false]),
    )
}

// The editable blank page and the first TeX pass share the final proof's viewport.
pub(super) fn first_page(
    ui: &mut egui::Ui,
    e: &mut Editor,
    zoom: &mut Zoom,
    paper: Vec2,
    paint: impl FnOnce(&mut egui::Ui, &mut Editor, Rect),
) {
    ui.shrink_clip_rect(ui.available_rect_before_wrap());
    let available = ui.available_size();
    let pointer = zoom.wheel(ui, |_| paper);
    let width = zoom.width(paper, available);
    let size = vec2(width, width * paper.y / paper.x);
    let (id, mut scroll) = scroll_area(ui, e);
    let anchor_id = id.with("position");
    let page = Rect::from_min_size(pos2(((available.x - width) / 2.).max(0.), 0.), size);
    if std::mem::take(&mut e.scroll_to_page) {
        scroll = scroll.scroll_offset(Vec2::ZERO);
    } else if let Some(old) = ui.data(|d| d.get_temp::<Position>(anchor_id))
        && old.resized(*zoom, width, available)
    {
        scroll = scroll.scroll_offset(old.offset(available, size, pointer, |_| page));
    }
    scroll.show_viewport(ui, |ui, viewport| {
        ui.data_mut(|d| {
            d.insert_temp(
                anchor_id,
                Position {
                    zoom: *zoom,
                    width,
                    viewport,
                    page: 0,
                    visible: vec![(0, page)],
                },
            )
        });
        paper_ink(ui);
        ui.set_min_size(size);
        let rect = page.translate(ui.max_rect().min.to_vec2());
        sheet(ui, rect);
        paint(ui, e, rect);
    });
}

struct Paper<'a> {
    sheet: Sheet<'a>,
    top: f32,
    width: f32,
    height: f32,
}
impl Paper<'_> {
    fn bottom(&self) -> f32 {
        self.top + self.height + self.sheet.extra()
    }
}

#[derive(Clone)]
struct Position {
    zoom: Zoom,
    width: f32,
    viewport: Rect,
    page: usize,
    visible: Vec<(usize, Rect)>,
}

impl Position {
    fn resized(&self, zoom: Zoom, width: f32, available: Vec2) -> bool {
        self.zoom != zoom
            || (self.width - width).abs() > 0.01
            || (self.viewport.width() - available.x).abs() > 0.5
            || (zoom == Zoom::Page && (self.viewport.height() - available.y).abs() > 0.5)
    }

    fn page_at(&self, y: f32) -> (usize, Rect) {
        let i = self
            .visible
            .partition_point(|(_, rect)| rect.bottom() + GAP / 2. <= y)
            .min(self.visible.len() - 1);
        self.visible[i]
    }

    // Keep the same point on the same page under the pointer. Menu changes use
    // the reading center, even when a page gap is visible.
    fn offset(
        &self,
        available: Vec2,
        extent: Vec2,
        pointer: Option<Vec2>,
        page: impl Fn(usize) -> Rect,
    ) -> Vec2 {
        let at = self.viewport.min + pointer.unwrap_or(self.viewport.size() / 2.);
        let (index, old) = self.page_at(at.y);
        let new = page(index);
        let at = if pointer.is_none() && !old.contains(at) {
            old.intersect(self.viewport).center()
        } else {
            at
        };
        let fraction = (at - old.min) / old.size();
        let target = new.min + fraction * new.size() - pointer.unwrap_or(available / 2.);
        target
            .to_vec2()
            .clamp(Vec2::ZERO, (extent - available).max(Vec2::ZERO))
    }
}

pub(super) fn show(
    ui: &mut egui::Ui,
    e: &mut Editor,
    doc: Option<&Arc<Edition>>,
    zoom: &mut Zoom,
    view: &mut View,
    format: Option<Format>,
    notes: &mut Review,
) -> Result<()> {
    ui.shrink_clip_rect(ui.available_rect_before_wrap());
    let available = ui.available_size();
    let (id, mut scroll) = scroll_area(ui, e);
    let anchor_id = id.with("position");
    scroll = scroll.scroll_source(egui::scroll_area::ScrollSource {
        drag: false,
        ..Default::default()
    });
    let previous = ui.data(|d| d.get_temp::<Position>(anchor_id));
    let opening = e.opening_sizes().unwrap_or_default();
    let last = doc.map_or(opening.len(), |d| d.pages.len()) - 1;
    let size = |i: usize| doc.map_or_else(|| opening[i], |d| d.pages[i].size);
    let pointer = zoom.wheel(ui, |pointer| {
        let index = previous.as_ref().map_or(e.reading_page, |old| {
            old.page_at(old.viewport.top() + pointer.y).0
        });
        size(index.min(last)).into()
    });
    let mut width = 0_f32;
    let mut height = 0.;
    let pages: Vec<_> = (0..=last)
        .map(|i| {
            if i > 0 {
                height += GAP;
            }
            let size = size(i);
            let page_width = zoom.width(size.into(), available);
            width = width.max(page_width);
            let paper = Paper {
                sheet: match doc {
                    Some(doc) => Sheet::new(ui, doc, e, i, page_width),
                    None => Sheet::plain(i, page_width / size[0]),
                },
                top: height,
                width: page_width,
                height: page_width * size[1] / size[0],
            };
            height = paper.bottom();
            paper
        })
        .collect();
    let jump = std::mem::take(&mut e.scroll_to_page);
    let page_rect = |index: usize| {
        let p = &pages[index.min(last)];
        let left = (available.x.max(width) - p.width) / 2.;
        Rect::from_min_size(pos2(left, p.top), vec2(p.width, p.bottom() - p.top))
    };
    if jump {
        let page = &pages[e.reading_page.min(last)];
        let mut y = page.top;
        if let Some((_, b, _)) = e.highlight {
            let center_y = (b[1] + b[3]) * 0.5;
            y = page.top + page.sheet.scale * center_y + page.sheet.offset(center_y)
                - available.y / 2.;
            let x = page_rect(e.reading_page).left() + (b[0] + b[2]) * 0.5 * page.sheet.scale
                - available.x / 2.;
            scroll = scroll.horizontal_scroll_offset(x.clamp(0., (width - available.x).max(0.)));
        }
        scroll = scroll.vertical_scroll_offset(y.clamp(0., (height - available.y).max(0.)));
    } else if let Some(anchor) = &previous
        // Review insets can move the whole current page without a resize.
        && (anchor.resized(*zoom, width, available)
            || anchor.page_at(anchor.viewport.center().y).1.top() != page_rect(anchor.page).top())
    {
        let mut offset = if *zoom == Zoom::Page {
            vec2(
                0.,
                pages[e.reading_page.min(last)]
                    .top
                    .min((height - available.y).max(0.)),
            )
        } else {
            anchor.offset(available, vec2(width, height), pointer, page_rect)
        };
        if anchor.zoom == *zoom && anchor.viewport.top() <= 0. {
            offset.y = 0.;
        }
        scroll = scroll.scroll_offset(offset);
    }

    scroll
        .show_viewport(ui, |ui, viewport| {
            paper_ink(ui);
            let origin = ui.max_rect().min;
            ui.set_min_size(vec2(width, height));
            let page_at = |y| {
                pages
                    .partition_point(|p| p.bottom() + GAP / 2. <= y)
                    .min(last)
            };
            let top = page_at(viewport.top());
            let bottom = page_at(viewport.bottom());
            let visible = top..bottom + 1;
            let center = page_at(viewport.center().y);
            let position = Position {
                zoom: *zoom,
                width,
                viewport,
                page: center,
                visible: visible.clone().map(|i| (i, page_rect(i))).collect(),
            };
            ui.data_mut(|d| d.insert_temp(anchor_id, position));
            let moved = previous.is_none_or(|old| {
                old.page != center
                    || (old.viewport.top() - viewport.top()).abs() > 0.01
                    || old.width != width
            });
            if !jump && (moved || e.reading_page > last) {
                e.reading_page = if viewport.top() <= 0. {
                    0
                } else if viewport.bottom() >= height - 1. {
                    last
                } else {
                    center
                };
                if doc.is_some() && e.inline.is_none() && e.block.is_none() && !e.composing {
                    e.activate_page(e.reading_page)?;
                }
            }
            if let Some(doc) = doc {
                e.prefetch_pages(doc, visible.clone());
                notes.retain_paper_pages(&visible);
            } else {
                if e.is_typst() {
                    e.prefetch_typst(visible.clone());
                } else {
                    e.prefetch_opening(ui.ctx(), visible.clone());
                }
            }
            let bounds = |i: usize, b: [f32; 4]| {
                let sheet = &pages[i].sheet;
                let rect = page_rect(i).translate(origin.to_vec2());
                let origin = sheet.paper_at(rect, b[1]).min;
                Rect::from_min_max(
                    origin + vec2(b[0], b[1]) * sheet.scale,
                    origin + vec2(b[2], b[3]) * sheet.scale,
                )
            };
            if e.is_typst() && std::mem::take(&mut e.sync_source) {
                let pos = (viewport.center() - page_rect(center).min) / pages[center].sheet.scale;
                e.hit_typst(center, [pos.x, pos.y])?;
                *view = View::Split;
            }
            if std::mem::take(&mut e.sync_source)
                && let Some(doc) = doc
            {
                anyhow::ensure!(
                    e.paper_matches_source()
                        && !e.dirty()
                        && !e.conflict
                        && !e.composing
                        && e.current_inputs()? == *doc.inputs,
                    Text::WaitToJump.get()
                );
                let mut nearest = Vec::new();
                for n in visible.clone() {
                    for (i, w) in doc.pages[n].words.iter().enumerate() {
                        let r = bounds(n, w.bounds);
                        if ui.clip_rect().intersects(r) {
                            nearest.push((
                                r.center().distance_sq(origin + viewport.center().to_vec2()),
                                n,
                                i,
                            ));
                        }
                    }
                }
                nearest.sort_by(|a, b| a.0.total_cmp(&b.0));
                let pos = (viewport.center() - page_rect(center).min) / pages[center].sheet.scale;
                let at_center = || doc.reading_hit(center, [pos.x, pos.y]);
                let words = || {
                    nearest
                        .iter()
                        .take(8)
                        .find_map(|&(_, n, i)| doc.hit(n, i).ok().filter(|h| h.range.is_some()))
                };
                let hit = if nearest
                    .first()
                    .is_some_and(|p| p.0.sqrt() < 28. * pages[center].sheet.scale)
                {
                    words().or_else(at_center)
                } else {
                    at_center().or_else(words)
                }
                .ok_or_else(|| anyhow::anyhow!(Text::Unmapped.get()))?;
                e.apply()?;
                e.block = None;
                e.switch(&hit.file)?;
                e.jump = hit.range;
                e.paper_cursor = false;
                *view = View::Split;
                ui.ctx().request_repaint();
            }
            let selection = doc.filter(|_| !e.compilation.comparing).and_then(|doc| {
                super::selection::Selection::update(
                    ui,
                    id,
                    doc,
                    e,
                    |y| page_at(y - origin.y),
                    bounds,
                )
            });
            for i in visible {
                let paper = &pages[i];
                let whole = page_rect(i).translate(origin.to_vec2());
                let rect = Rect::from_min_size(whole.min, vec2(paper.width, paper.height));
                let ui = &mut ui.new_child(egui::UiBuilder::new().id_salt(i).max_rect(whole));
                let response = ui.interact(whole, ui.id().with("page"), Sense::click());
                sheet(ui, whole);
                if e.is_typst()
                    && let Some(texture) = e.typst_page(i)
                {
                    egui::Image::new((texture, rect.size())).paint_at(ui, rect);
                    if let Some((page, b, start)) = e.highlight
                        && page == i
                        && start.elapsed() < Duration::from_secs(2)
                    {
                        ui.painter().rect_filled(
                            bounds(i, b),
                            2.,
                            Color32::from_rgba_unmultiplied(237, 173, 38, 98),
                        );
                        ui.ctx().request_repaint_after(
                            Duration::from_secs(2).saturating_sub(start.elapsed()),
                        );
                    }
                    if response.clicked()
                        && !e.compilation.comparing
                        && e.can_navigate_typst()
                        && let Some(pos) = response.interact_pointer_pos()
                    {
                        let at = (pos - rect.min) / paper.sheet.scale;
                        e.hit_typst(i, [at.x, at.y])?;
                        *view = View::Split;
                    }
                    continue;
                }
                if doc.is_some() && !e.compilation.comparing && response.clicked() {
                    e.activate_page(i)?;
                    e.paper_cursor = true;
                    notes.caret_screen = response.interact_pointer_pos();
                }
                let Some((doc, texture)) = doc.zip(e.page_texture(i)) else {
                    if let Some(previous) = e.previous_texture(i) {
                        egui::Image::new((previous, rect.size())).paint_at(ui, rect);
                        continue;
                    }
                    ui.painter().text(
                        whole.intersect(ui.clip_rect()).center(),
                        egui::Align2::CENTER_CENTER,
                        if e.is_typst() && e.typst.page_error == Some(i) {
                            Text::PageFailed.get()
                        } else {
                            Text::Drawing.get()
                        },
                        egui::FontId::proportional(14.),
                        Color32::from_gray(90),
                    );
                    continue;
                };
                if let Some((c, accept)) = paper.sheet.paint(ui, e, doc, rect, texture) {
                    e.decide(&c, accept)?;
                    break;
                }
                if e.compilation.comparing {
                    continue;
                }
                let bounds = |b| bounds(i, b);
                if let Some(selected) = selection {
                    selected.paint(ui, i, &doc.pages[i], bounds);
                    if let Some(text) = &e.paper_selection {
                        response.context_menu(|ui| {
                            if ui.button(Text::Copy.get()).clicked() {
                                ui.ctx().copy_text(text.clone());
                                ui.close();
                            }
                            for (label, cmd) in [
                                (Text::Cut.get(), egui::ViewportCommand::RequestCut),
                                (
                                    Text::ReplacePaste.get(),
                                    egui::ViewportCommand::RequestPaste,
                                ),
                            ] {
                                if ui.button(label).clicked() {
                                    ui.ctx().send_viewport_cmd(cmd);
                                    ui.close();
                                }
                            }
                            if ui.button(Text::DeleteSelection.get()).clicked() {
                                ui.input_mut(|i| {
                                    i.events.push(egui::Event::Key {
                                        key: egui::Key::Delete,
                                        physical_key: None,
                                        pressed: true,
                                        repeat: false,
                                        modifiers: Default::default(),
                                    })
                                });
                                ui.close();
                            }
                        });
                    }
                }
                if let Some((page, b, time)) = e.highlight
                    && page == i
                    && time.elapsed() < Duration::from_secs(4)
                {
                    ui.ctx().request_repaint_after(
                        Duration::from_secs(4).saturating_sub(time.elapsed()),
                    );
                    ui.painter().rect_filled(
                        bounds(b).expand(2.),
                        2.,
                        Color32::from_rgba_unmultiplied(37, 157, 127, 65),
                    );
                }
                if e.show_review_marks(i) {
                    for (index, b) in notes.paper_notes(doc, i) {
                        notes.underline(ui, index, bounds(b));
                    }
                }
                let links = if response.clicked() {
                    Some(doc.links())
                } else {
                    doc.links.get().map(Vec::as_slice)
                };
                let link = links.and_then(|all| all.get(i)).and_then(|links| {
                    let pos = ui.input(|input| input.pointer.interact_pos())?;
                    if !ui.rect_contains_pointer(whole) {
                        return None;
                    }
                    links.iter().find(|l| bounds(l.bounds).contains(pos))
                });
                if let Some(link) = link {
                    use crate::typeset::links::Target;
                    let hint = match &link.target {
                        Target::Page(n, _) => i18n::jump_to_page(n + 1),
                        Target::Url(uri) => uri.clone(),
                    };
                    response.clone().on_hover_text(hint);
                    if ui.input(|input| input.pointer.primary_clicked()) && !e.composing {
                        match &link.target {
                            Target::Page(n, [x, y]) => {
                                e.apply()?;
                                let pos = (viewport.center() - page_rect(center).min)
                                    / pages[center].sheet.scale;
                                e.reveal_page(*n, Some([*x, *y, *x, *y]))?;
                                e.paper_back.push((center, [pos.x, pos.y]));
                                ui.ctx().request_repaint();
                            }
                            Target::Url(uri) => ui.ctx().open_url(egui::OpenUrl::new_tab(uri)),
                        }
                        break;
                    }
                }
                // The previous sheet can own the edit while the user scrolls.
                // Hit-test the pointer on whichever visible sheet it is over.
                if let Some(pos) = response.hover_pos()
                    && doc.pages[i]
                        .words
                        .iter()
                        .any(|w| bounds(w.bounds).contains(pos))
                {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                }
                if i == e.page {
                    edit_page(
                        ui,
                        e,
                        view,
                        format,
                        &doc.pages[i],
                        &paper.sheet,
                        rect,
                        response,
                        texture,
                    )?;
                }
                if link.is_some() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            }
            if let Some(doc) = doc
                && !e.compilation.comparing
            {
                super::selection::edit(ui, id, e, doc, selection, bounds)?;
            }
            Ok(())
        })
        .inner
}
