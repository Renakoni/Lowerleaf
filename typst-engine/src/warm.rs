//! A draft can start with the last layout's answers to queries about
//! headings, counters and page numbers. Re-evaluate the source and check
//! those answers against the new output before displaying it.
use crate::{protocol::Input, world::file_id};
use comemo::Track;
use std::{ops::Range, path::PathBuf};
use typst::{
    World,
    engine::{Engine, Route, Sink, Traced},
    foundations::{Output, StyleChain, Target, TargetElem},
    layout::{Frame, FrameItem},
    syntax::{FileId, LinkedNode, Side, Source, SyntaxKind},
    text::{TextItem, families},
    utils::Protected,
};
use typst_layout::PagedDocument;

// Resolve the usual fallback chain before the first switch from Latin to Han.
// Any active Han face means the font cache has already been exercised.
// Otherwise use the longest run as a representative body face.
pub fn fonts(world: &dyn World, frame: &Frame) {
    fn representative(frame: &Frame) -> Option<&TextItem> {
        frame
            .items()
            .filter_map(|(_, item)| match item {
                FrameItem::Text(t) => Some(t),
                FrameItem::Group(g) => representative(&g.frame),
                _ => None,
            })
            .max_by_key(|t| (t.font.info().coverage.contains('中' as u32), t.glyphs.len()))
    }
    let Some(text) = representative(frame) else {
        return;
    };
    let info = text.font.info();
    if info.coverage.contains('中' as u32) {
        return;
    }
    let book = world.book();
    let Some(fallback) = book.select_fallback(Some(info), info.variant, "中") else {
        return;
    };
    for family in families(StyleChain::new(&world.library().styles)) {
        if let Some(id) = book.select(family.as_str(), info.variant) {
            let _ = world.font(id);
        }
    }
    let _ = world.font(fallback);
}

fn prose(source: &Source, range: Range<usize>) -> bool {
    use SyntaxKind::{Array, MathIdent, MathText, Named, Space, Str, Text};
    if range.is_empty() {
        return true;
    }
    let Some(leaf) = LinkedNode::new(source.root()).leaf_at(range.start, Side::After) else {
        return false;
    };
    range.end <= leaf.range().end
        && match leaf.kind() {
            Text | Space | MathText | MathIdent => true,
            // Include text fields in a template, but skip string expressions.
            Str => matches!(leaf.parent_kind(), Some(Named | Array)),
            _ => false,
        }
}

// Only seed an edit to a single text token. In particular, changing code
// can enable a different set of queries even if the old answers are stable.
pub fn edit(world: &dyn World, files: &[(PathBuf, Input)]) -> Option<(FileId, Range<usize>)> {
    let mut changes = files.iter().filter_map(|(path, input)| match input {
        Input::Text(text) => Some((path, text)),
        _ => None,
    });
    let (path, text) = changes.next()?;
    if changes.next().is_some() || path.extension()? != "typ" {
        return None;
    }
    let id = file_id(path);
    let old = world.source(id).ok()?;
    let (start, suffix) = old.lines().replacement_range(text)?;
    prose(&old, start..old.text().len() - suffix).then_some((id, start..text.len() - suffix))
}

pub fn layout(
    world: &dyn World,
    prior: &PagedDocument,
    (id, range): (FileId, Range<usize>),
) -> Option<PagedDocument> {
    if !prose(&world.source(id).ok()?, range) {
        return None;
    }
    let world = world.track();
    let library = world.library();
    let source = world.source(world.main()).ok()?;
    let traced = Traced::default();
    let mut sink = Sink::new();
    let content = typst_eval::eval(
        world,
        library,
        traced.track(),
        sink.track_mut(),
        Route::default().track(),
        &source,
    )
    .ok()?
    .content();
    let target = TargetElem::target.set(Target::Paged).wrap();
    let styles = StyleChain::new(&library.styles);
    let styles = styles.chain(&target);
    if !sink.delayed().is_empty() {
        return None;
    }
    // Allow changes in page numbers and the corresponding outline to settle.
    let mut updated = None;
    for _ in 0..3 {
        let constraint = comemo::Constraint::new();
        let queries =
            Output::introspector(updated.as_ref().unwrap_or(prior)).track_with(&constraint);
        let mut sink = Sink::new();
        let mut engine = Engine {
            world,
            library,
            introspector: Protected::new(queries),
            traced: traced.track(),
            sink: sink.track_mut(),
            route: Route::default(),
        };
        let next = PagedDocument::create(&mut engine, &content, styles).ok()?;
        if constraint.validate(Output::introspector(&next)) {
            return sink.delayed().is_empty().then_some(next);
        }
        updated = Some(next);
    }
    None
}
