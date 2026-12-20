use super::{
    App, Info, Next,
    menus::{MENUS, menu_commands},
};
use crate::app::editing::active_widget_id;
use crate::i18n::{self, Text};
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
                let prior = e.main.clone();
                match settings.show(ctx, e, &mut self.prefs, &mut self.zoom) {
                    Ok(true) => {
                        self.settings = None;
                        if prior != e.main {
                            self.groups.reveal(&e.file, &e.main);
                            self.view = super::editing::View::Split;
                        }
                    }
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
                            ui.heading(Text::Properties.get());
                            egui::Grid::new("file-properties")
                                .spacing(egui::vec2(16., 7.))
                                .show(ui, |ui| {
                                    ui.label(Text::File.get());
                                    ui.label(e.file.display().to_string());
                                    ui.end_row();
                                    ui.label(Text::ProjectLocation.get());
                                    if e.untitled.is_some() {
                                        ui.label(Text::Unsaved.get());
                                    } else {
                                        ui.label(crate::project::display_path(&e.root));
                                    }
                                    ui.end_row();
                                    ui.label(Text::MainFile.get());
                                    ui.label(e.main.display().to_string());
                                    ui.end_row();
                                    ui.label(Text::Typesetter.get());
                                    ui.label(*engine);
                                    ui.end_row();
                                    ui.label(Text::DraftSize.get());
                                    ui.label(i18n::bytes(e.draft.len()));
                                    ui.end_row();
                                });
                        }
                        Info::Count(p, w, h) => {
                            ui.heading(Text::Count.get());
                            ui.label(i18n::word_count(p, h, w));
                            ui.small(Text::CountHint.get());
                        }
                        Info::Shortcuts => {
                            ui.heading(Text::Shortcuts.get());
                            egui::ScrollArea::vertical()
                                .max_height(ctx.screen_rect().height() * 0.55)
                                .show(ui, |ui| {
                                    for &(name, _, items) in MENUS {
                                        ui.strong(name.get());
                                        for i in menu_commands(items) {
                                            if let Some(shortcut) = i.shortcut_text(ctx) {
                                                ui.horizontal(|ui| {
                                                    ui.label(i.0.get());
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            ui.monospace(shortcut);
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
                    close = ui.button(Text::Close.get()).clicked();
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
                    ui.label(RichText::new(Text::Gallery.get()).size(22.).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(Text::Close.get()).clicked() {
                            self.gallery = false;
                        }
                    });
                });
                ui.add_space(12.);
                for (t, label, info) in [
                    (
                        Template::Blank,
                        Text::BlankDocument.get(),
                        Text::BlankHint.get(),
                    ),
                    (
                        Template::Typst,
                        Text::TypstArticle.get(),
                        Text::TypstHint.get(),
                    ),
                    (
                        Template::Article,
                        Text::Article.get(),
                        Text::ArticleHint.get(),
                    ),
                    (Template::Notes, Text::Notes.get(), Text::NotesHint.get()),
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
                ui.label(Text::ZipHint.get());
                ui.horizontal(|ui| {
                    import = ui.button(Text::ImportTemplate.get()).clicked();
                    ui.hyperlink_to("Typst Universe ↗", "https://typst.app/universe/");
                    ui.hyperlink_to(
                        Text::TemplateGallery.get(),
                        "https://www.overleaf.com/latex/templates",
                    );
                    ui.hyperlink_to(Text::SignInOverleaf.get(), "https://www.overleaf.com/login");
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
                    .add_filter(Text::TemplateZip.get(), &["zip"])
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
                ui.heading(Text::SaveQuestion.get());
                ui.label(Text::SaveHint.get());
                ui.add_space(9.);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(Text::SaveDialog.get()).color(egui::Color32::WHITE),
                            )
                            .fill(crate::app::theme::GREEN),
                        )
                        .clicked()
                    {
                        decision = Some(true);
                    }
                    if ui.button(Text::Discard.get()).clicked() {
                        decision = Some(false);
                    }
                    if ui.button(Text::Cancel.get()).clicked() {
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
                Text::Untitled.get().to_owned()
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
