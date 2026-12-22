use crate::editor::Editor;
use eframe::egui;

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum View {
    Source,
    Proof,
    #[default]
    #[serde(other)]
    Split,
}

pub fn editing_id(e: &Editor) -> egui::Id {
    source_id(e, &e.file)
}

pub fn source_id(e: &Editor, file: &std::path::Path) -> egui::Id {
    egui::Id::new(("source", &e.root, file, e.edit_epoch))
}

pub fn active_widget_id(e: &Editor, blank: bool) -> egui::Id {
    if blank {
        writing_id(e)
    } else if let Some(b) = &e.block {
        block_id(e, b.range.start)
    } else if e.inline.is_some() {
        inline_id(e)
    } else {
        editing_id(e)
    }
}

pub fn writing_id(e: &Editor) -> egui::Id {
    let start = crate::tex::body(&e.draft, e.file != e.main).map_or(0, |body| body.start);
    block_id(e, start)
}

pub fn block_id(e: &Editor, start: usize) -> egui::Id {
    egui::Id::new(("proof-block", &e.root, &e.file, e.edit_epoch, start))
}

pub fn inline_id(e: &Editor) -> egui::Id {
    egui::Id::new(("paper-edit", &e.root, &e.file, e.edit_epoch, e.page))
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

pub(crate) fn place_cursor(
    out: &mut egui::text_edit::TextEditOutput,
    text: &str,
    range: std::ops::Range<usize>,
    ui: &egui::Ui,
    focus: bool,
) {
    use egui::text::{CCursor, CCursorRange};
    if range.end > text.len()
        || !text.is_char_boundary(range.start)
        || !text.is_char_boundary(range.end)
    {
        return;
    }
    let a = CCursor::new(text[..range.start].chars().count());
    let b = CCursor::new(text[..range.end].chars().count());
    out.state
        .cursor
        .set_char_range(Some(CCursorRange::two(a, b)));
    out.state.clone().store(ui.ctx(), out.response.id);
    if focus {
        out.response.request_focus();
    }
    ui.scroll_to_rect(
        out.galley
            .pos_from_cursor(a)
            .translate(out.galley_pos.to_vec2()),
        Some(egui::Align::Center),
    );
}

// Save the entire pre-edit buffer once, even for many matches or PDF rows.
pub(crate) fn replace(
    ctx: &egui::Context,
    e: &mut Editor,
    range: std::ops::Range<usize>,
    text: &str,
    paper: bool,
) {
    use egui::text::{CCursor, CCursorRange};
    let cursor = |s: &str, n| CCursor::new(s[..n].chars().filter(|c| *c != '\r').count());
    let id = editing_id(e);
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let mut undo = state.undoer();
    undo.add_undo(&(
        CCursorRange::two(cursor(&e.draft, range.start), cursor(&e.draft, range.end)),
        e.draft.replace("\r\n", "\n"),
    ));
    let end = range.start + text.len();
    e.draft.replace_range(range, text);
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(cursor(&e.draft, end))));
    state.set_undoer(undo);
    state.store(ctx, id);
    e.jump = (!paper).then_some(end..end);
    e.paper_cursor = paper;
    e.paper_selection = None;
    if paper {
        e.block = None;
        e.paper_splice = true;
    }
    // A paper insertion can wrap across pages even without explicit newlines.
    // Don't lay it out a second time as a single-word preview.
    e.edited(!paper || text.is_empty());
}
