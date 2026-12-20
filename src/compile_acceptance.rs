//! End-to-end acceptance. Run the ignored release tests serially with the packaged engines.
use crate::{editor::Editor, platform::command};
use anyhow::{Context, Result, ensure};
use eframe::egui::Context as Gui;
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

fn until(editor: &mut Editor, ctx: &Gui, mut done: impl FnMut(&Editor) -> bool) -> Result<()> {
    let start = Instant::now();
    let previous_error = editor.error.clone();
    loop {
        editor.tick(ctx);
        editor.present_preview(ctx);
        if done(editor) {
            return Ok(());
        }
        ensure!(
            editor.error.is_none() || editor.error == previous_error,
            "{:?}",
            editor.error
        );
        ensure!(
            start.elapsed().as_secs() < 180,
            "timeout: {}",
            editor.status
        );
        thread::sleep(Duration::from_millis(4));
    }
}
fn ready(e: &Editor) -> bool {
    !e.pending && e.raster_ready && e.error.is_none() && e.edition.is_some()
}

#[test]
fn review_source_and_proof_share_one_reopenable_paragraph() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let main = root.join("main.tex");
    let file = Path::new("讨论.tex");
    fs::write(
        &main,
        "\\documentclass[fontset=fandol]{ctexart}\n\\begin{document}\n\\input{讨论}\n\\end{document}\n",
    )?;
    let original =
        "混合正文。\r\nThe amber sample was stable.\r\n\r\nControl readings matched.\r\n\r\n";
    fs::write(root.join(file), original)?;
    let outputs = tempfile::tempdir()?;
    let student = outputs.path().join("student");
    crate::project::draft::export_project(&root, Path::new("main.tex"), &student, false)?;
    let ctx = Gui::default();
    let mut e = Editor::open(&main, &ctx)?;
    e.set_review(true)?;
    e.switch(file)?;
    e.draft = original
        .replace("amber", "violet")
        .replace("matched", "differed");
    e.edited(true);
    until(&mut e, &ctx, ready)?;
    assert_eq!(e.revisions.pending.len(), 2);
    let first = e
        .revisions
        .pending
        .iter()
        .find(|c| c.new.contains("violet"))
        .unwrap()
        .id
        .clone();
    let doc = e.edition.clone().unwrap();
    let word = doc.pages[0]
        .words
        .iter()
        .position(|w| w.text == "violet")
        .context("missing proposed word")?;
    assert!(e.select(word, 0.4)?);
    let edit = e.inline.as_mut().unwrap();
    edit.text = edit.text.replace("violet", "indigo");
    e.inline_changed();
    e.apply()?;
    assert_eq!(
        e.revisions
            .pending
            .iter()
            .find(|c| c.new.contains("indigo"))
            .unwrap()
            .id,
        first
    );
    assert_eq!(fs::read_to_string(root.join(file))?, original);
    drop(e);
    let zip = outputs.path().join("returned.zip");
    crate::project::draft::export_project(&root, Path::new("main.tex"), &zip, true)?;
    let returned = crate::project::draft::Draft::from_archive(&zip)?;
    assert_eq!(
        crate::project::revisions::Revisions::load(&returned.root)?
            .pending
            .len(),
        2
    );
    let later = format!("% 学生后来补写\r\n{original}");
    fs::write(student.join(file), &later)?;
    let mut app = crate::app::App::start(&ctx, Some(student.join("main.tex")));
    app.import_review(&zip)?;
    app.import_review(&zip)?;
    let student_editor = app.editor.as_mut().unwrap();
    assert!(student_editor.reviewing);
    assert_eq!(student_editor.revisions.pending.len(), 2);
    assert_eq!(fs::read_to_string(student.join(file))?, later);
    let keep = student_editor
        .revisions
        .pending
        .iter()
        .find(|c| c.id == first)
        .unwrap()
        .clone();
    student_editor.decide(&keep, true)?;
    assert_eq!(
        fs::read_to_string(student.join(file))?,
        later.replace("amber", "indigo")
    );
    drop(app);
    let mut e = Editor::open(&main, &ctx)?;
    e.set_review(true)?;
    e.switch(file)?;
    until(&mut e, &ctx, ready)?;
    assert_eq!(e.edition.as_ref().unwrap().review_marks.len(), 2);
    let clean = outputs.path().join("accepted.pdf");
    Editor::export_accepted(&root, Path::new("main.tex"), &clean)?;
    let words = |p: &Path| -> Result<String> {
        Ok(String::from_utf8(
            command("pdftotext").arg(p).arg("-").output()?.stdout,
        )?)
    };
    assert!(words(&clean)?.contains("amber"));
    let reject = e
        .revisions
        .pending
        .iter()
        .find(|c| c.id != first)
        .unwrap()
        .clone();
    e.decide(&reject, false)?;
    let accept = e.revisions.pending[0].clone();
    e.decide(&accept, true)?;
    e.set_review(false)?;
    until(&mut e, &ctx, ready)?;
    assert_eq!(
        fs::read_to_string(root.join(file))?,
        original.replace("amber", "indigo")
    );
    e.export(&clean)?;
    let text = words(&clean)?;
    assert!(text.contains("indigo") && text.contains("matched"));
    Ok(())
}
fn native(root: &Path) -> Result<f64> {
    let start = Instant::now();
    // Independent TeX Live reference. Only the mixed fixture needs a
    // bibliography and the two subsequent passes for its references.
    let run = |program: &str, args: &[&str]| -> Result<()> {
        let out = command(program).current_dir(root).args(args).output()?;
        ensure!(
            out.status.success(),
            "{program}\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(())
    };
    let latex = || {
        run(
            "lualatex",
            &[
                "-synctex=1",
                "-halt-on-error",
                "-interaction=nonstopmode",
                "-no-shell-escape",
                "main.tex",
            ],
        )
    };
    latex()?;
    if root.join("refs.bib").is_file() {
        run("bibtex", &["main"])?;
        latex()?;
        latex()?;
    }
    Ok(start.elapsed().as_secs_f64())
}
fn compare(pdf: &Path, reference: &Path, pages: &[usize]) -> Result<()> {
    let bbox = |p: &Path| -> Result<String> {
        let out = command("pdftotext")
            .args(["-bbox-layout", "-enc", "UTF-8"])
            .arg(p)
            .arg("-")
            .output()?;
        ensure!(out.status.success(), "pdftotext failed");
        let xml = String::from_utf8(out.stdout)?;
        Ok(xml
            .split_once("<doc>")
            .context("no document layout")?
            .1
            .to_owned())
    };
    ensure!(
        bbox(pdf)? == bbox(reference)?,
        "page text or word coordinates differ"
    );
    for page in pages {
        let render = |p: &Path| -> Result<Vec<u8>> {
            let n = page.to_string();
            let out = command("pdftoppm")
                .args(["-f", &n, "-l", &n, "-r", "96", "-singlefile"])
                .arg(p)
                .output()?;
            ensure!(
                out.status.success() && out.stdout.starts_with(b"P6"),
                "missing raster"
            );
            Ok(out.stdout)
        };
        ensure!(
            render(pdf)? == render(reference)?,
            "pixels differ on page {page}"
        );
    }
    Ok(())
}

fn book(pages: usize) -> String {
    use std::fmt::Write;
    let mut s =
        String::from("\\documentclass{article}\n\\usepackage{microtype}\n\\begin{document}\n");
    for page in 0..pages {
        if page > 0 {
            s.push_str("\\newpage\n");
        }
        if page == pages / 2 {
            s.push_str("Amber observations remain stable here.\n\n");
        }
        for para in 0..6 {
            writeln!(s, "Observation {} records a repeated measurement of the sample. Each reading is recorded with the initial conditions so that the differences between successive observations can be compared on the same scale.\n", page*6 + para).unwrap();
        }
    }
    s.push_str("\\end{document}\n");
    s
}

#[test]
#[ignore = "wall-clock comparison with native TeX and Poppler"]
fn long_document_convergence() -> Result<()> {
    for pages in [10, 100, 300, 500] {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("project");
        let oracle = dir.path().join("native");
        fs::create_dir(&root)?;
        fs::create_dir(&oracle)?;
        let original = book(pages);
        let mut final_text = original.clone();
        let at = original.find("Amber").unwrap() + 3;
        for c in "abcdefghijkl".chars().rev() {
            final_text.insert(at, c);
        }
        let src = root.join("main.tex");
        fs::write(&src, &original)?;
        fs::write(oracle.join("main.tex"), &original)?;
        let native_cold = native(&oracle)?;
        fs::write(oracle.join("main.tex"), &final_text)?;
        let native_edit = native(&oracle)?;

        let ctx = Gui::default();
        let start = Instant::now();
        let mut ed = Editor::open(&src, &ctx)?;
        until(&mut ed, &ctx, ready)?;
        let cold = start.elapsed().as_secs_f64();
        ensure!(
            ed.edition.as_ref().unwrap().pages.len() == pages,
            "unexpected pagination"
        );
        ed.page = pages / 2;
        ed.load_page();
        until(&mut ed, &ctx, ready)?;
        let mut times = Vec::new();
        let mut echoes = 0;
        let mut overlay = None;
        let mut final_edit = Instant::now();
        for (i, c) in "abcdefghijkl".chars().rev().enumerate() {
            final_edit = Instant::now();
            ed.draft.insert(at, c);
            ed.edited(true);
            times.push(final_edit.elapsed().as_secs_f64() * 1000.);
            echoes += usize::from(ed.echo.is_some());
            // One intermediate on-disk revision while the burst is still in progress.
            if i == 3 {
                ed.save()?;
            }
            ed.tick(&ctx);
            thread::sleep(Duration::from_millis(35));
        }
        until(&mut ed, &ctx, |ed| {
            if ed.live_image.is_some() && overlay.is_none() {
                overlay = Some(final_edit.elapsed().as_secs_f64() * 1000.);
            }
            ready(ed)
                && ed
                    .edition
                    .as_ref()
                    .is_some_and(|d| d.inputs.texts[Path::new("main.tex")] == final_text)
        })?;
        let final_s = final_edit.elapsed().as_secs_f64();
        ensure!(echoes == 12, "missing word echo at {pages} pages");
        let export = dir.path().join("export.pdf");
        ed.export(&export)?;
        drop(ed);
        compare(
            &export,
            &oracle.join("main.pdf"),
            &[1, pages / 2 + 1, pages],
        )?;
        times.sort_by(f64::total_cmp);
        println!(
            "BENCH pages={pages} bytes={} native_cold_s={native_cold:.3} native_edit_s={native_edit:.3} editor_cold_s={cold:.3} edit_p50_ms={:.3} edit_max_ms={:.3} echoes={echoes}/12 final_overlay_ms={overlay:?} final_s={final_s:.3}",
            original.len(),
            (times[5] + times[6]) / 2.,
            times[11]
        );
    }
    Ok(())
}

#[test]
#[ignore = "multi-pass external-edit acceptance"]
fn mixed_project_convergence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("project");
    let oracle = dir.path().join("native");
    fs::create_dir(&root)?;
    fs::create_dir(&oracle)?;
    let main = r"\documentclass[fontset=fandol]{ctexart}
\usepackage{amsmath}
\begin{document}
\tableofcontents
\input{讨论}
\newpage
见第~\ref{sec:exp}~节。See \cite{book}.
\bibliographystyle{plain}
\bibliography{refs}
\end{document}";
    let part = r"\section{实验}\label{sec:exp}
混合文字 Alpha。\footnote{This note affects page layout.}
\begin{equation} E = mc^2 \end{equation}
\begin{table}[ht]\centering\begin{tabular}{cc} A & B \\ 1 & 2 \end{tabular}\caption{结果}\end{table}
";
    let bib = "@book{book,author={Jane Doe},title={Amber Methods},publisher={Press},year={2022}}";
    let src = root.join("讨论.tex");
    fs::write(root.join("main.tex"), main)?;
    fs::write(&src, part)?;
    fs::write(root.join("refs.bib"), bib)?;
    let ctx = Gui::default();
    let mut ed = Editor::open(&root.join("main.tex"), &ctx)?;
    until(&mut ed, &ctx, ready)?;
    let old_pdf = ed.edition.as_ref().unwrap().pdf.clone();
    // A failed revision must leave the last readable edition intact.
    fs::write(&src, format!("{part}\\UndefinedControl"))?;
    until(&mut ed, &ctx, |e| e.external_pending())?;
    ed.load_external()?;
    until(&mut ed, &ctx, |e| e.error.is_some())?;
    ed.page = 1;
    ed.load_page();
    until(&mut ed, &ctx, |e| e.raster_ready && e.texture.is_some())?;
    ensure!(
        ed.error.is_some()
            && ed.edition.as_ref().unwrap().pdf == old_pdf
            && ed.export(&dir.path().join("broken.pdf")).is_err(),
        "failed build replaced the proof"
    );
    let intermediate = part.replace("Alpha", "Intermediate");
    fs::write(&src, &intermediate)?;
    until(&mut ed, &ctx, |e| e.external_pending())?;
    ed.load_external()?;
    until(&mut ed, &ctx, |e| {
        e.inputs
            .as_ref()
            .is_some_and(|s| s.texts[Path::new("讨论.tex")] == intermediate)
    })?;
    let final_part = part.replace("Alpha", "最终 Final");
    let final_bib = bib.replace("Amber", "Cobalt");
    fs::write(&src, &final_part)?;
    fs::write(root.join("refs.bib"), &final_bib)?;
    until(&mut ed, &ctx, |e| e.external_pending())?;
    ed.load_external()?;
    let mark = Instant::now();
    loop {
        ed.tick(&ctx);
        if ready(&ed) {
            ensure!(
                ed.edition.as_ref().unwrap().inputs.texts[Path::new("讨论.tex")] != intermediate,
                "obsolete intermediate PDF published"
            );
        }
        if ready(&ed)
            && ed.edition.as_ref().is_some_and(|d| {
                d.inputs.texts[Path::new("讨论.tex")] == final_part
                    && d.inputs.texts[Path::new("refs.bib")] == final_bib
            })
        {
            break;
        }
        ensure!(
            mark.elapsed().as_secs() < 100,
            "failed to recover: {:?}",
            ed.error
        );
        thread::sleep(Duration::from_millis(15));
    }
    let pdf = dir.path().join("export.pdf");
    ed.export(&pdf)?;
    let pages = ed.edition.as_ref().unwrap().pages.len();
    drop(ed);
    fs::write(oracle.join("main.tex"), main)?;
    fs::write(oracle.join("讨论.tex"), final_part)?;
    fs::write(oracle.join("refs.bib"), final_bib)?;
    native(&oracle)?;
    compare(
        &pdf,
        &oracle.join("main.pdf"),
        &(1..=pages).collect::<Vec<_>>(),
    )?;
    println!("MIXED pages={pages} layout, references, raster and recovery passed");
    Ok(())
}

