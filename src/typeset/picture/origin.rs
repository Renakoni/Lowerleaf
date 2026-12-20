//! Bind each changed file to the actual objects used on the page.
//! Equal file contents do not imply equal object numbers or vice versa.
use anyhow::{Context, Result, ensure};
use lopdf::{Document, ObjectId};
use std::{collections::HashSet, path::Path};

pub(super) enum Target {
    Direct(Vec<ObjectId>),
    Xe(Vec<usize>),
}

// pdftex.def and luatex.def log object numbers, not /Im... resource names.
fn logged_images(log: &str) -> impl Iterator<Item = (&str, Option<ObjectId>)> {
    fn object(info: &str) -> Option<ObjectId> {
        let (id, rest) = info.split_once(", ")?;
        let (size, _) = rest.split_once('>')?;
        if !size.ends_with("pt") || !size.contains("pt x ") {
            return None;
        }
        Some((id.parse().ok()?, 0))
    }
    log.split('<').skip(1).filter_map(|entry| {
        let (name, info) = entry.split_once(", id=")?;
        Some((name, object(info)))
    })
}

// Matching the old pixels alone cannot prove that new samples will pass
// unchanged. A gamma curve can preserve both endpoints. pdfTeX fixes
// this flag once for the whole PDF.
fn applies_gamma(log: &str, inputs: &super::Inputs) -> bool {
    if let Some((_, why)) = log.split_once("PNG copy skipped because:") {
        return why
            .split('>')
            .next()
            .unwrap_or_default()
            .contains(" apply gamma");
    }
    // Older engines and logs can lack the copy diagnostic.
    !log.contains("(PNG copy)") && inputs.texts.values().any(|s| s.contains("imageapplygamma"))
}

#[test]
fn a_png_copy_diagnostic_takes_precedence_over_the_source() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let main = Path::new("main.tex");
    std::fs::write(dir.path().join(main), r"\pdfimageapplygamma=0")?;
    let inputs = super::Inputs::read(dir.path(), main)?;
    assert!(!applies_gamma("<plot.png (PNG copy)>", &inputs));
    assert!(!applies_gamma(
        "<plot.png *** PNG copy skipped because: colortype gamma> apply gamma",
        &inputs
    ));
    assert!(applies_gamma(
        "<plot.png *** PNG copy skipped because: !png_copy colortype apply gamma>",
        &inputs
    ));
    Ok(())
}

pub(in crate::typeset) fn bind_images(
    record: &Path,
    files: &mut std::collections::BTreeMap<std::path::PathBuf, Option<ObjectId>>,
    inputs: &super::Inputs,
) {
    let Some(raw) = super::bounded(record) else {
        return;
    };
    let log = String::from_utf8_lossy(&raw).replace(['\r', '\n'], "");
    if applies_gamma(&log, inputs) {
        return;
    }
    let mut seen = HashSet::new();
    for (name, id) in logged_images(&log) {
        let path = Path::new(name);
        let path = path.strip_prefix(".").unwrap_or(path);
        if let Some(slot) = files.get_mut(path) {
            *slot = if seen.insert(path) { id } else { None };
        }
    }
}

impl Target {
    pub(super) fn read(file: &Path, record: &Path, inputs: &super::Inputs) -> Option<Self> {
        // A second spelling could still name the file being replaced. Require
        // every name to resolve to a key copied into the private project.
        let same = |name: &str| {
            let path = Path::new(name);
            let path = path.strip_prefix(".").unwrap_or(path);
            inputs.has_asset(path).then_some(path == file)
        };
        let raw = super::bounded(record)?;
        if record.extension()? == "xdv" {
            return resources(&raw, same).map(Self::Xe);
        }
        let log = String::from_utf8_lossy(&raw).replace(['\r', '\n'], "");
        if file.extension()?.eq_ignore_ascii_case("png") && applies_gamma(&log, inputs) {
            return None;
        }
        let mut ids = Vec::new();
        for (name, id) in logged_images(&log) {
            if same(name)? {
                ids.push(id?);
            }
        }
        (!ids.is_empty()).then_some(Self::Direct(ids))
    }

    pub(super) fn images(&self, doc: &Document, page: usize) -> Result<Vec<ObjectId>> {
        let info = doc.trailer.get(b"Info")?.as_reference()?;
        let producer = doc.get_dictionary(info)?.get(b"Producer")?.as_str()?;
        let p = doc.get_dictionary(doc.page_iter().nth(page).context("page")?)?;
        let resources = doc.get_dict_in_dict(p, b"Resources")?;
        let images = doc.get_dict_in_dict(resources, b"XObject")?;
        let mut targets = Vec::new();
        match self {
            Self::Direct(ids) => {
                ensure!(producer.starts_with(b"pdfTeX-") || producer.starts_with(b"LuaTeX-"));
                // graphicx can clip a bitmap inside a Form XObject. Follow
                // only this page's resource dictionaries, retaining the exact
                // image object numbers recorded by the engine.
                let mut pending = vec![images];
                let mut seen = HashSet::new();
                while let Some(objects) = pending.pop() {
                    for (_, value) in objects.iter() {
                        if let Ok(id) = value.as_reference()
                            && seen.insert(id)
                            && let Ok(stream) = doc.get_object(id).and_then(|o| o.as_stream())
                            && stream.dict.get(b"Subtype").and_then(|o| o.as_name()).ok()
                                == Some(b"Form")
                            && let Ok(resources) = doc.get_dict_in_dict(&stream.dict, b"Resources")
                            && let Ok(nested) = doc.get_dict_in_dict(resources, b"XObject")
                        {
                            pending.push(nested);
                        }
                    }
                    if ids.iter().all(|id| seen.contains(id)) {
                        return Ok(ids.clone());
                    }
                }
                anyhow::bail!("image not on this page");
            }
            Self::Xe(ids) => {
                ensure!(producer.starts_with(b"xdvipdfmx "));
                for id in ids {
                    targets.push(images.get(format!("Im{id}").as_bytes())?.as_reference()?);
                }
            }
        }
        Ok(targets)
    }
}

