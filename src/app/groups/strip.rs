use crate::app::theme;
use eframe::egui::{self, Rect, Sense, Ui, pos2, vec2};

// The active tab meets the editor at the bottom, with an inside curve on each side.
pub(super) fn connect(ui: &Ui, tab: Rect, has_left: bool) {
    for left in [true, false] {
        if left && !has_left {
            continue;
        }
        let x = if left { tab.left() - 6. } else { tab.right() };
        let end = Rect::from_min_size(pos2(x, tab.bottom() - 6.), vec2(6., 6.));
        let mut radius = egui::CornerRadius::ZERO;
        if left {
            radius.se = 6;
        } else {
            radius.sw = 6;
        }
        ui.painter().rect_filled(end, 0., theme::colors(ui).source);
        ui.painter()
            .rect_filled(end, radius, theme::colors(ui).tabs);
    }
}

// Keep egui's wheel, clipping and tab reveal behavior. Only replace the
// expanding bottom scrollbar with a fixed-height handle over the top edge.
pub(super) fn scrollbar(ui: &mut Ui, tabs: egui::scroll_area::ScrollAreaOutput<()>) {
    let view = tabs.inner_rect;
    let overflow = tabs.content_size.x - view.width();
    if overflow <= 0.5 {
        return;
    }
    let track = Rect::from_min_size(view.left_top() + vec2(6., 0.), vec2(view.width() - 12., 5.));
    let width = (track.width() * view.width() / tabs.content_size.x).max(24.);
    let travel = track.width() - width;
    if travel <= 0. {
        return;
    }
    let mut state = tabs.state;
    let handle = |offset: f32| {
        Rect::from_min_size(
            track.left_top() + vec2(offset / overflow * travel, 1.),
            vec2(width, 3.),
        )
    };
    let bar = ui.interact(track, tabs.id.with("handle"), Sense::click_and_drag());
    if bar.dragged() {
        state.offset.x =
            (state.offset.x + bar.drag_delta().x * overflow / travel).clamp(0., overflow);
    } else if bar.clicked()
        && let Some(p) = bar.interact_pointer_pos()
        && !handle(state.offset.x).x_range().contains(p.x)
    {
        state.offset.x =
            ((p.x - track.left() - width / 2.) * overflow / travel).clamp(0., overflow);
    }
    if state.offset.x != tabs.state.offset.x {
        state.store(ui.ctx(), tabs.id);
        ui.ctx().request_repaint();
    }
    if bar.dragged() || ui.rect_contains_pointer(view.union(track)) {
        let alpha: u8 = if bar.dragged() {
            160
        } else if bar.hovered() {
            123
        } else {
            86
        };
        ui.painter().rect_filled(
            handle(state.offset.x),
            2.,
            theme::colors(ui)
                .muted
                .gamma_multiply(f32::from(alpha) / 255.),
        );
    }
}
