mod folds;
mod layout;
mod pairs;
mod typst;

use super::{review::DECISION_HEIGHT, theme};
use crate::i18n::Text;
use crate::{
    app::editing::disk_offset, app::writing, editor::Editor, project::revisions::Change,
    tex::Format,
};
use eframe::egui::{self, Color32, FontId};

use std::{ops::Range, sync::Arc};

pub(super) fn sample(ui: &egui::Ui, text: &str, typst: bool) -> Arc<egui::Galley> {
    layout::cached(ui, text, ui.available_width(), typst)
}

pub(super) fn line_height(size: f32) -> f32 {
    (size * 1.48).round()
}

fn code(font: FontId, color: Color32) -> egui::TextFormat {
    egui::TextFormat {
        line_height: Some(line_height(font.size)),
        ..egui::TextFormat::simple(font, color)
    }
}

fn syntax(ui: &egui::Ui, text: &str, width: f32) -> egui::text::LayoutJob {
    let colors = theme::colors(ui);
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    let mut pos = 0;
    while pos < text.len() {
        let rest = &text[pos..];
        let c = rest.chars().next().unwrap();
        let (len, color) = match c {
            '%' => (rest.find('\n').unwrap_or(rest.len()), colors.comment),
            '\\' => {
                let n = rest[1..]
                    .bytes()
                    .take_while(|b| b.is_ascii_alphabetic() || *b == b'@')
                    .count();
                (
                    1 + if n == 0 {
                        rest[1..].chars().next().map_or(0, char::len_utf8)
                    } else {
                        n
                    },
                    colors.command,
                )
            }
            '{' | '}' | '[' | ']' | '$' | '&' | '#' => (1, colors.punctuation),
            '@' => (
                1 + rest[1..]
                    .bytes()
                    .take_while(u8::is_ascii_alphabetic)
                    .count(),
                colors.reference,
            ),
            _ => (
                rest.find(['%', '\\', '{', '}', '[', ']', '$', '&', '#', '@'])
                    .unwrap_or(rest.len()),
                colors.ink,
            ),
        };
        job.append(
            &rest[..len],
            0.,
            code(egui::TextStyle::Monospace.resolve(ui.style()), color),
        );
        pos += len;
    }
    if text.is_empty() {
        job.append(
            "",
            0.,
            code(egui::TextStyle::Monospace.resolve(ui.style()), colors.ink),
        );
    }
    job
}

struct Placed {
    index: usize,
    top: f32,
    old: Option<Arc<egui::Galley>>,
    rows: Range<usize>,
}

fn tint(job: &mut egui::text::LayoutJob, spans: &[Range<usize>], color: Color32) {
    let mut next = 0;
    for section in std::mem::take(&mut job.sections) {
        if section.byte_range.is_empty() {
            job.sections.push(section);
            continue;
        }
        let mut at = section.byte_range.start;
        while at < section.byte_range.end {
            while next < spans.len() && spans[next].end <= at {
                next += 1;
            }
            let mut part = section.clone();
            let end = match spans.get(next) {
                Some(r) if r.start <= at => {
                    part.format.background = color;
                    r.end.min(section.byte_range.end)
                }
                Some(r) => r.start.min(section.byte_range.end),
                None => section.byte_range.end,
            };
            part.byte_range = at..end;
            job.sections.push(part);
            at = end;
        }
    }
}

