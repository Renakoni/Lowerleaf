use crate::i18n::Text;
use crate::{app::editing, tex};
use crate::{
    editor::Editor,
    typeset::{
        Edition,
        mapping::{self, Page, Word},
    },
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Color32, Pos2, Rect, Ui};
use std::{ops::Range, path::PathBuf};

// Positions refer to PDF text, independent of the zoom and of editable TeX ranges.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Stop {
    page: usize,
    word: usize,
    character: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Selection {
    anchor: Stop,
    end: Stop,
    dragging: bool,
    started: bool,
}

fn stops(page: &Page, word: &Word) -> Vec<f32> {
    let [l, _, r, _] = word.bounds;
    let count = mapping::printed(&word.text).chars().count();
    if let Some(points) = page.paint.get().and_then(|p| p.glyphs(word.bounds))
        && points.len() == count
        && points.windows(2).all(|p| p[0][0] < p[1][0])
    {
        return points.iter().map(|p| p[0]).chain([r]).collect();
    }
    (0..=count)
        .map(|i| l + (r - l) * i as f32 / count.max(1) as f32)
        .collect()
}

impl Selection {
    pub(super) fn update(
        ui: &mut Ui,
        id: egui::Id,
        doc: &Edition,
        e: &mut Editor,
        page_at: impl Fn(f32) -> usize,
        bounds: impl Fn(usize, [f32; 4]) -> Rect,
    ) -> Option<Self> {
        let id = id.with(("selection", &doc.pdf));
        let mut current = ui.data_mut(|d| {
            let current = d.get_temp::<Self>(id);
            d.remove::<Self>(id);
            current
        });
        let (pressed, down, released, pos, drag) = ui.input(|i| {
            let p = &i.pointer;
            (
                p.primary_pressed(),
                p.primary_down(),
                p.primary_released(),
                p.interact_pos(),
                p.is_decidedly_dragging(),
            )
        });
        if current.is_some_and(|s| !s.dragging && e.paper_selection.is_none()) {
            current = None;
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape))
            || (!pressed && !e.paper_cursor && !current.is_some_and(|s| s.dragging))
        {
            e.paper_selection = None;
            return None;
        }
        let pressed = pressed && ui.rect_contains_pointer(ui.clip_rect());
        if pressed {
            e.paper_selection = None;
            current = None;
            if e.block.is_some()
                || e.composing
                || e.inline
                    .as_ref()
                    .is_some_and(|v| v.composing || v.text != v.proof_text || v.text != v.printed)
            {
                return None;
            }
        }
        let hit = |pos: Pos2| -> Option<Stop> {
            let n = page_at(pos.y);
            let page = &doc.pages[n];
            let (i, word) = page.words.iter().enumerate().min_by(|(_, a), (_, b)| {
                let distance = |w: &Word| {
                    let r = bounds(n, w.bounds);
                    let d = pos - r.clamp(pos);
                    d.x.abs() + 8. * d.y.abs()
                };
                distance(a).total_cmp(&distance(b))
            })?;
            let r = bounds(n, word.bounds);
            if pressed && !r.expand2(egui::vec2(9., 2.)).contains(pos) {
                return None;
            }
            let [l, _, right, _] = word.bounds;
            let x = l + (pos.x - r.left()) * (right - l) / r.width().max(0.01);
            let character = stops(page, word)
                .windows(2)
                .take_while(|pair| x > (pair[0] + pair[1]) * 0.5)
                .count();
            Some(Stop {
                page: n,
                word: i,
                character,
            })
        };
        if pressed {
            let anchor = hit(pos?)?;
            current = Some(Self {
                anchor,
                end: anchor,
                dragging: true,
                started: false,
            });
        }
        let mut selection = current?;
        if selection.dragging {
            if (drag || selection.started)
                && let Some(p) = pos
            {
                if !selection.started {
                    selection.started = true;
                    // Only the canvas should receive commands for a drag selection.
                    e.inline = None;
                    e.paper_cursor = true;
                    ui.memory_mut(|m| {
                        if let Some(id) = m.focused() {
                            m.surrender_focus(id);
                        }
                    });
                }
                let clip = ui.clip_rect();
                if let Some(end) = hit(clip.clamp(p)) {
                    selection.end = end;
                }
                if down {
                    let dy = (clip.top() + 12. - p.y).max(0.) - (p.y - clip.bottom() + 12.).max(0.);
                    if dy != 0. {
                        ui.scroll_with_delta(egui::vec2(0., dy.clamp(-24., 24.)));
                        ui.ctx().request_repaint();
                    }
                }
            }
            if released || !down {
                if !selection.started || selection.anchor == selection.end {
                    return None;
                }
                selection.dragging = false;
                e.paper_selection = Some(selection.text(doc));
            }
        }
        if let Some(text) = &e.paper_selection
            && !ui.ctx().wants_keyboard_input()
            && ui.input(|i| {
                i.events.iter().any(|ev| matches!(ev, egui::Event::Copy))
                    || i.modifiers.command && i.key_pressed(egui::Key::C)
            })
        {
            ui.ctx().copy_text(text.clone());
        }
        ui.data_mut(|d| d.insert_temp(id, selection));
        selection.started.then_some(selection)
    }

    fn each(&self, n: usize, page: &Page, mut f: impl FnMut(usize, &Word, Range<usize>)) {
        let (a, b) = (self.anchor.min(self.end), self.anchor.max(self.end));
        if n < a.page || n > b.page {
            return;
        }
        let start = if n == a.page { a.word } else { 0 };
        let end = if n == b.page {
            b.word + 1
        } else {
            page.words.len()
        };
        for i in start..end {
            let w = &page.words[i];
            let l = if n == a.page && i == a.word {
                a.character
            } else {
                0
            };
            let r = if n == b.page && i == b.word {
                b.character
            } else {
                mapping::printed(&w.text).chars().count()
            };
            if l < r {
                f(i, w, l..r);
            }
        }
    }

    // Verify the two SyncTeX anchors AND the intervening printed text. Never
    // delete an unseen source command just because both ends are editable.
    fn source(&self, doc: &Edition) -> Result<(PathBuf, Range<usize>)> {
        let (a, b) = (self.anchor.min(self.end), self.anchor.max(self.end));
        let mut pieces = Vec::new();
        for n in a.page..=b.page {
            let page = &doc.pages[n];
            self.each(n, page, |i, w, r| {
                let folio = (w.bounds[1] > page.size[1] * 0.86
                    || w.bounds[3] < page.size[1] * 0.12)
                    && w.text == (n + 1).to_string();
                if folio && n != b.page && (n, i) != (a.page, a.word) {
                    return;
                }
                pieces.push((n, i, r));
            });
        }
        let first = pieces.first().context(Text::NoSelection.get())?;
        let last = pieces.last().unwrap();
        let anchor = |(page, i, r): &(usize, usize, Range<usize>), end: bool| -> Result<_> {
            let hit = doc.hit(*page, *i)?;
            let bytes = hit.range.context(Text::SelectionBoundary.get())?;
            let raw = &doc.inputs.texts[&hit.file][bytes.clone()];
            let printed = mapping::printed(&doc.pages[*page].words[*i].text);
            let (visible, offsets) = tex::prose_projection(raw);
            ensure!(
                printed == visible || printed.strip_suffix(['-', '‐']) == Some(&visible),
                Text::UnknownHyphen.get()
            );
            let pos = if end { r.end } else { r.start };
            let offset = offsets[pos.min(offsets.len() - 1)];
            Ok((hit.file, bytes.start + offset))
        };
        let (file, start) = anchor(first, false)?;
        let (other, end) = anchor(last, true)?;
        ensure!(file == other && start < end, Text::SelectContinuous.get());
        let raw = &doc.inputs.texts[&file][start..end];
        let mut printed = Vec::new();
        for (n, i, r) in pieces {
            let w = &doc.pages[n].words[i];
            let s = mapping::printed(&w.text);
            let part: String = s.chars().skip(r.start).take(r.len()).collect();
            let line_end = doc.pages[n]
                .words
                .get(i + 1)
                .is_none_or(|next| (next.block, next.row) != (w.block, w.row));
            printed.push((part, line_end));
        }
        ensure!(matches_prose(raw, &printed), Text::ComplexSelection.get());
        Ok((file, start..end))
    }

    fn text(&self, doc: &Edition) -> String {
        let mut text = String::new();
        for n in self.anchor.page.min(self.end.page)..=self.anchor.page.max(self.end.page) {
            let mut last = None;
            self.each(n, &doc.pages[n], |_, w, range| {
                if !text.is_empty() {
                    match last {
                        Some((block, row, right)) if (block, row) == (w.block, w.row) => {
                            if w.bounds[0] - right > (w.bounds[3] - w.bounds[1]) * 0.1 {
                                text.push(' ');
                            }
                        }
                        _ => text.push('\n'),
                    }
                }
                last = Some((w.block, w.row, w.bounds[2]));
                text.extend(
                    mapping::printed(&w.text)
                        .chars()
                        .skip(range.start)
                        .take(range.len()),
                );
            });
        }
        text
    }

    pub(super) fn paint(&self, ui: &Ui, n: usize, page: &Page, bounds: impl Fn([f32; 4]) -> Rect) {
        let mut line = None;
        let draw = |rect| {
            ui.painter()
                .rect_filled(rect, 0., Color32::from_rgba_unmultiplied(55, 150, 234, 76));
        };
        self.each(n, page, |_, w, range| {
            let mut b = w.bounds;
            if range.start != 0 || range.end != mapping::printed(&w.text).chars().count() {
                let edges = stops(page, w);
                b[0] = edges[range.start];
                b[2] = edges[range.end];
            }
            let mut rect = bounds(b);
            if let Some((block, row, prior)) = line {
                if (block, row) == (w.block, w.row) {
                    rect = rect.union(prior);
                } else {
                    draw(prior);
                }
            }
            line = Some((w.block, w.row, rect));
        });
        if let Some((_, _, r)) = line {
            draw(r);
        }
    }
}

