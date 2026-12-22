use super::*;
use crate::app::{
    theme,
    toolbar::{self, Glyph, Icon},
};
use eframe::egui::{
    self, Align, Color32, Key, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder, pos2, vec2,
};

fn pane(ui: &mut Ui, id: &str, rect: Rect) -> Ui {
    let mut child = ui.new_child(UiBuilder::new().id_salt(id).max_rect(rect));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child
}

fn line(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    let result = ui.add(
        egui::Label::new(RichText::new(text).size(size).color(color))
            .truncate()
            .selectable(false)
            .sense(Sense::hover()),
    );
    if result.rect.right() >= ui.max_rect().right() - 1. {
        result.on_hover_text(text);
    }
}

fn template_sample(ui: &mut Ui) {
    let colors = theme::colors(ui);
    let (bounds, _) = ui.allocate_exact_size(vec2(180., 110.), Sense::hover());
    let painter = ui.painter();
    let center = bounds.center();
    for (side, color) in [
        (-1., colors.navigation),
        (1., colors.tint),
        (0., colors.panel),
    ] {
        let mid = center + vec2(side * 40., if side == 0. { -4. } else { 9. });
        let turn = egui::emath::Rot2::from_angle(0.18 * side);
        let p = |x, y| mid + turn * vec2(x, y);
        let corners = vec![p(-33., -40.), p(33., -40.), p(33., 40.), p(-33., 40.)];
        painter.add(egui::Shape::convex_polygon(
            corners,
            color,
            (1., colors.border),
        ));
        painter.line_segment([p(-23., -28.), p(5., -28.)], (3., colors.green));
        for y in [-19., -14., 21., 26., 31.] {
            painter.line_segment([p(-23., y), p(22., y)], (1.5, colors.border));
        }
        if side == 0. {
            painter.add(egui::Shape::ellipse_stroke(
                p(0., 4.),
                vec2(21., 9.),
                (1.2, colors.green),
            ));
            painter.circle_filled(p(-6., 4.), 4., Color32::from_rgb(212, 131, 49));
            painter.circle_filled(p(21., 4.), 3., colors.green);
        }
    }
}

impl Library {
    pub(in crate::app) fn show(&mut self, ctx: &Context, app: &App) -> bool {
        if !self.poll(ctx, app) {
            return false;
        }
        if self.form.is_some() {
            return self.form_window(ctx, app);
        }
        #[cfg(windows)]
        if self.source == Source::Overleaf {
            self.account.changed(ctx);
        }
        let size = (ctx.screen_rect().size() - vec2(36., 36.)).min(vec2(936., 666.));
        let id = egui::Id::new("templates");
        let zoom = self.zoom;
        let mut close = false;
        let modal = theme::modal(ctx, id, 0)
            .area(egui::Modal::default_area(id).order(egui::Order::Middle))
            .show(ctx, |ui| {
                let (area, _) = ui.allocate_exact_size(size, Sense::hover());
                let (header, body) = area.split_top_bottom_at_y(area.top() + 60.);
                let busy = self.action.is_some();
                let mut nav = pane(ui, "sources", header.shrink2(vec2(20., 0.)));
                if busy {
                    nav.disable();
                }
                close = self.header(&mut nav);
                ui.painter().hline(
                    header.x_range(),
                    header.bottom(),
                    Stroke::new(1_f32, theme::colors(ui).rule),
                );
                if self.zoom {
                    self.preview(ctx);
                    self.paper(ui, body.shrink(12.));
                    return;
                }
                if self.source == Source::Local
                    && self
                        .shelf()
                        .page
                        .as_ref()
                        .is_some_and(|p| p.rows.is_empty())
                {
                    if busy {
                        ui.disable();
                    }
                    self.empty(ui, body, app);
                    return;
                }
                let (left, right) =
                    body.split_left_right_at_x(body.left() + (body.width() * 0.4).round());
                let mut browse = pane(ui, "browse", left);
                if busy {
                    browse.disable();
                }
                self.browse(&mut browse, app);
                self.preview(ctx);
                if self.shelf().selected().is_some() {
                    ui.painter().vline(
                        left.right(),
                        left.y_range(),
                        Stroke::new(1_f32, theme::colors(ui).rule),
                    );
                    self.details(&mut pane(ui, "details", right));
                } else {
                    self.placeholder(ui, body);
                }
            });
        if self.writing() {
            return true;
        }
        if close || modal.should_close() {
            if zoom && !close {
                self.zoom = false;
                return true;
            }
            return false;
        }
        true
    }