// Keep the TextEdit's character stream intact. Read-only rows and their controls occupy
// gaps in the galley, so selection, IME, undo and source offsets still address the draft.
fn review_layout(
    ui: &egui::Ui,
    text: &str,
    width: f32,
    base: &str,
    hunks: &[(Change, Range<usize>)],
    placed: &mut Vec<Placed>,
) -> Arc<egui::Galley> {
    let colors = theme::colors(ui);
    placed.clear();
    if hunks.is_empty() {
        return layout::layout(ui, text, width);
    }
    let mut job = syntax(ui, text, width);
    let (before, after) = crate::typeset::mapping::changed_bytes(base, text);
    let shift = |p: usize| p - before.len() + after.len();
    let mut highlights = Vec::new();
    let mut bands = Vec::new();
    for (i, (c, r)) in hunks.iter().enumerate() {
        let r = if base == text || r.end <= before.start {
            r.clone()
        } else if r.start >= before.end {
            shift(r.start)..shift(r.end)
        } else {
            r.start.min(after.start)..(if r.end >= before.end {
                shift(r.end)
            } else {
                after.end
            })
        };
        let Some(proposed) = text.get(r.clone()) else {
            continue;
        };
        if bands.last().is_some_and(|(_, end, _)| *end > r.start) {
            continue;
        }
        let old = c.old.replace("\r\n", "\n");
        let [removed, added] = crate::project::revisions::word_changes(&old, proposed);
        highlights.extend(
            added
                .into_iter()
                .map(|v| r.start + v.start..r.start + v.end),
        );
        let old = (!old.is_empty()).then(|| {
            let mut job = syntax(ui, old.trim_end_matches('\n'), width);
            tint(
                &mut job,
                &removed,
                colors.removed.lerp_to_gamma(colors.danger, 0.15),
            );
            ui.fonts(|f| f.layout_job(job))
        });
        bands.push((r.start, r.end, i));
        placed.push(Placed {
            index: i,
            top: 0.,
            old,
            rows: 0..0,
        });
    }
    tint(
        &mut job,
        &highlights,
        colors.added.lerp_to_gamma(colors.green, 0.15),
    );
    let mut galley = ui.fonts(|f| f.layout_job(job));
    let g = Arc::make_mut(&mut galley);
    let mut byte = 0;
    let mut starts = Vec::with_capacity(g.rows.len());
    for row in &g.rows {
        starts.push(byte);
        byte += row.glyphs.iter().map(|v| v.chr.len_utf8()).sum::<usize>()
            + usize::from(row.ends_with_newline);
    }
    let mut gaps = vec![0.; g.rows.len() + 1];
    for ((start, end, _), p) in bands.into_iter().zip(&mut *placed) {
        let row = if start == text.len() && start > 0 && !text.ends_with('\n') {
            g.rows.len()
        } else {
            starts.partition_point(|v| *v <= start).saturating_sub(1)
        };
        let last = if start == end {
            row
        } else {
            starts.partition_point(|v| *v < end)
        };
        p.rows = row..last;
        p.top = g.rows.get(row).map_or(g.rect.bottom(), |r| r.rect().top()) + gaps[row];
        gaps[row] += DECISION_HEIGHT + p.old.as_ref().map_or(0., |g| g.size().y + 4.);
    }
    let mut offset = 0.;
    let mut pi = 0;
    for (i, gap) in gaps.iter().enumerate() {
        while pi < placed.len() && placed[pi].rows.start == i {
            placed[pi].top += offset;
            pi += 1;
        }
        offset += gap;
        if offset == 0. {
            continue;
        }
        if let Some(row) = g.rows.get_mut(i) {
            row.pos.y += offset;
        }
    }
    g.rect.max.y += offset;
    g.mesh_bounds.max.y += offset;
    galley
}

fn changed_crlf(src: &mut String, before: &str, after: &str) {
    let (old, new) = crate::typeset::mapping::changed_bytes(before, after);
    let range = disk_offset(src, old.start)..disk_offset(src, old.end);
    src.replace_range(range, &after[new].replace('\n', "\r\n"));
}