#[test]
#[ignore = "requires TeX Live and the packaged preview engines"]
fn resident_preview_then_export() -> Result<()> {
    // Fractional page origins and multiple font sizes exercise device-grid placement.
    for (pages, pt, margin) in [
        (300, 10, "0"),
        (1, 10, "0.16"),
        (1, 11, "0.34"),
        (1, 12, "0.63"),
    ] {
        resident_case(pages, pt, margin)?;
    }
    Ok(())
}

fn resident_case(pages: usize, pt: usize, margin: &str) -> Result<()> {
    let root = tempfile::tempdir()?;
    let main = book(pages)
        .replace(
            r"\documentclass{article}",
            &format!(r"\documentclass[{pt}pt]{{article}}"),
        )
        .replace(
            r"\begin{document}",
            &format!("\\addtolength{{\\topmargin}}{{{margin}bp}}\n\\begin{{document}}"),
        )
        .replace(
            "Amber observations remain stable here.",
            "\n\\input{intro}\n",
        );
    let original = "A short paragraph.\n\n";
    fs::write(root.path().join("main.tex"), &main)?;
    fs::write(root.path().join("intro.tex"), original)?;
    let ctx = Gui::default();
    let mut editor = Editor::open(&root.path().join("intro.tex"), &ctx)?;
    until(&mut editor, &ctx, ready)?;
    editor.page = pages / 2;
    editor.load_page();
    until(&mut editor, &ctx, ready)?;
    let initial = editor.edition.clone().unwrap();
    let warm_s = warm_resident(&mut editor, &ctx)?;
    let mut timings = Vec::new();
    let mut prev_width = 0.;
    let edits = if pages > 1 { 16 } else { 1 };
    for n in 1..=edits {
        let start = Instant::now();
        // Supersede a long word immediately; a late response must not paint it.
        editor.draft = format!("A short paragraph {}.\n\n", "w".repeat(32));
        editor.edited(true);
        let word = if edits > 1 {
            "m".repeat(n)
        } else {
            String::from("with glyph depth")
        };
        editor.draft = format!("A short paragraph {word}.\n\n");
        editor.edited(true);
        until(&mut editor, &ctx, |e| e.live_image.is_some())?;
        let new = editor.live_image.as_ref().unwrap().1;
        let width = new[2] - new[0];
        ensure!(width > prev_width, "out-of-order or repeated preview");
        prev_width = width;
        timings.push(start.elapsed().as_secs_f64() * 1000.);
    }
    let (old, bounds, ink) = texture_pixels(&editor, &ctx)?;
    until(&mut editor, &ctx, ready)?;
    let oracle = tempfile::tempdir()?;
    fs::write(oracle.path().join("main.tex"), &main)?;
    fs::write(oracle.path().join("intro.tex"), &editor.draft)?;
    let export = oracle.path().join("export.pdf");
    editor.export(&export)?;
    native(oracle.path())?;
    let page = pages / 2 + 1;
    compare(&export, &oracle.path().join("main.pdf"), &[page])?;
    let iou = preview_agreement(
        &initial.pdf,
        &oracle.path().join("main.pdf"),
        (page, initial.pages[page - 1].size),
        old,
        bounds,
        &ink,
        None,
    )?;
    println!("RESIDENT_MASK pages={pages} pt={pt} margin_bp={margin} proof-grid iou={iou:.3}");
    ensure!(iou >= 0.85, "preview ink has drifted from the native page");
    if pt == 12 {
        let following_y = |e: &Editor| -> Result<f32> {
            e.edition.as_ref().unwrap().pages[0]
                .words
                .iter()
                .find(|w| w.text == "Observation")
                .map(|w| w.bounds[1])
                .context("missing following paragraph")
        };
        let y = following_y(&editor)?;
        let short = editor.draft.clone();
        let long = format!(
            "A short paragraph {}.\n\n",
            "with a measured result ".repeat(12)
        );
        // Both reflow and undo must match their own independent full page.
        let stop = std::sync::atomic::AtomicBool::new(false);
        for (text, grows) in [(long, true), (short, false)] {
            fs::write(oracle.path().join("intro.tex"), &text)?;
            native(oracle.path())?;
            let reference = native_page(&oracle.path().join("main.pdf"), 1)?;
            let mut shown = editor.edition.as_ref().unwrap().raster(0, &stop)?;
            let _ = ctx.tex_manager().write().take_delta();
            editor.draft = text;
            editor.edited(true);
            let mut writes = 0;
            let mut wrong = false;
            until(&mut editor, &ctx, |e| {
                if let Some((_, _, patch)) = &e.live_image {
                    writes += apply_uploads(&ctx, patch.id(), &mut shown);
                    wrong |= writes == 0 || shown != reference;
                }
                ready(e)
            })?;
            println!("REFLOW grows={grows} page_updates={writes} mismatch={wrong}");
            ensure!(!wrong, "partial page shown across a line-count change");
            let next_y = following_y(&editor)?;
            ensure!(
                if grows { next_y > y + 10. } else { next_y == y },
                "expected paragraph reflow"
            );
        }
        editor.export(&export)?;
        compare(&export, &oracle.path().join("main.pdf"), &[page])?;
    }
    if edits > 1 {
        timings.sort_by(f64::total_cmp);
        println!(
            "RESIDENT pages=300 warmup_s={warm_s:.3} n=16 frame_ready_p50_ms={:.3} max_ms={:.3}",
            (timings[7] + timings[8]) / 2.,
            timings[15]
        );
    }
    Ok(())
}

