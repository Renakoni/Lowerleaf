//! Equal-width Han substitutions in horizontal, embedded CID fonts.
//! An interim image only. Never edit or export the source PDF.
mod banks;
mod supplement;
use super::*;
use anyhow::ensure;
use lopdf::{Dictionary, Document, Encoding, Object, ObjectId};
use std::{collections::BTreeSet, sync::atomic::Ordering};

pub(crate) struct Change {
    line: usize,
    paragraph_end: bool,
    context: String,
    skip: usize,
    text: String,
}

fn han(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}

#[test]
fn equal_han_slots_can_span_a_longer_phrase_or_source() {
    let before = "今年观测设备记录山区降水。";
    let after = "今年山区降水由观测站记录。";
    assert!(change(before, after).is_some());
    assert!(change(before, "今年观测设备记录山区降水量。").is_none());
    let tail = format!("\n%{}\n", "x".repeat(1024 * 1024));
    assert!(change(&(before.to_owned() + &tail), &(after.to_owned() + &tail)).is_some());
}

#[test]
fn an_inactive_line_can_have_a_visible_twin() {
    for skip in ["", r"%\fi", r"\\fi", r"\final", r"\iftrue\fi"] {
        let before = format!("\\iffalse {skip}\n河西观测站记录轻云覆盖山顶。\\fi\\Visible\n");
        assert!(change(&before, &before.replace('轻', "白")).is_none());
    }
}

#[test]
fn a_closed_condition_does_not_hide_later_prose() {
    let before = "\\iftrue\\relax\\else\\iffalse X\\fi\\fi\n河西观测站记录轻云覆盖山顶。";
    assert!(change(before, &before.replace('轻', "白")).is_some());
}

#[test]
fn a_hidden_literal_and_a_macro_can_share_a_source_line() {
    for (start, finish) in [
        (r"\makeatletter\iffalse\fi@test", r"\fi"),
        (r"\iffalse\Inactive\fi", r"\Close"),
        (r"\Inactive", r"\Close"),
    ] {
        let before = format!("{start}\n河西观测站记录轻云覆盖山顶。{finish}\\Visible\n");
        assert!(change(&before, &before.replace('轻', "白")).is_none());
    }
}

#[test]
fn a_command_can_consume_the_next_line_as_an_argument() {
    for start in [
        "\\Consume\n",
        "\\relax\\Consume% comment\n",
        "\\Consume \n% note\n",
        "\\Consume\n\n",
        "\\iffalse\n",
    ] {
        let before = format!("{start}河西观测站记录轻云覆盖山顶。\n");
        assert!(change(&before, &before.replace('轻', "白")).is_none());
    }
}

#[test]
fn macro_expansion_can_supply_the_character_between_two_anchors() {
    let source = "\\section{示例}\n河西观测站记录轻云覆盖山顶。";
    let c = change(source, &source.replace('轻', "白")).unwrap();
    assert!(!c.competing_source(source, true));
    assert!(!c.competing_source("河西观测站记录乌云覆盖山顶。", false));
    for other in [
        r"\def\Visible{河西观测站记录轻{}云覆盖山顶。}",
        r"\def\Visible{河西观测站记录\Sky{}云覆盖山顶。}",
    ] {
        assert!(c.competing_source(other, false));
        assert!(c.competing_source(&format!("{source}\n{other}"), true));
    }
}

