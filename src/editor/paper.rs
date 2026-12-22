use super::Editor;
use crate::i18n::{self, Text};
use crate::typeset::{Edition, Hit, mapping};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ops::Range,
    path::{Path, PathBuf},
};

pub struct Echo {
    pub words: Range<usize>,
    pub before: String,
    pub text: String,
    pub from_paper: bool,
}

pub struct Inline {
    pub docked: bool,
    pub words: Range<usize>,
    pub text: String,
    pub caret: Option<(usize, usize, f32)>,
    pub composing: bool,
    pub range: Range<usize>,
    expected: String,
    pub printed: String,
    pub proof_text: String,
}
impl Inline {
    pub(super) fn updated_words(
        &self,
        doc: &Edition,
        page: usize,
        file: &Path,
        draft: &str,
    ) -> Option<Range<usize>> {
        let source = doc.inputs.texts.get(file)?;
        if self.composing || source != draft || self.text.is_empty() {
            return None;
        }
        let page_data = doc.pages.get(page)?;
        let line = self.expected[..self.range.start]
            .bytes()
            .filter(|&b| b == b'\n')
            .count()
            + 1;
        let bytes = self.range.start
            ..(source
                .len()
                .checked_sub(self.expected.len() - self.range.end)?);
        let (i, first) = page_data.words.iter().enumerate().find_map(|(i, w)| {
            if !self.text.starts_with(&mapping::printed(&w.text)) {
                return None;
            }
            let r = doc.locate_word(file, line, page, i)?;
            (r.start == bytes.start).then_some((i, r))
        })?;
        let hit = doc.hit(page, i).ok()?;
        if hit.file != file || hit.range.as_ref() != Some(&first) {
            return None;
        }
        let (words, span, _) = mapping::editable_run(
            source,
            |j| doc.locate_word(file, line, page, j),
            page_data,
            i,
            first,
        );
        let rendered = if words.len() == 1 {
            mapping::printed(&page_data.words[i].text)
        } else {
            source[span.clone()].to_owned()
        };
        (bytes == span && self.text == rendered).then_some(words)
    }
    // Validate the live run and its unchanged surroundings without building
    // another copy of the entire manuscript for a caret lookup.
    pub fn source_range(&self, draft: &str, chars: Range<usize>) -> Result<Range<usize>> {
        ensure!(!self.composing, Text::FinishIme.get());
        let start = self.range.start;
        let tail = &self.expected[self.range.end..];
        let escaped = mapping::escape_text(&self.text);
        let raw = if self.text == self.printed {
            &self.expected[self.range.clone()]
        } else {
            &escaped
        };
        ensure!(
            draft.len() == start + raw.len() + tail.len()
                && draft.starts_with(&self.expected[..start])
                && draft.get(start..start + raw.len()) == Some(raw)
                && draft.ends_with(tail),
            Text::SelectionUpdating.get()
        );
        let offset = |i| crate::tex::byte_index(&self.text, i);
        if raw == self.text {
            return Ok(start + offset(chars.start)..start + offset(chars.end));
        }
        if raw == escaped {
            let prefix = |i| mapping::escape_text(&self.text[..offset(i)]).len();
            return Ok(start + prefix(chars.start)..start + prefix(chars.end));
        }
        let (text, map) = crate::tex::prose_projection(raw);
        ensure!(
            text == self.text && chars.end < map.len(),
            Text::AmbiguousSource.get()
        );
        Ok(start + map[chars.start]..start + map[chars.end])
    }

    pub fn draft_source(&self) -> String {
        let mut text = self.expected.clone();
        if self.text != self.printed {
            text.replace_range(self.range.clone(), &mapping::escape_text(&self.text));
        }
        text
    }
}

pub struct PaperBlock {
    pub range: Range<usize>,
    pub whole_body: bool,
    pub anchor: [f32; 3],
    pub font_size: f32,
    pub caret: Option<usize>,
    pub original: String,
}

impl PaperBlock {
    pub fn body_anchor(page: &mapping::Page, margin: f32) -> [f32; 3] {
        let bottom = page
            .words
            .iter()
            .filter(|w| w.bounds[1] < page.size[1] * 0.88)
            .map(|w| w.bounds[3])
            .fold(margin + 12., f32::max);
        [margin, margin, bottom]
    }

