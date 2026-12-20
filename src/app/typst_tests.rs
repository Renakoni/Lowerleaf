use super::{App, menus::Command};
use crate::{
    editor::Editor,
    project::{
        Inputs,
        draft::{self, Draft, Template},
    },
};
use anyhow::Result;
use eframe::egui::{self, Context};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

pub(super) fn wait(app: &mut App, ctx: &Context, until: impl Fn(&Editor) -> bool) {
    let start = Instant::now();
    loop {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1340., 830.),
                )),
                ..Default::default()
            },
            |ctx| {
                app.editor.as_mut().unwrap().tick(ctx);
                app.document_panes(ctx, true);
            },
        );
        assert!(app.message.is_none(), "{:?}", app.message);
        let editor = app.editor.as_ref().unwrap();
        if until(editor) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(16),
            "timeout: {:?} {} pages={} pending={}",
            editor.error,
            editor.status,
            editor.pages(),
            editor.pending
        );
        std::thread::sleep(Duration::from_millis(15))
    }
}

#[test]
fn typst_template_main_and_zip_round_trip() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("journal");
    fs::create_dir_all(root.join("template"))?;
    let root = root.canonicalize()?;
    fs::write(
        root.join("typst.toml"),
        "[package]\nentrypoint='lib.typ'\n[template]\npath='./template'\nentrypoint='paper.typ'\n",
    )?;
    fs::write(root.join("lib.typ"), "#let name = [hello]")?;
    fs::write(root.join("main.typ"), "= Other")?;
    fs::write(root.join("template/paper.typ"), "= Paper")?;
    for path in ["refs.yaml", "paper.toml", "style.csl", "results.tsv"] {
        fs::write(root.join(path), "data")?;
    }
    fs::write(root.join("paper.log"), "not for export")?;
    let main = Path::new("template/paper.typ");
    assert_eq!(draft::choose_main(&root)?, root.join(main));
    let inputs = Inputs::read(&root, main)?;
    assert_eq!(inputs.texts.len(), 8);
    let zip = tmp.path().join("archive.zip");
    draft::export_project(&root, main, &zip, true)?;
    let imported = Draft::from_archive(&zip)?;
    assert_eq!(imported.entry, imported.root.join(main));
    assert!(!imported.root.join("paper.log").exists());
    assert_eq!(Inputs::read(&imported.root, main)?.texts, inputs.texts);
    Ok(())
}

