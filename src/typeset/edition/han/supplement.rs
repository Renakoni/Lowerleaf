//! Supply only missing, single-component TrueType outlines in a private preview.
//! All existing Han mappings must agree with the installed font.
use super::*;
use ttf_parser::{Face, GlyphId, Permissions, Tag, loca};

fn table<'a>(f: &Face<'a>, key: &[u8; 4]) -> Result<&'a [u8]> {
    f.raw_face()
        .table(Tag::from_bytes(key))
        .context("font table")
}

struct Shapes<'a> {
    data: &'a [u8],
    loc: loca::Table<'a>,
}
impl<'a> Shapes<'a> {
    fn read(f: &Face<'a>) -> Result<Self> {
        let count = f.number_of_glyphs();
        ensure!(count < u16::MAX);
        let loc = loca::Table::parse(
            count.try_into()?,
            f.tables().head.index_to_location_format,
            table(f, b"loca")?,
        )
        .context("glyph offsets")?;
        ensure!(loc.len() == count + 1);
        let data = table(f, b"glyf")?;
        Ok(Self { data, loc })
    }

    fn get(&self, id: GlyphId) -> Result<&'a [u8]> {
        let Some(range) = self.loc.glyph_range(id) else {
            return Ok(&[]);
        };
        self.data.get(range).context("glyph bounds")
    }
}

fn unpadded(mut bytes: &[u8]) -> &[u8] {
    while bytes.last() == Some(&0) {
        bytes = &bytes[..bytes.len() - 1];
    }
    bytes
}

fn metrics(f: &Face<'_>, id: GlyphId) -> Result<(u16, i16)> {
    Ok((
        f.glyph_hor_advance(id).context("advance")?,
        f.glyph_hor_side_bearing(id).context("bearing")?,
    ))
}

fn sum(data: &[u8]) -> u32 {
    data.as_chunks::<4>()
        .0
        .iter()
        .map(|b| u32::from_be_bytes(*b))
        .fold(0, u32::wrapping_add)
}

// Rebuild offsets and advances without renumbering any original glyph.
fn repack(old: &Face<'_>, local: &Face<'_>, ids: &BTreeSet<u16>) -> Result<Vec<u8>> {
    let a = Shapes::read(old)?;
    let b = Shapes::read(local)?;
    let n = old.number_of_glyphs();
    let mut outlines = Vec::new();
    let mut offsets = Vec::new();
    let mut advances = Vec::new();
    for i in 0..n {
        offsets.extend_from_slice(&(outlines.len() as u32).to_be_bytes());
        let id = GlyphId(i);
        let (bytes, (width, left)) = if ids.contains(&i) {
            let new = b.get(id)?;
            ensure!(a.get(id)?.is_empty() && new.len() >= 10 && new[0] < 0x80);
            let pair = metrics(local, id)?;
            ensure!(pair.0 == local.units_per_em() && metrics(old, id)?.0 == pair.0);
            (new, pair)
        } else {
            (a.get(id)?, metrics(old, id)?)
        };
        outlines.extend_from_slice(bytes);
        ensure!(outlines.len() <= 12 * 1024 * 1024);
        outlines.resize(outlines.len().next_multiple_of(2), 0);
        advances.extend_from_slice(&width.to_be_bytes());
        advances.extend_from_slice(&left.to_be_bytes());
    }
    offsets.extend_from_slice(&(outlines.len() as u32).to_be_bytes());
    let raw = old.raw_face();
    let mut out = raw
        .data
        .get(..12 + usize::from(raw.table_records.len()) * 16)
        .context("directory")?
        .to_vec();
    let mut start = None;
    for (i, row) in raw.table_records.into_iter().enumerate() {
        let tag = row.tag.to_bytes();
        let bytes = match &tag {
            b"glyf" => &outlines[..],
            b"loca" => &offsets,
            b"hmtx" => &advances,
            b"DSIG" => anyhow::bail!("signed font"),
            _ => table(old, &tag)?,
        };
        let offset = out.len();
        out.extend_from_slice(bytes);
        ensure!(out.len() <= 16 * 1024 * 1024);
        out.resize(out.len().next_multiple_of(4), 0);
        if &tag == b"head" {
            ensure!(bytes.len() >= 54);
            out[offset + 8..offset + 12].fill(0);
            out[offset + 50..offset + 52].copy_from_slice(&1u16.to_be_bytes());
            start = Some(offset + 8);
        } else if &tag == b"hhea" {
            ensure!(bytes.len() >= 36);
            out[offset + 34..offset + 36].copy_from_slice(&n.to_be_bytes());
        }
        let at = 12 + 16 * i + 4;
        let checksum = sum(&out[offset..]);
        out[at..at + 4].copy_from_slice(&checksum.to_be_bytes());
        out[at + 4..at + 8].copy_from_slice(&(offset as u32).to_be_bytes());
        out[at + 8..at + 12].copy_from_slice(&(bytes.len() as u32).to_be_bytes());
    }
    let at = start.context("head")?;
    let adjustment = 0xb1b0afbau32.wrapping_sub(sum(&out));
    out[at..at + 4].copy_from_slice(&adjustment.to_be_bytes());
    Ok(out)
}

