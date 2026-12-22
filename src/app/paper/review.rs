//! Screen-only space between slices of the proposed PDF. Source hits always use the
//! unmodified page, and original excerpts come from the separately typeset accepted PDF.
use crate::i18n::{self, Text};
use crate::{
    app::{editing::View, review::DECISION_HEIGHT},
    editor::Editor,
    typeset::{Edition, ReviewMark},
};
use eframe::egui::{self, Color32, Pos2, Rect, pos2, vec2};
use std::sync::Arc;

struct Inset<'a> {
    mark: &'a ReviewMark,
    at: f32,
    height: f32,
    left: f32,
    first: bool,
    fallback: Option<Arc<egui::Galley>>,
}

pub struct Sheet<'a> {
    insets: Vec<Inset<'a>>,
    pub(super) scale: f32,
    page: usize,
}
const RED: Color32 = Color32::from_rgb(160, 65, 68);
const GREEN: Color32 = Color32::from_rgb(38, 111, 76);
impl<'a> Sheet<'a> {
    pub(super) fn plain(page: usize, scale: f32) -> Self {
        Self {
            insets: Vec::new(),
            scale,
            page,
        }
    }

    pub fn new(ui: &egui::Ui, doc: &'a Edition, e: &Editor, page: usize, width: f32) -> Self {
        let scale = width / doc.pages[page].size[0];
        let mut insets = Vec::new();
        if e.show_review_marks(page) {
            for mark in &doc.review_marks {
                if !e.revisions.pending.contains(&mark.change) {
                    continue;
                }
                let Some(new) = mark.new.iter().find(|p| p.page == page) else {
                    continue;
                };
                let first = mark.new.first().is_some_and(|p| p.page == page);
                let left = (new.bounds[0] * scale).clamp(4., (width - 160.).max(4.));
                let fallback = (first
                    && !mark.change.old.is_empty()
                    && (mark.old.is_empty()
                        || mark.old.iter().any(|p| doc.excerpt_failed(p.page))))
                .then(|| {
                    ui.painter().layout(
                        i18n::original_source(mark.change.old.trim_end()),
                        egui::FontId::monospace(13.),
                        RED,
                        (width - left - 12.).max(40.),
                    )
                });
                let old_height = if first && fallback.is_none() {
                    mark.old
                        .iter()
                        .map(|p| (p.bounds[3] - p.bounds[1]) * scale + 4.)
                        .sum()
                } else {
                    0.
                };
                let height = DECISION_HEIGHT
                    + old_height
                    + fallback.as_ref().map_or(0., |g| g.size().y + 4.);
                let mut cut = new.bounds[1];
                // Leave whole glyphs on one side of a cut, including text in a neighbouring column.
                while let Some(top) = doc.pages[page]
                    .words
                    .iter()
                    .filter(|w| w.bounds[1] < cut && w.bounds[3] > cut)
                    .map(|w| w.bounds[1])
                    .min_by(f32::total_cmp)
                {
                    cut = top;
                }
                insets.push(Inset {
                    mark,
                    at: cut.max(0.) * scale,
                    height,
                    left,
                    first,
                    fallback,
                });
            }
        }
        insets.sort_by(|a, b| a.at.total_cmp(&b.at));
        Self {
            insets,
            scale,
            page,
        }
    }
    pub fn extra(&self) -> f32 {
        self.insets.iter().map(|i| i.height).sum()
    }
    pub fn offset(&self, pdf_y: f32) -> f32 {
        self.insets
            .iter()
            .take_while(|i| i.at <= pdf_y * self.scale + 0.01)
            .map(|i| i.height)
            .sum()
    }
    pub fn paper_at(&self, paper: Rect, pdf_y: f32) -> Rect {
        paper.translate(vec2(0., self.offset(pdf_y)))
    }

