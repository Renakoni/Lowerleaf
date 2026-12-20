use crate::i18n::Text;
use eframe::egui::{self, Galley, Key, Modifiers, Ui};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Default, Clone)]
pub(super) struct Folds {
    // One-based line of the header -> last hidden line.
    spans: BTreeMap<usize, usize>,
    closed: BTreeSet<usize>,
    source: Arc<str>,
}

fn spans(source: &str) -> BTreeMap<usize, usize> {
    let mut result = BTreeMap::new();
    let mut headings = Vec::new();
    let mut envs = Vec::new();
    let mut close = |headings: &mut Vec<(usize, usize)>, level, n: usize| {
        while headings.last().is_some_and(|&(l, _)| l >= level) {
            let (_, start) = headings.pop().unwrap();
            if n > start + 1 {
                result.insert(start, n - 1);
            }
        }
    };
    let mut environments = Vec::new();
    for (idx, raw) in source.lines().enumerate() {
        let n = idx + 1;
        let line = raw.trim_start();
        if let Some(tail) = line.strip_prefix(r"\end{")
            && let Some((name, _)) = tail.split_once('}')
        {
            if name == "document" {
                close(&mut headings, 0, n);
            }
            if envs.last().is_some_and(|&(e, _)| e == name) {
                let (_, start) = envs.pop().unwrap();
                if n > start + 1 {
                    environments.push((start, n - 1));
                }
            }
            continue;
        }
        if envs.last().is_some_and(|&(name, _)| {
            matches!(name, "verbatim" | "verbatim*" | "lstlisting" | "minted")
        }) {
            continue;
        }
        if let Some(tail) = line.strip_prefix(r"\begin{")
            && let Some((name, rest)) = tail.split_once('}')
        {
            if name != "document" && !rest.contains(r"\end{") {
                envs.push((name, n));
            }
        } else if let Some(cmd) = line.strip_prefix('\\')
            && let Some(level) = [
                "part",
                "chapter",
                "section",
                "subsection",
                "subsubsection",
                "paragraph",
                "subparagraph",
            ]
            .iter()
            .position(|&k| {
                cmd.strip_prefix(k).is_some_and(|s| {
                    s.trim_start_matches('*')
                        .trim_start()
                        .starts_with(['{', '['])
                })
            })
        {
            close(&mut headings, level, n);
            headings.push((level, n));
        }
    }
    close(&mut headings, 0, source.lines().count() + 1);
    result.extend(environments);
    result
}

