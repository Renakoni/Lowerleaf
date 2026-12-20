//! The private XeTeX worker mixes OpenType runs and traditional DVI math
//! characters. Each classic character advances h by its TeX width in sp.
//! The DVI registers reset on BOP, but font definitions survive page breaks.
use super::{GlyphId, Mark, fonts::Fonts, fs, ink::Face};
use crate::typeset::live::BP;
use std::collections::HashMap;

pub(super) struct Xdv {
    classic: HashMap<(u32, u8), Option<i64>>,
    pub(super) fonts: Fonts,
    loaded: HashMap<u32, (String, f32)>,
}

fn glyph_width(font: &Face, id: GlyphId) -> Option<i64> {
    let Face::Type1(f) = font else { return None };
    let name = f.encoding.get(usize::from(id.0))?;
    let w = stet_fonts::charstring::execute_charstring(
        f.charstrings.get(name)?,
        &f.subrs,
        f.len_iv,
        false,
    )
    .ok()?
    .width_x;
    // xdvipdfmx emits Type 1 widths to the nearest tenth of a unit.
    (0.05..10000.)
        .contains(&w)
        .then(|| (w * 10.).round() as i64)
}

struct Input<'a>(&'a [u8]);
impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (got, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(got)
    }
    fn unsigned(&mut self, n: u8) -> Option<u32> {
        Some(
            self.take(n as usize)?
                .iter()
                .fold(0, |v, &b| v << 8 | u32::from(b)),
        )
    }
    fn signed(&mut self, n: u8) -> Option<i64> {
        let shift = 32 - 8 * n;
        Some(i64::from(((self.unsigned(n)? << shift) as i32) >> shift))
    }
    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn name(&mut self) -> Option<String> {
        let len = self.byte()? as usize;
        Some(std::str::from_utf8(self.take(len)?).ok()?.to_owned())
    }
}

impl Xdv {
    pub(super) fn new(fonts: Fonts) -> Self {
        Self {
            fonts,
            classic: HashMap::new(),
            loaded: HashMap::new(),
        }
    }

