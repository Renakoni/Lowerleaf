use super::{editing::edit_page, review::Sheet};
use crate::{
    app::{editing::View, review::Review},
    editor::Editor,
    tex::Format,
    typeset::Edition,
};
use anyhow::Result;
use eframe::egui::{self, Color32, Rect, Sense, vec2};
use std::{sync::Arc, time::Duration};

const GAP: f32 = 14.;

struct Paper<'a> {
    sheet: Sheet<'a>,
    top: f32,
    height: f32,
}
impl Paper<'_> {
    fn bottom(&self) -> f32 {
        self.top + self.height + self.sheet.extra()
    }
}

#[derive(Clone, Copy)]
struct Position {
    width: f32,
    offset: f32,
    page: usize,
    fraction: f32,
}

pub(super) fn show(
    ui: &mut egui::Ui,
    e: &mut Editor,
    doc: &Arc<Edition>,
    zoom: f32,
    view: &mut View,
    format: Option<Format>,
    notes: &mut Review,
) -> Result<()> {
    let width = (ui.available_width() - 36.).clamp(160., 850.) * zoom;
    let mut height = GAP;
    let pages: Vec<_> = doc
        .pages
        .iter()
        .enumerate()
        .map(|(i, page)| {
            let paper = Paper {
                sheet: Sheet::new(ui, doc, e, i, width),
                top: height,
                height: width * page.size[1] / page.size[0],
            };
            height = paper.bottom() + GAP;
            paper
        })
        .collect();
    let last = pages.len() - 1;
    let id = ui.make_persistent_id(("paper-scroll", &e.root, &e.main));
    let anchor_id = id.with("position");
    let previous = ui.data(|d| d.get_temp::<Position>(anchor_id));
    let mut scroll = egui::ScrollArea::both()
        .id_salt(id)
        .auto_shrink([false, false]);
    let jump = std::mem::take(&mut e.scroll_to_page);
    let available = ui.available_size();
    if jump {
        let page = &pages[e.reading_page.min(last)];
        let mut y = page.top - GAP;
        if let Some((_, b, _)) = e.highlight {
            let center_y = (b[1] + b[3]) * 0.5;
            y = page.top + page.sheet.scale * center_y + page.sheet.offset(center_y)
                - available.y / 2.;
            let left = ((available.x - width) / 2.).max(GAP);
            let x = left + (b[0] + b[2]) * 0.5 * page.sheet.scale - available.x / 2.;
            scroll = scroll.horizontal_scroll_offset(x.max(0.));
        }
        scroll = scroll.vertical_scroll_offset(y.clamp(0., (height - available.y).max(0.)));
    } else if let Some(anchor) = previous
        && anchor.offset > 0.
        && (width - anchor.width).abs() > 0.1
    {
        let page = &pages[anchor.page.min(last)];
        scroll = scroll.vertical_scroll_offset(
            (page.top + anchor.fraction * (page.bottom() - page.top) - available.y / 2.)
                .clamp(0., (height - available.y).max(0.)),
        );
    }

    scroll
        .show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().min;
            let left = ((viewport.width() - width) / 2.).max(GAP);
            ui.set_min_size(vec2(width + 2. * GAP, height));
            let page_at = |y| {
                pages
                    .partition_point(|p| p.bottom() + GAP / 2. <= y)
                    .min(last)
            };
            let top = page_at(viewport.top());
            let bottom = page_at(viewport.bottom());
            let visible = top..bottom + 1;
            let center = page_at(viewport.center().y);
            let p = &pages[center];
            let position = Position {
                width,
                offset: viewport.top(),
                page: center,
                fraction: (viewport.center().y - p.top) / (p.bottom() - p.top),
            };
            ui.data_mut(|d| d.insert_temp(anchor_id, position));
            let moved = previous.is_none_or(|old| {
                old.page != center
                    || (old.offset - position.offset).abs() > 0.01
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
                let rect =
                    Rect::from_min_size(origin + vec2(left, paper.top), vec2(width, paper.height));
                let whole = Rect::from_min_size(rect.min, vec2(width, paper.bottom() - paper.top));
                let ui = &mut ui.new_child(egui::UiBuilder::new().id_salt(i).max_rect(whole));
                let response = ui.interact(whole, ui.id().with("page"), Sense::click());
                ui.painter().rect_filled(
                    whole.translate(vec2(1., 2.)),
                    0.,
                    Color32::from_gray(191),
                );
                ui.painter().rect_filled(whole, 0., Color32::WHITE);
                if response.clicked() {
                    e.activate_page(i)?;
                    e.paper_cursor = true;
                    notes.caret_screen = response.interact_pointer_pos();
                }
                let Some(texture) = e.page_texture(i) else {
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