fn native_pixels(pdf: &Path, page: usize) -> Result<image::RgbImage> {
    let n = page.to_string();
    let out = command("pdftoppm")
        .args([
            "-singlefile",
            "-png",
            "-f",
            &n,
            "-l",
            &n,
            "-scale-to",
            "1700",
        ])
        .arg(pdf)
        .output()?;
    ensure!(out.status.success(), "failed to rasterize comparison page");
    Ok(image::load_from_memory(&out.stdout)?.to_rgb8())
}

fn native_page(pdf: &Path, page: usize) -> Result<eframe::egui::ColorImage> {
    let rgb = native_pixels(pdf, page)?;
    Ok(eframe::egui::ColorImage::from_rgb(
        [rgb.width() as usize, rgb.height() as usize],
        rgb.as_raw(),
    ))
}

// Replay the actual opaque page uploads, including restores in the same frame.
// A verified native page can contain coloured ink and a moved paragraph.
fn apply_uploads(
    ctx: &Gui,
    id: eframe::egui::TextureId,
    page: &mut eframe::egui::ColorImage,
) -> usize {
    let mut writes = 0;
    for (target, update) in ctx.tex_manager().write().take_delta().set {
        if target != id {
            continue;
        }
        let eframe::egui::ImageData::Color(img) = update.image;
        let [x, y] = update.pos.unwrap_or([0, 0]);
        assert!(x + img.width() <= page.width() && y + img.height() <= page.height());
        for (i, row) in img.pixels.chunks_exact(img.width()).enumerate() {
            let at = (y + i) * page.width() + x;
            page.pixels[at..at + row.len()].copy_from_slice(row);
        }
        writes += 1;
    }
    writes
}