#[test]
#[ignore = "requires the packaged Typst engine"]
fn typst_editor_preview_navigation_and_recovery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("论文 工程");
    fs::create_dir_all(root.join("章节"))?;
    fs::write(root.join("main.tex"), r"\documentclass{article}")?;
    let path = root.join("paper.typ");
    fs::write(&path, "= Test\n#include \"章节/one.typ\"\n")?;
    let child = Path::new("章节/one.typ");
    fs::write(root.join(child), "Hello world.")?;
    let tex = Path::new("main.tex");
    let mixed = Inputs::read(&root, tex)?;
    assert!(mixed.texts.contains_key(Path::new("paper.typ")));
    let ctx = Context::default();
    let mut app = App::start(&ctx, None);
    app.install(Editor::open(&path, &ctx)?, super::editing::View::Split);
    app.prefs.sidebar = true;
    wait(&mut app, &ctx, |e| e.typst_page(0).is_some());
    assert!(app.enabled(Command::Export));
    app.editor.as_mut().unwrap().composing = true;
    assert!(!app.enabled(Command::Export));
    assert!(!app.enabled(Command::SaveAs));
    let output = root.join("paper.pdf");
    assert!(app.editor.as_ref().unwrap().export(&output).is_err());
    assert!(!output.exists());
    app.editor.as_mut().unwrap().composing = false;
    assert!(!app.enabled(Command::ToggleReview));
    let e = app.editor.as_mut().unwrap();
    assert!(e.is_typst());
    assert_eq!(e.pages(), 1);
    e.switch(child)?;
    e.locate_typst(3)?;
    wait(&mut app, &ctx, |e| e.highlight.is_some());
    let e = app.editor.as_mut().unwrap();
    let (_, b, _) = e.highlight.take().unwrap();
    e.switch(Path::new("paper.typ"))?;
    e.hit_typst(0, [b[0] + 3., b[3] - 6.])?;
    wait(&mut app, &ctx, |e| e.file == child);
    let e = app.editor.as_mut().unwrap();
    e.draft
        .push_str("\n#pagebreak()\nA second page\n#pagebreak()\nThree\n#pagebreak()\nFour");
    e.edited(true);
    wait(&mut app, &ctx, |e| {
        e.pages() == 4 && !e.dirty() && !e.pending
    });
    let out = dir.path().join("paper.pdf");
    let e = app.editor.as_mut().unwrap();
    e.export(&out)?;
    assert_eq!(lopdf::Document::load(&out)?.get_pages().len(), 4);
    e.draft = "#let =".into();
    e.edited(true);
    wait(&mut app, &ctx, |e| {
        e.error.is_some() && !e.pending && !e.dirty()
    });
    assert!(!app.enabled(Command::Export));
    let e = app.editor.as_mut().unwrap();
    assert_eq!(e.pages(), 4);
    assert!(e.typst_page(3).is_none());
    e.reveal_page(3, None)?;
    wait(&mut app, &ctx, |e| e.typst_page(3).is_some());
    let e = app.editor.as_mut().unwrap();
    assert!(e.hit_typst(3, [80., 80.]).is_err());
    assert!(e.export(&out).is_err());
    assert_eq!(e.compile_log.entries[0].location, Some((child.into(), 1)));
    e.draft = "Fixed".into();
    e.edited(true);
    wait(&mut app, &ctx, |e| {
        e.pages() == 1 && !e.pending && !e.dirty() && e.error.is_none()
    });
    let serial = |app: &App| {
        let e = app.editor.as_ref().unwrap();
        e.typst.proof.as_ref().unwrap().serial
    };
    let before = serial(&app);
    for iteration in 0..3 {
        fs::write(
            root.join(child),
            format!("Changed {iteration}\n#pagebreak()\nPage two"),
        )?;
        wait(&mut app, &ctx, Editor::external_pending);
        let e = app.editor.as_ref().unwrap();
        assert_eq!(e.draft, "Fixed");
        assert!(!app.enabled(Command::Export) && !app.enabled(Command::Compile));
        assert!(!e.compiling() && e.export(&out).is_err());
    }
    app.editor.as_mut().unwrap().load_external()?;
    wait(&mut app, &ctx, |e| {
        e.pages() == 2
            && !e.pending
            && e.draft.starts_with("Changed 2")
            && e.typst.proof.as_ref().unwrap().inputs.texts[child] == e.draft
    });
    assert_eq!(serial(&app), before + 1);
    Ok(())
}

#[test]
#[ignore = "requires the packaged Typst engine"]
fn typst_sample_and_missing_package() -> Result<()> {
    let ctx = Context::default();
    let mut app = App::start(&ctx, None);
    app.perform(super::Next::New(Template::Typst), &ctx)?;
    wait(&mut app, &ctx, |e| e.typst_page(0).is_some());
    let e = app.editor.as_mut().unwrap();
    assert_eq!(e.main, Path::new("main.typ"));
    e.draft = "#import \"@preview/lowerleaf-missing-example:0.0.1\": *".into();
    e.edited(true);
    wait(&mut app, &ctx, |e| {
        e.typst.missing_package && e.error.is_some()
    });
    Ok(())
}

