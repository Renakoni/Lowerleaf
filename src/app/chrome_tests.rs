use super::{App, editing::View, groups::Groups};
use eframe::egui::{self, Context, Event, Key, Modifiers, Pos2, Rect, pos2, vec2};
use std::path::Path;

fn input(width: f32, events: Vec<Event>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 550.))),
        events,
        ..Default::default()
    }
}
fn press(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: Modifiers::NONE,
    }
}
fn key(key: Key, modifiers: Modifiers) -> Vec<Event> {
    [true, false]
        .map(|pressed| Event::Key {
            key,
            modifiers,
            pressed,
            physical_key: None,
            repeat: false,
        })
        .to_vec()
}

#[test]
#[ignore = "changes application language and saves preferences; use an isolated profile"]
fn language_switch_applies_on_confirm_and_survives_relaunch() -> anyhow::Result<()> {
    use super::{Preferences, menus::Command};
    use crate::i18n::Language;
    let ctx = Context::default();
    super::theme::configure(&ctx);
    let mut app = App::with_preferences(None, Preferences::default())(&ctx);
    let original = app.editor.as_ref().unwrap().draft.clone();
    let draw = |app: &mut App, events| {
        let mut raw = input(740., events);
        raw.screen_rect.as_mut().unwrap().max.y = 480.;
        let out = ctx.run(raw, |ctx| {
            app.begin(ctx);
            app.header(ctx);
            app.dialogs(ctx);
        });
        out.shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) => {
                    Some((t.galley.text().to_owned(), t.visual_bounding_rect()))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let click = |app: &mut App, name: &str| {
        draw(app, vec![]);
        let labels = draw(app, vec![]);
        let rect = labels
            .iter()
            .find(|(s, _)| s == name)
            .unwrap_or_else(|| panic!("missing {name} in {labels:?}"))
            .1;
        assert!(
            rect.bottom() <= 480. && rect.top() >= 0.,
            "{name}: {rect:?}"
        );
        let p = rect.center();
        draw(
            app,
            vec![Event::PointerMoved(p), press(p, true), press(p, false)],
        );
    };
    app.run(Command::Settings, &ctx)?;
    click(&mut app, "English");
    click(&mut app, "取消");
    assert_eq!(app.prefs.language, Language::Chinese);
    app.run(Command::Settings, &ctx)?;
    click(&mut app, "English");
    click(&mut app, "Apply");
    assert_eq!(app.prefs.language, Language::English);
    assert_eq!(app.editor.as_ref().unwrap().draft, original);
    let mut app = App::start(&ctx, None);
    assert_eq!(app.prefs.language, Language::English);
    use crate::project::draft::Template;
    assert_eq!(app.editor.as_ref().unwrap().draft, original);
    assert!(Template::Article.source().contains("Article title"));
    assert!(Template::Notes.source().contains("Research notes"));
    assert!(Template::Typst.source().contains("lang: \"en\""));
    let labels = draw(&mut app, vec![]);
    let label = |name: &str| labels.iter().find(|(s, _)| s == name).unwrap().1;
    assert!(label("Help").right() < label("Source").left());
    draw(&mut app, key(Key::F, Modifiers::ALT));
    assert!(
        draw(&mut app, vec![])
            .iter()
            .any(|(s, _)| s == "Open file…")
    );
    draw(&mut app, key(Key::Escape, Modifiers::NONE));
    app.run(Command::Settings, &ctx)?;
    click(&mut app, "简体中文");
    click(&mut app, "应用设置");
    assert_eq!(Preferences::load().language, Language::Chinese);
    assert!(Template::Article.source().contains("文章标题"));
    Ok(())
}

#[test]
#[cfg(target_os = "linux")]
fn candidates_track_the_caret_in_a_multiline_editor() {
    let ctx = Context::default();
    super::theme::configure(&ctx);
    let mut app = App::with_preferences(None, Default::default())(&ctx);
    let mut frame = eframe::Frame::_new_kittest();
    let mut draw = |events| {
        ctx.run(input(1024., events), |ctx| {
            eframe::App::update(&mut app, ctx, &mut frame)
        })
        .platform_output
        .ime
        .unwrap()
    };
    let first = draw(vec![]);
    let next = draw(vec![Event::Text("第一行\n第二行".into())]);
    assert_eq!(next.rect, next.cursor_rect);
    assert!(next.rect.top() > first.rect.top());
}

#[test]
#[cfg(target_os = "linux")]
fn idle_caret_stops_repainting_and_resumes_on_input() {
    let ctx = Context::default();
    let mut text = String::new();
    let mut draw = |time, events| {
        let mut raw = input(1024., events);
        raw.time = Some(time);
        let predicted = raw.predicted_dt;
        let out = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                super::writing::widget(
                    ui,
                    &mut text,
                    egui::Id::new("caret"),
                    super::writing::WidgetLayout::Paper(egui::FontId::default()),
                    time == 0.,
                    None,
                    true,
                );
                assert_eq!(ui.input(|i| i.predicted_dt), predicted);
            });
        });
        out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
    };
    draw(0., vec![]);
    draw(0.1, vec![]);
    assert_eq!(draw(11., vec![]), std::time::Duration::MAX);
    draw(12., vec![Event::Text("A".into())]);
    draw(12.1, vec![]);
    assert_eq!(draw(12.25, vec![]), std::time::Duration::from_millis(250));
    assert_eq!(text, "A");
}

