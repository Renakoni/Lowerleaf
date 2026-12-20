//! Reuse word coordinates on identical pages. A Type 1 font may add or
//! drop unused letters. Rendering and SyncTeX always use the new file.
//! Check the original bytes. Comparing parsed numbers would round PDF reals.
use anyhow::{Context, Result, ensure};
use lopdf::{Document, Object, ObjectId, xref::XrefEntry};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};

fn offsets(doc: &Document) -> Result<Vec<(usize, u32)>> {
    ensure!(
        !doc.trailer.has(b"Encrypt") && !doc.trailer.has(b"Prev") && !doc.trailer.has(b"XRefStm")
    );
    let mut slots = vec![(doc.xref_start, 0)];
    for (&id, entry) in &doc.reference_table.entries {
        if let XrefEntry::Normal { offset, generation } = *entry {
            ensure!(generation == 0 && offset as usize <= doc.xref_start);
            if (offset as usize) < doc.xref_start {
                slots.push((offset as usize, id));
            }
        }
    }
    slots.sort_unstable();
    ensure!(slots.windows(2).all(|w| w[0].0 < w[1].0));
    Ok(slots)
}

// XeTeX packs /Info inside an object stream. Exclude just that object,
// retaining the offsets and every other object's complete decoded bytes.
fn without_info(doc: &Document, container: u32, info: u32) -> Result<Vec<u8>> {
    let stream = doc.get_object((container, 0))?.as_stream()?;
    ensure!(stream.dict.has_type(b"ObjStm"));
    let first = usize::try_from(stream.dict.get(b"First")?.as_i64()?)?;
    let mut data = stream.get_plain_content()?;
    let index = std::str::from_utf8(data.get(..first).context("object index")?)?
        .split_ascii_whitespace()
        .map(str::parse::<usize>)
        .collect::<Result<Vec<_>, _>>()?;
    let (entries, tail) = index.as_chunks::<2>();
    ensure!(tail.is_empty() && entries.len() == usize::try_from(stream.dict.get(b"N")?.as_i64()?)?);
    let mut matching = entries
        .iter()
        .enumerate()
        .filter(|(_, v)| v[0] == info as usize);
    let (pair, _) = matching.next().context("Info entry")?;
    ensure!(matching.next().is_none());
    let offset = |n: usize| {
        entries
            .get(n)
            .map_or(data.len(), |v| first.saturating_add(v[1]))
    };
    ensure!((0..entries.len()).all(|i| offset(i) < offset(i + 1)));
    let at = offset(pair)..offset(pair + 1);
    ensure!(!at.is_empty() && at.end <= data.len());
    data.drain(at);
    Ok(data)
}

mod alphabet;
// Count every incoming edge, but expand each reachable object only once.
fn references(doc: &Document) -> Result<HashMap<ObjectId, usize>> {
    let mut counts = HashMap::new();
    let mut pending: Vec<_> = doc.trailer.iter().map(|(_, v)| v).collect();
    while let Some(value) = pending.pop() {
        match value {
            Object::Array(items) => pending.extend(items),
            Object::Dictionary(dict) => pending.extend(dict.iter().map(|(_, v)| v)),
            Object::Stream(s) => pending.extend(s.dict.iter().map(|(_, v)| v)),
            Object::Reference(id) => {
                let n = counts.entry(*id).or_insert(0);
                *n += 1;
                if *n == 1 {
                    pending.push(doc.objects.get(id).context("missing PDF reference")?);
                }
            }
            _ => {}
        }
    }
    Ok(counts)
}

