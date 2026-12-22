use super::{Compiler, Preferences, Zoom};
use crate::{
    app::{
        source, theme,
        toolbar::{self, Glyph},
    },
    editor::Editor,
    i18n::{self, Language, Text},
    project,
};
use eframe::egui::{self, Align, FontId, Layout, RichText, Sense, Stroke, StrokeKind, Ui, vec2};

pub(super) fn hint(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(13.).color(theme::colors(ui).muted)).wrap());
}

pub(super) fn row(
    ui: &mut Ui,
    title: Text,
    detail: &str,
    width: f32,
    control: impl FnOnce(&mut Ui),
) {
    let available = ui.available_width();
    let left = (available - width - 16.).max(80.);
    ui.push_id(title, |ui| {
        let height = if ui.clip_rect().height() < 450. {
            42.
        } else {
            48.
        };
        let (rect, _) = ui.allocate_exact_size(vec2(available, height), Sense::hover());
        if ui.rect_contains_pointer(rect) {
            ui.painter().rect_filled(
                rect.expand2(vec2(10., 0.)),
                8.,
                theme::colors(ui).hover.gamma_multiply(0.55),
            );
        }
        let (label, right) = rect.split_left_right_at_x(rect.left() + left);
        let mut label = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(label)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let widget = label.add(egui::Label::new(RichText::new(title.get()).size(14.5)).wrap());
        if !detail.is_empty() {
            widget.on_hover_text(detail);
        }
        control(
            &mut ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(right)
                    .layout(Layout::right_to_left(Align::Center)),
            ),
        );
    });
}

fn toggle(ui: &mut Ui, label: Text, detail: &str, on: &mut bool) {
    let colors = theme::colors(ui);
    row(ui, label, detail, 40., |ui| {
        let (hit, mut response) = ui.allocate_exact_size(vec2(38., 34.), Sense::click());
        let rect = hit.shrink2(vec2(0., 6.));
        if response.clicked() {
            *on = !*on;
            response.mark_changed();
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Checkbox,
                ui.is_enabled(),
                *on,
                label.get(),
            )
        });
        let t = ui.ctx().animate_bool_with_time_and_easing(
            response.id,
            *on,
            0.15,
            egui::emath::easing::cubic_out,
        );
        let mut fill = if *on {
            colors.green
        } else {
            colors.muted.lerp_to_gamma(colors.panel, 0.24)
        };
        if response.hovered() {
            fill = fill.lerp_to_gamma(colors.ink, 0.2);
        }
        ui.painter().rect_filled(rect, 11., fill);
        ui.painter().circle_filled(
            rect.left_center() + vec2(11. + 16. * t, 0.),
            8.,
            colors.panel,
        );
        if !detail.is_empty() {
            response.clone().on_hover_text(detail);
        }
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect.expand(2.),
                12.,
                Stroke::new(1_f32, colors.green),
                StrokeKind::Outside,
            );
        }
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    });
}

fn chevron(ui: &Ui, rect: egui::Rect, visuals: &egui::style::WidgetVisuals, open: bool) {
    let icon = if open {
        Glyph::ChevronUp
    } else {
        Glyph::ChevronDown
    };
    toolbar::paint(ui, icon, rect.center(), 15., visuals.text_color());
}

fn choice<T: Copy + PartialEq>(ui: &mut Ui, value: &mut T, choices: &[(T, Text)]) {
    let selected = choices.iter().find(|(v, _)| v == value).unwrap().1;
    egui::ComboBox::from_id_salt("value")
        .width(168.)
        .icon(chevron)
        .selected_text(selected.get())
        .show_ui(ui, |ui| {
            for &(v, label) in choices {
                ui.selectable_value(value, v, label.get());
            }
        });
}

