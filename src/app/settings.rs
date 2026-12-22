mod controls;
mod services;
mod shortcuts;
mod view;

use super::preferences::{Preferences, Zoom};
use crate::i18n::Text;
use crate::{editor::Editor, project, typeset};
use anyhow::{Result, ensure};
use eframe::egui;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Section {
    General,
    Appearance,
    Notifications,
    Shortcuts,
    Compiler,
    Git,
    #[cfg(windows)]
    Overleaf,
    About,
}

pub(super) struct Settings {
    prefs: Preferences,
    compiler: Result<Compiler>,
    active: Section,
    jump: Option<Section>,
    search: String,
    shortcuts: shortcuts::Shortcuts,
    services: services::Services,
    pub error: Option<String>,
}

impl Settings {
    pub(super) fn new(p: &Preferences, e: &Editor, section: Section) -> Self {
        Self::for_target(p, e, section, e.main.clone())
    }

    pub(super) fn for_target(p: &Preferences, e: &Editor, section: Section, main: PathBuf) -> Self {
        Self {
            prefs: p.clone(),
            compiler: Compiler::read(e, main),
            active: section,
            jump: Some(section),
            search: String::new(),
            shortcuts: Default::default(),
            services: Default::default(),
            error: None,
        }
    }

    pub(super) fn suggest(p: &Preferences, e: &Editor, engine: &str) -> Self {
        let mut s = Self::new(p, e, Section::Compiler);
        if let Ok(c) = &mut s.compiler {
            c.engine = engine.to_owned();
        }
        s
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        e: &mut Editor,
        p: &mut Preferences,
        zoom: &mut Zoom,
    ) -> Result<bool> {
        let (apply, cancel) = self.window(ctx, e, p);
        let dark = if cancel && !apply {
            p.dark_mode
        } else {
            self.prefs.dark_mode
        };
        if ctx.theme() != egui::Theme::from_dark_mode(dark) {
            super::theme::apply(ctx, dark);
            ctx.request_repaint();
        }
        if !apply {
            return Ok(cancel);
        }
        if let Ok(c) = &mut self.compiler
            && c.changed(e)
        {
            c.apply(e)?;
        }
        if self.prefs != *p {
            self.prefs.save()?;
            self.prefs.language.activate();
            if self.prefs.zoom != p.zoom {
                *zoom = self.prefs.zoom;
            }
            *p = self.prefs.clone();
        }
        Ok(true)
    }
}

struct Compiler {
    main: PathBuf,
    engine: String,
    detected: typeset::Selection,
    original: String,
    automatic: bool,
}

impl Compiler {
    fn read(e: &Editor, main: PathBuf) -> Result<Self> {
        let original = if main == e.file && !main.as_os_str().is_empty() {
            e.inline
                .as_ref()
                .map_or_else(|| e.draft.clone(), |edit| edit.draft_source())
        } else {
            e.current_text(&main)?
        };
        let detected = detect(e, &main, &original);
        Ok(Self {
            automatic: e.target_automatic(&main),
            main,
            engine: detected.name.into(),
            detected,
            original,
        })
    }

    fn engine_changed(&self) -> bool {
        self.engine != self.detected.name
    }

    fn changed(&self, e: &Editor) -> bool {
        self.main != e.main
            || self.engine_changed()
            || self.automatic != e.target_automatic(&self.main)
    }

    fn apply(&mut self, e: &mut Editor) -> Result<()> {
        ensure!(!e.external_pending(), Text::LoadExternalFirst.get());
        e.flush()?;
        if self.engine_changed() {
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
            self.detected = detect(e, &self.main, &self.original);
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

        if self.automatic != e.automatic() {
            e.set_automatic(self.automatic)?;
        }
        Ok(())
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
