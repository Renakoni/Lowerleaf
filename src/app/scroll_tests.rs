use super::{App, editing::editing_id, typst_tests::wait};
use eframe::{
    App as _,
    egui::{self, Event, MouseWheelUnit, Rect, pos2, vec2},
};
use std::fs;

// Measure rendered positions, including the scroll area's smoothing and page anchoring.
#[test]
#[ignore = "requires TeX Live, Poppler and the packaged Typst engine"]
fn document_wheel_moves_only_the_hovered_pane() -> anyhow::Result<()> {
    #[cfg(windows)]
    let distance = crate::platform::windows::wheel_lines() as f32 * 100. / 3.;
    #[cfg(not(windows))]
    let distance = 100_f32;
    for typst in [true, false] {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join(if typst { "main.typ" } else { "main.tex" });
        let lines = "A short test paragraph.\n\n".repeat(100);
        let source = if typst {
            lines
        } else {
            format!("\\documentclass{{article}}\n\\begin{{document}}\n{lines}\\end{{document}}\n")
        };
        fs::write(&file, source)?;
        let ctx = egui::Context::default();
        let mut app = App::start(&ctx, Some(file));
        app.prefs = Default::default();
        app.zoom = super::Zoom::Scale(1.2);
        wait(&mut app, &ctx, |e| {
            !e.pending
                && e.pages() > 1
                && (e.typst_page(0).is_some() || e.page_texture(0).is_some())
        });
        let [left, right] = app.document_regions.map(|r| distance.min(0.9 * r.height()));
        let e = app.editor.as_ref().unwrap();
        let id = editing_id(e);
        let texture = e.typst_page(0).or_else(|| e.page_texture(0)).unwrap();
        let mut frame = |events| {
            let mut input = egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1340., 830.))),
                ..Default::default()
            };
            app.raw_input_hook(&ctx, &mut input);
            let output = ctx.run(input, |ctx| app.document_panes(ctx, true));
            let text = ctx.read_response(id).unwrap().rect.top();
            let paper = output
                .shapes
                .iter()
                .find(|s| s.shape.texture_id() == texture)
                .map(|s| s.shape.visual_bounding_rect().top())
                .expect("visible proof");
            vec2(text, paper)
        };
        let start = frame(vec![]);
        let mut wheel = |x, unit, y| {
            frame(vec![
                Event::PointerMoved(pos2(x, 300.)),
                Event::MouseWheel {
                    unit,
                    delta: vec2(0., y),
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
            for _ in 0..24 {
                frame(vec![]);
            }
            start - frame(vec![])
        };
        let source = wheel(250., MouseWheelUnit::Line, -1.);
        let both = wheel(1000., MouseWheelUnit::Line, -1.);
        let touch = wheel(1000., MouseWheelUnit::Point, -5.);
        eprintln!("typst={typst} source={source:?} both={both:?} small={touch:?}");
        assert!((source - vec2(left, 0.)).length() < 1.1);
        assert!((both - vec2(left, right)).length() < 1.1);
        assert!((touch - both - vec2(0., 5.)).length() < 1.1);
        assert!((wheel(1000., MouseWheelUnit::Line, 1.) - source - vec2(0., 5.)).length() < 1.1);
    }
    Ok(())
}

#[test]
fn document_wheel_leaves_zoom_horizontal_touch_and_other_panes_alone() {
    use egui::{Modifiers, MouseWheelUnit::*};
    let ctx = egui::Context::default();
    let area = Rect::from_min_size(pos2(100., 100.), vec2(500., 600.));
    let wheel = |unit, delta, modifiers| Event::MouseWheel {
        unit,
        delta,
        modifiers,
    };
    let vertical = vec2(0., -1.);
    let events = vec![
        Event::PointerMoved(area.center()),
        wheel(Line, vertical, Modifiers::CTRL),
        wheel(Line, vertical, Modifiers::COMMAND),
        wheel(Line, vertical, Modifiers::SHIFT),
        wheel(Line, vec2(1., 0.), Modifiers::NONE),
        wheel(Point, vec2(0., -4.5), Modifiers::NONE),
        wheel(Page, vertical, Modifiers::NONE),
        Event::PointerMoved(pos2(10., 20.)),
        wheel(Line, vertical, Modifiers::NONE),
    ];
    let mut input = egui::RawInput {
        events: events.clone(),
        ..Default::default()
    };
    super::scroll::document_wheel(&ctx, &mut input, &[area]);
    assert_eq!(input.events, events);
}
