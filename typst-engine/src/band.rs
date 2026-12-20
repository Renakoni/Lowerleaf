//! Redraw a text edit without moving the origin used to rasterize glyphs.
use std::ops::Range;
use typst::{
    layout::{Abs, Frame, FrameItem, Size, Transform},
    text::{TextItem, color::should_outline},
    visualize::{Image, Paint, Shape},
};
use typst_layout::Page;

#[derive(PartialEq)]
enum Ink<'a> {
    Text(&'a TextItem),
    Image(&'a Image, Size),
    Shape(&'a Shape),
}

#[derive(PartialEq)]
struct Item<'a> {
    at: [f32; 2],
    ink: Ink<'a>,
}

fn collect<'a>(
    frame: &'a Frame,
    scale: f32,
    [x, y]: [f32; 2],
    list: &mut Vec<Item<'a>>,
) -> Option<()> {
    for (p, item) in frame.items() {
        // Keep the same f32 translation at every level as typst-render.
        let at = [
            x + scale * p.x.to_pt() as f32,
            y + scale * p.y.to_pt() as f32,
        ];
        let ink = match item {
            FrameItem::Group(g) => {
                if g.transform != Transform::identity() || g.clip.is_some() {
                    return None;
                }
                collect(&g.frame, scale, at, list)?;
                continue;
            }
            FrameItem::Text(t) => {
                if t.stroke.is_some()
                    || !matches!(t.fill, Paint::Solid(_))
                    || t.glyphs
                        .iter()
                        .any(|glyph| !should_outline(&t.font, ttf_parser::GlyphId(glyph.id)))
                {
                    return None;
                }
                Ink::Text(t)
            }
            FrameItem::Shape(s, _) => {
                if s.fill
                    .iter()
                    .chain(s.stroke.iter().map(|s| &s.paint))
                    .any(|p| !matches!(p, Paint::Solid(_)))
                {
                    return None;
                }
                Ink::Shape(s)
            }
            FrameItem::Image(img, size, _) => Ink::Image(img, *size),
            FrameItem::Tag(_) | FrameItem::Link(..) => continue,
        };
        list.push(Item { at, ink });
    }
    Some(())
}

impl Item<'_> {
    fn rows(&self, scale: f32) -> Range<usize> {
        let (a, b) = match self.ink {
            Ink::Text(t) => {
                let b = t.bbox();
                if !b.min.y.to_pt().is_finite() && t.text.chars().all(char::is_whitespace) {
                    return 0..0;
                }
                (b.min.y.to_pt() as f32, b.max.y.to_pt() as f32)
            }
            Ink::Image(_, size) => (0., size.y.to_pt() as f32),
            Ink::Shape(s) => {
                let b = s.bbox(true);
                (b.min.y.to_pt() as f32, b.max.y.to_pt() as f32)
            }
        };
        let y = self.at[1];
        // Include the antialias fringe and guard against subpixel rounding.
        let pad = 2;
        let start = (y + scale * a.min(b)).floor() as usize;
        let end = (y + scale * a.max(b)).ceil() as usize;
        start.saturating_sub(pad)..end.saturating_add(pad)
    }
}

fn prune<'a>(
    frame: &mut Frame,
    items: &mut std::slice::Iter<'_, Item<'a>>,
    scale: f32,
    rows: &Range<usize>,
) -> usize {
    let mut end = rows.end;
    frame.retain(|item| match item {
        FrameItem::Group(g) => {
            end = end.max(prune(&mut g.frame, items, scale, rows));
            !g.frame.is_empty()
        }
        FrameItem::Link(..) | FrameItem::Tag(_) => false,
        _ => {
            let span = items.next().unwrap().rows(scale);
            let keep = span.start < rows.end && rows.start < span.end;
            if keep {
                end = end.max(span.end);
            }
            keep
        }
    });
    end
}

pub fn redraw(old: &Page, new: &Page, scale: f32, height: usize) -> Option<(Page, Range<usize>)> {
    if old.frame.size() != new.frame.size()
        || old.fill != new.fill
        || !matches!(new.fill_or_white(), Some(Paint::Solid(_)) | None)
    {
        return None;
    }
    let mut a = Vec::new();
    let mut b = Vec::new();
    collect(&old.frame, scale, [0.; 2], &mut a)?;
    collect(&new.frame, scale, [0.; 2], &mut b)?;
    let before = a.iter().zip(&b).take_while(|(p, q)| p == q).count();
    let after = a[before..]
        .iter()
        .rev()
        .zip(b[before..].iter().rev())
        .take_while(|(p, q)| p == q)
        .count();
    let mut top = height;
    let mut bottom = 0;
    for item in a[before..a.len() - after]
        .iter()
        .chain(&b[before..b.len() - after])
    {
        let span = item.rows(scale);
        if span.is_empty() {
            continue;
        }
        top = top.min(span.start);
        bottom = bottom.max(span.end.min(height));
    }
    if top >= bottom || bottom - top == height {
        return None;
    }
    let rows = top..bottom;
    let mut page = new.clone();
    // Clipping through a retained outline can change even the pixels
    // far above that cut. Keep the entire extent of every retained object.
    let end = prune(&mut page.frame, &mut b.iter(), scale, &rows);
    if end < height {
        page.frame.size_mut().y = Abs::pt(end as f64 / scale as f64);
    }
    Some((page, rows))
}

#[test]
fn changing_an_accent_beside_a_large_outline_preserves_the_entire_page() {
    use crate::{Project, Session, protocol::Input};
    use typst_layout::PagedDocument;
    let entry = std::path::Path::new("main.typ");
    let mut world = Project::new(std::env::temp_dir(), entry);
    let mut compile = |edit: &str| {
        let text = format!(
            r#"#set page(width:321.2pt,height:197.1pt,margin:9pt,fill:none)
#set text(fill:blue.transparentize(40%))
#place(top+left,dy:12pt,dx:20pt,text(52pt)[Overprint])
Word{edit} word #lorem(39)"#
        );
        world.reset(vec![(entry.into(), Input::Text(text))], false, false);
        typst::compile::<PagedDocument>(&world)
            .output
            .unwrap()
            .pages()[0]
            .clone()
    };
    let old = compile("");
    let new = compile("e\u{301}");
    let scale = Session::scale(&new, 1700);
    let mut canvas = Session::paint(&old, scale);
    let (partial, rows) = redraw(&old, &new, scale as f32, canvas.height).unwrap();
    let patch = Session::paint(&partial, scale);
    canvas.replace_rows(2, &patch, rows);
    assert!(canvas == Session::paint(&new, scale));
}
