pub use crate::workspace::App;
use crate::{
    editor::Editor,
    workspace::View,
    writing::{self, Format},
};
use anyhow::Result;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, RichText, Sense, pos2, vec2};
use std::{fs, path::PathBuf, time::Duration};

const INK: Color32 = Color32::from_rgb(35, 45, 42);
const MUTED: Color32 = Color32::from_rgb(166, 181, 192);
pub(crate) const GREEN: Color32 = Color32::from_rgb(30, 109, 87);
const DESK: Color32 = Color32::from_rgb(208, 214, 218);
pub(crate) const CHROME: Color32 = Color32::from_rgb(33, 37, 41);
pub(crate) const PANEL: Color32 = Color32::from_rgb(40, 45, 49);

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, entry: Option<PathBuf>) -> Self {
        let ctx = &cc.egui_ctx;
        let mut fonts = egui::FontDefinitions::default();
        let system_fonts = [
            "C:/Windows/Fonts/Deng.ttf",
            "C:/Windows/Fonts/msyh.ttc",
            "/System/Library/Fonts/PingFang.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        ];
        if let Some(data) = system_fonts.iter().find_map(|p| fs::read(p).ok()) {
            fonts
                .font_data
                .insert("system-cjk".into(), egui::FontData::from_owned(data).into());
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts
                    .families
                    .get_mut(&family)
                    .unwrap()
                    .push("system-cjk".into());
            }
        }
        let mut paper_fonts = Vec::new();
        if let Ok(paths) = crate::typeset::command("kpsewhich")
            .args(["lmroman10-regular.otf", "FandolSong-Regular.otf"])
            .output()
        {
            for path in String::from_utf8_lossy(&paths.stdout).lines() {
                if let Ok(bytes) = fs::read(path.trim()) {
                    paper_fonts.push(path.to_owned());
                    fonts
                        .font_data
                        .insert(path.into(), egui::FontData::from_owned(bytes).into());
                }
            }
        }
        paper_fonts.extend(
            fonts.families[&egui::FontFamily::Proportional]
                .iter()
                .cloned(),
        );
        fonts
            .families
            .insert(egui::FontFamily::Name("paper".into()), paper_fonts);
        ctx.set_fonts(fonts);
        let mut style = (*ctx.style()).clone();
        style.visuals = egui::Visuals::dark();
        style.visuals.panel_fill = PANEL;
        style.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(213, 223, 231);
        style.visuals.widgets.inactive.fg_stroke.color = Color32::from_rgb(225, 232, 237);
        style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(53, 59, 64);
        style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(65, 73, 79);
        style.visuals.widgets.noninteractive.bg_stroke.color = Color32::from_rgb(65, 72, 78);
        style.visuals.extreme_bg_color = Color32::from_rgb(27, 31, 35);
        style.visuals.hyperlink_color = Color32::from_rgb(134, 215, 192);
        style.visuals.text_cursor.stroke.color = Color32::from_rgb(141, 226, 199);
        style.visuals.selection.bg_fill = Color32::from_rgb(50, 99, 93);
        style.visuals.window_fill = PANEL;
        style.spacing.item_spacing = vec2(7., 5.);
        style.spacing.button_padding = vec2(10., 5.);
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(15.));
        style
            .text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(14.));
        ctx.set_style(style);
        Self::start(ctx, entry)
    }
}

pub(crate) fn place_cursor(
    out: &mut egui::text_edit::TextEditOutput,
    text: &str,
    range: std::ops::Range<usize>,
    ui: &egui::Ui,
    focus: bool,
) {
    use egui::text::{CCursor, CCursorRange};
    if range.end > text.len()
        || !text.is_char_boundary(range.start)
        || !text.is_char_boundary(range.end)
    {
        return;
    }
    let a = CCursor::new(text[..range.start].chars().count());
    let b = CCursor::new(text[..range.end].chars().count());
    out.state
        .cursor
        .set_char_range(Some(CCursorRange::two(a, b)));
    out.state.clone().store(ui.ctx(), out.response.id);
    if focus {
        out.response.request_focus();
    }
    let cursor = out.galley.from_ccursor(a);
    ui.scroll_to_rect(
        out.galley
            .pos_from_cursor(&cursor)
            .translate(out.galley_pos.to_vec2()),
        Some(egui::Align::Center),
    );
}