#[test]
#[ignore = "compares unsaved paragraphs around a display with a separate native run"]
fn separated_edits_in_one_column() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let entry = dir.path().join("main.tex");
    let initial = "\\documentclass{article}\n\\begin{document}\nEarlier findings.\n\n\
        The introduction ends here.\n\n\\newpage\nFirst observation.\n\n\
        \\[x_1 + x_2 = x_3\\]\n\nLast observation.\n\nMore text follows.\n\n\\end{document}\n";
    fs::write(&entry, initial)?;
    let ctx = Gui::default();
    let mut ed = Editor::open(&entry, &ctx)?;
    until(&mut ed, &ctx, ready)?;
    let doc = ed.edition.clone().unwrap();
    ed.page = 1;
    ed.load_page();
    until(&mut ed, &ctx, |e| {
        ready(e) && doc.pages[1].paint.get().is_some()
    })?;
    let original = doc.raster(1, &std::sync::atomic::AtomicBool::new(false))?;
    let mut shown = original.clone();
    let id = ed.page_texture(1).context("no second page")?;
    let _ = ctx.tex_manager().write().take_delta();
    let earlier = initial.replace("Earlier", "Additional");
    let added = "A second measurement changed the conclusion. ".repeat(5);
    let bottom = earlier.replace("Last observation.", &added);
    let both = bottom.replace("\\[", &format!("{added}\n\n\\["));
    for text in [&bottom, &both] {
        ed.draft.clone_from(text);
        ed.edited(true);
        until(&mut ed, &ctx, |e| e.live_image.is_some() || !e.dirty())?;
        ensure!(ed.dirty() && apply_uploads(&ctx, id, &mut shown) > 0);
    }
    // Undo only the visible page. The first page remains dirty.
    ed.draft = earlier;
    ed.edited(true);
    ed.tick(&ctx);
    ed.present_preview(&ctx);
    let mut restored = shown.clone();
    ensure!(apply_uploads(&ctx, id, &mut restored) > 0 && restored == original);
    drop(ed);
    fs::write(&entry, both)?;
    native(dir.path())?;
    ensure!(shown == native_page(&dir.path().join("main.pdf"), 2)?);
    Ok(())
}

