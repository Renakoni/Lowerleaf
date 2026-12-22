use super::*;
use crate::app::{App, editing::View, groups::Action, menus::Command};
use egui::{Color32, Rect};
use std::fs;

#[test]
fn svg_scales_and_skips_external_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let name = Path::new("示意图.SVG");
    let xml = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
        <rect width="20" height="20" fill="red"/>
        <image href="file:///missing.jpg" width="40" height="20"/>
    </svg>"#;
    fs::write(dir.path().join(name), xml)?;
    let stop = AtomicBool::new(false);
    let Document::Graphic(g) =
        load::open(&dir.path().canonicalize()?, name, None, false, 4096, &stop)?
    else {
        panic!()
    };
    assert_eq!(g.sizes, [vec2(40., 20.)]);
    assert!(!g.note.is_empty());
    let out = g.source.render(0, 400, &stop)?;
    assert_eq!(out.size, [400, 200]);
    assert_eq!(out[(100, 100)], Color32::RED);
    assert_eq!(out[(350, 100)], Color32::TRANSPARENT);
    assert!(matches!(g.source, Source::Svg(_, s) if s.text == xml));
    Ok(())
}

#[test]
fn resource_tab_preserves_draft_and_ignores_stale_results() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let main = tmp.path().join("main.tex");
    fs::write(&main, "before")?;
    fs::write(tmp.path().join("font.ttf"), b"\0")?;
    let png = Path::new("example.png");
    image::RgbImage::new(64, 40).save(tmp.path().join(png))?;
    let ctx = egui::Context::default();
    let mut app = App::start(&ctx, None);
    let mut editor = Editor::open(&main, &ctx)?;
    editor.inputs = Some(Arc::new(editor.current_inputs()?));
    editor.draft.push_str(" unsaved");
    app.install(editor, View::Split);
    app.prefs.sidebar = true;
    let draw = |app: &mut App, events| {
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1100., 700.))),
                events,
                ..Default::default()
            },
            |ctx| app.document_panes(ctx, true),
        );
        assert!(app.message.is_none(), "{:?}", app.message);
        output
            .shapes
            .into_iter()
            .filter_map(|shape| {
                if let egui::Shape::Text(t) = shape.shape {
                    Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    };
    let wait = |app: &mut App, path: &Path| {
        let start = Instant::now();
        loop {
            draw(app, vec![]);
            if app.resources.tabs[path].pending.is_none() {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(8));
        }
    };
    draw(&mut app, vec![]);
    let rows = draw(&mut app, vec![]);
    let pos = rows.iter().find(|(s, _)| s == "example.png").unwrap().1;
    draw(&mut app, vec![egui::Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        draw(
            &mut app,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            }],
        );
    }
    assert_eq!(app.groups.resource.as_deref(), Some(png));
    assert!(!app.nav.modal_open());
    let font = Path::new("font.ttf");
    app.nav.requested = Some(Tab::Resource(font.to_owned()));
    wait(&mut app, font);
    assert_eq!(
        app.resources.tabs[font].error.as_deref(),
        Some(Text::Unsupported.get())
    );
    let labels = draw(&mut app, vec![]);
    assert!(labels.iter().any(|(s, _)| s == Text::Unsupported.get()));
    assert!(
        !labels
            .iter()
            .any(|(s, _)| matches!(s.as_str(), "仍然打开" | "在文件夹中显示"))
    );
    assert_eq!(app.groups.panes[1].active, Tab::Proof("main.tex".into()));
    assert!(!app.enabled(Command::Text(egui::Key::Z)));
    assert!(!app.enabled(Command::Replace));
    draw(
        &mut app,
        vec![
            egui::Event::Paste("wrong".into()),
            egui::Event::Text("wrong".into()),
        ],
    );
    app.change_tabs(Action::Select(Tab::Resource(png.into())))?;
    wait(&mut app, png);
    assert_eq!(
        app.resources.tabs[png].canvas.textures[&0].1.size(),
        [64, 40]
    );
    image::RgbImage::new(120, 80).save(tmp.path().join(png))?;
    app.resources.tabs.get_mut(png).unwrap().checked = None;
    wait(&mut app, png);
    assert_eq!(
        app.resources.tabs[png].canvas.textures[&0].1.size(),
        [120, 80]
    );
    app.change_tabs(Action::Close(Tab::Resource(png.into())))?;
    app.change_tabs(Action::Select(Tab::File("main.tex".into())))?;
    let e = app.editor.as_ref().unwrap();
    assert_eq!(e.file, Path::new("main.tex"));
    assert_eq!(e.draft, "before unsaved");
    assert_eq!(fs::read_to_string(main)?, "before");
    Ok(())
}
