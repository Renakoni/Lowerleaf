use super::{
    App, Next,
    editing::{View, active_widget_id, block_id},
    menus::{CTRL, Command, MENUS, SHIFT, menu_commands},
    paper::{BLANK_FONT, BLANK_MARGIN, blank_page, page_view, toolbar::proof_toolbar},
    theme::{self, GREEN, PANEL},
};
use crate::{editor::Editor, tex};
use eframe::egui::{self, Color32, Context as Gui, Key, Modifiers};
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

        let block = self.blank_start || self.editor.as_ref().is_some_and(|e| e.block.is_some());
        if block
            || !self.queued_keys.is_empty()
            || ctx.input(|i| i.events.iter().any(|ev| matches!(ev, egui::Event::Ime(_))))
        {
            ctx.input_mut(|i| {
                self.queued_keys.append(&mut i.events);
                std::mem::swap(&mut self.queued_keys, &mut i.events);
                // Execute a block command after the preceding text has updated the
                // caret. A busy frame can contain an entire title and two Returns.
                let mut edited = false;
                let mut boundary = false;
                let mut inserted = false;
                for (at, event) in i.events.iter().enumerate() {
                    // Finish the previous insertion before borrowing a new
                    // IME candidate buffer, even when both arrive in one frame.
                    if inserted && matches!(event, egui::Event::Ime(egui::ImeEvent::Preedit(text)) if !text.is_empty()) {
                        self.queued_keys = i.events.split_off(at);
                        break;
                    }
                    inserted |= matches!(event, egui::Event::Text(_) | egui::Event::Paste(_)
                        | egui::Event::Ime(egui::ImeEvent::Commit(_)));
                    if !block {
                        continue;
                    }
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
            || self.eps.is_some()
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
    fn document_alerts(&mut self, ctx: &Gui) {
        if let Some(e) = &mut self.editor {
            if e.error.is_some() || e.eps_progress.is_some() {
                egui::TopBottomPanel::bottom("error-log")
                    .frame(
                        egui::Frame::new()
                            .fill(PANEL)
                            .inner_margin(egui::Margin::symmetric(14, 5)),
                    )
                    .show(ctx, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if let Some((i, n)) = e.eps_progress {
                                ui.label(format!("已转换 EPS 插图  {i} / {n}"));
                                return;
                            }
                            if ui.button("查看日志").clicked() {
                                self.tools.show_logs();
                            }
                            if e.pending || e.conflict || e.dirty() || e.reviewing {
                                return;
                            }
                            if let Some(engine) = super::settings::suggested_engine(e) {
                                if ui
                                    .button(format!("尝试 {engine}…"))
                                    .on_hover_text("打开设置，应用后切换排版引擎")
                                    .clicked()
                                {
                                    match super::Settings::suggest(&self.prefs, e, engine) {
                                        Ok(dialog) => self.settings = Some(dialog),
                                        Err(err) => self.message = Some(err.to_string()),
                                    }
                                }
                            } else if let Some(eps) = e
                                .inputs
                                .as_deref()
                                .and_then(|i| e.compile_log.missing_eps(i))
                            {
                                if ui
                                    .button("转换 EPS 插图")
                                    .on_hover_text(format!(
                                        "使用本机 epstopdf 转换 {}。仅在当前排版目录中生成 PDF。",
                                        eps.display()
                                    ))
                                    .clicked()
                                {
                                    e.prepare_eps(eps.clone());
                                }
                                if let Some(inputs) = &e.inputs
                                    && super::eps::multiple(inputs)
                                    && ui.button("批量选择…").clicked()
                                {
                                    self.eps = Some(super::eps::Batch::new(inputs, &eps));
                                }
                                ui.weak("仅转换可信文件");
                            }
                        });
                    });
            }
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
        // In split view the tools replace the paper, so finish any active paper edit first.
        if self.tools.open
            && self.view == View::Split
            && let Some(e) = &self.editor
            && (e.paper_cursor || e.inline.is_some() || e.block.is_some())
        {
            if e.composing
                || e.inline.as_ref().is_some_and(|edit| edit.composing)
                || self.paper_table.is_some()
            {
                self.tools.open = false;
                self.message = Some("请先完成当前编辑".into());
            } else if let Err(err) = self.run(Command::View(View::Split), ctx) {
                self.tools.open = false;
                self.message = Some(err.to_string());
            }
        }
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
                        if let Err(err) = self.nav.pane(
                            ui,
                            e,
                            &mut self.view,
                            &mut self.versions,
                            &mut self.prefs,
                        ) {
                            self.message = Some(err.to_string());
                        }
                    });
            }
            if let Err(err) = self.nav.follow_outline(e, self.view) {
                self.message = Some(err.to_string());
            }
            if self.view != View::Proof {
                self.blank_start = false;
            }
            let show_tools = self.tools.open;
            if show_tools && self.view != View::Split {
                let max = (ctx.available_rect().width() * 0.5).min(520.);
                egui::SidePanel::right("tools")
                    .default_width(350.)
                    .width_range(240_f32.min(max)..=max)
                    .frame(egui::Frame::new().fill(PANEL))
                    .show(ctx, |ui| self.tools.pane(ui, e, &mut self.nav));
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
            if show_tools && self.view == View::Split {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(PANEL))
                    .show(ctx, |ui| self.tools.pane(ui, e, &mut self.nav));
            } else if self.view == View::Source {
                egui::CentralPanel::default()
                    .frame(source_frame)
                    .show(ctx, |ui| source(ui, e));
            } else {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(Color32::WHITE))
                    .show(ctx, |ui| {
                        let spacing = ui.spacing().item_spacing.y;
                        ui.spacing_mut().item_spacing.y = 0.;
                        match proof_toolbar(ui, e, &mut self.zoom, can_export) {
                            Ok(want) => export = want,
                            Err(err) => self.message = Some(err.to_string()),
                        }
                        ui.spacing_mut().item_spacing.y = spacing;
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
                            && e.error.is_none()
                            && !e.pending
                            && !e.composing
                        {
                            let page = &e.edition.as_ref().unwrap().pages[e.page];
                            let anchor = crate::editor::PaperBlock::body_anchor(page, BLANK_MARGIN);
                            if focus {
                                ctx.memory_mut(|m| m.request_focus(block_id(e, range.start)));
                            }
                            e.block = Some(crate::editor::PaperBlock {
                                range,
                                whole_body: true,
                                anchor,
                                font_size: BLANK_FONT,
                                caret: None,
                                original: e.draft.clone(),
                            });
                            self.blank_start = false;
                            e.paper_cursor = true;
                        }
                        if self.blank_start
                            && let Some(range) = tex::body(&e.draft, e.file != e.main)
                        {
                            blank_page(ui, e, range, &mut self.zoom, focus, format);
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
        self.document_alerts(ctx);
        self.activity_bar(ctx);
        self.document_panes(ctx, allow_page_transition);
        self.dialogs(ctx);
    }
}
