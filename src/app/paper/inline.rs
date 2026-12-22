use crate::{
    app::{editing::editing_id, theme::LIGHT},
    editor::Editor,
    typeset::{
        Edition,
        live::PaperFonts,
        mapping::{self, Page},
    },
};
use anyhow::Result;
use eframe::egui::{self, Color32, FontId, Rect, pos2, vec2};
use std::sync::{Arc, LazyLock};

pub(super) static FACES: LazyLock<PaperFonts> =
    LazyLock::new(|| PaperFonts::new(crate::app::fonts()));

#[derive(Clone)]
struct Insertion {
    key: egui::Id,
    texture: egui::TextureHandle,
    bounds: Rect,
    advances: Arc<[f32]>,
}

/// Calibrate the editable font from the PDF advances at the current zoom.
/// Unmodified text continues to use the original PDF pixels.
pub(super) struct PaperLine {
    pub(super) ink: Rect,
    pub(super) field: Rect,
    pub(super) font: FontId,
    paper: Rect,
    baseline: f32,
    em: Option<f32>,
}
impl PaperLine {
    pub(super) fn new(
        ui: &egui::Ui,
        page: &Page,
        words: std::ops::Range<usize>,
        paper: Rect,
        scale: f32,
    ) -> Self {
        let bounds = |w: &mapping::Word| {
            Rect::from_min_max(
                paper.min + vec2(w.bounds[0], w.bounds[1]) * scale,
                paper.min + vec2(w.bounds[2], w.bounds[3]) * scale,
            )
        };
        let row = &page.words[words.clone()];
        let ink = row.iter().map(bounds).reduce(Rect::union).unwrap();
        let family = egui::FontFamily::Name("paper".into());
        let mut glyphs = Rect::NOTHING;
        let measured: f32 = ui.fonts(|f| {
            row.iter()
                .map(|w| {
                    let word = f.layout_no_wrap(
                        mapping::printed(&w.text),
                        FontId::new(32., family.clone()),
                        LIGHT.ink,
                    );
                    glyphs = glyphs.union(word.mesh_bounds);
                    word.size().x
                })
                .sum()
        });
        let advances: f32 = row.iter().map(|w| bounds(w).width()).sum();
        let em = row
            .iter()
            .map(|w| FACES.width(&w.text))
            .sum::<Option<f32>>()
            .map(|width| advances / width)
            .filter(|em| (ink.height() * 0.5..=ink.height() * 2.).contains(em));
        let font = FontId::new(
            (32. * advances / measured.max(1.)).clamp(ink.height() * 0.55, ink.height() * 1.8),
            family,
        );
        let height = ui.fonts(|f| f.row_height(&font));
        let right = page
            .input_right(words)
            .map_or(ink.right(), |x| paper.left() + x * scale);
        // Align visible glyphs, not the font's line box, with the PDF ink.
        let center = if glyphs.is_positive() {
            glyphs.center().y * font.size / 32.
        } else {
            height * 0.5
        };
        let baseline = page
            .paint
            .get()
            .and_then(|p| p.glyphs(row[0].bounds))
            .and_then(|g| g.first().copied())
            .map_or_else(
                || {
                    let probe = ui.fonts(|f| f.layout_no_wrap("A".into(), font.clone(), LIGHT.ink));
                    ink.center().y - center + probe.rows[0].glyphs[0].pos.y
                },
                |p| paper.top() + p[1] * scale,
            );
        let field = Rect::from_min_size(
            pos2(ink.left(), ink.center().y - height / 2.),
            vec2((right - ink.left()).max(ink.width()), height),
        );
        // Include antialiasing at the raster edge within the verified clear band.
        let ink = ink.expand(scale.min(1. / ui.ctx().pixels_per_point()));
        Self {
            ink,
            field,
            font,
            paper,
            baseline,
            em,
        }
    }

    // Rasterize only new letters, at the proof's resolution and subpixel
    // origin. Keep the last small texture across caret blinks and scrolling.
    fn insertion(&self, ui: &egui::Ui, text: &str, left: f32) -> Option<(Insertion, f32)> {
        let density = Edition::RASTER_EDGE as f32 / self.paper.size().max_elem();
        let em = self.em? * density;
        let at = (pos2(self.field.left() + left, self.baseline) - self.paper.min) * density;
        let key = egui::Id::new((text, em.to_bits(), at.x.to_bits(), at.y.to_bits()));
        let slot = egui::Id::new("paper-insertion");
        if let Some(last) = ui.data(|d| d.get_temp::<Insertion>(slot))
            && last.key == key
        {
            return Some((last, density));
        }
        let (frame, advances) = FACES.insert(text, em, at.into())?;
        let [l, t, r, b] = frame.new;
        let insert = Insertion {
            key,
            texture: ui.ctx().load_texture(
                "paper-insertion",
                frame.image,
                egui::TextureOptions::LINEAR,
            ),
            bounds: Rect::from_min_max(pos2(l, t), pos2(r, b)),
            advances: advances.into(),
        };
        ui.data_mut(|d| d.insert_temp(slot, insert.clone()));
        Some((insert, density))
    }

