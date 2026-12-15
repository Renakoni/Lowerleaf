//! pdfTeX + CTEX may split one TrueType family into 256-character banks.
//! Use only full-width glyphs already present in the current page's resources.
use super::*;
use lopdf::content::Content;
use std::collections::BTreeMap;
use ttf_parser::{Face, PlatformId};

struct Bank<'a> {
    face: &'a Dictionary,
    family: &'a [u8],
    base: u16,
}

impl<'a> Bank<'a> {
    fn read(pdf: &'a Document, face: &'a Dictionary) -> Result<Self> {
        ensure!(
            face.get(b"Subtype")?.as_name()? == b"TrueType"
                && !face.has(b"Encoding")
                && face.has(b"ToUnicode")
        );
        let desc = face.get_deref(b"FontDescriptor", pdf)?.as_dict()?;
        let name = face.get(b"BaseFont")?.as_name()?;
        ensure!(
            name.get(6) == Some(&b'+')
                && name[..6].iter().all(u8::is_ascii_uppercase)
                && name == desc.get(b"FontName")?.as_name()?
                && desc.get(b"Flags")?.as_i64()? & 36 == 4
        );
        let Encoding::UnicodeMapEncoding(map) = face.get_font_encoding(pdf)? else {
            anyhow::bail!("encoding")
        };
        let base = map
            .get(0, 1)
            .and_then(|v| v.first().copied())
            .context("bank")?;
        ensure!(
            base & 255 == 0
                && (0..256u16).all(|i| map.get(i.into(), 1).as_deref() == Some(&[base + i][..]))
        );
        Ok(Self {
            face,
            family: &name[7..],
            base,
        })
    }

    fn check(&self, pdf: &Document, c: char) -> Result<()> {
        let slot = c as u8;
        let start = self.face.get(b"FirstChar")?.as_i64()?;
        let end = self.face.get(b"LastChar")?.as_i64()?;
        ensure!(
            u16::from(slot) + self.base == c as u16
                && (0..=255).contains(&start)
                && (start..=end).contains(&i64::from(slot))
        );
        let widths = self.face.get_deref(b"Widths", pdf)?.as_array()?;
        ensure!(
            widths
                .get((i64::from(slot) - start) as usize)
                .context("width")?
                .as_float()?
                == 1000.
        );
        let desc = self.face.get_deref(b"FontDescriptor", pdf)?.as_dict()?;
        let stream = desc
            .get_deref(b"FontFile2", pdf)?
            .as_stream()?
            .get_plain_content()?;
        let font = Face::parse(&stream, 0).ok().context("embedded face")?;
        let tables = font.tables().cmap.context("font cmap")?.subtables;
        // A PDF ToUnicode map and a nonzero Widths entry do not guarantee ink.
        let glyph = |platform: PlatformId, code: u32| {
            tables
                .into_iter()
                .find(|t| t.platform_id == platform && t.encoding_id == 0)?
                .glyph_index(code)
        };
        let id = glyph(PlatformId::Macintosh, slot.into()).context("empty slot")?;
        ensure!(
            glyph(PlatformId::Windows, 0xf000 + u32::from(slot)) == Some(id)
                && font.glyph_hor_advance(id) == Some(font.units_per_em())
                && font.glyph_bounding_box(id).is_some()
        );
        Ok(())
    }
}

struct Letter<'a> {
    run: usize,
    c: char,
    tf: usize,
    bank: &'a Bank<'a>,
    op: usize,
    part: usize,
    index: usize,
}

pub(super) fn substitute(
    pdf: &Document,
    page: ObjectId,
    data: &[u8],
    change: &Change,
) -> Result<Sheet> {
    let banks: BTreeMap<_, _> = pdf
        .get_page_fonts(page)?
        .into_iter()
        .filter_map(|(k, v)| Some((k, Bank::read(pdf, v).ok()?)))
        .collect();
    ensure!(!banks.is_empty(), "no banks");
    let mut content = Content::decode(data)?;
    let mut letters = Vec::new();
    let mut active = None;
    let mut run = 0;
    for (op, item) in content.operations.iter().enumerate() {
        match item.operator.as_str() {
            "Tf" => {
                let [name, size] = item.operands.as_slice() else {
                    anyhow::bail!("font")
                };
                ensure!(size.as_float()? > 0.);
                active = banks.get(name.as_name()?).map(|bank| (op, bank));
            }
            "TJ" if active.is_some() => {
                let (tf, bank) = active.context("font")?;
                let [array] = item.operands.as_slice() else {
                    anyhow::bail!("text")
                };
                for (part, x) in array.as_array()?.iter().enumerate() {
                    if let Ok(bytes) = x.as_str() {
                        for (index, &b) in bytes.iter().enumerate() {
                            let c = char::from_u32(u32::from(bank.base) + u32::from(b))
                                .context("slot")?;
                            letters.push(Letter {
                                run,
                                c,
                                tf,
                                bank,
                                op,
                                part,
                                index,
                            });
                        }
                    }
                }
            }
            "BT" | "ET" | "q" | "Q" => {
                active = None;
                run += 1;
            }
            "BI" => anyhow::bail!("inline image"),
            _ => run += 1,
        }
    }
    let mut matches = letters.windows(change.context.chars().count()).filter(|s| {
        s.iter().map(|x| x.c).eq(change.context.chars())
            && s.iter().all(|x| {
                x.run == s[0].run
                    && x.bank.family == s[0].bank.family
                    && content.operations[x.tf].operands[1]
                        == content.operations[s[0].tf].operands[1]
            })
    });
    let found = matches.next().context("no consecutive slots")?;
    ensure!(matches.next().is_none(), "ambiguous slots");
    let original = content.encode()?;
    // Insertions occur from right to left, leaving earlier indexes intact.
    let items = found[change.skip..]
        .iter()
        .zip(change.text.chars())
        .collect::<Vec<_>>();
    for (pos, c) in items.into_iter().rev() {
        pos.bank.check(pdf, pos.c)?;
        let mut candidates = banks
            .iter()
            .filter(|(_, b)| b.family == pos.bank.family && b.base == (c as u16 & 0xff00));
        let (name, target) = candidates.next().context("missing bank")?;
        ensure!(candidates.next().is_none());
        target.check(pdf, c)?;
        let ops = &mut content.operations;
        let parts = ops[pos.op].operands[0].as_array_mut()?;
        parts[pos.part].as_str_mut()?[pos.index] = c as u8;
        if !std::ptr::eq(target, pos.bank) {
            ensure!(
                parts
                    .iter()
                    .filter_map(|x| x.as_str().ok())
                    .map(|v| v.len())
                    .sum::<usize>()
                    == 1
            );
            let old = ops[pos.tf].clone();
            let mut next = old.clone();
            next.operands[0] = Object::Name(name.clone());
            ops.insert(pos.op + 1, old);
            ops.insert(pos.op, next);
        }
    }
    Ok(Sheet {
        data: content.encode()?,
        original: Some(original),
        extra: None,
    })
}
