mod layout;

use crate::{
    app::editing::{disk_offset, editing_id},
    app::toolbar::Icon,
    app::writing,
    editor::Editor,
    project::revisions::Change,
    tex::Format,
};
use eframe::egui::{self, Color32, FontId, RichText};

use std::{ops::Range, sync::Arc};

fn syntax(ui: &egui::Ui, text: &str, width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    let mut pos = 0;
    while pos < text.len() {
        let rest = &text[pos..];
        let c = rest.chars().next().unwrap();
        let (len, color) = match c {
            '%' => (
                rest.find('\n').unwrap_or(rest.len()),
                Color32::from_rgb(133, 160, 151),
            ),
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
                    Color32::from_rgb(154, 199, 249),
                )
            }
            '{' | '}' | '[' | ']' | '$' | '&' | '#' => (1, Color32::from_rgb(227, 188, 125)),
            '@' => (
                1 + rest[1..]
                    .bytes()
                    .take_while(u8::is_ascii_alphabetic)
                    .count(),
                Color32::from_rgb(187, 174, 224),
            ),
            _ => (
                rest.find(['%', '\\', '{', '}', '[', ']', '$', '&', '#', '@'])
                    .unwrap_or(rest.len()),
                Color32::from_rgb(222, 229, 237),
            ),
        };
        job.append(
            &rest[..len],
            0.,
            egui::TextFormat::simple(egui::TextStyle::Monospace.resolve(ui.style()), color),
        );
        pos += len;
    }
    if text.is_empty() {
        job.append(
            "",
            0.,
            egui::TextFormat::simple(
                egui::TextStyle::Monospace.resolve(ui.style()),
                Color32::WHITE,
            ),
        );
    }
    job
}

const OLD: Color32 = Color32::from_rgb(65, 45, 52);
const NEW: Color32 = Color32::from_rgb(34, 62, 53);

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
            tint(&mut job, &removed, Color32::from_rgb(119, 64, 72));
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
    tint(&mut job, &highlights, Color32::from_rgb(57, 102, 77));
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
        gaps[row] += 27. + p.old.as_ref().map_or(0., |g| g.size().y + 4.);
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

// TextEdit uses the working buffer and its undoer for IME candidates. Keep
// both private until the IME commits, including across a long autosave gap.
#[derive(Clone, Default)]
struct Candidate {
    saved: egui::text_edit::TextEditState,
    text: String,
}

fn candidate(ui: &egui::Ui, id: egui::Id, e: &Editor) -> Option<Candidate> {
    use egui::{Event, ImeEvent};
    let previous = ui.data_mut(|d| d.remove_temp::<Candidate>(id));
    let focused = ui.memory(|m| m.has_focus(id));
    let load = || egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    if focused && e.composing {
        return Some(previous.unwrap_or_else(|| {
            let saved = load();
            let mut temporary = egui::text_edit::TextEditState::default();
            temporary.cursor = saved.cursor;
            temporary.store(ui.ctx(), id);
            Candidate {
                saved,
                text: e.draft.replace("\r\n", "\n"),
            }
        }));
    }
    if let Some(previous) = previous {
        previous.saved.store(ui.ctx(), id);
    }
    if focused
        && ui.input_mut(|i| {
            // An empty preedit can precede the first candidate or cancel the
            // last one. Let only a commit replace the original selection.
            i.events
                .retain(|ev| !matches!(ev, Event::Ime(ImeEvent::Preedit(_))));
            // TextEdit checks each commit against the caret at Enabled. Two
            // commits delivered in one frame have different starting positions.
            let count = i.events.len();
            for at in (0..count).rev() {
                if matches!(i.events[at], Event::Ime(ImeEvent::Commit(_))) {
                    i.events.insert(at, Event::Ime(ImeEvent::Enabled));
                }
            }
            i.events.len() != count
        })
    {
        let mut state = load();
        if let Some(cursor) = state.cursor.char_range() {
            let mut undo = state.undoer();
            undo.add_undo(&(cursor, e.draft.replace("\r\n", "\n")));
            state.set_undoer(undo);
            state.store(ui.ctx(), id);
        }
    }
    None
}