    // Keep one complete row for TextEdit (including selection and IME), but
    // give it ink only for the insertion. Move the suffix on the original
    // page texture by whole device pixels so it keeps its antialiasing.
    pub(super) fn draft(
        &self,
        ui: &egui::Ui,
        texture: egui::TextureId,
        proof: &egui::Galley,
        text: &str,
    ) -> (Arc<egui::Galley>, egui::Shape) {
        let (old, new) = mapping::changed_bytes(proof.text(), text);
        let first = proof.text()[..old.start].chars().count();
        let last = first + proof.text()[old].chars().count();
        let row = &proof.rows[0];
        let (left, right) = (row.x_offset(first), row.x_offset(last));
        let insert = &text[new];
        let mut galley =
            ui.fonts(|f| f.layout_no_wrap(insert.to_owned(), self.font.clone(), Color32::BLACK));
        let g = Arc::make_mut(&mut galley);
        let draft = Arc::make_mut(&mut g.rows[0].row);
        let mut ink = None;
        let mut end = left + draft.size.x;
        if end <= self.field.width()
            && !insert.is_empty()
            && let Some((image, density)) = self.insertion(ui, insert, left)
        {
            // Poppler rounds the short edge up to a whole pixel. The page
            // texture and the insertion need the same stretch at every zoom.
            let size = ui
                .ctx()
                .tex_manager()
                .read()
                .meta(texture)
                .map(|t| vec2(t.size[0] as f32, t.size[1] as f32))
                .unwrap_or(self.paper.size() * density);
            let point = |p: egui::Pos2| self.paper.min + p.to_vec2() * self.paper.size() / size;
            let rect = Rect::from_min_max(point(image.bounds.min), point(image.bounds.max));
            ink = Some(egui::Shape::image(
                image.texture.id(),
                rect,
                Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                Color32::WHITE,
            ));
            draft.visuals = Default::default();
            draft.visuals.mesh_bounds = rect.translate(-self.field.min.to_vec2());
            g.num_indices = 0;
            g.num_vertices = 0;
            end = left;
            for (glyph, &advance) in draft.glyphs.iter_mut().zip(image.advances.iter()) {
                glyph.pos.x = end;
                glyph.advance_width = advance / density;
                end += glyph.advance_width;
            }
        } else {
            let dy = draft
                .glyphs
                .first()
                .map_or(0., |c| self.baseline - self.field.top() - c.pos.y);
            let offset = vec2(left, dy);
            draft.visuals.mesh.translate(offset);
            draft.visuals.mesh_bounds = draft.visuals.mesh_bounds.translate(offset);
            for c in &mut draft.glyphs {
                c.pos.x += left;
            }
        }
        g.mesh_bounds = draft.visuals.mesh_bounds;
        let density = ui.ctx().pixels_per_point();
        let shift = ((end - right) * density).round() / density;
        draft
            .glyphs
            .splice(0..0, row.glyphs[..first].iter().copied());
        draft.glyphs.extend(row.glyphs[last..].iter().map(|&c| {
            let mut c = c;
            c.pos.x += shift;
            c
        }));
        draft.size.x = row.size.x + shift;
        g.rect.set_width(draft.size.x);
        g.job = Arc::new(egui::text::LayoutJob::simple_singleline(
            text.to_owned(),
            self.font.clone(),
            Color32::BLACK,
        ));

        let mut erase = self.ink;
        if first > 0 {
            erase.min.x = self.field.left() + left;
        }
        let mut shapes = vec![egui::Shape::rect_filled(erase, 0., Color32::WHITE)];
        if last < row.glyphs.len()
            || (cfg!(target_os = "macos") && self.ink.right() > self.field.left() + row.size.x + 1.)
        {
            let mut tail = self.ink;
            tail.min.x = self.field.left() + right;
            let uv = |p| egui::Pos2::ZERO + (p - self.paper.min) / self.paper.size();
            shapes.push(egui::Shape::image(
                texture,
                tail.translate(vec2(shift, 0.)),
                Rect::from_min_max(uv(tail.min), uv(tail.max)),
                Color32::WHITE,
            ));
        }
        shapes.extend(ink);
        (galley, egui::Shape::Vec(shapes))
    }
}

