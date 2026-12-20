use super::*;
use egui::{Event, Pos2, Rect, vec2};
use std::time::{Duration, Instant};

/// Set LOWERLEAF_SAMPLE to an extracted copy of the Elsevier sample.
pub(super) fn sample() -> Result<(egui::Context, Editor, std::path::PathBuf)> {
    let ctx = egui::Context::default();
    crate::app::theme::configure(&ctx);
    let path = std::path::PathBuf::from(std::env::var("LOWERLEAF_SAMPLE")?)
        .join("elsarticle-template-harv.tex");
    let mut e = Editor::open(&path, &ctx)?;
    wait_for_proof(&ctx, &mut e)?;
    Ok((ctx, e, path))
}

fn wait_for_proof(ctx: &egui::Context, e: &mut Editor) -> Result<()> {
    let start = Instant::now();
    while e.pending || !e.raster_ready || e.edition.is_none() {
        e.tick(ctx);
        e.present_preview(ctx);
        anyhow::ensure!(
            e.error.is_none() && start.elapsed().as_secs() < 90,
            "{:?}",
            e.error
        );
        std::thread::sleep(Duration::from_millis(8));
    }
    Ok(())
}

#[test]
fn an_inline_edit_can_grow_up_to_the_next_source_line() -> Result<()> {
    let ctx = egui::Context::default();
    crate::app::theme::configure(&ctx);
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("main.tex");
    let src = "\\documentclass{article}\r\n\\begin{document}\r\nOne marker here.\r\nNext sentence.\r\n\\end{document}\r\n";
    std::fs::write(&path, src)?;
    let mut e = Editor::open(&path, &ctx)?;
    wait_for_proof(&ctx, &mut e)?;
    let page = &e.edition.as_ref().unwrap().pages[0];
    let marker = page.words.iter().position(|w| w.text == "marker").unwrap();
    assert!(e.select(marker, 1.)?);
    let mut app = crate::app::App::start(&ctx, None);
    app.install(e, View::Split);
    app.focus = false;
    let mut draw = |events| {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 800.))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            app.begin(ctx);
            app.document_panes(ctx, true);
        });
        app.editor.as_ref().unwrap().inline.as_ref().unwrap().docked
    };
    assert!(!draw(vec![]));
    draw(vec![Event::Text(" still".into())]);
    assert!(
        draw(vec![]),
        "a growing edit was clipped at the next sentence"
    );
    draw(vec![Event::Text(" fits".into())]);
    let e = app.editor.as_mut().unwrap();
    e.apply()?;
    assert_eq!(
        std::fs::read_to_string(path)?,
        src.replace("marker", "marker still fits")
    );
    Ok(())
}

