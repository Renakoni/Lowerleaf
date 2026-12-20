use crate::i18n;
use crate::{app::App, typeset::links::Target};
use eframe::egui::{self, Color32, Key, Rect, ViewportCommand, pos2, vec2};

pub(in crate::app) struct Presentation {
    fullscreen: bool,
    last_wheel: f64,
    hint_until: f64,
}

impl Presentation {
    pub(in crate::app) fn start(ctx: &egui::Context) -> Self {
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
        Self {
            fullscreen,
            last_wheel: f64::NEG_INFINITY,
            hint_until: ctx.input(|i| i.time + 2.5),
        }
    }

    fn navigate(&mut self, i: &egui::InputState, current: usize, last: usize) -> usize {
        if i.key_pressed(Key::Home) {
            return 0;
        }
        if i.key_pressed(Key::End) {
            return last;
        }
        let wheel =
            !i.modifiers.ctrl && i.raw_scroll_delta.y != 0. && i.time - self.last_wheel >= 0.2;
        if wheel {
            self.last_wheel = i.time;
        }
        let advance = i.key_pressed(Key::Space) || i.pointer.primary_clicked();
        if [Key::ArrowLeft, Key::ArrowUp, Key::PageUp, Key::Backspace]
            .iter()
            .any(|&k| i.key_pressed(k))
            || advance && i.modifiers.shift
            || wheel && i.raw_scroll_delta.y > 0.
        {
            current.saturating_sub(1)
        } else if [Key::ArrowRight, Key::ArrowDown, Key::PageDown]
            .iter()
            .any(|&k| i.key_pressed(k))
            || advance
            || wheel && i.raw_scroll_delta.y < 0.
        {
            (current + 1).min(last)
        } else {
            current
        }
    }
}

impl App {
    pub(in crate::app) fn present(&mut self, ctx: &egui::Context) {
        let state = self.presentation.as_mut().unwrap();
        let e = self.editor.as_mut().unwrap();
        e.tick(ctx);
        e.present_preview(ctx);
        let mut exit = ctx.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::F5));
        if let Some(doc) = e.edition.clone() {
            let last = doc.pages.len() - 1;
            let page = e.reading_page.min(last);
            let mut next = ctx.input(|i| state.navigate(i, page, last));
            e.prefetch_pages(&doc, page..page + 1);
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(Color32::from_rgb(15, 17, 18)))
                .show(ctx, |ui| {
                    let area = ui.max_rect();
                    let size = egui::Vec2::from(doc.pages[page].size);
                    let scale = (area.size() / size).min_elem();
                    let rect = Rect::from_center_size(area.center(), size * scale);
                    if let Some(texture) = e.page_texture(page) {
                        egui::Image::new((texture, rect.size())).paint_at(ui, rect);
                        if let Some(p) = ui.input(|i| i.pointer.hover_pos()) {
                            let hit = (p - rect.min) / scale;
                            if let Some(link) =
                                doc.links().get(page).into_iter().flatten().find(|l| {
                                    let [x, y, r, b] = l.bounds;
                                    Rect::from_min_max(pos2(x, y), pos2(r, b))
                                        .contains(hit.to_pos2())
                                })
                            {
                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                if ui.input(|i| i.pointer.primary_clicked()) {
                                    match &link.target {
                                        Target::Page(n, _) => next = (*n).min(last),
                                        Target::Url(url) => {
                                            next = page;
                                            ctx.open_url(egui::OpenUrl::new_tab(url));
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        ui.put(
                            Rect::from_center_size(area.center(), vec2(32., 32.)),
                            egui::Spinner::new(),
                        );
                    }
                    if ui.input(|i| i.time < state.hint_until) {
                        let hint = Rect::from_center_size(
                            area.center_bottom() - vec2(0., 34.),
                            vec2(212., 30.),
                        );
                        ui.painter()
                            .rect_filled(hint, 7., Color32::from_black_alpha(190));
                        ui.painter().text(
                            hint.center(),
                            egui::Align2::CENTER_CENTER,
                            i18n::slide(page + 1, last + 1),
                            egui::FontId::proportional(14.),
                            Color32::from_gray(244),
                        );
                    }
                });
            if !exit && next != page {
                if let Err(err) = e.reveal_page(next, None) {
                    self.message = Some(err.to_string());
                    exit = true;
                }
                ctx.request_repaint();
            }
        } else {
            exit = true;
        }
        if exit {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(state.fullscreen));
            self.presentation = None;
            ctx.request_repaint();
        }
    }
}