fn matches_prose(raw: &str, words: &[(String, bool)]) -> bool {
    if tex::tokens(raw).any(|(_, s, _)| {
        if let Some(escape) = s.strip_prefix('\\') {
            !matches!(escape, "%" | "#" | "&" | "_" | "{" | "}" | "$")
        } else {
            s.contains(['{', '}', '$', '%', '&', '#', '_', '^'])
        }
    }) {
        return false;
    }
    let plain = tex::prose_projection(raw)
        .0
        .replace("---", "—")
        .replace("--", "–")
        .replace("''", "”")
        .replace("``", "“")
        .replace('\'', "’");
    let compact: String = plain
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '~')
        .collect();
    let mut rest = compact.as_str();
    for (word, last) in words {
        if let Some(t) = rest.strip_prefix(word) {
            rest = t;
        } else if *last
            && let Some(part) = word.strip_suffix(['-', '‐'])
            && let Some(t) = rest.strip_prefix(part)
        {
            rest = t;
        } else {
            return false;
        }
    }
    rest.is_empty()
}

#[derive(Clone)]
struct Typing {
    file: PathBuf,
    expected: String,
    span: Range<usize>,
    text: String,
    pos: Pos2,
}

pub(super) fn edit(
    ui: &mut Ui,
    id: egui::Id,
    e: &mut Editor,
    doc: &Edition,
    selection: Option<Selection>,
    bounds: impl Fn(usize, [f32; 4]) -> Rect,
) -> Result<()> {
    use egui::{Event, ImeEvent, Key};
    let id = id.with("replace-text");
    let prior = ui.data_mut(|d| {
        let old = d.get_temp::<Typing>(id);
        d.remove::<Typing>(id);
        old
    });
    if let Some(mut t) = prior
        && t.file == e.file
        && e.paper_cursor
        && t.expected == e.draft
        && !e.conflict
        && !ui.input(|i| {
            i.pointer.primary_pressed() || i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter)
        })
    {
        if super::paste::in_field(ui.ctx(), e, id, |_| {
            let selection = egui::TextEdit::load_state(ui.ctx(), id)
                .and_then(|s| s.cursor.char_range())
                .context(Text::PickLocation.get())?;
            let [a, b] = selection.sorted_cursors();
            let offset = |i| {
                t.span.start + mapping::escape_text(&t.text[..tex::byte_index(&t.text, i)]).len()
            };
            Ok(offset(a.index)..offset(b.index))
        })? {
            return Ok(());
        }
        let width = ui.clip_rect().width().min(360.);
        let rect = Rect::from_min_size(t.pos, egui::vec2(width, 24.));
        let response = ui.put(
            rect,
            egui::TextEdit::singleline(&mut t.text)
                .id(id)
                .desired_width(width),
        );
        if response.changed() {
            let insert = mapping::escape_text(&t.text);
            e.draft.replace_range(t.span.clone(), &insert);
            t.span.end = t.span.start + insert.len();
            t.expected.clone_from(&e.draft);
            e.edited(true);
            e.paper_splice = true;
        }
        if response.has_focus() {
            ui.data_mut(|d| d.insert_temp(id, t));
        }
        return Ok(());
    }
    let Some(s) = selection.filter(|s| !s.dragging) else {
        return Ok(());
    };
    if e.paper_selection.is_none()
        || ui.ctx().wants_keyboard_input()
        || !e.paper_cursor
        || e.composing
        || ui.memory(|m| m.top_modal_layer().is_some())
    {
        return Ok(());
    }
    let mut cut = false;
    let mut replace = None;
    let mut typed = String::new();
    ui.input(|i| {
        for event in &i.events {
            match event {
                Event::Paste(t) if !t.is_empty() => replace = Some(t.clone()),
                Event::Cut => {
                    cut = true;
                    replace = Some(String::new());
                }
                Event::Key {
                    key: Key::Backspace | Key::Delete,
                    pressed: true,
                    ..
                } => replace = Some(String::new()),
                Event::Text(t) | Event::Ime(ImeEvent::Commit(t)) => typed.push_str(t),
                _ => {}
            }
        }
    });
    let typing = replace.is_none() && !typed.is_empty();
    if !typing && replace.is_none() {
        return Ok(());
    }
    ensure!(
        e.paper_matches_source()
            && !e.dirty()
            && !e.conflict
            && e.error.is_none()
            && e.current_inputs()? == *doc.inputs,
        Text::PdfOutdated.get()
    );
    let (file, span) = s.source(doc)?;
    e.switch(&file)?;
    ensure!(
        doc.inputs.texts.get(&file) == Some(&e.draft),
        Text::SelectAgain.get()
    );
    if cut {
        ui.ctx().copy_text(e.paper_selection.clone().unwrap());
    }
    let insert = super::paste::prose(replace.as_deref().unwrap_or(&typed), &e.draft);
    let start = span.start;
    editing::replace(ui.ctx(), e, span, &insert, true);
    if typing {
        let a = s.anchor.min(s.end);
        let rect = bounds(a.page, doc.pages[a.page].words[a.word].bounds);
        let clip = ui.clip_rect();
        let pos = egui::pos2(
            rect.left()
                .clamp(clip.left(), (clip.right() - 360.).max(clip.left())),
            rect.top()
                .clamp(clip.top(), (clip.bottom() - 24.).max(clip.top())),
        );
        let mut state = egui::text_edit::TextEditState::default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(typed.chars().count()),
            )));
        state.store(ui.ctx(), id);
        ui.memory_mut(|m| m.request_focus(id));
        ui.data_mut(|d| {
            d.insert_temp(
                id,
                Typing {
                    file,
                    expected: e.draft.clone(),
                    span: start..start + insert.len(),
                    text: typed,
                    pos,
                },
            )
        });
    }
    ui.ctx().request_repaint();
    Ok(())
}

