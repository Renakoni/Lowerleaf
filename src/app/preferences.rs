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
    pub sidebar: bool,
    pub outline_height: f32,
    pub outline_collapsed: bool,
    pub numbers: bool,
    pub font_size: f32,
    pub zoom: Zoom,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            sidebar: false,
            outline_height: 0.,
            outline_collapsed: false,
            numbers: true,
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
            .context("找不到用户设置目录")?;
        Ok(dir.join("Lowerleaf").join("settings.json"))
    }
    pub fn load() -> Self {
        let mut p: Self = Self::path()
            .ok()
            .and_then(|p| fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|mut settings| {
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
                serde_json::from_value(settings).ok()
            })
            .unwrap_or_default();
        p.font_size = p.font_size.clamp(11., 24.);
        if let Zoom::Scale(scale) = &mut p.zoom {
            *scale = scale.clamp(0.25, 4.);
        }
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
