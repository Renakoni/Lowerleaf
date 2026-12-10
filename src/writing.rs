use crate::editor::Editor;
use eframe::egui::{self, Color32, FontId, Id, TextEdit, Ui, vec2};
use std::ops::Range;

#[derive(Clone, Copy)]
pub enum Format {
    Bold,
    Italic,
    Section,
    Subsection,
    Math,
    Equation,
    List,
}
impl Format {
    fn delimiters(self) -> (&'static str, &'static str) {
        match self {
            Self::Bold => ("\\textbf{", "}"),
            Self::Italic => ("\\emph{", "}"),
            Self::Section => ("\\section{", "}"),
            Self::Subsection => ("\\subsection{", "}"),
            Self::Math => ("\\(", "\\)"),
            Self::Equation => ("\\[\n", "\n\\]"),
            Self::List => ("\\begin{itemize}\n  \\item ", "\n\\end{itemize}"),
        }
    }
}

// Only hide unambiguous, standalone document delimiters. A nonstandard master is
// still editable in full source view and an included chapter can be written as-is.
pub fn body(source: &str, chapter: bool) -> Option<Range<usize>> {
    if chapter {
        return Some(0..source.len());
    }
    let mut offset = 0;
    let mut start = None;
    let mut end = None;
    for line in source.split_inclusive('\n') {
        let code = line.split('%').next()?.trim();
        match code {
            "\\begin{document}" if start.is_none() && end.is_none() => {
                start = Some(offset + line.len())
            }
            "\\end{document}" if start.is_some() && end.is_none() => end = Some(offset),
            "\\begin{document}" | "\\end{document}" => return None,
            _ => {}
        }
        offset += line.len();
    }
    let (start, end) = (start?, end?);
    let content = &source[start..end];
    let content = content
        .strip_suffix("\r\n")
        .or_else(|| content.strip_suffix('\n'))
        .unwrap_or(content);
    Some(start..start + content.len())
}

pub fn widget(
    ui: &mut Ui,
    text: &mut String,
    id: Id,
    writing: bool,
    focus: bool,
    format: Option<Format>,
    interactive: bool,
) -> egui::text_edit::TextEditOutput {
    use egui::text::{CCursor, CCursorRange};
    if focus || format.is_some() {
        ui.memory_mut(|m| m.request_focus(id));
    }
    let mut inner = None;
    if let Some(f) = format {
        let count = text.chars().count();
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        let selection = state
            .cursor
            .char_range()
            .unwrap_or_else(|| CCursorRange::one(CCursor::new(count)));
        // A formatting command is one undo step, even when invoked mid-typing.
        let mut undo = state.undoer();
        undo.add_undo(&(selection, text.clone()));
        state.set_undoer(undo);
        state.store(ui.ctx(), id);
        let [a, b] = selection.sorted();
        let range = a.index..b.index;
        let first = range.start.min(count);
        let selected: String = text.chars().skip(first).take(range.len()).collect();
        let (left, right) = f.delimiters();
        let start = first + left.chars().count();
        inner = Some(start..start + selected.chars().count());
        // Route through TextEdit so a formatting command participates in native undo.
        ui.input_mut(|i| {
            i.events
                .push(egui::Event::Text(format!("{left}{selected}{right}")))
        });
    }
    let editor = TextEdit::multiline(text)
        .id(id)
        .frame(false)
        .interactive(interactive)
        .desired_width(f32::INFINITY)
        .desired_rows(if writing { 16 } else { 30 });
    let mut out = if writing {
        editor
            .hint_text("开始写作…")
            .font(FontId::new(19., egui::FontFamily::Name("paper".into())))
    } else {
        editor.font(egui::TextStyle::Monospace)
    }
    .show(ui);
    if let Some(r) = inner {
        out.state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(r.start),
            CCursor::new(r.end),
        )));
        out.state.clone().store(ui.ctx(), id);
    }
    out
}

// Visit TeX control symbols and math delimiters as units, including across an edit.
fn tokens(text: &str) -> impl Iterator<Item = (usize, &str, bool)> {
    let mut at = 0;
    let mut math = false;
    std::iter::from_fn(move || {
        let rest = &text[at..];
        let c = rest.chars().next()?;
        let len = if rest.starts_with("$$") {
            2
        } else if c == '\\' {
            1 + rest[1..]
                .chars()
                .next()
                .filter(|n| !n.is_alphabetic())
                .map_or(0, char::len_utf8)
        } else {
            c.len_utf8()
        };
        let token = &rest[..len];
        let item = (at, token, math);
        match token {
            "$" | "$$" => math = !math,
            "\\(" | "\\[" => math = true,
            "\\)" | "\\]" => math = false,
            _ => {}
        }
        at += len;
        Some(item)
    })
}

fn punctuation(s: &str) -> bool {
    matches!(s, "%" | "&" | "#" | "_")
}