pub(super) fn general(ui: &mut Ui, prefs: &mut Preferences) {
    row(ui, Text::Language, "", 168., |ui| {
        choice(
            ui,
            &mut prefs.language,
            &[
                (Language::Chinese, Text::Chinese),
                (Language::English, Text::English),
            ],
        );
    });
    row(
        ui,
        Text::OpeningView,
        Text::OpeningViewHint.get(),
        266.,
        |ui| {
            if let Some(view) = toolbar::view_switch(ui, prefs.opening_view, false) {
                prefs.opening_view = view;
            }
        },
    );
    toggle(ui, Text::SidebarStart, "", &mut prefs.sidebar);
    toggle(
        ui,
        Text::PairDelimiters,
        Text::PairHint.get(),
        &mut prefs.auto_pair,
    );
    #[cfg(windows)]
    toggle(
        ui,
        Text::Acceleration,
        Text::AccelerationHint.get(),
        &mut prefs.hardware_acceleration,
    );
}

pub(super) fn appearance(ui: &mut Ui, prefs: &mut Preferences, typst: bool) {
    row(ui, Text::Theme, Text::ThemeHint.get(), 168., |ui| {
        if let Some(dark) = toolbar::segmented(
            ui,
            prefs.dark_mode,
            false,
            &[
                (false, Glyph::Sun, Text::Light),
                (true, Glyph::Moon, Text::Dark),
            ],
        ) {
            prefs.dark_mode = dark;
        }
    });
    let compact = ui.clip_rect().height() < 450.;
    ui.add_space(if compact { 3. } else { 9. });
    egui::Frame::new()
        .fill(theme::colors(ui).source)
        .stroke(theme::colors(ui).edge())
        .corner_radius(9)
        .inner_margin(egui::Margin::symmetric(16, if compact { 7 } else { 12 }))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.style_mut().text_styles.insert(
                egui::TextStyle::Monospace,
                FontId::monospace(prefs.font_size),
            );
            ui.spacing_mut().item_spacing = vec2(14., 2.);
            ui.spacing_mut().interact_size.y = source::line_height(prefs.font_size);
            let sample = if typst {
                Text::TypstSample
            } else {
                Text::SourceSample
            };
            let lines = if compact && prefs.font_size > 18. {
                2
            } else {
                3
            };
            for (n, line) in sample.get().lines().take(lines).enumerate() {
                ui.horizontal(|ui| {
                    if prefs.numbers {
                        ui.label(
                            RichText::new((n + 1).to_string())
                                .monospace()
                                .size(12.)
                                .color(theme::colors(ui).muted),
                        );
                    }
                    ui.label(source::sample(ui, line, typst));
                });
            }
        });
    ui.add_space(3.);
    row(ui, Text::SourceFontSize, "", 206., |ui| {
        let colors = theme::colors(ui);
        ui.spacing_mut().slider_width = 126.;
        ui.spacing_mut().slider_rail_height = 4.;
        ui.spacing_mut().interact_size.y = 20.;
        ui.visuals_mut().selection.bg_fill = colors.green;
        let widgets = &mut ui.visuals_mut().widgets;
        for state in [
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
        ] {
            state.fg_stroke = Stroke::new(2_f32, colors.green);
        }
        ui.add(
            egui::Slider::new(&mut prefs.font_size, 11.0..=24.)
                .integer()
                .trailing_fill(true)
                .suffix(" pt"),
        );
    });
    toggle(ui, Text::LineNumbers, "", &mut prefs.numbers);
    row(
        ui,
        Text::DefaultZoom,
        Text::DefaultZoomHint.get(),
        254.,
        |ui| {
            if let Zoom::Scale(n) = &mut prefs.zoom {
                let mut percent = (*n * 100.).round();
                if ui
                    .add(
                        egui::DragValue::new(&mut percent)
                            .range(25.0..=400.)
                            .suffix("%"),
                    )
                    .changed()
                {
                    *n = percent / 100.;
                }
            }
            let custom = if matches!(prefs.zoom, Zoom::Scale(_)) {
                prefs.zoom
            } else {
                Zoom::Scale(1.)
            };
            choice(
                ui,
                &mut prefs.zoom,
                &[
                    (Zoom::Width, Text::FitWidth),
                    (Zoom::Page, Text::FitPage),
                    (custom, Text::Fixed),
                ],
            );
        },
    );
}