    fn header(&mut self, ui: &mut Ui) -> bool {
        let colors = theme::colors(ui);
        let area = ui.max_rect();
        let mut close = false;
        ui.allocate_ui_with_layout(area.size(), Layout::left_to_right(Align::Center), |ui| {
            ui.label(theme::title(Text::Library.get(), 20.));
            ui.add_space(16.);
            for (source, title) in [
                (Source::Local, Text::LocalTemplates.get()),
                #[cfg(windows)]
                (Source::Overleaf, "Overleaf"),
                (Source::Universe, "Typst Universe"),
            ] {
                let current = self.source == source;
                let ink = if current { colors.green } else { colors.muted };
                let button = ui.add(
                    egui::Button::new(RichText::new(title).size(14.).color(ink))
                        .frame_when_inactive(false)
                        .min_size(vec2(0., 32.)),
                );
                if current {
                    ui.painter().hline(
                        button.rect.x_range(),
                        area.bottom() - 2.,
                        Stroke::new(2_f32, colors.green),
                    );
                }
                if button.clicked() && !current {
                    self.zoom = false;
                    self.select_source(ui.ctx(), source);
                }
                ui.add_space(8.);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = toolbar::icon_button(ui, Glyph::X, Text::Close.get()).clicked();
                let zoomed = self.zoom;
                if zoomed
                    && Icon::ZoomOut
                        .button(ui, "", Text::ZoomOut.get(), false)
                        .clicked()
                {
                    self.zoom = false;
                }
                #[cfg(windows)]
                if !zoomed
                    && self.source == Source::Overleaf
                    && let Some(a) = &self.account.current
                    && a.signed_in
                {
                    let width = ui.available_width().min(155.);
                    ui.allocate_ui_with_layout(
                        vec2(width, 26.),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(a.label()).color(colors.muted))
                                    .truncate(),
                            )
                            .on_hover_text(&a.email);
                        },
                    );
                }
            });
        });
        close
    }

    fn local_actions(&mut self, ui: &mut Ui, app: &App, expanded: bool) {
        let label = if expanded {
            Text::SaveCurrentTemplate
        } else {
            Text::SaveTemplate
        };
        ui.add_enabled_ui(app.enabled(Command::SaveTemplate), |ui| {
            let save = if expanded {
                theme::primary(ui, label.get(), 246.)
            } else {
                ui.add(egui::Button::new(label.get()).min_size(vec2(120., 34.)))
            };
            if save.clicked() {
                self.save_form(app);
            }
        });
        if ui
            .add_sized([102., 34.], egui::Button::new(Text::ImportTemplate.get()))
            .clicked()
            && let Some(zip) = rfd::FileDialog::new()
                .add_filter(Text::TemplateZip.get(), &["zip"])
                .pick_file()
        {
            self.start(ui.ctx(), Text::TemplateBusy, move |_| {
                Ok(Done::Saved(Entry::import(&zip)?.key))
            });
        }
    }

    fn empty(&mut self, ui: &mut Ui, body: Rect, app: &App) {
        let mut area = pane(ui, "empty", body.shrink(20.));
        area.vertical_centered(|ui| {
            ui.add_space(((body.height() - 300.) / 2.).max(6.));
            template_sample(ui);
            ui.add_space(13.);
            ui.label(theme::title(Text::EmptyLibrary.get(), 20.));
            ui.label(RichText::new(Text::LibraryHint.get()).color(theme::colors(ui).muted));
            ui.add_space(17.);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.;
                ui.add_space(((body.width() - 40. - 358.) / 2.).max(0.));
                self.local_actions(ui, app, true);
            });
            self.status(ui);
        });
    }

    fn placeholder(&mut self, ui: &mut Ui, body: Rect) {
        let mut block = pane(
            ui,
            "catalog-status",
            Rect::from_center_size(
                body.center() + vec2(0., 16.),
                vec2(body.width() - 60., 120.),
            ),
        );
        block.vertical_centered(|ui| {
            ui.add_space(20.);
            if self.listing.is_some() {
                ui.spinner();
                ui.add_space(7.);
                ui.weak(Text::LoadingTemplates.get());
            } else if self.shelf().page.is_none() || self.error.is_some() {
                self.status(ui);
                if ui.button(Text::Retry.get()).clicked() {
                    self.load(ui.ctx(), true);
                }
            } else {
                ui.label(RichText::new(Text::NoTemplates.get()).size(17.));
                ui.add_space(9.);
                if ui.button(Text::AllTemplates.get()).clicked() {
                    let source = self.source;
                    let shelf = self.shelf_mut();
                    shelf.category = 0;
                    shelf.number = 0;
                    shelf.query.clear();
                    shelf.filter(source);
                    #[cfg(windows)]
                    if source == Source::Overleaf {
                        self.load(ui.ctx(), false);
                    }
                }
            }
        });
    }

    fn browse(&mut self, ui: &mut Ui, app: &App) {
        let colors = theme::colors(ui);
        let source = self.source;
        let local = source == Source::Local;
        #[cfg(windows)]
        let cloud = source == Source::Overleaf;
        #[cfg(not(windows))]
        let cloud = false;
        let rect = ui.max_rect().shrink2(vec2(14., 14.));
        let (tools, items) = rect.split_top_bottom_at_y(rect.top() + 84.);
        let mut top = pane(ui, "filter", tools);
        let mut submit = false;
        let mut refresh = false;
        let mut filter = false;
        top.spacing_mut().interact_size.y = 28.;
        top.horizontal(|ui| {
            let extra = if cloud { 112. } else { 34. };
            let response = ui
                .allocate_ui(vec2(tools.width() - extra, 34.), |ui| {
                    toolbar::search(ui, &mut self.shelf_mut().query, Text::SearchTemplates)
                })
                .inner;
            filter |= response.changed();
            if cloud {
                submit = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                submit |= ui
                    .add_sized([68., 32.], egui::Button::new(Text::SearchOnline.get()))
                    .clicked();
                if response.changed() && self.shelf().query.trim().is_empty() {
                    submit = true;
                }
            }
            refresh = Icon::Retry
                .button(ui, "", Text::Refresh.get(), false)
                .clicked();
        });
        top.add_space(5.);
        let mut category = self.shelf().category;
        top.horizontal(|ui| {
            if local {
                for (n, name) in [Text::AllTemplates.get(), "LaTeX", "Typst"]
                    .iter()
                    .enumerate()
                {
                    ui.selectable_value(&mut category, n, *name);
                }
            } else {
                egui::ComboBox::from_id_salt("template-category")
                    .selected_text(CATEGORIES[category].0.get())
                    .width(140.)
                    .height(244.)
                    .show_ui(ui, |ui| {
                        for (n, &(label, _, _)) in CATEGORIES.iter().enumerate() {
                            ui.selectable_value(&mut category, n, label.get());
                        }
                    });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(page) = &self.shelf().page
                    && (!cloud || !page.rows.is_empty())
                {
                    ui.label(
                        RichText::new(self.shelf().visible.len().to_string())
                            .size(13.)
                            .color(colors.muted),
                    );
                }
            });
        });
        if category != self.shelf().category {
            self.shelf_mut().category = category;
            if cloud {
                self.shelf_mut().query.clear();
                submit = true;
            } else {
                filter = true;
            }
        }
        if submit || refresh {
            let shelf = self.shelf_mut();
            if submit {
                shelf.number = 0;
            }
            if cloud && !shelf.query.trim().is_empty() {
                shelf.category = 0;
            }
            self.load(ui.ctx(), refresh);
        } else if filter && !cloud {
            self.shelf_mut().filter(source);
        }

        let pages = self.shelf().number > 0 || self.shelf().page.as_ref().is_some_and(|p| p.next);
        let foot = if local || cloud && pages {
            if rect.height() < 420. { 62. } else { 74. }
        } else {
            0.
        };
        let (list, bar) = items.split_top_bottom_at_y(items.bottom() - foot);
        if foot > 0. {
            ui.painter()
                .hline(bar.x_range(), bar.top(), Stroke::new(1_f32, colors.rule));
            let mut bar = pane(ui, "list-actions", bar);
            bar.allocate_ui_with_layout(
                bar.max_rect().size(),
                Layout::left_to_right(Align::Center),
                |ui| {
                    if local {
                        self.local_actions(ui, app, false);
                    } else {
                        let shelf = self.shelf();
                        let mut page = shelf.number;
                        ui.add_enabled_ui(page > 0 && self.listing.is_none(), |ui| {
                            if Icon::Previous
                                .button(ui, Text::PreviousPage.get(), "", false)
                                .clicked()
                            {
                                page -= 1;
                            }
                        });
                        ui.label((shelf.number + 1).to_string());
                        ui.add_enabled_ui(shelf.page.as_ref().is_some_and(|p| p.next), |ui| {
                            if Icon::Next
                                .button(ui, Text::NextPage.get(), "", false)
                                .clicked()
                            {
                                page += 1;
                            }
                        });
                        if page != shelf.number {
                            self.shelf_mut().number = page;
                            self.load(ui.ctx(), false);
                        }
                    }
                },
            );
        }
        let mut list = pane(ui, "results", list);
        if self.shelf().visible.is_empty() {
            return;
        }
        let mut open = false;
        let shelf = self.shelf_mut();
        let step = if !ui.is_enabled() || egui::Popup::is_any_open(ui.ctx()) {
            0
        } else {
            list.input(|i| {
                i.key_pressed(Key::ArrowDown) as isize - i.key_pressed(Key::ArrowUp) as isize
            })
        };
        if step != 0 {
            shelf.selected = shelf
                .selected
                .saturating_add_signed(step)
                .min(shelf.visible.len() - 1);
            shelf.scroll = true;
        }
        let rows = &shelf.page.as_ref().unwrap().rows;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(source as usize)
            .auto_shrink([false; 2]);
        const HEIGHT: f32 = 57.;
        list.spacing_mut().item_spacing.y = 2.;
        if shelf.scroll {
            let offset =
                (shelf.selected as f32 * (HEIGHT + 2.) - list.available_height() * 0.4).max(0.);
            scroll = scroll.vertical_scroll_offset(offset);
            shelf.scroll = false;
        }
        scroll.show_rows(&mut list, HEIGHT, shelf.visible.len(), |ui, indexes| {
            for index in indexes {
                let row = &rows[shelf.visible[index]];
                let entry = &row.entry;
                let selected = index == shelf.selected;
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::click());
                if selected || response.hovered() || response.has_focus() {
                    let color = if selected { colors.tint } else { colors.hover };
                    ui.painter().rect_filled(rect, 6., color);
                    if response.has_focus() {
                        ui.painter().rect_stroke(
                            rect,
                            6.,
                            (1., colors.green),
                            egui::StrokeKind::Inside,
                        );
                    }
                }
                let mut cell = pane(ui, &entry.key, rect.shrink2(vec2(11., 5.)));
                cell.add_space(3.);
                line(
                    &mut cell,
                    &entry.title,
                    14.5,
                    if selected {
                        colors.green
                    } else {
                        ui.visuals().text_color()
                    },
                );
                cell.add_space(2.);
                let sub = match &row.origin {
                    Origin::Local => format!(
                        "{}  ·  {}",
                        if project::is_typst(&entry.main) {
                            "Typst"
                        } else {
                            "LaTeX"
                        },
                        project::display_path(&entry.main)
                    ),
                    Origin::Universe(spec) => format!("{}  ·  {}", spec.version, entry.author),
                    #[cfg(windows)]
                    Origin::Overleaf { .. } => entry.author.clone(),
                };
                line(&mut cell, &sub, 12.5, colors.muted);
                if response.clicked() {
                    shelf.selected = index;
                    open = local && response.double_clicked();
                }
            }
        });
        if open {
            self.use_selected(ui.ctx());
        }
    }

    fn status(&self, ui: &mut Ui) {
        if let Some(label) = self.label {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                #[cfg(windows)]
                if let bytes @ 1.. = self.progress.load(Ordering::Relaxed) {
                    ui.label(format!(
                        "{}  {} KB",
                        Text::TemplateReceiving.get(),
                        bytes.div_ceil(1024)
                    ));
                    return;
                }
                ui.label(label.get());
            });
        } else if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }

    fn use_selected(&mut self, ctx: &Context) {
        let Some(row) = self.shelf().selected().cloned() else {
            return;
        };
        #[cfg(windows)]
        let progress = self.progress.clone();
        self.start(ctx, Text::TemplateDownload, move |stop| {
            install::run(
                row,
                stop,
                #[cfg(windows)]
                progress,
            )
            .map(Done::Use)
        });
    }

    fn details(&mut self, ui: &mut Ui) {
        let colors = theme::colors(ui);
        let Some(row) = self.shelf().selected() else {
            return;
        };
        let entry = &row.entry;
        let local = self.source == Source::Local;
        let stored = self.shelves[Source::Local as usize]
            .page
            .as_ref()
            .is_some_and(|p| p.rows.iter().any(|r| r.entry.key == entry.key));
        let area = ui.max_rect().shrink2(vec2(20., 14.));
        let footer_height = if area.height() < 420. { 62. } else { 74. };
        let (body, footer) = area.split_top_bottom_at_y(area.bottom() - footer_height);
        let heading_height = if entry.description.is_empty()
            || area.height() < 390.
            || matches!(self.cover, Some(Cover::Failed))
        {
            56.
        } else {
            84.
        };
        let (heading, paper) = body.split_top_bottom_at_y(body.top() + heading_height);
        let mut heading = pane(ui, "detail-header", heading);
        heading
            .add(egui::Label::new(theme::title(&entry.title, 18.)).truncate())
            .on_hover_text(&entry.title);
        if !entry.author.is_empty() {
            line(&mut heading, &entry.author, 13., colors.muted);
        } else {
            line(
                &mut heading,
                &project::display_path(&entry.main),
                13.,
                colors.muted,
            );
        }
        if !entry.description.is_empty() && heading_height > 60. {
            let r = heading
                .add(egui::Label::new(RichText::new(&entry.description).size(13.)).truncate());
            r.on_hover_text(&entry.description);
        }
        let (hint, action) = if stored {
            (Text::TemplateOffline, Text::UseTemplate)
        } else {
            match &row.origin {
                #[cfg(windows)]
                Origin::Overleaf { .. } => {
                    if !self.account.current.as_ref().is_some_and(|a| a.signed_in) {
                        (Text::TemplateLoginHint, Text::SignInOverleaf)
                    } else if self.resume {
                        (Text::TemplateRetryDownload, Text::ResumeTemplate)
                    } else {
                        (Text::TemplateOverleafHint, Text::UseTemplate)
                    }
                }
                _ => (Text::TemplateUniverseHint, Text::UseTemplate),
            }
        };
        let (caption, button) = footer.split_left_right_at_x(footer.right() - 150.);
        let mut side = pane(ui, "template-note", caption.shrink2(vec2(0., 3.)));
        let remove = side
            .allocate_ui_with_layout(
                side.max_rect().size(),
                Layout::left_to_right(Align::Center),
                |ui| {
                    if self.label.is_some() || self.error.is_some() {
                        self.status(ui);
                    } else if local {
                        return theme::danger_action(
                            ui,
                            (
                                toolbar::glyph(Glyph::Trash2, 15.),
                                Text::RemoveTemplate.get(),
                            ),
                        )
                        .clicked();
                    } else {
                        ui.add(
                            egui::Label::new(
                                RichText::new(hint.get()).size(13.).color(colors.muted),
                            )
                            .wrap(),
                        );
                    }
                    false
                },
            )
            .inner;
        let mut bar = pane(
            ui,
            "create",
            Rect::from_center_size(button.center(), vec2(150., 34.)),
        );
        let cancel = self.label == Some(Text::TemplateDownload)
            && match self.source {
                Source::Universe => true,
                #[cfg(windows)]
                Source::Overleaf => self.progress.load(Ordering::Relaxed) > 0,
                Source::Local => false,
            };
        if self.action.is_some() && !cancel {
            bar.disable();
        }
        let clicked = if cancel {
            bar.add_sized([150., 34.], egui::Button::new(Text::Cancel.get()))
                .clicked()
        } else {
            theme::primary(&mut bar, action.get(), 150.).clicked()
        };
        if remove {
            self.form = Some(Form::Remove(entry.clone()));
            self.error = None;
        }
        if clicked {
            if let Some(job) = &self.action {
                job.stop.store(true, Ordering::Relaxed);
                return;
            }
            #[cfg(windows)]
            if action == Text::SignInOverleaf {
                self.login(ui.ctx());
                return;
            }
            self.use_selected(ui.ctx());
        }
        self.paper(ui, paper);
    }

    fn paper(&mut self, ui: &mut Ui, rect: Rect) {
        let colors = theme::colors(ui);
        if self.action.is_some() {
            ui.disable();
        }
        ui.painter().rect_filled(rect, 8., colors.canvas);
        let mut page = pane(ui, "paper", rect.shrink(10.));
        match &self.cover {
            Some(Cover::Image(texture)) => {
                let image = texture.size_vec2();
                let draw = |area: Rect, ui: &mut Ui| {
                    ui.painter().rect_filled(area, 0., Color32::WHITE);
                    ui.put(
                        area,
                        egui::Image::new(texture)
                            .fit_to_exact_size(area.size())
                            .sense(Sense::click()),
                    )
                    .on_hover_cursor(if self.zoom {
                        egui::CursorIcon::ZoomOut
                    } else {
                        egui::CursorIcon::ZoomIn
                    })
                    .clicked()
                };
                let clicked = if self.zoom {
                    egui::ScrollArea::vertical()
                        .show(&mut page, |ui| {
                            let size = image * (ui.available_width() / image.x).min(1.5);
                            let area = Rect::from_center_size(
                                pos2(ui.max_rect().center().x, ui.cursor().top() + size.y / 2.),
                                size,
                            );
                            draw(area, ui)
                        })
                        .inner
                } else {
                    let scale =
                        (page.available_width() / image.x).min(page.available_height() / image.y);
                    draw(
                        Rect::from_center_size(rect.center(), image * scale),
                        &mut page,
                    )
                };
                if clicked {
                    self.zoom = !self.zoom;
                    if self.zoom
                        && self.source == Source::Universe
                        && image.y <= 400.
                        && self.preview.is_none()
                        && let Some(row) = self.shelf().selected().cloned()
                    {
                        self.preview = Some(Job::start(ui.ctx(), move |stop| {
                            preview::enlarge(&row, &stop)
                        }));
                    }
                }
                if self.zoom && self.preview.is_some() {
                    ui.put(
                        Rect::from_min_size(rect.min + vec2(12., 12.), vec2(18., 18.)),
                        egui::Spinner::new(),
                    );
                }
            }
            Some(Cover::Text(text)) => {
                page.weak(Text::TemplateSource.get());
                page.separator();
                egui::ScrollArea::vertical()
                    .id_salt(&self.key)
                    .show(&mut page, |ui| {
                        ui.label(RichText::new(text).monospace().size(13.));
                    });
            }
            Some(Cover::Failed) => {
                page.vertical_centered(|ui| {
                    ui.add_space((rect.height() / 2. - 67.).max(0.));
                    ui.label(toolbar::glyph(Glyph::FileQuestionMark, 27.).color(colors.muted));
                    ui.label(Text::TemplatePreviewFailed.get());
                    if let Some(row) = self.shelf().selected()
                        && !row.entry.description.is_empty()
                        && rect.height() > 180.
                    {
                        let mut description = egui::text::LayoutJob::simple(
                            row.entry.description.clone(),
                            egui::FontId::proportional(13.),
                            colors.muted,
                            ui.available_width(),
                        );
                        description.wrap.max_rows = 2;
                        ui.add(egui::Label::new(description))
                            .on_hover_text(&row.entry.description);
                    }
                    if ui
                        .add(egui::Button::new((
                            toolbar::glyph(Glyph::RefreshCw, 15.),
                            Text::Retry.get(),
                        )))
                        .clicked()
                    {
                        self.key.clear();
                    }
                });
            }
            None => {
                let spinner = Rect::from_center_size(rect.center(), vec2(20., 20.));
                page.put(spinner, egui::Spinner::new());
            }
        }
    }

    fn form_window(&mut self, ctx: &Context, app: &App) -> bool {
        let mut confirm = false;
        let mut cancel = false;
        let mut form = self.form.take().unwrap();
        let id = if matches!(form, Form::Save { .. }) {
            "template-save"
        } else {
            "template-remove"
        };
        let modal = super::super::dialog(ctx, id).show(ctx, |ui| {
            ui.set_width(424.);
            if self.writing() {
                ui.disable();
            }
            let (action, enabled) = match &mut form {
                Form::Save { name, focus } => {
                    ui.label(theme::title(Text::SaveCurrentTemplate.get(), 19.));
                    ui.add_space(8.);
                    ui.weak(Text::SaveTemplateHint.get());
                    ui.add_space(12.);
                    ui.label(Text::TemplateName.get());
                    let edit = ui.add(
                        egui::TextEdit::singleline(name)
                            .margin(egui::Margin::symmetric(9, 7))
                            .desired_width(f32::INFINITY)
                            .char_limit(100),
                    );
                    if *focus {
                        edit.request_focus();
                        *focus = false;
                    }
                    let ok = !name.trim().is_empty() && app.enabled(Command::SaveTemplate);
                    confirm = ok && edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    (Text::Save, ok)
                }
                Form::Remove(entry) => {
                    ui.label(theme::title(Text::RemoveTemplate.get(), 19.));
                    ui.add_space(10.);
                    ui.label(&entry.title);
                    ui.weak(Text::RemoveTemplateHint.get());
                    (Text::RemoveTemplate, true)
                }
            };
            self.status(ui);
            ui.add_space(16.);
            theme::actions(ui, |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    let color = if action == Text::RemoveTemplate {
                        theme::colors(ui).danger
                    } else {
                        theme::colors(ui).green
                    };
                    confirm |= theme::filled(ui, action.get(), 108., color).clicked();
                });
                cancel = ui
                    .add_sized([86., 34.], egui::Button::new(Text::Cancel.get()))
                    .clicked();
            });
        });
        if !self.writing() {
            if cancel || modal.should_close() {
                self.error = None;
                return !self.direct;
            }
            if confirm {
                match &form {
                    Form::Save { name, .. } => self.save(ctx, app, name.trim().to_owned()),
                    Form::Remove(entry) => {
                        let entry = entry.clone();
                        self.start(ctx, Text::RemoveTemplate, move |_| {
                            entry.remove()?;
                            Ok(Done::Removed)
                        });
                    }
                }
            }
        }
        self.form = Some(form);
        true
    }
}