pub fn pane(
    ui: &mut egui::Ui,
    e: &mut Editor,
    focus: bool,
    format: Option<Format>,
    prefs: &crate::app::preferences::Preferences,
    notes: &mut crate::app::review::Review,
) -> bool {
    let source_click =
        ui.rect_contains_pointer(ui.max_rect()) && ui.input(|i| i.pointer.primary_clicked());
    if source_click {
        if let Err(err) = e.apply() {
            e.status = err.to_string();
            return false;
        }
        e.block = None;
        e.paper_cursor = false;
    }
    ui.style_mut().text_styles.insert(
        egui::TextStyle::Monospace,
        FontId::monospace(prefs.font_size),
    );
    let mut forward = false;
    let width = ui.available_width();
    let header = ui.allocate_ui_with_layout(
        egui::vec2(width, 24.),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            let ready = !e.pending
                && !e.dirty()
                && e.error.is_none()
                && !e.conflict
                && crate::project::is_tex(&e.file);
            forward = ui
                .add_enabled_ui(ready, |ui| {
                    ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                    ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
                    Icon::Locate.button(
                        ui,
                        if width >= 310. { "定位排版" } else { "" },
                        "定位当前源码行 · Ctrl+J",
                        false,
                    )
                })
                .inner
                .clicked();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(RichText::new(e.file.to_string_lossy()).size(14.).strong())
                        .truncate(),
                )
                .on_hover_text(e.root.join(&e.file).display().to_string());
            });
        },
    );
    ui.painter().hline(
        header.response.rect.x_range(),
        header.response.rect.bottom(),
        ui.visuals().widgets.noninteractive.bg_stroke,
    );
    let mut decision = None;
    let (hunks, base) = if e.reviewing && !e.revisions.pending.is_empty() {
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
                egui::CollapsingHeader::new("待核对的段落建议")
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
        .id_salt(("source-scroll", &e.root, &e.file))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                let left = ui.cursor().left();
                let gutter = 14. + 8. * (e.draft.lines().count().max(10).ilog10() + 1) as f32;
                if prefs.numbers || !hunks.is_empty() {
                    ui.add_space(gutter);
                }
                ui.vertical(|ui| {
                    let id = editing_id(e);
                    let crlf = e.draft.contains("\r\n");
                    let jump = e.jump.take().and_then(|r| {
                        let offset = |i| {
                            e.draft
                                .get(..i)
                                .map(|s| s.len() - s.matches("\r\n").count())
                        };
                        Some(offset(r.start)?..offset(r.end)?)
                    });
                    let mut candidate = candidate(ui, id, e);
                    let mut text = if let Some(c) = &mut candidate {
                        std::mem::take(&mut c.text)
                    } else if crlf {
                        e.draft.replace("\r\n", "\n")
                    } else {
                        std::mem::take(&mut e.draft)
                    };
                    let back = ui.painter().add(egui::Shape::Noop);
                    let mut placed = Vec::new();
                    let mut layout = |ui: &egui::Ui, text: &dyn egui::TextBuffer, width: f32| {
                        review_layout(ui, text.as_str(), width, &base, &hunks, &mut placed)
                    };
                    let mut out = writing::widget(
                        ui,
                        &mut text,
                        id,
                        writing::WidgetLayout::Source(&mut layout),
                        focus,
                        format,
                        e.inline.is_none() && e.block.is_none() && !e.conflict,
                    );
                    if let Some(range) = jump
                        && !out.response.changed()
                    {
                        crate::app::editing::place_cursor(
                            &mut out,
                            &text,
                            range,
                            ui,
                            !e.paper_cursor && e.inline.is_none() && e.block.is_none(),
                        );
                    }
                    let changed = out.response.changed() && candidate.is_none();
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
                        let bottom = y + 27. + p.old.as_ref().map_or(0., |g| g.size().y + 4.);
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
                            background.push(egui::Shape::rect_filled(r, 0., NEW));
                            ui.painter().text(
                                r.left_top(),
                                egui::Align2::LEFT_TOP,
                                "+",
                                FontId::monospace(13.),
                                Color32::LIGHT_GREEN,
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
                            if p.old.is_some() { OLD } else { NEW },
                        );
                        if let Some(g) = &p.old {
                            ui.painter().galley(
                                egui::pos2(out.galley_pos.x, y + 25.),
                                g.clone(),
                                Color32::WHITE,
                            );
                            ui.painter().text(
                                egui::pos2(left, y + 25.),
                                egui::Align2::LEFT_TOP,
                                "−",
                                FontId::monospace(13.),
                                Color32::LIGHT_RED,
                            );
                        }
                        ui.scope_builder(
                            egui::UiBuilder::new()
                                .id_salt(&c.id)
                                .max_rect(egui::Rect::from_min_max(
                                    top + egui::vec2(4., 2.),
                                    egui::pos2(end_x - 4., y + 24.),
                                ))
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            |ui| {
                                ui.small(if c.old.is_empty() {
                                    "新增段落"
                                } else if c.new.is_empty() {
                                    "删除段落"
                                } else {
                                    "段落修订"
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
                    ui.painter().set(back, egui::Shape::Vec(background));
                    if !prefs.numbers {
                        return;
                    }
                    let mut number = 1;
                    let mut start = true;
                    for row in &out.galley.rows {
                        let y = out.galley_pos.y + row.rect().center().y;
                        if start
                            && y >= ui.clip_rect().top() - 12.
                            && y <= ui.clip_rect().bottom() + 12.
                        {
                            ui.painter().text(
                                egui::pos2(left + gutter - 2., y),
                                egui::Align2::RIGHT_CENTER,
                                number.to_string(),
                                FontId::monospace(12.),
                                Color32::from_rgb(139, 153, 170),
                            );
                        }
                        start = row.ends_with_newline;
                        if start {
                            number += 1;
                        }
                    }
                });
            });
        });
    if let Some((c, accept)) = decision
        && let Err(err) = e.decide(&c, accept)
    {
        e.status = err.to_string();
    }
    forward
}
