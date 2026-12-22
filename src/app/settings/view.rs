use super::{Section, Settings, controls};
use crate::{
    app::{
        preferences::Preferences,
        theme,
        toolbar::{self, Glyph},
    },
    editor::Editor,
    i18n::{self, Language, Text},
};
use eframe::egui::{
    self, Align, Align2, FontId, Key, Layout, Modifiers, Rect, RichText, Sense, Stroke, StrokeKind,
    Ui, UiBuilder, pos2, vec2,
};

const SECTIONS: &[(Section, Text, &[Text])] = &[
    (
        Section::General,
        Text::General,
        &[
            Text::Language,
            Text::OpeningView,
            Text::SidebarStart,
            Text::PairDelimiters,
            Text::Acceleration,
        ],
    ),
    (
        Section::Appearance,
        Text::Appearance,
        &[
            Text::Theme,
            Text::ThemeHint,
            Text::Light,
            Text::Dark,
            Text::SourceFontSize,
            Text::LineNumbers,
            Text::DefaultZoom,
            Text::FitPage,
            Text::FitWidth,
            Text::DefaultZoomHint,
        ],
    ),
    (
        Section::Notifications,
        Text::Notifications,
        &[Text::SaveConfirmation, Text::NoticeDuration],
    ),
    (Section::Shortcuts, Text::Shortcuts, &[]),
    (
        Section::Compiler,
        Text::Typesetting,
        &[
            Text::PreviewTarget,
            Text::Compiler,
            Text::AutoCompile,
            Text::CurrentProject,
            Text::TexLive,
            Text::InstallLocation,
        ],
    ),
    (
        Section::Git,
        Text::Git,
        &[Text::History, Text::GitHistoryLimit, Text::GitHint],
    ),
    #[cfg(windows)]
    (
        Section::Overleaf,
        Text::Overleaf,
        &[
            Text::CloudAccount,
            Text::SignInOverleaf,
            Text::SignOutOverleaf,
            Text::OverleafProjects,
            Text::CloudDestination,
        ],
    ),
    (
        Section::About,
        Text::About,
        &[
            Text::Updates,
            Text::Support,
            Text::ReleaseNotes,
            Text::CopyVersion,
            Text::ProgramLocation,
            Text::CheckUpdates,
            Text::CurrentVersion,
            Text::ProjectPage,
            Text::Feedback,
            Text::License,
            Text::Credits,
        ],
    ),
];

impl Settings {
    pub(super) fn window(
        &mut self,
        ctx: &egui::Context,
        e: &Editor,
        saved: &Preferences,
    ) -> (bool, bool) {
        self.shortcuts.listen(ctx, &mut self.prefs);
        let size = (ctx.screen_rect().size() - vec2(36., 36.)).min(vec2(936., 666.));
        // Keep the foreground layer available to reopened combo boxes.
        let id = egui::Id::new("preferences");
        let modal = theme::modal(ctx, id, 0)
            .area(egui::Modal::default_area(id).order(egui::Order::Middle))
            .show(ctx, |ui| {
                let (area, _) = ui.allocate_exact_size(size, Sense::hover());
                let (left, right) = area
                    .split_left_right_at_x(area.left() + if size.x < 800. { 194. } else { 224. });
                let (body, footer) = right
                    .split_top_bottom_at_y(area.bottom() - if size.y < 530. { 52. } else { 64. });
                let child = |id, rect| UiBuilder::new().id_salt(id).max_rect(rect);
                self.navigation(&mut ui.new_child(child("settings-index", left)));
                ui.painter()
                    .vline(left.right(), left.y_range(), theme::colors(ui).edge());
                self.content(&mut ui.new_child(child("settings-content", body)), e);
                ui.painter()
                    .hline(right.x_range(), footer.top(), (1., theme::colors(ui).rule));
                let pending =
                    self.prefs != *saved || self.compiler.as_ref().is_ok_and(|c| c.changed(e));
                let mut bar = ui.new_child(
                    child("settings-actions", footer.shrink2(vec2(24., 0.)))
                        .layout(Layout::right_to_left(Align::Center)),
                );
                bar.spacing_mut().item_spacing.x = 10.;
                let apply = pending
                    && theme::primary(&mut bar, Text::Apply.in_language(self.prefs.language), 100.)
                        .clicked();
                let close = if pending { Text::Cancel } else { Text::Close };
                let cancel = bar
                    .add_sized([86., 34.], egui::Button::new(close.get()))
                    .clicked();
                if let Some(error) = &self.error {
                    bar.add(
                        egui::Label::new(RichText::new(error).color(bar.visuals().error_fg_color))
                            .truncate(),
                    )
                    .on_hover_text(error);
                } else if let Ok(c) = &self.compiler
                    && c.engine_changed()
                {
                    let note = i18n::change_compiler(c.main.display());
                    bar.add(
                        egui::Label::new(RichText::new(&note).color(bar.visuals().warn_fg_color))
                            .truncate(),
                    )
                    .on_hover_text(note);
                } else {
                    #[cfg(windows)]
                    if self.prefs.hardware_acceleration != saved.hardware_acceleration {
                        bar.add(
                            egui::Label::new(
                                RichText::new(Text::AccelerationHint.get())
                                    .color(theme::colors(ui).muted),
                            )
                            .wrap(),
                        );
                    }
                }
                (apply, cancel)
            });
        let (apply, cancel) = modal.inner;
        (apply, cancel || modal.should_close())
    }