#[test]
fn paste_on_paper_reflows_and_installs_the_new_pages() -> Result<()> {
    let ctx = egui::Context::default();
    crate::app::theme::configure(&ctx);
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("main.tex");
    let original = "\\documentclass{article}\r\n\\setlength{\\textheight}{155pt}\r\n\\begin{document}\r\nBefore marker after.\r\n\\end{document}\r\n";
    std::fs::write(&path, original)?;
    let mut e = Editor::open(&path, &ctx)?;
    wait_for_proof(&ctx, &mut e)?;
    let mut app = crate::app::App::start(&ctx, None);
    let draw = |app: &mut crate::app::App, events| {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400., 1000.))),
                events,
                ..Default::default()
            },
            |ctx| {
                app.begin(ctx);
                app.document_panes(ctx, true);
            },
        );
        assert!(app.message.is_none(), "{:?}", app.message);
    };
    let page = &e.edition.as_ref().unwrap().pages[0];
    let word = page.words.iter().position(|w| w.text == "marker").unwrap();
    assert!(e.select(word, 0.)?);
    e.paper_cursor = true;
    app.install(e, View::Split);
    app.focus = false;
    draw(&mut app, vec![]);
    draw(
        &mut app,
        vec![
            Event::Ime(egui::ImeEvent::Enabled),
            Event::Ime(egui::ImeEvent::Preedit("han".into())),
        ],
    );
    assert_eq!(app.editor.as_ref().unwrap().draft, original);
    draw(&mut app, vec![Event::Ime(egui::ImeEvent::Disabled)]);
    assert_eq!(app.editor.as_ref().unwrap().draft, original);
    let lines = (1..=30)
        .map(|n| format!("Row{n} 50% & text"))
        .collect::<Vec<_>>()
        .join("\r\n");
    draw(&mut app, vec![Event::Paste(format!("{lines}\r\n"))]);
    let e = app.editor.as_mut().unwrap();
    assert!(
        e.inline.is_none() && e.block.is_none(),
        "paste still owns a page-local editor"
    );
    wait_for_proof(&ctx, e)?;
    assert_eq!(std::fs::read_to_string(&path)?, e.draft);
    assert!(
        e.draft
            .contains("Row30 50\\% \\& text\r\n\r\nmarker after.")
    );
    let doc = e.edition.as_ref().unwrap();
    assert!(doc.pages.len() >= 3);
    assert!(
        doc.pages
            .last()
            .unwrap()
            .words
            .iter()
            .any(|w| w.text == "marker")
    );
    draw(
        &mut app,
        vec![Event::Key {
            key: egui::Key::Z,
            modifiers: egui::Modifiers::COMMAND,
            pressed: true,
            repeat: false,
            physical_key: None,
        }],
    );
    assert_eq!(app.editor.as_ref().unwrap().draft, original);

    // An uncompiled blank manuscript has no PDF or SyncTeX target yet.
    use crate::project::draft::{Draft, Template};
    app.install(
        Editor::from_draft(Draft::new(Template::Blank)?, &ctx)?,
        View::Proof,
    );
    draw(&mut app, vec![]);
    let paragraph = "长段落自动换行，保留 50% & a_b。".repeat(200);
    draw(&mut app, vec![Event::Paste(paragraph)]);
    let e = app.editor.as_mut().unwrap();
    assert!(!app.blank_start && e.block.is_none());
    wait_for_proof(&ctx, e)?;
    assert!(e.edition.as_ref().unwrap().pages.len() > 1);
    Ok(())
}

#[test]
#[ignore]
fn present_pages_without_changing_editor_layout() -> Result<()> {
    use crate::app::App;
    use egui::Key;
    let (ctx, e, _) = sample()?;
    let mut app = App::start(&ctx, None);
    app.install(e, View::Split);
    app.zoom = Zoom::Scale(1.25);
    let press = |app: &mut App, key| {
        let input = egui::RawInput {
            events: vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }],
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 720.))),
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            if app.presentation.is_some() {
                app.present(ctx)
            } else {
                app.begin(ctx)
            }
        })
    };
    let start = press(&mut app, Key::F5);
    assert!(
        start.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|c| matches!(c, egui::ViewportCommand::Fullscreen(true)))
    );
    press(&mut app, Key::PageDown);
    assert_eq!(app.editor.as_ref().unwrap().reading_page, 1);
    press(&mut app, Key::ArrowLeft);
    assert_eq!(app.editor.as_ref().unwrap().reading_page, 0);
    press(&mut app, Key::End);
    assert_eq!(app.editor.as_ref().unwrap().reading_page, 29);
    press(&mut app, Key::Escape);
    assert!(app.presentation.is_none() && app.view == View::Split && app.zoom == Zoom::Scale(1.25));
    Ok(())
}