#[test]
#[ignore = "requires TeX Live and the bundled renderer"]
fn resume_writing_after_a_display_has_been_saved() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let main = Path::new("main.tex");
    let entry = dir.path().join(main);
    let mut text = "\\documentclass{article}\n\\begin{document}\nEarlier results.\n\n\
        Our estimate follows.\n\nA later paragraph.\n\n\\end{document}\n"
        .to_owned();
    fs::write(&entry, &text)?;
    let ctx = Gui::default();
    let mut editor = Editor::open(&entry, &ctx)?;
    let settled = |e: &Editor, text: &str| {
        ready(e)
            && e.edition.as_ref().is_some_and(|doc| {
                doc.inputs.texts[main] == text && doc.pages[0].paint.get().is_some()
            })
    };
    until(&mut editor, &ctx, |e| settled(e, &text))?;
    for (from, to) in [
        ("follows.", r"follows. \[x_i^2+\frac{a}{b}\]"),
        (r"\]", r"\]Continue."),
        ("Continue.", "Continue writing."),
        ("x_i", "x_j"),
        (r"\[x_j^2+\frac{a}{b}\]", ""),
    ] {
        let mut shown = editor.edition.as_ref().unwrap().raster(0, &false.into())?;
        let id = editor.page_texture(0).context("page texture")?;
        let _ = ctx.tex_manager().write().take_delta();
        text = text.replace(from, to);
        editor.draft.clone_from(&text);
        editor.edited(true);
        until(&mut editor, &ctx, |e| e.live_image.is_some() || !e.dirty())?;
        ensure!(
            editor.dirty() && apply_uploads(&ctx, id, &mut shown) > 0,
            "no live preview for {to}"
        );
        until(&mut editor, &ctx, |e| settled(e, &text))?;
        let native = editor.edition.as_ref().unwrap().raster(0, &false.into())?;
        ensure!(shown == native, "preview differed after {to}");
    }
    Ok(())
}