// The unmodified proof is already painted. Give the invisible TextEdit the
// same caret stops for hit-testing, double-click selection and IME placement.
pub(super) fn proof_layout(
    ui: &egui::Ui,
    page: &Page,
    words: std::ops::Range<usize>,
    text: &str,
    font: FontId,
    scale: f32,
) -> Arc<egui::Galley> {
    let mut galley = ui.fonts(|f| f.layout_no_wrap(text.to_owned(), font, Color32::TRANSPARENT));
    let row = &page.words[words];
    let left = row[0].bounds[0];
    let mut positions = Vec::with_capacity(text.len() + 1);
    let mut rest = text;
    let mut end = left;
    for word in row {
        if let Some(tail) = rest.strip_prefix(' ') {
            positions.push(end);
            rest = tail;
        }
        let token = mapping::printed(&word.text);
        let discretionary = row.len() == 1 && token.strip_suffix(['-', '‐']) == Some(rest);
        let Some(tail) = rest
            .strip_prefix(&token)
            .or_else(|| discretionary.then_some(""))
        else {
            return galley;
        };
        rest = tail;
        let n = token.chars().count();
        if n == 0 {
            return galley;
        }
        let x = word.bounds[0];
        end = word.bounds[2];
        let starts = page
            .paint
            .get()
            .and_then(|p| p.glyphs(word.bounds))
            .filter(|v| {
                v.len() == n && v.windows(2).all(|p| p[0][0] < p[1][0]) && (v[0][0] - x).abs() < 0.5
            });
        if let Some(starts) = starts {
            positions.extend(starts.iter().map(|p| p[0]));
        } else {
            // Ligatures and image-backed pages may lack one glyph per character.
            let token = ui.fonts(|f| {
                f.layout_no_wrap(
                    token,
                    FontId::new(32., egui::FontFamily::Name("paper".into())),
                    LIGHT.ink,
                )
            });
            positions.extend(
                token.rows[0]
                    .glyphs
                    .iter()
                    .map(|g| x + g.pos.x * (end - x) / token.size().x.max(1.)),
            );
        }
        if discretionary {
            // End the editable fragment at the start of the generated glyph.
            end = positions.pop().unwrap_or(end);
        }
    }
    positions.push(end);
    if !rest.is_empty() || positions.len() != galley.rows[0].glyphs.len() + 1 {
        return galley;
    }
    let g = Arc::make_mut(&mut galley);
    let row = Arc::make_mut(&mut g.rows[0].row);
    for (glyph, pair) in row.glyphs.iter_mut().zip(positions.windows(2)) {
        glyph.pos.x = (pair[0] - left) * scale;
        glyph.advance_width = (pair[1] - pair[0]) * scale;
    }
    row.size.x = (end - left) * scale;
    g.rect.set_width(row.size.x);
    galley
}

