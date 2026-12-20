//! Headless, real Editor + egui proof. Called serially by editor.py in a fresh process.
//! Stop at CPU-side draw submission. No GPU or physical display timestamp is implied.
use super::{editing::View, paper, preferences::Zoom, review::Review};
use crate::editor::Editor;
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Context as Gui};
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.
}

// egui 0.31 also has a font-image variant. Keep a single observer for both editors.
fn pixels(image: &egui::ImageData) -> Result<&Arc<egui::ColorImage>> {
    #[allow(unreachable_patterns)]
    match image {
        egui::ImageData::Color(data) => Ok(data),
        _ => anyhow::bail!("expected RGBA"),
    }
}

fn ready(e: &Editor) -> bool {
    !e.pending && !e.dirty() && e.raster_ready && e.texture.is_some() && e.edition.is_some()
}

fn checked(e: &Editor, from: Instant) -> Result<()> {
    ensure!(e.error.is_none() && !e.conflict, "editor: {:?}", e.error);
    ensure!(from.elapsed().as_secs() < 210, "timeout: {}", e.status);
    Ok(())
}

struct Frame {
    paper: Option<egui::Rect>,
    local: bool,
    echo: bool,
    uploaded: usize,
    updates: egui::TexturesDelta,
    textures: Vec<egui::TextureId>,
}

fn paint_proof(ctx: &Gui, e: &mut Editor) -> Result<()> {
    // Share the proof tab's scroll position with the full application frames.
    let tab = super::groups::Tab::Proof(e.main.clone());
    let mut ui = egui::Ui::new(
        ctx.clone(),
        egui::Id::new(("document", &e.root, tab)),
        egui::UiBuilder::new().max_rect(ctx.available_rect()),
    );
    paper::page_view(
        &mut ui,
        e,
        &mut Zoom::Width,
        &mut View::Split,
        None,
        &mut Review::default(),
    )
}

fn paint(ctx: &Gui, e: &mut Editor) -> Result<Frame> {
    let mut result = Ok(());
    let output = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640., 768.),
            )),
            ..Default::default()
        },
        |ctx| result = paint_proof(ctx, e),
    );
    result?;
    inspect(output, ctx, e)
}

fn inspect(output: egui::FullOutput, ctx: &Gui, e: &Editor) -> Result<Frame> {
    let proof_id = e.texture.as_ref().context("no current page")?.id();
    let live_id = e.live_image.as_ref().map(|v| v.2.id());
    let mut textures = Vec::new();
    let mut paper = None;
    let mut local = false;
    let echo = e.echo.as_ref().is_some_and(|(_, text)| {
        output.shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == text && s.clip_rect.intersects(t.visual_bounding_rect()))
        })
    });
    for p in ctx.tessellate(output.shapes, output.pixels_per_point) {
        if let egui::epaint::Primitive::Mesh(m) = p.primitive {
            let bounds = m.calc_bounds();
            if !p.clip_rect.intersects(bounds) {
                continue;
            }
            textures.push(m.texture_id);
            if m.texture_id == proof_id {
                paper = Some(bounds);
            }
            if Some(m.texture_id) == live_id {
                let (old, new, _) = e.live_image.as_ref().unwrap();
                let size = e.edition.as_ref().unwrap().pages[e.page].size;
                let project = |p: &[f32; 4]| {
                    let at = |i: usize| {
                        bounds.min
                            + egui::vec2(
                                p[i] * bounds.width() / size[0],
                                p[i + 1] * bounds.height() / size[1],
                            )
                    };
                    egui::Rect::from_min_max(at(0), at(2))
                };
                local |= p.clip_rect.intersects(project(old).union(project(new)));
            }
        }
    }
    let uploaded = output
        .textures_delta
        .set
        .iter()
        .filter(|(id, _)| *id != egui::TextureId::default())
        .map(|(_, d)| d.image.width() * d.image.height() * 4)
        .sum();
    Ok(Frame {
        paper,
        local,
        echo,
        uploaded,
        textures,
        updates: output.textures_delta,
    })
}

fn prepare(
    ctx: &Gui,
    e: &mut Editor,
    start: Instant,
    meta: &Value,
) -> Result<(Value, Arc<egui::ColorImage>)> {
    let mut first = None;
    let mut first_id = None;
    loop {
        e.tick(ctx);
        checked(e, start)?;
        if let Some(t) = &e.first_page {
            first.get_or_insert_with(|| ms(start));
            first_id = Some(t.id());
        }
        if ready(e) {
            break;
        }
        thread::sleep(Duration::from_millis(2));
    }
    let cold = ms(start);
    let doc = e.edition.clone().unwrap();
    let anchor = meta["anchor"].as_str().unwrap();
    let page = if let Some(n) = meta["initial_page"].as_u64() {
        n as usize - 1
    } else {
        doc.pages
            .iter()
            .position(|p| p.words.iter().any(|w| w.text == anchor))
            .context("anchor absent")?
    };
    e.reveal_page(page, None)?;
    loop {
        e.tick(ctx);
        checked(e, start)?;
        if ready(e) && doc.pages[page].paint.get().is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(2));
    }
    let initial = paint(ctx, e)?;
    ensure!(initial.paper.is_some(), "initial proof was not painted");
    let id = e.texture.as_ref().unwrap().id();
    let (_, d) = initial
        .updates
        .set
        .iter()
        .rev()
        .find(|(t, d)| *t == id && d.pos.is_none())
        .context("missing initial pixels")?;
    let inspected = ms(start);
    // Capture the actual provisional cover, even if its texture was released
    // when the editable proof arrived. Verification is outside measured time.
    if meta["check_cover"] == true
        && let Some(id) = first_id
    {
        let (_, cover) = initial
            .updates
            .set
            .iter()
            .find(|(texture, _)| *texture == id)
            .context("no cover pixels")?;
        let expected = doc.raster(0, &std::sync::atomic::AtomicBool::new(false))?;
        ensure!(
            **pixels(&cover.image)? == expected,
            "stale or damaged cover on reopen"
        );
    }
    let pixels = pixels(&d.image)?;
    Ok((
        json!({"first_ms":first, "cold_ms":cold, "inspected_ms":inspected, "page":page+1, "pages":doc.pages.len()}),
        pixels.clone(),
    ))
}