#[test]
#[ignore]
fn navigation_and_citation_shortcuts() -> Result<()> {
    use crate::app::{App, editing::editing_id};
    use egui::{Modifiers, text::CCursor, text::CCursorRange};

    let (ctx, e, _) = sample()?;
    let source = e.draft.replace("\r\n", "\n");
    let at = source[..source.find("However, most existing").unwrap()]
        .chars()
        .count();
    let mut state = egui::text_edit::TextEditState::default();
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(at))));
    state.store(&ctx, editing_id(&e));
    let mut app = App::start(&ctx, None);
    app.install(e, View::Split);
    let press = |app: &mut App, extra| {
        let modifiers = Modifiers::COMMAND.plus(Modifiers::CTRL).plus(extra);
        let input = egui::RawInput {
            modifiers,
            events: vec![Event::Key {
                key: egui::Key::J,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.begin(ctx));
        assert!(app.message.is_none(), "{:?}", app.message);
    };
    press(&mut app, Modifiers::NONE);
    assert_eq!(app.editor.as_ref().unwrap().highlight.unwrap().0, 3);
    press(&mut app, Modifiers::ALT);
    let e = app.editor.as_mut().unwrap();
    assert!(std::mem::take(&mut e.sync_source));
    assert_eq!(e.draft, e.base);
    press(&mut app, Modifiers::SHIFT);
    let e = app.editor.as_ref().unwrap();
    assert!(!e.sync_source);
    assert!(e.draft.contains(r"\cite{}However, most existing"));
    Ok(())
}

#[test]
#[ignore]
fn double_click_edits_the_printed_word() -> Result<()> {
    let (ctx, mut e, path) = sample()?;
    assert_eq!(e.compile_log.entries.len(), 5);
    for (entry, line) in e.compile_log.entries.iter().zip([60, 248, 286, 413, 613]) {
        assert_eq!(
            entry.location,
            Some((e.main.clone(), line)),
            "{}",
            entry.message
        );
    }
    let doc = e.edition.clone().unwrap();
    assert!(std::sync::Arc::ptr_eq(
        &doc.inputs,
        e.inputs.as_ref().unwrap()
    ));
    for (sheet, line, word) in [
        (0, 46, "treatment"),
        (0, 46, "modalities,"),
        (1, 46, "speckle"),
        (1, 52, "during"),
        (1, 52, "lesion-presence"),
        (2, 52, "ages."),
        (2, 66, "Expert-based"),
        (2, 66, "ferent"),
        (3, 66, "PatchMoE"),
        (5, 114, "segmentation"),
        (5, 114, "explicitly"),
        (3, 84, "study,"),
    ] {
        let i = doc.pages[sheet]
            .words
            .iter()
            .rposition(|w| w.text == word)
            .unwrap_or_else(|| panic!("{sheet} {word}"));
        let hit = doc.hit(sheet, i)?;
        assert_eq!(hit.line, line);
        assert_eq!(hit.range.map(|r| &e.base[r]), Some(word), "{sheet} {word}");
    }
    let page = &doc.pages[0];
    let mut notes = Review::default();
    let mut now = 0.;
    for (dpi, scale) in [
        (1., 1.),
        (1., 1.5),
        (1., 2.),
        (1.5, 1.),
        (1.5, 1.5),
        (1.5, 2.),
    ] {
        let mut zoom = Zoom::Scale(scale);
        let mut view = View::Proof;
        let size = vec2(page.size[0], page.size[1]) * scale;
        for token in [
            "treatment",
            "modalities,",
            "complementary",
            "structural",
            "interact",
            "through",
        ] {
            let (index, w) = page
                .words
                .iter()
                .enumerate()
                .find(|(_, w)| w.text == token)
                .unwrap();
            let range = doc.hit(0, index)?.range.unwrap();
            assert_eq!(&e.base[range.clone()], token);
            let [l, t, _, b] = w.bounds;
            let pos = egui::pos2(l * scale + 1.5, (t + b) * 0.5 * scale);
            let replace = dpi == 1.5 && scale == 2. && token == "through";
            e.inline = None;
            e.jump = None;
            e.scroll_to_page = true;
            for frame in 0..=8 {
                now += if frame == 0 { 1. } else { 0.025 };
                let mut events = vec![Event::PointerMoved(pos)];
                if [2, 3, 5, 6].contains(&frame) {
                    events.push(Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: frame == 2 || frame == 5,
                        modifiers: Default::default(),
                    });
                }
                if frame == 8 && replace {
                    events.push(Event::Text("REPLACED".into()));
                }
                let mut input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    time: Some(now),
                    events,
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(dpi);
                let out = ctx.run(input, |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new())
                        .show(ctx, |ui| {
                            *ui.visuals_mut() = egui::Visuals::light();
                            page_view(ui, &mut e, &mut zoom, &mut view, None, &mut notes).unwrap();
                        });
                });
                if frame == 4 {
                    assert!(e.jump.is_none(), "single click jumped to source");
                    let caret = out.platform_output.ime.unwrap().cursor_rect.center().x;
                    assert!(
                        (caret - l * scale).abs() < 1.0,
                        "{token} at {scale}: {caret} vs {}",
                        l * scale
                    );
                }
                if frame == 7 {
                    assert_eq!(e.jump.as_ref(), Some(&range));
                    assert_eq!(ctx.pixels_per_point(), dpi);
                    assert!(out.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t) if t.galley.rows.iter().any(|r|r.visuals.mesh.vertices.iter().any(|v|v.color==egui::Color32::from_rgba_unmultiplied(55,150,234,76))))));
                    let selection = egui::TextEdit::load_state(&ctx, inline_id(&e))
                        .unwrap()
                        .cursor
                        .char_range()
                        .unwrap();
                    let [a, z] = selection.sorted_cursors();
                    let run = &e.inline.as_ref().unwrap().text;
                    assert_eq!(
                        run.chars()
                            .skip(a.index)
                            .take(z.index - a.index)
                            .collect::<String>(),
                        token.trim_end_matches(',')
                    );
                }
            }
            if replace {
                let mut expected = e.base.clone();
                expected.replace_range(range, "REPLACED");
                assert_eq!(e.draft, expected);
                assert_eq!(std::fs::read_to_string(&path)?, e.base);
            }
        }
    }
    Ok(())
}