pub(super) fn inline_input(
    ui: &mut egui::Ui,
    id: egui::Id,
    edit: &mut crate::editor::Inline,
    font: FontId,
    width: f32,
    proof: Option<(&Page, f32, &PaperLine, egui::TextureId)>,
) -> (bool, bool, bool) {
    let fixed = proof.filter(|_| !edit.docked).map(|(page, scale, ..)| {
        proof_layout(
            ui,
            page,
            edit.words.clone(),
            &edit.proof_text,
            font.clone(),
            scale,
        )
    });
    if fixed.is_some() {
        ui.visuals_mut().selection.bg_fill = Color32::from_rgba_unmultiplied(55, 150, 234, 76);
    }
    let opening = edit.caret.take();
    if let Some((offset, count, fraction)) = opening {
        use egui::text::{CCursor, CCursorRange};
        let caret = if let Some(g) = &fixed {
            let row = &g.rows[0];
            let right = if let Some((page, scale, ..)) = proof
                && edit.words.len() == 1
            {
                let [l, _, r, _] = page.words[edit.words.start].bounds;
                (r - l) * scale
            } else {
                row.x_offset(offset + count)
            };
            let x = egui::lerp(row.x_offset(offset)..=right, fraction);
            row.char_at(x).clamp(offset, offset + count)
        } else {
            let token: String = edit.printed.chars().skip(offset).take(count).collect();
            let galley = ui.fonts(|f| f.layout_no_wrap(token, font.clone(), LIGHT.ink));
            offset
                + galley
                    .cursor_from_pos(vec2(fraction * galley.size().x, galley.size().y / 2.))
                    .index
        };
        let mut state = egui::text_edit::TextEditState::default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(caret))));
        state.store(ui.ctx(), id);
        ui.memory_mut(|m| m.request_focus(id));
    }
    let commit_key =
        !edit.composing && !ui.input(|i| i.events.iter().any(|v| matches!(v, egui::Event::Ime(_))));
    let mut candidate = crate::app::writing::candidate(ui, id, edit.composing, &edit.text);
    let mask = ui.painter().add(egui::Shape::Noop);
    let mut background = egui::Shape::Noop;
    let mut layout = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _: f32| {
        let text = text.as_str();
        if let (Some(g), Some((_, _, line, texture))) = (&fixed, proof) {
            if text == g.text() {
                background = egui::Shape::Noop;
                return g.clone();
            }
            let (galley, shape) = line.draft(ui, texture, g, text);
            background = shape;
            return galley;
        }
        ui.fonts(|f| f.layout_no_wrap(text.to_owned(), font.clone(), ui.visuals().text_color()))
    };
    let text = candidate.as_mut().map_or(&mut edit.text, |c| &mut c.text);
    #[cfg(target_os = "macos")]
    let restored = !edit.composing
        && ui.memory(|m| m.has_focus(id))
        && crate::app::writing::edit_history(ui, id, text);
    let editor = egui::TextEdit::singleline(text)
        .font(font.clone())
        .layouter(&mut layout)
        .frame(edit.docked)
        .margin(egui::Margin::ZERO)
        .return_key(None)
        .desired_width(width);
    let out = crate::app::writing::show_editor(ui, id, opening.is_some(), editor);
    ui.painter().set(mask, background);

    if let Some(c) = candidate {
        ui.data_mut(|d| d.insert_temp(id, c));
        return (false, false, false);
    }
    // Keep the same TextEdit ID and caret when the replacement no longer
    // fits before the next printed run. The dock is drawn on the next frame.
    let changed = out.response.changed();
    #[cfg(target_os = "macos")]
    let changed = changed || restored;
    if !edit.docked && changed && out.galley.size().x > width {
        edit.docked = true;
        ui.ctx().request_repaint();
    }
    let key = |k| {
        commit_key
            && (out.response.has_focus() || out.response.lost_focus())
            && ui.input(|i| i.key_pressed(k))
    };
    (changed, key(egui::Key::Enter), key(egui::Key::Escape))
}

pub(super) fn select_word(
    ui: &egui::Ui,
    e: &mut Editor,
    index: usize,
    fraction: f32,
) -> Result<()> {
    if !e.move_caret(index, fraction)? {
        let id = editing_id(e);
        ui.memory_mut(|m| m.surrender_focus(id));
    }
    e.paper_cursor = true;
    Ok(())
}

// Ordinary edits stay on the printed line. Reflow only for structural edits
// that a single-line field cannot represent.
pub(super) fn start_block(ui: &egui::Ui, e: &mut Editor, page: &Page, paper: Rect, id: egui::Id) {
    let Some(edit) = &e.inline else { return };
    if e.reviewing
        || edit.docked
        || edit.composing
        || edit.caret.is_some()
        || edit.text != edit.printed
        || e.draft != e.base
        || !ui.memory(|m| m.has_focus(id))
    {
        return;
    }
    let Some(selection) =
        egui::TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range())
    else {
        return;
    };
    let at = selection.primary.index;
    if !selection.is_empty()
        || !ui.input(|i| {
            i.key_pressed(egui::Key::Enter)
                || (at == 0 && i.key_pressed(egui::Key::Backspace))
                || (at == edit.text.chars().count() && i.key_pressed(egui::Key::Delete))
        })
    {
        return;
    }
    let start = edit.range.start;
    let n = e.draft[..start].bytes().filter(|b| *b == b'\n').count() + 1;
    let Some(range) = mapping::line_range(&e.draft, n) else {
        return;
    };
    let Some(offset) =
        crate::tex::blocks::paper_text(&e.draft, range.clone(), e.file != e.main, start)
    else {
        return;
    };
    let Some(anchor) = crate::editor::PaperBlock::line_band(page, &e.draft, n, edit.words.start)
    else {
        return;
    };
    if !page.allows_block(anchor) {
        return;
    }
    let scale = paper.width() / page.size[0];
    let font = PaperLine::new(ui, page, edit.words.clone(), paper, scale).font;
    let font_size = font.size / scale / crate::tex::blocks::source_scale(&e.draft[range.clone()]);
    e.block = Some(crate::editor::PaperBlock {
        range,
        whole_body: false,
        anchor,
        font_size,
        caret: Some(offset + selection.primary.index),
        original: e.draft.clone(),
    });
    e.inline = None;
}
