use crate::{
    app::{
        editing::{View, editing_id},
        theme::INK,
    },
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
        let measured: f32 = ui.fonts(|f| {
            row.iter()
                .map(|w| {
                    f.layout_no_wrap(
                        mapping::printed(&w.text),
                        FontId::new(32., family.clone()),
                        INK,
                    )
                    .size()
                    .x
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
        let field = Rect::from_min_size(
            pos2(ink.left(), ink.center().y - height * 0.5),
            vec2((right - ink.left()).max(ink.width()), height),
        );
        Self { ink, field, font }
    }
}

pub(super) fn inline_input(
    ui: &mut egui::Ui,
    id: egui::Id,
    edit: &mut crate::editor::Inline,
    font: FontId,
    width: f32,
) -> (bool, bool, bool) {
    let opening = edit.caret.take();
    if let Some((offset, count, fraction)) = opening {
        use egui::text::{CCursor, CCursorRange};
        let token: String = edit.printed.chars().skip(offset).take(count).collect();
        let galley = ui.fonts(|f| f.layout_no_wrap(token, font.clone(), INK));
        let caret = galley
            .cursor_from_pos(vec2(fraction * galley.size().x, galley.size().y / 2.))
            .index;
        let mut state = egui::text_edit::TextEditState::default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(offset + caret))));
        state.store(ui.ctx(), id);
        ui.memory_mut(|m| m.request_focus(id));
    }
    let mut ime_event = false;
    ui.input(|i| {
        for event in &i.events {
            if let egui::Event::Ime(event) = event {
                ime_event = true;
                edit.composing =
                    matches!(event, egui::ImeEvent::Enabled | egui::ImeEvent::Preedit(_));
            }
        }
    });
    let commit_key = !ime_event && !edit.composing;
    let original = &edit.proof_text;
    let mut layout = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _: f32| {
        let text = text.as_str();
        let color = if !edit.docked && text == original {
            Color32::TRANSPARENT
        } else if edit.docked {
            ui.visuals().text_color()
        } else {
            Color32::BLACK
        };
        ui.fonts(|f| f.layout_no_wrap(text.to_owned(), font.clone(), color))
    };
    let out = egui::TextEdit::singleline(&mut edit.text)
        .id(id)
        .font(font.clone())
        .layouter(&mut layout)
        .frame(edit.docked)
        .margin(egui::Margin::ZERO)
        .return_key(None)
        .desired_width(width)
        .show(ui);

    let key = |k| {
        commit_key
            && (out.response.has_focus() || out.response.lost_focus())
            && ui.input(|i| i.key_pressed(k))
    };
    (
        out.response.changed() || ime_event,
        key(egui::Key::Enter),
        key(egui::Key::Escape),
    )
}

pub(super) fn select_word(
    ui: &egui::Ui,
    e: &mut Editor,
    view: &mut View,
    page: &Page,
    paper: Rect,
    index: usize,
    fraction: f32,
) -> Result<()> {
    let mapped = e.move_caret(index, fraction)?;
    if !mapped {
        *view = View::Split;
        let id = editing_id(e);
        ui.memory_mut(|m| m.surrender_focus(id));
    } else if !e.reviewing
        && let Some(edit) = &e.inline
        && !edit.docked
        && let Some(token) = e.jump.as_ref()
        && let Some((_, count, _)) = edit.caret
    {
        let n = e.draft[..token.start]
            .bytes()
            .filter(|b| *b == b'\n')
            .count()
            + 1;
        if let Some(linespan) = mapping::line_range(&e.draft, n)
            && let Some(offset) = crate::tex::blocks::paper_text(
                &e.draft,
                linespan.clone(),
                e.file != e.main,
                token.start,
            )
        {
            let scale = paper.width() / page.size[0];
            let font = PaperLine::new(ui, page, index..index + 1, paper, scale).font;
            let w = &page.words[index];
            let galley =
                ui.fonts(|f| f.layout_no_wrap(mapping::printed(&w.text), font.clone(), INK));
            let at = galley
                .cursor_from_pos(vec2(fraction * galley.size().x, galley.size().y / 2.))
                .index
                .min(count);
            let font_size =
                font.size / scale / crate::tex::blocks::source_scale(&e.draft[linespan.clone()]);
            if let Some(anchor) = crate::editor::PaperBlock::line_band(page, &e.draft, n, index)
                && page.allows_block(anchor)
            {
                e.block = Some(crate::editor::PaperBlock {
                    range: linespan,
                    whole_body: false,
                    anchor,
                    font_size,
                    caret: Some(offset + at),
                    original: e.draft.clone(),
                });
                e.inline = None;
            }
        }
    }
    e.paper_cursor = true;
    Ok(())
}