/// Calibrate the editable font from the PDF advances at the current zoom.
/// Unmodified text continues to use the original PDF pixels.
struct PaperLine {
    ink: Rect,
    field: Rect,
    font: FontId,
}
impl PaperLine {
    fn new(
        ui: &egui::Ui,
        page: &crate::mapping::Page,
        words: std::ops::Range<usize>,
        paper: Rect,
        scale: f32,
    ) -> Self {
        let bounds = |w: &crate::mapping::Word| {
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
                        crate::mapping::printed(&w.text),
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

fn proof_toolbar(ui: &mut egui::Ui, e: &mut Editor, zoom: &mut f32) -> Result<bool> {
    let mut refresh = false;
    let mut export = false;
    let mut page = e.page + 1;
    let pages = e.edition.as_ref().map_or(0, |d| d.pages.len());
    egui::Frame::new()
        .fill(PANEL)
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().button_padding = vec2(6., 2.);
                ui.spacing_mut().item_spacing.x = 4.;
                refresh = ui
                    .add(
                        egui::Button::new(RichText::new("重新排版").color(Color32::WHITE))
                            .fill(GREEN),
                    )
                    .on_hover_text("Ctrl+Enter")
                    .clicked();
                export = ui
                    .add_enabled(
                        e.reviewing
                            || !e.pending
                                && !e.dirty()
                                && e.error.is_none()
                                && !e.conflict
                                && e.inline.is_none()
                                && pages > 0,
                        egui::Button::new(if e.reviewing {
                            "导出已接受稿"
                        } else {
                            "导出 PDF"
                        }),
                    )
                    .clicked();
                ui.separator();
                let can_nav = pages > 1 && !e.pending && e.raster_ready;
                if ui
                    .add_enabled(can_nav && page > 1, egui::Button::new("‹"))
                    .on_hover_text("上一页")
                    .clicked()
                {
                    page -= 1;
                }
                if pages > 0 {
                    ui.add_enabled(
                        can_nav,
                        egui::DragValue::new(&mut page).range(1..=pages).speed(0.1),
                    )
                    .on_hover_text("输入页码");
                    ui.small(format!("/ {pages}"));
                }
                if ui
                    .add_enabled(can_nav && page < pages, egui::Button::new("›"))
                    .on_hover_text("下一页")
                    .clicked()
                {
                    page += 1;
                }
                ui.separator();
                if ui.small_button("−").clicked() {
                    *zoom = (*zoom - 0.15).max(0.55);
                }
                if ui
                    .small_button(format!("{:.0}%", *zoom * 100.))
                    .on_hover_text("适合宽度")
                    .clicked()
                {
                    *zoom = 1.;
                }
                if ui.small_button("+").clicked() {
                    *zoom = (*zoom + 0.15).min(2.5);
                }
                if e.block.is_some() && ui.small_button("完成编辑").clicked() {
                    e.block = None;
                }
            });
        });
    if refresh {
        e.refresh()?;
    }
    if page != e.page + 1 {
        e.apply()?;
        e.block = None;
        e.page = page - 1;
        e.load_page();
    }
    Ok(export)
}