    // PDF extractors often put the generated section number in its own block.
    // Include that adjacent box in the area replaced by the editable title.
    pub fn line_band(
        page: &mapping::Page,
        source: &str,
        n: usize,
        index: usize,
    ) -> Option<[f32; 3]> {
        let word = &page.words[index];
        let mut band = [word.bounds[0], word.bounds[1], word.bounds[3]];
        let mut owned = vec![false; page.words.len()];
        for (i, w) in page
            .words
            .iter()
            .enumerate()
            .filter(|(_, w)| w.block == word.block)
        {
            if mapping::locate(source, n, page, i).is_some() {
                owned[i] = true;
                band[0] = band[0].min(w.bounds[0]);
                band[1] = band[1].min(w.bounds[1]);
                band[2] = band[2].max(w.bounds[3]);
            }
        }
        if mapping::line_range(source, n)
            .is_some_and(|r| crate::tex::blocks::title(&source[r]).is_some())
        {
            let height = word.bounds[3] - word.bounds[1];
            if let Some((i, w)) = page
                .words
                .iter()
                .enumerate()
                .filter(|(_, w)| {
                    w.bounds[2] <= band[0] + 0.5
                        && band[0] - w.bounds[2] < 4. * height
                        && (w.bounds[1] - band[1]).abs() < height * 0.45
                        && w.text.chars().all(|c| c.is_ascii_digit() || c == '.')
                })
                .max_by(|(_, a), (_, b)| a.bounds[2].total_cmp(&b.bounds[2]))
            {
                owned[i] = true;
                band[0] = w.bounds[0];
                band[1] = band[1].min(w.bounds[1]);
                band[2] = band[2].max(w.bounds[3]);
            }
        }
        let separate = page.words.iter().zip(owned).all(|(w, ours)| {
            let center = (w.bounds[1] + w.bounds[3]) * 0.5;
            ours || center < band[1] || center > band[2]
        });
        separate.then_some(band)
    }
    pub(super) fn anchor_in(
        &self,
        doc: &Edition,
        page: usize,
        file: &Path,
        draft: &str,
    ) -> Option<[f32; 3]> {
        let source = doc.inputs.texts.get(file)?;
        if source != draft {
            return None;
        }
        let active = source.get(self.range.clone())?.trim_end();
        // A new manuscript is edited from the text area's origin. The first
        // printed glyph may be indented or centered, or there may be no ink yet.
        if self.whole_body && page == 0 && doc.pages.len() == 1 {
            return Some(Self::body_anchor(&doc.pages[0], self.anchor[0]));
        }
        let n = source[..self.range.start]
            .bytes()
            .filter(|b| *b == b'\n')
            .count()
            + 1;
        let end = n + active.bytes().filter(|b| *b == b'\n').count();
        let data = doc.pages.get(page)?;
        let band = |line| {
            let (i, _) = data
                .words
                .iter()
                .enumerate()
                .find(|(i, _)| mapping::locate(source, line, data, *i).is_some())?;
            let hit = doc.hit(page, i).ok()?;
            if hit.file != file || hit.line != line || hit.range.is_none() {
                return None;
            }
            Self::line_band(data, source, line, i)
        };
        let mut first = band(n)?;
        if end != n {
            first[2] = band(end)?[2];
        }
        Some(first)
    }
}

pub(super) struct NextCaret {
    file: PathBuf,
    source: String,
    bytes: Range<usize>,
    printed: String,
    fraction: f32,
}

impl Editor {
    // A finished first pass can locate text even while references are
    // unresolved. Export still requires a converged edition.
    pub(crate) fn paper_matches_source(&self) -> bool {
        !self.pending
            || self.edition.as_ref().is_some_and(|doc| {
                doc.provisional
                    && self.error.is_none()
                    && !self.reviewing
                    && !self.dirty()
                    && self
                        .inputs
                        .as_ref()
                        .is_some_and(|p| std::sync::Arc::ptr_eq(p, &doc.inputs))
                    && doc.inputs.texts.get(&self.file) == Some(&self.base)
            })
    }

