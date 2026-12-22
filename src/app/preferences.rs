use super::editing::View;
use crate::i18n::{Language, Text};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io::Write, path::PathBuf};

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum Zoom {
    #[default]
    Width,
    Page,
    Scale(f32),
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub language: Language,
    pub dark_mode: bool,
    pub opening_view: View,
    pub sidebar: bool,
    // Fractions of the workspace from left to right, excluding the fixed icon rail.
    pub two_columns: [f32; 2],
    pub three_columns: [f32; 3],
    pub outline_height: f32,
    pub outline_collapsed: bool,
    pub numbers: bool,
    pub auto_pair: bool,
    pub save_confirmation: bool,
    pub notice_seconds: u8,
    pub history_limit: u16,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub shortcuts: BTreeMap<String, String>,
    #[cfg(windows)]
    pub hardware_acceleration: bool,
    pub font_size: f32,
    pub zoom: Zoom,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            language: Language::default(),
            dark_mode: false,
            opening_view: View::Split,
            sidebar: false,
            two_columns: [0.5, 0.5],
            three_columns: [0.2, 0.4, 0.4],
            outline_height: 0.,
            outline_collapsed: false,
            numbers: true,
            auto_pair: true,
            save_confirmation: false,
            notice_seconds: 3,
            history_limit: 80,
            shortcuts: BTreeMap::new(),
            #[cfg(windows)]
            hardware_acceleration: true,
            font_size: 14.,
            zoom: Zoom::Width,
        }
    }
}
impl Preferences {
    pub(crate) fn path() -> Result<PathBuf> {
        let dir = crate::platform::config_dir().context(Text::SettingsFolderMissing.get())?;
        Ok(dir.join("settings.json"))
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
        p.notice_seconds = p.notice_seconds.clamp(1, 10);
        p.history_limit = p.history_limit.clamp(10, 500);
        if let Zoom::Scale(scale) = &mut p.zoom {
            *scale = scale.clamp(0.25, 4.);
        }
        Some(p)
    }
    // Another document window may have changed the user's preferences since launch.
    pub fn save_columns(&self) -> Result<()> {
        let mut saved = Self::load();
        if self.sidebar {
            saved.three_columns = self.three_columns;
        } else {
            saved.two_columns = self.two_columns;
        }
        saved.save()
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
