use crate::{editor::Editor, project, typeset};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::PathBuf};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub sidebar: bool,
    pub numbers: bool,
    pub font_size: f32,
    pub zoom: f32,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            sidebar: false,
            numbers: true,
            font_size: 14.,
            zoom: 1.,
        }
    }
}
impl Preferences {
    pub(crate) fn path() -> Result<PathBuf> {
        let dir = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
            .context("找不到用户设置目录")?;
        Ok(dir.join("Lowerleaf").join("settings.json"))
    }
    pub fn load() -> Self {
        let mut p: Self = Self::path()
            .ok()
            .and_then(|p| fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        p.font_size = p.font_size.clamp(11., 24.);
        p.zoom = p.zoom.clamp(0.55, 2.5);
        p
    }
    pub fn save(&self) -> Result<()> {
        let path = Self::path()?;
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&serde_json::to_vec_pretty(self)?)?;
        tmp.persist(path)?;
        Ok(())
    }
}
pub struct Settings {
    prefs: Preferences,
    engine: String,
    original: String,
    main: PathBuf,
    changed_main: bool,
    pub error: Option<String>,
}
impl Settings {
    pub fn new(p: &Preferences, e: &Editor) -> Result<Self> {
        let original = e.current_text(&e.main)?;
        Ok(Self {
            prefs: p.clone(),
            engine: engine_name(&original).into(),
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
        zoom: &mut f32,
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
                    let mut percent = (self.prefs.zoom * 100.).round();
                    ui.add(
                        egui::Slider::new(&mut percent, 55.0..=250.)
                            .integer()
                            .suffix("%"),
                    );
                    self.prefs.zoom = percent / 100.;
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
            self.engine = engine_name(&self.original).into();
            self.changed_main = false;
        }
        if apply {
            let path = e.root.join(&self.main);
            if self.engine != engine_name(&self.original) {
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
                if let Some(l) = lines.iter_mut().take(12).find(|l| {
                    l.split_once('=').is_some_and(|(k, _)| {
                        matches!(
                            k.trim().to_lowercase().replace([' ', '\t'], "").as_str(),
                            "%!texprogram" | "%!ts-program" | "%!texengine"
                        )
                    })
                }) {
                    *l = directive;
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
                crate::draft::remember_main(&e.root, &self.main)?;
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
            *zoom = self.prefs.zoom;
            *p = self.prefs.clone();
            return Ok(true);
        }
        Ok(cancel || modal.should_close())
    }
}
pub(crate) fn engine_name(s: &str) -> &'static str {
    match typeset::engine(s) {
        "-pdf" => "pdfLaTeX",
        "-xelatex" => "XeLaTeX",
        _ => "LuaLaTeX",
    }
}