/// Exercise actual pointer input, caret geometry and the edited UTF-8 bytes
/// across the full document, including pages containing only a figure and caption.
#[test]
#[ignore]
fn proof_edit_on_every_sample_page() -> Result<()> {
    let (ctx, mut e, path) = sample()?;
    let doc = e.edition.clone().unwrap();
    assert_eq!(doc.pages.len(), 30);
    let mut notes = Review::default();
    let mut view = View::Split;
    let mut zoom = Zoom::Scale(1.);
    let mut now = 0.;
    let mut misses = vec![];
    for (sheet, line, token) in [
        (1, 36, "complementary"),
        (1, 36, "appear-"),
        (1, 36, "ance,"),
        (2, 46, "speckle"),
        (3, 60, "boundary"),
        (4, 66, "reduce"),
        (4, 68, "routing,"),
        (5, 90, "unified"),
        (6, 110, "concentrated"),
        (7, 114, "proposed"),
        (7, 120, "decoder."),
        (7, 126, "rather"),
        (8, 132, "feature"),
        (8, 142, "dedicated"),
        (9, 152, "particularly"),
        (10, 185, "irregular"),
        (10, 189, "simply"),
        (11, 189, "should"),
        (11, 191, "module,"),
        (12, 213, "predictor"),
        (12, 219, "output"),
        (13, 225, "characterize"),
        (14, 259, "supervision"),
        (15, 274, "predicted"),
        (16, 290, "smaller"),
        (17, 318, "measure"),
        (18, 324, "arises"),
        (19, 364, "among"),
        (19, 366, "similarly"),
        (20, 399, "presence"),
        (21, 426, "improving"),
        (21, 433, "Quantitative"),
        (22, 443, "significance"),
        (23, 494, "analysis"),
        (24, 522, "inter-expert"),
        (25, 577, "robustness"),
        (26, 588, "consistent"),
        (27, 595, "weights,"),
        (28, 603, "nature"),
        (28, 605, "indicating"),
        (29, 607, "coherent"),
        (30, 613, "prediction."),
    ] {
        let n = sheet - 1;
        let page = &doc.pages[n];
        let w = page
            .words
            .iter()
            .find(|w| w.text == token)
            .unwrap_or_else(|| panic!("missing {token} on {sheet}"));
        let span = crate::typeset::mapping::line_range(&e.base, line).unwrap();
        let offset = span.start
            + e.base[span.clone()]
                .find(match token {
                    "output" => "output of the",
                    "appear-" => "appearance",
                    _ => token,
                })
                .unwrap();
        e.reveal_page(n, None)?;
        wait_for_proof(&ctx, &mut e)?;
        let [l, t, _, b] = w.bounds;
        let pos = egui::pos2(l + 1., (t + b) / 2.);
        let mut caret = None;
        for frame in 0..6 {
            now += if frame == 0 { 1. } else { 0.025 };
            let mut events = vec![Event::PointerMoved(pos)];
            if frame == 2 || frame == 3 {
                events.push(Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: frame == 2,
                    modifiers: Default::default(),
                });
            }
            if frame == 5 && caret.is_some() {
                events.push(Event::Text("Q".into()));
            }
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, page.size.into())),
                    time: Some(now),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new())
                        .show(ctx, |ui| {
                            *ui.visuals_mut() = egui::Visuals::light();
                            page_view(ui, &mut e, &mut zoom, &mut view, None, &mut notes).unwrap();
                        });
                },
            );
            if frame == 4 {
                caret = out.platform_output.ime.map(|m| m.cursor_rect.center());
            }
        }
        let mut expected = e.base.clone();
        expected.insert(offset, 'Q');
        if !caret.is_some_and(|c| c.distance(pos) < 3.) || expected != e.draft {
            misses.push((sheet, token, caret, pos));
        }
        if line == 68 {
            assert!(e.block.is_none(), "typing replaced the entire paragraph");
        }
        // Discard the test keystroke before ticking the autosave loop.
        e.draft.clone_from(&e.base);
        e.block = None;
        e.inline = None;
        e.pending = false;
        e.jump = None;
    }
    assert_eq!(std::fs::read_to_string(path)?, e.base);
    assert!(misses.is_empty(), "{misses:?}");
    Ok(())
}

