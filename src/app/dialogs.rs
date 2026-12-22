pub(super) mod templates;

use super::{
    App, Info, theme,
    toolbar::{self, Glyph},
};
use crate::app::editing::active_widget_id;
use crate::i18n::{self, Text};
use eframe::egui::{self, Align, Context as Gui, Layout, RichText, vec2};

fn document_name(e: &crate::editor::Editor) -> std::borrow::Cow<'_, str> {
    e.untitled
        .as_ref()
        .and_then(|d| d.project_name.as_deref())
        .map(std::borrow::Cow::Borrowed)
        .unwrap_or_else(|| e.main.to_string_lossy())
}

pub(super) fn save_notice(ctx: &Gui, message: String, seconds: u8) {
    let expires = ctx.input(|i| i.time) + f64::from(seconds);
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("save-notice"), (expires, message)));
    ctx.request_repaint();
}

impl App {
    pub fn dialogs(&mut self, ctx: &Gui) {
        let id = egui::Id::new("save-notice");
        if let Some((expires, message)) = ctx.data(|d| d.get_temp::<(f64, String)>(id)) {
            let remaining = expires - ctx.input(|i| i.time);
            if remaining > 0. {
                let bottom = if self.gallery.is_some() {
                    // Keep both rows of template actions reachable on a small screen.
                    ((ctx.screen_rect().height() - 666.) / 2.).max(18.) + 94.
                } else {
                    22.
                };
                egui::Area::new(id)
                    .anchor(egui::Align2::CENTER_BOTTOM, [0., -bottom])
                    .order(egui::Order::Foreground)
                    .interactable(false)
                    .show(ctx, |ui| {
                        egui::Frame::popup(ui.style())
                            .inner_margin(10)
                            .show(ui, |ui| {
                                ui.set_max_width(460.);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        toolbar::glyph(Glyph::CircleCheck, 17.)
                                            .color(theme::colors(ui).green),
                                    );
                                    ui.label(message);
                                });
                            });
                    });
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(remaining));
            } else {
                ctx.data_mut(|d| d.remove::<(f64, String)>(id));
            }
        }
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
                        self.bindings = super::menus::bindings(&self.prefs);
                        self.focus = self.groups.resource.is_none()
                            && (self.blank_start
                                || !e.paper_cursor
                                || e.block.is_some()
                                || e.inline.is_some());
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
                let modal = dialog(ctx, "manuscript-info").show(ctx, |ui| {
                    ui.set_width(426.);
                    let (title, icon) = match info {
                        Info::Properties(_) => (Text::Properties, Glyph::FileText),
                        Info::Count(..) => (Text::Count, Glyph::WholeWord),
                    };
                    ui.horizontal(|ui| {
                        ui.label(toolbar::glyph(icon, 20.).color(theme::colors(ui).green));
                        ui.label(theme::title(title.get(), 19.));
                    });
                    ui.add_space(12.);
                    match info {
                        Info::Properties(engine) => {
                            for (label, value) in [
                                (Text::File, e.file.to_string_lossy().into_owned()),
                                (
                                    Text::ProjectLocation,
                                    if e.untitled.is_some() {
                                        Text::Unsaved.get().to_owned()
                                    } else {
                                        crate::project::display_path(&e.root)
                                    },
                                ),
                                (Text::MainFile, e.main.to_string_lossy().into_owned()),
                                (Text::Typesetter, engine.to_string()),
                                (Text::DraftSize, i18n::bytes(e.draft.len())),
                            ] {
                                super::tools::property(ui, label.get(), &value);
                            }
                        }
                        Info::Count(p, w) => {
                            ui.label(
                                theme::title(&i18n::word_count(p, w), 17.)
                                    .color(theme::colors(ui).green),
                            );
                            ui.add_space(8.);
                            ui.label(
                                RichText::new(Text::CountHint.get()).color(theme::colors(ui).muted),
                            );
                        }
                    }
                    ui.add_space(14.);
                    theme::actions(ui, |ui| {
                        close = ui
                            .add_sized([84., 34.], egui::Button::new(Text::Close.get()))
                            .clicked();
                    });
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
        if let Some(mut library) = self.gallery.take() {
            if library.show(ctx, self) {
                self.gallery = Some(library);
            } else {
                self.focus = true;
            }
        }
        #[cfg(windows)]
        if self.overleaf.is_some() {
            self.overleaf_projects(ctx);
        }
        if self.next.is_some() {
            let mut decision = None;
            let modal = dialog(ctx, "unsaved").show(ctx, |ui| {
                ui.set_width(394.);
                let e = self.editor.as_ref().unwrap();
                let name = document_name(e);
                ui.horizontal(|ui| {
                    let (icon, _) = ui.allocate_exact_size(vec2(46., 46.), egui::Sense::hover());
                    ui.painter().rect_filled(icon, 12., theme::colors(ui).tint);
                    toolbar::paint(
                        ui,
                        Glyph::FilePenLine,
                        icon.center(),
                        24.,
                        theme::colors(ui).green,
                    );
                    ui.add_space(7.);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.;
                        ui.label(theme::title(Text::SaveQuestion.get(), 19.));
                        let hint = i18n::discard_warning(&name);
                        ui.add(
                            egui::Label::new(RichText::new(hint).color(theme::colors(ui).muted))
                                .wrap(),
                        );
                    });
                });
                ui.add_space(21.);
                theme::actions(ui, |ui| {
                    if theme::primary(ui, Text::SaveDialog.get(), 96.).clicked() {
                        decision = Some(true);
                    }
                    if ui
                        .add_sized([80., 34.], egui::Button::new(Text::Cancel.get()))
                        .clicked()
                    {
                        self.next = None;
                        self.focus = true;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if theme::danger_action(ui, Text::Discard.get()).clicked() {
                            decision = Some(false);
                        }
                    });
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
            let name = document_name(e);
            let edited = e.needs_name() || e.dirty();
            #[cfg(target_os = "macos")]
            crate::platform::macos::represent(
                (e.untitled.is_none() && !e.main.as_os_str().is_empty())
                    .then(|| e.root.join(&e.main))
                    .as_deref(),
                edited,
            );
            let title = format!(
                "{}{} · Lowerleaf",
                if edited && !cfg!(target_os = "macos") {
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

pub(super) fn dialog(ctx: &Gui, id: &'static str) -> egui::Modal {
    theme::modal(ctx, id.into(), 24)
}