pub(super) struct Additional {
    pub id: ObjectId,
    pub stream: lopdf::Stream,
    pub glyphs: BTreeSet<u16>,
}

pub(super) fn supply(
    pdf: &Document,
    desc: &Dictionary,
    encoding: &Encoding<'_>,
    text: &str,
) -> Result<(Vec<u16>, Additional)> {
    let name = desc.get(b"FontName")?.as_name()?;
    ensure!(name.get(6) == Some(&b'+') && name[..6].iter().all(u8::is_ascii_uppercase));
    let file = match &name[7..] {
        b"SimSun" => "simsun.ttc",
        b"SimHei" => "simhei.ttf",
        b"KaiTi" => "simkai.ttf",
        _ => anyhow::bail!("no matching local font"),
    };
    let dir = PathBuf::from(std::env::var_os("WINDIR").context("system fonts")?).join("Fonts");
    let path = dir.join(file);
    ensure!(path.is_absolute() && path.metadata()?.len() <= 64 * 1024 * 1024);
    let data = fs::read(path)?;
    let local = Face::parse(&data, 0).ok().context("system font")?;
    ensure!(
        matches!(
            local.permissions(),
            Some(Permissions::Installable | Permissions::Editable | Permissions::PreviewAndPrint)
        ) && local.is_subsetting_allowed()
            && local.is_outline_embedding_allowed()
            && !local.is_variable()
    );
    let id = desc.get(b"FontFile2")?.as_reference()?;
    let src = pdf.get_object(id)?.as_stream()?;
    let plain = src.get_plain_content()?;
    ensure!(plain.len() <= 8 * 1024 * 1024 && plain.starts_with(&[0, 1, 0, 0]));
    let old = Face::parse(&plain, 0).ok().context("embedded font")?;
    ensure!(
        old.units_per_em() == local.units_per_em()
            && old.number_of_glyphs() <= local.number_of_glyphs()
    );
    let Encoding::UnicodeMapEncoding(map) = encoding else {
        anyhow::bail!("mapping")
    };
    let a = Shapes::read(&old)?;
    let b = Shapes::read(&local)?;
    let mut checked = 0;
    for i in 1..old.number_of_glyphs() {
        let Some(unicode) = map.get(i.into(), 2) else {
            continue;
        };
        let [code] = unicode.as_slice() else { continue };
        let Some(ch) = char::from_u32((*code).into()).filter(|c| han(*c)) else {
            continue;
        };
        let id = GlyphId(i);
        ensure!(
            local.glyph_index(ch) == Some(id)
                && metrics(&old, id)? == metrics(&local, id)?
                && !a.get(id)?.is_empty()
                && unpadded(a.get(id)?) == unpadded(b.get(id)?)
        );
        checked += 1;
    }
    ensure!(checked >= 3);
    let mut ids = BTreeSet::new();
    let mut new = Vec::new();
    for ch in text.chars() {
        let gid = local.glyph_index(ch).context("missing glyph")?.0;
        ensure!(gid != 0 && gid < old.number_of_glyphs());
        if let Some(entries) = map.get_source_codes_for_unicode(&[ch as u16]) {
            ensure!(
                entries.len() == 1
                    && entries[0].code_len == 2
                    && entries[0].source_code == u32::from(gid)
            );
        } else {
            ensure!(map.get(gid.into(), 2).is_none());
            ids.insert(gid);
        }
        new.push(gid);
    }
    ensure!(!ids.is_empty());
    let raw = repack(&old, &local, &ids)?;
    let mut dict = Dictionary::new();
    dict.set("Length1", raw.len() as i64);
    Ok((
        new,
        Additional {
            id,
            stream: lopdf::Stream::new(dict, raw),
            glyphs: ids,
        },
    ))
}
