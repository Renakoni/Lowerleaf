//! Keep a whole-file syntax tree so multiline strings, math and comments
//! are coloured in context. TextEdit still owns the original character stream.
use eframe::egui::{self, Color32, TextFormat, Ui, text::LayoutJob};
use std::{ops::Range, sync::Arc};
use typst_syntax::{LinkedNode, Source, Tag, highlight};

fn colour(tag: Option<Tag>) -> Color32 {
    let [r, g, b] = match tag {
        Some(Tag::Comment) => [133, 160, 151],
        Some(Tag::Function | Tag::Heading | Tag::Strong | Tag::Keyword) => [154, 199, 249],
        Some(Tag::String | Tag::Link | Tag::Raw | Tag::Emph) => [155, 208, 174],
        Some(Tag::Error) => [244, 143, 125],
        Some(Tag::Label | Tag::Ref | Tag::Interpolated | Tag::Number) => [196, 174, 236],
        Some(_) => [227, 188, 125],
        None => [222, 229, 237],
    };
    Color32::from_rgb(r, g, b)
}

pub(super) fn layout(ui: &Ui, text: &str, width: f32) -> Arc<egui::Galley> {
    super::layout::cached(ui, text, width, true)
}

pub(super) fn colours(source: &Source, range: Range<usize>) -> Vec<(usize, Color32)> {
    fn visit(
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
            let color = colour(tag);
            if let Some((end, last)) = runs.last_mut()
                && *last == color
            {
                *end = span.end;
            } else {
                runs.push((span.end, color));
            }
        } else {
            for child in node.children() {
                visit(child, tag, range, runs);
            }
        }
    }
    let mut runs = Vec::new();
    visit(LinkedNode::new(source.root()), None, &range, &mut runs);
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
        job.append(
            &text[pos..next],
            0.,
            TextFormat::simple(font.clone(), color),
        );
        pos = next;
        if pos == text.len() {
            break;
        }
    }
    if job.sections.is_empty() {
        job.append("", 0., TextFormat::simple(font, colour(None)));
    }
    job
}
