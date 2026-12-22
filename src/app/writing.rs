use crate::i18n::Text;
use crate::{
    editor::Editor,
    tex::{
        Format,
        blocks::{Action, Blocks, Context},
        body, byte_index, displayed, projected_index, update_prose,
    },
};
use eframe::egui::{self, FontId, Id, TextEdit, Ui};
use std::ops::Range;

// Use the same scalar-to-byte mapping for egui edits as for source commands.
// A normal String scans the whole prefix twice even for one backspace.
struct Buffer(String);

impl egui::TextBuffer for Buffer {
    fn is_mutable(&self) -> bool {
        true
    }
    fn as_str(&self) -> &str {
        &self.0
    }
    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<Self>()
    }
    fn byte_index_from_char_index(&self, index: usize) -> usize {
        byte_index(&self.0, index)
    }
    fn insert_text(&mut self, s: &str, index: usize) -> usize {
        self.0.insert_str(byte_index(&self.0, index), s);
        s.chars().count()
    }
    fn delete_char_range(&mut self, range: Range<usize>) {
        let start = byte_index(&self.0, range.start);
        let end = start + byte_index(&self.0[start..], range.len());
        self.0.drain(start..end);
    }
}

pub enum WidgetLayout<'a> {
    Paper(FontId),
    Source(&'a mut dyn FnMut(&Ui, &dyn egui::TextBuffer, f32) -> std::sync::Arc<egui::Galley>),
}
// TextEdit uses the working buffer and its undoer for IME candidates. Keep
// both private until the IME commits, including across a long autosave gap.
#[derive(Clone, Default)]
pub(super) struct Candidate {
    saved: egui::text_edit::TextEditState,
    pub text: String,
}