#[test]
#[ignore = "requires LOWERLEAF_TYPST_SAMPLES, sample fonts, package cache and engine"]
fn typst_journal_project_exports_recompile() -> Result<()> {
    let samples = std::path::PathBuf::from(
        std::env::var_os("LOWERLEAF_TYPST_SAMPLES").expect("set LOWERLEAF_TYPST_SAMPLES"),
    );
    for (name, entry, pages) in [
        ("中文 论文", "main.typ", 1),
        ("ieee", "journal.typ", 3),
        ("ijimai", "paper.typ", 2),
        ("nju", "thesis.typ", 19),
    ] {
        // Export from a private copy so project metadata never touches the sample.
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join(name);
        for item in walkdir::WalkDir::new(samples.join(name)) {
            let item = item?;
            let to = root.join(item.path().strip_prefix(samples.join(name))?);
            if item.file_type().is_file() {
                fs::copy(item.path(), to)?;
            } else if item.file_type().is_dir() {
                fs::create_dir_all(to)?;
            }
        }
        let zip = tmp.path().join("paper.zip");
        draft::export_project(&root.canonicalize()?, Path::new(entry), &zip, true)?;
        let draft = Draft::from_archive(&zip)?;
        let ctx = Context::default();
        let mut app = App::start(&ctx, None);
        app.install(
            Editor::from_draft(draft, &ctx)?,
            super::editing::View::Split,
        );
        wait(&mut app, &ctx, |e| {
            e.error.is_some() || e.typst_page(0).is_some()
        });
        let e = app.editor.as_mut().unwrap();
        assert_eq!(e.pages(), pages, "{name}: {:?}", e.error);
        let out = tmp.path().join("out.pdf");
        e.export(&out)?;
        assert_eq!(lopdf::Document::load(out)?.get_pages().len(), pages);
    }
    Ok(())
}

#[test]
#[ignore = "requires the packaged Typst engine"]
fn typst_superseded_layout_preserves_unseen_pages() -> Result<()> {
    use crate::typeset::{Event, Worker, typst::Update};
    let dir = tempfile::tempdir()?;
    let path = Path::new("paper.typ");
    fs::write(dir.path().join(path), "One\n#pagebreak()\nTwo")?;
    let worker = Worker::start(
        dir.path().canonicalize()?,
        path.into(),
        Context::default(),
        true,
        false,
        false,
        Default::default(),
    );
    let receive = || -> Result<Update> {
        loop {
            match worker.events.recv_timeout(Duration::from_secs(5))?.1 {
                Event::Typst(Update::Inputs(_)) => continue,
                Event::Typst(update) => return Ok(update),
                Event::Error(err, _) => anyhow::bail!(err),
                _ => unreachable!(),
            }
        }
    };
    let Update::Layout(Some(displayed), ..) = receive()? else {
        panic!("missing initial layout")
    };
    // The draft can paint several times without taking ownership of the
    // previous PDF. Reuse the acknowledged frame only while it still matches.
    let mut view = crate::typeset::typst::View {
        index: 0,
        edge: 768,
        base: None,
    };
    worker.draft(path, "First".into(), Some(view));
    let Update::Preview {
        id,
        pos: None,
        image: Some(_),
        ..
    } = receive()?
    else {
        panic!("missing draft")
    };
    view.base = Some(id);
    worker.draft(path, "First edit".into(), Some(view));
    let Update::Preview {
        pos: Some(_),
        image: Some(_),
        ..
    } = receive()?
    else {
        panic!("missing changed pixels")
    };
    worker.typst.as_ref().unwrap().page(&displayed, 1, true);
    assert!(matches!(receive()?, Update::Image(serial, 1, ..) if serial == displayed.serial));
    worker.draft(path, "Third".into(), Some(view));
    assert!(matches!(receive()?, Update::Preview { pos: None, .. }));
    // The intermediate result has reached the child but the UI skips it
    // because a newer edit has already arrived.
    worker.draft(path, "Intermediate".into(), None);
    assert!(matches!(receive()?, Update::Layout(Some(_), ..)));
    worker.draft(path, "#let =".into(), None);
    assert!(matches!(receive()?, Update::Layout(None, ..)));
    worker.typst.as_ref().unwrap().page(&displayed, 1, true);
    assert!(matches!(receive()?, Update::Image(serial, 1, ..) if serial == displayed.serial));
    Ok(())
}