pub fn pane(
    ui: &mut egui::Ui,
    e: &mut Editor,
    file: &std::path::Path,
    focus: bool,
    format: Option<Format>,
    prefs: &crate::app::preferences::Preferences,
    nav: &mut super::navigator::Navigator,
) -> Option<(usize, usize)> {
    let colors = theme::colors(ui);
    let mut position = None;
    let active = e.file == file;
    let search_jump = active && nav.local.show(ui, e);
    let notes = &mut nav.reviews;
    let source_click = active
        && ui.rect_contains_pointer(ui.max_rect())
        && ui.input(|i| i.pointer.primary_clicked());
    if source_click {
        if let Err(err) = e.apply() {
            e.status = err.to_string();
            return None;
        }
        e.block = None;
        e.paper_cursor = false;
    }
    ui.style_mut().text_styles.insert(
        egui::TextStyle::Monospace,
        FontId::monospace(prefs.font_size),
    );
    let mut decision = None;
    let (hunks, base) = if active && e.reviewing && !e.revisions.pending.is_empty() {
        let byte = |i: usize| e.base.get(..i).map(|s| s.len() - s.matches("\r\n").count());
        let hunks: Vec<_> = e
            .revisions
            .spans(&e.file, &e.accepted_text)
            .into_iter()
            .filter(|(c, r)| e.base.get(r.clone()) == Some(&c.new))
            .filter_map(|(c, r)| Some((c.clone(), byte(r.start)?..byte(r.end)?)))
            .collect();
        for c in e
            .revisions
            .pending
            .iter()
            .filter(|c| c.file == e.file && !hunks.iter().any(|(h, _)| h.id == c.id))
        {
            ui.push_id(&c.id, |ui| {
                egui::CollapsingHeader::new(Text::PendingSuggestions.get())
                    .default_open(e.selected_change.as_ref() == Some(&c.id))
                    .show(ui, |ui| {
                        ui.monospace(format!("− {}\n+ {}", c.old.trim_end(), c.new.trim_end()));
                        if let Some(accept) =
                            crate::app::review::decisions(ui, !e.composing && !e.conflict)
                        {
                            decision = Some((c.clone(), accept));
                        }
                    })
            });
        }
        (hunks, e.base.replace("\r\n", "\n"))
    } else {
        (Vec::new(), String::new())
    };
    egui::ScrollArea::vertical()
        .id_salt(("source-scroll", &e.root, file))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                let left = ui.cursor().left();
                let displayed = if active {
                    &e.draft
                } else if let Some(t) = e.inputs.as_ref().and_then(|v| v.texts.get(file)) {
                    t
                } else {
                    ui.weak(Text::Reading.get());
                    return;
                };
                let gutter = 14. + 8. * (displayed.lines().count().max(10).ilog10() + 1) as f32;
                let gutter = if active && !e.reviewing {
                    gutter + 18.
                } else {
                    gutter
                };
                if active || prefs.numbers || !hunks.is_empty() {
                    ui.add_space(gutter);
                }
                ui.vertical(|ui| {
                    let id = super::editing::source_id(e, file);
                    if !active {
                        // A selectable, immutable buffer makes the first press on the
                        // other pane land at the intended character on focus transfer.
                        let source = &e.inputs.as_ref().unwrap().texts[file];
                        let normalized;
                        let mut read_only = if source.contains("\r\n") {
                            normalized = source.replace("\r\n", "\n");
                            normalized.as_str()
                        } else {
                            source.as_str()
                        };
                        let mut layouter =
                            |ui: &egui::Ui, text: &dyn egui::TextBuffer, width: f32| {
                                if crate::project::is_typst(file) {
                                    typst::layout(ui, text.as_str(), width)
                                } else {
                                    layout::layout(ui, text.as_str(), width)
                                }
                            };
                        let out = egui::TextEdit::multiline(&mut read_only)
                            .id(id)
                            .frame(false)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .desired_rows(30)
                            .layouter(&mut layouter)
                            .show(ui);
                        line_numbers(ui, prefs, &out, left, gutter);
                        return;
                    }
                    let crlf = e.draft.contains("\r\n");
                    let jump = e.jump.take().and_then(|r| {
                        let offset = |i| {
                            e.draft
                                .get(..i)
                                .map(|s| s.len() - s.matches("\r\n").count())
                        };
                        Some(offset(r.start)?..offset(r.end)?)
                    });
                    let mut candidate = writing::candidate(ui, id, e.composing, &e.draft);
                    let mut text = if let Some(c) = &mut candidate {
                        std::mem::take(&mut c.text)
                    } else if crlf {
                        e.draft.replace("\r\n", "\n")
                    } else {
                        std::mem::take(&mut e.draft)
                    };
                    let writable = e.inline.is_none() && e.block.is_none() && !e.conflict;
                    let paired = prefs.auto_pair
                        && writable
                        && candidate.is_none()
                        && !e.composing
                        && format.is_none()
                        && jump.is_none()
                        && pairs::input(ui, id, &mut text, crate::project::is_typst(file));
                    let folds = (!e.reviewing && !e.typst_source())
                        .then(|| folds::Folds::load(ui, id, &text, jump.as_ref()));
                    let back = ui.painter().add(egui::Shape::Noop);
                    let mut placed = Vec::new();
                    let mut layout = |ui: &egui::Ui, text: &dyn egui::TextBuffer, width: f32| {
                        let galley = if crate::project::is_typst(file) {
                            typst::layout(ui, text.as_str(), width)
                        } else {
                            review_layout(ui, text.as_str(), width, &base, &hunks, &mut placed)
                        };
                        if let Some(f) = &folds {
                            f.layout(galley, text.as_str())
                        } else {
                            galley
                        }
                    };
                    let mut out = writing::widget(
                        ui,
                        &mut text,
                        id,
                        writing::WidgetLayout::Source(&mut layout),
                        focus,
                        format,
                        writable,
                    );
                    if let Some(range) = jump
                        && !out.response.changed()
                    {
                        crate::app::editing::place_cursor(
                            &mut out,
                            &text,
                            range,
                            ui,
                            !search_jump
                                && !e.paper_cursor
                                && e.inline.is_none()
                                && e.block.is_none(),
                        );
                    }
                    let changed = (paired || out.response.changed()) && candidate.is_none();
                    if changed || out.response.clicked() {
                        e.paper_cursor = false;
                    }
                    if let Some(mut c) = candidate {
                        c.text = text;
                        ui.data_mut(|d| d.insert_temp(id, c));
                    } else if !crlf {
                        e.draft = text;
                    } else if changed {
                        let before = e.draft.replace("\r\n", "\n");
                        changed_crlf(&mut e.draft, &before, &text);
                    }
                    if changed {
                        e.edited(true);
                    }
                    if e.reviewing {
                        let onscreen = |at: usize| {
                            egui::text::CCursor::new(
                                e.draft[..at].chars().filter(|c| *c != '\r').count(),
                            )
                        };
                        for (index, r) in notes.source_notes(&e.file, &e.draft) {
                            let first = out.galley.layout_from_cursor(onscreen(r.start));
                            let last = out.galley.layout_from_cursor(onscreen(r.end));
                            for n in first.row..=last.row {
                                let row = &out.galley.rows[n];
                                let l = if n == first.row {
                                    row.x_offset(first.column)
                                } else {
                                    row.rect().left()
                                };
                                let end = if n == last.row {
                                    row.x_offset(last.column)
                                } else {
                                    row.rect().right()
                                };
                                if end > l {
                                    notes.underline(
                                        ui,
                                        index,
                                        egui::Rect::from_min_max(
                                            egui::pos2(l, row.rect().top()),
                                            egui::pos2(end, row.rect().bottom()),
                                        )
                                        .translate(out.galley_pos.to_vec2()),
                                    );
                                }
                            }
                        }
                    }
                    if out.response.has_focus()
                        && let Some(sel) = out.state.cursor.char_range()
                    {
                        notes.caret_screen = Some(
                            out.galley
                                .pos_from_cursor(sel.primary)
                                .translate(out.galley_pos.to_vec2())
                                .right_bottom(),
                        );
                    }
                    let mut background = Vec::new();
                    let end_x = out.response.rect.right();
                    for p in &placed {
                        let (c, _) = &hunks[p.index];
                        let y = out.galley_pos.y + p.top;
                        let top = egui::pos2(left, y);
                        let bottom =
                            y + DECISION_HEIGHT + p.old.as_ref().map_or(0., |g| g.size().y + 4.);
                        let old_rect = egui::Rect::from_min_max(top, egui::pos2(end_x, bottom));
                        if let Some(row) = out.galley.rows.get(p.rows.start)
                            && !p.rows.is_empty()
                        {
                            let r = egui::Rect::from_min_max(
                                egui::pos2(left, out.galley_pos.y + row.rect().top()),
                                egui::pos2(
                                    end_x,
                                    out.galley_pos.y
                                        + out.galley.rows[p.rows.end - 1].rect().bottom(),
                                ),
                            );
                            background.push(egui::Shape::rect_filled(r, 0., colors.added));
                            ui.painter().text(
                                r.left_top(),
                                egui::Align2::LEFT_TOP,
                                "+",
                                FontId::monospace(13.),
                                colors.green,
                            );
                        }
                        if !ui.is_rect_visible(old_rect) {
                            continue;
                        }
                        if ui
                            .interact(
                                old_rect,
                                ui.id().with((&c.id, "old")),
                                egui::Sense::click_and_drag(),
                            )
                            .clicked()
                        {
                            out.response.surrender_focus();
                        }
                        ui.painter().rect_filled(
                            old_rect,
                            0.,
                            if p.old.is_some() {
                                colors.removed
                            } else {
                                colors.added
                            },
                        );
                        if let Some(g) = &p.old {
                            ui.painter().galley(
                                egui::pos2(out.galley_pos.x, y + DECISION_HEIGHT),
                                g.clone(),
                                colors.ink,
                            );
                            ui.painter().text(
                                egui::pos2(left, y + DECISION_HEIGHT),
                                egui::Align2::LEFT_TOP,
                                "−",
                                FontId::monospace(13.),
                                colors.danger,
                            );
                        }
                        ui.scope_builder(
                            egui::UiBuilder::new()
                                .id_salt(&c.id)
                                .max_rect(egui::Rect::from_min_max(
                                    top + egui::vec2(4., 2.),
                                    egui::pos2(end_x - 4., y + DECISION_HEIGHT - 2.),
                                ))
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            |ui| {
                                ui.label(if c.old.is_empty() {
                                    Text::AddedParagraph.get()
                                } else if c.new.is_empty() {
                                    Text::DeletedParagraph.get()
                                } else {
                                    Text::ChangedParagraph.get()
                                });
                                if let Some(accept) = crate::app::review::decisions(
                                    ui,
                                    !e.composing && !e.conflict && !e.dirty(),
                                ) {
                                    decision = Some((c.clone(), accept));
                                }
                            },
                        );
                    }
                    if !changed && !e.composing {
                        nav.local.highlight(ui, &out, &e.draft, &mut background);
                    }
                    ui.painter().set(back, egui::Shape::Vec(background));
                    if let Some(folds) = folds {
                        folds.gutter(ui, &out, left);
                    }
                    position = Some(line_numbers(ui, prefs, &out, left, gutter));
                });
            });
        });
    if let Some((c, accept)) = decision
        && let Err(err) = e.decide(&c, accept)
    {
        e.status = err.to_string();
    }
    position
}

fn line_numbers(
    ui: &egui::Ui,
    prefs: &crate::app::preferences::Preferences,
    out: &egui::text_edit::TextEditOutput,
    left: f32,
    gutter: f32,
) -> (usize, usize) {
    // The galley uses the editor's normalised character offsets, including folded
    // lines. Wrapped rows do not advance the logical line number.
    let caret = out.state.cursor.char_range().map_or(0, |r| r.primary.index);
    let mut position = (1, caret + 1);
    let mut offset = 0;
    let mut number = 1;
    let mut start = true;
    for row in &out.galley.rows {
        let y = out.galley_pos.y + row.rect().center().y;
        if prefs.numbers
            && start
            && row.size.y > 0.
            && y >= ui.clip_rect().top() - 12.
            && y <= ui.clip_rect().bottom() + 12.
        {
            ui.painter().text(
                egui::pos2(left + gutter - 7., y),
                egui::Align2::RIGHT_CENTER,
                number.to_string(),
                FontId::monospace(12.),
                theme::colors(ui).muted,
            );
        }
        offset += row.char_count_including_newline();
        start = row.ends_with_newline;
        if start {
            number += 1;
            if offset <= caret {
                position = (number, caret - offset + 1);
            }
        }
    }
    position
}
