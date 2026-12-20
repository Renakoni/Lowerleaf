use super::{
    App,
    editing::View,
    groups::{Action, Tab},
    menus::Command,
    typst_tests::wait,
};
use crate::{
    editor::Editor,
    project::{
        Inputs,
        compile_prefs::CompilePrefs,
        draft::{self, Draft},
    },
};
use anyhow::Result;
use eframe::egui::Context;
use std::{
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

fn open_tab(app: &mut App, file: &str) -> Result<()> {
    app.change_tabs(Action::Select(Tab::File(file.into())))
}

fn manual(root: &Path, files: &[&str]) -> Result<()> {
    let mut prefs = CompilePrefs::default();
    prefs
        .manual
        .extend(files.iter().map(std::path::PathBuf::from));
    prefs.save(&root.canonicalize()?)
}

#[test]
fn import_allows_ordinary_com_names_and_skips_git_metadata() -> Result<()> {
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let zip = dir.path().join("project.zip");
    let mut out = zip::ZipWriter::new(fs::File::create(&zip)?);
    for path in ["main.tex", "comp.tex", "lpta/data.csv", ".GIT/config"] {
        out.start_file(path, zip::write::SimpleFileOptions::default())?;
        out.write_all(b"data")?;
    }
    out.finish()?;
    let draft = Draft::from_archive(&zip)?;
    assert!(draft.root.join("comp.tex").is_file());
    assert!(draft.root.join("lpta/data.csv").is_file());
    assert!(!draft.root.join(".GIT").exists());
    Ok(())
}

#[test]
fn accepting_an_external_rename_replaces_the_missing_preview() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    fs::write(root.join("old.typ"), "= Before")?;
    manual(&root, &["old.typ", "new.typ"])?;
    let ctx = Context::default();
    let mut app = App::start(&ctx, None);
    app.install(Editor::open(&root, &ctx)?, View::Split);
    wait(&mut app, &ctx, |e| e.inputs.is_some());
    fs::rename(root.join("old.typ"), root.join("new.typ"))?;
    wait(&mut app, &ctx, Editor::external_pending);
    app.load_external()?;
    wait(&mut app, &ctx, |e| e.inputs.is_some());
    let e = app.editor.as_ref().unwrap();
    assert_eq!(e.main, Path::new("new.typ"));
    assert_eq!(e.file, e.main);
    assert_eq!(e.draft, "= Before");
    assert!(!e.external_pending() && !e.automatic());
    assert!(app.groups.has_proof(&e.main));
    Ok(())
}

#[test]
fn targets_folder_and_zip_open_without_a_picker() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    for path in ["b.tex", "a.tex"] {
        fs::write(
            root.join(path),
            r"\documentclass{article}\begin{document}Hello\end{document}",
        )?;
    }
    fs::write(root.join("main.typ"), "= Paper")?;
    assert_eq!(draft::choose_main(&root)?, root.join("main.typ"));
    let zip = root.join("input.zip");
    // No Lowerleaf metadata in this archive.
    {
        use std::io::Write;
        let mut out = zip::ZipWriter::new(fs::File::create(&zip)?);
        for path in ["b.tex", "a.tex", "main.typ"] {
            out.start_file(path, zip::write::SimpleFileOptions::default())?;
            out.write_all(&fs::read(root.join(path))?)?;
        }
        out.finish()?;
    }
    let project = Draft::from_archive(&zip)?;
    assert_eq!(project.entry, project.root.join("main.typ"));
    assert_eq!(
        Inputs::read(&project.root, Path::new("main.typ"))?
            .texts
            .len(),
        3
    );
    Ok(())
}

