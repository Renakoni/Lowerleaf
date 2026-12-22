use super::load::{Graphic, Source};
use crate::app::{
    preferences::Zoom,
    theme,
    toolbar::{self, Glyph},
};
use crate::i18n::Text;
use eframe::egui::{self, Color32, Rect, TextureHandle, Ui, Vec2, pos2, vec2};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Canvas {
    pub textures: BTreeMap<usize, (u32, TextureHandle)>,
    zoom: Option<Zoom>,
    page: usize,
    white: bool,
    checker: Option<TextureHandle>,
    xml: bool,
    offset: Vec2,
    scale: f32,
    origin: Vec2,
}

impl Canvas {
    pub fn upload(&mut self, ui: &Ui, page: usize, edge: u32, image: egui::ColorImage) {
        let texture = ui
            .ctx()
            .load_texture("resource", image, egui::TextureOptions::LINEAR);
        self.textures.insert(page, (edge, texture));
    }

    pub fn show(&mut self, ui: &mut Ui, graphic: &Graphic, limit: u32) -> Option<(usize, u32)> {
        let sizes = &graphic.sizes;
        let pdf = matches!(graphic.source, Source::Pdf(..));
        let bitmap = matches!(graphic.source, Source::Bitmap(_));
        let multiple = sizes.len() > 1;
        let zoom = self
            .zoom
            .get_or_insert(if multiple { Zoom::Width } else { Zoom::Page });
        self.page = self.page.min(sizes.len() - 1);
        let mut jump = false;
        let mut step = 1.;
        let native = if bitmap {
            1. / ui.ctx().pixels_per_point()
        } else {
            1.
        };
        egui::Frame::new()
            .fill(theme::colors(ui).panel)
            .inner_margin(6)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    if multiple {
                        let mut number = self.page + 1;
                        if ui
                            .add(
                                egui::DragValue::new(&mut number)
                                    .range(1..=sizes.len())
                                    .speed(0.1),
                            )
                            .on_hover_text(Text::ResourcePage.get())
                            .changed()
                        {
                            self.page = number - 1;
                            jump = true;
                        }
                        ui.label(format!("/ {}", sizes.len()));
                        ui.separator();
                    }
                    if let Source::Svg(_, _) = &graphic.source {
                        ui.toggle_value(&mut self.xml, Text::Source.get())
                            .on_hover_text(Text::SvgSource.get());
                    }
                    if !self.xml {
                        if toolbar::icon_button(ui, Glyph::Minus, Text::ZoomOut.get()).clicked() {
                            step = 0.8;
                        }
                        let percent = (self.scale / native * 100.).round().max(1.) as u32;
                        if ui
                            .add(
                                egui::Button::new(if self.scale > 0. {
                                    format!("{percent}%")
                                } else {
                                    "100%".into()
                                })
                                .frame_when_inactive(false),
                            )
                            .on_hover_text(Text::ActualSize.get())
                            .clicked()
                        {
                            *zoom = Zoom::Scale(native);
                        }
                        if toolbar::icon_button(ui, Glyph::Plus, Text::ZoomIn.get()).clicked() {
                            step = 1.25;
                        }
                        if ui
                            .selectable_label(*zoom == Zoom::Page, Text::FitWindow.get())
                            .clicked()
                        {
                            *zoom = Zoom::Page;
                        }
                        if ui
                            .selectable_label(*zoom == Zoom::Width, Text::FitWidth.get())
                            .clicked()
                        {
                            *zoom = Zoom::Width;
                        }
                        if !pdf {
                            ui.toggle_value(&mut self.white, Text::WhiteBackground.get())
                                .on_hover_text(Text::Transparency.get());
                            let size = sizes[0];
                            ui.weak(format!("{:.0} × {:.0}", size.x, size.y));
                        }
                    }
                    if !graphic.note.is_empty() {
                        ui.weak(graphic.note);
                    }
                });
            });
        if self.xml
            && let Source::Svg(_, text) = &graphic.source
        {
            super::source(ui, text);
            return None;
        }
        let area = ui.available_rect_before_wrap();
        let viewport = area.size().max(Vec2::splat(1.));
        let room = (viewport - Vec2::splat(24.)).max(Vec2::splat(1.));
        let largest = sizes.iter().copied().fold(Vec2::ZERO, Vec2::max);
        let pointer = ui
            .input(|i| i.pointer.hover_pos())
            .filter(|p| area.contains(*p));
        if ui.rect_contains_pointer(area) && !egui::Popup::is_any_open(ui.ctx()) {
            step *= ui.input(|i| i.zoom_delta()).clamp(0.5, 2.);
        }
        let fit = (room / largest).min_elem();
        let base = match zoom {
            Zoom::Width => room.x / largest.x,
            Zoom::Page => {
                if bitmap {
                    fit.min(native)
                } else {
                    fit
                }
            }
            Zoom::Scale(value) => *value,
        };
        let scale = (base * step).clamp(fit.min(0.001), fit.max(16.));
        if step != 1. {
            *zoom = Zoom::Scale(scale);
        }

        let mut height = 12_f32;
        let width = (largest.x * scale + 24.).max(viewport.x);
        let mut rects = Vec::with_capacity(sizes.len());
        for &size in sizes {
            let size = size * scale;
            let top = if multiple {
                height
            } else {
                height.max((viewport.y - size.y) * 0.5)
            };
            rects.push(Rect::from_min_size(pos2((width - size.x) * 0.5, top), size));
            height = top + size.y + 12.;
        }
        let origin = rects[0].min.to_vec2();
        let mut scroll = egui::ScrollArea::both()
            .id_salt("graphic")
            .auto_shrink([false, false]);
        if jump {
            scroll = scroll.vertical_scroll_offset(rects[self.page].top() - 12.);
        } else if self.scale > 0. && self.scale != scale {
            let anchor = pointer.unwrap_or(area.center()) - area.min;
            let gaps = vec2(0., 12. * self.page as f32);
            let local = (self.offset + anchor - self.origin - gaps) / self.scale;
            scroll = scroll.scroll_offset((origin + gaps + local * scale - anchor).max(Vec2::ZERO));
        }
        self.scale = scale;
        self.origin = origin;
        let mut wanted = None;
        scroll.show_viewport(ui, |ui, view| {
            ui.set_min_size(vec2(width, height));
            self.offset = view.min.to_vec2();
            let center = rects
                .partition_point(|r| r.bottom() + 6. < view.center().y)
                .min(rects.len() - 1);
            if !jump {
                self.page = center;
            }
            let first = rects.partition_point(|r| r.bottom() < view.top());
            let last = rects.partition_point(|r| r.top() <= view.bottom());
            self.textures
                .retain(|i, _| *i >= first.saturating_sub(1) && *i <= last);
            let painter = ui.painter();
            for (index, r) in rects.iter().enumerate().take(last).skip(first) {
                let rect = r.translate(ui.max_rect().min.to_vec2());
                if self.white || pdf {
                    painter.rect_filled(rect, 0., Color32::WHITE);
                } else {
                    let checker = self.checker.get_or_insert_with(|| {
                        let light = Color32::from_gray(225);
                        let dark = Color32::from_gray(190);
                        ui.ctx().load_texture(
                            "transparency",
                            egui::ColorImage::new([2, 2], vec![light, dark, dark, light]),
                            egui::TextureOptions::NEAREST_REPEAT,
                        )
                    });
                    painter.image(
                        checker.id(),
                        rect,
                        Rect::from_min_size(egui::Pos2::ZERO, rect.size() / 28.),
                        Color32::WHITE,
                    );
                }
                let edge = ((r.size().max_elem() * ui.ctx().pixels_per_point() / 128.).ceil()
                    as u32)
                    .saturating_mul(128)
                    .clamp(1, limit.min(3072));
                if let Some((_, texture)) = self.textures.get(&index) {
                    painter.image(
                        texture.id(),
                        rect,
                        Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                        Color32::WHITE,
                    );
                } else {
                    egui::Spinner::new().paint_at(
                        ui,
                        Rect::from_center_size(
                            rect.intersect(painter.clip_rect()).center(),
                            Vec2::splat(22.),
                        ),
                    );
                }
                if !bitmap
                    && self
                        .textures
                        .get(&index)
                        .is_none_or(|(old, _)| *old != edge)
                    && (wanted.is_none() || index == self.page)
                {
                    wanted = Some((index, edge));
                }
            }
        });
        wanted
    }
}
