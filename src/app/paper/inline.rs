use crate::{
    app::{editing::editing_id, theme::INK},
    editor::Editor,
    typeset::mapping::{self, Page},
};
use anyhow::Result;
use eframe::egui::{self, Color32, FontId, Rect, pos2, vec2};

/// Calibrate the editable font from the PDF advances at the current zoom.
/// Unmodified text continues to use the original PDF pixels.
pub(super) struct PaperLine {
    pub(super) ink: Rect,
    pub(super) field: Rect,
    pub(super) font: FontId,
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
                        INK,
                    );
                    glyphs = glyphs.union(word.mesh_bounds);
                    word.size().x
                })
                .sum()
        });
        let advances: f32 = row.iter().map(|w| bounds(w).width()).sum();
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
        let field = Rect::from_min_size(
            pos2(ink.left(), ink.center().y - center),
            vec2((right - ink.left()).max(ink.width()), height),
        );
        // Include antialiasing at the raster edge within the verified clear band.
        let ink = ink.expand(scale.min(1. / ui.ctx().pixels_per_point()));
        Self { ink, field, font }
    }
}

// The unmodified proof is already painted. Give the invisible TextEdit the
// same caret stops for hit-testing, double-click selection and IME placement.
fn proof_layout(
    ui: &egui::Ui,
    page: &Page,
    words: std::ops::Range<usize>,
    text: &str,
    font: FontId,
    scale: f32,
) -> std::sync::Arc<egui::Galley> {
    use std::sync::Arc;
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
                    INK,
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
    proof: Option<(&Page, f32)>,
) -> (bool, bool, bool) {
    let fixed = proof
        .filter(|_| !edit.docked && edit.text == edit.proof_text)
        .map(|(page, scale)| {
            proof_layout(
                ui,
                page,
                edit.words.clone(),
                &edit.text,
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
            let right = if let Some((page, scale)) = proof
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
            let galley = ui.fonts(|f| f.layout_no_wrap(token, font.clone(), INK));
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
    let original = &edit.proof_text;
    let mut layout = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _: f32| {
        let text = text.as_str();
        if let Some(g) = &fixed
            && text == original
        {
            return g.clone();
        }
        let color = if !edit.docked && text == original {
            Color32::TRANSPARENT
        } else if edit.docked {
            ui.visuals().text_color()
        } else {
            Color32::BLACK
        };
        ui.fonts(|f| f.layout_no_wrap(text.to_owned(), font.clone(), color))
    };
    let text = candidate.as_mut().map_or(&mut edit.text, |c| &mut c.text);
    let editor = egui::TextEdit::singleline(text)
        .font(font.clone())
        .layouter(&mut layout)
        .frame(edit.docked)
        .margin(egui::Margin::ZERO)
        .return_key(None)
        .desired_width(width);
    let out = crate::app::writing::show_editor(ui, id, opening.is_some(), editor);

    if let Some(c) = candidate {
        ui.data_mut(|d| d.insert_temp(id, c));
        return (false, false, false);
    }
    // Keep the same TextEdit ID and caret when the replacement no longer
    // fits before the next printed run. The dock is drawn on the next frame.
    if !edit.docked && out.response.changed() && out.galley.size().x > width {
        edit.docked = true;
        ui.ctx().request_repaint();
    }
    let key = |k| {
        commit_key
            && (out.response.has_focus() || out.response.lost_focus())
            && ui.input(|i| i.key_pressed(k))
    };
    (
        out.response.changed(),
        key(egui::Key::Enter),
        key(egui::Key::Escape),
    )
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