#[test]
fn targets_browse_only_and_select_a_module() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = App::start(&ctx, None);
    let root = tmp.path().canonicalize()?;
    fs::write(root.join("fig.svg"), "<svg/>")?;
    app.install(Editor::open(&root, &ctx)?, View::Split);
    wait(&mut app, &ctx, |e| e.inputs.is_some());
    let e = app.editor.as_ref().unwrap();
    assert!(!e.has_target() && !e.compiling() && e.file.as_os_str().is_empty());
    fs::write(root.join("module.typ"), "#let f = 1")?;
    manual(&root, &["module.typ"])?;
    app.install(Editor::open(&root, &ctx)?, View::Split);
    wait(&mut app, &ctx, |e| e.inputs.is_some());
    assert!(!app.editor.as_ref().unwrap().has_target());
    let e = app.editor.as_mut().unwrap();
    e.select_target(Path::new("module.typ"))?;
    assert!(e.is_typst() && !e.automatic());
    Ok(())
}

#[test]
fn targets_stay_bound_and_persist_without_touching_the_project() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    fs::write(
        root.join("paper.tex"),
        r"\documentclass{article}\input{methods}",
    )?;
    fs::write(root.join("methods.tex"), "Text")?;
    fs::write(root.join("letter.tex"), r"\documentclass{letter}")?;
    fs::write(root.join("demo.typ"), "= Title")?;
    fs::write(root.join("refs.bib"), "@misc{example}")?;
    fs::write(root.join("data.yaml"), "author: test")?;
    assert!(
        Inputs::read(&root, Path::new("paper.tex"))?
            .texts
            .contains_key(Path::new("data.yaml"))
    );
    manual(&root, &["paper.tex", "letter.tex", "demo.typ"])?;
    let ctx = Context::default();
    let mut app = App::start(&ctx, None);
    app.install(Editor::open(&root, &ctx)?, View::Split);
    wait(&mut app, &ctx, |e| e.inputs.is_some());
    assert_eq!(app.editor.as_ref().unwrap().main, Path::new("paper.tex"));
    open_tab(&mut app, "letter.tex")?;
    assert_eq!(app.editor.as_ref().unwrap().main, Path::new("paper.tex"));
    app.run(Command::Compile, &ctx)?;
    open_tab(&mut app, "demo.typ")?;
    let e = app.editor.as_mut().unwrap();
    assert_eq!(e.main, Path::new("letter.tex"));
    assert!(e.typst_source() && !e.is_typst());
    e.draft.push_str("\nAuthor");
    e.edited(true);
    app.run(Command::Compile, &ctx)?;
    let e = app.editor.as_mut().unwrap();
    assert!(e.is_typst());
    assert_eq!(fs::read_to_string(root.join("demo.typ"))?, e.draft);
    open_tab(&mut app, "refs.bib")?;
    assert!(app.editor.as_ref().unwrap().is_typst());
    open_tab(&mut app, "methods.tex")?;
    assert!(app.editor.as_ref().unwrap().is_typst());
    app.run(Command::Compile, &ctx)?;
    let e = app.editor.as_mut().unwrap();
    assert_eq!(e.main, Path::new("paper.tex"));
    let (file, text) = (e.file.clone(), e.draft.clone());
    e.select_target(Path::new("demo.typ"))?;
    assert_eq!((&e.file, &e.draft), (&file, &text));
    assert_eq!(e.tex_preamble()?, Path::new("paper.tex"));
    assert!(e.is_typst() && !e.automatic());
    assert_eq!(draft::choose_main(&root)?, root.join("demo.typ"));
    assert!(!root.join(".lowerleaf").exists());
    Ok(())
}