// trimclip saves the graphics state, sets a rectangular clip and
// transforms the coordinate system. None of these operators reserves
// an image number. Decline any other literal PDF command.
fn clip_or_transform(s: &str) -> bool {
    let Some(cmd) = ["pdf:content ", "pdf:code ", "pdf:literal direct "]
        .iter()
        .find_map(|p| s.strip_prefix(p).map(str::trim))
    else {
        return false;
    };
    let (args, count) = if let Some(args) = cmd.strip_suffix(" re W n") {
        (args, 4)
    } else if let Some(args) = cmd.strip_suffix(" cm") {
        (args, 6)
    } else {
        return matches!(cmd, "q" | "Q");
    };
    let mut args = args.split_ascii_whitespace();
    (0..count).all(|_| {
        args.next()
            .is_some_and(|s| s.parse::<f64>().is_ok_and(f64::is_finite))
    }) && args.next().is_none()
}

// With only plain graphicx bitmaps, xdvipdfmx allocates /Im0, /Im1, ...
// for each distinct (path, image dictionary) in the XDV. A saved box
// might be shipped out of source order, multiple times or not at all.
fn resources(mut bytes: &[u8], same: impl Fn(&str) -> Option<bool>) -> Option<Vec<usize>> {
    fn take<'a>(s: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        let (a, b) = s.split_at_checked(n)?;
        *s = b;
        Some(a)
    }
    fn num(s: &mut &[u8], n: usize) -> Option<usize> {
        Some(take(s, n)?.iter().fold(0, |x, &b| x << 8 | usize::from(b)))
    }
    if !bytes.starts_with(&[247, 7]) {
        return None;
    }
    let start = 15 + usize::from(*bytes.get(14)?);
    take(&mut bytes, start)?;
    let mut names = HashSet::new();
    let mut ids = Vec::new();
    loop {
        let op = num(&mut bytes, 1)?;
        let len = match op {
            0..=127 | 138 | 140..=142 | 171..=234 => 0,
            128..=131 => op - 127,
            132 | 137 => 8,
            133..=136 => op - 132,
            139 => 44,
            143..=146 => op - 142,
            147..=156 => (op - 147) % 5,
            157..=160 => op - 156,
            161..=170 => (op - 161) % 5,
            235..=238 => op - 234,
            239..=242 => {
                let n = num(&mut bytes, op - 238)?;
                let s = std::str::from_utf8(take(&mut bytes, n)?).ok()?;
                if let Some(cmd) = s.strip_prefix("pdf:image bbox ") {
                    let (args, path) = cmd.split_once(" (")?;
                    let (name, options) = path.split_once(')')?;
                    let interpolate = match options.trim() {
                        "" => false,
                        "<</Interpolate true>>" => true,
                        _ => return None,
                    };
                    if !args.contains(" clip ")
                        || args.split_ascii_whitespace().any(|s| s.starts_with("page"))
                        || args.contains(['@', '(', ')', '<', '>'])
                        || name.contains(['(', ')', '\\'])
                    {
                        return None;
                    }
                    let id = names.len();
                    if names.insert((name, interpolate)) && same(name)? {
                        ids.push(id);
                    }
                } else if !matches!(s, "pdf:etrans" | "pdf:btrans")
                    && !clip_or_transform(s)
                    && ![
                        "color ",
                        "background ",
                        "pdf:pagesize ",
                        "papersize=",
                        "pdf:btrans rotate ",
                        "x:scale ",
                    ]
                    .iter()
                    .any(|k| s.starts_with(k))
                {
                    return None;
                }
                0
            }
            243..=246 => {
                take(&mut bytes, op - 242 + 12)?;
                num(&mut bytes, 1)? + num(&mut bytes, 1)?
            }
            248 => return (!ids.is_empty()).then_some(ids),
            252 => {
                take(&mut bytes, 8)?;
                let flags = num(&mut bytes, 2)?;
                if flags & !0x7300 != 0 {
                    return None;
                }
                num(&mut bytes, 1)? + 4 + 4 * (flags & 0x7200).count_ones() as usize
            }
            253 | 254 => {
                if op == 254 {
                    let n = num(&mut bytes, 2)?;
                    take(&mut bytes, n * 2)?;
                }
                take(&mut bytes, 4)?;
                num(&mut bytes, 2)? * 10
            }
            _ => return None,
        };
        take(&mut bytes, len)?;
    }
}