    pub fn select(&mut self, index: usize, fraction: f32) -> Result<bool> {
        self.next_caret = None;
        self.save()?;
        let doc = self.edition.clone().context(Text::NoProof.get())?;
        ensure!(
            self.raster_ready && self.paper_matches_source() && self.error.is_none(),
            Text::WaitForDisk.get()
        );
        ensure!(
            self.current_inputs()? == *doc.inputs,
            Text::ChangedOutside.get()
        );
        let Hit {
            file, line, range, ..
        } = doc.hit(self.page, index)?;
        self.switch(&file)?;
        ensure!(
            doc.inputs.texts[&file] == self.base && self.current_text(&file)? == self.base,
            Text::SourceChanged.get()
        );
        self.jump = None;
        self.status = i18n::line_number(file.display(), line);
        if let Some(range) = range {
            let page = &doc.pages[self.page];
            let (words, range, offset) = mapping::editable_run(
                &self.base,
                |j| doc.locate_word(&file, line, self.page, j),
                page,
                index,
                range,
            );
            let mut word = mapping::printed(&page.words[index].text);
            // TeX can append a discretionary hyphen to a literal word fragment.
            // Keep it on the raster only, never in the replacement text.
            if words.len() == 1 && word.strip_suffix(['-', '‐']) == Some(&self.base[range.clone()])
            {
                word.pop();
            }
            let printed = if words.len() == 1 {
                word.clone()
            } else {
                self.base[range.clone()].to_owned()
            };
            // The inline field can extend to the next word. Keep decorated text
            // editable above the page without erasing its colour, rules or pictures.
            // A newly displayed raster can precede its background paint inspection.
            // Never mistake missing geometry for a protected drawing.
            doc.inspect_paint(self.page);
            let docked = page.input_right(words.clone()).is_none();
            self.inline = Some(Inline {
                docked,
                words,
                text: printed.clone(),
                proof_text: printed.clone(),
                printed,
                caret: Some((offset, word.chars().count(), fraction)),
                composing: false,
                range,
                expected: self.base.clone(),
            });
            Ok(true)
        } else {
            self.status.push_str(Text::LocatedLine.get());
            Ok(false)
        }
    }
    pub fn move_caret(&mut self, index: usize, fraction: f32) -> Result<bool> {
        if self.inline.is_none() {
            return self.select(index, fraction);
        }
        let doc = self.edition.clone().context(Text::WaitForUpdate.get())?;
        self.apply()?;
        if self.paper_matches_source() && self.raster_ready {
            return self.select(index, fraction);
        }
        let hit = doc.hit(self.page, index)?;
        let Some(bytes) = hit.range else {
            self.switch(&hit.file)?;
            self.jump = None;
            return Ok(false);
        };
        let before = &doc.inputs.texts[&hit.file];
        let source = self.current_text(&hit.file)?;
        // Translate an unchanged prefix or suffix across the edit that just committed.
        // Recheck these bytes against the incoming PDF before restoring the cursor.
        let start = match (
            source.starts_with(&before[..bytes.end]),
            source.ends_with(&before[bytes.start..]),
        ) {
            (true, true) if source.len() != before.len() => return Ok(true),
            (true, _) => bytes.start,
            (_, true) => source.len() - (before.len() - bytes.start),
            _ => return Ok(true),
        };
        self.next_caret = Some(NextCaret {
            file: hit.file,
            source,
            bytes: start..start + bytes.len(),
            printed: doc.pages[self.page].words[index].text.clone(),
            fraction,
        });
        self.status = Text::LocatingCaret.get().into();
        Ok(true)
    }
    pub(super) fn resume_caret(&mut self, next: NextCaret) -> Result<()> {
        let doc = self.edition.as_ref().context(Text::WaitForUpdate.get())?;
        if doc.inputs.texts.get(&next.file) != Some(&next.source) {
            return Ok(());
        }
        let line = next.source[..next.bytes.start]
            .bytes()
            .filter(|&b| b == b'\n')
            .count()
            + 1;
        let page = &doc.pages[self.page];
        for (i, _) in page
            .words
            .iter()
            .enumerate()
            .filter(|(_, w)| w.text == next.printed)
        {
            if doc.locate_word(&next.file, line, self.page, i) == Some(next.bytes.clone()) {
                let hit = doc.hit(self.page, i)?;
                if hit.file == next.file && hit.range == Some(next.bytes.clone()) {
                    self.select(i, next.fraction)?;
                    break;
                }
            }
        }
        Ok(())
    }
    pub fn inline_changed(&mut self) {
        let Some(edit) = &self.inline else { return };
        self.worker.editing();
        self.draft = edit.draft_source();
        self.changed = (!edit.composing).then(|| self.start_save_timer());
        self.pending |= self.dirty();
        self.status = Text::EditingPage.get().into();
    }
    pub fn cancel_inline(&mut self) -> Result<()> {
        self.finish_inline(true)
    }
    pub fn apply(&mut self) -> Result<()> {
        self.finish_inline(false)
    }
    fn finish_inline(&mut self, cancel: bool) -> Result<()> {
        if self.inline.is_none() {
            return Ok(());
        }
        // Writes already compare the expected text at commit time. A cancel
        // must check before replacing the user's input, even after autosave.
        if self.conflict || (cancel || !self.dirty()) && self.current_text(&self.file)? != self.base
        {
            self.conflict = true;
            bail!(Text::PageConflict.get());
        }
        let edit = self.inline.as_mut().unwrap();
        if cancel {
            edit.text.clone_from(&edit.printed);
        }
        self.draft = edit.draft_source();
        let echo = (edit.text != edit.proof_text).then(|| Echo {
            words: edit.words.clone(),
            before: edit.proof_text.clone(),
            text: edit.text.clone(),
            from_paper: !edit.docked,
        });
        self.pending |= self.dirty();
        self.save()?;
        self.echo = echo;
        // A quick undo can restore the displayed version before a disk poll observes the edit.
        if self.edition.as_ref().is_some_and(|doc| {
            !doc.provisional && doc.inputs.texts.get(&self.file) == Some(&self.base)
        }) && self
            .inputs
            .as_ref()
            .is_some_and(|i| i.texts.get(&self.file) == Some(&self.base))
        {
            self.pending = false;
        }
        // Saving closes the temporary line editor, including its local undo
        // stack. Transfer the original source only after a successful write.
        #[cfg(target_os = "macos")]
        if let Some(edit) = self.inline.take()
            && !cancel
            && self.draft != edit.expected
        {
            self.applied_inline = Some((self.file.clone(), self.edit_epoch, edit.expected));
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.inline = None;
        }
        self.send_live(&self.file.clone(), &self.draft.clone());
        self.status = if self.reviewing {
            Text::SavedSuggestion.get()
        } else {
            Text::SavedToSource.get()
        }
        .into();
        Ok(())
    }
}