    pub(super) fn decode(
        &mut self,
        bytes: &[u8],
        id: usize,
        rules: &mut Vec<crate::typeset::live::Box2>,
        overflow: &mut Vec<[f32; 3]>,
    ) -> Option<Vec<Mark>> {
        // Only the tail of the ASCII padding special and EOP can precede BOP.
        let bop = if id == 1 {
            if !bytes.starts_with(&[247, 7]) {
                return None;
            }
            15 + *bytes.get(14)? as usize
        } else {
            bytes.iter().position(|&b| b == 139)?
        };
        let mut data = Input(bytes.get(bop..)?);
        if data.byte()? != 139 {
            return None;
        }
        data.take(44)?;
        // Keep reading font definitions after a missing glyph or an unsupported
        // face. Discard this whole page, but allow the next edit to recover.
        let mut marks = Vec::new();
        let mut valid = true;
        let mut restart = false;
        let mut stack = Vec::new();
        let mut font = 0;
        // h, v and the four reusable movement registers w, x, y, z.
        let mut pos = [0_i64; 6];
        loop {
            let op = data.byte()?;
            match op {
                0..=128 => {
                    let code = if op == 128 { data.byte()? } else { op };
                    if let Some((name, size)) = self.loaded.get(&font)
                        && let Some((gid, advance)) = self.fonts.classic(name, code, *size)
                        && let Some(face) = self.fonts.faces.get(name)
                        && let Some(mut mark) = Mark::new(
                            face,
                            gid,
                            pos[0] as f32 * BP,
                            pos[1] as f32 * BP,
                            [*size; 2],
                        )
                    {
                        let width = self
                            .classic
                            .entry((font, code))
                            .or_insert_with(|| glyph_width(face, gid));
                        mark.set_xdv(
                            pos[0],
                            pos[1],
                            std::mem::take(&mut restart),
                            width.map(|w| (w, advance as i64)),
                        );
                        marks.push(mark);
                        pos[0] += advance as i64;
                    } else {
                        valid = false;
                    }
                }
                132 | 137 => {
                    let (h, w) = (data.signed(4)?, data.signed(4)?);
                    if w == 1 && h > 0 {
                        // The diagnostic rule must have a matching TeX warning.
                        overflow.push([pos[0], pos[1] - h, pos[1]].map(|v| v as f32 * BP));
                    } else if w > 0 && h > 0 {
                        restart = true;
                        rules.push([pos[0], pos[1] - h, pos[0] + w, pos[1]].map(|v| v as f32 * BP));
                    }
                    if op == 132 {
                        pos[0] += w;
                    }
                }
                141 => stack.push(pos),
                142 => pos = stack.pop()?,
                143..=146 => pos[0] += data.signed(op - 142)?,
                157..=160 => pos[1] += data.signed(op - 156)?,
                147..=156 | 161..=170 => {
                    let vertical = op >= 161;
                    let offset = op - if vertical { 161 } else { 147 };
                    let index = if vertical { 4 } else { 2 } + usize::from(offset / 5);
                    if offset % 5 != 0 {
                        pos[index] = data.signed(offset % 5)?;
                    }
                    pos[usize::from(vertical)] += pos[index];
                }
                171..=234 => font = u32::from(op - 171),
                235..=238 => font = data.unsigned(op - 234)?,
                239..=242 => {
                    let n = data.unsigned(op - 238)? as usize;
                    let payload = data.take(n)?;
                    if let Some(tag) = payload.strip_prefix(b"LLEND") {
                        if !valid {
                            marks.clear();
                        }
                        return (tag == id.to_string().as_bytes()).then_some(marks);
                    }
                }
                243..=246 => {
                    let num = data.unsigned(op - 242)?;
                    data.take(4)?;
                    let size = data.unsigned(4)? as f32 * BP;
                    data.take(4)?;
                    if data.byte()? != 0 {
                        return None;
                    }
                    self.loaded.insert(num, (data.name()?, size));
                }
                252 => {
                    let num = data.unsigned(4)?;
                    let size = data.unsigned(4)? as f32 * BP;
                    let flags = data.unsigned(2)?;
                    let name = data.name()?;
                    let index = data.unsigned(4)?;
                    // Vertical has no payload. Color, extension, slant and
                    // fake bold each add a 32-bit value after the face index.
                    if flags & !0x7300 != 0 {
                        return None;
                    }
                    data.take(4 * (flags & 0x7200).count_ones() as usize)?;
                    if flags != 0 || index != 0 {
                        self.loaded.remove(&num);
                        continue;
                    }
                    if !self.fonts.faces.contains_key(&name)
                        && let Ok(bytes) = fs::read(&name)
                        && let Some(face) = Face::open(bytes, index)
                    {
                        self.fonts.faces.insert(name.clone(), face);
                    }
                    self.loaded.insert(num, (name, size));
                }
                253 | 254 => {
                    if op == 254 {
                        let chars = data.unsigned(2)?;
                        data.take(chars as usize * 2)?;
                    }
                    let width = data.signed(4)?;
                    let n = data.unsigned(2)? as usize;
                    let mut offsets = Input(data.take(n * 8)?);
                    let mut ids = Input(data.take(n * 2)?);
                    if let Some((name, size)) = self.loaded.get(&font)
                        && let Some(face) = self.fonts.faces.get(name)
                    {
                        for _ in 0..n {
                            let x = pos[0] + offsets.signed(4)?;
                            let y = pos[1] + offsets.signed(4)?;
                            let gid = GlyphId(ids.unsigned(2)? as u16);
                            let Some(mut mark) =
                                Mark::new(face, gid, x as f32 * BP, y as f32 * BP, [*size; 2])
                            else {
                                valid = false;
                                break;
                            };
                            mark.set_xdv(x, y, std::mem::take(&mut restart), None);
                            marks.push(mark);
                        }
                    } else {
                        valid = false;
                    }
                    pos[0] += width;
                }
                _ => return None,
            }
        }
    }
}
