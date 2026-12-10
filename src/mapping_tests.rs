use crate::{
    mapping,
    project::{self, Inputs},
    typeset::Compiler,
};
use anyhow::{Context, Result};
use std::{
    fs,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

#[test]
fn rendered_words_patch_only_their_utf8_source_in_an_included_chapter() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let main = Path::new("main.tex");
    let relative = Path::new("sections/讨论.tex");
    fs::create_dir(root.join("sections"))?;
    fs::write(
        root.join(main),
        concat!(
            "\\documentclass[fontset=fandol]{ctexart}\n",
            "\\newcommand{\\echo}{Echo}\n\\begin{document}\n\\input{sections/讨论}\n\\end{document}\n"
        ),
    )?;
    let original = "正文示例。\r\n\r\nAlpha \\emph{amber} and amber again.\r\n\r\nEcho and \\echo{} and Echo again.\r\n\r\n";
    fs::write(root.join(relative), original)?;
    let mut compiler = Compiler::new()?;
    let stop = AtomicBool::new(false);
    let compile =
        |c: &mut Compiler| c.compile(root, main, Arc::new(Inputs::read(root, main)?), &stop);
    let doc = compile(&mut compiler)?;
    let page = &doc.pages[0];
    let amber: Vec<_> = page
        .words
        .iter()
        .enumerate()
        .filter(|(_, w)| w.text == "amber")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(amber.len(), 2);
    for (i, pos) in amber
        .into_iter()
        .zip(original.match_indices("amber").map(|(p, _)| p))
    {
        let hit = doc.hit(0, i)?;
        assert_eq!(hit.file, relative);
        assert_eq!(
            hit.range,
            Some(pos..pos + 5),
            "SyncTeX line {}, page words {:?}",
            hit.line,
            page.words
        );
        let (words, bytes, offset) =
            mapping::editable_run(original, hit.line, page, i, hit.range.unwrap());
        if original[..pos].ends_with('{') {
            assert_eq!(&original[bytes], "amber");
            assert_eq!(words, i..i + 1);
        } else {
            assert_eq!(&original[bytes], "and amber again.");
            assert_eq!(offset, 4);
        }
    }
    for (i, w) in page
        .words
        .iter()
        .enumerate()
        .filter(|(_, w)| w.text == "Echo")
    {
        assert!(
            doc.hit(0, i)?.range.is_none(),
            "macro output {} was writable",
            w.text
        );
    }
    let i = page
        .words
        .iter()
        .position(|w| w.text.contains('正'))
        .context("missing Chinese glyph")?;
    let hit = doc.hit(0, i)?;
    assert_eq!(hit.file, relative);
    let range = hit.range.context("missing CJK source mapping")?;
    assert_eq!(&original[range.clone()], page.words[i].text);
    let mut next = original.to_owned();
    next.replace_range(range, "修改");
    project::save(&root.join(relative), original, &next)?;
    let changed = compile(&mut compiler)?;
    assert!(
        changed.pages[0]
            .words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<String>()
            .contains("修改")
    );
    assert!(project::save(&root.join(relative), original, "stale patch").is_err());
    assert_eq!(fs::read_to_string(root.join(relative))?, next);
    Ok(())
}

#[test]
fn ambiguous_or_cross_markup_hits_have_no_writable_range() {
    let page = mapping::Page {
        size: [100., 100.],
        words: ["same", "same", "office"]
            .map(|s| mapping::Word {
                text: s.into(),
                bounds: [0.; 4],
                block: 0,
                row: 0,
            })
            .into(),
    };
    assert!(mapping::locate("same", 1, &page, 0).is_none());
    assert!(mapping::locate(r"of\emph{fi}ce", 1, &page, 2).is_none());
    assert_eq!(mapping::locate(r"\emph{office}", 1, &page, 2), Some(6..12));
}
