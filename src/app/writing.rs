use crate::app::editing::writing_id;
use crate::{
    editor::Editor,
    tex::{
        Format,
        blocks::{Action, Blocks, Context},
        body, byte_index, displayed, projected_index, update_prose,
    },
};
use eframe::egui::{self, Color32, FontId, Id, TextEdit, Ui, vec2};
use std::ops::Range;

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
                        let id = writing_id(e);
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
