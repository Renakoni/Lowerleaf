use crate::i18n::Text;
use crate::{
    app::{editing, insert::Target},
    editor::Editor,
    typeset::mapping,
};
use anyhow::{Result, ensure};
use eframe::egui;
use std::ops::Range;

// Resolve the projected caret before TextEdit can flatten newlines or grow
// an overlay beyond its page. The next proof owns the new page boundaries.
pub(super) fn at_cursor(
    ctx: &egui::Context,
    e: &mut Editor,
    id: egui::Id,
    blank: bool,
) -> Result<bool> {
    in_field(ctx, e, id, |e| Target::selection_range(ctx, e, true, blank))
}

pub(super) fn in_field(
    ctx: &egui::Context,
    e: &mut Editor,
    id: egui::Id,
    range: impl FnOnce(&Editor) -> Result<Range<usize>>,
) -> Result<bool> {
    if !ctx.memory(|m| m.has_focus(id)) {
        return Ok(false);
    }
    let text = ctx.input_mut(|i| {
        let at = i
            .events
            .iter()
            .position(|ev| matches!(ev, egui::Event::Paste(s) if !s.is_empty()))?;
        match i.events.remove(at) {
            egui::Event::Paste(s) => Some(s),
            _ => unreachable!(),
        }
    });
    let Some(text) = text else { return Ok(false) };
    let span = range(e)?;
    ensure!(e.current_text(&e.file)? == e.base, Text::ReloadFile.get());
    let insert = prose(&text, &e.draft);
    editing::replace(ctx, e, span, &insert, true);
    ctx.memory_mut(|m| m.surrender_focus(id));
    Ok(true)
}

// TeX treats a single newline as a space. Match Enter in the paper editor
// without doubling existing paragraph breaks.
pub(super) fn prose(text: &str, source: &str) -> String {
    let escaped = mapping::escape_text(text);
    if !escaped.contains(['\r', '\n']) {
        return escaped;
    }
    let normalized = if escaped.contains('\r') {
        escaped.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        escaped
    };
    let eol = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut out = String::with_capacity(normalized.len());
    let mut rest = normalized.as_str();
    while let Some((line, tail)) = rest.split_once('\n') {
        out.push_str(line);
        rest = tail.trim_start_matches('\n');
        for _ in 0..(1 + tail.len() - rest.len()).max(2) {
            out.push_str(eol);
        }
    }
    out.push_str(rest);
    out
}