impl Folds {
    pub(super) fn load(
        ui: &Ui,
        id: egui::Id,
        source: &str,
        jump: Option<&std::ops::Range<usize>>,
    ) -> Self {
        let mut f = ui
            .data_mut(|d| d.remove_temp::<Self>(id.with("folds")))
            .unwrap_or_default();
        if f.source.as_ref() != source {
            let old = f.spans;
            f.spans = spans(source);
            f.closed.retain(|n| {
                old.get(n) == f.spans.get(n)
                    && f.spans.contains_key(n)
                    && f.source.lines().nth(n - 1) == source.lines().nth(n - 1)
            });
            f.source = source.into();
        }
        if let Some(r) = jump {
            let first = source[..r.start].matches('\n').count() + 1;
            let last = first + source[r.clone()].matches('\n').count();
            f.closed.retain(|&n| n >= last || f.spans[&n] < first);
        }
        if ui.memory(|m| m.has_focus(id)) {
            let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            let at = state.cursor.char_range().map_or(0, |r| r.primary.index);
            let mods = Modifiers::ALT.plus(Modifiers::SHIFT);
            if ui.input_mut(|i| i.consume_key(mods, Key::Num0)) {
                f.closed.clear();
            } else if ui.input_mut(|i| i.consume_key(mods, Key::Num1)) {
                f.closed = f.spans.keys().copied().collect();
            } else if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F2)) {
                let line = 1 + source.chars().take(at).filter(|&c| c == '\n').count();
                if let Some((&start, _)) =
                    f.spans.range(..=line).rev().find(|(_, end)| **end >= line)
                {
                    f.toggle(start);
                }
            } else {
                return f;
            }
            let current = source.chars().take(at).filter(|&c| c == '\n').count() + 1;
            if let Some(&n) = f
                .closed
                .iter()
                .find(|&&n| n < current && f.spans[&n] >= current)
            {
                let start = source
                    .split_inclusive('\n')
                    .take(n - 1)
                    .map(|s| s.chars().count())
                    .sum();
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(
                        egui::text::CCursor::new(start),
                    )));
                state.store(ui.ctx(), id);
            }
        }
        f
    }
    fn toggle(&mut self, n: usize) {
        if !self.closed.remove(&n) {
            self.closed.insert(n);
        }
    }
    // Keep every glyph index, including hard newlines, in the editor buffer.
    pub(super) fn layout(&self, mut g: Arc<Galley>, source: &str) -> Arc<Galley> {
        if self.closed.is_empty() || self.source.as_ref() != source {
            return g;
        }
        let mut n = 1;
        let mut end = 0;
        let mut shift = 0.;
        let galley = Arc::make_mut(&mut g);
        for row in &mut galley.rows {
            row.pos.y -= shift;
            if n <= end {
                shift += row.size.y;
                let line = Arc::make_mut(&mut row.row);
                line.visuals = Default::default();
                line.size.y = 0.;
            }
            if row.ends_with_newline {
                if self.closed.contains(&n) {
                    end = end.max(self.spans[&n]);
                }
                n += 1;
            }
        }
        galley.rect.max.y -= shift;
        galley.mesh_bounds.max.y -= shift;
        g
    }
    pub(super) fn gutter(mut self, ui: &Ui, out: &egui::text_edit::TextEditOutput, left: f32) {
        let id = out.response.id;
        let mut n = 1;
        let mut first = true;
        let mut offset = 0;
        let cursor = out.state.cursor.char_range().map(|c| c.primary.index);
        for row in &out.galley.rows {
            let y = out.galley_pos.y + row.rect().center().y;
            if first
                && row.size.y > 0.
                && self.spans.contains_key(&n)
                && ui.clip_rect().expand(10.).y_range().contains(y)
            {
                let center = egui::pos2(left + 6., y);
                let rect = egui::Rect::from_center_size(center, egui::vec2(14., row.size.y));
                let response = ui
                    .interact(rect, id.with(("fold", n)), egui::Sense::click())
                    .on_hover_text(Text::ToggleFold.get());
                let closed = self.closed.contains(&n);
                let ink = if response.hovered() || closed {
                    egui::Color32::WHITE
                } else {
                    egui::Color32::GRAY
                };
                let p = |x, y| center + egui::vec2(x, y);
                let points = if closed {
                    vec![p(-2., -4.), p(2., 0.), p(-2., 4.)]
                } else {
                    vec![p(-4., -2.), p(0., 2.), p(4., -2.)]
                };
                ui.painter().line(points, (1.4, ink));
                if response.clicked() {
                    self.toggle(n);
                    let mut state = out.state.clone();
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(
                            egui::text::CCursor::new(offset),
                        )));
                    state.store(ui.ctx(), id);
                    out.response.request_focus();
                    ui.ctx().request_repaint();
                }
            }
            let next = offset + row.char_count_including_newline();
            if row.size.y == 0.
                && out.response.has_focus()
                && cursor.is_some_and(|c| (offset..next).contains(&c))
            {
                self.closed
                    .retain(|&start| n <= start || n > self.spans[&start]);
                ui.ctx().request_repaint();
            }
            offset = next;
            first = row.ends_with_newline;
            n += usize::from(first);
        }
        ui.data_mut(|d| d.insert_temp(id.with("folds"), self));
    }
}

#[test]
fn nested_sections_and_environments() {
    let s = "\\section{One}\na\n\\begin{itemize}\nb\n\\end{itemize}\n\\subsection*{S}\nc\n\\section{Next}\nd\n\\end{document}";
    assert_eq!(spans(s), BTreeMap::from([(1, 7), (3, 4), (6, 7), (8, 9)]));
}

#[test]
fn folding_keeps_cursor_offsets_and_opens_only_the_requested_section() {
    let ctx = egui::Context::default();
    let _ = ctx.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let s = "\\section{First}\nline\n\\section{Second}\nother\n";
            let id = ui.id();
            let mut f = Folds::load(ui, id, s, None);
            f.closed.extend([1, 3]);
            let g = ui.fonts(|fonts| {
                fonts.layout_no_wrap(s.into(), egui::FontId::monospace(14.), egui::Color32::WHITE)
            });
            let hidden = f.layout(g.clone(), s);
            assert!(hidden.rect.height() < g.rect.height());
            assert_eq!(hidden.end().index, g.end().index);
            assert_eq!(hidden.rows[1].size.y, 0.);
            ui.data_mut(|d| d.insert_temp(id.with("folds"), f));
            let r = s.find("other").unwrap();
            let opened = Folds::load(ui, id, s, Some(&(r..r + 5)));
            assert_eq!(opened.closed, BTreeSet::from([1]));
        });
    });
}