#[test]
fn menu_switches_only_after_opening() {
    let ctx = Context::default();
    super::theme::configure(&ctx);
    let mut app = App::start(&ctx, None);
    let mut draw = |events| {
        let output = ctx.run(input(740., events), |ctx| app.header(ctx));
        output
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) => {
                    Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let titles = draw(vec![]);
    let at = |name: &str| {
        titles
            .iter()
            .find(|(s, _)| s == name)
            .unwrap_or_else(|| panic!("{titles:?}"))
            .1
    };
    let file = at("文件(F)");
    let edit = at("编辑(E)");
    assert!(at("帮助(H)").x < at("源码").x && at("排版").x < 740.);
    draw(vec![Event::PointerMoved(file)]);
    assert!(!egui::Popup::is_any_open(&ctx));
    draw(vec![press(file, true), press(file, false)]);
    assert!(draw(vec![]).iter().any(|(s, _)| s == "打开文件…"));
    for (pos, want, other) in [(edit, "撤销", "打开文件…"), (file, "打开文件…", "撤销")]
    {
        draw(vec![Event::PointerMoved(pos)]);
        let labels = draw(vec![]);
        assert!(
            labels.iter().any(|(s, _)| s == want) && !labels.iter().any(|(s, _)| s == other),
            "{labels:?}"
        );
    }
    draw(key(Key::Escape, Modifiers::NONE));
    draw(vec![Event::PointerMoved(edit)]);
    assert!(!egui::Popup::is_any_open(&ctx));
    draw(key(Key::F, Modifiers::ALT.plus(Modifiers::SHIFT)));
    assert!(!egui::Popup::is_any_open(&ctx));
    draw(key(Key::F, Modifiers::ALT));
    assert!(draw(vec![]).iter().any(|(s, _)| s == "打开文件…"));
    draw(vec![Event::PointerMoved(file)]);
    draw(vec![press(file, true), press(file, false)]);
    assert!(!egui::Popup::is_any_open(&ctx));
    draw(key(Key::E, Modifiers::ALT));
    assert!(draw(vec![]).iter().any(|(s, _)| s == "撤销"));
    let outside = pos2(680., 310.);
    draw(vec![
        Event::PointerMoved(outside),
        press(outside, true),
        press(outside, false),
    ]);
    assert!(!egui::Popup::is_any_open(&ctx));
}

#[test]
fn tab_strip_single_tooltip_and_fixed_top_handle() {
    let ctx = Context::default();
    let mut group = Groups::default();
    let first = Path::new("a.tex");
    let long = "elsarticle-template-num-names.tex";
    group.preset(View::Split, first, first);
    group.open(Path::new(long));
    group.open(Path::new("elsarticle-template-harv.tex"));
    group.open(first);
    let mut time = 0.;
    let mut draw = |events| {
        time += 0.1;
        let mut raw = input(370., events);
        raw.time = Some(time);
        ctx.run(raw, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    group.strip(ui, 0, 0.);
                });
        })
        .shapes
    };
    draw(vec![]);
    draw(vec![Event::PointerMoved(pos2(153., 19.))]);
    for _ in 0..10 {
        draw(vec![]);
    }
    let shapes = draw(vec![]);
    let tips = shapes
        .iter()
        .filter(|s| matches!(&s.shape,egui::Shape::Text(t) if t.pos.y>30. && t.galley.text()==long))
        .count();
    assert_eq!(tips, 1);
    let handle = |shapes: &[egui::epaint::ClippedShape]| {
        shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.rect.top() <= 4. && r.rect.height() == 3. => Some(r.rect),
                _ => None,
            })
            .expect("top handle")
    };
    let bar = handle(&shapes);
    let pos = bar.center();
    let hover = draw(vec![Event::PointerMoved(pos)]);
    assert_eq!(bar, handle(&hover));
    draw(vec![press(pos, true)]);
    let drag = draw(vec![Event::PointerMoved(pos + vec2(40., 0.))]);
    assert!(handle(&drag).left() > bar.left());
    assert_eq!(handle(&drag).height(), bar.height());
    let end = pos + vec2(40., 0.);
    draw(vec![press(end, false)]);
    draw(vec![
        Event::PointerMoved(pos2(150., 18.)),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0., 1.),
            modifiers: Modifiers::NONE,
        },
    ]);
    let scrolled = draw(vec![]);
    assert!(handle(&scrolled).left() < handle(&drag).left());
    assert_eq!(handle(&scrolled).height(), bar.height());
}

#[test]
fn navigation_panel_keeps_a_single_boundary_when_the_explorer_toggles() {
    use super::theme::{self, NAVIGATION, PANEL_RADIUS, RAIL_WIDTH};

    let ctx = Context::default();
    theme::configure(&ctx);
    let mut app = App::start(&ctx, None);
    app.run(super::menus::Command::View(View::Split), &ctx)
        .unwrap();
    for expanded in [true, false, true] {
        app.prefs.sidebar = expanded;
        let output = ctx.run(input(1200., vec![]), |ctx| {
            app.activity_bar(ctx);
            app.document_panes(ctx, true);
        });
        let panels = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == NAVIGATION => Some(r),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(panels.len(), if expanded { 2 } else { 1 });
        let rail = panels[0];
        assert_eq!(rail.rect.width(), RAIL_WIDTH);
        assert_eq!(rail.corner_radius.nw, PANEL_RADIUS);
        assert_eq!(panels.last().unwrap().corner_radius.ne, PANEL_RADIUS);
        if expanded {
            assert_eq!(rail.rect.right(), panels[1].rect.left());
            assert_eq!(rail.corner_radius.ne, 0);
            assert_eq!(panels[1].corner_radius.nw, 0);
        }
    }
}