// Compare the actual egui texture composited on the last proof to an independent final
// page. The two native pages determine the changed band even if the preview is misplaced.
fn preview_agreement(
    before: &Path,
    after: &Path,
    (page, [pw, ph]): (usize, [f32; 2]),
    old: [f32; 4],
    new: [f32; 4],
    ink: &eframe::egui::ColorImage,
    target: Option<[f32; 4]>,
) -> Result<f64> {
    let original = native_pixels(before, page)?;
    let native = native_pixels(after, page)?;
    ensure!(
        original.dimensions() == native.dimensions(),
        "page size changed"
    );
    let width = native.width() as usize;
    let x = native.width() as f32 / pw;
    let y = native.height() as f32 / ph;
    let pixels = |[l, t, r, b]: [f32; 4]| [l * x, t * y, r * x, b * y];
    let [l, t, r, b] = pixels(new);
    ensure!(
        (r - l - ink.width() as f32).abs() < 0.01 && (b - t - ink.height() as f32).abs() < 0.01,
        "local texture does not match the native pixel grid"
    );
    // Extractors report font metrics. Actual ascenders (e.g. TeX Gyre Pagella)
    // can extend past those bounds. Stop at native white scanlines in this column.
    let [xmin, ymin, xmax, ymax] = target
        .map(pixels)
        .map(|r| {
            [
                r[0].floor() as usize,
                r[1].floor() as usize,
                r[2].ceil() as usize,
                r[3].ceil() as usize,
            ]
        })
        .unwrap_or([0, native.height() as usize, width, 0]);
    let rows = original
        .as_raw()
        .chunks_exact(3 * width)
        .zip(native.as_raw().chunks_exact(3 * width));
    let mut changed = rows
        .clone()
        .enumerate()
        .filter_map(|(y, (a, b))| (a != b).then_some(y));
    let mut top = changed
        .next()
        .context("expected a change in the native proof")?;
    let mut bottom = changed.next_back().unwrap_or(top);
    if target.is_some() {
        top = ymin;
        bottom = ymax.saturating_sub(1);
    }
    let blank: Vec<_> = rows
        .map(|(a, b)| {
            a[3 * xmin..3 * xmax]
                .iter()
                .chain(&b[3 * xmin..3 * xmax])
                .all(|&p| p == 255)
        })
        .collect();
    while top > 0 && !blank[top - 1] {
        top -= 1;
    }
    while bottom + 1 < blank.len() && !blank[bottom + 1] {
        bottom += 1;
    }

    let old = pixels(old).map(|v| (v - 0.5).ceil() as i32);
    let [left, upper, _, _] = pixels(new).map(|v| v.round() as i32);
    let (mut intersection, mut union) = (0usize, 0usize);
    let (mut delta, mut correct_delta) = (0usize, 0usize);
    for (x, y, reference) in native.enumerate_pixels() {
        let (i, j) = (x as i32, y as i32);
        let previous = original[(x, y)].0;
        let mut rgb = previous;
        if (old[0]..old[2]).contains(&i) && (old[1]..old[3]).contains(&j) {
            rgb = [255; 3];
        }
        let (dx, dy) = (i - left, j - upper);
        if (0..ink.width() as i32).contains(&dx) && (0..ink.height() as i32).contains(&dy) {
            let keep = u16::from(255 - ink[(dx as usize, dy as usize)].a());
            rgb = rgb.map(|channel| ((u16::from(channel) * keep + 127) / 255) as u8);
        }
        let (a, b) = (rgb[0] < 128, reference[0] < 128);
        if (previous[0] < 128) != b {
            delta += 1;
            correct_delta += usize::from(a == b);
        }
        if reference[0] != reference[1] || reference[1] != reference[2] {
            ensure!(rgb == reference.0, "coloured ink changed at {x},{y}");
        }
        if (xmin..xmax).contains(&(x as usize)) && (top..=bottom).contains(&(y as usize)) {
            intersection += usize::from(a && b);
            union += usize::from(a || b);
        } else {
            ensure!(rgb == reference.0, "nearby page pixels changed at {x},{y}");
        }
    }
    ensure!(
        delta > 0 && correct_delta as f64 / delta as f64 >= 0.75,
        "changed ink accuracy {correct_delta}/{delta}"
    );
    ensure!(union > 0, "empty comparison region");
    Ok(intersection as f64 / union as f64)
}

