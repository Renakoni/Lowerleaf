mod form;
mod format;
mod table;
mod typst;

use super::editing::{View, active_widget_id, disk_offset, editing_id};
use crate::i18n::{self, Text};
use crate::{
    editor::Editor,
    tex::{
        self,
        blocks::{Blocks, Context as BlockContext},
    },
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{
    self,
    text::{CCursor, CCursorRange},
};
pub use form::PaperForm;
use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
};
pub use table::PaperTable;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Math,
    Display,
    Citation,
    Label,
    Reference,
    Link,
    FigurePath,
}
impl Kind {
    pub fn paper(self) -> Option<PaperInput> {
        Some(match self {
            Self::Math => PaperInput::Math,
            Self::Display => PaperInput::Display,
            Self::Link => PaperInput::Link,
            Self::Citation => PaperInput::Citation,
            Self::Label | Self::Reference | Self::FigurePath => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum PaperInput {
    Math,
    Display,
    Link,
    Citation,
}
impl PaperInput {
    fn title(self) -> &'static str {
        match self {
            Self::Math => Text::InlineMath.get(),
            Self::Display => Text::DisplayMath.get(),
            Self::Citation => Text::Citation.get(),
            Self::Link => Text::Link.get(),
        }
    }
}
pub fn block_range(
    source: &str,
    chapter: bool,
    range: Range<usize>,
    selection: Range<usize>,
) -> Option<Range<usize>> {
    let body = tex::body(source, chapter)?;
    if range.start < body.start || range.end > body.end {
        return None;
    }
    let blocks = Blocks::new(
        source.get(range.clone())?,
        BlockContext::at(source, range.start, body, chapter),
    );
    let (shown, map) = tex::displayed(&blocks.text);
    let offset = |i: usize| {
        if map.is_empty() {
            (i <= shown.chars().count()).then(|| tex::byte_index(&shown, i))
        } else {
            map.get(i).copied()
        }
    };
    let a = offset(selection.start)?;
    let b = offset(selection.end)?;
    let raw = range.start + blocks.source_byte(a)?..range.start + blocks.source_byte(b)?;
    // Crossing a generated heading or a layout marker would also remove its TeX wrapper.
    (source.get(raw.clone())?.replace("\r\n", "\n") == blocks.text.get(a..b)?).then_some(raw)
}
pub struct Target {
    file: PathBuf,
    root: PathBuf,
    source: String,
    pub range: Range<usize>,
    pub paper: bool,
}

impl Target {
    pub fn on_paper(e: &Editor, view: View, blank: bool) -> bool {
        view == View::Proof || blank || (view == View::Split && e.paper_cursor)
    }
    pub fn capture(ctx: &egui::Context, e: &Editor, view: View, blank: bool) -> Result<Self> {
        let paper = Self::on_paper(e, view, blank);
        let range = Self::selection_range(ctx, e, paper, blank)?;
        Ok(Self {
            file: e.file.clone(),
            root: e.root.clone(),
            source: e.draft.clone(),
            range,
            paper,
        })
    }
    // Immediate edits need only the range. Dialogs also retain a snapshot in capture().
    pub(super) fn selection_range(
        ctx: &egui::Context,
        e: &Editor,
        paper: bool,
        blank: bool,
    ) -> Result<Range<usize>> {
        ensure!(
            e.manuscript_source() && !e.conflict && !e.composing,
            Text::PlaceCaret.get()
        );
        ensure!(
            !paper || blank || e.block.is_some() || e.inline.is_some(),
            Text::PickBody.get()
        );
        let id = if paper {
            active_widget_id(e, blank)
        } else {
            editing_id(e)
        };
        let state = egui::TextEdit::load_state(ctx, id)
            .and_then(|s| s.cursor.char_range())
            .context(Text::ClickInsert.get())?;
        let [a, b] = state.sorted_cursors();
        let chars = a.index..b.index;
        let range = if paper {
            if let Some(edit) = &e.inline {
                edit.source_range(&e.draft, chars)?
            } else {
                let r = if blank {
                    tex::body(&e.draft, e.file != e.main)
                } else {
                    e.block.as_ref().map(|b| b.range.clone())
                }
                .context(Text::ClickBody.get())?;
                block_range(&e.draft, e.file != e.main, r, chars)
                    .context(Text::InvalidSelection.get())?
            }
        } else {
            let text = e.draft.replace("\r\n", "\n");
            let index = |i| disk_offset(&e.draft, tex::byte_index(&text, i));
            index(chars.start)..index(chars.end)
        };
        Ok(range)
    }
    fn ordinary_paragraph(&self, e: &Editor) -> bool {
        if !self.paper {
            return true;
        }
        let chapter = e.file != e.main;
        tex::body(&e.draft, chapter).is_some_and(|b| {
            b.start <= self.range.start
                && self.range.end <= b.end
                && BlockContext::at(&e.draft, self.range.start, b, chapter).plain()
        })
    }
    fn body(&self, e: &Editor) -> Result<Range<usize>> {
        tex::body(&self.source, e.file != e.main)
            .filter(|r| r.start <= self.range.start && self.range.end <= r.end)
            .context(Text::PlaceBodyCaret.get())
    }

    fn paragraph(&self, e: &Editor, body: Range<usize>) -> Option<Range<usize>> {
        let src = &self.source;
        let line = body.start
            + src[body.start..self.range.start]
                .rfind('\n')
                .map_or(0, |n| n + 1);
        let tail = &src[line..body.end];
        let line_end = line + tail.find(['\r', '\n']).unwrap_or(tail.len());
        let range = if src[line..line_end].trim().is_empty() && self.range.end <= line_end {
            self.range.clone()
        } else {
            let mut at = body.start;
            crate::project::revisions::paragraphs(&src[body.clone()])
                .into_iter()
                .find_map(|p| {
                    let start = at;
                    at += p.len();
                    let end = start + p.trim_end().len();
                    (start <= self.range.start
                        && self.range.end <= start + p.trim_end_matches(['\r', '\n']).len()
                        && line <= end)
                        .then_some(start..end.max(self.range.end))
                })?
        };
        let chapter = e.file != e.main;
        let context = BlockContext::at(src, range.start, body.clone(), chapter);
        if !context.plain() || !BlockContext::at(src, range.end, body, chapter).plain() {
            return None;
        }
        for l in src[range.clone()].lines() {
            for (at, token, math) in tex::tokens(l).take_while(|(_, t, _)| *t != "%") {
                if matches!(token, r"\[" | r"\]" | "$$") {
                    return None;
                }
                if token == r"\" && !math {
                    let cmd = &l[at + 1..];
                    let n = cmd.bytes().take_while(u8::is_ascii_alphabetic).count();
                    if !matches!(
                        &cmd[..n],
                        "emph"
                            | "textit"
                            | "textbf"
                            | "texttt"
                            | "underline"
                            | "cite"
                            | "citep"
                            | "citet"
                            | "ref"
                            | "eqref"
                            | "pageref"
                            | "href"
                            | "url"
                            | "label"
                            | "footnote"
                            | "ensuremath"
                            | "noindent"
                            | "LaTeX"
                            | "TeX"
                    ) {
                        return None;
                    }
                }
            }
        }
        Some(range)
    }

    fn object_paragraph(&self, e: &Editor) -> Result<Range<usize>> {
        self.paragraph(e, self.body(e)?)
            .context(Text::PickParagraph.get())
    }

    fn block_insertion(&self, e: &Editor) -> Result<usize> {
        if self.paper {
            Ok(self.object_paragraph(e)?.end)
        } else {
            let pos = self.range.end;
            let end = pos
                + self.source[pos..]
                    .find(['\r', '\n'])
                    .unwrap_or(self.source.len() - pos);
            let start = self.source[..pos].rfind('\n').map_or(0, |i| i + 1);
            if self.source[start..end].trim_start().starts_with(r"\end{") {
                Ok(start)
            } else {
                Ok(end)
            }
        }
    }

    pub fn insert_image(&self, ctx: &egui::Context, e: &mut Editor) -> Result<bool> {
        let typst = e.typst_source();
        let formats: &[&str] = if typst {
            &["png", "jpg", "jpeg", "svg", "pdf", "webp", "gif"]
        } else {
            &["png", "jpg", "jpeg", "pdf"]
        };
        let at = if typst {
            self.range.end
        } else {
            self.block_insertion(e)?
        };
        let Some(file) = rfd::FileDialog::new()
            .set_title(Text::InsertImage.get())
            .set_directory(&e.root)
            .add_filter(Text::Image.get(), formats)
            .pick_file()
        else {
            return Ok(false);
        };
        self.valid(e)?;
        let file = file.canonicalize().context(Text::MissingImage.get())?;
        ensure!(
            file.is_file()
                && file
                    .extension()
                    .is_some_and(|s| formats.iter().any(|ext| s.eq_ignore_ascii_case(ext))),
            Text::SupportedImage.get()
        );
        let relative = match file.strip_prefix(&e.root) {
            Ok(path) => path.to_owned(),
            Err(_) => {
                Path::new("figures").join(file.file_name().context(Text::MissingImageName.get())?)
            }
        };
        let path = relative
            .to_str()
            .context(Text::ImagePathEncoding.get())?
            .replace('\\', "/");
        ensure!(
            (typst && !path.contains(['"', '\n', '\r']))
                || !path.contains(['{', '}', '%', '#', '\n', '\r', '~', '^', '"']),
            Text::RenameImage.get()
        );
        let dest = e.root.join(&relative);
        if file != dest {
            let parent = dest.parent().context(Text::ImageFolderMissing.get())?;
            fs::create_dir_all(parent)?;
            ensure!(
                parent.canonicalize()?.starts_with(&e.root),
                Text::ImageFolderOutside.get()
            );
            if dest.exists() {
                ensure!(
                    fs::read(&file)? == fs::read(&dest)?,
                    Text::ImageExists.get()
                );
            } else {
                let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
                std::io::copy(&mut fs::File::open(&file)?, &mut tmp)?;
                tmp.persist_noclobber(&dest)?;
            }
            if let Some(d) = &mut e.untitled {
                d.project_name.get_or_insert_with(|| "manuscript".into());
                d.blank = false;
            }
        }
        if typst {
            self.typst_image(ctx, e, &path)?;
        } else {
            self.figure(ctx, e, at, &path)?;
        }
        Ok(true)
    }
    fn figure(&self, ctx: &egui::Context, e: &mut Editor, at: usize, path: &str) -> Result<()> {
        let prefix =
            "\n\n\\begin{figure}[htbp]\n\\centering\n\\includegraphics[width=0.75\\linewidth]{";
        let text = format!("{prefix}{path}}}\n\\end{{figure}}\n\n");
        let inserted = self.insert_snippet(ctx, e, at..at, &text, Some("graphicx"))?;
        if path.is_empty() {
            let caret = inserted.start + disk_offset(&e.draft[inserted.clone()], prefix.len());
            self.source_selection(ctx, e, caret..caret);
        }
        Ok(())
    }

    fn insert_snippet(
        &self,
        ctx: &egui::Context,
        e: &mut Editor,
        range: Range<usize>,
        text: &str,
        package: Option<&str>,
    ) -> Result<Range<usize>> {
        let mut preamble = None;
        if let Some(package) = package {
            let owner = e.tex_preamble()?;
            let disk;
            let master = if owner == e.file {
                &self.source
            } else {
                disk = e.current_text(&owner)?;
                &disk
            };
            if let Some(pos) = package_position(master, package)? {
                let line = format!(
                    "\\usepackage{{{package}}}{}",
                    if master.contains("\r\n") {
                        "\r\n"
                    } else {
                        "\n"
                    }
                );
                if owner == e.file {
                    ensure!(
                        pos <= range.start || range.end <= pos,
                        Text::CrossesPreamble.get()
                    );
                    preamble = Some((pos, line));
                } else {
                    let mut next = master.clone();
                    next.insert_str(pos, &line);
                    e.write_text(&owner, master, &next)?;
                }
            }
        }
        let mut text = text.replace("\r\n", "\n");
        if self.paper
            && self.source[range.end..].starts_with(r"\end{document}")
            && !text.ends_with('\n')
        {
            text.push('\n');
        }
        if self.source.contains("\r\n") {
            text = text.replace('\n', "\r\n");
        }
        Ok(self.splice(ctx, e, range, &text, preamble))
    }

    fn valid(&self, e: &Editor) -> Result<()> {
        ensure!(
            e.root == self.root
                && e.file == self.file
                && e.draft == self.source
                && !e.conflict
                && e.current_text(&e.file)? == e.base,
            Text::Reselect.get()
        );
        Ok(())
    }
    fn selected(&self) -> &str {
        &self.source[self.range.clone()]
    }

    pub fn insert_source(&self, ctx: &egui::Context, e: &mut Editor, kind: Kind) -> Result<()> {
        self.valid(e)?;
        if e.typst_source() {
            return self.typst_insert(ctx, e, kind);
        }
        let selected = self.selected();
        let (range, prefix, content, suffix) = match kind {
            Kind::FigurePath => return self.figure(ctx, e, self.block_insertion(e)?, ""),
            Kind::Citation | Kind::Reference | Kind::Label => {
                let prefix = match kind {
                    Kind::Citation => r"\cite{",
                    Kind::Reference => r"\ref{",
                    _ => r"\label{",
                };
                (self.range.end..self.range.end, prefix, "", "}")
            }
            Kind::Math => (self.range.clone(), r"\(", selected, r"\)"),
            Kind::Display => (self.range.clone(), "\n\\[\n", selected, "\n\\]\n"),
            Kind::Link => (self.range.clone(), r"\href{}{", selected, "}"),
        };
        let text = format!("{prefix}{content}{suffix}");
        let inserted = self.insert_snippet(
            ctx,
            e,
            range,
            &text,
            (kind == Kind::Link).then_some("hyperref"),
        )?;
        let start = if kind == Kind::Link {
            r"\href{".len()
        } else {
            prefix.len()
        };
        let end = if matches!(kind, Kind::Math | Kind::Display) {
            start + content.len() - content.matches("\r\n").count()
        } else {
            start
        };
        let actual = &e.draft[inserted.clone()];
        let offset = |p| inserted.start + disk_offset(actual, p);
        self.source_selection(ctx, e, offset(start)..offset(end));
        Ok(())
    }

    fn source_selection(&self, ctx: &egui::Context, e: &mut Editor, bytes: Range<usize>) {
        let id = editing_id(e);
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        let cursor = |n| CCursor::new(e.draft[..n].replace("\r\n", "\n").chars().count());
        state.cursor.set_char_range(Some(CCursorRange::two(
            cursor(bytes.start),
            cursor(bytes.end),
        )));
        state.store(ctx, id);
        e.jump = Some(bytes);
        ctx.memory_mut(|m| m.request_focus(id));
    }

    pub fn insert_symbol(
        &self,
        ctx: &egui::Context,
        e: &mut Editor,
        symbol: &crate::app::symbols::Symbol,
    ) -> Result<()> {
        self.valid(e)?;
        let command = symbol.command;
        let text = if self.paper {
            format!(r"\ensuremath{{{command}}}")
        } else if command.ends_with(|c: char| c.is_ascii_alphabetic())
            && self.source[self.range.end..].starts_with(|c: char| c.is_ascii_alphabetic())
        {
            format!("{command}{{}}")
        } else {
            command.to_owned()
        };
        self.insert_snippet(ctx, e, self.range.clone(), &text, symbol.package)?;
        Ok(())
    }
    fn splice(
        &self,
        ctx: &egui::Context,
        e: &mut Editor,
        mut r: Range<usize>,
        text: &str,
        preamble: Option<(usize, String)>,
    ) -> Range<usize> {
        let cursor = |s: &str, n: usize| CCursor::new(s[..n].replace("\r\n", "\n").chars().count());
        let id = editing_id(e);
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        let mut undo = state.undoer();
        undo.add_undo(&(
            CCursorRange::two(
                cursor(&e.draft, self.range.start),
                cursor(&e.draft, self.range.end),
            ),
            e.draft.replace("\r\n", "\n"),
        ));
        if let Some((pos, line)) = preamble {
            e.draft.insert_str(pos, &line);
            if pos <= r.start {
                r = r.start + line.len()..r.end + line.len();
            }
        }
        let start = r.start;
        let end = start + text.len();
        e.draft.replace_range(r, text);
        let caret = CCursorRange::one(cursor(&e.draft, end));
        state.cursor.set_char_range(Some(caret));
        state.set_undoer(undo);
        state.store(ctx, id);
        e.block = None;
        e.inline = None;
        e.jump = Some(end..end);
        e.edited(true);
        e.paper_cursor = self.paper;
        start..end
    }
}

fn package_position(source: &str, name: &str) -> Result<Option<usize>> {
    let mut depth = 0usize;
    let mut comment = false;
    for (at, token, _) in tex::tokens(source) {
        if comment {
            comment = token != "\n";
            continue;
        }
        match token {
            "%" => comment = true,
            "{" => depth += 1,
            "}" => depth = depth.saturating_sub(1),
            "\\" if depth == 0 => {
                let tail = &source[at + 1..];
                if let Some(args) = tail.strip_prefix("begin")
                    && tex::tex_group(args, false).is_some_and(|(env, _)| env == "document")
                {
                    return Ok(Some(at));
                }
                if let Some(args) = tail
                    .strip_prefix("usepackage")
                    .or_else(|| tail.strip_prefix("RequirePackage"))
                {
                    let args = tex::tex_group(args, true).map_or(args, |(_, tail)| tail);
                    if tex::tex_group(args, false)
                        .is_some_and(|(list, _)| list.split(',').any(|p| p.trim() == name))
                    {
                        return Ok(None);
                    }
                }
            }
            _ => {}
        }
    }
    anyhow::bail!(i18n::load_package(name))
}
