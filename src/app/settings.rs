use super::preferences::{Preferences, Zoom};
use crate::i18n::{self, Text};
use crate::{editor::Editor, project, typeset};
use anyhow::Result;
use eframe::egui;
use std::path::PathBuf;

pub struct Settings {
    prefs: Preferences,
    engine: String,
    detected: typeset::Selection,
    original: String,
    main: PathBuf,
    changed_main: bool,
    pub error: Option<String>,
}
impl Settings {
    pub(super) fn suggest(p: &Preferences, e: &Editor, engine: &str) -> Result<Self> {
        let mut s = Self::new(p, e)?;
        s.engine = engine.to_owned();
        Ok(s)
    }
    pub fn new(p: &Preferences, e: &Editor) -> Result<Self> {
        Self::for_target(p, e, e.main.clone())
    }
    pub(super) fn for_target(
        p: &Preferences,
        e: &Editor,
        main: std::path::PathBuf,
    ) -> Result<Self> {
        let original = e.current_text(&main)?;
        let detected = detect(e, &main, &original);
        Ok(Self {
            prefs: p.clone(),
            engine: detected.name.into(),
            detected,
            original,
            main,
            changed_main: false,
            error: None,
        })
    }
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        e: &mut Editor,
        p: &mut Preferences,
        zoom: &mut Zoom,
    ) -> Result<bool> {
        let mut apply = false;
        let mut cancel = false;
        let modal = egui::Modal::new("preferences".into()).show(ctx, |ui| {
            ui.set_width(430.);
            ui.heading(Text::Settings.get());
            ui.separator();
            ui.strong(Text::Editor.get());
            egui::Grid::new("editor-prefs")
                .num_columns(2)
                .spacing([18., 9.])
                .show(ui, |ui| {
                    ui.label(Text::Language.get());
                    ui.horizontal(|ui| {
                        let language = &mut self.prefs.language;
                        ui.selectable_value(language, i18n::Language::Chinese, Text::Chinese.get());
                        ui.selectable_value(language, i18n::Language::English, Text::English.get());
                    });
                    ui.end_row();
                    ui.label(Text::SourceFontSize.get());
                    ui.add(
                        egui::Slider::new(&mut self.prefs.font_size, 11.0..=24.)
                            .integer()
                            .suffix(" pt"),
                    );
                    ui.end_row();
                    ui.label(Text::DefaultZoom.get());
                    ui.horizontal(|ui| {
                        let mode = &mut self.prefs.zoom;
                        let fixed = matches!(mode, Zoom::Scale(_));
                        ui.selectable_value(mode, Zoom::Width, Text::FitWidth.get());
                        ui.selectable_value(mode, Zoom::Page, Text::FitPage.get());
                        if ui.selectable_label(fixed, Text::Fixed.get()).clicked() && !fixed {
                            *mode = Zoom::Scale(1.);
                        }
                        if let Zoom::Scale(n) = mode {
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
                    });
                    ui.end_row();
                    ui.label(Text::Workspace.get());
                    ui.checkbox(&mut self.prefs.auto_pair, Text::PairDelimiters.get());
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut self.prefs.numbers, Text::LineNumbers.get());
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut self.prefs.sidebar, Text::OpenSidebar.get());
                    ui.end_row();
                    #[cfg(windows)]
                    {
                        ui.label(Text::Graphics.get());
                        ui.checkbox(
                            &mut self.prefs.hardware_acceleration,
                            Text::Acceleration.get(),
                        )
                        .on_hover_text(Text::AccelerationHint.get());
                        ui.end_row();
                    }
                });
            ui.separator();
            ui.strong(Text::CurrentProject.get());
            let old = self.main.clone();
            egui::ComboBox::from_label(Text::PreviewTarget.get())
                .selected_text(self.main.display().to_string())
                .show_ui(ui, |ui| {
                    if let Some(inputs) = &e.inputs {
                        for (file, text) in &inputs.texts {
                            if project::is_typst(file)
                                || project::is_tex(file)
                                    && text
                                        .lines()
                                        .any(|l| l.trim_start().starts_with(r"\documentclass"))
                            {
                                ui.selectable_value(
                                    &mut self.main,
                                    file.clone(),
                                    file.display().to_string(),
                                );
                            }
                        }
                    }
                });
            if self.main != old {
                self.changed_main = true;
            }
            if self.main.as_os_str().is_empty() {
                ui.weak(Text::SelectTarget.get());
            } else if project::is_typst(&self.main) {
                ui.label(Text::TypstCompiler.get());
            } else {
                egui::ComboBox::from_label(Text::Compiler.get())
                    .selected_text(&self.engine)
                    .show_ui(ui, |ui| {
                        for name in ["LuaLaTeX", "XeLaTeX", "pdfLaTeX"] {
                            ui.selectable_value(&mut self.engine, name.into(), name);
                        }
                    });
            }
            let selected = &self.detected;
            if self.engine != selected.name {
                ui.weak(Text::EngineHint.get());
            } else if let Some(other) = selected.suggestion {
                ui.weak(i18n::engine_hint(selected.name, selected.reason, other));
            } else {
                ui.weak(selected.reason);
            }
            if let Some(msg) = &self.error {
                ui.label(msg);
            }
            ui.separator();
            ui.horizontal(|ui| {
                apply = ui
                    .button(Text::Apply.in_language(self.prefs.language))
                    .clicked();
                cancel = ui.button(Text::Cancel.get()).clicked();
            });
        });
        if self.changed_main {
            self.original = e.current_text(&self.main)?;
            self.detected = detect(e, &self.main, &self.original);
            self.engine = self.detected.name.into();
            self.changed_main = false;
        }
        if apply {
            if self.engine != self.detected.name {
                let mut lines: Vec<_> = self
                    .original
                    .trim_start_matches('\u{feff}')
                    .split_inclusive('\n')
                    .map(str::to_owned)
                    .collect();
                let eol = if self.original.contains("\r\n") {
                    "\r\n"
                } else {
                    "\n"
                };
                let directive = format!("% !TeX program = {}{eol}", self.engine.to_lowercase());
                if let Some((line, _)) = typeset::directive(&self.original) {
                    lines[line] = directive;
                } else {
                    lines.insert(0, directive);
                }
                let next = format!(
                    "{}{}",
                    if self.original.starts_with('\u{feff}') {
                        "\u{feff}"
                    } else {
                        ""
                    },
                    lines.concat()
                );
                e.write_text(&self.main, &self.original, &next)?;
                self.original = next;
                if self.main == e.file {
                    e.reload()?;
                }
                if let Some(d) = &mut e.untitled {
                    d.blank = false;
                }
            }
            if self.main != e.main {
                e.select_target(&self.main)?;
            }
            self.prefs.save()?;
            self.prefs.language.activate();
            if self.prefs.zoom != p.zoom {
                *zoom = self.prefs.zoom;
            }
            *p = self.prefs.clone();
            return Ok(true);
        }
        Ok(cancel || modal.should_close())
    }
}
fn detect(e: &Editor, main: &std::path::Path, s: &str) -> typeset::Selection {
    if main.as_os_str().is_empty() {
        return typeset::Selection {
            name: "",
            reason: "",
            suggestion: None,
        };
    }
    if project::is_typst(main) {
        return typeset::Selection {
            name: "Typst",
            reason: Text::LocalTypst.get(),
            suggestion: None,
        };
    }
    if let Some(inputs) = e.inputs.as_ref() {
        inputs.selection(main, s)
    } else {
        typeset::project_selection(s, main, project::draft::manifest(&e.root).as_deref())
    }
}
pub(crate) fn engine_name(e: &Editor, s: &str) -> &'static str {
    detect(e, &e.main, s).name
}

pub(super) fn suggested_engine(e: &Editor) -> Option<&'static str> {
    if e.is_typst() {
        return None;
    }
    e.inputs
        .as_ref()
        .and_then(|i| i.texts.get(&e.main))
        .and_then(|s| detect(e, &e.main, s).suggestion)
        .or_else(|| e.compile_log.suggested_engine())
}