fn warm_resident(editor: &mut Editor, ctx: &Gui) -> Result<f64> {
    // Wait for the first resident frame. While probing, keep the buffer dirty so
    // a full PDF cannot satisfy the local-preview assertion.
    let warmup = Instant::now();
    let mut probe = 0;
    loop {
        editor.draft = format!(
            "A short paragraph {}.\n\n",
            if probe % 2 == 0 { "one" } else { "two" }
        );
        editor.edited(true);
        let sent = Instant::now();
        while sent.elapsed() < Duration::from_millis(200) {
            editor.tick(ctx);
            if editor.live_image.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        if editor.live_image.is_some() {
            break;
        }
        ensure!(
            warmup.elapsed().as_secs() < 25,
            "no resident preview; check the selected engine and fragment geometry"
        );
        probe += 1;
    }
    Ok(warmup.elapsed().as_secs_f64())
}

type PreviewPixels = ([f32; 4], [f32; 4], std::sync::Arc<eframe::egui::ColorImage>);
fn texture_pixels(editor: &Editor, ctx: &Gui) -> Result<PreviewPixels> {
    let (old, bounds, texture) = editor
        .live_image
        .as_ref()
        .context("missing final preview")?;
    let (old, bounds) = (*old, *bounds);
    let delta = ctx.tex_manager().write().take_delta();
    let ink = texture
        .uploaded(&delta)
        .context("missing preview update on the page texture")?;
    Ok((old, bounds, ink))
}

#[test]
#[ignore = "compares page edits in context against independent native documents"]
fn paragraph_in_context() -> Result<()> {
    let ordinary = "Amber measurements agree with the recorded sample.";
    // A source paragraph from TeX Live's sample2e.tex, laid out with its original line breaks.
    let wrapped = "This is an example input file.  Comparing it with\nthe output it generates can show you how to\nproduce a simple document of your own.";
    let story = "Amber observations in the first column agree with the initial measurements. Additional observations were recorded independently to verify the original result.";
    let columns = "\\twocolumn\nTARGET\n\nFollowing material stays in this column.\\newpage\n\\vspace*{4pt}\nThis column was written independently and its words must remain visible. ".to_owned()
        + &"Several lines of unrelated text appear here. ".repeat(16);
    let cases = [
        ("wrapped", "", "TARGET", wrapped, "simple", "short", true),
        (
            "beside-figure",
            r"\usepackage{graphicx,xcolor}",
            "TARGET\n\n\\bigskip\\includegraphics[width=3cm]{fig.png}\n\n\\textcolor{blue}{Figure caption.}",
            ordinary,
            "recorded",
            "updated",
            true,
        ),
        (
            "over-image",
            r"\usepackage{graphicx}",
            "\\noindent\\smash{\\rlap{\\includegraphics[width=7cm,height=12pt]{fig.png}}}\\par\\vskip-\\baselineskip\nTARGET",
            ordinary,
            "recorded",
            "updated",
            false,
        ),
        (
            "columns",
            "",
            columns.as_str(),
            story,
            "initial",
            "latest",
            true,
        ),
        (
            "pagella",
            r"\usepackage{fontspec}\setmainfont{TeX Gyre Pagella}",
            "TARGET",
            ordinary,
            "recorded",
            "updated",
            true,
        ),
        (
            "blue",
            r"\usepackage{xcolor}",
            "\\color{blue}\nTARGET",
            ordinary,
            "recorded",
            "updated",
            false,
        ),
        (
            "rule",
            "",
            "\\noindent\\smash{\\rlap{\\rule[2pt]{235pt}{1.5pt}}}\\par\\vskip-\\baselineskip\nTARGET",
            ordinary,
            "recorded",
            "updated",
            false,
        ),
        (
            "tinted-paper",
            r"\usepackage{xcolor}",
            "\\pagecolor{yellow!25}\nTARGET",
            ordinary,
            "recorded",
            "updated",
            false,
        ),
        (
            // The copies have different source files. Only the first belongs to intro.tex.
            "duplicate",
            "",
            "TARGET\n\nAmber measurements agree with the recorded sample.",
            ordinary,
            "recorded",
            "updated",
            true,
        ),
        (
            "off-page",
            "",
            "TARGET\n\n\\newpage\nAmber measurements agree with the recorded sample.",
            ordinary,
            "recorded",
            "updated",
            false,
        ),
        (
            "cross-page",
            r"\setlength{\textheight}{112pt}",
            "TARGET",
            &format!(
                "Amber {}",
                "observations of measured samples are repeated and compared. ".repeat(37)
            ),
            "Amber",
            "Green",
            false,
        ),
    ];
    let mut failures = Vec::new();
    for (name, preamble, layout, source, from, to, needs_local) in cases {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("project");
        let oracle = dir.path().join("native");
        fs::create_dir(&root)?;
        fs::create_dir(&oracle)?;
        if layout.contains("fig.png") {
            let fig = root.join("fig.png");
            image::RgbImage::from_pixel(32, 8, image::Rgb([16, 96, 160])).save(&fig)?;
            fs::copy(fig, oracle.join("fig.png"))?;
        }
        let main = format!(
            "\\documentclass{{article}}\n{preamble}\n\\begin{{document}}\n\\input{{warm}}\n\n\\clearpage\n{}\n\n\\end{{document}}\n",
            layout.replace("TARGET", "\\input{intro}")
        );
        let initial = format!("{source}\n\n");
        let edited = initial.replacen(from, to, 1);
        fs::write(root.join("main.tex"), &main)?;
        fs::write(root.join("warm.tex"), "A short paragraph.\n\n")?;
        fs::write(root.join("intro.tex"), &initial)?;
        let ctx = Gui::default();
        let mut ed = Editor::open(&root.join("warm.tex"), &ctx)?;
        until(&mut ed, &ctx, ready)?;
        if name != "tinted-paper" {
            warm_resident(&mut ed, &ctx).with_context(|| format!("warm-up in {name}"))?;
            until(&mut ed, &ctx, ready)?;
        }
        let warm = ed.draft.clone();
        ed.switch(Path::new("intro.tex"))?;
        let before = ed.edition.clone().unwrap();
        ed.page = before
            .pages
            .iter()
            .position(|p| {
                p.words
                    .iter()
                    .any(|w| w.text == source.split_whitespace().next().unwrap())
            })
            .context("no target page")?;
        if name == "off-page" {
            ed.page += 1; // Identical printed paragraph from main.tex, not the edited child.
        }
        let page = ed.page + 1;
        ed.load_page();
        until(&mut ed, &ctx, |e| {
            ready(e)
                && e.edition.as_ref().unwrap().pages[e.page]
                    .paint
                    .get()
                    .is_some()
        })?;
        // When a local paragraph is unsafe, the native page may still arrive
        // early. Check every such frame exactly, including the image underneath.
        let mut shown = (!needs_local)
            .then(|| before.raster(ed.page, &std::sync::atomic::AtomicBool::new(false)))
            .transpose()?;
        let mut pages = Vec::new();
        let _ = ctx.tex_manager().write().take_delta();
        ed.draft = edited.clone();
        let start = Instant::now();
        ed.edited(true);
        let echo = ed.echo.is_some();
        let mut local = None;
        until(&mut ed, &ctx, |e| {
            if let (Some(image), Some((_, _, patch))) = (&mut shown, &e.live_image) {
                if apply_uploads(&ctx, patch.id(), image) > 0 {
                    pages.push(image.clone());
                }
                assert!(!pages.is_empty(), "missing page upload in {name}");
            } else if local.is_none() && e.live_image.is_some() {
                local = Some((
                    start.elapsed().as_secs_f64() * 1000.,
                    texture_pixels(e, &ctx),
                ));
            }
            ready(e)
        })?;
        let pdf = dir.path().join("export.pdf");
        ed.export(&pdf)?;
        if matches!(name, "blue" | "tinted-paper" | "columns") {
            until(&mut ed, &ctx, |e| {
                e.edition.as_ref().unwrap().pages[e.page]
                    .paint
                    .get()
                    .is_some()
            })?;
            let index = ed.edition.as_ref().unwrap().pages[ed.page]
                .words
                .iter()
                .position(|w| w.text == to)
                .context("missing edited word")?;
            ensure!(
                ed.select(index, 0.5)?,
                "could not edit {name} from its proof"
            );
            let edit = ed.inline.as_mut().unwrap();
            ensure!(
                edit.docked == (name != "columns"),
                "unexpected editing surface in {name}"
            );
            ensure!(edit.text.contains(to), "wrong source span");
            edit.text = edit.text.replacen(to, from, 1);
            ed.inline_changed();
            ed.apply()?;
            until(&mut ed, &ctx, |e| {
                ready(e)
                    && e.edition.as_ref().unwrap().inputs.texts[Path::new("intro.tex")] == initial
            })?;
            ensure!(
                fs::read_to_string(root.join("intro.tex"))? == initial
                    && fs::read_to_string(root.join("main.tex"))? == main,
                "page edit changed unrelated bytes"
            );
            let reverted = dir.path().join("reverted.pdf");
            ed.export(&reverted)?;
            compare(&reverted, &before.pdf, &[page])?;
        }
        drop(ed);
        fs::write(oracle.join("main.tex"), main)?;
        fs::write(oracle.join("warm.tex"), warm)?;
        fs::write(oracle.join("intro.tex"), edited)?;
        native(&oracle)?;
        let reference = oracle.join("main.pdf");
        compare(&pdf, &reference, &[page])?;
        if !pages.is_empty() {
            let expected = native_page(&reference, page)?;
            ensure!(
                pages.iter().all(|p| *p == expected),
                "partial or stale page in {name}"
            );
        }
        let timing = local.as_ref().map(|(ms, _)| *ms);
        let mut iou = None;
        if let Some((_, pixels)) = local {
            let (old, new, ink) = pixels?;
            iou = Some(preview_agreement(
                &before.pdf,
                &reference,
                (page, before.pages[page - 1].size),
                old,
                new,
                &ink,
                Some(native_band(&before.pdf, &reference, page, source)?),
            )?);
        }
        println!(
            "CONTEXT {name} echo={echo} frame_ms={timing:?} iou={iou:?} exact_pages={}",
            pages.len()
        );
        if needs_local != timing.is_some()
            || iou.is_some_and(|v| v < 0.85)
            || (!needs_local && echo && name != "cross-page")
            || (name == "duplicate" && echo)
        {
            failures.push(name);
        }
    }
    ensure!(failures.is_empty(), "unexpected previews: {failures:?}");
    Ok(())
}

// PDF content-stream order keeps the two columns separate. The fixture supplies
// the paragraph's unique opening and closing words independently of the editor.
fn native_band(before: &Path, after: &Path, page: usize, source: &str) -> Result<[f32; 4]> {
    let mut rect = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for pdf in [before, after] {
        let n = page.to_string();
        let out = command("pdftotext")
            .args(["-raw", "-bbox", "-f", &n, "-l", &n])
            .arg(pdf)
            .arg("-")
            .output()?;
        ensure!(out.status.success(), "native paragraph lookup failed");
        let xml = roxmltree::Document::parse_with_options(
            std::str::from_utf8(&out.stdout)?,
            roxmltree::ParsingOptions {
                allow_dtd: true,
                ..Default::default()
            },
        )?;
        let first = source.split_whitespace().next().unwrap();
        let last = source.split_whitespace().last().unwrap();
        let mut active = false;
        let mut complete = false;
        let mut hyphen_prefix = None;
        for w in xml.descendants().filter(|w| w.has_tag_name("word")) {
            let text = w.text().unwrap_or_default();
            if !active && text != first {
                continue;
            }
            active = true;
            for (i, a) in ["xMin", "yMin", "xMax", "yMax"].iter().enumerate() {
                let v = w.attribute(*a).context("missing bbox")?.parse::<f32>()?;
                rect[i] = if i < 2 {
                    rect[i].min(v)
                } else {
                    rect[i].max(v)
                };
            }
            if last == text
                || last
                    .strip_suffix(text)
                    .is_some_and(|p| Some(p) == hyphen_prefix)
            {
                complete = true;
                break;
            }
            hyphen_prefix = text.strip_suffix(['-', '‐']);
        }
        ensure!(complete, "native paragraph endpoints missing");
    }
    Ok(rect)
}