#[test]
#[ignore]
fn proof_links_and_drag_copy() -> Result<()> {
    use crate::typeset::links::Target;
    use egui::{CursorIcon, OutputCommand};
    let (ctx, mut e, path) = sample()?;
    let doc = e.edition.clone().unwrap();
    let expected = e.base.lines().nth(67).unwrap().to_owned();
    let links = doc.links();
    assert_eq!(links.len(), 30);
    let mut notes = Review::default();
    let mut zoom = Zoom::Scale(1.);
    let mut view = View::Split;
    let mut now = 0.;
    for n in [0, 3, 6, 17, 4] {
        e.reveal_page(n, None)?;
        wait_for_proof(&ctx, &mut e)?;
        let page = &doc.pages[n];
        let mut size = vec2(page.size[0], page.size[1]);
        if n == 0 {
            size.y *= 2.;
        }
        let mut frame = |pos: Pos2, pressed: Option<bool>, copy: bool| {
            now += 0.05;
            let mut events = vec![Event::PointerMoved(pos)];
            if let Some(pressed) = pressed {
                events.push(Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                });
            }
            if copy {
                events.push(Event::Copy);
            }
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    events,
                    time: Some(now),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new())
                        .show(ctx, |ui| {
                            *ui.visuals_mut() = egui::Visuals::light();
                            page_view(ui, &mut e, &mut zoom, &mut view, None, &mut notes).unwrap();
                        });
                },
            )
            .platform_output
        };
        if n == 0 {
            let start = page.words.last().unwrap().bounds;
            let stop = doc.pages[1].words.first().unwrap().bounds;
            let a = egui::pos2(start[0] + 0.1, (start[1] + start[3]) / 2.);
            let b = egui::pos2(stop[2] - 0.1, page.size[1] + 2. + (stop[1] + stop[3]) / 2.);
            frame(a, None, false);
            frame(a, Some(true), false);
            frame(b, None, false);
            frame(b, Some(false), false);
            let out = frame(b, None, true);
            let text = out
                .commands
                .iter()
                .find_map(|cmd| {
                    if let OutputCommand::CopyText(s) = cmd {
                        Some(s)
                    } else {
                        None
                    }
                })
                .expect("cross-page copy");
            assert!(text.ends_with("\nspeckle"), "{text}");
            assert!(e.inline.is_none() && e.jump.is_none());
            continue;
        }
        if n == 3 {
            let a = page
                .words
                .iter()
                .find(|w| w.text == "However," && w.bounds[1] > 235.)
                .unwrap()
                .bounds;
            let b = page
                .words
                .iter()
                .find(|w| w.text == "patterns." && w.bounds[1] > 320.)
                .unwrap()
                .bounds;
            let a = egui::pos2(a[0] + 0.1, (a[1] + a[3]) / 2.);
            let b = egui::pos2(b[2] - 0.1, (b[1] + b[3]) / 2.);
            frame(a, None, false);
            // Start a drag on a previously opened transparent editor too.
            frame(a, Some(true), false);
            frame(a, Some(false), false);
            frame(a, None, false);
            for (from, to) in [(a, b), (b, a)] {
                frame(from, None, false);
                frame(from, Some(true), false);
                frame(to, None, false);
                frame(to, Some(false), false);
                let out = frame(to, None, true);
                let text = out
                    .commands
                    .iter()
                    .find_map(|cmd| {
                        if let OutputCommand::CopyText(s) = cmd {
                            Some(s)
                        } else {
                            None
                        }
                    })
                    .expect("clipboard");
                assert_eq!(
                    text.split_whitespace().collect::<Vec<_>>().join(" "),
                    expected
                );
            }
            assert!(e.inline.is_none() && e.jump.is_none());
            continue;
        }
        let link = links[n]
            .iter()
            .find(|l| match &l.target {
                Target::Page(p, _) => (n == 6 && *p == 6) || (n == 17 && *p == 18),
                Target::Url(s) => n == 4 && s.contains("kaggle.com"),
            })
            .unwrap_or_else(|| panic!("missing link page {}", n + 1));
        let [l, t, r, b] = link.bounds;
        let pos = egui::pos2((l + r) * 0.5, (t + b) * 0.5);
        assert!(
            page.words.iter().any(|w| {
                let [x, y, right, bottom] = w.bounds;
                (x..=right).contains(&pos.x)
                    && (y..=bottom).contains(&pos.y)
                    && (w.text.starts_with('1') || w.text.contains("kaggle"))
            }),
            "link misses PDF text on page {} at {pos:?}",
            n + 1
        );
        frame(pos, None, false);
        assert_eq!(
            frame(pos, None, false).cursor_icon,
            CursorIcon::PointingHand,
            "page {} at {pos:?}",
            n + 1
        );
        frame(pos, Some(true), false);
        let out = frame(pos, Some(false), false);
        match &link.target {
            Target::Page(p, xy) => {
                assert_eq!(e.reading_page, *p);
                let (_, b, _) = e.highlight.unwrap();
                assert_eq!(b[..2], xy[..]);
                assert!(e.scroll_to_page);
                e.back_to_reading()?;
                assert_eq!(e.reading_page, n);
                assert!(e.paper_back.is_empty());
            }
            Target::Url(s) => assert!(
                out.commands
                    .iter()
                    .any(|cmd| matches!(cmd,OutputCommand::OpenUrl(url) if &url.url==s))
            ),
        }
        assert!(e.inline.is_none() && e.jump.is_none());
    }
    assert_eq!(std::fs::read_to_string(path)?, e.base);
    Ok(())
}

