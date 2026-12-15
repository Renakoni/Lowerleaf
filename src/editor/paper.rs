use super::Editor;
use crate::typeset::{Edition, Hit, mapping};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ops::Range,
    path::{Path, PathBuf},
    time::Instant,
};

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
            let r = mapping::locate(source, line, page_data, i)?;
            (r.start == bytes.start).then_some((i, r))
        })?;
        let hit = doc.hit(page, i).ok()?;
        if hit.file != file || hit.range.as_ref() != Some(&first) {
            return None;
        }
        let (words, span, _) = mapping::editable_run(source, line, page_data, i, first);
        let rendered = if words.len() == 1 {
            mapping::printed(&page_data.words[i].text)
        } else {
            source[span.clone()].to_owned()
        };
        (bytes == span && self.text == rendered).then_some(words)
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
    pub fn select(&mut self, index: usize, fraction: f32) -> Result<bool> {
        self.next_caret = None;
        self.save()?;
        let doc = self.edition.clone().context("尚无排版结果")?;
        ensure!(
            self.raster_ready && !self.pending && self.error.is_none(),
            "正在等待与磁盘一致的排版"
        );
        ensure!(
            self.current_inputs()? == *doc.inputs,
            "工程已在外部更新，请等待新版排版"
        );
        let Hit {
            file, line, range, ..
        } = doc.hit(self.page, index)?;
        self.switch(&file)?;
        ensure!(
            doc.inputs.texts[&file] == self.base && self.current_text(&file)? == self.base,
            "源文件已变更，待页面更新后重新选择"
        );
        self.jump = range
            .clone()
            .or_else(|| mapping::line_range(&self.base, line).map(|r| r.start..r.start));
        self.status = format!("{} · 第 {line} 行", file.display());
        if let Some(range) = range {
            let page = &doc.pages[self.page];
            let (words, range, offset) =
                mapping::editable_run(&self.base, line, page, index, range);
            let word = mapping::printed(&page.words[index].text);
            let printed = if words.len() == 1 {
                word.clone()
            } else {
                self.base[range.clone()].to_owned()
            };
            // The inline field can extend to the next word. Keep decorated text
            // editable above the page without erasing its colour, rules or pictures.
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
            self.status
                .push_str(" · 已定位源码行，请点击源码选择具体插入位置");
            Ok(false)
        }
    }
    pub fn move_caret(&mut self, index: usize, fraction: f32) -> Result<bool> {
        if self.inline.is_none() {
            return self.select(index, fraction);
        }
        let doc = self.edition.clone().context("等待页面更新")?;
        self.apply()?;
        if !self.pending && self.raster_ready {
            return self.select(index, fraction);
        }
        let hit = doc.hit(self.page, index)?;
        let Some(bytes) = hit.range else {
            self.switch(&hit.file)?;
            self.jump = mapping::line_range(&self.draft, hit.line);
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
        self.status = "正在定位下一处光标".into();
        Ok(true)
    }
    pub(super) fn resume_caret(&mut self, next: NextCaret) -> Result<()> {
        let doc = self.edition.as_ref().context("等待页面更新")?;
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
            if mapping::locate(&next.source, line, page, i) == Some(next.bytes.clone()) {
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
        self.changed = (!edit.composing).then(Instant::now);
        self.pending |= self.dirty();
        self.status = "正在编辑页面正文".into();
    }
    pub fn cancel_inline(&mut self) -> Result<()> {
        ensure!(
            !self.conflict && self.current_text(&self.file)? == self.base,
            "磁盘内容已改变，已保留页面输入"
        );
        if let Some(edit) = &mut self.inline {
            edit.text.clone_from(&edit.printed);
            self.inline_changed();
            self.apply()?;
        }
        Ok(())
    }
    pub fn apply(&mut self) -> Result<()> {
        let Some(edit) = self.inline.as_ref() else {
            return Ok(());
        };
        if self.conflict || self.current_text(&self.file)? != self.base {
            self.conflict = true;
            bail!("源码已改变。页面输入已保留，可复制后载入磁盘版本。");
        }
        self.draft = edit.draft_source();
        let echo = (edit.text != edit.proof_text).then(|| (edit.words.clone(), edit.text.clone()));
        self.save()?;
        self.echo = echo;
        // A quick undo can restore the displayed version before a disk poll observes the edit.
        if self
            .edition
            .as_ref()
            .is_some_and(|doc| doc.inputs.texts.get(&self.file) == Some(&self.base))
            && self
                .inputs
                .as_ref()
                .is_some_and(|i| i.texts.get(&self.file) == Some(&self.base))
        {
            self.pending = false;
        }
        self.inline = None;
        self.send_live(&self.file.clone(), &self.draft.clone());
        self.status = if self.reviewing {
            "页面修改已保存为建议"
        } else {
            "页面修改已写回源文件"
        }
        .into();
        Ok(())
    }
}