    fn navigation(&mut self, ui: &mut Ui) {
        let colors = theme::colors(ui);
        let rect = ui.max_rect();
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius {
                nw: 14,
                sw: 14,
                ..Default::default()
            },
            colors.navigation,
        );
        let compact = rect.height() < 530.;
        let mut ui = ui.new_child(
            UiBuilder::new().max_rect(rect.shrink2(vec2(12., if compact { 10. } else { 22. }))),
        );
        ui.spacing_mut().item_spacing.y = if compact { 2. } else { 4. };
        ui.horizontal(|ui| {
            ui.add_space(8.);
            ui.label(theme::title(Text::Settings.get(), 20.));
        });
        ui.add_space(if compact { 6. } else { 13. });
        let before = self.search.clone();
        let response = toolbar::search(&mut ui, &mut self.search, Text::SearchSettings);
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            response.request_focus();
        }
        ui.add_space(if compact { 6. } else { 12. });
        let query = self.search.trim().to_lowercase();
        let mut found = false;
        let active = self.jump.unwrap_or(self.active);
        for &(section, title, keys) in SECTIONS {
            if !query.is_empty() {
                if !std::iter::once(&title).chain(keys).any(|label| {
                    [Language::Chinese, Language::English]
                        .into_iter()
                        .any(|lang| label.in_language(lang).to_lowercase().contains(&query))
                }) {
                    continue;
                }
                if !found && before != self.search {
                    self.jump = Some(section);
                }
            } else if section == Section::About {
                let gap = (ui.available_height() - 47.).max(0.);
                ui.add_space(gap);
            } else if section == Section::Compiler {
                let gap = if compact { 4. } else { 12. };
                ui.add_space(gap);
                ui.separator();
                ui.add_space(gap);
            }
            found = true;
            let selected = active == section;
            let (r, button) = ui.allocate_exact_size(
                vec2(ui.available_width(), if compact { 32. } else { 38. }),
                Sense::click(),
            );
            button.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    true,
                    selected,
                    title.get(),
                )
            });
            if selected || button.hovered() || button.has_focus() {
                ui.painter().rect(
                    r,
                    7.,
                    if selected { colors.tint } else { colors.hover },
                    if button.has_focus() {
                        Stroke::new(1_f32, colors.green)
                    } else {
                        Stroke::NONE
                    },
                    StrokeKind::Inside,
                );
            }
            let ink = if selected { colors.green } else { colors.ink };
            section.icon(&ui, r.left_center() + vec2(18., 0.), ink);
            ui.painter().text(
                r.left_center() + vec2(37., 0.),
                Align2::LEFT_CENTER,
                title.get(),
                if selected {
                    theme::heading(14.)
                } else {
                    FontId::proportional(14.)
                },
                ink,
            );
            if button
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.jump = Some(section);
                self.search.clear();
                response.surrender_focus();
            }
        }
        if !found {
            ui.label(RichText::new(Text::NoResults.get()).color(colors.muted));
        }
    }

    fn content(&mut self, ui: &mut Ui, e: &Editor) {
        // A translated scroll rect can lose precision exactly at the heading cutoff.
        let height = ui.max_rect().height();
        ui.set_clip_rect(ui.max_rect());
        ui.visuals_mut().clip_rect_margin = 0.;
        let jump = if ui.is_sizing_pass() {
            self.jump
        } else {
            self.jump.take()
        };
        let scroll = egui::ScrollArea::vertical()
            .id_salt("all-settings")
            .auto_shrink([false, false])
            .animated(false)
            .show(ui, |ui| {
                let top = ui.next_widget_position().y;
                let margin = if ui.available_width() < 535. {
                    22.
                } else {
                    32.
                };
                let width = ui.available_width() - margin * 2.;
                ui.spacing_mut().item_spacing.y = 0.;
                // A jump can show several short sections. Keep each heading with
                // its first control at every jump position, even while scrolling.
                let mut sections = Vec::with_capacity(SECTIONS.len());
                for &(section, title, _) in SECTIONS {
                    let y = ui.next_widget_position().y - top;
                    if let Some(gap) = sections
                        .iter()
                        .map(|(_, start, _)| start + height - y)
                        .find(|gap| (0.0..116.).contains(gap))
                    {
                        ui.add_space(gap);
                    }
                    let y = ui.next_widget_position().y;
                    if jump == Some(section) {
                        ui.scroll_to_rect(
                            Rect::from_min_size(pos2(ui.max_rect().left(), y), egui::Vec2::ZERO),
                            Some(Align::TOP),
                        );
                    }
                    ui.push_id(section, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.add_space(margin);
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                if section == Section::About {
                                    // Measure from the start of this section, before the links.
                                    ui.set_min_height(height);
                                }
                                ui.spacing_mut().item_spacing = vec2(8., 4.);
                                ui.spacing_mut().interact_size.y = 30.;
                                let compact_about = section == Section::About && height < 500.;
                                ui.add_space(if compact_about {
                                    12.
                                } else if section == Section::General {
                                    20.
                                } else {
                                    23.
                                });
                                ui.horizontal(|ui| {
                                    let heading = ui.label(theme::title(title.get(), 20.));
                                    if section == Section::Git {
                                        heading.on_hover_text(Text::GitHint.get());
                                        self.services.git_check(ui);
                                    } else if section == Section::Appearance {
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                controls::reset_appearance(ui, &mut self.prefs);
                                            },
                                        );
                                    } else if section == Section::Compiler {
                                        ui.label(
                                            RichText::new(Text::CurrentProject.get())
                                                .color(theme::colors(ui).muted)
                                                .size(13.),
                                        );
                                    }
                                });
                                ui.add_space(if compact_about || section == Section::Git {
                                    2.
                                } else {
                                    10.
                                });
                                match section {
                                    Section::General => controls::general(ui, &mut self.prefs),
                                    Section::Appearance => {
                                        controls::appearance(ui, &mut self.prefs, e.typst_source())
                                    }
                                    Section::Notifications => {
                                        controls::notifications(ui, &mut self.prefs)
                                    }
                                    Section::Shortcuts => self.shortcuts.show(ui, &self.prefs),
                                    Section::Compiler => match &mut self.compiler {
                                        Ok(c) => {
                                            c.show(ui, e);
                                            self.services.tex_live(ui, &c.engine);
                                        }
                                        Err(err) => {
                                            ui.colored_label(
                                                ui.visuals().error_fg_color,
                                                err.to_string(),
                                            );
                                        }
                                    },
                                    Section::Git => self.services.git(ui, &mut self.prefs),
                                    #[cfg(windows)]
                                    Section::Overleaf => self.services.overleaf(ui, e),
                                    Section::About => self.services.about(ui),
                                }
                                ui.add_space(3.);
                            });
                        });
                    });
                    let end = ui.next_widget_position().y;
                    sections.push((section, y - top, end - top));
                }
                sections
            });
        // The index is drawn first. Use the next offset and skip trailing gaps
        // when the previous section no longer has a readable line in view.
        let cutoff = scroll.state.offset.y + ui.text_style_height(&egui::TextStyle::Body);
        self.active = scroll
            .inner
            .into_iter()
            .find(|(_, _, end)| *end > cutoff)
            .map_or(Section::About, |(section, ..)| section);
    }
}

impl Section {
    fn icon(self, ui: &Ui, center: egui::Pos2, ink: egui::Color32) {
        let icon = match self {
            Self::General => Glyph::SlidersHorizontal,
            Self::Appearance => Glyph::Palette,
            Self::Notifications => Glyph::Bell,
            Self::Shortcuts => Glyph::Keyboard,
            Self::Compiler => Glyph::FileCog,
            Self::Git => Glyph::GitBranch,
            Self::About => Glyph::Info,
            #[cfg(windows)]
            Self::Overleaf => return toolbar::overleaf_mark(ui, center, 17., ink),
        };
        toolbar::paint(ui, icon, center, 17., ink);
    }
}