// Comments, arbitrary macros and structured environments have their own rules for
// punctuation. Show their original source rather than interpreting those rules.
fn raw_markup(text: &str, existing: bool) -> bool {
    tokens(text).any(|(at, t, math)| {
        if math {
            return false;
        }
        if t == "%" {
            return existing;
        }
        if t != "\\" {
            return false;
        }
        let tail = &text[at + 1..];
        let name = &tail[..tail.bytes().take_while(u8::is_ascii_alphabetic).count()];
        !matches!(
            name,
            "" | "section"
                | "subsection"
                | "emph"
                | "textbf"
                | "textit"
                | "title"
                | "maketitle"
                | "item"
        ) && !(matches!(name, "begin" | "end")
            && ["{abstract}", "{itemize}", "{enumerate}"]
                .iter()
                .any(|env| tail[name.len()..].starts_with(env)))
    })
}

fn prose_projection(raw: &str) -> (String, Vec<usize>) {
    let mut text = String::with_capacity(raw.len());
    let mut offsets = Vec::new();
    for (i, token, math) in tokens(raw) {
        if !math && token.strip_prefix('\\').is_some_and(punctuation) {
            offsets.push(i);
            text.push_str(&token[1..]);
        } else {
            offsets.extend(token.char_indices().map(|(j, _)| i + j));
            text.push_str(token);
        }
    }
    offsets.push(raw.len());
    (text, offsets)
}

// A typed escape can collapse to a single visible character. Keep both ends of
// the selection anchored to the same prose characters when backslashes change.
fn projected_index(before: &str, after: &str, index: usize) -> usize {
    let mut letters = 0;
    let mut slashes = 0;
    for c in before.chars().take(index) {
        if c == '\\' {
            slashes += 1;
        } else {
            letters += 1;
            slashes = 0;
        }
    }
    let mut dest = after.chars();
    let mut at = 0;
    while letters > 0 {
        let Some(c) = dest.next() else {
            return at;
        };
        at += 1;
        letters -= usize::from(c != '\\');
    }
    at + dest.take(slashes).take_while(|c| *c == '\\').count()
}

fn update_prose(raw: &str, old: &str, new: &str, offsets: &[usize]) -> String {
    let head = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let old_end = old.chars().count();
    let new_end = new.chars().count();
    let tail = old
        .chars()
        .rev()
        .zip(new.chars().rev())
        .take((old_end - head).min(new_end - head))
        .take_while(|(a, b)| a == b)
        .count();
    let insert: String = new.chars().skip(head).take(new_end - head - tail).collect();
    let prefix = &raw[..offsets[head]];
    let joined = format!("{prefix}{insert}");
    let literal_input = !raw_markup(&insert, false);
    let mut result = String::with_capacity(joined.len());
    for (at, token, math) in tokens(&joined) {
        if literal_input && at >= prefix.len() && !math && punctuation(token) {
            result.push('\\');
        }
        result.push_str(token);
    }
    result.push_str(&raw[offsets[old_end - tail]..]);
    result
}

pub fn pane(ui: &mut Ui, e: &mut Editor, range: Range<usize>, focus: bool, format: Option<Format>) {
    let available = ui.available_size();
    let width = available.x.clamp(100., 880.);
    let inset = (width * 0.105).clamp(22., 82.) as i8;
    egui::ScrollArea::vertical()
        .id_salt(("writing-scroll", &e.root, &e.file))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(16.);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.;
                ui.add_space(((ui.available_width() - width) * 0.5).max(0.));
                egui::Frame::new()
                    .fill(Color32::from_rgb(255, 254, 251))
                    .stroke(egui::Stroke::new(1_f32, Color32::from_rgb(225, 225, 217)))
                    .inner_margin(egui::Margin::symmetric(inset, 42))
                    .show(ui, |ui| {
                        ui.set_width((width - 2. * inset as f32 - 2.).max(32.));
                        ui.set_min_height((available.y - 114.).max(240.));
                        let id = Id::new(("writing", &e.root, &e.file));
                        let raw = &e.draft[range.clone()];
                        let structured = raw_markup(raw, true);
                        let (original, offsets) = if structured {
                            (raw.to_owned(), Vec::new())
                        } else {
                            prose_projection(raw)
                        };
                        let mut text = original.clone();
                        ui.spacing_mut().interact_size = vec2(16., 22.);
                        let mut out = widget(ui, &mut text, id, true, focus, format, true);
                        if out.response.changed() {
                            let mut source = if structured {
                                text.clone()
                            } else {
                                update_prose(raw, &original, &text, &offsets)
                            };
                            if source.contains('\\') {
                                let shown = if raw_markup(&source, true) {
                                    source.clone()
                                } else {
                                    prose_projection(&source).0
                                };
                                if shown != text
                                    && let Some(mut sel) = out.state.cursor.char_range()
                                {
                                    for cursor in [&mut sel.primary, &mut sel.secondary] {
                                        cursor.index = projected_index(&text, &shown, cursor.index);
                                    }
                                    out.state.cursor.set_char_range(Some(sel));
                                    out.state.store(ui.ctx(), id);
                                }
                            }
                            if e.draft[range.end..].starts_with("\\end{document}")
                                && !source.is_empty()
                            {
                                source.push('\n');
                            }
                            e.draft.replace_range(range, &source);
                            e.edited(false);
                        }
                    });
            });
            ui.add_space(16.);
        });
}
