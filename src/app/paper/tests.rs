use super::*;
use egui::{Event, Pos2, Rect, vec2};
use std::time::{Duration, Instant};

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
    // A short paste should keep its caret for the next paste and allow
    // independent undo, even before the page has been typeset again.
    let undo = || Event::Key {
        key: egui::Key::Z,
        modifiers: egui::Modifiers::COMMAND,
        pressed: true,
        repeat: false,
        physical_key: None,
    };
    draw(&mut app, vec![Event::Paste("50% ".into())]);
    draw(&mut app, vec![Event::Paste("& ".into())]);
    assert!(
        app.editor
            .as_ref()
            .unwrap()
            .draft
            .contains("50\\% \\& marker")
    );
    draw(&mut app, vec![undo()]);
    assert!(app.editor.as_ref().unwrap().draft.contains("50\\% marker"));
    draw(&mut app, vec![undo()]);
    assert_eq!(app.editor.as_ref().unwrap().draft, original);
    assert!(app.editor.as_ref().unwrap().inline.is_some());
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
    draw(&mut app, vec![undo()]);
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