// Reconstruct the texture seen by the renderer, including all partial writes.
// Compare to a second Poppler invocation outside the measurement interval.
fn replay(
    e: &Editor,
    which: usize,
    base: &egui::ColorImage,
    frames: &[egui::TexturesDelta],
) -> Result<Value> {
    let id = e.page_texture(which).context("no page to replay")?;
    let mut page = base.clone();
    let mut bytes = 0;
    let mut calls = 0;
    for (t, delta) in frames.iter().flat_map(|f| &f.set) {
        if *t != id {
            continue;
        }
        let img = pixels(&delta.image)?;
        bytes += img.pixels.len() * 4;
        calls += 1;
        if let Some([x, y]) = delta.pos {
            let stride = page.width();
            for (j, row) in img.pixels.chunks(img.width()).enumerate() {
                let k = (y + j) * stride + x;
                page.pixels[k..k + row.len()].copy_from_slice(row);
            }
        } else {
            page = (**img).clone();
        }
    }
    let p = (which + 1).to_string();
    let result = crate::platform::command("pdftoppm")
        .args([
            "-scale-to",
            "1700",
            "-png",
            "-singlefile",
            "-f",
            &p,
            "-l",
            &p,
        ])
        .arg(&e.edition.as_ref().unwrap().pdf)
        .output()?;
    ensure!(result.status.success(), "Poppler oracle failed");
    let rgba = image::load_from_memory(&result.stdout)?.to_rgba8();
    let expected = egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        &rgba,
    );
    ensure!(
        page == expected,
        "replayed texture differs from the final native page"
    );
    if which != e.page {
        return Ok(
            json!({"page":which+1, "bytes":bytes, "calls":calls, "full":page.pixels.len()*4}),
        );
    }
    let tmp = tempfile::tempdir()?;
    let png = tmp.path().join("page.png");
    e.export_page_png(&png)?;
    let data = fs::read(png)?;
    ensure!(
        image::load_from_memory(&data)?.to_rgba8() == rgba,
        "PNG differs from proof"
    );
    let density = |file: &[u8]| {
        file.windows(13)
            .find(|chunk| chunk.starts_with(b"pHYs"))
            .map(|p| p.to_vec())
    };
    ensure!(
        density(&data) == density(&result.stdout),
        "PNG density changed"
    );
    Ok(json!({"bytes":bytes,"calls":calls, "full":page.pixels.len()*4, "png":true}))
}

fn texture(e: &Editor, f: &Frame) -> Result<([f32; 4], [f32; 4], Arc<egui::ColorImage>)> {
    let (a, b, tex) = e.live_image.as_ref().context("no live image")?;
    let mask = tex.uploaded(&f.updates).context("missing page patch")?;
    Ok((*a, *b, mask))
}

fn neighbors(
    e: &mut Editor,
    ctx: &Gui,
    frames: &mut Vec<egui::TexturesDelta>,
) -> Result<[usize; 2]> {
    let pages = [e.page.checked_sub(1).context("first page")?, e.page + 1];
    let start = Instant::now();
    loop {
        e.tick(ctx);
        checked(e, start)?;
        ensure!(ms(start) < 10_000., "neighbors did not settle");
        let f = paint(ctx, e)?;
        if !f.updates.set.is_empty() {
            frames.push(f.updates);
        }
        if pages.iter().all(|&p| e.page_texture(p).is_some()) {
            return Ok(pages);
        }
        thread::sleep(Duration::from_millis(4));
    }
}

// This is the editor's actual hit-test map, not a second extraction from the PDF.
fn word_map(doc: &crate::typeset::Edition) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for page in &doc.pages {
        for n in page.size {
            hash.update(n.to_le_bytes());
        }
        hash.update((page.words.len() as u32).to_le_bytes());
        for w in page.words.iter() {
            for n in [w.block, w.row, w.text.len()] {
                hash.update((n as u32).to_le_bytes());
            }
            hash.update(&w.text);
            for n in w.bounds {
                hash.update(n.to_le_bytes());
            }
        }
    }
    format!("{:x}", hash.finalize())
}