pub(super) fn candidate(ui: &Ui, id: Id, composing: bool, original: &str) -> Option<Candidate> {
    use egui::{Event, ImeEvent};
    let previous = ui.data_mut(|d| d.remove_temp::<Candidate>(id));
    let focused = ui.memory(|m| m.has_focus(id));
    let load = || egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    if focused && composing {
        return Some(previous.unwrap_or_else(|| {
            let saved = load();
            let mut temporary = egui::text_edit::TextEditState::default();
            temporary.cursor = saved.cursor;
            temporary.store(ui.ctx(), id);
            Candidate {
                saved,
                text: original.replace("\r\n", "\n"),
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
            undo.add_undo(&(cursor, original.replace("\r\n", "\n")));
            state.set_undoer(undo);
            state.store(ui.ctx(), id);
        }
    }
    None
}

pub(super) fn cut_or_paste(event: &egui::Event) -> bool {
    matches!(event, egui::Event::Cut) || matches!(event, egui::Event::Paste(s) if !s.is_empty())
}

pub(super) fn show_editor(
    ui: &mut Ui,
    id: Id,
    _focus: bool,
    editor: TextEdit<'_>,
) -> egui::text_edit::TextEditOutput {
    // egui wakes one predicted frame early for each blink. On fast swaps this
    // can redraw the entire PDF several times before the caret actually changes.
    #[cfg(target_os = "linux")]
    let (frame, pause) = {
        let (frame, now, active) = ui.input_mut(|i| {
            (
                std::mem::take(&mut i.predicted_dt),
                i.time,
                !i.events.is_empty(),
            )
        });
        let pause = ui.visuals().text_cursor.blink
            && ui.data_mut(|data| {
                let last = data.get_temp_mut_or_insert_with(id.with("blink"), || now);
                if active || _focus {
                    *last = now;
                }
                now - *last >= 10.
            });
        if pause {
            ui.visuals_mut().text_cursor.blink = false;
        }
        (frame, pause)
    };
    let out = editor.id(id).show(ui);
    #[cfg(target_os = "linux")]
    {
        ui.input_mut(|i| i.predicted_dt = frame);
        if pause {
            ui.visuals_mut().text_cursor.blink = true;
        }
    }
    out
}

// egui records the caret and text together. A jump to a diagnostic or
// changing the selection can therefore leave extra, text-identical stops.
// On macOS one Undo/Redo acts on the next edit, preserving its selection.
pub(super) fn history(
    state: &mut egui::text_edit::TextEditState,
    text: String,
    redo: bool,
) -> Option<String> {
    let mut undo = state.undoer();
    let mut current = (state.cursor.char_range().unwrap_or_default(), text);
    loop {
        let (selection, next) = if redo {
            undo.redo(&current)
        } else {
            undo.undo(&current)
        }?;
        if cfg!(target_os = "macos") && *next == current.1 {
            current.0 = *selection;
            continue;
        }
        let result = next.clone();
        state.cursor.set_char_range(Some(*selection));
        state.set_undoer(undo);
        return Some(result);
    }
}

#[cfg(target_os = "macos")]
pub(super) fn edit_history(ui: &Ui, id: Id, text: &mut String) -> bool {
    use egui::{Event, Key, Modifiers};
    let Some(redo) = ui.input_mut(|i| {
        if i.events.iter().any(|e| matches!(e, Event::Ime(_))) {
            return None;
        }
        if i.consume_key(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z)
            || i.consume_key(Modifiers::COMMAND, Key::Y)
        {
            return Some(true);
        }
        i.consume_key(Modifiers::COMMAND, Key::Z).then_some(false)
    }) else {
        return false;
    };
    let Some(mut state) = TextEdit::load_state(ui.ctx(), id) else {
        return false;
    };
    let Some(value) = history(&mut state, text.clone(), redo) else {
        return false;
    };
    *text = value;
    state.store(ui.ctx(), id);
    true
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
    #[cfg(target_os = "macos")]
    let restored = interactive && ui.memory(|m| m.has_focus(id)) && edit_history(ui, id, text);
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
        let [a, b] = selection.sorted_cursors();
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
    // A cut or paste must not absorb typing on either side of it, even
    // when the writer never pauses long enough for TextEdit to checkpoint.
    let clipboard = interactive
        && ui.input(|i| i.events.iter().any(cut_or_paste))
        && ui.memory(|m| m.has_focus(id));
    let before = clipboard.then(|| {
        let selection = TextEdit::load_state(ui.ctx(), id)
            .and_then(|s| s.cursor.char_range())
            .unwrap_or_else(|| CCursorRange::one(CCursor::new(text.chars().count())));
        (selection, text.clone())
    });
    let mut buffer = Buffer(std::mem::take(text));
    let editor = TextEdit::multiline(&mut buffer)
        .frame(false)
        .interactive(interactive)
        .desired_width(f32::INFINITY)
        .desired_rows(match &layout {
            WidgetLayout::Source(_) => 30,
            WidgetLayout::Paper(_) => 1,
        });
    let mut out = match layout {
        WidgetLayout::Paper(font) => {
            let mut layout = |ui: &Ui, text: &dyn egui::TextBuffer, width: f32| {
                let text = text.as_str();
                let mut job = egui::text::LayoutJob::default();
                job.wrap.max_width = width;
                for line in text.split_inclusive('\n') {
                    let mut style =
                        egui::TextFormat::simple(font.clone(), ui.visuals().text_color());
                    style.font_id.size *= crate::tex::blocks::heading_scale(line);
                    // Preserve character indices while drawing layout marks with a
                    // normal space that every paper font contains.
                    job.append(&crate::tex::blocks::typeset_line(line), 0., style);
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
            let editor = editor
                .hint_text(Text::StartWriting.get())
                .font(font.clone())
                .margin(egui::Margin::ZERO)
                .layouter(&mut layout);
            show_editor(ui, id, focus, editor)
        }
        WidgetLayout::Source(layout) => {
            let editor = editor.font(egui::TextStyle::Monospace).layouter(layout);
            show_editor(ui, id, focus, editor)
        }
    };
    *text = buffer.0;
    #[cfg(target_os = "macos")]
    if restored {
        out.response.mark_changed();
    }
    if let Some(before) = before
        && out.response.changed()
        && let Some(after) = out.cursor_range
    {
        let mut undo = out.state.undoer();
        undo.add_undo(&before);
        undo.add_undo(&(after, text.clone()));
        out.state.set_undoer(undo);
    }
    if let Some(r) = inner {
        out.state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(r.start),
            CCursor::new(r.end),
        )));
        out.state.clone().store(ui.ctx(), id);
    }
    out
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

pub struct BlockField {
    pub id: Id,
    pub focus: bool,
    pub format: Option<Format>,
    pub font_size: f32,
    pub caret: Option<usize>,
}

pub fn edit_block(ui: &mut Ui, e: &mut Editor, range: Range<usize>, field: BlockField) -> usize {
    use egui::text::{CCursor, CCursorRange};
    let BlockField {
        id,
        focus,
        mut format,
        font_size,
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
    let mut candidate = candidate(ui, id, e.composing, &original);
    let mut text = candidate
        .as_mut()
        .map_or_else(|| original.clone(), |c| std::mem::take(&mut c.text));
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
    let [a, b] = selection.sorted_cursors();
    let span = byte_index(&text, a.index)..byte_index(&text, b.index);
    let unnumber = key == Some((egui::Key::Backspace, false))
        && span.is_empty()
        && crate::tex::blocks::at_label_edge(&text, span.start);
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
    let font = FontId::new(font_size.max(5.), egui::FontFamily::Name("paper".into()));
    let out = widget(
        ui,
        &mut text,
        id,
        WidgetLayout::Paper(font),
        focus,
        format,
        true,
    );
    if let Some(mut c) = candidate {
        c.text = text;
        ui.data_mut(|d| d.insert_temp(id, c));
        return range.end;
    }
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