fn inline_input(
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
            .ccursor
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
    let mut layout = |ui: &egui::Ui, text: &str, _: f32| {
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

fn page_view(
    ui: &mut egui::Ui,
    e: &mut Editor,
    zoom: &mut f32,
    view: &mut View,
    format: Option<Format>,
    notes: &mut crate::review::Review,
) -> Result<()> {
    if e.reviewing {
        let mut jump = None;
        let mut decision = None;
        for c in &e.revisions.pending {
            let unplaced = e
                .edition
                .as_ref()
                .and_then(|d| d.review_marks.iter().find(|m| &m.change == c))
                .map_or(!e.pending, |m| m.new.is_empty());
            if !unplaced {
                continue;
            }
            ui.push_id(&c.id, |ui| {
                ui.collapsing(format!("源码修订 · {}", c.file.display()), |ui| {
                    if !c.old.is_empty() {
                        ui.monospace(format!("− {}", c.old.trim_end()));
                    }
                    if !c.new.is_empty() {
                        ui.monospace(format!("+ {}", c.new.trim_end()));
                    }
                    if let Some(accept) =
                        crate::review::decisions(ui, !e.composing && !e.conflict && !e.dirty())
                    {
                        decision = Some((c.clone(), accept));
                    }
                    if ui.small_button("在源码中查看").clicked() {
                        jump = Some(c.clone());
                    }
                })
            });
        }
        if let Some((c, accept)) = decision {
            e.decide(&c, accept)?;
            return Ok(());
        }
        if let Some(c) = jump {
            e.flush()?;
            e.block = None;
            e.switch(&c.file)?;
            e.jump = e
                .revisions
                .spans(&e.file, &e.accepted_text)
                .into_iter()
                .find(|(ch, _)| ch.id == c.id)
                .map(|(_, r)| r);
            *view = View::Split;
            return Ok(());
        }
    }
    let Some(doc) = e.edition.clone() else {
        if let Some(cover) = &e.first_page
            && e.error.is_none()
        {
            let width = (ui.available_width() - 36.).clamp(160., 850.) * *zoom;
            let size = cover.size_vec2() * (width / cover.size_vec2().x);
            egui::ScrollArea::both().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.small("首轮预览 · 正在完成引用与排版");
                    ui.image((cover.id(), size));
                });
            });
            return Ok(());
        }
        ui.add_space(35.);
        ui.vertical_centered(|ui| {
            if let Some(error) = &e.error {
                ui.strong(error.lines().next().unwrap_or("无法完成排版预览"));
                ui.label("详细信息见下方日志");
            } else {
                ui.spinner();
                ui.label("正在编译第一页…");
            }
        });
        return Ok(());
    };
    let page = &doc.pages[e.page];
    let fit = (ui.available_width() - 36.).clamp(160., 850.);
    let size = vec2(fit * *zoom, fit * *zoom * page.size[1] / page.size[0]);
    let mut click = None;
    let mut enter = false;
    let mut escape = false;
    let mut changed = false;
    let id = egui::Id::new(("paper-edit", &e.root, &e.file, e.edit_epoch, e.page));
    if !e.reviewing
        && let Some(edit) = &mut e.inline
        && edit.docked
    {
        ui.horizontal(|ui| {
            ui.label("页面文字");
            let width = (ui.available_width() - 65.).max(60.);
            (changed, enter, escape) = inline_input(ui, id, edit, FontId::proportional(15.), width);
            enter |= ui
                .add_enabled(!edit.composing, egui::Button::new("完成"))
                .clicked();
        });
    }
    let annotations = if e.reviewing {
        notes.paper_notes(&doc, e.page)
    } else {
        Vec::new()
    };
    let sheet = crate::review_paper::Sheet::new(ui, &doc, e, size.x);
    let mut decision = None;
    let mut paper = Rect::NOTHING;
    egui::ScrollArea::both()
        .id_salt(("paper-scroll", e.page))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(12.);
            ui.horizontal_top(|ui| {
                ui.add_space(((ui.available_width() - size.x) * 0.5 - 5.).max(5.));
                let (whole, response) =
                    ui.allocate_exact_size(size + vec2(0., sheet.extra()), Sense::click());
                let rect = Rect::from_min_size(whole.min, size);
                paper = rect;
                if response.clicked() {
                    e.paper_cursor = true;
                }
                ui.painter().rect_filled(
                    whole.translate(vec2(1., 2.)),
                    0.,
                    Color32::from_gray(195),
                );
                ui.painter().rect_filled(whole, 0., Color32::WHITE);
                let Some(texture) = &e.texture else {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "正在绘制页面…",
                        FontId::proportional(14.),
                        MUTED,
                    );
                    return;
                };
                decision = sheet.paint(ui, e, &doc, rect, texture.id());
                let scale = size.x / page.size[0];
                if let Some((p, b, time)) = e.highlight
                    && p == e.page
                    && time.elapsed() < Duration::from_secs(4)
                {
                    let rect = sheet.paper_at(rect, b[1]);
                    let area = Rect::from_min_max(
                        rect.min + vec2(b[0], b[1]) * scale,
                        rect.min + vec2(b[2], b[3]) * scale,
                    );
                    ui.painter().rect_filled(
                        area.expand(2.),
                        2.,
                        Color32::from_rgba_unmultiplied(37, 157, 127, 65),
                    );
                    if time.elapsed() < Duration::from_millis(450) {
                        ui.scroll_to_rect(area, Some(egui::Align::Center));
                    }
                }
                for (index, b) in &annotations {
                    let origin = sheet.paper_at(rect, b[1]).min;
                    notes.underline(
                        ui,
                        *index,
                        Rect::from_min_max(
                            origin + vec2(b[0], b[1]) * scale,
                            origin + vec2(b[2], b[3]) * scale,
                        ),
                    );
                }
                if response.clicked() {
                    notes.caret_screen = response.interact_pointer_pos();
                }
                let pointer_on_page = ui.rect_contains_pointer(whole);
                if let Some(mut b) = e.block.take() {
                    let rect = sheet.paper_at(rect, b.anchor[1]);
                    let pos = rect.min + vec2(b.anchor[0], b.anchor[1]) * scale;
                    let width = (rect.right() - pos.x - rect.width() * 0.11).max(80.);
                    let texture_id = texture.id();
                    ui.painter().rect_filled(
                        Rect::from_min_max(
                            pos2(rect.left(), pos.y - 3.),
                            if sheet.extra() > 0. {
                                pos2(rect.right(), rect.top() + b.anchor[2] * scale + 2.)
                            } else {
                                rect.right_bottom()
                            },
                        ),
                        0.,
                        Color32::WHITE,
                    );
                    let tail = ui.painter().add(egui::Shape::Noop);
                    let bounds = Rect::from_min_size(pos - vec2(3., 2.), vec2(width, 20.));
                    let opening = b.caret.take();
                    let id = egui::Id::new((
                        "proof-block",
                        &e.root,
                        &e.file,
                        e.edit_epoch,
                        b.range.start,
                    ));
                    let panel = ui.scope_builder(egui::UiBuilder::new().max_rect(bounds), |ui| {
                        egui::Frame::new()
                            .fill(Color32::WHITE)
                            .inner_margin(3)
                            .show(ui, |ui| {
                                ui.set_width((width - 6.).max(60.));
                                let field = writing::BlockField {
                                    id,
                                    focus: opening.is_some() || format.is_some(),
                                    format,
                                    font: Some(FontId::new(
                                        (b.font_size * scale).max(5.),
                                        egui::FontFamily::Name("paper".into()),
                                    )),
                                    caret: opening,
                                };
                                b.range.end = writing::edit_block(ui, e, b.range.clone(), field);
                            });
                    });
                    // Move the untouched part of the proof below the live field.
                    // Reuse its original pixels until TeX supplies the next page.
                    let old_bottom = (rect.top() + b.anchor[2] * scale + 1.).min(rect.bottom());
                    let new_bottom = panel.response.rect.bottom() + 1.;
                    let height = (rect.bottom() - old_bottom).min(rect.bottom() - new_bottom);
                    if height > 0. && sheet.extra() == 0. {
                        let target = Rect::from_min_size(
                            pos2(rect.left(), new_bottom),
                            vec2(rect.width(), height),
                        );
                        let top = (old_bottom - rect.top()) / rect.height();
                        let uv = Rect::from_min_max(
                            pos2(0., top),
                            pos2(1., top + height / rect.height()),
                        );
                        ui.painter().set(
                            tail,
                            egui::Shape::image(texture_id, target, uv, Color32::WHITE),
                        );
                    }
                    let cancel = ui.memory(|m| m.has_focus(id))
                        && !e.composing
                        && ui.input(|i| {
                            i.key_pressed(egui::Key::Escape)
                                && !i.events.iter().any(|v| matches!(v, egui::Event::Ime(_)))
                        });
                    if cancel && !e.conflict {
                        e.draft = b.original;
                        e.edited(false);
                    } else if opening.is_some()
                        || !ui.input(|i| {
                            i.pointer.primary_clicked()
                                && i.pointer.interact_pos().is_some_and(|p| {
                                    rect.contains(p)
                                        && pointer_on_page
                                        && !panel.response.rect.contains(p)
                                })
                        })
                    {
                        e.block = Some(b);
                    }
                    return;
                }
                let box_for = |w: &crate::mapping::Word| {
                    let [x, y, r, b] = w.bounds;
                    let rect = sheet.paper_at(rect, y);
                    Rect::from_min_max(
                        rect.min + vec2(x * scale, y * scale),
                        rect.min + vec2(r * scale, b * scale),
                    )
                };
                let word_at = |pos: Pos2| {
                    page.words
                        .iter()
                        .enumerate()
                        .map(|(i, w)| (i, box_for(w)))
                        .filter(|(_, r)| r.contains(pos))
                        .min_by(|(_, a), (_, b)| {
                            (a.center().y - pos.y)
                                .abs()
                                .total_cmp(&(b.center().y - pos.y).abs())
                        })
                        .map(|(i, r)| (i, (pos.x - r.left()) / r.width().max(0.1)))
                };
                if e.inline.is_none() {
                    if let Some((old, new, ink)) = &e.live_image {
                        let bounds = |b: &[f32; 4]| {
                            Rect::from_min_max(
                                rect.min + vec2(b[0], b[1]) * scale,
                                rect.min + vec2(b[2], b[3]) * scale,
                            )
                        };
                        ui.painter().rect_filled(bounds(old), 0., Color32::WHITE);
                        ui.painter().image(
                            ink.id(),
                            bounds(new),
                            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                            Color32::WHITE,
                        );
                    } else if sheet.extra() == 0.
                        && let Some((words, t)) = &e.echo
                        && page.words.get(words.clone()).is_some()
                    {
                        let line = PaperLine::new(
                            ui,
                            page,
                            words.clone(),
                            sheet.paper_at(rect, page.words[words.start].bounds[1]),
                            scale,
                        );
                        let galley =
                            ui.painter()
                                .layout_no_wrap(t.clone(), line.font, Color32::BLACK);
                        let at = pos2(line.ink.left(), line.ink.center().y - galley.size().y * 0.5);
                        let painted = line.ink.union(Rect::from_min_size(at, galley.size()));
                        let area = [
                            (painted.left() - rect.left()) / scale,
                            (painted.top() - rect.top()) / scale,
                            (painted.right() - rect.left()) / scale,
                            (painted.bottom() - rect.top()) / scale,
                        ];
                        // Keep the proof legible while a wider replacement is being set.
                        // Never paint half a word or cover text from a neighbouring column.
                        if painted.right() <= line.field.right()
                            && page.paint.get().is_some_and(|p| p.allows(area))
                            && !page.words.iter().enumerate().any(|(i, w)| {
                                !words.contains(&i) && painted.contains(box_for(w).center())
                            })
                        {
                            ui.painter().rect_filled(line.ink, 0., Color32::WHITE);
                            ui.painter().galley(at, galley, Color32::BLACK);
                        }
                    }
                    if let Some(pos) = response
                        .interact_pointer_pos()
                        .or_else(|| response.hover_pos())
                        && let Some(hit) = word_at(pos)
                    {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                        if response.clicked() && e.raster_ready && !e.pending {
                            click = Some(hit);
                        }
                    } else if response.clicked()
                        && e.raster_ready
                        && !e.pending
                        && !e.conflict
                        && let Some(range) = writing::body(&e.draft, e.file != e.main)
                        && range.is_empty()
                    {
                        e.block = Some(crate::editor::PaperBlock {
                            range,
                            anchor: [
                                page.size[0] * 0.13,
                                page.size[1] * 0.10,
                                page.size[1] * 0.10 + 12.,
                            ],
                            font_size: 11.,
                            caret: Some(0),
                            original: e.draft.clone(),
                        });
                    }
                } else if let Some(edit) = &mut e.inline {
                    if edit.docked && !e.reviewing {
                        if response.clicked() && !edit.composing {
                            enter = true;
                            click = response.interact_pointer_pos().and_then(word_at);
                        }
                        return;
                    }
                    let mut line = PaperLine::new(
                        ui,
                        page,
                        edit.words.clone(),
                        sheet.paper_at(rect, page.words[edit.words.start].bounds[1]),
                        scale,
                    );
                    if edit.docked {
                        line.field.max.x = (line.ink.right() + 20.)
                            .max(line.field.left() + 75.)
                            .min(rect.right());
                        ui.painter().rect_filled(line.field, 2., Color32::WHITE);
                    }
                    let mask = ui.painter().add(egui::Shape::Noop);
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(line.field)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                        |ui| {
                            ui.shrink_clip_rect(line.field.expand(1.));
                            let opening = edit.caret.is_some();
                            (changed, enter, escape) =
                                inline_input(ui, id, edit, line.font.clone(), line.field.width());
                            if edit.text != edit.proof_text {
                                ui.painter().set(
                                    mask,
                                    egui::Shape::rect_filled(line.ink, 0., Color32::WHITE),
                                );
                            }
                            if !opening
                                && !edit.composing
                                && ui.input(|i| {
                                    i.pointer.primary_clicked()
                                        && i.pointer.interact_pos().is_some_and(|p| {
                                            whole.contains(p)
                                                && pointer_on_page
                                                && !line.field.contains(p)
                                        })
                                })
                            {
                                enter = true;
                                if response.clicked() {
                                    click = response.interact_pointer_pos().and_then(word_at);
                                }
                            }
                        },
                    );
                }
            });
            ui.add_space(16.);
        });
    if let Some((c, accept)) = decision {
        e.decide(&c, accept)?;
        return Ok(());
    }
    if changed {
        e.inline_changed();
    }
    if escape {
        e.cancel_inline()?;
    } else if let Some((index, fraction)) = click {
        let mapped = e.move_caret(index, fraction)?;
        if !mapped {
            *view = View::Split;
            let id = crate::workspace::editing_id(e, View::Source);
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
            if let Some(linespan) = crate::mapping::line_range(&e.draft, n)
                && let Some(offset) = crate::blocks::paper_text(
                    &e.draft,
                    linespan.clone(),
                    e.file != e.main,
                    token.start,
                )
            {
                let scale = paper.width() / page.size[0];
                let font = PaperLine::new(ui, page, index..index + 1, paper, scale).font;
                let w = &page.words[index];
                let galley = ui.fonts(|f| {
                    f.layout_no_wrap(crate::mapping::printed(&w.text), font.clone(), INK)
                });
                let at = galley
                    .cursor_from_pos(vec2(fraction * galley.size().x, galley.size().y / 2.))
                    .ccursor
                    .index
                    .min(count);
                let font_size =
                    font.size / scale / crate::blocks::source_scale(&e.draft[linespan.clone()]);
                if let Some(anchor) = crate::editor::PaperBlock::line_band(page, &e.draft, n, index)
                    && page.allows_block(anchor)
                {
                    e.block = Some(crate::editor::PaperBlock {
                        range: linespan,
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
    } else if enter {
        e.apply()?;
    }
    Ok(())
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(120));
        self.begin(ctx);
        self.header(ctx);
        if let Some(msg) = self.message.clone() {
            egui::TopBottomPanel::top("message").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(&msg);
                    if ui.small_button("关闭").clicked() {
                        self.message = None;
                    }
                });
            });
        }
        let allow_page_transition =
            !self.inserting() && ctx.memory(|m| m.top_modal_layer().is_none());
        if let Some(e) = &mut self.editor {
            egui::TopBottomPanel::bottom("status")
                .frame(
                    egui::Frame::new()
                        .fill(PANEL)
                        .inner_margin(egui::Margin::symmetric(14, 5)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if e.reviewing {
                            ui.label(
                                RichText::new("审阅中")
                                    .strong()
                                    .color(Color32::from_rgb(119, 205, 175)),
                            );
                            ui.separator();
                        }
                        if e.pending && e.error.is_none() {
                            ui.spinner();
                        }
                        let state = if e.conflict {
                            "存在外部修改"
                        } else if e.error.is_some() {
                            "排版问题"
                        } else if e.untitled.is_some() {
                            "未命名稿件"
                        } else if e.dirty() {
                            "正在保存"
                        } else {
                            "已保存"
                        };
                        ui.label(RichText::new(state).small().color(MUTED));
                        let note = if e.pending && e.error.is_none() {
                            "正在排版"
                        } else if e.untitled.is_some() && e.status.starts_with("已保存") {
                            ""
                        } else {
                            &e.status
                        };
                        if !note.is_empty() && note != state {
                            ui.separator();
                            ui.label(RichText::new(note).small().color(MUTED));
                        }
                        if e.error.is_some() {
                            ui.toggle_value(&mut self.details, "查看日志");
                        }
                    });
                    if self.details
                        && let Some(error) = &e.error
                    {
                        egui::ScrollArea::vertical()
                            .max_height(140.)
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                ui.monospace(error);
                            });
                    }
                });
            if e.conflict {
                egui::TopBottomPanel::top("conflict").show(ctx, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("文件已在外部修改，当前草稿已保留。");
                        if ui.button("草稿另存为…").clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .set_file_name("draft.tex")
                                .save_file()
                        {
                            let mut draft = e.draft.clone();
                            if let Some(edit) = &e.inline {
                                draft = edit.draft_source();
                            }
                            if path
                                .canonicalize()
                                .ok()
                                .is_some_and(|p| p == e.root.join(&e.file))
                            {
                                self.message = Some("请选择不同的文件名，保留外部修改。".into());
                            } else if let Err(err) = fs::write(path, draft) {
                                self.message = Some(err.to_string());
                            }
                        }
                        if ui.button("采用磁盘版本").clicked()
                            && let Err(err) = e.reload()
                        {
                            self.message = Some(err.to_string());
                        }
                    });
                });
            }
            if e.reviewing
                && let Err(err) = self.nav.reviews.sync(e)
            {
                self.message = Some(err.to_string());
            }
        }
        self.activity_bar(ctx);
        if let Some(e) = &mut self.editor {
            let w = ctx.available_rect().width();
            if self.prefs.sidebar {
                egui::SidePanel::left("project-navigation")
                    .default_width(206.)
                    .width_range(147.0..=(w * 0.34).max(147.))
                    .frame(egui::Frame::new().fill(PANEL).inner_margin(9))
                    .show(ctx, |ui| {
                        ui.set_width(ui.available_width());
                        if let Err(err) = self.nav.pane(ui, e, &mut self.view, &mut self.versions) {
                            self.message = Some(err.to_string());
                        }
                    });
            }
            if self.view != View::Proof {
                self.blank_start = false;
            }
            let focus = self.focus
                && !self.nav.modal_open()
                && ctx.memory(|m| m.top_modal_layer().is_none());
            if focus {
                self.focus = false;
            }
            let format = self.format.take();
            let source_frame = egui::Frame::new()
                .fill(Color32::from_rgb(29, 33, 37))
                .inner_margin(egui::Margin::symmetric(10, 3));
            let mut locate = false;
            let mut export = false;
            let mut source = |ui: &mut egui::Ui, e: &mut Editor| {
                locate = crate::source::pane(
                    ui,
                    e,
                    focus && e.block.is_none(),
                    if e.block.is_none() { format } else { None },
                    &self.prefs,
                    &mut self.nav.reviews,
                );
            };
            if self.view == View::Split {
                let width = ctx.available_rect().width();
                egui::SidePanel::left("source-pane")
                    .default_width(width * 0.46)
                    .width_range((width * 0.25).min(230.)..=(width * 0.7).max(240.))
                    .resizable(true)
                    .frame(source_frame)
                    .show(ctx, |ui| source(ui, e));
            }
            if self.view == View::Source {
                egui::CentralPanel::default()
                    .frame(source_frame)
                    .show(ctx, |ui| source(ui, e));
            } else {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(DESK))
                    .show(ctx, |ui| {
                        match proof_toolbar(ui, e, &mut self.zoom) {
                            Ok(want) => export = want,
                            Err(err) => self.message = Some(err.to_string()),
                        }
                        *ui.visuals_mut() = egui::Visuals::light();
                        ui.visuals_mut().text_cursor.stroke.color = GREEN;
                        if let Some(table) = &mut self.paper_table {
                            match table.show(ui, e) {
                                Ok((open, changed)) => {
                                    if changed {
                                        self.proof_history =
                                            Some((e.file.clone(), e.draft.clone()));
                                    }
                                    if !open {
                                        self.paper_table = None;
                                    }
                                }
                                Err(err) => {
                                    self.paper_table = None;
                                    self.message = Some(err.to_string());
                                }
                            }
                        }
                        let range = self
                            .blank_start
                            .then(|| writing::body(&e.draft, e.file != e.main))
                            .flatten();
                        if let Some(range) = range
                            && allow_page_transition
                            && e.texture.is_some()
                            && !e.pending
                            && !e.composing
                        {
                            let caret = egui::TextEdit::load_state(
                                ctx,
                                egui::Id::new(("writing", &e.root, &e.file, e.edit_epoch)),
                            )
                            .and_then(|s| s.cursor.char_range())
                            .map_or(0, |c| c.primary.index);
                            let page = &e.edition.as_ref().unwrap().pages[e.page];
                            let anchor = [
                                76.5,
                                76.5,
                                page.words
                                    .iter()
                                    .filter(|w| w.bounds[1] < page.size[1] * 0.88)
                                    .map(|w| w.bounds[3])
                                    .fold(88.5, f32::max),
                            ];
                            e.block = Some(crate::editor::PaperBlock {
                                range,
                                anchor,
                                font_size: 11.,
                                caret: Some(caret),
                                original: e.draft.clone(),
                            });
                            self.blank_start = false;
                            e.paper_cursor = true;
                        }
                        if self.blank_start
                            && let Some(range) = writing::body(&e.draft, e.file != e.main)
                        {
                            writing::pane(ui, e, range, focus, format);
                        } else if let Err(err) = page_view(
                            ui,
                            e,
                            &mut self.zoom,
                            &mut self.view,
                            format,
                            &mut self.nav.reviews,
                        ) {
                            self.message = Some(err.to_string());
                        }
                    });
            }
            if let Err(err) = self.nav.reviews.popup(ctx, e) {
                self.message = Some(err.to_string());
            }
            if locate {
                self.locate(ctx);
            }
            if export {
                self.export_pdf(ctx);
            }
        }
        self.dialogs(ctx);
    }
}
