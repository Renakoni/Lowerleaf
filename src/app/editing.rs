use crate::editor::Editor;
use eframe::egui;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Source,
    Split,
    Proof,
}

pub fn editing_id(e: &Editor) -> egui::Id {
    egui::Id::new(("source", &e.root, &e.file, e.edit_epoch))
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
    egui::Id::new(("writing", &e.root, &e.file, e.edit_epoch))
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
    let cursor = out.galley.from_ccursor(a);
    ui.scroll_to_rect(
        out.galley
            .pos_from_cursor(&cursor)
            .translate(out.galley_pos.to_vec2()),
        Some(egui::Align::Center),
    );
}