fn trial(
    root: &Path,
    work: &Path,
    dest: &Path,
    meta: &Value,
    ctx: &Gui,
    e: &mut Editor,
    base: &egui::ColorImage,
) -> Result<Value> {
    let mut text = fs::read_to_string(root.join("after").join(&e.file))?;
    if meta["crlf"] == true {
        text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    let asset = meta["change"] == "asset";
    let filename = meta["asset"].as_str().unwrap_or("plot1.png");
    let mut replacement = if asset {
        Some(fs::read(root.join("after").join(filename))?)
    } else {
        None
    };
    let before = e.edition.clone().unwrap();
    let mut adjacent = Vec::new();
    if meta["neighbors"] == true {
        let mut frames = Vec::new();
        for page in neighbors(e, ctx, &mut frames)? {
            let tid = e.page_texture(page).unwrap();
            let delta = frames
                .iter()
                .flat_map(|f| &f.set)
                .find(|(id, d)| *id == tid && d.pos.is_none())
                .context("initial neighbor texture absent")?;
            let data = pixels(&delta.1.image)?;
            adjacent.push((page, data.clone()));
        }
    }
    let mut latest = None;
    if meta["twice"] == true {
        let first = fs::read(root.with_file_name("fig-ten").join("before/plot2.png"))?;
        ensure!(fs::read(work.join(filename))? != first && replacement.as_ref() != Some(&first));
        latest = replacement.replace(first);
    }
    let previous_rect = paint(ctx, e)?.paper.context("absent proof before edit")?;
    let start = Instant::now();
    if let Some(data) = replacement {
        let path = work.join(filename);
        let info = path.metadata()?;
        fs::write(&path, data)?;
        if meta["restore_mtime"] == true {
            ensure!(info.len() == path.metadata()?.len());
            fs::OpenOptions::new()
                .write(true)
                .open(&path)?
                .set_modified(info.modified()?)?;
            ensure!(path.metadata()?.modified()? == info.modified()?);
        }
        ensure!(
            e.export(&dest.join("early.pdf")).is_err(),
            "a stale image could be exported"
        );
    } else {
        e.draft = text.clone();
        e.edited(true);
    }
    let submitted = ms(start);
    let mut frames = 0;
    let mut blank = 0;
    let mut drift = 0_f32;
    let mut upload = 0;
    let mut echo = None;
    let mut local = None;
    let mut saved = None;
    let mut started = None;
    let mut seen = None;
    let mut patch = None;
    let mut next = Instant::now();
    let mut max_paint = 0_f64;
    let mut discarded = 0;
    let mut early_export = false;
    let mut updates = Vec::new();
    let mut max_tick = 0_f64;
    loop {
        let tick = Instant::now();
        e.tick(ctx);
        max_tick = max_tick.max(ms(tick));
        checked(e, start)?;
        if saved.is_none() && !e.dirty() && !asset {
            saved = Some(ms(start));
        }
        let current = e.edition.as_ref().unwrap();
        if started.is_none()
            && e.inputs
                .as_ref()
                .is_some_and(|i| !Arc::ptr_eq(i, &before.inputs) && i.texts[&e.file] == text)
        {
            started = Some(ms(start));
            if let Some(newer) = latest.take() {
                // Windows CopyFile can hold the source briefly during mirroring.
                let now = Instant::now();
                loop {
                    match fs::write(work.join(filename), &newer) {
                        Ok(()) => break,
                        Err(e)
                            if e.raw_os_error() == Some(32) && now.elapsed().as_millis() < 200 =>
                        {
                            thread::sleep(Duration::from_millis(1))
                        }
                        Err(e) => return Err(e).context("second image"),
                    }
                }
            }
        }
        if meta["supersede"] == true && !Arc::ptr_eq(&before, current) {
            ensure!(current.inputs.texts[&e.file] == text, "stale PDF published");
        }
        let done =
            ready(e) && !Arc::ptr_eq(&before, current) && current.inputs.texts[&e.file] == text;
        if !done && frames == 0 && !asset {
            early_export = e.export(&dest.join("early.pdf")).is_ok();
        }
        if seen.is_none() && e.live_image.is_some() {
            seen = Some(ms(start));
        }
        if Instant::now() >= next || done || (seen.is_some() && local.is_none()) {
            let p = Instant::now();
            let f = paint(ctx, e)?;
            let elapsed = ms(start);
            max_paint = max_paint.max(ms(p));
            upload += f.uploaded;
            if let Some(rect) = f.paper {
                drift = drift.max((rect.min - previous_rect.min).length());
            } else {
                blank += 1;
            }
            if f.local && local.is_none() {
                local = Some(elapsed);
                patch = Some(texture(e, &f)?);
            }
            if f.echo {
                echo.get_or_insert(elapsed);
            }
            if seen.is_some() && !done && !f.local {
                discarded += 1;
            }
            frames += 1;
            if !f.updates.set.is_empty() {
                updates.push(f.updates);
            }
            next = p + Duration::from_micros(16_667);
        }
        if done {
            break;
        }
        thread::sleep(Duration::from_millis(2));
    }
    let final_ms = ms(start);
    ensure!(latest.is_none(), "second replacement was not exercised");
    e.export(&dest.join("final.pdf"))?;
    let proof = replay(e, e.page, base, &updates)?;
    let mut prefetch = Vec::new();
    if !adjacent.is_empty() {
        neighbors(e, ctx, &mut updates)?;
        for (page, data) in adjacent {
            prefetch.push(replay(e, page, &data, &updates)?);
        }
    }
    let picture = if asset {
        if let Some((old, new, img)) = patch.take() {
            ensure!(old == new && img.pixels.iter().all(|c| c.a() == 255));
            let [w, h] = before.pages[e.page].size;
            let mut page = base.clone();
            let stride = page.width();
            let x = (old[0] * stride as f32 / w).round() as usize;
            let y = (old[1] * page.height() as f32 / h).round() as usize;
            ensure!((old[2] * stride as f32 / w).round() as usize == x + img.width());
            ensure!((old[3] * page.height() as f32 / h).round() as usize == y + img.height());
            for (j, row) in img.pixels.chunks(img.width()).enumerate() {
                let k = (y + j) * stride + x;
                page.pixels[k..k + row.len()].copy_from_slice(row);
            }
            let exact = e
                .edition
                .as_ref()
                .unwrap()
                .raster(e.page, &std::sync::atomic::AtomicBool::new(false))?;
            ensure!(
                page != *base && page == exact,
                "temporary image differs from the final proof"
            );
            Some(json!({"exact":true,"size":img.size,"xy":[x,y],"bytes":img.pixels.len()*4}))
        } else {
            None
        }
    } else {
        None
    };
    let bounds = if let Some((old, new, img)) = patch {
        let alpha: Vec<u8> = img.pixels.iter().map(|c| c.a()).collect();
        fs::write(dest.join("ink.raw"), alpha)?;
        Some(
            json!({"old":old,"new":new,"size":img.size,"page":before.pages[e.page].size,"proof":base.size}),
        )
    } else {
        None
    };
    ensure!(
        fs::read_to_string(work.join(&e.file))? == text,
        "different source on disk"
    );
    ensure!(!early_export, "exported a pending edit");
    Ok(
        json!({"submit_ms":submitted, "save_ms":saved, "started_ms":started, "echo_ms":echo, "ready_ms":seen,
        "draw_ms":local, "final_ms":final_ms, "final_page":e.page+1, "frames":frames, "blank":blank,
        "hidden_local":discarded, "max_origin_shift":drift,"max_cpu_paint_ms":max_paint,
        "texture_bytes":upload, "picture":picture, "overlay":bounds, "proof":proof, "max_tick_ms":max_tick, "adjacent":prefetch,
        "word_map":word_map(e.edition.as_ref().unwrap())}),
    )
}

fn bench_path(name: &str) -> Result<PathBuf> {
    Ok(PathBuf::from(env::var_os(name).context(name.to_owned())?))
}

// A repeat is an undo followed by the exact same edit. Require the same
// geometry and ink, with no full build allowed to silently satisfy the check.
fn repeated(root: &Path, e: &mut Editor, ctx: &Gui) -> Result<Value> {
    let before = e.draft.clone();
    let after = fs::read_to_string(root.join("after").join(&e.file))?;
    let original = e.edition.clone().unwrap();
    let mut trace = Vec::new();
    let mut first = None;
    let mut reference = None;
    for n in 0..35 {
        if n > 0 {
            e.draft.clone_from(&before);
            e.edited(true);
        }
        let start = Instant::now();
        e.draft.clone_from(&after);
        e.edited(true);
        let submitted = ms(start);
        ensure!(e.live_image.is_none(), "stale instant image");
        let mut last = start;
        while e.live_image.is_none() {
            checked(e, start)?;
            ensure!(
                start.elapsed().as_secs() < if n == 0 { 40 } else { 3 },
                "no local preview at {n}"
            );
            if last.elapsed() >= Duration::from_millis(120) {
                // Keep this a dirty buffer until the preview actually arrives.
                e.edited(true);
                last = Instant::now();
            }
            e.tick(ctx);
            if e.live_image.is_none() {
                thread::sleep(Duration::from_micros(500));
            }
        }
        let ready = ms(start);
        let rendered = paint(ctx, e)?;
        let elapsed = ms(start);
        ensure!(e.dirty() && e.pending && Arc::ptr_eq(&original, e.edition.as_ref().unwrap()));
        ensure!(
            rendered.local && rendered.paper.is_some(),
            "preview not painted"
        );
        let ink = texture(e, &rendered)?;
        ensure!(
            reference.get_or_insert_with(|| ink.clone()) == &ink,
            "different repeat ink {n}"
        );
        let item = json!({"submit":submitted, "ready":ready, "draw":elapsed, "bytes":ink.2.pixels.len()*4});
        if n == 0 {
            first = Some(item);
        } else if n >= 5 {
            trace.push(item);
        }
    }
    // Supersede intermediate text before the worker has time to answer.
    // The rendering of the final buffer must be identical to a slow edit.
    let start = Instant::now();
    for n in 1..=16 {
        e.draft = after.replacen("Azure", &format!("Azure{}", "a".repeat(n)), 1);
        if e.draft == after {
            e.draft = after.trim_end().to_owned() + &"a".repeat(n) + "\n\n";
        }
        e.edited(true);
    }
    e.draft.clone_from(&after);
    e.edited(true);
    while e.live_image.is_none() {
        ensure!(
            start.elapsed() < Duration::from_secs(3),
            "burst did not settle"
        );
        e.tick(ctx);
        thread::sleep(Duration::from_micros(500));
    }
    let rendered = paint(ctx, e)?;
    let burst = ms(start);
    ensure!(
        reference.as_ref() == Some(&texture(e, &rendered)?),
        "superseded frame"
    );
    ensure!(e.dirty() && Arc::ptr_eq(&original, e.edition.as_ref().unwrap()));
    e.draft = before;
    e.edited(true);
    Ok(json!({"first":first, "repeats":trace, "burst_ms":burst}))
}

// Measure the first CPU paint after a key and the next verified paragraph.
// A retained image is recorded separately, never counted as a new answer.
fn typing(e: &mut Editor, ctx: &Gui, count: usize) -> Result<Value> {
    let before = e.draft.clone();
    let original = e.edition.clone().unwrap();
    ensure!(before.contains("stable"));
    let mut variants = Vec::new();
    let mut latency = Vec::new();
    let mut held = 0;
    let mut transitions = 0;
    let mut immediate_echo = 0;
    let mut slow = Vec::new();
    let mut rejected = 0;
    for n in 0..count {
        if n == 18 {
            for invalid in [
                r"\unknown{stable}",
                "$x^^",
                "$x^^41$",
                r"\textit{open",
                r"$x_\input{file}$",
            ] {
                let old = e.live_image.as_ref().map(|s| s.2.id());
                e.draft = before.replacen("stable", invalid, 1);
                e.edited(true);
                let first = paint(ctx, e)?;
                ensure!(
                    old.is_none_or(|id| first
                        .updates
                        .set
                        .iter()
                        .any(|(t, d)| *t == id && d.pos.is_some())),
                    "invalid input retained the prior edit"
                );
                let start = Instant::now();
                while ms(start) < 60. {
                    e.tick(ctx);
                    ensure!(e.live_image.is_none(), "unexpected reply to {invalid}");
                    thread::sleep(Duration::from_millis(2));
                }
                rejected += 1;
            }
        }
        let previous = e.live_image.as_ref().map(|s| s.2.id());
        let variant = n % 19;
        let start = Instant::now();
        e.draft = before.replacen("stable", &format!("trial{variant:02}"), 1);
        e.edited(true);
        ensure!(e.live_image.is_none(), "new edit already labelled verified");
        let first = paint(ctx, e)?;
        ensure!(first.paper.is_some(), "missing proof");
        if let Some(id) = previous {
            transitions += 1;
            held += usize::from(
                first.textures.contains(&id) && !first.updates.set.iter().any(|(t, _)| *t == id),
            );
            immediate_echo += usize::from(first.echo);
        }
        let mut keep = start;
        while e.live_image.is_none() {
            ensure!(ms(start) < 25_000., "missing live response at {n}");
            if ms(keep) >= 100. {
                e.edited(true);
                keep = Instant::now();
            }
            e.tick(ctx);
            checked(e, start)?;
            if e.live_image.is_none() {
                thread::sleep(Duration::from_micros(500));
            }
        }
        let frame = paint(ctx, e)?;
        let time = ms(start);
        ensure!(frame.local && frame.paper.is_some() && e.dirty());
        ensure!(
            Arc::ptr_eq(&original, e.edition.as_ref().unwrap()),
            "full build in trace"
        );
        let current = texture(e, &frame)?;
        if n < 19 {
            ensure!(!variants.contains(&current), "indistinguishable edits");
            variants.push(current);
        } else {
            ensure!(variants[variant] == current, "wrong preview at {n}");
        }
        latency.push(time);
        if time > 32. {
            slow.push((n, time));
        }
    }
    e.draft = before;
    e.edited(true);
    Ok(
        json!({"held":held, "transitions":transitions, "immediate_echo":immediate_echo, "draw_ms":latency,
              "slow":slow, "rejected":rejected}),
    )
}

#[test]
#[ignore = "requires isolated TeX fixtures for continuity"]
fn continuity() -> Result<()> {
    exercise("typing")
}

#[test]
#[ignore = "requires isolated TeX fixtures for endurance"]
fn endurance() -> Result<()> {
    exercise("endurance")
}

#[test]
#[ignore = "requires isolated TeX fixtures for warm"]
fn warm() -> Result<()> {
    exercise("warm")
}

#[test]
#[ignore = "requires isolated inputs, TeX Live and Poppler"]
fn scenario() -> Result<()> {
    exercise("scenario")
}

include!("keys.rs");

#[test]
#[ignore = "requires isolated TeX fixtures for pages with text-10"]
fn pages() -> Result<()> {
    exercise("pages")
}

#[test]
#[ignore = "requires isolated TeX fixtures for twice with fig-replace"]
fn twice() -> Result<()> {
    exercise("twice")
}

#[test]
#[ignore = "requires isolated TeX fixtures for stamp with large-replace"]
fn stamp() -> Result<()> {
    exercise("stamp")
}

#[test]
#[ignore = "requires isolated TeX fixtures for supersede"]
fn supersede() -> Result<()> {
    exercise("supersede")
}

#[test]
#[ignore = "requires isolated TeX fixtures for supersede_error"]
fn supersede_error() -> Result<()> {
    exercise("supersede_error")
}

#[test]
#[ignore = "requires isolated TeX fixtures for supersede_late"]
fn supersede_late() -> Result<()> {
    exercise("supersede_late")
}

#[test]
#[ignore = "requires isolated TeX fixtures for supersede_twice"]
fn supersede_twice() -> Result<()> {
    exercise("supersede_twice")
}

// Wait for the real worker to take distinct saved revisions. Then issue
// the ordinary test edit and let autosave run as usual.
fn intermediate(e: &mut Editor, ctx: &Gui, mode: &str) -> Result<Value> {
    let start = Instant::now();
    let broken = mode == "supersede_error";
    let markers: &[&str] = match mode {
        "supersede_error" => &[r"\UndefinedIntermediateRevision"],
        "supersede_twice" => &["Indigo", "Cobalt"],
        _ => &["Indigo"],
    };
    let base = e.base.clone();
    let original = e.edition.clone().unwrap();
    for marker in markers {
        e.draft = base.replacen("Amber", marker, 1);
        ensure!(e.dirty());
        e.edited(true);
        e.refresh()?;
        loop {
            e.tick(ctx);
            checked(e, start)?;
            ensure!(Arc::ptr_eq(&original, e.edition.as_ref().unwrap()));
            if e.inputs.as_ref().unwrap().texts[&e.file] == e.draft {
                ensure!(e.pending);
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        if mode == "supersede_late" {
            thread::sleep(Duration::from_millis(1250));
            e.tick(ctx);
            ensure!(
                Arc::ptr_eq(&original, e.edition.as_ref().unwrap()),
                "pass already complete"
            );
        }
    }
    Ok(json!({"intermediate_ms":ms(start),"malformed":broken,"count":markers.len()}))
}

#[test]
#[ignore = "requires isolated TeX fixtures for reopen"]
fn reopen() -> Result<()> {
    exercise("reopen")
}

#[test]
#[ignore = "requires isolated TeX fixtures for reopen_changed"]
fn reopen_changed() -> Result<()> {
    exercise("reopen_changed")
}

#[test]
#[ignore = "requires isolated TeX fixtures for reopen_corrupt"]
fn reopen_corrupt() -> Result<()> {
    exercise("reopen_corrupt")
}

#[test]
#[ignore = "requires isolated TeX fixtures for reopen_missing_index"]
fn reopen_missing_index() -> Result<()> {
    exercise("reopen_missing_index")
}

fn seed_cache(mode: &str, root: &Path, work: &Path, entry: &str) -> Result<Value> {
    let profile = bench_path("LOWERLEAF_BENCH_PROFILE")?.canonicalize()?;
    ensure!(
        bench_path("LOCALAPPDATA")?.canonicalize()? == profile
            && profile.join("tmp") == env::temp_dir().canonicalize()?
    );
    if mode == "reopen_changed" {
        copy_files(&root.join("after"), work)?;
    }
    let ctx = Gui::default();
    super::theme::configure(&ctx);
    let now = Instant::now();
    let mut editor = Editor::open(&work.join(entry), &ctx)?;
    let (times, _) = prepare(
        &ctx,
        &mut editor,
        now,
        &json!({"initial_page":1,"anchor":""}),
    )?;
    drop(editor);
    let cache = profile.join("Lowerleaf/tex-work-v1");
    let lease = fs::File::options()
        .read(true)
        .write(true)
        .open(cache.join("lock"))?;
    while lease.try_lock().is_err() {
        ensure!(
            now.elapsed().as_secs() < 215,
            "cache lease stuck after close"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let out = cache.join("source/.lowerleaf").canonicalize()?;
    ensure!(
        out.starts_with(&profile)
            && !cache.join("building").exists()
            && out.join("main.pdf").is_file()
    );
    match mode {
        "reopen_changed" => copy_files(&root.join("before"), work)?,
        "reopen_corrupt" => fs::write(out.join("main.pdf"), b"%PDF-1.5\ntruncated")?,
        "reopen_missing_index" => {
            let plain = out.join("main.synctex");
            fs::remove_file(if plain.is_file() {
                plain
            } else {
                out.join("main.synctex.gz")
            })?;
        }
        _ => {}
    }
    Ok(times)
}

fn copy_files(from: &Path, work: &Path) -> Result<()> {
    for f in fs::read_dir(from)? {
        let f = f?;
        fs::copy(f.path(), work.join(f.file_name()))?;
    }
    Ok(())
}

fn exercise(mode: &str) -> Result<()> {
    let root = bench_path("LOWERLEAF_CASE")?;
    let dest = bench_path("LOWERLEAF_RESULTS")?;
    let mut meta: Value = serde_json::from_slice(&fs::read(root.join("case.json"))?)?;
    if mode == "pages" {
        meta["neighbors"] = json!(true);
    }
    if mode == "twice" {
        ensure!(meta["name"] == "fig-replace");
        meta["twice"] = json!(true);
    }
    if mode == "stamp" {
        ensure!(meta["change"] == "asset");
        meta["restore_mtime"] = json!(true);
    }
    let reopen = mode.starts_with("reopen");
    // Temporary projects normally bypass the persistent compiler.
    let tmp = if reopen {
        tempfile::tempdir_in(&dest)?
    } else {
        tempfile::tempdir()?
    };
    let work = tmp.path();
    copy_files(&root.join("before"), work)?;
    let entry = if work.join("focus.tex").is_file() {
        "focus.tex"
    } else {
        "main.tex"
    };
    let mode = if let Some(short) = mode.strip_suffix("_crlf") {
        meta["crlf"] = json!(true);
        let path = work.join(entry);
        let text = fs::read_to_string(&path)?
            .replace("\r\n", "\n")
            .replace('\n', "\r\n");
        ensure!(text.contains("\r\n"));
        fs::write(path, text)?;
        short
    } else {
        mode
    };
    let seed = if reopen {
        meta["check_cover"] = json!(true);
        seed_cache(mode, &root, work, entry)?
    } else {
        Value::Null
    };
    let ctx = Gui::default();
    super::theme::configure(&ctx);
    let start = Instant::now();
    let mut app = if matches!(mode, "app" | "composition") {
        ensure!(bench_path("APPDATA")? == bench_path("LOWERLEAF_BENCH_PROFILE")?);
        Some(super::App::start(&ctx, Some(work.join(entry))))
    } else {
        None
    };
    let mut e = match &mut app {
        Some(a) => a.editor.take().context("app failed to open")?,
        None => Editor::open(&work.join(entry), &ctx)?,
    };
    let (mut open, base) = prepare(&ctx, &mut e, start, &meta)?;
    let initial = e.edition.clone().unwrap();
    let trace = match mode {
        "app" | "composition" => {
            let mut a = app.unwrap();
            a.editor = Some(e);
            let trace = if mode == "composition" {
                compose(&mut a, &ctx)?
            } else {
                foreground(&mut a, &ctx)?
            };
            e = a.editor.take().unwrap();
            trace
        }
        _ if mode.starts_with("supersede") => {
            meta["supersede"] = json!(true);
            intermediate(&mut e, &ctx, mode)?
        }
        _ if reopen => seed,
        "warm" => repeated(&root, &mut e, &ctx)?,
        "keys" => keypresses(&mut e, &ctx)?,
        "typing" => typing(&mut e, &ctx, 76)?,
        "endurance" => typing(&mut e, &ctx, 4600)?,
        _ => Value::Null,
    };
    let result = trial(&root, work, &dest, &meta, &ctx, &mut e, &base)?;
    // Verify the same proof used as the overlay background, after all timings.
    fs::copy(&initial.pdf, dest.join("initial.pdf"))?;
    open["word_map"] = json!(word_map(&initial));
    fs::write(
        dest.join("result.json"),
        serde_json::to_vec(&json!({"open":open,"edit":result,"trace":trace}))?,
    )?;
    Ok(())
}
#[test]
#[ignore = "requires an isolated typing sequence"]
fn sequence() -> Result<()> {
    let root = bench_path("LOWERLEAF_CASE")?;
    let dest = bench_path("LOWERLEAF_RESULTS")?;
    let meta: Value = serde_json::from_slice(&fs::read(root.join("case.json"))?)?;
    let tmp = tempfile::tempdir()?;
    for f in fs::read_dir(root.join("before"))? {
        let f = f?;
        fs::copy(f.path(), tmp.path().join(f.file_name()))?;
    }
    let ctx = Gui::default();
    super::theme::configure(&ctx);
    let start = Instant::now();
    let mut e = Editor::open(&tmp.path().join("focus.tex"), &ctx)?;
    let (open, _) = prepare(&ctx, &mut e, start, &meta)?;
    let doc = e.edition.clone().unwrap();
    fs::copy(&doc.pdf, dest.join("initial.pdf"))?;
    let mut edits = Vec::new();
    for (i, text) in meta["edits"].as_array().unwrap().iter().enumerate() {
        let page_edit = text.is_object();
        if page_edit {
            let deadline = Instant::now();
            let mut keep = deadline;
            e.reveal_page(i, None)?;
            while !e.raster_ready || doc.pages[i].paint.get().is_none() {
                if keep.elapsed() > Duration::from_millis(100) {
                    e.edited(true);
                    keep = Instant::now();
                }
                e.tick(&ctx);
                checked(&e, deadline)?;
                thread::sleep(Duration::from_millis(2));
            }
            ensure!(
                paint(&ctx, &mut e)?.paper.is_some(),
                "missing page before insertion"
            );
        }
        let start = Instant::now();
        if page_edit {
            e.draft
                .clone_from(&doc.inputs.texts[Path::new("focus.tex")]);
            e.draft.insert_str(
                text["at"].as_u64().unwrap() as usize,
                text["insert"].as_str().unwrap(),
            );
        } else {
            ensure!(e.draft != text.as_str().unwrap());
            e.draft = text.as_str().unwrap().into();
        }
        e.edited(true);
        ensure!(e.live_image.is_none(), "old local texture still active");
        let submit = ms(start);
        let mut last = start;
        let mut frame = None;
        let mut echo = None;
        let mut next_paint = start;
        while start.elapsed() < Duration::from_millis(if i == 0 { 1200 } else { 140 }) {
            if last.elapsed() >= Duration::from_millis(120) {
                e.edited(true);
                last = Instant::now();
            }
            e.tick(&ctx);
            checked(&e, start)?;
            ensure!(
                Arc::ptr_eq(&doc, e.edition.as_ref().unwrap()) && e.dirty(),
                "unexpected full build"
            );
            if Instant::now() >= next_paint || e.live_image.is_some() {
                let f = paint(&ctx, &mut e)?;
                ensure!(f.paper.is_some(), "proof disappeared");
                let elapsed = ms(start);
                if f.echo {
                    echo.get_or_insert(elapsed);
                }
                next_paint = Instant::now() + Duration::from_micros(16_667);
                if f.local {
                    let (old, new, mask) = texture(&e, &f)?;
                    let data: Vec<_> = mask.pixels.iter().map(|p| p.a()).collect();
                    fs::write(dest.join(format!("{i}.raw")), data)?;
                    frame = Some(
                        json!({"old":old, "new":new, "size":mask.size, "draw_ms":elapsed, "erase":e.live_image.as_ref().unwrap().2.erased,
                        "page":doc.pages[e.page].size,"proof":e.texture.as_ref().unwrap().size()}),
                    );
                    break;
                }
            }
            thread::sleep(Duration::from_micros(500));
        }
        edits.push(json!({"submit_ms":submit,"echo_ms":echo,"overlay":frame}));
        if page_edit {
            // Undo without saving. Every edit is relative to the same immutable edition.
            e.draft
                .clone_from(&doc.inputs.texts[Path::new("focus.tex")]);
            e.edited(true);
        } else {
            // Pace consecutive successful updates at roughly 30 edits per second.
            thread::sleep(Duration::from_millis(33).saturating_sub(start.elapsed()));
        }
    }
    ensure!(
        doc.inputs.texts[Path::new("focus.tex")]
            == fs::read_to_string(tmp.path().join("focus.tex"))?
    );
    fs::write(
        dest.join("result.json"),
        serde_json::to_vec(&json!({"open":open,"edits":edits}))?,
    )?;
    Ok(())
}

#[test]
#[ignore = "requires TeX Live and the packaged renderer"]
fn visible_text_reflows() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let entry = tmp.path().join("main.tex");
    let prose = "The following sentence should still be readable after the previous line moves. ";
    let mut original =
        "% !TeX program = pdflatex\n\\documentclass[11pt]{book}\n\\begin{document}\n".to_owned();
    for i in 0..42 {
        original.push_str(&format!(
            "Paragraph {i}. {}Keep the expression $f(x)$.\n\n",
            prose.repeat(3)
        ));
    }
    original.push_str("\\end{document}\n");
    fs::write(&entry, &original)?;
    let ctx = Gui::default();
    super::theme::configure(&ctx);
    let start = Instant::now();
    let mut e = Editor::open(&entry, &ctx)?;
    let (_, first) = prepare(&ctx, &mut e, start, &json!({"anchor":"","initial_page":1}))?;
    let doc = e.edition.clone().unwrap();
    while e.page_texture(1).is_none() || doc.pages[1].paint.get().is_none() {
        e.prefetch_pages(&doc, 0..2);
        e.tick(&ctx);
        checked(&e, start)?;
        thread::sleep(Duration::from_millis(2));
    }
    let second = doc.raster(1, &std::sync::atomic::AtomicBool::new(false))?;
    let _ = paint(&ctx, &mut e)?;
    let mut frames = Vec::new();
    for separator in ["\n", "\n\n"] {
        e.draft = original.replacen(
            "Paragraph 1.",
            &format!("Paragraph 1.{separator}{}", prose.repeat(4)),
            1,
        );
        e.edited(true);
        let edited = Instant::now();
        loop {
            e.tick(&ctx);
            let f = paint(&ctx, &mut e)?;
            ensure!(e.dirty() && f.paper.is_some(), "no preview before autosave");
            if f.local {
                let (_, _, mask) = texture(&e, &f)?;
                ensure!(
                    mask.height() > first.height() / 2,
                    "did not move the text below the edit"
                );
                eprintln!("reflow after {separator:?} in {:.1} ms", ms(edited));
                frames.push(f.updates);
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }
    // Supersede an in-flight answer with undo to the immutable base.
    e.draft = original.replacen("Paragraph 1.", "An unfinished change.", 1);
    e.edited(true);
    e.draft = original;
    e.edited(true);
    for _ in 0..4 {
        e.tick(&ctx);
        let f = paint(&ctx, &mut e)?;
        ensure!(!f.local && f.paper.is_some());
        frames.push(f.updates);
        thread::sleep(Duration::from_millis(8));
    }
    ensure!(Arc::ptr_eq(&doc, e.edition.as_ref().unwrap()));
    for (page, base) in [(0, &*first), (1, &second)] {
        let result = replay(&e, page, base, &frames)?;
        ensure!(
            result["calls"].as_u64().unwrap() >= 2,
            "page {} was never updated",
            page + 1
        );
    }
    Ok(())
}
