use crate::{
    project::{self, Inputs},
    typeset::Compiler,
    typeset::mapping,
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
        let (words, bytes, offset) = mapping::editable_run(
            original,
            |j| doc.locate_word(relative, hit.line, 0, j),
            page,
            i,
            hit.range.unwrap(),
        );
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
    let (sheet, [left, top, right, bottom]) = doc.forward(relative, hit.line)?;
    let bounds = page.words[i].bounds;
    assert_eq!(sheet, 0);
    let x = (bounds[0] + bounds[2]) * 0.5;
    let y = (bounds[1] + bounds[3]) * 0.5;
    assert!((left - 1.0..=right + 1.0).contains(&x) && (top - 1.0..=bottom + 1.0).contains(&y));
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
        paint: Default::default(),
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

#[test]
fn outline_labels_round_trip_through_tex_and_only_the_title_is_writable() -> Result<()> {
    use crate::{
        project::draft::Template,
        tex,
        tex::blocks::{Action, Blocks, Context as Outline},
    };
    let initial = Template::Blank.source();
    let body = tex::body(&initial, false).unwrap();
    let context = Outline::at(&initial, body.start, body.clone(), false);
    let blank = Blocks::new("", context);
    let mut shown = "1.1 ".to_owned();
    let (r, marker, _) = blank.recognize(&shown, shown.len()).unwrap();
    shown.replace_range(r, &marker);
    shown.push_str("Calibrate");
    let first = blank.restore(&shown, "\n", true);
    let next = Blocks::new(&first, context);
    let (r, insert, _) = next
        .action(&shown, shown.len()..shown.len(), Action::Enter)
        .unwrap();
    shown.replace_range(r, &insert);
    shown.push_str("Measure");
    let tex = next.restore(&shown, "\n", true);
    assert!(tex.ends_with(r"\subsection{Measure}"));
    assert_eq!(Blocks::new(&tex, context).text, shown);
    let tmp = tempfile::tempdir()?;
    let main = Path::new("main.tex");
    let mut source = initial.into_owned();
    source.replace_range(body, &tex);
    fs::write(tmp.path().join(main), &source)?;
    let doc = Compiler::new()?.compile(
        tmp.path(),
        main,
        Arc::new(Inputs::read(tmp.path(), main)?),
        &AtomicBool::new(false),
    )?;
    for (label, title) in [("1.1", "Calibrate"), ("1.2", "Measure")] {
        let words = &doc.pages[0].words;
        let number = words
            .iter()
            .position(|w| w.text == label)
            .context("missing typeset counter")?;
        assert!(doc.hit(0, number).ok().and_then(|h| h.range).is_none());
        let word = words
            .iter()
            .position(|w| w.text == title)
            .context("missing heading")?;
        let hit = doc.hit(0, word)?;
        assert_eq!(hit.file, main);
        assert_eq!(&source[hit.range.context("missing title mapping")?], title);
    }
    Ok(())
}

#[test]
fn paper_insert_selection_maps_to_original_bytes() {
    use crate::app::insert::block_range;
    let src = "\\documentclass{article}\r\n\\begin{document}\r\n\\section{实验\\&结果}\r\n正文 50\\% complete.\r\n\\end{document}\r\n";
    let body = crate::tex::body(src, false).unwrap();
    let first = mapping::line_range(src, 3).unwrap();
    let raw = block_range(src, false, first.clone(), 2..5).unwrap();
    assert_eq!(&src[raw], "实验\\&");
    assert!(block_range(src, false, first, 0..1).is_none());
    let range = block_range(src, false, body, 10..10).unwrap();
    assert_eq!(&src[range.end..], " 50\\% complete.\r\n\\end{document}\r\n");
    let child = "章节\r\nrate 50\\% fine";
    let punctuation = block_range(child, true, 0..child.len(), 10..11).unwrap();
    assert_eq!(&child[punctuation], r"\%");
}

#[test]
fn byte_diffs_never_split_a_unicode_scalar_or_overlap_repeated_ends() {
    let repeated = "a甲à乙🙂子\r\n".repeat(475);
    let positions = repeated
        .char_indices()
        .map(|(i, _)| i)
        .chain([repeated.len()])
        .collect::<Vec<_>>();
    for i in (0..positions.len()).step_by(11) {
        for insert in [
            "",
            "甲安",
            "àá",
            "🙃",
            &repeated[..repeated.floor_char_boundary(1029)],
        ] {
            let mut new = repeated.clone();
            let end = (i + i % 39).min(positions.len() - 1);
            new.replace_range(positions[i]..positions[end], insert);
            let (a, b) = mapping::changed_bytes(&repeated, &new);
            assert_eq!(a.start, b.start);
            assert_eq!(&repeated[..a.start], &new[..b.start]);
            assert_eq!(&repeated[a.end..], &new[b.end..]);
            assert_eq!(
                repeated[..a.start].chars().count(),
                repeated
                    .chars()
                    .zip(new.chars())
                    .take_while(|(x, y)| x == y)
                    .count()
            );
            assert_eq!(
                repeated[a.end..].chars().count(),
                repeated[a.start..]
                    .chars()
                    .rev()
                    .zip(new[b.start..].chars().rev())
                    .take_while(|(x, y)| x == y)
                    .count()
            );
        }
    }
}

#[test]
fn streaming_boxes_preserve_empty_pages_unicode_and_local_row_numbers() -> Result<()> {
    let cell = |s| format!(r#"<line><word xMin="1" yMin="2" xMax="3" yMax="4">{s}</word></line>"#);
    let xml = format!(
        "<html>\n<doc>\n<page width=\"5\" height=\"7\">\n</page>\n<page width=\"7\" height=\"5\">\n<block>{}{}</block><block>{}</block>\n</page>\n</doc>\n</html>\n",
        cell("A&amp;B"),
        cell("汉字"),
        cell("\x01")
    );
    for input in [
        xml.clone(),
        xml.replace('\n', ""),
        xml.replace('\n', "\r\n"),
    ] {
        let pages = mapping::pages(input.as_bytes())?;
        assert_eq!(pages.len(), 2);
        assert!(pages[0].words.is_empty());
        let got = pages[1]
            .words
            .iter()
            .map(|w| (w.text.as_str(), w.block, w.row))
            .collect::<Vec<_>>();
        assert_eq!(got, [("A&B", 0, 0), ("汉字", 0, 1), ("�", 1, 0)]);
    }
    assert!(mapping::pages(xml.trim_end_matches("</html>\n").as_bytes()).is_err());
    Ok(())
}

#[test]
fn split_paragraph_keeps_each_repeated_word_on_its_own_page() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let file = Path::new("main.tex");
    let text = format!(
        "\\documentclass{{article}}\n\\setlength{{\\textheight}}{{95pt}}\n\\begin{{document}}\n{}End.\n\\end{{document}}\n",
        "A plain line of text and more words. ".repeat(45)
    );
    fs::write(tmp.path().join(file), &text)?;
    let inputs = Arc::new(Inputs::read(tmp.path(), file)?);
    let doc = Compiler::new()?.compile(tmp.path(), file, inputs, &AtomicBool::new(false))?;
    assert!(doc.pages.len() >= 3);
    let mut expected = text.match_indices("plain");
    for (page, data) in doc.pages.iter().enumerate() {
        for (i, w) in data
            .words
            .iter()
            .enumerate()
            .filter(|(_, w)| w.text == "plain")
        {
            let (start, _) = expected.next().unwrap();
            assert_eq!(
                doc.locate_word(file, 4, page, i),
                Some(start..start + w.text.len()),
                "page {page}"
            );
        }
        let i = data.words.iter().rposition(|w| w.text == "plain").unwrap();
        let hit = doc.hit(page, i)?;
        assert_eq!(hit.range, doc.locate_word(file, 4, page, i));
    }
    assert!(expected.next().is_none());
    Ok(())
}

#[test]
fn inline_dimensions_cannot_be_overwritten_from_the_proof() {
    let page = mapping::Page {
        paint: Default::default(),
        size: [100., 100.],
        words: ["width", "20", "×", "30", "pixels"]
            .map(|s| mapping::Word {
                text: s.into(),
                bounds: [0.; 4],
                block: 0,
                row: 0,
            })
            .into(),
    };
    let text = r"width $20 \times 30$ pixels";
    assert_eq!(mapping::locate(text, 1, &page, 0), Some(0..5));
    assert_eq!(
        mapping::locate(text, 1, &page, 4),
        Some(text.len() - 6..text.len())
    );
    for i in 1..4 {
        assert_eq!(mapping::locate(text, 1, &page, i), None);
    }
}

#[test]
fn proof_prose_never_edits_formula_reference_or_generated_label() {
    let page = mapping::Page {
        size: [200., 200.],
        paint: Default::default(),
        words: [
            "Figure", "1:", "Measured", "response", "x", "depends", "on", "Figure", "2", "alone.",
        ]
        .map(|w| mapping::Word {
            text: w.into(),
            bounds: [0.; 4],
            block: 0,
            row: 0,
        })
        .into(),
    };
    let source = r" \caption{Measured response $x$ depends on Figure~\ref{result} alone.}";
    for i in [0, 1, 4, 8] {
        assert_eq!(mapping::locate(source, 1, &page, i), None);
    }
    for i in [2, 3, 5, 6, 7, 9] {
        let range = mapping::locate(source, 1, &page, i).unwrap();
        assert_eq!(source[range], page.words[i].text);
    }
    for text in [
        r"Measured response $x",
        r"Measured response $x$ \unknown{}",
        r"Measured response $x$ Measured response",
    ] {
        assert_eq!(mapping::locate(text, 1, &page, 2), None);
    }
}

#[test]
fn discretionary_hyphen_has_no_source_byte() {
    let page = mapping::Page {
        size: [100., 100.],
        paint: Default::default(),
        words: ["inter-", "action"]
            .into_iter()
            .enumerate()
            .map(|(row, word)| mapping::Word {
                text: word.into(),
                bounds: [0.; 4],
                block: 0,
                row,
            })
            .collect(),
    };
    for (text, split) in [("interaction", 5), ("inter-action", 6)] {
        assert_eq!(mapping::locate(text, 1, &page, 0), Some(0..split));
        assert_eq!(mapping::locate(text, 1, &page, 1), Some(split..text.len()));
    }
}