pub(super) fn reset_appearance(ui: &mut Ui, prefs: &mut Preferences) {
    if ui
        .add(
            egui::Button::new((
                toolbar::glyph(Glyph::RotateCcw, 15.),
                Text::ResetAppearance.get(),
            ))
            .frame_when_inactive(false),
        )
        .clicked()
    {
        let defaults = Preferences::default();
        prefs.dark_mode = defaults.dark_mode;
        prefs.font_size = defaults.font_size;
        prefs.numbers = defaults.numbers;
        prefs.zoom = defaults.zoom;
    }
}

pub(super) fn notifications(ui: &mut Ui, prefs: &mut Preferences) {
    toggle(
        ui,
        Text::SaveConfirmation,
        Text::SaveConfirmationHint.get(),
        &mut prefs.save_confirmation,
    );
    row(
        ui,
        Text::NoticeDuration,
        Text::NoticeHint.get(),
        90.,
        |ui| {
            ui.add(
                egui::DragValue::new(&mut prefs.notice_seconds)
                    .range(1..=10)
                    .suffix(Text::SecondsUnit.get()),
            );
        },
    );
}

impl Compiler {
    pub(super) fn show(&mut self, ui: &mut Ui, e: &Editor) {
        let mut next = None;
        row(ui, Text::PreviewTarget, "", 248., |ui| {
            let label = if self.main.as_os_str().is_empty() {
                Text::SelectTarget.get().to_owned()
            } else {
                self.main.to_string_lossy().into_owned()
            };
            egui::ComboBox::from_id_salt("target")
                .width(242.)
                .icon(chevron)
                .truncate()
                .selected_text(&label)
                .show_ui(ui, |ui| {
                    ui.set_max_width(270.);
                    if let Some(inputs) = &e.inputs {
                        for (file, text) in &inputs.texts {
                            if (project::is_typst(file)
                                || project::is_tex(file)
                                    && text
                                        .lines()
                                        .any(|l| l.trim_start().starts_with(r"\documentclass")))
                                && ui
                                    .selectable_label(
                                        self.main == *file,
                                        file.to_string_lossy().as_ref(),
                                    )
                                    .clicked()
                                && self.main != *file
                            {
                                next = Some(file.clone());
                            }
                        }
                    }
                })
                .response
                .on_hover_text(label);
        });
        if let Some(next) = next {
            match Self::read(e, next) {
                Ok(target) => *self = target,
                Err(err) => {
                    ui.colored_label(ui.visuals().error_fg_color, err.to_string());
                }
            }
        }
        if self.main.as_os_str().is_empty() {
            return;
        }
        let reason = if self.engine_changed() {
            Text::EngineHint.get().to_owned()
        } else if let Some(other) = self.detected.suggestion {
            i18n::engine_hint(self.detected.name, self.detected.reason, other)
        } else {
            self.detected.reason.to_owned()
        };
        row(ui, Text::Compiler, &reason, 168., |ui| {
            if project::is_typst(&self.main) {
                ui.label(Text::TypstCompiler.get());
            } else {
                egui::ComboBox::from_id_salt("compiler")
                    .width(168.)
                    .icon(chevron)
                    .selected_text(&self.engine)
                    .show_ui(ui, |ui| {
                        for name in ["LuaLaTeX", "XeLaTeX", "pdfLaTeX"] {
                            ui.selectable_value(&mut self.engine, name.into(), name);
                        }
                    });
            }
        });
        if self.detected.suggestion.is_some() || self.engine_changed() {
            hint(ui, &reason);
        }
        if self.engine_changed() {
            ui.monospace(format!("% !TeX program = {}", self.engine.to_lowercase()));
            ui.add_space(8.);
        }
        toggle(
            ui,
            Text::AutoCompile,
            Text::AutoCompileHint.get(),
            &mut self.automatic,
        );
    }
}
