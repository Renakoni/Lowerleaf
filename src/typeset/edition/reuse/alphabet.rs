//! A direct one-byte Type 1 subset in a pdfTeX document.
//! Permit additions/removals of unused Latin letters only. Extracted
//! words use explicit widths and character mappings. The outlines in
//! the encrypted portion of a Type 1 program can change independently.
use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Packed {
    // An object stream can never double as page data; the metrics, descriptor
    // and font file must have a single owner in both editions.
    pub(super) containers: Vec<ObjectId>,
    pub(super) private: Vec<ObjectId>,
    // Differences that still require a page dependency check.
    pub(super) extra: Vec<ObjectId>,
}
struct Font {
    common: Vec<u8>,
    private: [ObjectId; 3],
    slots: Vec<Option<Vec<u8>>>,
}

fn decode(stream: &lopdf::Stream) -> Result<std::borrow::Cow<'_, [u8]>> {
    use std::io::Read;
    if !stream.dict.has(b"Filter") {
        ensure!(!stream.dict.has(b"DecodeParms"));
        return Ok(stream.content.as_slice().into());
    }
    ensure!(
        stream.dict.get(b"Filter")?.as_name()? == b"FlateDecode"
            && !stream.dict.has(b"DecodeParms")
    );
    let mut decoder = flate2::read::ZlibDecoder::new(stream.content.as_slice());
    let mut data = Vec::new();
    decoder.read_to_end(&mut data)?;
    ensure!(decoder.total_in() == stream.content.len() as u64);
    Ok(data.into())
}
type Table = BTreeMap<ObjectId, Vec<u8>>;

fn unpack(doc: &Document, id: ObjectId) -> Result<Table> {
    let stream = doc.get_object(id)?.as_stream()?;
    ensure!(stream.dict.has_type(b"ObjStm") && !stream.dict.has(b"Extends"));
    let first = usize::try_from(stream.dict.get(b"First")?.as_i64()?)?;
    let buffer = decode(stream)?;
    let header = std::str::from_utf8(buffer.get(..first).context("header")?)?;
    let data = &buffer[first..];
    let fields = header
        .split_ascii_whitespace()
        .map(str::parse::<usize>)
        .collect::<Result<Vec<_>, _>>()?;
    let (pairs, tail) = fields.as_chunks::<2>();
    ensure!(
        tail.is_empty()
            && pairs.len() == usize::try_from(stream.dict.get(b"N")?.as_i64()?)?
            && pairs.first().is_some_and(|p| p[1] == 0)
    );
    let mut table = Table::new();
    for (i, &[n, start]) in pairs.iter().enumerate() {
        let n = u32::try_from(n)?;
        ensure!(
            matches!(doc.reference_table.get(n),Some(XrefEntry::Compressed{container,index}) if *container==id.0 && usize::from(*index)==i)
        );
        let end = pairs.get(i + 1).map_or(data.len(), |p| p[1]);
        let bytes = data.get(start..end).context("offsets")?;
        ensure!(!bytes.is_empty() && table.insert((n, 0), bytes.to_vec()).is_none());
    }
    Ok(table)
}