#[test]
#[ignore]
fn edit_selected_paragraph() -> Result<()> {
    let (ctx, mut e, path) = sample()?;
    let doc = e.edition.clone().unwrap();
    let mut notes = Review::default();
    let mut view = View::Split;
    let mut zoom = Zoom::Scale(1.);
    let page = &doc.pages[3];
    let pos = |text: &str, last: bool| {
        let [x, y, r, b] = page
            .words
            .iter()
            .find(|w| w.text == text && w.bounds[1] > 235.)
            .unwrap()
            .bounds;
        egui::pos2(if last { r - 0.1 } else { x + 0.1 }, (y + b) * 0.5)
    };
    let a = pos("However,", false);
    let b = pos("patterns.", true);
    e.reveal_page(3, None)?;
    wait_for_proof(&ctx, &mut e)?;
    let mut now = 0.;
    let mut frame = |e: &mut Editor, events: Vec<Event>| {
        now += 0.05;
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, page.size.into())),
                events,
                time: Some(now),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new())
                    .show(ctx, |ui| {
                        *ui.visuals_mut() = egui::Visuals::light();
                        page_view(ui, e, &mut zoom, &mut view, None, &mut notes).unwrap();
                    });
            },
        )
    };
    let click = |pos, pressed| Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: Default::default(),
    };
    frame(&mut e, vec![]);
    e.sync_source = true;
    frame(&mut e, vec![]);
    assert!(e.jump.take().is_some());
    let segment = e.base.lines().nth(67).unwrap().to_owned();
    for (event, expected) in [
        (
            Event::Key {
                key: egui::Key::Delete,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
                physical_key: None,
            },
            "",
        ),
        (Event::Cut, ""),
        (
            Event::Paste("first 50% & 中文\r\nsecond\n\nthird".into()),
            "first 50\\% \\& 中文\n\nsecond\n\nthird",
        ),
        (Event::Text("First".into()), "First second\n\nthird"),
    ] {
        frame(&mut e, vec![Event::PointerMoved(b)]);
        frame(&mut e, vec![click(b, true)]);
        frame(&mut e, vec![Event::PointerMoved(a)]);
        frame(&mut e, vec![click(a, false)]);
        assert!(e.paper_selection.is_some());
        let typing = matches!(event, Event::Text(_));
        frame(&mut e, vec![event]);
        if typing {
            frame(&mut e, vec![Event::Text(" second".into())]);
            frame(&mut e, vec![Event::Paste("\rthird".into())]);
        }
        let want = e.base.replacen(&segment, expected, 1);
        assert!(
            e.draft == want,
            "replacement failed {:?}",
            e.draft.lines().nth(67)
        );
        assert!(e.paper_selection.is_none() && e.jump.is_none());
        e.draft.clone_from(&e.base);
        e.pending = false;
        e.paper_splice = false;
    }
    assert_eq!(std::fs::read_to_string(path)?, e.base);
    Ok(())
}
