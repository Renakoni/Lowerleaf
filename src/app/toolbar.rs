use eframe::egui::{self, Color32, FontId, Pos2, Response, Sense, Stroke, Ui, Vec2, vec2};

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Sidebar,
    Check,
    Retry,
    Working,
    Play,
    Proof,
    Down,
    Back,
    Previous,
    Next,
    ZoomOut,
    ZoomIn,
    Download,
    Locate,
}

impl Icon {
    pub fn button(self, ui: &mut Ui, label: &str, description: &str, selected: bool) -> Response {
        let text = ui.painter().layout_no_wrap(
            label.to_owned(),
            FontId::proportional(13.),
            Color32::PLACEHOLDER,
        );
        let width = if matches!(self, Self::Sidebar) {
            super::theme::RAIL_WIDTH
        } else if label.is_empty() {
            22.
        } else {
            25. + text.size().x
        };
        let (rect, response) = ui.allocate_exact_size(vec2(width, 20.), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Button,
                ui.is_enabled(),
                selected,
                description,
            )
        });
        let visuals = ui.style().interact_selectable(&response, selected);
        ui.painter().rect(
            rect,
            visuals.corner_radius,
            visuals.weak_bg_fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
        let center = if label.is_empty() {
            rect.center()
        } else {
            egui::pos2(rect.left() + 11., rect.center().y)
        };
        self.paint(ui, center, visuals.text_color());
        if !label.is_empty() {
            let pos = egui::pos2(center.x + 10., center.y - text.size().y / 2.);
            ui.painter().galley(pos, text, visuals.text_color());
        }
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(description)
    }

    pub(super) fn paint(self, ui: &Ui, center: Pos2, ink: Color32) {
        let p = |x, y| center + vec2(x, y);
        let painter = ui.painter();
        let stroke = Stroke::new(1.55_f32, ink);
        let line = |points: &[Pos2]| {
            painter.add(egui::Shape::line(points.to_vec(), stroke));
        };
        match self {
            Self::Sidebar => {
                painter.rect_stroke(
                    egui::Rect::from_center_size(center, vec2(16., 13.)),
                    2.5,
                    stroke,
                    egui::StrokeKind::Inside,
                );
                line(&[p(-2., -6.), p(-2., 6.)]);
            }
            Self::Play => {
                painter.add(egui::Shape::convex_polygon(
                    vec![p(-3.6, -5.5), p(5.4, 0.), p(-3.6, 5.5)],
                    ink,
                    Stroke::NONE,
                ));
            }
            Self::Down => line(&[p(-3., -1.5), p(0., 1.5), p(3., -1.5)]),
            Self::Proof => {
                line(&[
                    p(-5., -6.),
                    p(2., -6.),
                    p(5., -3.),
                    p(5., 6.),
                    p(-5., 6.),
                    p(-5., -6.),
                ]);
                line(&[p(-2., -1.), p(2., -1.)]);
                line(&[p(-2., 2.), p(1., 2.)]);
            }
            Self::Check => line(&[p(-6., 0.), p(-2., 4.), p(6., -4.)]),
            Self::Retry | Self::Working => {
                let (start, gap) = if matches!(self, Self::Working) {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(70));
                    (
                        ui.input(|i| i.time.rem_euclid(1.) as f32) * std::f32::consts::TAU,
                        1.6,
                    )
                } else {
                    (0.24, 0.78)
                };
                let arc = (0..=24)
                    .map(|i| {
                        let angle = start + i as f32 * (std::f32::consts::TAU - gap) / 24.;
                        center + Vec2::angled(angle) * 6.
                    })
                    .collect::<Vec<_>>();
                let tip = arc[24];
                painter.add(egui::Shape::line(arc, stroke));
                if matches!(self, Self::Retry) {
                    line(&[tip - vec2(4.6, 0.), tip, tip - vec2(0., 4.6)]);
                }
            }
            Self::Back => {
                line(&[p(-1., -5.), p(-5., -1.), p(-1., 3.)]);
                line(&[p(-5., -1.), p(3., -1.), p(5., 1.), p(5., 4.)]);
            }
            Self::Previous => line(&[p(2., -4.5), p(-2.5, 0.), p(2., 4.5)]),
            Self::Next => line(&[p(-2., -4.5), p(2.5, 0.), p(-2., 4.5)]),
            Self::ZoomOut | Self::ZoomIn => {
                line(&[p(-5., 0.), p(5., 0.)]);
                if matches!(self, Self::ZoomIn) {
                    line(&[p(0., -5.), p(0., 5.)]);
                }
            }
            Self::Download => {
                line(&[p(0., -7.), p(0., 2.)]);
                line(&[p(-3.5, -1.), p(0., 2.5), p(3.5, -1.)]);
                line(&[p(-6.5, 2.), p(-6.5, 6.), p(6.5, 6.), p(6.5, 2.)]);
            }
            Self::Locate => {
                painter.circle_stroke(center, 5.3, stroke);
                for axis in [Vec2::X, Vec2::Y, -Vec2::X, -Vec2::Y] {
                    line(&[center + axis * 4., center + axis * 8.]);
                }
            }
        }
    }
}

#[test]
fn progress_animation_allows_idle_frames_and_immediate_input() {
    let ctx = egui::Context::default();
    let frame = |typing| {
        let out = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                Icon::Working.paint(ui, ui.clip_rect().center(), Color32::WHITE);
            });
            if typing {
                ctx.request_repaint();
            }
        });
        out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
    };
    // Discard initial layout and font-atlas frames.
    frame(false);
    frame(false);
    let idle = frame(false);
    assert!(!idle.is_zero() && idle <= std::time::Duration::from_millis(70));
    assert!(frame(true).is_zero());
}
