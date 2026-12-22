use crate::i18n::{Language, Text};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use std::sync::LazyLock;

pub struct Symbol {
    group: usize,
    pub command: &'static str,
    folded_command: String,
    terms: String,
    pub package: Option<&'static str>,
}

// The first 117 entries follow the five Ayakaleaf palette categories. The
// additional core/AMS commands have previews typeset in the same atlas.
static SYMBOLS: LazyLock<Vec<Symbol>> = LazyLock::new(|| {
    include_str!("../../assets/symbols.tsv")
        .lines()
        .map(|line| {
            let mut cols = line.split('\t');
            let id = cols.next().unwrap();
            let group = GROUPS.iter().position(|(key, _)| *key == id).unwrap();
            let command = cols.next().unwrap();
            let terms = cols.next().unwrap_or_default();
            let package = cols.next().filter(|p| !p.is_empty());
            let chinese = GROUPS[group].1.in_language(Language::Chinese);
            Symbol {
                group,
                command,
                folded_command: command.trim_start_matches('\\').to_lowercase(),
                terms: format!("{command} {id} {chinese} {terms} {}", package.unwrap_or(""))
                    .to_lowercase(),
                package,
            }
        })
        .collect()
});

const TILE: usize = 40;
const GROUPS: [(&str, Text); 5] = [
    ("greek", Text::Greek),
    ("arrows", Text::Arrows),
    ("operators", Text::Operators),
    ("relations", Text::Relations),
    ("other", Text::Other),
];
static INK: LazyLock<image::GrayImage> = LazyLock::new(|| {
    image::load_from_memory(include_bytes!("../../assets/symbols.png"))
        .expect("symbol atlas")
        .into_luma8()
});

fn tile(i: usize) -> (usize, usize) {
    let cols = INK.width() as usize / TILE;
    ((i % cols) * TILE, (i / cols) * TILE)
}

#[derive(Default)]
pub struct Palette {
    texture: Option<egui::TextureHandle>,
    group: usize,
    query: String,
    draw: bool,
    strokes: Vec<Vec<Pos2>>,
    matches: Vec<usize>,
}

impl Palette {
    pub fn show(&mut self, ui: &mut egui::Ui) -> Option<&'static Symbol> {
        ui.set_width(344.);
        let texture = self
            .texture
            .get_or_insert_with(|| {
                let pixels = egui::ColorImage::new(
                    [INK.width() as usize, INK.height() as usize],
                    INK.as_raw()
                        .iter()
                        .map(|&a| Color32::from_white_alpha(a))
                        .collect(),
                );
                ui.ctx()
                    .load_texture("math-glyphs", pixels, egui::TextureOptions::LINEAR)
            })
            .id();
        ui.horizontal(|ui| {
            let field = ui
                .allocate_ui(egui::vec2(ui.available_width() - 90., 34.), |ui| {
                    super::toolbar::search(ui, &mut self.query, Text::SymbolHint)
                })
                .inner;
            if field.changed() {
                self.draw = false;
            }
            if ui
                .add(egui::Button::selectable(
                    self.draw,
                    (
                        super::toolbar::glyph(super::toolbar::Glyph::PenLine, 15.),
                        Text::Handwriting.get(),
                    ),
                ))
                .clicked()
            {
                self.draw = !self.draw;
            }
        });
        let hits: Vec<usize> = if self.draw {
            self.drawing(ui);
            self.matches.clone()
        } else if self.query.trim().is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (i, (_, name)) in GROUPS.iter().enumerate() {
                    ui.selectable_value(&mut self.group, i, name.get());
                }
            });
            (0..SYMBOLS.len())
                .filter(|&i| SYMBOLS[i].group == self.group)
                .collect()
        } else {
            let query = self.query.trim().to_lowercase();
            let mut found: Vec<_> = SYMBOLS
                .iter()
                .enumerate()
                .filter(|(_, s)| query.split_whitespace().all(|q| s.terms.contains(q)))
                .map(|(i, _)| i)
                .collect();
            let q = query.trim_start_matches('\\');
            let raw = self.query.trim().trim_start_matches('\\');
            found.sort_by_key(|&i| {
                let command = &SYMBOLS[i].folded_command;
                let exact = SYMBOLS[i].command.trim_start_matches('\\') == raw;
                (!exact, command != q, !command.starts_with(q))
            });
            found
        };
        let mut chosen = None;
        if hits.is_empty() && !self.draw {
            ui.weak(Text::NoSymbols.get());
        }
        egui::ScrollArea::vertical()
            .id_salt(("symbol-grid", self.group, &self.query, self.draw))
            .max_height((ui.ctx().screen_rect().height() * 0.42).clamp(96., 256.))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(3.);
                for row in hits.chunks(8) {
                    ui.horizontal(|ui| {
                        for &i in row {
                            let symbol = &SYMBOLS[i];
                            let (x, y) = tile(i);
                            let uv = |x, y| {
                                egui::pos2(
                                    x as f32 / INK.width() as f32,
                                    y as f32 / INK.height() as f32,
                                )
                            };
                            let image = egui::Image::new((texture, Vec2::splat(30.)))
                                .uv(Rect::from_min_max(uv(x, y), uv(x + TILE, y + TILE)))
                                .tint(ui.visuals().text_color());
                            let button = ui.add_sized(
                                [38., 36.],
                                egui::Button::image(image).frame_when_inactive(false),
                            );
                            button.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    true,
                                    symbol.command,
                                )
                            });
                            let button = button.on_hover_ui(|ui| {
                                ui.monospace(symbol.command);
                                if let Some(p) = symbol.package {
                                    ui.small(p);
                                }
                            });
                            if button.clicked() {
                                chosen = Some(symbol);
                            }
                        }
                    });
                }
            });
        if chosen.is_some() {
            self.query.clear();
            self.matches.clear();
            self.strokes.clear();
            ui.close_kind(egui::UiKind::Menu);
        }
        chosen
    }

    fn drawing(&mut self, ui: &mut egui::Ui) {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(340., 110.), Sense::click_and_drag());
        ui.painter().rect(
            rect,
            8.,
            super::theme::colors(ui).chrome,
            super::theme::colors(ui).edge(),
            egui::StrokeKind::Inside,
        );
        if response.drag_started() || response.clicked() {
            self.strokes.push(Vec::new());
            if let Some(start) = ui.input(|i| i.pointer.press_origin()) {
                self.strokes
                    .last_mut()
                    .unwrap()
                    .push((start - rect.min).to_pos2());
            }
        }
        if (response.dragged() || response.clicked() || response.drag_stopped())
            && let Some(pos) = response.interact_pointer_pos()
            && let Some(stroke) = self.strokes.last_mut()
        {
            let local = (rect.clamp(pos) - rect.min).to_pos2();
            if stroke.last() != Some(&local) {
                stroke.push(local);
            }
        }
        for stroke in &self.strokes {
            for p in stroke {
                ui.painter()
                    .circle_filled(rect.min + p.to_vec2(), 1.5, ui.visuals().text_color());
            }
            for pair in stroke.windows(2) {
                ui.painter().line_segment(
                    [rect.min + pair[0].to_vec2(), rect.min + pair[1].to_vec2()],
                    Stroke::new(3.0_f32, ui.visuals().text_color()),
                );
            }
        }
        if self.strokes.is_empty() {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                Text::DrawHere.get(),
                egui::FontId::proportional(15.),
                super::theme::colors(ui).muted,
            );
        } else if ui.button(Text::ClearDrawing.get()).clicked() {
            self.strokes.clear();
            self.matches.clear();
        } else if response.drag_stopped() || response.clicked() {
            self.matches = nearest(&self.strokes);
        }
    }
}

