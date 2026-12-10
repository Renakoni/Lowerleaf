pub use crate::workspace::App;
use crate::{
    editor::Editor,
    workspace::{self, View},
    writing::{self, Format},
};
use anyhow::Result;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, RichText, Sense, pos2, vec2};
use std::{fs, path::PathBuf, time::Duration};

const INK: Color32 = Color32::from_rgb(35, 45, 42);
const MUTED: Color32 = Color32::from_rgb(86, 99, 94);
pub(crate) const GREEN: Color32 = Color32::from_rgb(30, 103, 83);
const DESK: Color32 = Color32::from_rgb(239, 240, 235);
pub(crate) const PANEL: Color32 = Color32::from_rgb(248, 249, 245);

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
        style.visuals = egui::Visuals::light();
        style.visuals.panel_fill = PANEL;
        style.visuals.override_text_color = Some(INK);
        style.visuals.hyperlink_color = GREEN;
        style.visuals.text_cursor.stroke.color = GREEN;
        style.visuals.selection.bg_fill = Color32::from_rgb(180, 218, 200);
        style.visuals.window_fill = PANEL;
        style.spacing.item_spacing = vec2(9., 7.);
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

fn place_cursor(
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

fn source_panel(
    ctx: &egui::Context,
    e: &mut Editor,
    focus: bool,
    format: Option<Format>,
) -> Result<()> {
    let mut switch = None;
    egui::SidePanel::left("source-pane")
        .resizable(true)
        .default_width(370.)
        .width_range(220.0..=750.)
        .show(ctx, |ui| {
            if e.block.is_some()
                && ui.input(|i| {
                    i.pointer.primary_clicked()
                        && i.pointer
                            .interact_pos()
                            .is_some_and(|p| ui.max_rect().contains(p))
                })
            {
                e.block = None;
            }
            ui.add_space(9.);
            ui.horizontal(|ui| {
                ui.label(RichText::new("源码").color(MUTED));
                egui::ComboBox::from_id_salt("source-files")
                    .selected_text(e.file.to_string_lossy())
                    .show_ui(ui, |ui| {
                        if let Some(inputs) = &e.inputs {
                            for file in inputs.texts.keys() {
                                if ui
                                    .selectable_label(*file == e.file, file.to_string_lossy())
                                    .clicked()
                                {
                                    switch = Some(file.clone());
                                }
                            }
                        }
                    });
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt(("source-scroll", &e.file))
                .show(ui, |ui| {
                    let id = workspace::editing_id(e, View::Split);
                    let mut out = writing::widget(
                        ui,
                        &mut e.draft,
                        id,
                        None,
                        focus,
                        format,
                        e.inline.is_none() && e.block.is_none(),
                    );
                    if out.response.changed() {
                        e.edited(true);
                    }
                    if let Some(range) = e.jump.take() {
                        place_cursor(
                            &mut out,
                            &e.draft,
                            range,
                            ui,
                            e.inline.is_none() && e.block.is_none(),
                        );
                    }
                });
        });
    if let Some(file) = switch {
        e.switch(&file)?;
    }
    Ok(())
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
            .words
            .iter()
            .filter(|w| w.block == row[0].block && w.row == row[0].row)
            .map(bounds)
            .filter(|r| r.left() >= ink.right())
            .map(|r| r.left())
            .fold(paper.right(), f32::min);
        let field = Rect::from_min_size(
            pos2(ink.left(), ink.center().y - height * 0.5),
            vec2((right - ink.left()).max(ink.width()), height),
        );
        Self { ink, field, font }
    }
}

fn page_view(
    ui: &mut egui::Ui,
    e: &mut Editor,
    zoom: &mut f32,
    view: &mut View,
    format: Option<Format>,
) -> Result<()> {
    let Some(doc) = e.edition.clone() else {
        ui.add_space(35.);
        ui.vertical_centered(|ui| {
            if e.error.is_none() {
                ui.spinner();
                ui.label("正在编译第一页…");
            } else {
                ui.label("修正源码后将自动重新排版");
            }
        });
        return Ok(());
    };
    let mut step = 0i32;
    ui.horizontal(|ui| {
        ui.label(RichText::new("排版页").color(MUTED));
        ui.separator();
        let editable = e.inline.is_none() && e.block.is_none() && !e.pending && e.raster_ready;
        if ui
            .add_enabled(editable && e.page > 0, egui::Button::new("‹"))
            .on_hover_text("上一页")
            .clicked()
        {
            step = -1;
        }
        ui.label(format!("{} / {}", e.page + 1, doc.pages.len()));
        if ui
            .add_enabled(
                editable && e.page + 1 < doc.pages.len(),
                egui::Button::new("›"),
            )
            .on_hover_text("下一页")
            .clicked()
        {
            step = 1;
        }
        ui.separator();
        if ui.small_button("−").clicked() {
            *zoom = (*zoom - 0.15).max(0.55);
        }
        if ui
            .button(format!("{:.0}%", *zoom * 100.))
            .on_hover_text("适合宽度")
            .clicked()
        {
            *zoom = 1.;
        }
        if ui.small_button("＋").clicked() {
            *zoom = (*zoom + 0.15).min(2.5);
        }
        if e.block.is_some()
            && ui
                .button("完成编辑")
                .on_hover_text("收起正文，显示最新排版")
                .clicked()
        {
            e.block = None;
        }
    });
    if step != 0 {
        e.page = (e.page as i32 + step) as usize;
        e.echo = None;
        e.texture = None;
        e.live_image = None;
        e.load_page(ui.ctx());
    }
    ui.separator();
    let page = &doc.pages[e.page];
    let fit = (ui.available_width() - 36.).clamp(160., 850.);
    let size = vec2(fit * *zoom, fit * *zoom * page.size[1] / page.size[0]);
    let mut click = None;
    let mut enter = false;
    let mut escape = false;
    let mut changed = false;
    let mut paper = Rect::NOTHING;
    egui::ScrollArea::both()
        .id_salt(("paper-scroll", e.page))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(12.);
            ui.horizontal_top(|ui| {
                ui.add_space(((ui.available_width() - size.x) * 0.5 - 5.).max(5.));
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                paper = rect;
                ui.painter()
                    .rect_filled(rect.translate(vec2(1., 2.)), 0., Color32::from_gray(195));
                ui.painter().rect_filled(rect, 0., Color32::WHITE);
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
                ui.painter().image(
                    texture.id(),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    Color32::WHITE,
                );
                let scale = size.x / page.size[0];
                if let Some(mut b) = e.block.take() {
                    let pos = rect.min + vec2(b.anchor[0], b.anchor[1]) * scale;
                    let width = (rect.right() - pos.x - rect.width() * 0.11).max(80.);
                    let texture_id = texture.id();
                    ui.painter().rect_filled(
                        Rect::from_min_max(pos2(rect.left(), pos.y - 3.), rect.right_bottom()),
                        0.,
                        Color32::WHITE,
                    );
                    let tail = ui.painter().add(egui::Shape::Noop);
                    let bounds = Rect::from_min_size(pos - vec2(3., 2.), vec2(width, 20.));
                    let opening = b.caret.take();
                    let id = ui.id().with(("proof-block", &e.file, b.range.start));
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
                    if height > 0. {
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
                                    rect.contains(p) && !panel.response.rect.contains(p)
                                })
                        })
                    {
                        e.block = Some(b);
                    }
                    return;
                }
                let box_for = |w: &crate::mapping::Word| {
                    let [x, y, r, b] = w.bounds;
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
                    } else if let Some((words, t)) = &e.echo
                        && page.words.get(words.clone()).is_some()
                    {
                        let line = PaperLine::new(ui, page, words.clone(), rect, scale);
                        ui.painter().rect_filled(line.ink, 0., Color32::WHITE);
                        ui.painter()
                            .with_clip_rect(line.field.intersect(ui.clip_rect()))
                            .text(
                                line.field.left_center(),
                                egui::Align2::LEFT_CENTER,
                                t,
                                line.font,
                                Color32::BLACK,
                            );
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
                    let line = PaperLine::new(ui, page, edit.words.clone(), rect, scale);
                    let mask = ui.painter().add(egui::Shape::Noop);
                    let id = ui.id().with(("paper-edit", &e.file, e.page));
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(line.field)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                        |ui| {
                            ui.shrink_clip_rect(line.field.expand(1.));
                            let opening = edit.caret.take();
                            if let Some((offset, count, fraction)) = opening {
                                use egui::text::{CCursor, CCursorRange};
                                let token: String =
                                    edit.printed.chars().skip(offset).take(count).collect();
                                let galley =
                                    ui.fonts(|f| f.layout_no_wrap(token, line.font.clone(), INK));
                                let caret = galley
                                    .cursor_from_pos(vec2(
                                        fraction * galley.size().x,
                                        galley.size().y / 2.,
                                    ))
                                    .ccursor
                                    .index;
                                let mut state = egui::text_edit::TextEditState::default();
                                state
                                    .cursor
                                    .set_char_range(Some(CCursorRange::one(CCursor::new(
                                        offset + caret,
                                    ))));
                                state.store(ui.ctx(), id);
                                ui.memory_mut(|m| m.request_focus(id));
                            }
                            let mut ime_event = false;
                            ui.input(|i| {
                                for event in &i.events {
                                    if let egui::Event::Ime(event) = event {
                                        ime_event = true;
                                        edit.composing = matches!(
                                            event,
                                            egui::ImeEvent::Enabled | egui::ImeEvent::Preedit(_)
                                        );
                                    }
                                }
                            });
                            let commit_key = !ime_event && !edit.composing;
                            enter = commit_key && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            escape = commit_key && ui.input(|i| i.key_pressed(egui::Key::Escape));
                            let original = &edit.proof_text;
                            let mut layout = |ui: &egui::Ui, text: &str, _: f32| {
                                let color = if text == original {
                                    Color32::TRANSPARENT
                                } else {
                                    Color32::BLACK
                                };
                                ui.fonts(|f| {
                                    f.layout_no_wrap(text.to_owned(), line.font.clone(), color)
                                })
                            };
                            let out = egui::TextEdit::singleline(&mut edit.text)
                                .id(id)
                                .font(line.font.clone())
                                .layouter(&mut layout)
                                .frame(false)
                                .margin(egui::Margin::ZERO)
                                .return_key(None)
                                .desired_width(line.field.width())
                                .show(ui);
                            changed = out.response.changed() || ime_event;
                            if edit.text != edit.proof_text {
                                ui.painter().set(
                                    mask,
                                    egui::Shape::rect_filled(line.ink, 0., Color32::WHITE),
                                );
                            }
                            if opening.is_none()
                                && commit_key
                                && ui.input(|i| {
                                    i.pointer.primary_clicked()
                                        && i.pointer
                                            .interact_pos()
                                            .is_some_and(|p| !line.field.contains(p))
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
    if changed {
        e.inline_changed();
    }
    if escape {
        e.cancel_inline()?;
    } else if let Some((index, fraction)) = click {
        if !e.move_caret(index, fraction)? {
            *view = View::Split;
        } else if let Some(edit) = &e.inline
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
        if let Some(e) = &mut self.editor {
            egui::TopBottomPanel::bottom("status")
                .frame(
                    egui::Frame::new()
                        .fill(PANEL)
                        .inner_margin(egui::Margin::symmetric(14, 5)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if e.pending {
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
                        let note = if e.pending {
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
            let range = if self.view == View::Write {
                writing::body(&e.draft, e.file != e.main)
            } else {
                None
            };
            if self.view == View::Write && range.is_none() {
                self.view = View::Split;
                self.focus = true;
            }
            let focus = self.focus && ctx.memory(|m| m.top_modal_layer().is_none());
            if focus {
                self.focus = false;
            } else if self.focus {
                ctx.request_repaint();
            }
            let format = self.format.take();
            if self.view == View::Split
                && let Err(err) = source_panel(
                    ctx,
                    e,
                    focus && e.block.is_none(),
                    if e.block.is_some() { None } else { format },
                )
            {
                self.message = Some(err.to_string());
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(DESK).inner_margin(12))
                .show(ctx, |ui| {
                    if let Some(range) = range {
                        writing::pane(ui, e, range, focus, format);
                    } else if let Err(err) =
                        page_view(ui, e, &mut self.zoom, &mut self.view, format)
                    {
                        self.message = Some(err.to_string());
                    }
                });
        }
        self.dialogs(ctx);
    }
}