pub(crate) fn change(before: &str, after: &str) -> Option<Change> {
    let (old, new) = mapping::changed_bytes(before, after);
    let word = &after[new];
    let prior = &before[old.clone()];
    // This path replaces existing glyph slots. Insertion, deletion and
    // punctuation still need native line breaking.
    if word.is_empty()
        || word.chars().count() != prior.chars().count()
        || !word.chars().chain(prior.chars()).all(han)
    {
        return None;
    }
    let at = &before[..old.start];
    // SyncTeX identifies a source line, not a particular expansion. Even a
    // skipped literal can share it with a macro printing the same words.
    // A control word can scan an argument across a newline or even \par.
    // A closing \fi does not take an argument.
    let (earlier, line) = at.rsplit_once('\n').unwrap_or(("", at));
    let previous = earlier
        .lines()
        .rev()
        .map(|s| s.split('%').next().unwrap().trim_end())
        .find(|s| !s.is_empty());
    if let Some((_, word)) = previous.and_then(|s| s.rsplit_once('\\'))
        && word != "fi"
        && !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, '@' | '_' | ':'))
    {
        return None;
    }
    let suffix = before[old.end..].split('\n').next()?;
    if suffix.contains("^^")
        || crate::tex::tokens(suffix)
            .take_while(|(_, t, _)| *t != "%")
            .any(|(_, t, _)| t == "\\")
    {
        return None;
    }
    let prefix = line.trim_start();
    // A direct caption argument or plain prose on this line. Never change
    // a command name, an optional argument, a comment or a math expression.
    let lead = prefix
        .strip_prefix(r"\caption{")
        .or_else(|| prefix.strip_prefix(r"\bicaption{"));
    if let Some(arg) = lead {
        if arg.contains(['{', '}', '\\', '%', '$', '#']) {
            return None;
        }
    } else {
        let mut rest = prefix;
        while let Some((a, b)) = rest.split_once(r"\lstinline{") {
            if a.contains(['{', '}', '\\']) {
                return None;
            }
            let (code, tail) = b.split_once('}')?;
            if !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return None;
            }
            rest = tail;
        }
        if prefix.contains(['%', '$', '#']) || rest.contains(['{', '}', '\\']) {
            return None;
        }
    }
    let skip = at.chars().rev().take(5).take_while(|&c| han(c)).count();
    let tail = before[old.end..]
        .chars()
        .take(5)
        .take_while(|&c| han(c))
        .count();
    let context = &before[old.start - 3 * skip..old.end + 3 * tail];
    if context.len() < 9 || before.find(context) != before.rfind(context) {
        return None;
    }
    // Some engines attribute every node in a finished paragraph to
    // the blank line that triggered line breaking.
    let paragraph_end = before[old.end..].split_once('\n').is_some_and(|(_, next)| {
        next.split('\n')
            .next()
            .unwrap_or_default()
            .trim()
            .is_empty()
    });
    Some(Change {
        paragraph_end,
        line: at.bytes().filter(|&c| c == b'\n').count() + 1,
        context: context.to_owned(),
        skip,
        text: word.to_owned(),
    })
}

// Default and explicit CID advances. Reject all vertical or ambiguous cases.
fn full_width(pdf: &Document, font: &Dictionary, code: u16) -> Result<()> {
    let code = i64::from(code);
    let mut width = if font.has(b"DW") {
        font.get_deref(b"DW", pdf)?.as_i64()?
    } else {
        1000
    };
    if font.has(b"W") {
        let mut entries = font.get_deref(b"W", pdf)?.as_array()?.iter();
        let mut next = 0;
        while let Some(value) = entries.next() {
            let first = value.as_i64()?;
            ensure!(first >= next && first <= 65535);
            match entries.next().context("widths")? {
                Object::Array(a) => {
                    next = first + a.len() as i64;
                    if (first..next).contains(&code) {
                        width = a[(code - first) as usize].as_i64()?;
                    }
                }
                last => {
                    let last = last.as_i64()?;
                    ensure!((first..=65535).contains(&last));
                    next = last + 1;
                    let advance = entries.next().context("advance")?.as_i64()?;
                    if (first..next).contains(&code) {
                        width = advance;
                    }
                }
            }
        }
    }
    ensure!(width == 1000);
    Ok(())
}

struct Codes {
    old: Vec<u16>,
    new: Vec<u16>,
    extra: Option<supplement::Additional>,
}

fn codes(pdf: &Document, face: &Dictionary, change: &Change) -> Result<Codes> {
    ensure!(
        face.get(b"Subtype")?.as_name()? == b"Type0"
            && face.get(b"Encoding")?.as_name()? == b"Identity-H"
            && face.has(b"ToUnicode")
    );
    let [child] = face
        .get_deref(b"DescendantFonts", pdf)?
        .as_array()?
        .as_slice()
    else {
        anyhow::bail!("descendants")
    };
    let font = pdf.dereference(child)?.1.as_dict()?;
    let desc = font.get_deref(b"FontDescriptor", pdf)?.as_dict()?;
    match font.get(b"Subtype")?.as_name()? {
        b"CIDFontType2" => {
            ensure!(desc.has(b"FontFile2") && font.get(b"CIDToGIDMap")?.as_name()? == b"Identity")
        }
        b"CIDFontType0" => ensure!(desc.has(b"FontFile3")),
        _ => anyhow::bail!("font"),
    }
    let encoding = face.get_font_encoding(pdf)?;
    let Encoding::UnicodeMapEncoding(map) = &encoding else {
        anyhow::bail!("cmap")
    };
    let convert = |ch: char| -> Result<u16> {
        let [item] = map
            .get_source_codes_for_unicode(&[ch as u16])
            .context("missing")?
        else {
            anyhow::bail!("ambiguous")
        };
        ensure!(
            item.code_len == 2
                && item.source_code != 0
                && map.get(item.source_code, 2).as_deref() == Some(&[ch as u16][..])
        );
        Ok(item.source_code.try_into()?)
    };
    let old = change
        .context
        .chars()
        .map(convert)
        .collect::<Result<Vec<_>>>()?;
    let (new, extra) = match change.text.chars().map(convert).collect::<Result<Vec<_>>>() {
        Ok(result) => (result, None),
        Err(_) if desc.has(b"FontFile2") => {
            let (new, additional) = supplement::supply(pdf, desc, &encoding, &change.text)?;
            (new, Some(additional))
        }
        Err(e) => return Err(e),
    };
    for &code in old.iter().skip(change.skip).take(new.len()).chain(&new) {
        full_width(pdf, font, code)?;
    }
    Ok(Codes { old, new, extra })
}

