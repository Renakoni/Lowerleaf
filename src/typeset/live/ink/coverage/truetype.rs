//! Keep quadratic controls as off-curve points until after both transforms.
//! Scale parts and their offsets separately, then apply the font origin.
use ab_glyph::{Font, FontArc, GlyphId};
use fontdone::{
    fixed::ft_mul_fix,
    tt::{
        glyf::{GlyphOutline, load_glyph_scaled_no_hinting},
        loca::get_glyph_location,
    },
};
use ttf_parser::{Face, Tag};

pub(super) fn scaled(font: &FontArc, index: u32, id: GlyphId, unit: i32) -> Option<GlyphOutline> {
    let face = Face::parse(font.font_data(), index).ok()?;
    let table = |name| face.raw_face().table(Tag::from_bytes(name));
    let data = table(b"glyf")?;
    let loca = table(b"loca")?;
    if table(b"gvar").is_some() {
        return None;
    }
    let format = i16::from_be_bytes(table(b"head")?.get(50..52)?.try_into().ok()?);
    let origin = ft_mul_fix(left_origin(data, loca, format, &face, id.0)?, unit);
    let mut glyph =
        load_glyph_scaled_no_hinting(data, loca, format, id.0, &Default::default(), unit, unit)
            .ok()?;
    if origin != 0 {
        for p in &mut glyph.points {
            p.x = p.x.checked_sub(origin)?;
        }
    }
    Some(glyph)
}

// A compound can inherit the horizontal origin of a component. Follow the
// last USE_MY_METRICS flag at each level, as in ttgload.c.
fn left_origin(data: &[u8], loca: &[u8], format: i16, face: &Face<'_>, mut id: u16) -> Option<i32> {
    for _ in 0..32 {
        let entry = get_glyph_location(loca, id, format, data.len())?;
        let start = entry.offset as usize;
        let glyph = data.get(start..start.checked_add(entry.length as usize)?)?;
        let word = |at| Some(u16::from_be_bytes(glyph.get(at..at + 2)?.try_into().ok()?));
        let mut inherited = None;
        if (word(0)? as i16) < 0 {
            let mut p = 10;
            loop {
                let flags = word(p)?;
                if flags & 0x0200 != 0 {
                    inherited = Some(word(p + 2)?);
                }
                if flags & 0x0020 == 0 {
                    break;
                }
                p += 4 + if flags & 1 != 0 { 4 } else { 2 };
                p += match flags & 0xc8 {
                    0 => 0,
                    8 => 2,
                    64 => 4,
                    128 => 8,
                    _ => return None,
                };
            }
        }
        if let Some(component) = inherited {
            id = component;
        } else {
            let left = face.glyph_hor_side_bearing(ttf_parser::GlyphId(id))?;
            return Some(i32::from(word(2)? as i16) - i32::from(left));
        }
    }
    None
}
