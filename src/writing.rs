use crate::{
    blocks::{Action, Blocks, Context},
    editor::Editor,
};
use eframe::egui::{self, Color32, FontId, Id, TextEdit, Ui, vec2};
use std::ops::Range;

#[derive(Clone, Copy)]
pub enum Format {
    Bold,
    Italic,
    Section,
    Subsection,
    Subsubsection,
    Body,
    Paragraph,
    LineBreak,
    Space,
    List,
    Numbered,
    Nest,
    Unnest,
    Underline,
    Monospace,
    Center,
    ParaTitle,
    SubparaTitle,
    Indent,
    Outdent,
    Quote,
}
impl Format {
    pub(crate) fn is_heading(self) -> bool {
        matches!(
            self,
            Self::Body
                | Self::Section
                | Self::Subsection
                | Self::Subsubsection
                | Self::ParaTitle
                | Self::SubparaTitle
        )
    }
    pub(crate) fn delimiters(self) -> (&'static str, &'static str) {
        match self {
            Self::Bold => ("\\textbf{", "}"),
            Self::Underline => (r"\underline{", "}"),
            Self::Monospace => (r"\texttt{", "}"),
            Self::Numbered => ("\\begin{enumerate}\n  \\item ", "\n\\end{enumerate}"),
            Self::ParaTitle => (r"\paragraph{", "}"),
            Self::SubparaTitle => (r"\subparagraph{", "}"),
            Self::Indent | Self::Outdent | Self::Nest | Self::Unnest => ("", ""),
            Self::Center => ("\\begin{center}\n", "\n\\end{center}"),
            Self::Quote => ("\\begin{quote}\n", "\n\\end{quote}"),
            Self::Italic => ("\\emph{", "}"),
            Self::Section => ("\\section{", "}"),
            Self::Subsection => ("\\subsection{", "}"),
            Self::Subsubsection => ("\\subsubsection{", "}"),
            Self::Body => ("", ""),
            Self::Paragraph => ("\n\n", ""),
            Self::LineBreak => ("\\\\\n", ""),
            Self::Space => ("\n\n\\vspace{\\baselineskip}\n\n", ""),
            Self::List => ("\\begin{itemize}\n  \\item ", "\n\\end{itemize}"),
        }
    }
    fn action(self) -> Option<Action> {
        Some(match self {
            Self::Paragraph => Action::Paragraph,
            Self::LineBreak => Action::LineBreak,
            Self::Space => Action::Space,
            _ => return None,
        })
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

pub enum WidgetLayout<'a> {
    Paper(FontId, usize),
    Source(&'a mut dyn FnMut(&Ui, &str, f32) -> std::sync::Arc<egui::Galley>),
}
pub fn widget(
    ui: &mut Ui,
    text: &mut String,
    id: Id,
    layout: WidgetLayout<'_>,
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
        .desired_rows(match &layout {
            WidgetLayout::Source(_) => 30,
            WidgetLayout::Paper(_, rows) => *rows,
        });
    let mut out = match layout {
        WidgetLayout::Paper(font, _) => {
            let mut layout = |ui: &Ui, text: &str, width: f32| {
                let mut job = egui::text::LayoutJob::default();
                job.wrap.max_width = width;
                for line in text.split_inclusive('\n') {
                    let mut style =
                        egui::TextFormat::simple(font.clone(), ui.visuals().text_color());
                    style.font_id.size *= crate::blocks::heading_scale(line);
                    // Preserve character indices while drawing layout marks with a
                    // normal space that every paper font contains.
                    job.append(&crate::blocks::typeset_line(line), 0., style);
                }
                if text.is_empty() {
                    job.append(
                        "",
                        0.,
                        egui::TextFormat::simple(font.clone(), ui.visuals().text_color()),
                    );
                }
                ui.fonts(|f| f.layout_job(job))
            };
            editor
                .hint_text("开始写作…")
                .font(font.clone())
                .margin(egui::Margin::ZERO)
                .layouter(&mut layout)
                .show(ui)
        }
        WidgetLayout::Source(layout) => editor
            .font(egui::TextStyle::Monospace)
            .layouter(layout)
            .show(ui),
    };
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
pub(super) fn tokens(text: &str) -> impl Iterator<Item = (usize, &str, bool)> {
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

// TeX ignores braces in comments. In an optional argument a braced group
// can itself contain a closing square bracket.
pub(crate) fn tex_group(s: &str, optional: bool) -> Option<(&str, &str)> {
    let rest = s
        .trim_start()
        .strip_prefix(if optional { '[' } else { '{' })?;
    let mut depth = 0usize;
    let mut comment = false;
    for (i, token, _) in tokens(rest) {
        if comment {
            comment = token != "\n";
        } else {
            match token {
                "%" => comment = true,
                "}" if depth == 0 && !optional => return Some((&rest[..i], &rest[i + 1..])),
                "]" if depth == 0 && optional => return Some((&rest[..i], &rest[i + 1..])),
                "{" => depth += 1,
                "}" => depth = depth.checked_sub(1)?,
                _ => {}
            }
        }
    }
    None
}

fn punctuation(s: &str) -> bool {
    matches!(s, "%" | "&" | "#" | "_")
}

// Comments, arbitrary macros and structured environments have their own rules for
// punctuation. Show their original source rather than interpreting those rules.
pub(super) fn raw_markup(text: &str, existing: bool) -> bool {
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
                | "subsubsection"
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

pub(super) fn prose_projection(raw: &str) -> (String, Vec<usize>) {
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

pub fn byte_index(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(i, _)| i)
}

pub(crate) fn apply_edit(
    ui: &Ui,
    id: Id,
    text: &mut String,
    (range, insert, caret): (Range<usize>, String, usize),
    selection: egui::text::CCursorRange,
) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    let mut undo = state.undoer();
    undo.add_undo(&(selection, text.clone()));
    state.set_undoer(undo);
    let at = range.start + caret;
    text.replace_range(range, &insert);
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(
            text[..at].chars().count(),
        ))));
    state.store(ui.ctx(), id);
}

pub(crate) fn displayed(tex: &str) -> (String, Vec<usize>) {
    if raw_markup(tex, true) {
        (tex.into(), Vec::new())
    } else {
        prose_projection(tex)
    }
}

pub struct BlockField {
    pub id: Id,
    pub focus: bool,
    pub format: Option<Format>,
    pub font: Option<FontId>,
    pub caret: Option<usize>,
}

pub fn edit_block(ui: &mut Ui, e: &mut Editor, range: Range<usize>, field: BlockField) -> usize {
    use egui::text::{CCursor, CCursorRange};
    let BlockField {
        id,
        focus,
        mut format,
        font,
        caret,
    } = field;
    let chapter = e.file != e.main;
    let Some(body) = body(&e.draft, chapter) else {
        return range.end;
    };
    if range.start < body.start || range.end > body.end || e.draft.get(range.clone()).is_none() {
        return range.end;
    }
    let ctx = Context::at(&e.draft, range.start, body, chapter);
    let blocks = Blocks::new(&e.draft[range.clone()], ctx);
    let (original, offsets) = displayed(&blocks.text);
    let mut text = original.clone();
    if let Some(at) = caret {
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(at))));
        state.store(ui.ctx(), id);
    }
    if focus {
        ui.memory_mut(|m| m.request_focus(id));
    }
    let focused = ui.memory(|m| m.has_focus(id));
    let ime =
        e.composing || ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))));
    let key = ui.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Key {
                key: key @ (egui::Key::Enter | egui::Key::Backspace),
                pressed: true,
                modifiers,
                ..
            } if focused && !ime && !modifiers.command && !modifiers.alt => {
                Some((*key, modifiers.shift))
            }
            _ => None,
        })
    });
    let selection = TextEdit::load_state(ui.ctx(), id)
        .and_then(|s| s.cursor.char_range())
        .unwrap_or_else(|| CCursorRange::one(CCursor::new(0)));
    let [a, b] = selection.sorted();
    let span = byte_index(&text, a.index)..byte_index(&text, b.index);
    let unnumber = key == Some((egui::Key::Backspace, false))
        && span.is_empty()
        && crate::blocks::at_label_edge(&text, span.start);
    let from_menu = format.and_then(Format::action);
    let action = from_menu.or(match key {
        Some((egui::Key::Enter, true)) => Some(Action::LineBreak),
        Some((egui::Key::Enter, false)) => Some(Action::Enter),
        _ if unnumber => Some(Action::Body),
        _ => None,
    });
    let mut changed = false;
    let mut structural=ui.input(|i|i.events.iter().any(|v|matches!(v,egui::Event::Key{key:egui::Key::Z|egui::Key::Y,pressed:true,modifiers,..} if modifiers.command)));
    if let Some(action) = action {
        if let Some(mut edit) = blocks.action(&text, span, action) {
            if let Some((key, _)) = key {
                ui.input_mut(|i| {
                    i.events
                        .retain(|e| !matches!(e,egui::Event::Key{key:k,pressed:true,..} if *k==key))
                });
            }
            if unnumber {
                edit.2 = 0;
            }
            apply_edit(ui, id, &mut text, edit, selection);
            changed = true;
            structural = true;
        }
        if from_menu.is_some() {
            format = None;
        }
    }
    let typed=!e.composing && ui.input(|i| i.events.iter().any(|e|matches!(e,egui::Event::Text(t)|egui::Event::Ime(egui::ImeEvent::Commit(t)) if t.contains([' ','　','、']))));
    let style = font.map_or_else(
        || (FontId::new(19., egui::FontFamily::Name("paper".into())), 16),
        |font| (font, 1),
    );
    let out = widget(
        ui,
        &mut text,
        id,
        WidgetLayout::Paper(style.0, style.1),
        focus,
        format,
        true,
    );
    changed |= out.response.changed();
    if !changed {
        return range.end;
    }
    if typed
        && ui.memory(|m| m.has_focus(id))
        && let Some(sel) = out.state.cursor.char_range()
        && sel.primary.index == sel.secondary.index
    {
        let caret = byte_index(&text, sel.primary.index);
        let start = text[..caret].rfind('\n').map_or(0, |n| n + 1);
        if let Some((at, c)) = text[start..caret]
            .char_indices()
            .find(|(_, c)| matches!(c, ' ' | '　' | '、'))
            && start + at + c.len_utf8() == caret
            && let Some((r, s, _)) = blocks.recognize(&text, caret)
        {
            let len = s.len();
            apply_edit(ui, id, &mut text, (r, s, len), sel);
            structural = true;
        }
    }
    let intermediate = if offsets.is_empty() {
        text.clone()
    } else {
        update_prose(&blocks.text, &original, &text, &offsets)
    };
    let eol = if e.draft.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut source = blocks.restore(&intermediate, eol, structural);
    let actual = displayed(&Blocks::new(&source, ctx).text).0;
    if actual != text
        && let Some(mut state) = TextEdit::load_state(ui.ctx(), id)
        && let Some(mut sel) = state.cursor.char_range()
    {
        for cursor in [&mut sel.primary, &mut sel.secondary] {
            let pos = byte_index(&text, cursor.index);
            let line = text[..pos].bytes().filter(|b| *b == b'\n').count();
            let before = text[..pos].rsplit('\n').next().unwrap_or("");
            let start = actual
                .split_inclusive('\n')
                .take(line)
                .map(str::len)
                .sum::<usize>();
            let after = actual[start..].split('\n').next().unwrap_or("");
            cursor.index = actual[..start].chars().count()
                + projected_index(before, after, before.chars().count());
        }
        state.cursor.set_char_range(Some(sel));
        state.store(ui.ctx(), id);
    }
    let end = range.start + source.len();
    if e.draft[range.end..].starts_with(r"\end{document}") && !source.is_empty() {
        source.push_str(eol);
    }
    e.draft.replace_range(range, &source);
    e.edited(false);
    end
}

pub fn pane(ui: &mut Ui, e: &mut Editor, range: Range<usize>, focus: bool, format: Option<Format>) {
    let available = ui.available_size();
    let width = available.x.clamp(100., 880.);
    let inset = (width * 0.105).clamp(22., 82.) as i8;
    egui::ScrollArea::vertical()
        .id_salt(("writing-scroll", &e.root, &e.file, e.edit_epoch))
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
                        let id = Id::new(("writing", &e.root, &e.file, e.edit_epoch));
                        ui.spacing_mut().interact_size = vec2(16., 22.);
                        edit_block(
                            ui,
                            e,
                            range,
                            BlockField {
                                id,
                                focus,
                                format,
                                font: None,
                                caret: None,
                            },
                        );
                    });
            });
            ui.add_space(16.);
        });
}
