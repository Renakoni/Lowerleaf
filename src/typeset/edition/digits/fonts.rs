//! A pdfTeX subset may have metrics for a digit without its outline.
//! Only use the matching installed program in a disposable preview.
use super::*;

#[cfg(windows)]
pub(crate) fn sources(files: &str) -> Vec<PathBuf> {
    let Some(root) = crate::typeset::texlive::type_one() else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for line in files.lines().filter(|s| s.ends_with(".pfb")) {
        let Some(s) = line.strip_prefix("INPUT ") else {
            continue;
        };
        let Ok(rel) = Path::new(s).strip_prefix(&root) else {
            continue;
        };
        if !rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
            || !rel.to_str().is_some_and(|x| {
                x.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"/\\._-".contains(&c))
            })
        {
            continue;
        }
        let file = root.join(rel);
        if result.len() < 64 && !result.contains(&file) {
            result.push(file);
        }
    }
    result
}

#[cfg(not(windows))]
pub(crate) fn sources(_: &str) -> Vec<PathBuf> {
    Vec::new()
}

// PFB has ASCII, encrypted binary and ASCII trailer records. The PDF
// stream must contain only their payloads and three separate lengths.
fn unpack(bytes: &[u8], name: &str, prior: &[u8], digits: &str) -> Option<Stream> {
    let mut raw = bytes;
    let mut dict = Dictionary::new();
    let mut all = Vec::new();
    for (flag, field) in [(1, "Length1"), (2, "Length2"), (1, "Length3")] {
        let start = all.len();
        while let Some(tail) = raw.strip_prefix(&[0x80, flag]) {
            let len = u32::from_le_bytes(tail.get(..4)?.try_into().ok()?) as usize;
            all.extend_from_slice(tail.get(4..4 + len)?);
            raw = &tail[4 + len..];
        }
        let len = all.len() - start;
        if len == 0 {
            return None;
        }
        dict.set(field, len as i64);
        if start == 0 {
            if prior.get(..80)? != all.get(..80)? {
                return None;
            }
            let text = std::str::from_utf8(&all).ok()?;
            let declared = format!("/FontName /{name} def");
            if !text.lines().any(|line| line == declared) {
                return None;
            }
            for code in digits.bytes().filter(u8::is_ascii_digit) {
                let glyph = NAMES[(code - b'0') as usize];
                let slot = format!("dup {code}");
                let command = format!("/{glyph} put");
                if !text.lines().any(|line| {
                    line.strip_prefix(&slot)
                        .is_some_and(|s| s.trim_start() == command)
                }) {
                    return None;
                }
            }
        }
    }
    (raw == [0x80, 3]).then(|| Stream::new(dict, all))
}

pub(super) fn supply(
    files: &[PathBuf],
    pdf: &Document,
    face: &Dictionary,
    c: &Change,
) -> Result<(ObjectId, Stream)> {
    ensure!(!face.has(b"Encoding"));
    let name = face.get(b"BaseFont")?.as_name()?;
    ensure!(name.get(6) == Some(&b'+') && name[..6].iter().all(u8::is_ascii_uppercase));
    let name = std::str::from_utf8(&name[7..])?;
    let desc = face.get_deref(b"FontDescriptor", pdf)?.as_dict()?;
    let id = desc.get(b"FontFile")?.as_reference()?;
    let prior = pdf.get_object(id)?.as_stream()?.get_plain_content()?;
    let mut matched = None;
    for file in files {
        if !file
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024)
        {
            continue;
        }
        if let Ok(data) = fs::read(file)
            && let Some(stream) = unpack(&data, name, &prior, &c.new)
        {
            ensure!(matched.replace((id, stream)).is_none(), "ambiguous font");
        }
    }
    matched.context("missing glyph")
}
