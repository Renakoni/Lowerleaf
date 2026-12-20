//! Convert unhinted TeX contours to the PDF renderer's two fixed-point scales.
use super::{Face, GlyphId, Mask, PxScale};
use ab_glyph::{Font, OutlineCurve, Point};
use fontdone::{
    fixed::{ft_div_fix, ft_mul_fix},
    grays::rasterize_shifted_in_box_to,
    outline::{Outline, OutlinePoint},
};

mod truetype;

pub(super) fn render(face: &Face, id: GlyphId, scale: PxScale, phase: u8) -> Option<Mask> {
    let units = match face {
        Face::OpenType(font, ..) => font.units_per_em()? as i32,
        Face::Type1(_) => 1000,
    };
    if units <= 0 {
        return None;
    }
    // The font is first sized at a whole pixel height. Scale that result
    // to the requested horizontal and vertical sizes before applying phase.
    let height = scale.y.round().max(1.) as i32;
    let unit = ft_div_fix(height.checked_mul(64)?, units);
    let matrix = [scale.x, scale.y].map(|v| (f64::from(v) * 65536. / f64::from(height)) as i32);
    let glyph = match face {
        Face::OpenType(font, _, index) => truetype::scaled(font, *index, id, unit),
        Face::Type1(_) => None,
    };
    let scaled = glyph.is_some();
    let coord = |x: f32, m| {
        let p = if scaled {
            x as i32
        } else {
            ft_mul_fix(x.round() as i32, unit)
        };
        ft_mul_fix(p, m)
    };
    let mut outline = Outline::default();
    let mut lo = [i32::MAX; 2];
    let mut hi = [i32::MIN; 2];
    let mut add = |p: Point, tag| {
        let x = coord(p.x, matrix[0]).checked_add(i32::from(phase) * 16)?;
        let y = coord(p.y, matrix[1]);
        lo = [lo[0].min(x), lo[1].min(y)];
        hi = [hi[0].max(x), hi[1].max(y)];
        outline.points.push(OutlinePoint {
            x,
            y,
            on_curve: tag == 1,
        });
        outline.tags.push(tag);
        Some(())
    };
    if let Some(raw) = glyph {
        if raw.points.is_empty() {
            return None;
        }
        for p in raw.points {
            add(
                Point {
                    x: p.x as f32,
                    y: p.y as f32,
                },
                u8::from(p.on_curve),
            )?;
        }
        for i in raw.end_pts_of_contours {
            outline.contours.push(i.try_into().ok()?);
        }
    } else {
        let curves = match face {
            Face::OpenType(font, ..) => font.outline(id)?.curves,
            Face::Type1(font) => super::super::type1::outline(font, id)?,
        };
        if curves.is_empty() {
            return None;
        }
        let mut prev = None;
        let mut count = 0usize;
        for curve in curves {
            let (from, to) = match curve {
                OutlineCurve::Line(a, b)
                | OutlineCurve::Quad(a, _, b)
                | OutlineCurve::Cubic(a, _, _, b) => (a, b),
            };
            if Some(from) != prev {
                if count > 0 {
                    outline.contours.push(i16::try_from(count - 1).ok()?);
                }
                add(from, 1)?;
                count += 1;
            }
            match curve {
                OutlineCurve::Line(..) => {}
                OutlineCurve::Quad(_, p, _) => {
                    add(p, 0)?;
                    count += 1;
                }
                OutlineCurve::Cubic(_, p, q, _) => {
                    add(p, 2)?;
                    add(q, 2)?;
                    count += 2;
                }
            }
            add(to, 1)?;
            count += 1;
            prev = Some(to);
        }
        outline.contours.push(i16::try_from(count - 1).ok()?);
    }
    outline.n_contours = outline.contours.len() as i32;
    let [l, b] = lo.map(|p| p >> 6);
    let [r, t] = [hi[0].checked_add(63)? >> 6, hi[1].checked_add(63)? >> 6];
    let (width, height) = ((r - l) as usize, (t - b) as usize);
    if width == 0 || height == 0 {
        return None;
    }
    // Translate to bitmap coordinates before implicit midpoints are
    // truncated toward zero, even for descenders or a negative bearing.
    for p in &mut outline.points {
        p.x = p.x.checked_sub(l * 64)?;
        p.y = p.y.checked_sub(b * 64)?;
    }
    let mut alpha = super::pixels(width, height, 0)?;
    rasterize_shifted_in_box_to(
        &outline,
        0,
        0,
        width,
        height,
        &mut alpha,
        width,
        1,
        0,
        0,
        r - l,
        0,
        t - b,
    )
    .ok()?;
    Some(Mask {
        offset: [l as f32, -t as f32],
        width,
        alpha,
    })
}
