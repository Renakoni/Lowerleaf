//! Keep a whole-file syntax tree so multiline strings, math and comments
//! are coloured in context. TextEdit still owns the original character stream.
use eframe::egui::{self, Color32, Ui, text::LayoutJob};
use std::{ops::Range, sync::Arc};
use typst_syntax::{LinkedNode, Source, Tag, highlight};

fn colour(tag: Option<Tag>, colors: &super::theme::Palette) -> Color32 {
    match tag {
        Some(Tag::Comment) => colors.comment,
        Some(Tag::Function | Tag::Heading | Tag::Strong | Tag::Keyword) => colors.command,
        Some(Tag::String | Tag::Link | Tag::Raw | Tag::Emph) => colors.green,
        Some(Tag::Error) => colors.danger,
        Some(Tag::Label | Tag::Ref | Tag::Interpolated | Tag::Number) => colors.reference,
        Some(_) => colors.punctuation,
        None => colors.ink,
    }
}

pub(super) fn layout(ui: &Ui, text: &str, width: f32) -> Arc<egui::Galley> {
    super::layout::cached(ui, text, width, true)
}

pub(super) fn colours(ui: &Ui, source: &Source, range: Range<usize>) -> Vec<(usize, Color32)> {
    fn visit(
        colors: &super::theme::Palette,
        node: LinkedNode<'_>,
        parent: Option<Tag>,
        range: &Range<usize>,
        runs: &mut Vec<(usize, Color32)>,
    ) {
        let span = node.range();
        if span.end <= range.start || span.start >= range.end {
            return;
        }
        let tag = highlight(&node).or(parent);
        if node.children().next().is_none() {
            let color = colour(tag, colors);
            if let Some((end, last)) = runs.last_mut()
                && *last == color
            {
                *end = span.end;
            } else {
                runs.push((span.end, color));
            }
        } else {
            for child in node.children() {
                visit(colors, child, tag, range, runs);
            }
        }
    }
    let mut runs = Vec::new();
    visit(
        super::theme::colors(ui),
        LinkedNode::new(source.root()),
        None,
        &range,
        &mut runs,
    );
    runs
}

pub(super) fn syntax(
    ui: &Ui,
    text: &str,
    width: f32,
    start: usize,
    runs: &[(usize, Color32)],
) -> LayoutJob {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    let mut pos = 0;
    for &(end, color) in &runs[runs.partition_point(|&(end, _)| end <= start)..] {
        let next = (end - start).min(text.len());
        job.append(&text[pos..next], 0., super::code(font.clone(), color));
        pos = next;
        if pos == text.len() {
            break;
        }
    }
    if job.sections.is_empty() {
        job.append("", 0., super::code(font, super::theme::colors(ui).ink));
    }
    job
}
