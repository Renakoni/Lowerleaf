use super::{
    App, Info, Next,
    menus::{CTRL, Command, MENUS, menu_commands},
};
use crate::app::editing::active_widget_id;
use crate::project::draft::Template;
use eframe::egui::{self, Context as Gui, RichText};

impl App {
    pub fn dialogs(&mut self, ctx: &Gui) {
        if let Some(e) = &mut self.editor {
            if let Some(f) = &mut self.form {
                match f.show(ctx, e) {
                    Ok((true, inserted)) => {
                        self.form = None;
                        if inserted {
                            self.blank_start = false;
                            self.proof_history =
                                e.paper_cursor.then(|| (e.file.clone(), e.draft.clone()));
                        }
                        if !inserted {
                            ctx.memory_mut(|m| {
                                m.request_focus(active_widget_id(e, self.blank_start))
                            });
                        }
                        self.focus = !e.paper_cursor;
                    }
                    Ok(_) => {}
                    Err(err) => f.error = Some(err.to_string()),
                }
            }
            if let Some(dialog) = &mut self.convert {
                match dialog.show(ctx, e) {
                    Ok(true) => self.convert = None,
                    Ok(false) => {}
                    Err(err) => {
                        self.convert = None;
                        self.message = Some(format!("{err:#}"));
                    }
                }
            }
            if let Some(batch) = &mut self.eps
                && batch.show(ctx, e)
            {
                self.eps = None;
            }
            if let Some(settings) = &mut self.settings {
                match settings.show(ctx, e, &mut self.prefs, &mut self.zoom) {
                    Ok(true) => self.settings = None,
                    Ok(false) => {}
                    Err(err) => settings.error = Some(err.to_string()),
                }
            }
            if let Some(info) = &self.info {
                let mut close = false;
                let modal = egui::Modal::new("manuscript-info".into()).show(ctx, |ui| {
                    ui.set_width(380.);
                    match info {
                        Info::Properties(engine) => {
                            ui.heading("文件属性");
                            egui::Grid::new("file-properties")
                                .spacing(egui::vec2(16., 7.))
                                .show(ui, |ui| {
                                    ui.label("文件");
                                    ui.label(e.file.display().to_string());
                                    ui.end_row();
                                    ui.label("工程位置");
                                    if e.untitled.is_some() {
                                        ui.label("尚未保存");
                                    } else {
                                        ui.label(crate::project::display_path(&e.root));
                                    }
                                    ui.end_row();
                                    ui.label("编译主文件");
                                    ui.label(e.main.display().to_string());
                                    ui.end_row();
                                    ui.label("排版引擎");
                                    ui.label(*engine);
                                    ui.end_row();
                                    ui.label("当前文本");
                                    ui.label(format!("UTF-8 · {} 字节", e.draft.len()));
                                    ui.end_row();
                                });
                        }
                        Info::Count(p, w, h) => {
                            ui.heading("字数统计");
                            ui.label(format!("{p} 页    {h} 个汉字    {w} 个其他词项"));
                            ui.small("按最新排版 PDF 的可见文字统计，含标题、页码和参考文献。");
                        }
                        Info::Shortcuts => {
                            ui.heading("键盘快捷键");
                            egui::ScrollArea::vertical()
                                .max_height(ctx.screen_rect().height() * 0.55)
                                .show(ui, |ui| {
                                    for &(name, items) in MENUS {
                                        ui.strong(name);
                                        for i in menu_commands(items) {
                                            if let Some((m, k)) = i.2.or(match i.1 {
                                                Command::Text(k) => Some((CTRL, k)),
                                                _ => None,
                                            }) {
                                                ui.horizontal(|ui| {
                                                    ui.label(i.0);
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            ui.monospace(ctx.format_shortcut(
                                                                &egui::KeyboardShortcut::new(m, k),
                                                            ));
                                                        },
                                                    );
                                                });
                                            }
                                        }
                                        ui.separator();
                                    }
                                });
                        }
                    }
                    close = ui.button("关闭").clicked();
                });
                if close || modal.should_close() {
                    self.info = None;
                }
            }
            if let Err(err) = self.nav.dialogs(ctx, e, &mut self.view) {
                self.message = Some(err.to_string());
            }
            if let Err(err) = self.versions.dialogs(ctx, e) {
                self.message = Some(err.to_string());
            }
        }
        if self.gallery {
            let mut choice = None;
            let mut import = false;
            let modal = dialog(ctx, "templates").show(ctx, |ui| {
                ui.set_width(420.);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("从模板新建").size(22.).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("关闭").clicked() {
                            self.gallery = false;
                        }
                    });
                });
                ui.add_space(12.);
                for (t, label, info) in [
                    (Template::Blank, "空白文稿", "直接开始写正文"),
                    (Template::Article, "学术文章", "标题、摘要与章节"),
                    (Template::Notes, "研究笔记", "研究问题与观察记录"),
                ] {
                    if ui
                        .add_sized(
                            [ui.available_width(), 40.],
                            egui::Button::new(RichText::new(label).strong())
                                .frame(false)
                                .shortcut_text(info),
                        )
                        .clicked()
                    {
                        choice = Some(t);
                    }
                }
                ui.add_space(8.);
                ui.separator();
                ui.label("从 Overleaf 下载的源文件 ZIP 可直接作为本地模板。");
                ui.horizontal(|ui| {
                    import = ui.button("导入模板 ZIP…").clicked();
                    ui.hyperlink_to("模板库 ↗", "https://www.overleaf.com/latex/templates");
                    ui.hyperlink_to("登录 Overleaf ↗", "https://www.overleaf.com/login");
                });
            });
            if modal.should_close() {
                self.gallery = false;
            }
            if !self.gallery {
                self.focus = true;
            }
            if import {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("模板 ZIP", &["zip"])
                    .pick_file()
                {
                    self.gallery = false;
                    let r = self.request(Next::Import(path), ctx);
                    self.record(r);
                }
            } else if let Some(t) = choice {
                self.gallery = false;
                let r = self.request(Next::New(t), ctx);
                self.record(r);
            }
        }
        if self.next.is_some() {
            let mut decision = None;
            let modal = dialog(ctx, "unsaved").show(ctx, |ui| {
                ui.set_width(330.);
                ui.heading("保存这份未命名稿件？");
                ui.label("保存后可以从磁盘继续编辑。");
                ui.add_space(9.);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("保存…").color(egui::Color32::WHITE))
                                .fill(crate::app::theme::GREEN),
                        )
                        .clicked()
                    {
                        decision = Some(true);
                    }
                    if ui.button("放弃草稿").clicked() {
                        decision = Some(false);
                    }
                    if ui.button("取消").clicked() {
                        self.next = None;
                        self.focus = true;
                    }
                });
            });
            if modal.should_close() {
                self.next = None;
                self.focus = true;
            }
            if let Some(save) = decision
                && let Some(action) = self.next.take()
            {
                let r = (|| {
                    if !save || self.save(ctx, false)? {
                        self.perform(action, ctx)?;
                    }
                    Ok(())
                })();
                self.record(r);
            }
        }
        if let Some(e) = &self.editor {
            let name = if e.untitled.is_some() {
                "未命名".to_owned()
            } else {
                e.main.display().to_string()
            };
            let title = format!(
                "{}{} · Lowerleaf",
                if e.needs_name() || e.dirty() {
                    "● "
                } else {
                    ""
                },
                name
            );
            if title != self.title {
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
                self.title = title;
            }
        }
    }
}

fn dialog(ctx: &Gui, id: &'static str) -> egui::Modal {
    egui::Modal::new(id.into()).frame(
        egui::Frame::popup(&ctx.style())
            .inner_margin(20)
            .corner_radius(8)
            .fill(crate::app::theme::PANEL),
    )
}
