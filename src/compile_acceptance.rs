//! End-to-end acceptance. Run the ignored release tests serially with the bundled rtex on LOWERLEAF_RTEX.
use crate::{editor::Editor, typeset};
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
fn native(root: &Path) -> Result<f64> {
    let start = Instant::now();
    let out = typeset::command("latexmk")
        .current_dir(root)
        .args([
            "-norc",
            "-lualatex",
            "-synctex=1",
            "-halt-on-error",
            "-interaction=nonstopmode",
            "-no-shell-escape",
            "main.tex",
        ])
        .output()?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    Ok(start.elapsed().as_secs_f64())
}
fn compare(pdf: &Path, reference: &Path, pages: &[usize]) -> Result<()> {
    let bbox = |p: &Path| -> Result<String> {
        let out = typeset::command("pdftotext")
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
            let out = typeset::command("pdftoppm")
                .args(["-f", &n, "-l", &n, "-r", "96", "-singlefile", "-gray"])
                .arg(p)
                .output()?;
            ensure!(
                out.status.success() && out.stdout.starts_with(b"P5"),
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
    until(&mut ed, &ctx, |e| {
        e.inputs
            .as_ref()
            .is_some_and(|s| s.texts[Path::new("讨论.tex")] == intermediate)
    })?;
    let final_part = part.replace("Alpha", "最终 Final");
    let final_bib = bib.replace("Amber", "Cobalt");
    fs::write(&src, &final_part)?;
    fs::write(root.join("refs.bib"), &final_bib)?;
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
#[ignore = "requires the bundled rtex and TeX Live"]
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
    // Wait for rtex's independent layout pass. While probing, keep the buffer dirty so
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
            editor.tick(&ctx);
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
            "no resident preview; check LOWERLEAF_RTEX and fragment geometry"
        );
        probe += 1;
    }
    let warm_s = warmup.elapsed().as_secs_f64();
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
    let (old, bounds, texture) = editor
        .live_image
        .as_ref()
        .context("missing final preview")?;
    let (old, bounds) = (*old, *bounds);
    let frame = ctx
        .tex_manager()
        .write()
        .take_delta()
        .set
        .into_iter()
        .find_map(|(id, delta)| (id == texture.id()).then_some(delta.image))
        .context("missing preview texture pixels")?;
    let eframe::egui::ImageData::Color(ink) = frame else {
        anyhow::bail!("expected RGBA preview")
    };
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
        page,
        old,
        bounds,
        &ink,
    )?;
    println!("RESIDENT_MASK pages={pages} pt={pt} margin_bp={margin} 180dpi iou={iou:.3}");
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
        for (text, grows) in [(long, true), (short, false)] {
            editor.draft = text;
            editor.edited(true);
            let mut painted = false;
            until(&mut editor, &ctx, |e| {
                painted |= e.live_image.is_some();
                ready(e)
            })?;
            ensure!(!painted, "partial page shown across a line-count change");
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

// Compare the actual egui texture composited on the last proof to an independent final
// page. The two native pages determine the changed band even if the preview is misplaced.
fn preview_agreement(
    before: &Path,
    after: &Path,
    page: usize,
    old: [f32; 4],
    new: [f32; 4],
    ink: &eframe::egui::ColorImage,
) -> Result<f64> {
    let raster = |pdf: &Path| -> Result<image::GrayImage> {
        let n = page.to_string();
        let out = typeset::command("pdftoppm")
            .args([
                "-singlefile",
                "-png",
                "-gray",
                "-f",
                &n,
                "-l",
                &n,
                "-r",
                "180",
            ])
            .arg(pdf)
            .output()?;
        ensure!(out.status.success(), "failed to rasterize comparison page");
        Ok(image::load_from_memory(&out.stdout)?.to_luma8())
    };
    let original = raster(before)?;
    let native = raster(after)?;
    ensure!(
        original.dimensions() == native.dimensions(),
        "page size changed"
    );
    let width = native.width() as usize;
    let rows = original
        .as_raw()
        .chunks_exact(width)
        .zip(native.as_raw().chunks_exact(width));
    let mut changed = rows
        .clone()
        .enumerate()
        .filter_map(|(y, (a, b))| (a != b).then_some(y));
    let mut top = changed
        .next()
        .context("expected a change in the native proof")?;
    let mut bottom = changed.next_back().unwrap_or(top);
    let blank: Vec<_> = rows
        .map(|(a, b)| a.iter().chain(b).all(|&p| p == 255))
        .collect();
    while top > 0 && !blank[top - 1] {
        top -= 1;
    }
    while bottom + 1 < blank.len() && !blank[bottom + 1] {
        bottom += 1;
    }

    let old = old.map(|bp| (bp * 2.5 - 0.5).ceil() as i32);
    let [left, upper, _, _] = new.map(|bp| (bp * 2.5).round() as i32);
    let (mut intersection, mut union) = (0usize, 0usize);
    for (x, y, reference) in native.enumerate_pixels() {
        let (i, j) = (x as i32, y as i32);
        let mut gray = original[(x, y)][0] as u16;
        if (old[0]..old[2]).contains(&i) && (old[1]..old[3]).contains(&j) {
            gray = 255;
        }
        let (dx, dy) = (i - left, j - upper);
        if (0..ink.width() as i32).contains(&dx) && (0..ink.height() as i32).contains(&dy) {
            gray = (gray * u16::from(255 - ink[(dx as usize, dy as usize)].a()) + 127) / 255;
        }
        let (a, b) = (gray < 128, reference[0] < 128);
        if (top..=bottom).contains(&(y as usize)) {
            intersection += usize::from(a && b);
            union += usize::from(a || b);
        } else {
            ensure!(
                gray == u16::from(reference[0]),
                "nearby page pixels changed at {x},{y}"
            );
        }
    }
    ensure!(union > 0, "empty comparison region");
    Ok(intersection as f64 / union as f64)
}