fn spans(data: &[u8], name: &[u8], mut visit: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut active = false;
    let mut stack = Vec::new();
    for op in lopdf::content::Content::decode(data)?.operations {
        let args = &op.operands;
        match op.operator.as_str() {
            "q" => stack.push(active),
            "Q" => active = stack.pop().context("stack")?,
            "Tf" => active = args.first().context("font")?.as_name()? == name,
            "Tj" | "TJ" if active => {
                ensure!(args.len() == 1);
                let parts = if op.operator == "TJ" {
                    args[0].as_array()?
                } else {
                    args
                };
                for part in parts {
                    if let Object::String(bytes, lopdf::StringFormat::Hexadecimal) = part {
                        ensure!(bytes.len() % 2 == 0);
                        visit(bytes)?;
                    }
                }
            }
            _ => (),
        }
    }
    Ok(())
}

fn used(pdf: &Document, face: &Dictionary, glyphs: &[u16], stop: &AtomicBool) -> Result<()> {
    let mut missing: BTreeSet<u16> = glyphs.iter().copied().collect();
    for page in pdf.page_iter() {
        ensure!(!stop.load(Ordering::Relaxed));
        for (name, font) in pdf.get_page_fonts(page)? {
            if !std::ptr::eq(face, font) {
                continue;
            }
            spans(&pdf.get_page_content(page)?, &name, |bytes| {
                for pair in bytes.as_chunks::<2>().0 {
                    missing.remove(&u16::from_be_bytes(*pair));
                }
                Ok(())
            })?;
            if missing.is_empty() {
                return Ok(());
            }
        }
    }
    anyhow::bail!("unused glyph")
}

struct Sheet {
    data: Vec<u8>,
    original: Option<Vec<u8>>,
    extra: Option<supplement::Additional>,
}

fn substitute(pdf: &Document, page: ObjectId, change: &Change, stop: &AtomicBool) -> Result<Sheet> {
    use std::fmt::Write;
    let mut data = pdf.get_page_content(page)?;
    let mut found = None;
    for (name, face) in pdf.get_page_fonts(page)? {
        let Ok(Codes {
            old,
            new,
            mut extra,
        }) = codes(pdf, face, change)
        else {
            continue;
        };
        spans(&data, &name, |bytes| {
            let ids = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_be_bytes(*b))
                .collect::<Vec<_>>();
            for (i, fragment) in ids.windows(old.len()).enumerate() {
                if fragment != old {
                    continue;
                }
                ensure!(found.is_none());
                let mut marker = String::from("<");
                for id in &ids {
                    write!(marker, "{id:04x}")?;
                }
                marker.push('>');
                let mut matches = data
                    .windows(marker.len())
                    .enumerate()
                    .filter(|(_, w)| w.eq_ignore_ascii_case(marker.as_bytes()));
                let (start, _) = matches.next().context("original bytes")?;
                ensure!(matches.next().is_none());
                found = Some((
                    start + 1 + 4 * (i + change.skip),
                    face,
                    new.clone(),
                    extra.take(),
                ));
            }
            Ok(())
        })?;
    }
    let Some((start, face, new, extra)) = found else {
        return banks::substitute(pdf, page, &data, change);
    };
    let prior = new
        .iter()
        .copied()
        .filter(|c| extra.as_ref().is_none_or(|f| !f.glyphs.contains(c)))
        .collect::<Vec<_>>();
    if !prior.is_empty() {
        used(pdf, face, &prior, stop)?;
    }
    for (p, c) in data[start..].as_chunks_mut::<4>().0.iter_mut().zip(new) {
        p.copy_from_slice(format!("{c:04x}").as_bytes());
    }
    Ok(Sheet {
        data,
        extra,
        original: None,
    })
}