    pub fn paint(
        &self,
        ui: &mut egui::Ui,
        e: &Editor,
        doc: &Edition,
        paper: Rect,
        texture: egui::TextureId,
    ) -> Option<(crate::project::revisions::Change, bool)> {
        let mut decision = None;
        let mut from = 0.;
        let mut shift = 0.;
        let slice = |ui: &egui::Ui, from: f32, to: f32, shift: f32| {
            if to <= from {
                return;
            }
            let target = Rect::from_min_max(
                pos2(paper.left(), paper.top() + from + shift),
                pos2(paper.right(), paper.top() + to + shift),
            );
            ui.painter().image(
                texture,
                target,
                Rect::from_min_max(
                    pos2(0., from / paper.height()),
                    pos2(1., to / paper.height()),
                ),
                Color32::WHITE,
            );
        };
        for inset in &self.insets {
            slice(ui, from, inset.at, shift);
            let top = paper.top() + inset.at + shift;
            let band =
                Rect::from_min_size(pos2(paper.left(), top), vec2(paper.width(), inset.height));
            if ui.is_rect_visible(band) {
                let mark = inset.mark;
                let c = &mark.change;
                ui.interact(
                    band,
                    ui.id().with(("original", &c.id)),
                    egui::Sense::click_and_drag(),
                );
                ui.painter()
                    .rect_filled(band, 0., Color32::from_rgb(252, 249, 249));
                let x = paper.left() + inset.left;
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .id_salt(&c.id)
                        .max_rect(Rect::from_min_max(
                            pos2(x, top + 2.),
                            pos2(paper.right() - 4., top + DECISION_HEIGHT - 2.),
                        ))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    |ui| {
                        ui.colored_label(
                            if c.old.is_empty() { GREEN } else { RED },
                            if c.old.is_empty() {
                                Text::Added.get()
                            } else if c.new.is_empty() {
                                Text::Deleted.get()
                            } else if inset.first {
                                Text::Original.get()
                            } else {
                                Text::Continued.get()
                            },
                        );
                        let valid = !e.composing && !e.conflict && !e.pending && !e.dirty();
                        if let Some(accept) = crate::app::review::decisions(ui, valid) {
                            decision = Some((c.clone(), accept));
                        }
                    },
                );
                let mut y = top + DECISION_HEIGHT;
                if let Some(g) = &inset.fallback {
                    ui.painter().galley(pos2(x, y), g.clone(), RED);
                }
                if inset.first
                    && inset.fallback.is_none()
                    && let Some(original) = &doc.original
                {
                    for old in &mark.old {
                        let [l, t, r, b] = old.bounds;
                        let size = vec2((r - l) * self.scale, (b - t) * self.scale);
                        let target =
                            Rect::from_min_size(pos2(x.min(paper.right() - size.x), y), size);
                        if let Some(tex) = doc.original_texture(old.page) {
                            let [w, h] = original.pages[old.page].size;
                            ui.painter().image(
                                tex.id(),
                                target,
                                Rect::from_min_max(pos2(l / w, t / h), pos2(r / w, b / h)),
                                Color32::WHITE,
                            );
                        } else {
                            ui.painter().text(
                                target.left_top(),
                                egui::Align2::LEFT_TOP,
                                Text::DrawingOriginal.get(),
                                egui::FontId::proportional(12.),
                                RED,
                            );
                        }
                        ui.painter().rect_filled(
                            target,
                            0.,
                            Color32::from_rgba_unmultiplied(190, 82, 83, 22),
                        );
                        for word in &old.emphasis {
                            let origin = target.min - vec2(l, t) * self.scale;
                            ui.painter().rect_filled(
                                bounds(origin, self.scale, *word),
                                1.,
                                Color32::from_rgba_unmultiplied(175, 63, 68, 64),
                            );
                        }
                        y += size.y + 4.;
                    }
                }
            }
            from = inset.at;
            shift += inset.height;
        }
        slice(ui, from, paper.height(), shift);
        for inset in &self.insets {
            let mark = inset.mark;
            if mark.change.new.is_empty() {
                continue;
            }
            let p = mark.new.iter().find(|p| p.page == self.page).unwrap();
            // Split a tint at other review insets too (two columns can share a baseline).
            let mut t = p.bounds[1];
            for end in self
                .insets
                .iter()
                .map(|i| i.at / self.scale)
                .filter(|&y| y > p.bounds[1] && y < p.bounds[3])
                .chain(std::iter::once(p.bounds[3]))
            {
                let rect = bounds(
                    self.paper_at(paper, t).min,
                    self.scale,
                    [p.bounds[0], t, p.bounds[2], end],
                );
                ui.painter().rect_filled(
                    rect,
                    1.,
                    Color32::from_rgba_unmultiplied(74, 158, 107, 26),
                );
                ui.painter().vline(
                    rect.left() - 3.,
                    rect.y_range(),
                    egui::Stroke::new(2.0_f32, GREEN),
                );
                t = end;
            }
            for w in &p.emphasis {
                ui.painter().rect_filled(
                    bounds(self.paper_at(paper, w[1]).min, self.scale, *w),
                    1.,
                    Color32::from_rgba_unmultiplied(44, 145, 75, 65),
                );
            }
        }
        decision
    }
}
fn bounds(origin: Pos2, scale: f32, b: [f32; 4]) -> Rect {
    Rect::from_min_max(
        origin + vec2(b[0], b[1]) * scale,
        origin + vec2(b[2], b[3]) * scale,
    )
}

pub(super) fn unplaced_changes(
    ui: &mut egui::Ui,
    e: &mut Editor,
    view: &mut View,
) -> anyhow::Result<bool> {
    let mut jump = None;
    let mut decision = None;
    for c in &e.revisions.pending {
        let unplaced = e
            .edition
            .as_ref()
            .and_then(|d| d.review_marks.iter().find(|m| &m.change == c))
            .map_or(!e.pending, |m| m.new.is_empty());
        if !unplaced {
            continue;
        }
        ui.push_id(&c.id, |ui| {
            ui.collapsing(i18n::revision(c.file.display()), |ui| {
                if !c.old.is_empty() {
                    ui.monospace(format!("− {}", c.old.trim_end()));
                }
                if !c.new.is_empty() {
                    ui.monospace(format!("+ {}", c.new.trim_end()));
                }
                if let Some(accept) =
                    crate::app::review::decisions(ui, !e.composing && !e.conflict && !e.dirty())
                {
                    decision = Some((c.clone(), accept));
                }
                if ui.button(Text::ViewSource.get()).clicked() {
                    jump = Some(c.clone());
                }
            })
        });
    }
    if let Some((c, accept)) = decision {
        e.decide(&c, accept)?;
        return Ok(true);
    }
    if let Some(c) = jump {
        e.flush()?;
        e.block = None;
        e.switch(&c.file)?;
        e.jump = e
            .revisions
            .spans(&e.file, &e.accepted_text)
            .into_iter()
            .find(|(ch, _)| ch.id == c.id)
            .map(|(_, r)| r);
        *view = View::Split;
        return Ok(true);
    }
    Ok(false)
}
