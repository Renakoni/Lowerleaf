use super::{
    App, Next,
    editing::{View, active_widget_id, writing_id},
    menus::{CTRL, Command, MENUS, SHIFT, menu_commands},
    paper::{page_view, toolbar::proof_toolbar},
    theme::{self, DESK, GREEN, MUTED, PANEL},
    writing,
};
use crate::{editor::Editor, tex};
use eframe::egui::{self, Color32, Context as Gui, Key, Modifiers, RichText};
use std::{fs, path::PathBuf, time::Duration};

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, entry: Option<PathBuf>) -> Self {
        let ctx = &cc.egui_ctx;
        theme::configure(ctx);
        Self::start(ctx, entry)
    }
    pub fn begin(&mut self, ctx: &Gui) {
        if let Some(task) = &self.pdf_task {
            match task.try_recv() {
                Ok(result) => {
                    self.message = Some(match result {
                        Ok(message) => message,
                        Err(err) => format!("{err:#}"),
                    });
                    self.pdf_task = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.message = Some("PDF 任务已中断".into());
                    self.pdf_task = None;
                }
                _ => {}
            }
        }
        if let Some(path) = self.editor.as_mut().and_then(|e| self.versions.poll(e)) {
            let r = self.request(Next::Folder(path), ctx);
            self.record(r);
        }

        if !self.queued_keys.is_empty()
            || self.blank_start
            || self.editor.as_ref().is_some_and(|e| e.block.is_some())
        {
            ctx.input_mut(|i| {
                self.queued_keys.append(&mut i.events);
                std::mem::swap(&mut self.queued_keys, &mut i.events);
                // Execute a block command after the preceding text has updated the
                // caret. A busy frame can contain an entire title and two Returns.
                let mut edited = false;
                let mut boundary = false;
                for (at, event) in i.events.iter().enumerate() {
                    let command = matches!(
                        event,
                        egui::Event::Key {
                            key: Key::Enter | Key::Backspace,
                            pressed: true,
                            ..
                        } | egui::Event::Key {
                            pressed: true,
                            modifiers: Modifiers { command: true, .. },
                            ..
                        }
                    );
                    let input = matches!(
                        event,
                        egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Key { pressed: true, .. }
                    );
                    if (edited && command) || (boundary && input) {
                        self.queued_keys = i.events.split_off(at);
                        break;
                    }
                    edited |= input;
                    boundary |= command
                        || matches!(event,egui::Event::Text(t) if t.ends_with([' ','　','、']));
                }
            });
            if !self.queued_keys.is_empty() {
                ctx.request_repaint();
            }
        }
        if let Some(e) = &mut self.editor {
            e.tick(ctx);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.gallery = false;
            let r = self.request(Next::Close, ctx);
            self.record(r);
        }
        if self.next.is_some()
            || self.gallery
            || self.closing
            || self.nav.modal_open()
            || self.versions.modal_open()
            || self.form.is_some()
            || self.settings.is_some()
            || self.convert.is_some()
            || self.info.is_some()
        {
            return;
        }
        if let Some(path) = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone())) {
            let r = self.request(Self::open_action(path), ctx);
            self.record(r);
            return;
        }
        // Exact modifier matching keeps Save As distinct from Save.
        if let Some((id, key)) = self.edit_key.take() {
            ctx.memory_mut(|m| m.request_focus(id));
            match key {
                Key::C => ctx.send_viewport_cmd(egui::ViewportCommand::RequestCopy),
                Key::X => ctx.send_viewport_cmd(egui::ViewportCommand::RequestCut),
                Key::V => ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste),
                _ => ctx.input_mut(|i| {
                    i.events.push(egui::Event::Key {
                        key: if key == Key::Y { Key::Z } else { key },
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: if key == Key::Y { SHIFT } else { CTRL },
                    })
                }),
            }
        }
        if self
            .editor
            .as_ref()
            .is_some_and(|e| e.paper_cursor || self.view == View::Proof)
            && !ctx.wants_keyboard_input()
            && self.editor.as_ref().is_some_and(|e| {
                self.proof_history
                    .as_ref()
                    .is_some_and(|(f, s)| f == &e.file && s == &e.draft)
                    && e.block.is_none()
                    && e.inline.is_none()
            })
        {
            let key = ctx.input_mut(|i| {
                if i.consume_key(SHIFT, Key::Z) || i.consume_key(CTRL, Key::Y) {
                    Some(Key::Y)
                } else if i.consume_key(CTRL, Key::Z) {
                    Some(Key::Z)
                } else {
                    None
                }
            });
            if let Some(k) = key {
                let r = self.run(Command::Text(k), ctx);
                self.record(r);
            }
        }
        if !ctx.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))
        }) {
            return;
        }
        for item in MENUS.iter().flat_map(|(_, items)| menu_commands(items)) {
            if matches!(
                item.1,
                Command::Insert(_) | Command::Format(_) | Command::Review
            ) && ctx.wants_keyboard_input()
                && self.editor.as_ref().is_some_and(|e| {
                    !ctx.memory(|m| m.has_focus(active_widget_id(e, self.blank_start)))
                })
            {
                continue;
            }
            if let Some((mods, key)) = item.2
                && ctx.input_mut(|i| i.events.iter().any(|v|matches!(v,egui::Event::Key{key:k,pressed:true,modifiers,..} if *k==key && modifiers.matches_exact(mods))) && i.consume_key(mods, key))
            {
                let r = self.run(item.1, ctx);
                self.record(r);
                break;
            }
        }
    }
}

impl App {
    fn status_panels(&mut self, ctx: &Gui) {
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
    }

    fn document_panes(&mut self, ctx: &Gui, allow_page_transition: bool) {
        let can_export = self.enabled(Command::Export);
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
                .inner_margin(egui::Margin::symmetric(10, 0));
            let mut locate = false;
            let mut export = false;
            let mut source = |ui: &mut egui::Ui, e: &mut Editor| {
                locate = crate::app::source::pane(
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
                        match proof_toolbar(ui, e, &mut self.zoom, can_export) {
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
                            .then(|| tex::body(&e.draft, e.file != e.main))
                            .flatten();
                        if let Some(range) = range
                            && allow_page_transition
                            && e.texture.is_some()
                            && !e.pending
                            && !e.composing
                        {
                            let caret = egui::TextEdit::load_state(ctx, writing_id(e))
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
                            && let Some(range) = tex::body(&e.draft, e.file != e.main)
                        {
                            writing::pane(ui, e, range, focus, format);
                        } else if let Err(err) = page_view(
                            ui,
                            e,
                            self.zoom,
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
    }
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
        self.status_panels(ctx);
        self.activity_bar(ctx);
        self.document_panes(ctx, allow_page_transition);
        self.dialogs(ctx);
    }
}
