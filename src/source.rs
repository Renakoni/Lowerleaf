use crate::{
    editor::Editor,
    workspace::{View, editing_id},
    writing::{self, Format},
};
use eframe::egui::{self, Color32, FontId, RichText};

pub fn highlight(ui: &egui::Ui, text: &str, width: f32) -> std::sync::Arc<egui::Galley> {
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
    ui.fonts(|f| f.layout_job(job))
}

// egui counts CR as a cursor stop. Keep the disk's EOLs outside the text widget.
pub(crate) fn disk_offset(src: &str, mut display_byte: usize) -> usize {
    let mut start = 0;
    for line in src.split_inclusive('\n') {
        let width = line.len() - usize::from(line.ends_with("\r\n"));
        if display_byte < width {
            return start + display_byte;
        }
        display_byte -= width;
        start += line.len();
    }
    src.len()
}
fn changed_crlf(src: &mut String, before: &str, after: &str) {
    let front = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let back = before[front..]
        .chars()
        .rev()
        .zip(after[front..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let range = disk_offset(src, front)..disk_offset(src, before.len() - back);
    let add = after[front..after.len() - back].replace('\n', "\r\n");
    src.replace_range(range, &add);
}

pub fn pane(
    ui: &mut egui::Ui,
    e: &mut Editor,
    focus: bool,
    format: Option<Format>,
    prefs: &crate::preferences::Preferences,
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
    ui.horizontal(|ui| {
        ui.label(RichText::new(e.file.to_string_lossy()).strong())
            .on_hover_text(e.root.join(&e.file).display().to_string());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            forward = ui
                .add_enabled(
                    !e.pending
                        && !e.dirty()
                        && e.error.is_none()
                        && !e.conflict
                        && crate::project::is_tex(&e.file),
                    egui::Button::new("定位排版"),
                )
                .on_hover_text("定位当前源码行 · Ctrl+J")
                .clicked();
        });
    });
    ui.separator();
    egui::ScrollArea::vertical()
        .id_salt(("source-scroll", &e.root, &e.file))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                let left = ui.cursor().left();
                let gutter = 14. + 8. * (e.draft.lines().count().max(10).ilog10() + 1) as f32;
                if prefs.numbers {
                    ui.add_space(gutter);
                }
                ui.vertical(|ui| {
                    let id = editing_id(e, View::Source);
                    let crlf = e.draft.contains("\r\n");
                    let jump = e.jump.take().and_then(|r| {
                        let offset = |i| {
                            e.draft
                                .get(..i)
                                .map(|s| s.len() - s.matches("\r\n").count())
                        };
                        Some(offset(r.start)?..offset(r.end)?)
                    });
                    let mut text = if crlf {
                        e.draft.replace("\r\n", "\n")
                    } else {
                        std::mem::take(&mut e.draft)
                    };
                    let mut out = writing::widget(
                        ui,
                        &mut text,
                        id,
                        None,
                        focus,
                        format,
                        e.inline.is_none() && e.block.is_none() && !e.conflict,
                    );
                    if let Some(range) = jump {
                        crate::ui::place_cursor(
                            &mut out,
                            &text,
                            range,
                            ui,
                            !e.paper_cursor && e.inline.is_none() && e.block.is_none(),
                        );
                    }
                    let changed = out.response.changed();
                    if changed || out.response.clicked() {
                        e.paper_cursor = false;
                    }
                    if !crlf {
                        e.draft = text;
                    } else if changed {
                        let before = e.draft.replace("\r\n", "\n");
                        changed_crlf(&mut e.draft, &before, &text);
                    }
                    if changed {
                        e.edited(true);
                    }
                    let marks = e
                        .edition
                        .as_ref()
                        .filter(|doc| {
                            e.reviewing
                                && !e.pending
                                && doc.inputs.texts.get(&e.file) == Some(&e.draft)
                        })
                        .map(|doc| doc.review_marks.as_slice())
                        .unwrap_or_default();
                    if !prefs.numbers && marks.is_empty() {
                        return;
                    }
                    let mut number = 1;
                    let mut start = true;
                    for row in &out.galley.rows {
                        let y = out.galley_pos.y + row.rect.center().y;
                        if start
                            && y >= ui.clip_rect().top() - 12.
                            && y <= ui.clip_rect().bottom() + 12.
                        {
                            if let Some(mark) =
                                marks.iter().find(|m| m.file == e.file && m.line == number)
                            {
                                let rect = egui::Rect::from_center_size(
                                    egui::pos2(left + 1., y),
                                    egui::vec2(3., 14.),
                                );
                                ui.painter().rect_filled(
                                    rect,
                                    1.,
                                    Color32::from_rgb(117, 202, 165),
                                );
                                if ui
                                    .interact(
                                        rect.expand(3.),
                                        ui.id().with(&mark.id),
                                        egui::Sense::click(),
                                    )
                                    .on_hover_text("查看段落建议")
                                    .clicked()
                                {
                                    e.selected_change = Some(mark.id.clone());
                                    e.show_review_pane = true;
                                }
                            }
                            if prefs.numbers {
                                ui.painter().text(
                                    egui::pos2(left + gutter - 2., y),
                                    egui::Align2::RIGHT_CENTER,
                                    number.to_string(),
                                    FontId::monospace(12.),
                                    Color32::from_rgb(139, 153, 170),
                                );
                            }
                        }
                        start = row.ends_with_newline;
                        if start {
                            number += 1;
                        }
                    }
                });
            });
        });
    forward
}