// Rank shapes in both directions so an extra stroke and a missing stroke
// both contribute. Normalization keeps the aspect ratio of arrows and bars.
const GRID: usize = 20;
struct Shape {
    ink: Vec<usize>,
    distance: [u8; GRID * GRID],
}

impl Shape {
    fn new(points: &[Pos2]) -> Self {
        let bounds = Rect::from_points(points);
        let scale = (GRID - 3) as f32 / bounds.width().max(bounds.height()).max(1.);
        let mut distance = [40u8; GRID * GRID];
        for p in points {
            let d = (*p - bounds.center()) * scale + Vec2::splat((GRID - 1) as f32 * 0.5);
            distance[d.y.round() as usize * GRID + d.x.round() as usize] = 0;
        }
        let ink = (0..distance.len()).filter(|&i| distance[i] == 0).collect();
        for i in 0..distance.len() {
            if i >= GRID {
                distance[i] = distance[i].min(1 + distance[i - GRID]);
            }
            if i % GRID > 0 {
                distance[i] = distance[i].min(1 + distance[i - 1]);
            }
        }
        for i in (0..distance.len()).rev() {
            if i + GRID < distance.len() {
                distance[i] = distance[i].min(1 + distance[i + GRID]);
            }
            if i % GRID < GRID - 1 {
                distance[i] = distance[i].min(1 + distance[i + 1]);
            }
        }
        Self { ink, distance }
    }
    fn score(&self, other: &Shape) -> f32 {
        self.ink
            .iter()
            .map(|&p| f32::from(other.distance[p]).powi(2))
            .sum::<f32>()
            / self.ink.len().max(1) as f32
    }
}

fn nearest(strokes: &[Vec<Pos2>]) -> Vec<usize> {
    static SHAPES: LazyLock<Vec<Shape>> = LazyLock::new(|| {
        (0..SYMBOLS.len())
            .map(|i| {
                let (x, y) = tile(i);
                let mut points = Vec::new();
                for dy in 0..TILE {
                    for dx in 0..TILE {
                        if INK.get_pixel((x + dx) as u32, (y + dy) as u32)[0] > 32 {
                            points.push(egui::pos2(dx as f32, dy as f32));
                        }
                    }
                }
                Shape::new(&points)
            })
            .collect()
    });
    let mut points = Vec::new();
    for stroke in strokes {
        points.extend(stroke.first().copied());
        for p in stroke.windows(2) {
            let steps = p[0].distance(p[1]).ceil().max(1.) as usize;
            points.extend((1..=steps).map(|i| p[0].lerp(p[1], i as f32 / steps as f32)));
        }
    }
    if points.is_empty() {
        return Vec::new();
    }
    let shape = Shape::new(&points);
    let mut hits: Vec<_> = SHAPES
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.ink.is_empty())
        .map(|(i, s)| (i, shape.score(s) + s.score(&shape)))
        .collect();
    hits.sort_by(|a, b| a.1.total_cmp(&b.1));
    hits.into_iter().take(16).map(|(i, _)| i).collect()
}