#[test]
#[ignore = "requires the packaged Typst engine and TeX Live"]
fn targets_manual_both_engines_cache_and_no_stale_exports() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let main = Path::new("main.typ");
    fs::write(root.join(main), "= Author")?;
    fs::write(
        root.join("letter.tex"),
        r"\documentclass{article}\begin{document}Letter\end{document}",
    )?;
    manual(&root, &["main.typ", "letter.tex"])?;
    let ctx = Context::default();
    let mut app = App::start(&ctx, None);
    app.install(Editor::open(&root, &ctx)?, View::Split);
    wait(&mut app, &ctx, |e| e.inputs.is_some());
    assert!(!app.editor.as_ref().unwrap().compiling());
    let _ = ctx.run(
        eframe::egui::RawInput {
            events: vec![eframe::egui::Event::Key {
                key: eframe::egui::Key::Enter,
                pressed: true,
                physical_key: None,
                repeat: false,
                modifiers: super::menus::CTRL,
            }],
            ..Default::default()
        },
        |ctx| app.begin(ctx),
    );
    assert!(app.editor.as_ref().unwrap().compiling());
    wait(&mut app, &ctx, |e| e.typst_page(0).is_some() && !e.pending);
    let e = app.editor.as_mut().unwrap();
    let first = e.typst.proof.as_ref().unwrap().pdf.path().to_owned();
    e.draft.push_str(&"\n#pagebreak()\nNext".repeat(5));
    e.edited(true);
    wait(&mut app, &ctx, |e| {
        !e.dirty() && e.inputs.as_ref().unwrap().texts[main] == e.draft
    });
    let start = Instant::now();
    wait(&mut app, &ctx, |_| {
        start.elapsed() > Duration::from_millis(850)
    });
    let e = app.editor.as_ref().unwrap();
    assert_eq!(e.pages(), 1);
    assert!(first.exists() && !e.compiling() && e.pending);
    assert!(!app.enabled(Command::Export));
    app.run(Command::Compile, &ctx)?;
    wait(&mut app, &ctx, |e| e.pages() == 6 && !e.pending);
    app.editor.as_mut().unwrap().reveal_page(1, None)?;
    wait(&mut app, &ctx, |e| e.typst_page(1).is_some());
    open_tab(&mut app, "letter.tex")?;
    let e = app.editor.as_ref().unwrap();
    assert!(!e.automatic() && e.pages() == 6 && e.is_typst());
    app.run(Command::Compile, &ctx)?;
    wait(&mut app, &ctx, |e| e.pages() == 1 && !e.pending);
    let old = app.editor.as_ref().unwrap().edition.clone().unwrap();
    fs::write(
        root.join("letter.tex"),
        r"\documentclass{article}\begin{document}Edited\end{document}",
    )?;
    wait(&mut app, &ctx, Editor::external_pending);
    assert!(!app.editor.as_ref().unwrap().draft.contains("Edited"));
    app.editor.as_mut().unwrap().load_external()?;
    wait(&mut app, &ctx, |e| {
        e.pending
            && e.draft.contains("Edited")
            && e.inputs.as_ref().unwrap().texts[&e.file] == e.draft
    });
    assert!(Arc::ptr_eq(
        &old,
        app.editor.as_ref().unwrap().edition.as_ref().unwrap()
    ));
    assert!(!app.enabled(Command::Export));
    open_tab(&mut app, "main.typ")?;
    assert!(!app.editor.as_ref().unwrap().is_typst());
    let typ = Tab::Proof(main.into());
    let tex = Tab::Proof("letter.tex".into());
    assert_eq!(app.groups.owner(&typ), Some(1));
    assert_eq!(app.groups.owner(&tex), Some(1));
    app.change_tabs(Action::Move(typ.clone(), 0, None))?;
    assert_eq!(app.groups.visible_proofs().count(), 2);
    // Hidden Typst previews release textures and re-rasterize on demand.
    wait(&mut app, &ctx, |e| {
        e.pages() == 6 && !e.pending && e.typst_page(1).is_some()
    });
    let e = app.editor.as_mut().unwrap();
    assert_eq!(e.reading_page, 1);
    assert!(e.typst_page(1).is_some());
    assert!(e.typst_page(5).is_none());
    e.reveal_page(5, None)?;
    wait(&mut app, &ctx, |e| e.typst_page(5).is_some());
    assert!(!app.enabled(Command::Forward));
    let e = app.editor.as_ref().unwrap();
    assert_eq!(e.typst.proof.as_ref().unwrap().serial, 0);
    e.export(&root.join("main.pdf"))?;
    app.zoom = super::preferences::Zoom::Scale(1.25);
    app.change_tabs(Action::Select(tex.clone()))?;
    wait(&mut app, &ctx, |e| e.edition.is_some() && e.pending);
    assert!(!app.enabled(Command::Export));
    assert!(Arc::ptr_eq(
        &old,
        app.editor.as_ref().unwrap().edition.as_ref().unwrap()
    ));
    app.zoom = super::preferences::Zoom::Scale(0.8);
    app.change_tabs(Action::Select(typ.clone()))?;
    wait(&mut app, &ctx, |e| {
        e.is_typst() && e.typst_page(5).is_some()
    });
    assert!(app.zoom == super::preferences::Zoom::Scale(1.25));
    assert_eq!(app.editor.as_ref().unwrap().reading_page, 5);
    app.change_tabs(Action::Move(typ.clone(), 1, None))?;
    app.run(Command::AutoCompile, &ctx)?;
    wait(&mut app, &ctx, |e| !e.pending && e.can_navigate_typst());
    app.run(Command::CleanCompile, &ctx)?;
    app.run(Command::AutoCompile, &ctx)?;
    wait(&mut app, &ctx, |e| !e.compiling() && !e.pending);
    assert!(!app.editor.as_ref().unwrap().automatic());
    open_tab(&mut app, "letter.tex")?;
    assert!(app.editor.as_ref().unwrap().is_typst());
    app.run(Command::CleanCompile, &ctx)?;
    wait(&mut app, &ctx, |e| {
        e.edition.as_ref().is_some_and(|d| !Arc::ptr_eq(d, &old)) && !e.pending
    });
    Ok(())
}