impl Change {
    // A macro can print the same phrase with the changed part supplied
    // through a command or a group. Look for both unchanged sides even
    // when the phrase itself is not contiguous in the other source.
    fn competing_source(&self, source: &str, same_file: bool) -> bool {
        if !same_file && source.contains(&self.context) {
            return true;
        }
        let (left, rest) = self.context.split_at(3 * self.skip);
        let right = &rest[self.text.len()..];
        !left.is_empty()
            && !right.is_empty()
            && source.lines().enumerate().any(|(i, line)| {
                (!same_file || i + 1 != self.line)
                    && line.split_once(left).is_some_and(|(_, tail)| {
                        tail.split_once(right)
                            .is_some_and(|(gap, _)| gap.contains(['\\', '{', '}']))
                    })
            })
    }

    pub(crate) fn render(
        &self,
        doc: &Edition,
        base: &eframe::egui::ColorImage,
        file: &Path,
        n: usize,
        stop: &AtomicBool,
    ) -> Result<eframe::egui::ColorImage> {
        ensure!(
            doc.contains_source_line(n, file, self.line)
                || self.paragraph_end && doc.contains_source_line(n, file, self.line + 1),
            "source position"
        );
        ensure!(
            !doc.inputs
                .texts
                .iter()
                .any(|(path, s)| self.competing_source(s, path == file)),
            "source context"
        );
        let page = &doc.pages[n];
        let reading: String = page.words.iter().map(|w| w.text.as_str()).collect();
        ensure!(
            reading.contains(&self.context)
                && reading.find(&self.context) == reading.rfind(&self.context),
            "paper context"
        );
        ensure!(!stop.load(Ordering::Relaxed));
        let dir = tempdir()?;
        #[cfg(windows)]
        {
            use crate::platform::windows::{available_memory, free_space};
            // lopdf keeps the original bytes and the parsed objects. Leave
            // room for the next TeX job and the temporary PDF on disk.
            let bytes = doc.pdf.metadata()?.len();
            ensure!(available_memory().is_none_or(|n| n.saturating_sub(doc.tex_peak) / 2 >= bytes));
            ensure!(free_space(dir.path()).is_none_or(|n| n / 2 >= bytes));
        }
        let mut job = lopdf::IncrementalDocument::load(&doc.pdf)?;
        ensure!(!stop.load(Ordering::Relaxed));
        let pdf = job.get_prev_documents();
        let page = pdf.page_iter().nth(n).context("page")?;
        let streams = pdf.get_page_contents(page);
        ensure!(streams.len() == 1);
        let sheet = substitute(pdf, page, self, stop)?;
        ensure!(!stop.load(Ordering::Relaxed));
        let path = dir.path().join("preview.pdf");
        // The re-encoded original for a banked font stays identical
        // across successive edits of this page. A new edition, another
        // stream or an extended subset still needs a fresh comparison.
        let key = sheet.original.as_ref().map(|original| {
            use sha2::{Digest, Sha256};
            (n, <[u8; 32]>::from(Sha256::digest(original)))
        });
        if sheet.extra.is_some()
            || (key.is_some() && !doc.checked_stream.lock().is_ok_and(|saved| *saved == key))
        {
            ensure!(!stop.load(Ordering::Relaxed));
            if let Some(font) = sheet.extra {
                job.new_document.objects.insert(font.id, font.stream.into());
            }
            if let Some(original) = sheet.original {
                job.new_document.objects.insert(
                    streams[0],
                    lopdf::Stream::new(Dictionary::new(), original).into(),
                );
            }
            // Saving can change the trailer. Only duplicate the incremental
            // update, not the original file and all its image streams.
            let update = job.new_document.clone();
            job.save(&path)?;
            job.new_document = update;
            let restored = Edition::raster_pdf(&path, n, stop)?;
            ensure!(
                restored.size == base.size && restored.pixels == base.pixels,
                "changed original"
            );
            if key.is_some()
                && let Ok(mut saved) = doc.checked_stream.lock()
            {
                *saved = key;
            }
        }
        job.new_document.objects.insert(
            streams[0],
            lopdf::Stream::new(Dictionary::new(), sheet.data).into(),
        );
        job.save(&path)?;
        ensure!(!stop.load(Ordering::Relaxed));
        Edition::raster_pdf(&path, n, stop)
    }
}
