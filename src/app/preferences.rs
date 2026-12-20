use crate::i18n::{Language, Text};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::PathBuf};

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum Zoom {
    #[default]
    Width,
    Page,
    Scale(f32),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub language: Language,
    pub sidebar: bool,
    // Fractions of the workspace from left to right, excluding the fixed icon rail.
    pub two_columns: [f32; 2],
    pub three_columns: [f32; 3],
    pub outline_height: f32,
    pub outline_collapsed: bool,
    pub numbers: bool,
    pub auto_pair: bool,
    #[cfg(windows)]
    pub hardware_acceleration: bool,
    pub font_size: f32,
    pub zoom: Zoom,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            language: Language::default(),
            sidebar: false,
            two_columns: [0.5, 0.5],
            three_columns: [0.2, 0.4, 0.4],
            outline_height: 0.,
            outline_collapsed: false,
            numbers: true,
            auto_pair: true,
            #[cfg(windows)]
            hardware_acceleration: true,
            font_size: 14.,
            zoom: Zoom::Width,
        }
    }
}
impl Preferences {
    pub(crate) fn path() -> Result<PathBuf> {
        let dir = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
            .context(Text::SettingsFolderMissing.get())?;
        Ok(dir.join("Lowerleaf").join("settings.json"))
    }
    pub fn load() -> Self {
        Self::path()
            .ok()
            .and_then(|p| fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(Self::decode)
            .unwrap_or_default()
    }
    fn decode(mut settings: serde_json::Value) -> Option<Self> {
        // Numeric zoom identifies settings with the old fixed outline default.
        if let Some(n) = settings["zoom"].as_f64() {
            settings["zoom"] = if n == 1. {
                serde_json::json!(Zoom::Width)
            } else {
                serde_json::json!(Zoom::Scale(n as f32))
            };
            if settings["outline_height"].as_f64() == Some(200.) {
                settings["outline_height"] = 0.into();
            }
        }
        let mut p: Self = serde_json::from_value(settings).ok()?;
        let invalid = |&w: &f32| !(0.0 < w && w < 1.0);
        if p.two_columns.iter().any(invalid) {
            p.two_columns = Self::default().two_columns;
        }
        if p.three_columns.iter().any(invalid) {
            p.three_columns = Self::default().three_columns;
        }
        p.font_size = p.font_size.clamp(11., 24.);
        if let Zoom::Scale(scale) = &mut p.zoom {
            *scale = scale.clamp(0.25, 4.);
        }
        Some(p)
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

#[test]
fn invalid_pane_sizes_do_not_break_the_other_settings() {
    let p = Preferences::decode(serde_json::json!({
        "two_columns": [0, 0], "three_columns": [0.2, -1, 1],
        "sidebar": true, "language": "en", "zoom": 1.0, "outline_height": 200
    }))
    .unwrap();
    assert_eq!(p.two_columns, Preferences::default().two_columns);
    assert_eq!(p.three_columns, Preferences::default().three_columns);
    assert!(p.sidebar && p.language == Language::English);
    assert!(p.zoom == Zoom::Width && p.outline_height == 0.);
}

#[test]
fn language_keeps_existing_preferences_across_upgrades() {
    let mut prefs: Preferences = serde_json::from_str(r#"{"sidebar":true}"#).unwrap();
    assert_eq!(prefs.language, Language::Chinese);
    prefs.language = Language::English;
    let mut saved = serde_json::to_value(prefs).unwrap();
    assert_eq!(saved["language"], "en");
    saved["language"] = "unknown".into();
    let loaded: Preferences = serde_json::from_value(saved).unwrap();
    assert!(loaded.sidebar);
    assert_eq!(loaded.language, Language::Chinese);
}

#[cfg(all(windows, test))]
#[test]
fn old_preferences_keep_graphics_and_a_software_choice_survives_restart() {
    let mut p: Preferences = serde_json::from_str(r#"{"sidebar":true}"#).unwrap();
    assert!(p.hardware_acceleration);
    p.hardware_acceleration = false;
    let saved: Preferences = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    assert!(!saved.hardware_acceleration);
    assert!(saved.sidebar);
}