fn pages(
    mut doc: Document,
    changes: &[ObjectId],
    info: ObjectId,
    count: usize,
    packed: &alphabet::Packed,
) -> Result<Vec<(usize, ObjectId)>> {
    // A stream referenced by two pages, an appearance or a form is not private.
    let mut refs = references(&doc)?;
    ensure!(refs.get(&info) == Some(&1));
    ensure!(
        changes
            .iter()
            .chain(&packed.private)
            .all(|id| refs.get(id) == Some(&1))
    );
    ensure!(packed.containers.iter().all(|id| !refs.contains_key(id)));
    doc.get_dictionary(info)?;
    // Never ignore an object stream or xref stream if the page tree itself
    // can reach it as a resource.
    if let Some(XrefEntry::Compressed { container, .. }) = doc.reference_table.get(info.0) {
        ensure!(!refs.contains_key(&(*container, 0)));
    }
    for (&id, entry) in &doc.reference_table.entries {
        if matches!(*entry,XrefEntry::Normal {offset,..} if offset as usize==doc.xref_start) {
            ensure!(!refs.contains_key(&(id, 0)));
        }
    }
    let pages = doc.get_pages();
    ensure!(pages.len() == count);
    // Do not follow shared arrays. The owning page must refer to this
    // stream directly, either alone or in a one-element inline array.
    let mut targets = Vec::new();
    let modified: HashSet<_> = changes.iter().copied().collect();
    for (i, &id) in pages.values().enumerate() {
        let Ok(value) = doc.get_dictionary(id)?.get(b"Contents") else {
            continue;
        };
        let direct = match value {
            Object::Array(items) if items.len() == 1 => &items[0],
            _ => value,
        };
        if let Ok(content) = direct.as_reference()
            && modified.contains(&content)
        {
            // A malformed page tree can list the same page twice.
            ensure!(refs.remove(&content) == Some(1));
            let stream = doc.get_object(content)?.as_stream()?;
            ensure!(
                stream
                    .dict
                    .iter()
                    .all(|(key, _)| matches!(key.as_slice(), b"Length" | b"Filter"))
            );
            targets.push((i, content));
            // Poppler draws annotation appearances. Only cut this edge on
            // pages we are going to extract again, never on retained pages.
            if !packed.extra.is_empty() {
                doc.get_dictionary_mut(id)?.remove(b"Annots");
            }
        }
    }
    ensure!(targets.len() == changes.len());
    if !packed.extra.is_empty() {
        // A bookmark or a named destination can move with the text. Cut
        // navigation roots only in this disposable analysis graph. Shared
        // dependencies must remain reachable through their other owners.
        let root = doc.trailer.get(b"Root")?.as_reference()?;
        ensure!(refs.get(&root) == Some(&1));
        let destinations = doc
            .catalog()?
            .get_deref(b"Names", &doc)
            .and_then(Object::as_dict)
            .is_ok_and(|n| n.len() == 1 && n.has(b"Dests"));
        let catalog = doc.catalog_mut()?;
        catalog.remove(b"Outlines");
        if destinations {
            catalog.remove(b"Names");
        }
        let retained = references(&doc)?;
        ensure!(
            packed.extra.iter().all(|id| !retained.contains_key(id)),
            "shared resource"
        );
    }
    Ok(targets)
}

pub(super) fn changed(
    previous: &Path,
    current: &Path,
    count: usize,
    words: usize,
) -> Result<Vec<usize>> {
    let read = |p: &Path| -> Result<_> {
        super::Edition::check_pdf_memory(p)?;
        let bytes = fs::read(p)?;
        // Dense vector art can cost more to parse twice than the text it
        // would save. Estimate that cost before loading either object graph.
        // This raw count is a scheduling hint only, never a reuse proof.
        ensure!(
            bytes
                .windows(4)
                .filter(|w| *w == b" 0 R")
                .nth(words / 4)
                .is_none(),
            "dense PDF"
        );
        let doc = Document::load_mem(&bytes)?;
        let index = offsets(&doc)?;
        Ok((bytes, doc, index))
    };
    let (left, a, x) = read(previous)?;
    let (right, b, y) = read(current)?;
    ensure!(x.len() == y.len() && left.get(..x[0].0) == right.get(..y[0].0));
    ensure!(a.trailer.get(b"Root")?.as_reference()? == b.trailer.get(b"Root")?.as_reference()?);
    let info = a.trailer.get(b"Info")?.as_reference()?;
    ensure!(info == b.trailer.get(b"Info")?.as_reference()?);
    ensure!(a.reference_table.entries.len() == b.reference_table.entries.len());
    for (&id, entry) in &a.reference_table.entries {
        use XrefEntry::*;
        match (entry, b.reference_table.entries.get(&id)) {
            (Normal { .. }, Some(Normal { .. }))
            | (Free, Some(Free))
            | (UnusableFree, Some(UnusableFree)) => {}
            (
                Compressed { container, index },
                Some(Compressed {
                    container: c,
                    index: i,
                }),
            ) if c == container && i == index => {}
            _ => anyhow::bail!("changed object index"),
        }
    }
    let mut changes = Vec::new();
    for (old, new) in x.windows(2).zip(y.windows(2)) {
        let id = old[0].1;
        ensure!(id == new[0].1);
        let block = |w: &[(usize, u32)]| w[0].0..w[1].0;
        if left.get(block(old)).context("old object")?
            == right.get(block(new)).context("new object")?
            || id == info.0
        {
            continue;
        }
        if matches!(a.reference_table.get(info.0),Some(XrefEntry::Compressed{container,..}) if *container==id)
        {
            ensure!(without_info(&a, id, info.0)? == without_info(&b, id, info.0)?);
            continue;
        }
        changes.push((id, 0));
    }
    let packed = alphabet::isolate(&a, &b, &mut changes)?;
    let targets = pages(a, &changes, info, count, &packed)?;
    ensure!(targets == pages(b, &changes, info, count, &packed)?);
    Ok(targets.into_iter().map(|(index, _)| index).collect())
}
