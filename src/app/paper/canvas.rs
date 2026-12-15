use super::{editing::edit_page, review::Sheet};
use crate::{
    app::{editing::View, preferences::Zoom, review::Review},
    editor::Editor,
    tex::Format,
    typeset::Edition,
};
use anyhow::Result;
use eframe::egui::{self, Color32, Rect, Sense, Vec2, pos2, vec2};
use std::{sync::Arc, time::Duration};

const GAP: f32 = 2.;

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
        ui.set_min_size(size);
        paint(ui, e, page.translate(ui.max_rect().min.to_vec2()));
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
    doc: &Arc<Edition>,
    zoom: &mut Zoom,
    view: &mut View,
    format: Option<Format>,
    notes: &mut Review,
) -> Result<()> {
    let available = ui.available_size();
    let (id, mut scroll) = scroll_area(ui, e);
    let anchor_id = id.with("position");
    let previous = ui.data(|d| d.get_temp::<Position>(anchor_id));
    let last = doc.pages.len() - 1;
    let pointer = zoom.wheel(ui, |pointer| {
        let index = previous.as_ref().map_or(e.reading_page, |old| {
            old.page_at(old.viewport.top() + pointer.y).0
        });
        doc.pages[index.min(last)].size.into()
    });
    let mut width = 0_f32;
    let mut height = 0.;
    let pages: Vec<_> = doc
        .pages
        .iter()
        .enumerate()
        .map(|(i, page)| {
            if i > 0 {
                height += GAP;
            }
            let page_width = zoom.width(page.size.into(), available);
            width = width.max(page_width);
            let paper = Paper {
                sheet: Sheet::new(ui, doc, e, i, page_width),
                top: height,
                width: page_width,
                height: page_width * page.size[1] / page.size[0],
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
        && anchor.resized(*zoom, width, available)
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
                if e.inline.is_none() && e.block.is_none() && !e.composing {
                    e.activate_page(e.reading_page)?;
                }
            }
            e.prefetch_pages(doc, visible.clone());
            notes.retain_paper_pages(&visible);
            for i in visible {
                let paper = &pages[i];
                let whole = page_rect(i).translate(origin.to_vec2());
                let rect = Rect::from_min_size(whole.min, vec2(paper.width, paper.height));
                let ui = &mut ui.new_child(egui::UiBuilder::new().id_salt(i).max_rect(whole));
                let response = ui.interact(whole, ui.id().with("page"), Sense::click());
                if i > 0 {
                    ui.painter().hline(
                        whole.x_range(),
                        whole.top() - GAP / 2.,
                        (1., Color32::from_gray(215)),
                    );
                }
                ui.painter().rect_filled(whole, 0., Color32::WHITE);
                if response.clicked() {
                    e.activate_page(i)?;
                    e.paper_cursor = true;
                    notes.caret_screen = response.interact_pointer_pos();
                }
                let Some(texture) = e.page_texture(i) else {
                    if let Some(previous) = e.previous_texture(i) {
                        egui::Image::new((previous, rect.size())).paint_at(ui, rect);
                        continue;
                    }
                    ui.painter().text(
                        whole.intersect(ui.clip_rect()).center(),
                        egui::Align2::CENTER_CENTER,
                        "正在绘制页面…",
                        egui::FontId::proportional(14.),
                        Color32::from_gray(90),
                    );
                    continue;
                };
                if let Some((c, accept)) = paper.sheet.paint(ui, e, doc, rect, texture) {
                    e.decide(&c, accept)?;
                    break;
                }
                let bounds = |b: [f32; 4]| {
                    let origin = paper.sheet.paper_at(rect, b[1]).min;
                    Rect::from_min_max(
                        origin + vec2(b[0], b[1]) * paper.sheet.scale,
                        origin + vec2(b[2], b[3]) * paper.sheet.scale,
                    )
                };
                if let Some((page, b, time)) = e.highlight
                    && page == i
                    && time.elapsed() < Duration::from_secs(4)
                {
                    ui.painter().rect_filled(
                        bounds(b).expand(2.),
                        2.,
                        Color32::from_rgba_unmultiplied(37, 157, 127, 65),
                    );
                }
                if e.reviewing {
                    for (index, b) in notes.paper_notes(doc, i) {
                        notes.underline(ui, index, bounds(b));
                    }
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
            }
            Ok(())
        })
        .inner
}
