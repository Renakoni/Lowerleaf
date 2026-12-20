use super::Target;
use crate::app::editing::active_widget_id;
use crate::i18n::Text;
use crate::{
    editor::Editor,
    tex::{
        self,
        blocks::{Blocks, Context as BlockContext},
        tex_group,
    },
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{
    self,
    text::{CCursor, CCursorRange},
};
use std::ops::Range;

// Return the control sequence and the long title, both in original source bytes.
fn heading_at(
    src: &str,
    body: Range<usize>,
    caret: &Range<usize>,
) -> Option<(Range<usize>, Range<usize>)> {
    let mut start = body.start
        + src[body.start..caret.start]
            .rfind('\n')
            .map_or(0, |n| n + 1);
    loop {
        let line = &src[start..body.end];
        let mut rest = line.trim_start_matches([' ', '\t']);
        for prefix in [r"\setcounter{section}{1}", r"\setcounter{subsection}{1}"] {
            rest = rest.strip_prefix(prefix).unwrap_or(rest);
        }
        if let Some(command) = rest.strip_prefix('\\') {
            let n = command.bytes().take_while(u8::is_ascii_alphabetic).count();
            if matches!(
                &command[..n],
                "section" | "subsection" | "subsubsection" | "paragraph" | "subparagraph"
            ) {
                let at = body.end - rest.len();
                let args = command[n..].trim_start();
                let args = args.strip_prefix('*').unwrap_or(args).trim_start();
                let args = if args.starts_with('[') {
                    tex_group(args, true)?.1
                } else {
                    args
                };
                let (title, tail) = tex_group(args, false)?;
                let end = body.end - tail.len();
                // Include indentation and Lowerleaf's generated counter prefix as hit targets.
                if start <= caret.start && caret.end <= end {
                    return Some((at..at + n + 1, end - 1 - title.len()..end - 1));
                }
                return None;
            }
        }
        if start == body.start || line.lines().next().unwrap_or("").trim().is_empty() {
            return None;
        }
        start = body.start + src[body.start..start - 1].rfind('\n').map_or(0, |n| n + 1);
    }
}

impl Target {
    pub fn format_heading(
        self,
        ctx: &egui::Context,
        e: &mut Editor,
        format: tex::Format,
        blank: bool,
    ) -> Result<bool> {
        self.valid(e)?;
        let body = self.body(e)?;
        let prefix = format.delimiters().0;
        let field = if blank {
            Some(body.clone())
        } else {
            e.block.as_ref().map(|b| b.range.clone())
        };
        let (range, mut text, selection) = if let Some((cmd, title)) =
            heading_at(&self.source, body.clone(), &self.range)
        {
            ensure!(
                BlockContext::at(&self.source, cmd.start, body.clone(), e.file != e.main).plain(),
                Text::SelectHeading.get()
            );
            let name = prefix.trim_end_matches('{');
            let caret = |p: usize| {
                let offset = p.clamp(title.start, title.end) - title.start;
                if prefix.is_empty() {
                    cmd.start + offset
                } else {
                    title.start - cmd.len() + name.len() + offset
                }
            };
            let selection = caret(self.range.start)..caret(self.range.end);
            if prefix.is_empty() {
                (
                    cmd.start..title.end + 1,
                    self.source[title].to_owned(),
                    selection,
                )
            } else {
                (cmd, name.to_owned(), selection)
            }
        } else if !prefix.is_empty() {
            let mut r = self
                .paragraph(e, body.clone())
                .context(Text::SingleParagraph.get())?;
            if !self.source[r.clone()].trim().is_empty() {
                let mut at = r.start;
                let mut lines = self.source[r.clone()]
                    .split_inclusive('\n')
                    .filter_map(|line| {
                        let start = at;
                        at += line.len();
                        let code = tex::tokens(line)
                            .find(|(_, t, _)| *t == "%")
                            .map_or(line, |(i, _, _)| &line[..i]);
                        (!code.trim().is_empty()).then(|| {
                            start + code.len() - code.trim_start().len()
                                ..start + code.trim_end().len()
                        })
                    });
                let first = lines.next().context(Text::CommentHeading.get())?;
                r = first.start..lines.last().map_or(first.end, |line| line.end);
            }
            let caret = |p: usize| p.clamp(r.start, r.end) + prefix.len();
            let selection = caret(self.range.start)..caret(self.range.end);
            let text = format!("{prefix}{}}}", &self.source[r.clone()]);
            (r, text, selection)
        } else {
            return Ok(blank);
        };
        if self.source[range.clone()] == text {
            return Ok(blank);
        }
        let inserted = text.len();
        if range.end == body.end && self.source[range.end..].starts_with(r"\end{document}") {
            text.push_str(if self.source.contains("\r\n") {
                "\r\n"
            } else {
                "\n"
            });
        }
        let id = active_widget_id(e, blank);
        let mut block = e.block.take();
        self.splice(ctx, e, range.clone(), &text, None);
        if !self.paper {
            self.source_selection(ctx, e, selection);
            return Ok(false);
        }
        e.jump = Some(selection.clone());
        if let Some(mut field) = field
            && field.start <= range.start
            && range.end <= field.end
        {
            let chapter = e.file != e.main;
            let context = BlockContext::at(&self.source, field.start, body, chapter);
            let old = Blocks::new(&self.source[field.clone()], context);
            field.end = field.end - range.len() + inserted;
            let blocks = Blocks::new(&e.draft[field.clone()], context);
            let start = blocks.heading_caret(selection.start - field.start);
            let end = blocks.heading_caret(selection.end - field.start);
            if let (Some(a), Some(b)) = (start, end) {
                let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
                if let Some(previous) = state.cursor.char_range() {
                    let mut undo = state.undoer();
                    undo.add_undo(&(previous, tex::displayed(&old.text).0));
                    state.set_undoer(undo);
                }
                state
                    .cursor
                    .set_char_range(Some(CCursorRange::two(CCursor::new(a), CCursor::new(b))));
                state.store(ctx, id);
                ctx.memory_mut(|m| m.request_focus(id));
                if let Some(b) = &mut block {
                    b.range = field;
                    b.caret = None;
                }
                e.block = block;
                return Ok(blank);
            }
        }
        Ok(false)
    }
    pub fn format(mut self, ctx: &egui::Context, e: &mut Editor, f: tex::Format) -> Result<()> {
        use tex::Format::*;
        self.valid(e)?;
        let inline = matches!(f, Bold | Italic | Underline | Monospace);
        if matches!(f, List | Numbered | Nest | Unnest) {
            let body = self.body(e)?;
            let relative = self.range.start - body.start..self.range.end - body.start;
            let (range, mut text, caret) =
                crate::tex::lists::edit(&self.source[body.clone()], relative, f)?;
            let range = body.start + range.start..body.start + range.end;
            if range.end == body.end && self.source[range.end..].starts_with(r"\end{document}") {
                text.push_str(if self.source.contains("\r\n") {
                    "\r\n"
                } else {
                    "\n"
                });
            }
            let inserted = self.splice(ctx, e, range, &text, None);
            let pos = inserted.start + caret;
            if !self.paper {
                self.source_selection(ctx, e, pos..pos);
            }
            return Ok(());
        }
        if self.paper && inline && self.range.is_empty() {
            let word = |c: char| c.is_alphanumeric();
            let left = self.source[..self.range.start]
                .chars()
                .rev()
                .take_while(|&c| word(c))
                .map(char::len_utf8)
                .sum::<usize>();
            let right = self.source[self.range.end..]
                .chars()
                .take_while(|&c| word(c))
                .map(char::len_utf8)
                .sum::<usize>();
            ensure!(left + right > 0, Text::SelectToFormat.get());
            self.range = self.range.start - left..self.range.end + right;
        }
        let (left, right) = f.delimiters();
        let structure = matches!(f, Center | Quote | Indent | Outdent);
        if structure {
            ensure!(self.ordinary_paragraph(e), Text::FormatParagraph.get());
        }
        if structure && (self.range.is_empty() || matches!(f, Indent | Outdent)) {
            self.range.start = self.source[..self.range.start]
                .rfind('\n')
                .map_or(0, |i| i + 1);
            self.range.end += self.source[self.range.end..]
                .find(['\r', '\n'])
                .unwrap_or(self.source.len() - self.range.end);
        }
        let selected = self.selected();
        let wrapper =
            if matches!(f, Italic) && self.source[..self.range.start].ends_with(r"\textit{") {
                r"\textit{"
            } else {
                left
            };
        let mut inner = None;
        let out = if matches!(f, Indent | Outdent) {
            selected
                .replace("\r\n", "\n")
                .split('\n')
                .map(|l| {
                    if matches!(f, Indent) {
                        format!("  {l}")
                    } else {
                        l.strip_prefix("  ")
                            .or_else(|| l.strip_prefix([' ', '\t']))
                            .unwrap_or(l)
                            .into()
                    }
                })
                .collect::<Vec<String>>()
                .join("\n")
        } else if inline
            && self.source[..self.range.start].ends_with(wrapper)
            && self.source[self.range.end..].starts_with(right)
            && tex_group(&self.source[self.range.start - 1..], false)
                .is_some_and(|(arg, _)| arg == selected)
        {
            let out = selected.to_owned();
            self.range = self.range.start - wrapper.len()..self.range.end + right.len();
            inner = Some(0..out.len());
            out
        } else {
            inner = Some(left.len()..left.len() + selected.len());
            format!("{left}{selected}{right}")
        };
        self.insert_snippet(ctx, e, self.range.clone(), &out, None)?;
        if !self.paper
            && let Some(inner) = inner
        {
            let index = |n| {
                self.range.start
                    + if self.source.contains("\r\n") {
                        out[..n].replace("\r\n", "\n").replace('\n', "\r\n").len()
                    } else {
                        n
                    }
            };
            self.source_selection(ctx, e, index(inner.start)..index(inner.end));
        }
        Ok(())
    }
}