fn font(doc: &Document, id: ObjectId, raw: &Table) -> Result<Font> {
    let face = doc.get_dictionary(id)?;
    ensure!(face.get(b"Subtype")?.as_name()? == b"Type1" && !face.has(b"Encoding"));
    doc.get_object(face.get(b"ToUnicode")?.as_reference()?)?
        .as_stream()?;
    let desc_id = face.get(b"FontDescriptor")?.as_reference()?;
    let desc = doc.get_dictionary(desc_id)?;
    let name = face.get(b"BaseFont")?.as_name()?;
    ensure!(
        desc.has_type(b"FontDescriptor")
            && desc.get(b"FontName")?.as_name()? == name
            && name.get(6) == Some(&b'+')
            && name.len() > 7
            && name[7..]
                .iter()
                .all(|x| x.is_ascii_alphanumeric() || b"._-".contains(x))
            && name[..6].iter().all(u8::is_ascii_uppercase)
    );
    let tag = std::str::from_utf8(name)?;
    let file = desc.get(b"FontFile")?.as_reference()?;
    let widths = face.get(b"Widths")?.as_reference()?;
    ensure!(raw.keys().all(|k| [id, desc_id, widths].contains(k)));
    let lo = u8::try_from(face.get(b"FirstChar")?.as_i64()?)?;
    let hi = u8::try_from(face.get(b"LastChar")?.as_i64()?)?;
    ensure!(lo <= hi);
    // Preserve exact decimal spellings. A parsed f32 can collapse distinct widths.
    let mut common = Vec::new();
    for key in [id, desc_id] {
        let source = std::str::from_utf8(raw.get(&key).context("missing font object")?)?;
        for line in source.lines() {
            if line == format!("/BaseFont /{tag}") || line == format!("/FontName /{tag}") {
                common.extend_from_slice(&name[6..]);
            } else if line == format!("/FirstChar {lo}") || line == format!("/LastChar {hi}") {
                common.extend_from_slice(line.split_once(' ').unwrap().0.as_bytes());
            } else if let Some(names) = line
                .strip_prefix("/CharSet (")
                .and_then(|v| v.strip_suffix(')'))
            {
                ensure!(
                    key == desc_id
                        && names
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b))
                );
            } else {
                common.extend_from_slice(line.as_bytes());
            }
            common.push(b'\n');
        }
    }
    let mut slots = vec![None; 256];
    if let Some(bytes) = raw.get(&widths) {
        let data = bytes
            .trim_ascii()
            .strip_prefix(b"[")
            .and_then(|v| v.strip_suffix(b"]"))
            .context("widths")?;
        let mut it = data
            .split(u8::is_ascii_whitespace)
            .filter(|v| !v.is_empty());
        for n in lo..=hi {
            let token = it.next().context("width")?;
            ensure!(
                token.iter().all(|x| x.is_ascii_digit() || *x == b'.')
                    && std::str::from_utf8(token)?.parse::<f64>()?.is_finite()
            );
            slots[usize::from(n)] = Some(token.to_vec());
        }
        ensure!(it.next().is_none());
    } else {
        common.extend_from_slice(&[lo, hi]);
    }
    let stream = doc.get_object(file)?.as_stream()?;
    ensure!(stream.dict.iter().all(|(k, _)| matches!(
        k.as_slice(),
        b"Length" | b"Length1" | b"Length2" | b"Length3" | b"Filter"
    )));
    let bytes = decode(stream)?;
    let n = usize::try_from(stream.dict.get(b"Length1")?.as_i64()?)?;
    let header = std::str::from_utf8(bytes.get(..n).context("header")?)?;
    let (prefix, encoding) = header
        .split_once("/Encoding 256 array\n0 1 255 {1 index exch /.notdef put} for\n")
        .context("encoding")?;
    let encoding = encoding
        .strip_suffix("readonly def\ncurrentdict end\ncurrentfile eexec\n")
        .context("end")?;
    ensure!(
        prefix.starts_with("%!PS-AdobeFont-")
            && !prefix.contains("/Encoding")
            && prefix.matches("/FontName").count() == 1
    );
    let marker = format!("/FontName /{tag} def\n");
    let (before, after) = prefix.split_once(&marker).context("name")?;
    common.extend_from_slice(before.as_bytes());
    common.push(0);
    common.extend_from_slice(after.as_bytes());
    for row in encoding.lines() {
        let (n, g) = row
            .strip_prefix("dup ")
            .and_then(|v| v.strip_suffix(" put"))
            .and_then(|v| v.split_once(" /"))
            .context("slot")?;
        let index = n.parse::<u8>()?;
        ensure!(
            (lo..=hi).contains(&index)
                && !g.is_empty()
                && g.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        );
        let entry = slots[usize::from(index)].get_or_insert_with(Vec::new);
        ensure!(!entry.contains(&b'/'));
        entry.push(b'/');
        entry.extend_from_slice(g.as_bytes());
    }
    Ok(Font {
        common,
        private: [file, desc_id, widths],
        slots,
    })
}

