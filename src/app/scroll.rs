//! Normalize wheel notches before egui smooths them. Pixel deltas already
//! describe motion in logical points, independent of monitor scale.
use eframe::egui::{self, Context, Event, MouseWheelUnit, RawInput, Rect};

pub(super) fn document_wheel(ctx: &Context, raw: &mut RawInput, regions: &[Rect]) {
    if !raw.events.iter().any(|e| {
        matches!(
            e,
            Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                ..
            }
        )
    }) || egui::Popup::is_any_open(ctx)
        || ctx.memory(|m| m.top_modal_layer().is_some())
    {
        return;
    }
    let mut pointer = ctx.input(|i| i.pointer.hover_pos());
    #[cfg(windows)]
    let lines = crate::platform::windows::wheel_lines();
    #[cfg(not(windows))]
    let lines = 3;
    for event in &mut raw.events {
        match event {
            Event::PointerMoved(pos) => pointer = Some(*pos),
            Event::PointerGone => pointer = None,
            Event::MouseWheel {
                unit,
                delta,
                modifiers,
            } if *unit == MouseWheelUnit::Line
                && delta.x == 0.
                && !modifiers.ctrl
                && !modifiers.command
                && !modifiers.shift =>
            {
                let Some(view) = regions
                    .iter()
                    .find(|r| pointer.is_some_and(|p| r.contains(p)))
                else {
                    continue;
                };
                *unit = MouseWheelUnit::Point;
                delta.y *= step(lines, view.height());
            }
            _ => {}
        }
    }
}

fn step(lines: u32, height: f32) -> f32 {
    // A standard three-line notch in a Chromium scroll container moves 100 CSS pixels.
    // Very large values (including WHEEL_PAGESCROLL) should keep some reading overlap.
    (lines as f32 * (100. / 3.)).min(height * 0.9)
}

#[test]
fn document_wheel_respects_disabled_and_page_scroll() {
    assert_eq!(step(0, 600.), 0.);
    assert_eq!(step(3, 600.), 100.);
    assert_eq!(step(6, 600.), 200.);
    assert_eq!(step(u32::MAX, 600.), 540.);
}