#[test]
fn targets_toolbar_shows_only_compile_options() -> Result<()> {
    use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, pos2, vec2};
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    fs::write(root.join("main.typ"), "= Manuscript")?;
    fs::write(root.join("letter.tex"), r"\documentclass{article}")?;
    manual(&root, &["main.typ", "letter.tex"])?;
    let ctx = Context::default();
    super::theme::configure(&ctx);
    let mut e = Editor::open(&root, &ctx)?;
    e.inputs = Some(Arc::new(e.current_inputs()?));
    let mut draw = |events, width| {
        let mut cmd = None;
        let out = ctx.run(
            egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(width, 510.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        cmd = super::paper::toolbar::proof_toolbar(
                            ui,
                            &mut e,
                            &mut Default::default(),
                            false,
                            false,
                        )
                        .unwrap();
                    });
            },
        );
        let labels = out
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) => {
                    Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        (cmd, labels)
    };
    let click = |pos| {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![Event::PointerMoved(pos), button(true), button(false)]
    };
    for w in [238., 340., 435., 670.] {
        let (_, labels) = draw(vec![], w);
        assert!(
            labels
                .iter()
                .all(|(s, p)| p.x < w && !s.contains("编译") && !s.contains("排版中")),
            "{labels:?}"
        );
    }
    assert!(matches!(
        draw(click(pos2(18., 12.)), 670.).0,
        Some(Command::RefreshProof)
    ));
    let draw = |events, width| {
        let mut action = None;
        let out = ctx.run(
            egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(width, 510.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        action = super::paper::compile_menu::source(ui, &e, &e.file);
                    });
            },
        );
        let labels = out
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos)),
                _ => None,
            })
            .collect::<Vec<_>>();
        (action, labels)
    };
    draw(vec![], 670.);
    assert!(matches!(
        draw(click(pos2(628., 16.)), 670.).0,
        Some(Command::Compile)
    ));
    draw(click(pos2(654., 16.)), 670.);
    let (_, labels) = draw(vec![], 670.);
    assert!(labels.iter().any(|(s, _)| s == "自动编译"), "{labels:?}");
    assert!(labels.iter().any(|(s, _)| s == "完整重编"));
    assert!(labels.iter().any(|(s, _)| s == "编译器设置…"));
    assert!(
        !labels
            .iter()
            .any(|(s, _)| matches!(s.as_str(), "letter.tex" | "搜索文稿" | "停止并转为手动"))
    );
    Ok(())
}