#[test]
fn selection_requires_contiguous_visible_prose() {
    let words = vec![
        ("A".into(), false),
        ("test-".into(), true),
        ("ing".into(), false),
    ];
    assert!(matches_prose("A\r\n\r\ntesting", &words));
    assert!(!matches_prose("A hidden testing", &words));
    assert!(!matches_prose("A \\label{x}testing", &words));
    assert!(!matches_prose("A $x$ testing", &words));
    assert!(!matches_prose("A % note\ntesting", &words));
}

#[test]
#[ignore]
fn sample_across_pages_and_paragraphs() -> Result<()> {
    let (_, e, _) = super::tests::sample()?;
    let doc = e.edition.as_ref().unwrap();
    let find = |page: usize, text: &str| {
        doc.pages[page]
            .words
            .iter()
            .position(|w| w.text == text)
            .unwrap()
    };
    let s = Selection {
        anchor: Stop {
            page: 2,
            word: find(2, "Expert-based"),
            character: 0,
        },
        end: Stop {
            page: 3,
            word: find(3, "patterns."),
            character: 9,
        },
        dragging: false,
        started: true,
    };
    let (file, r) = s.source(doc)?;
    let src = &doc.inputs.texts[&file];
    let expected = &src[src.find("Expert-based modeling is well suited").unwrap()
        ..src
            .find("deformation-sensitive structural patterns.")
            .unwrap()
            + "deformation-sensitive structural patterns.".len()];
    assert_eq!(&src[r], expected);
    let crossing = Selection {
        end: Stop {
            page: 3,
            word: find(3, "study,"),
            character: 5,
        },
        ..s
    };
    assert!(crossing.source(doc).is_err());
    Ok(())
}
