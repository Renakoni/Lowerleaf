use super::preferences::{Preferences, Zoom};
use crate::{editor::Editor, project, typeset};
use anyhow::{Result, ensure};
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
        let original = e.current_text(&e.main)?;
        let detected = detect(e, &e.main, &original);
        Ok(Self {
            prefs: p.clone(),
            engine: detected.name.into(),
            detected,
            original,
            main: e.main.clone(),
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
            ui.set_width(390.);
            ui.heading("设置");
            ui.separator();
            ui.strong("编辑器");
            egui::Grid::new("editor-prefs")
                .num_columns(2)
                .spacing([18., 9.])
                .show(ui, |ui| {
                    ui.label("源码字号");
                    ui.add(
                        egui::Slider::new(&mut self.prefs.font_size, 11.0..=24.)
                            .integer()
                            .suffix(" pt"),
                    );
                    ui.end_row();
                    ui.label("默认页面缩放");
                    ui.horizontal(|ui| {
                        let mode = &mut self.prefs.zoom;
                        let fixed = matches!(mode, Zoom::Scale(_));
                        ui.selectable_value(mode, Zoom::Width, "适合宽度");
                        ui.selectable_value(mode, Zoom::Page, "整页");
                        if ui.selectable_label(fixed, "固定").clicked() && !fixed {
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
                    ui.label("工作区");
                    ui.checkbox(&mut self.prefs.numbers, "显示源码行号");
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut self.prefs.sidebar, "展开侧栏");
                    ui.end_row();
                });
            ui.separator();
            ui.strong("当前工程");
            let old = self.main.clone();
            egui::ComboBox::from_label("编译主文件")
                .selected_text(self.main.display().to_string())
                .show_ui(ui, |ui| {
                    if let Some(inputs) = &e.inputs {
                        for (file, text) in &inputs.texts {
                            if project::is_tex(file)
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
            egui::ComboBox::from_label("编译引擎")
                .selected_text(&self.engine)
                .show_ui(ui, |ui| {
                    for name in ["LuaLaTeX", "XeLaTeX", "pdfLaTeX"] {
                        ui.selectable_value(&mut self.engine, name.into(), name);
                    }
                });
            let selected = &self.detected;
            if self.engine != selected.name {
                ui.weak("应用后会将引擎选择写入主文件开头。");
            } else if let Some(other) = selected.suggestion {
                ui.weak(format!(
                    "当前指定了 {}。{}可尝试 {other}。",
                    selected.name, selected.reason
                ));
            } else {
                ui.weak(selected.reason);
            }
            if let Some(msg) = &self.error {
                ui.label(msg);
            }
            ui.separator();
            ui.horizontal(|ui| {
                apply = ui.button("应用设置").clicked();
                cancel = ui.button("取消").clicked();
            });
        });
        if self.changed_main {
            self.original = e.current_text(&self.main)?;
            self.detected = detect(e, &self.main, &self.original);
            self.engine = self.detected.name.into();
            self.changed_main = false;
        }
        if apply {
            let path = e.root.join(&self.main);
            if self.engine != self.detected.name {
                ensure!(
                    e.current_text(&self.main)? == self.original,
                    "主文件已在外部更新，请重新打开设置"
                );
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
                let mut next = Editor::open_in(&path, Some(&e.root), ctx)?;
                ensure!(next.main == self.main, "此文件指定了其他主文件");
                crate::project::draft::remember_main(&e.root, &self.main)?;
                next.untitled = e.untitled.take();
                if let Some(d) = &mut next.untitled {
                    d.entry = path;
                }
                if e.reviewing {
                    next.set_review(true)?;
                }
                *e = next;
            }
            self.prefs.save()?;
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
    e.inputs
        .as_ref()
        .and_then(|i| i.texts.get(&e.main))
        .and_then(|s| detect(e, &e.main, s).suggestion)
        .or_else(|| e.compile_log.suggested_engine())
}
