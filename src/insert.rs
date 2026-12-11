use crate::{
    blocks::{Blocks, Context as BlockContext},
    editor::Editor,
    mapping, project, source,
    workspace::{View, editing_id},
    writing::{self, tex_group},
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{
    self,
    text::{CCursor, CCursorRange},
};
use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Math,
    Display,
    Symbol,
    Citation,
    Label,
    Reference,
    Link,
}
impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Math => "行内公式",
            Self::Display => "独立公式",
            Self::Symbol => "数学符号",
            Self::Citation => "文献引用",
            Self::Label => "标签",
            Self::Reference => "交叉引用",
            Self::Link => "超链接",
        }
    }
}
pub fn widget_id(e: &Editor, blank: bool) -> egui::Id {
    if blank {
        egui::Id::new(("writing", &e.root, &e.file, e.edit_epoch))
    } else if let Some(b) = &e.block {
        egui::Id::new(("proof-block", &e.root, &e.file, e.edit_epoch, b.range.start))
    } else if e.inline.is_some() {
        egui::Id::new(("paper-edit", &e.root, &e.file, e.edit_epoch, e.page))
    } else {
        editing_id(e, View::Source)
    }
}
pub fn block_range(
    source: &str,
    chapter: bool,
    range: Range<usize>,
    selection: Range<usize>,
) -> Option<Range<usize>> {
    let body = writing::body(source, chapter)?;
    if range.start < body.start || range.end > body.end {
        return None;
    }
    let blocks = Blocks::new(
        source.get(range.clone())?,
        BlockContext::at(source, range.start, body, chapter),
    );
    let (shown, map) = writing::displayed(&blocks.text);
    let offset = |i: usize| {
        if map.is_empty() {
            (i <= shown.chars().count()).then(|| writing::byte_index(&shown, i))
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
    pub fn capture(ctx: &egui::Context, e: &Editor, view: View, blank: bool) -> Result<Self> {
        ensure!(
            project::is_tex(&e.file) && !e.conflict && !e.composing,
            "请在可编辑的 LaTeX 正文或源码中定位光标"
        );
        let paper = blank
            || e.paper_cursor
            || view == View::Proof
            || e.block.is_some()
            || e.inline.is_some();
        let state = egui::TextEdit::load_state(ctx, widget_id(e, blank))
            .and_then(|s| s.cursor.char_range())
            .context("请先点击要插入的位置")?;
        let [a, b] = state.sorted();
        let chars = a.index..b.index;
        let range = if paper {
            if let Some(edit) = &e.inline {
                ensure!(!edit.composing, "请先完成输入法选字");
                let current = edit.draft_source();
                ensure!(current == e.draft, "排版选区正在更新");
                let raw_len = if edit.text == edit.printed {
                    edit.range.len()
                } else {
                    mapping::escape_text(&edit.text).len()
                };
                let raw = current
                    .get(edit.range.start..edit.range.start + raw_len)
                    .context("排版选区已更新")?;
                let prefix = |i: usize| {
                    let t = &edit.text[..writing::byte_index(&edit.text, i)];
                    if raw == edit.text {
                        Some(t.len())
                    } else if raw == mapping::escape_text(&edit.text) {
                        Some(mapping::escape_text(t).len())
                    } else {
                        let (s, offsets) = writing::prose_projection(raw);
                        (s == edit.text).then(|| offsets.get(i).copied()).flatten()
                    }
                };
                edit.range.start + prefix(chars.start).context("当前位置没有唯一的源码映射")?
                    ..edit.range.start + prefix(chars.end).context("当前位置没有唯一的源码映射")?
            } else {
                let r = if blank {
                    writing::body(&e.draft, e.file != e.main)
                } else {
                    e.block.as_ref().map(|b| b.range.clone())
                }
                .context("请先在排版页点选可编辑的正文")?;
                block_range(&e.draft, e.file != e.main, r, chars)
                    .context("生成的编号或跨结构选区不能作为插入位置")?
            }
        } else {
            let text = e.draft.replace("\r\n", "\n");
            let index = |i| source::disk_offset(&e.draft, writing::byte_index(&text, i));
            index(chars.start)..index(chars.end)
        };
        Ok(Self {
            file: e.file.clone(),
            root: e.root.clone(),
            source: e.draft.clone(),
            range,
            paper,
        })
    }
    fn ordinary_paragraph(&self, e: &Editor) -> bool {
        if !self.paper {
            return true;
        }
        let chapter = e.file != e.main;
        writing::body(&e.draft, chapter).is_some_and(|b| {
            b.start <= self.range.start
                && self.range.end <= b.end
                && BlockContext::at(&e.draft, self.range.start, b, chapter).plain()
        })
    }
    fn body(&self, e: &Editor) -> Result<Range<usize>> {
        writing::body(&self.source, e.file != e.main)
            .filter(|r| r.start <= self.range.start && self.range.end <= r.end)
            .context("请在文档正文中定位光标")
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
            crate::revisions::paragraphs(&src[body.clone()])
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
            for (at, token, math) in writing::tokens(l).take_while(|(_, t, _)| *t != "%") {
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

    pub fn format_heading(
        self,
        ctx: &egui::Context,
        e: &mut Editor,
        format: writing::Format,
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
                "请选择正文中的标题"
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
                .context("请选择单个正文段落或已有标题；复杂结构可在源码中直接编辑")?;
            if !self.source[r.clone()].trim().is_empty() {
                let mut at = r.start;
                let mut lines = self.source[r.clone()]
                    .split_inclusive('\n')
                    .filter_map(|line| {
                        let start = at;
                        at += line.len();
                        let code = writing::tokens(line)
                            .find(|(_, t, _)| *t == "%")
                            .map_or(line, |(i, _, _)| &line[..i]);
                        (!code.trim().is_empty()).then(|| {
                            start + code.len() - code.trim_start().len()
                                ..start + code.trim_end().len()
                        })
                    });
                let first = lines.next().context("注释不能转换为标题")?;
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
        let id = widget_id(e, blank);
        let mut block = e.block.take();
        self.splice(ctx, e, range.clone(), &text, None);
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
                    undo.add_undo(&(previous, writing::displayed(&old.text).0));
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
    pub fn format(mut self, ctx: &egui::Context, e: &mut Editor, f: writing::Format) -> Result<()> {
        use writing::Format::*;
        self.valid(e)?;
        let inline = matches!(f, Bold | Italic | Underline | Monospace);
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
            ensure!(left + right > 0, "请先选中需要设置格式的文字");
            self.range = self.range.start - left..self.range.end + right;
        }
        let (left, right) = f.delimiters();
        let structure = matches!(f, List | Numbered | Center | Quote | Indent | Outdent);
        if structure {
            ensure!(self.ordinary_paragraph(e), "请在普通正文段落中设置此格式");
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
        } else if matches!(f, List | Numbered) {
            let env = if matches!(f, List) {
                "itemize"
            } else {
                "enumerate"
            };
            let rows = selected
                .replace("\r\n", "\n")
                .split('\n')
                .map(|l| format!("  \\item {}", l.trim()))
                .collect::<Vec<_>>()
                .join("\n");
            format!("\n\\begin{{{env}}}\n{rows}\n\\end{{{env}}}\n")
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
            e.jump = Some(index(inner.start)..index(inner.end));
        }
        Ok(())
    }
    fn object_paragraph(&self, e: &Editor) -> Result<Range<usize>> {
        self.paragraph(e, self.body(e)?)
            .context("请点选单个普通正文段落；标题、表格或复杂环境内的插入点可在源码视图指定")
    }

    pub fn insert_table(
        &self,
        ctx: &egui::Context,
        e: &mut Editor,
        rows: usize,
        cols: usize,
    ) -> Result<()> {
        self.valid(e)?;
        let at = self.block_insertion(e)?;
        let columns = format!("|{}", "l|".repeat(cols));
        let mut table =
            format!("\n\n\\begin{{center}}\n\\begin{{tabular}}{{{columns}}}\n\\hline\n");
        let first_cell = table.len();
        let row = format!("{} \\\\\n\\hline\n", " & ".repeat(cols - 1));
        table.push_str(&row.repeat(rows));
        table.push_str("\\end{tabular}\n\\end{center}\n\n");
        let table = if self.source.contains("\r\n") {
            table.replace('\n', "\r\n")
        } else {
            table
        };
        let caret = at + source::disk_offset(&table, first_cell);
        self.splice(ctx, e, at..at, &table, None);
        e.jump = Some(caret..caret);
        Ok(())
    }

    fn block_insertion(&self, e: &Editor) -> Result<usize> {
        if self.paper {
            Ok(self.object_paragraph(e)?.end)
        } else {
            Ok(self.range.end)
        }
    }

    pub fn insert_image(&self, ctx: &egui::Context, e: &mut Editor) -> Result<bool> {
        let at = self.block_insertion(e)?;
        let Some(file) = rfd::FileDialog::new()
            .set_title("插入图片")
            .set_directory(&e.root)
            .add_filter("图片", &["png", "jpg", "jpeg", "pdf"])
            .pick_file()
        else {
            return Ok(false);
        };
        self.valid(e)?;
        let file = file.canonicalize().context("找不到所选图片")?;
        ensure!(
            file.is_file() && image_file(&file),
            "请选择 PNG、JPEG 或 PDF 图片"
        );
        let relative = match file.strip_prefix(&e.root) {
            Ok(path) => path.to_owned(),
            Err(_) => Path::new("figures").join(file.file_name().context("缺少图片文件名")?),
        };
        let path = relative
            .to_str()
            .context("图片路径不是有效的 UTF-8")?
            .replace('\\', "/");
        ensure!(
            !path.contains(['{', '}', '%', '#', '\n', '\r', '~', '^', '"']),
            "图片路径含有 LaTeX 特殊字符，请先重命名"
        );
        let dest = e.root.join(&relative);
        if file != dest {
            let parent = dest.parent().context("缺少图片目录")?;
            fs::create_dir_all(parent)?;
            ensure!(
                parent.canonicalize()?.starts_with(&e.root),
                "图片目录位于工程外"
            );
            if dest.exists() {
                ensure!(
                    fs::read(&file)? == fs::read(&dest)?,
                    "工程中已有同名图片，请先重命名"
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
        let text = format!(
            "\n\n\\begin{{figure}}[htbp]\n\\centering\n\\includegraphics[width=0.75\\linewidth]{{{path}}}\n\\end{{figure}}\n\n"
        );
        self.insert_snippet(ctx, e, at..at, &text, Some("graphicx"))?;
        Ok(true)
    }

    fn insert_snippet(
        &self,
        ctx: &egui::Context,
        e: &mut Editor,
        range: Range<usize>,
        text: &str,
        package: Option<&str>,
    ) -> Result<()> {
        let mut preamble = None;
        if let Some(package) = package {
            let disk;
            let master = if e.main == e.file {
                &self.source
            } else {
                disk = e.current_text(&e.main)?;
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
                if e.main == e.file {
                    ensure!(
                        pos <= range.start || range.end <= pos,
                        "选区跨越了导言区和正文"
                    );
                    preamble = Some((pos, line));
                } else {
                    let mut next = master.clone();
                    next.insert_str(pos, &line);
                    e.write_text(&e.main.clone(), master, &next)?;
                }
            }
        }
        if e.draft.contains("\r\n") {
            self.splice(
                ctx,
                e,
                range,
                &text.replace("\r\n", "\n").replace('\n', "\r\n"),
                preamble,
            );
        } else {
            self.splice(ctx, e, range, text, preamble);
        }
        Ok(())
    }

    fn valid(&self, e: &Editor) -> Result<()> {
        ensure!(
            e.root == self.root
                && e.file == self.file
                && e.draft == self.source
                && !e.conflict
                && e.current_text(&e.file)? == e.base,
            "原文已更新，请重新选择插入位置"
        );
        Ok(())
    }
    fn selected(&self) -> &str {
        &self.source[self.range.clone()]
    }
    fn splice(
        &self,
        ctx: &egui::Context,
        e: &mut Editor,
        mut r: Range<usize>,
        text: &str,
        preamble: Option<(usize, String)>,
    ) {
        let cursor = |s: &str, n: usize| CCursor::new(s[..n].replace("\r\n", "\n").chars().count());
        let id = editing_id(e, View::Source);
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
        let end = r.start + text.len();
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
    }
}

pub struct Form {
    kind: Kind,
    target: Target,
    value: String,
    caption: String,
    reference: Vec<(String, String)>,
    symbol: &'static str,
    first_frame: bool,
    pub error: Option<String>,
}
impl Form {
    pub fn new(
        kind: Kind,
        mut target: Target,
        e: &Editor,
        refs: Vec<(String, String)>,
    ) -> Result<Self> {
        if target.paper && kind == Kind::Display {
            let paragraph = target.object_paragraph(e)?;
            if !target.range.is_empty() {
                let body = target.body(e)?;
                let chapter = e.file != e.main;
                ensure!(
                    BlockContext::at(&target.source, target.range.start, body.clone(), chapter)
                        .plain()
                        && BlockContext::at(&target.source, target.range.end, body, chapter)
                            .plain(),
                    "请选择完整的公式内容，选区不能截断 LaTeX 命令"
                );
            } else {
                target.range = paragraph.end..paragraph.end;
            }
        }
        let selected = target.selected().to_owned();
        let reference = if kind == Kind::Reference {
            let mut labels = Vec::new();
            if let Some(inputs) = &e.inputs {
                for (file, txt) in &inputs.texts {
                    if project::is_tex(file) {
                        for line in (if file == &e.file { &e.draft } else { txt }).lines() {
                            let code = writing::tokens(line)
                                .find(|(_, s, _)| *s == "%")
                                .map_or(line, |(i, _, _)| &line[..i]);
                            for s in code.split(r"\label{").skip(1) {
                                if let Some((key, _)) = s.split_once('}')
                                    && valid_key(key)
                                {
                                    labels.push((key.to_owned(), file.display().to_string()));
                                }
                            }
                        }
                    }
                }
            }
            labels.sort();
            labels.dedup();
            labels
        } else {
            refs
        };
        Ok(Self {
            kind,
            target,
            value: if matches!(kind, Kind::Math | Kind::Display) {
                selected.clone()
            } else {
                String::new()
            },
            caption: if kind == Kind::Link {
                selected
            } else {
                String::new()
            },
            reference,
            symbol: r"\alpha",
            first_frame: true,
            error: None,
        })
    }
    fn snippet(&self) -> Result<(String, bool)> {
        let v = self.value.trim();
        Ok(match self.kind {
            Kind::Math | Kind::Display => {
                ensure!(!v.is_empty(), "请输入公式");
                (
                    if self.kind == Kind::Math {
                        format!(r"\({v}\)")
                    } else {
                        format!("\n\\[\n{v}\n\\]\n")
                    },
                    false,
                )
            }
            Kind::Symbol => (format!("\\ensuremath{{{}}}", self.symbol), false),
            Kind::Citation | Kind::Label | Kind::Reference => {
                ensure!(valid_key(v), "请选择或输入有效的引用键");
                let cmd = match self.kind {
                    Kind::Citation => "cite",
                    Kind::Label => "label",
                    _ => "ref",
                };
                (format!("\\{cmd}{{{v}}}"), true)
            }
            Kind::Link => {
                ensure!(
                    (v.starts_with("https://")
                        || v.starts_with("http://")
                        || v.starts_with("mailto:"))
                        && !v.chars().any(|c| c.is_whitespace() || "{}\\^".contains(c)),
                    "请输入有效的 HTTP、HTTPS 或 mailto 链接"
                );
                let label = if self.caption.is_empty() {
                    mapping::escape_text(v)
                } else if self.caption == self.target.selected() {
                    self.caption.clone()
                } else {
                    mapping::escape_text(&self.caption)
                };
                let url = v.replace('%', r"\%").replace('#', r"\#");
                (format!("\\href{{{url}}}{{{label}}}"), false)
            }
        })
    }
    pub fn show(&mut self, ctx: &egui::Context, e: &mut Editor) -> Result<(bool, bool)> {
        let mut submit = false;
        let mut close = false;
        let modal = egui::Modal::new("insert-object".into()).show(ctx, |ui| {
            let layer = ui.layer_id();
            let focus = !ui.is_sizing_pass()
                && ui.memory(|m| m.top_modal_layer() == Some(layer))
                && std::mem::take(&mut self.first_frame);
            ui.set_width(440.);
            ui.heading(format!("插入{}", self.kind.title()));
            let anchor = if matches!(self.kind, Kind::Citation | Kind::Label | Kind::Reference) {
                self.target.range.end
            } else {
                self.target.range.start
            };
            let line = self.target.source[..anchor]
                .bytes()
                .filter(|b| *b == b'\n')
                .count()
                + 1;
            ui.small(format!(
                "{}  ·  {}  ·  第 {} 行",
                if self.target.paper && self.kind == Kind::Display && self.target.range.is_empty() {
                    "排版正文 · 段落之后"
                } else if self.target.paper {
                    "排版正文"
                } else {
                    "源码"
                },
                self.target.file.display(),
                line
            ));
            ui.separator();
            match self.kind {
                Kind::Math | Kind::Display => {
                    ui.label("LaTeX 公式");
                    let field = ui.add(
                        egui::TextEdit::multiline(&mut self.value)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .desired_rows(3),
                    );
                    if focus {
                        field.request_focus();
                    }
                }
                Kind::Symbol => {
                    ui.horizontal_wrapped(|ui| {
                        for (label, cmd) in [
                            ("α", r"\alpha"),
                            ("β", r"\beta"),
                            ("γ", r"\gamma"),
                            ("π", r"\pi"),
                            ("Δ", r"\Delta"),
                            ("μ", r"\mu"),
                            ("∞", r"\infty"),
                            ("≤", r"\leq"),
                            ("≥", r"\geq"),
                            ("≠", r"\neq"),
                            ("×", r"\times"),
                            ("±", r"\pm"),
                            ("→", r"\to"),
                            ("∑", r"\sum"),
                        ] {
                            ui.selectable_value(&mut self.symbol, cmd, label);
                        }
                    });
                }
                Kind::Citation | Kind::Reference => {
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.value).hint_text("搜索或输入引用键"),
                    );
                    if focus {
                        field.request_focus();
                    }
                    let query = self.value.to_lowercase();
                    egui::ScrollArea::vertical()
                        .max_height(180.)
                        .show(ui, |ui| {
                            for (key, label) in self
                                .reference
                                .iter()
                                .filter(|(k, s)| {
                                    k.to_lowercase().contains(&query)
                                        || s.to_lowercase().contains(&query)
                                })
                                .take(100)
                            {
                                if ui
                                    .selectable_label(
                                        self.value == *key,
                                        format!("{key}   {label}"),
                                    )
                                    .clicked()
                                {
                                    self.value = key.clone();
                                    submit = true;
                                }
                            }
                        });
                }
                Kind::Label => {
                    ui.label("标签名");
                    let field = ui
                        .add(egui::TextEdit::singleline(&mut self.value).hint_text("sec:methods"));
                    if focus {
                        field.request_focus();
                    }
                }
                Kind::Link => {
                    ui.label("链接地址");
                    let field = ui.text_edit_singleline(&mut self.value);
                    if focus {
                        field.request_focus();
                    }
                    ui.label("显示文字");
                    ui.text_edit_singleline(&mut self.caption);
                }
            }
            if let Some(err) = &self.error {
                ui.label(err);
            }
            ui.separator();
            ui.horizontal(|ui| {
                submit |= ui.button("插入").clicked();
                close = ui.button("取消").clicked();
            });
        });
        if submit {
            self.target.valid(e)?;
            let (text, after) = self.snippet()?;
            let range = if after {
                self.target.range.end..self.target.range.end
            } else {
                self.target.range.clone()
            };
            self.target.insert_snippet(
                ctx,
                e,
                range,
                &text,
                (self.kind == Kind::Link).then_some("hyperref"),
            )?;
            return Ok((true, true));
        }
        Ok((close || modal.should_close(), false))
    }
}
fn image_file(p: &Path) -> bool {
    p.extension().is_some_and(|x| {
        ["png", "jpg", "jpeg", "pdf"]
            .iter()
            .any(|s| x.eq_ignore_ascii_case(s))
    })
}
fn valid_key(v: &str) -> bool {
    !v.is_empty()
        && v.chars()
            .all(|c| c.is_alphanumeric() || ":._-/+".contains(c))
}
fn package_position(source: &str, name: &str) -> Result<Option<usize>> {
    let mut depth = 0usize;
    let mut comment = false;
    for (at, token, _) in writing::tokens(source) {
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
                    && tex_group(args, false).is_some_and(|(env, _)| env == "document")
                {
                    return Ok(Some(at));
                }
                if let Some(args) = tail
                    .strip_prefix("usepackage")
                    .or_else(|| tail.strip_prefix("RequirePackage"))
                {
                    let args = tex_group(args, true).map_or(args, |(_, tail)| tail);
                    if tex_group(args, false)
                        .is_some_and(|(list, _)| list.split(',').any(|p| p.trim() == name))
                    {
                        return Ok(None);
                    }
                }
            }
            _ => {}
        }
    }
    anyhow::bail!("未能定位主文件导言区，请在源码中加载 {name} 宏包")
}
