//! Typst snippets share the editor's snapshot check, selection and undo handling.
//! They never touch a TeX preamble.
use super::{Editor, Kind, Target, disk_offset};
use crate::i18n::Text;
use crate::tex::Format;
use anyhow::{Result, ensure};
use eframe::egui::Context;
use std::ops::Range;

impl Target {
    fn typst_replace(
        &self,
        ctx: &Context,
        e: &mut Editor,
        range: Range<usize>,
        before: &str,
        selection: &str,
        after: &str,
    ) -> Result<()> {
        self.valid(e)?;
        let text = format!("{before}{selection}{after}").replace("\r\n", "\n");
        let inserted = self.insert_snippet(ctx, e, range, &text, None)?;
        let start = before.replace("\r\n", "\n").len();
        let end = text.len() - after.replace("\r\n", "\n").len();
        let offset = |p| inserted.start + disk_offset(&e.draft[inserted.clone()], p);
        self.source_selection(ctx, e, offset(start)..offset(end));
        Ok(())
    }

    pub fn typst_format(&self, ctx: &Context, e: &mut Editor, format: Format) -> Result<()> {
        use Format::*;
        let selected = self.selected();
        let (before, after) = match format {
            Bold => ("*", "*"),
            Italic => ("_", "_"),
            Underline => ("#underline[", "]"),
            Monospace => ("`", "`"),
            Center => ("#align(center)[", "]"),
            Quote => ("#quote[", "]"),
            Section | Subsection | Subsubsection | ParaTitle | SubparaTitle | Body | List
            | Numbered => {
                let marker = match format {
                    Section => "= ",
                    Subsection => "== ",
                    Subsubsection => "=== ",
                    ParaTitle => "==== ",
                    SubparaTitle => "===== ",
                    List => "- ",
                    Numbered => "+ ",
                    _ => "",
                };
                let start = self.source[..self.range.start]
                    .rfind('\n')
                    .map_or(0, |n| n + 1);
                let end = self.source[self.range.end..]
                    .find(['\n', '\r'])
                    .map_or(self.source.len(), |n| self.range.end + n);
                let line = &self.source[start..end];
                ensure!(!line.contains('\n'), Text::SelectLine.get());
                let title = line
                    .trim_start_matches('=')
                    .strip_prefix(' ')
                    .filter(|_| line.starts_with('='))
                    .unwrap_or(line);
                return self.typst_replace(ctx, e, start..end, marker, title, "");
            }
            Paragraph | LineBreak | Space => {
                let text = match format {
                    Paragraph => "\n\n",
                    LineBreak => "\\\n",
                    _ => "\n#v(1em)\n",
                };
                return self.typst_replace(ctx, e, self.range.end..self.range.end, text, "", "");
            }
            Nest | Unnest | Indent | Outdent => anyhow::bail!(Text::NotForTypst.get()),
        };
        self.typst_replace(ctx, e, self.range.clone(), before, selected, after)
    }

    pub(super) fn typst_insert(&self, ctx: &Context, e: &mut Editor, kind: Kind) -> Result<()> {
        let selected = self.selected();
        let (before, content, after) = match kind {
            Kind::Math => ("$", selected, "$"),
            Kind::Display => ("\n$ ", selected, " $\n"),
            Kind::Citation | Kind::Reference => {
                ("@", if selected.is_empty() { "key" } else { selected }, "")
            }
            Kind::Label => (
                "<",
                if selected.is_empty() {
                    "label"
                } else {
                    selected
                },
                ">",
            ),
            Kind::Link => ("#link(\"https://example.org\")[", selected, "]"),
            Kind::FigurePath => return self.typst_image(ctx, e, "figure.svg"),
        };
        self.typst_replace(ctx, e, self.range.clone(), before, content, after)
    }
    pub(super) fn typst_image(&self, ctx: &Context, e: &mut Editor, path: &str) -> Result<()> {
        self.typst_replace(
            ctx,
            e,
            self.range.end..self.range.end,
            "\n#figure(image(\"/",
            path,
            "\", width: 75%))\n",
        )
    }
    pub(super) fn typst_table(
        &self,
        ctx: &Context,
        e: &mut Editor,
        rows: usize,
        cols: usize,
    ) -> Result<()> {
        let before = format!("\n#table(\n  columns: {cols},\n  [");
        let mut after = String::from("],");
        for i in 1..rows * cols {
            after.push_str(if i % cols == 0 { "\n  []," } else { " []," });
        }
        after.push_str("\n)\n");
        self.typst_replace(ctx, e, self.range.end..self.range.end, &before, "", &after)
    }
}

#[cfg(test)]
#[test]
fn typst_commands_keep_utf8_selections_and_crlf() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let main = dir.path().join("article.typ");
    std::fs::write(&main, "标题\r\nText x")?;
    let ctx = Context::default();
    let mut e = Editor::open(&main, &ctx)?;
    let target = |e: &Editor, range| Target {
        file: e.file.clone(),
        root: e.root.clone(),
        source: e.draft.clone(),
        range,
        paper: false,
    };
    target(&e, 0..0).typst_format(&ctx, &mut e, Format::Section)?;
    assert_eq!(&e.draft[e.jump.clone().unwrap()], "标题");
    let start = e.draft.find("Text").unwrap();
    target(&e, start..start + 4).typst_format(&ctx, &mut e, Format::Bold)?;
    let end = e.draft.len();
    target(&e, end - 1..end).insert_source(&ctx, &mut e, Kind::Math)?;
    assert_eq!(e.draft, "= 标题\r\n*Text* $x$");
    let end = e.draft.len();
    target(&e, end..end).insert_table(&ctx, &mut e, 2, 2)?;
    assert!(
        e.draft
            .ends_with("\r\n#table(\r\n  columns: 2,\r\n  [], [],\r\n  [], [],\r\n)\r\n")
    );
    let end = e.draft.len();
    target(&e, end..end).typst_image(&ctx, &mut e, "图表/figure.svg")?;
    assert!(
        e.draft
            .contains("#figure(image(\"/图表/figure.svg\", width: 75%))")
    );
    assert!(
        typst_syntax::parse(&e.draft)
            .errors_and_warnings()
            .0
            .is_empty()
    );
    Ok(())
}