// For ASCII letters check both direct bytes and quoted literal bytes.
// A value >=64 in a PDF literal can come from its own byte or
// from exactly three octal digits. Reject possible hex strings wholesale.
fn clear(bytes: &[u8], changed: &[bool; 256]) -> bool {
    for (i, &c) in bytes.iter().enumerate() {
        if c == b'<' || changed[usize::from(c)] {
            return false;
        }
        if c == b'\\'
            && let Some(digits) = bytes.get(i + 1..i + 4)
            && digits.iter().all(|d| (b'0'..=b'7').contains(d))
        {
            let code = digits.iter().fold(0u8, |x, &b| (x << 3) | (b - b'0'));
            if changed[usize::from(code)] {
                return false;
            }
        }
    }
    true
}

pub(super) fn isolate(a: &Document, b: &Document, changes: &mut Vec<ObjectId>) -> Result<Packed> {
    let mut left = Table::new();
    let mut right = Table::new();
    let mut containers = Vec::new();
    for &id in changes.iter() {
        let obj = a.get_object(id)?.as_stream()?;
        if !obj.dict.has_type(b"ObjStm") {
            continue;
        }
        let first = unpack(a, id)?;
        let mut second = unpack(b, id)?;
        ensure!(first.keys().eq(second.keys()));
        for (k, original) in first {
            let next = second.remove(&k).context("new object")?;
            if original != next {
                left.insert(k, original);
                right.insert(k, next);
            }
        }
        containers.push(id);
    }
    if containers.is_empty() {
        return Ok(Packed::default());
    }
    let Some(&id) = left
        .keys()
        .find(|k| a.get_dictionary(**k).is_ok_and(|f| f.has_type(b"Font")))
    else {
        changes.retain(|n| !containers.contains(n));
        return Ok(Packed {
            containers,
            extra: left.into_keys().collect(),
            ..Default::default()
        });
    };
    ensure!((2..=3).contains(&left.len()));
    let x = font(a, id, &left)?;
    let y = font(b, id, &right)?;
    let file = x.private[0];
    ensure!(x.common == y.common && x.private == y.private && changes.contains(&file));
    let mut changed = [false; 256];
    for (code, (s, t)) in x.slots.iter().zip(&y.slots).enumerate() {
        if s == t {
            continue;
        }
        let add = |old: &Option<Vec<u8>>, new: &Option<Vec<u8>>| {
            old.as_deref().is_none_or(|v| v == b"0")
                && new
                    .as_deref()
                    .is_some_and(|v| v.ends_with(&[b'/', code as u8]))
        };
        ensure!((code as u8).is_ascii_alphabetic() && (add(s, t) || add(t, s)));
        changed[code] = true;
    }
    ensure!(changed.contains(&true));
    changes.retain(|n| !containers.contains(n) && n != &file);
    ensure!(!changes.is_empty());
    let info = a.trailer.get(b"Info")?.as_reference()?;
    for doc in [a, b] {
        let pdf = doc.get_dictionary(info)?.get(b"Producer")?.as_str()?;
        ensure!(pdf.starts_with(b"pdfTeX-"));
    }
    for page in a.page_iter() {
        let p = a.get_dictionary(page)?;
        ensure!(!p.has(b"Annots"));
        let res = p.get_deref(b"Resources", a)?.as_dict()?;
        ensure!(
            res.iter()
                .all(|(k, _)| matches!(k.as_slice(), b"ProcSet" | b"Font" | b"XObject"))
        );
        for (_, v) in res.get_deref(b"Font", a)?.as_dict()?.iter() {
            let face = a.dereference(v)?.1.as_dict()?;
            ensure!(face.get(b"Subtype")?.as_name()? == b"Type1");
        }
        if res.has(b"XObject") {
            for (_, v) in res.get_deref(b"XObject", a)?.as_dict()?.iter() {
                let image = a.dereference(v)?.1.as_stream()?;
                ensure!(image.dict.get(b"Subtype")?.as_name()? == b"Image");
            }
        }
        let id = p.get(b"Contents")?.as_reference()?;
        if !changes.contains(&id) {
            let s = a.get_object(id)?.as_stream()?;
            ensure!(
                s.dict.get(b"Filter")?.as_name()? == b"FlateDecode"
                    && s.dict
                        .iter()
                        .all(|(k, _)| matches!(k.as_slice(), b"Length" | b"Filter"))
            );
            let bytes = decode(s)?;
            ensure!(clear(&bytes, &changed));
        }
    }
    Ok(Packed {
        containers,
        private: x.private.into(),
        extra: Vec::new(),
    })
}