#[test]
fn spinner_only_blocks_the_compiling_manuscript() -> Result<()> {
    use eframe::egui::{self, Event, Pos2, pos2, vec2};
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    fs::write(
        root.join("paper.tex"),
        r"\documentclass{article}\input{chapter}",
    )?;
    fs::write(root.join("chapter.tex"), "chapter")?;
    fs::write(root.join("letter.typ"), "= Letter")?;
    let ctx = Context::default();
    let mut e = Editor::open(&root.join("paper.tex"), &ctx)?;
    e.inputs = Some(Arc::new(e.current_inputs()?));
    assert!(e.compiling());
    let click = |file: &str| {
        let pos = pos2(358., 15.);
        let pointer = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut result = None;
        for events in [
            vec![],
            vec![Event::PointerMoved(pos), pointer(true), pointer(false)],
        ] {
            let _ = ctx.run(
                egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(400., 200.))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            ui.push_id(file, |ui| {
                                result = super::paper::compile_menu::source(ui, &e, Path::new(file))
                            });
                        });
                },
            );
        }
        result
    };
    assert!(click("paper.tex").is_none());
    assert!(click("chapter.tex").is_none());
    assert!(matches!(click("letter.typ"), Some(Command::Compile)));
    Ok(())
}

#[test]
fn external_chapter_changes_do_not_overwrite_local_work_or_restart_tex() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let chapter = root.join("chapter.tex");
    let main = root.join("main.tex");
    fs::write(&main, r"\documentclass{article}\input{chapter}")?;
    fs::write(&chapter, "Before")?;
    manual(&root, &["main.tex"])?;
    let ctx = Context::default();
    let mut app = App::start(&ctx, None);
    app.install(Editor::open(&main, &ctx)?, View::Split);
    wait(&mut app, &ctx, |e| e.inputs.is_some());
    fs::write(&chapter, "Intermediate")?;
    wait(&mut app, &ctx, Editor::external_pending);
    let e = app.editor.as_mut().unwrap();
    assert!(e.set_automatic(true).is_err());
    assert!(!e.automatic(), "a rejected command changed the build mode");
    e.draft.push_str("\n% Author");
    e.edited(true);
    e.save()?;
    fs::write(&chapter, "Latest")?;
    assert!(e.external_pending() && !e.conflict);
    assert_eq!(
        e.inputs.as_ref().unwrap().texts[Path::new("chapter.tex")],
        "Before"
    );
    e.load_external()?;
    wait(&mut app, &ctx, |e| {
        e.inputs.as_ref().unwrap().texts[Path::new("chapter.tex")] == "Latest"
    });
    let e = app.editor.as_ref().unwrap();
    assert!(e.draft.ends_with("Author") && !e.compiling() && !e.automatic());
    assert_eq!(fs::read_to_string(main)?, e.draft);
    Ok(())
}

#[test]
fn external_chapter_waits_for_confirmation_in_review() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let chapter = Path::new("chapter.tex");
    let main = root.join("main.tex");
    fs::write(&main, r"\documentclass{article}\input{chapter}")?;
    fs::write(root.join(chapter), "Before")?;
    manual(&root, &["main.tex"])?;
    let ctx = Context::default();
    let mut app = App::start(&ctx, None);
    app.install(Editor::open(&main, &ctx)?, View::Split);
    wait(&mut app, &ctx, |e| e.inputs.is_some());
    app.editor.as_mut().unwrap().set_review(true)?;
    fs::write(root.join(chapter), "Outside")?;
    wait(&mut app, &ctx, Editor::external_pending);
    let e = app.editor.as_mut().unwrap();
    e.switch(chapter)?;
    assert_eq!(e.draft, "Before");
    e.set_review(false)?;
    assert_eq!(e.draft, "Before");
    assert!(e.external_pending());
    e.load_external()?;
    assert_eq!(e.draft, "Outside");
    assert!(!e.external_pending() && !e.compiling());
    Ok(())
}
