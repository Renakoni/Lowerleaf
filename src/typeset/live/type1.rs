//! Use the actual CM and AMS character programs installed with TeX.
//! Their encoded byte is a font slot, not a Unicode code point.
use ab_glyph::{GlyphId, OutlineCurve, point};
use stet_fonts::{
    PathSegment,
    charstring::execute_charstring,
    type1_parser::{Type1Font, parse_type1},
};

pub(super) fn read(mut data: &[u8]) -> Option<Type1Font> {
    // Strip PFB segment headers to obtain the header and raw eexec data.
    let mut bytes = Vec::new();
    while !data.starts_with(&[0x80, 3]) {
        if !matches!(data, [0x80, 1 | 2, ..]) {
            return None;
        }
        let len = u32::from_le_bytes(data.get(2..6)?.try_into().ok()?) as usize;
        let (block, tail) = data[6..].split_at_checked(len)?;
        bytes.extend_from_slice(block);
        data = tail;
    }
    let font = parse_type1(&bytes).ok()?;
    (font.paint_type == 0 && font.font_matrix == [0.001, 0., 0., 0.001, 0., 0.]).then_some(font)
}

pub(super) fn outline(font: &Type1Font, glyph: GlyphId) -> Option<Vec<OutlineCurve>> {
    let name = font.encoding.get(usize::from(glyph.0))?;
    if name == ".notdef" {
        return None;
    }
    let cs =
        execute_charstring(font.charstrings.get(name)?, &font.subrs, font.len_iv, false).ok()?;
    if cs.seac.is_some() {
        return None;
    }
    let include = |x: f64, y: f64| point(x as f32, y as f32);
    let mut curves = Vec::with_capacity(cs.path.segments.len());
    let (mut first, mut from) = (None, None);
    for part in cs.path.segments {
        let end = match part {
            PathSegment::MoveTo(x, y) => {
                let p = include(x, y);
                first = Some(p);
                p
            }
            PathSegment::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x3,
                y3,
            } => {
                let p = include(x3, y3);
                curves.push(OutlineCurve::Cubic(
                    from?,
                    include(x1, y1),
                    include(x2, y2),
                    p,
                ));
                p
            }
            PathSegment::LineTo(x, y) => {
                let p = include(x, y);
                curves.push(OutlineCurve::Line(from?, p));
                p
            }
            PathSegment::ClosePath => {
                curves.push(OutlineCurve::Line(from?, first?));
                first?
            }
        };
        from = Some(end);
    }
    Some(curves)
}
