use super::*;
use crate::app::{App, editing::View, groups::Action, menus::Command};
use egui::Rect;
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
fn decode_images_and_refuse_binary_text() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let stop = AtomicBool::new(false);
    let open = |file: &str| load::open(&root, Path::new(file), None, false, 4096, &stop);
    for name in [
        "photo.jpg",
        "plot.PNG",
        "sample.tiff",
        "test.gif",
        "test.webp",
        "img.bmp",
        "test.ico",
    ] {
        if name.ends_with(".ico") {
            image::RgbaImage::new(16, 8).save(root.join(name))?;
        } else {
            image::RgbImage::new(16, 8).save(root.join(name))?;
        }
        let Document::Graphic(g) = open(name)? else {
            panic!()
        };
        assert_eq!(g.sizes, [vec2(16., 8.)]);
    }
    fs::write(root.join("bad.png"), b"broken")?;
    assert!(open("bad.png").is_err());
    fs::write(root.join("data.yaml"), "value: 42")?;
    assert!(matches!(open("data.yaml")?,Document::Text(s) if s.text=="value: 42"));
    for name in ["bad.dat", "font.ttf", "unknown.bin"] {
        fs::write(root.join(name), b"\0\0")?;
        assert_eq!(
            open(name).err().unwrap().to_string(),
            Text::Unsupported.get()
        );
    }
    fs::write(root.join("chart.eps"), "invalid")?;
    assert!(matches!(open("chart.eps")?, Document::ConvertEps));
    Ok(())
}

#[test]
fn browser_and_export_keep_artwork_out_of_compile_inputs() -> Result<()> {
    use crate::project::{Inputs, draft::export_project, files};
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?.join("src");
    fs::create_dir_all(root.join("plots"))?;
    let main = Path::new("main.tex");
    fs::write(root.join(main), "hello")?;
    for name in [
        "00README.json",
        "plots/data.JSON",
        "plots/plot.svg.pdf",
        "plots/A.tif",
        "main.pdf",
        "main.aux",
        "plots/script.py",
        "plots/other.bin",
    ] {
        fs::write(root.join(name), "{}")?;
    }
    fs::write(root.join("binary.dat"), b"x\0y")?;
    let inputs = Inputs::read(&root, main)?;
    assert!(inputs.texts.contains_key(Path::new("00README.json")));
    assert!(inputs.texts.contains_key(Path::new("plots/data.JSON")));
    assert!(!inputs.texts.contains_key(Path::new("binary.dat")));
    assert!(inputs.has_asset(Path::new("plots/plot.svg.pdf")));
    let extra = files::extra(&root, main, &inputs)?;
    assert_eq!(
        extra,
        ["plots/A.tif", "plots/other.bin", "plots/script.py"].map(PathBuf::from)
    );
    let zip = tmp.path().join("export.zip");
    export_project(&root, main, &zip, true)?;
    let mut bundle = zip::ZipArchive::new(fs::File::open(zip)?)?;
    for name in ["plots/data.JSON", "plots/plot.svg.pdf", "plots/A.tif"] {
        assert_eq!(std::io::read_to_string(bundle.by_name(name)?)?, "{}");
    }
    for name in ["main.pdf", "main.aux", "plots/script.py", "plots/other.bin"] {
        assert!(bundle.by_name(name).is_err());
    }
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

#[test]
#[ignore = "requires Poppler and a project with grabs.pdf"]
fn preview_sample_pdf() -> Result<()> {
    let root = PathBuf::from(std::env::var_os("LOWERLEAF_SAMPLE").unwrap()).canonicalize()?;
    let stop = AtomicBool::new(false);
    let Document::Graphic(g) = load::open(&root, Path::new("grabs.pdf"), None, false, 4096, &stop)?
    else {
        panic!()
    };
    assert_eq!(g.sizes.len(), 1);
    assert_eq!(g.source.render(0, 1200, &stop)?.size, [1200, 720]);
    Ok(())
}

#[test]
fn rotated_multipage_pdf_uses_each_pages_size() -> Result<()> {
    use lopdf::{Document as Pdf, dictionary};
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let name = Path::new("示例 figure.svg.pdf");
    let mut pdf = Pdf::with_version("1.5");
    let pages = pdf.new_object_id();
    let mut kids = Vec::new();
    for rotation in [0, 90] {
        let page = pdf.add_object(dictionary! {
            "Type"=>"Page", "Parent"=>pages,"Resources"=>dictionary!{},
            "MediaBox"=>vec![0.into(),0.into(),200.into(),300.into()],
            "Rotate"=>rotation
        });
        kids.push(page.into());
    }
    pdf.set_object(pages, dictionary! {"Type"=>"Pages","Count"=>2,"Kids"=>kids});
    let catalog = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    pdf.trailer.set("Root", catalog);
    pdf.save(root.join(name))?;
    let stop = AtomicBool::new(false);
    let Document::Graphic(g) = load::open(&root, name, None, false, 4096, &stop)? else {
        panic!()
    };
    assert_eq!(g.sizes, [vec2(200., 300.), vec2(300., 200.)]);
    assert_eq!(g.source.render(1, 600, &stop)?.size, [600, 400]);
    Ok(())
}

#[test]
#[ignore = "requires TeX Live mwe, Ghostscript and Poppler"]
fn eps_conversion_stays_in_private_directory() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let name = Path::new("test.eps");
    let path = crate::platform::command("kpsewhich")
        .arg("example-image.eps")
        .output()?;
    fs::copy(String::from_utf8(path.stdout)?.trim(), root.join(name))?;
    let stop = AtomicBool::new(false);
    let Document::Graphic(g) = load::open(&root, name, None, true, 4096, &stop)? else {
        panic!()
    };
    assert_eq!(g.sizes.len(), 1);
    assert!(g.source.render(0, 600, &stop)?.size.contains(&600));
    assert_eq!(root.read_dir()?.count(), 1);
    Ok(())
}
