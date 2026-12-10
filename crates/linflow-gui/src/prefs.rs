// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! GUI-only preferences (local policy): `$XDG_CONFIG_HOME/linflow/gui.json`. Separate from the
//! daemon's config, which the daemon owns.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    /// Index in the Settings page's combo box.
    pub fn index(self) -> i32 {
        match self {
            Self::System => 0,
            Self::Light => 1,
            Self::Dark => 2,
        }
    }

    pub fn from_index(i: i32) -> Self {
        match i {
            1 => Self::Light,
            2 => Self::Dark,
            _ => Self::System,
        }
    }
}

/// Zoom steps offered in Settings, in percent.
pub const ZOOM_STEPS: [u16; 8] = [80, 90, 100, 110, 125, 150, 175, 200];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub theme: Theme,
    /// App-wide zoom in percent; snapped to [`ZOOM_STEPS`].
    pub zoom: u16,
    /// Autostart has been turned on once by default (first launch of an installed copy), so
    /// the user's later choice is never overridden.
    pub autostart_defaulted: bool,
    /// Render the window on the GPU (OpenGL) instead of the CPU. Off by default: the CPU
    /// renderer is smooth enough here and avoids loading the GL driver (~80 MB). Read at start;
    /// `SLINT_BACKEND` overrides it.
    pub gpu: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            zoom: 100,
            autostart_defaulted: false,
            gpu: false,
        }
    }
}

/// Index of the zoom step nearest to `percent`.
pub fn zoom_index(percent: u16) -> usize {
    ZOOM_STEPS
        .iter()
        .enumerate()
        .min_by_key(|(_, s)| s.abs_diff(percent))
        .map_or(2, |(i, _)| i)
}

impl Prefs {
    pub fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("linflow").join("gui.json"))
    }

    /// Missing or unreadable file → defaults.
    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = Self::path().ok_or_else(|| anyhow::anyhow!("no config directory"))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn theme_round_trip() {
        for t in [Theme::System, Theme::Light, Theme::Dark] {
            assert_eq!(Theme::from_index(t.index()), t);
        }
        assert_eq!(Theme::from_index(42), Theme::System);
        let p: Prefs = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert_eq!(p.theme, Theme::Dark);
        let p: Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(p.theme, Theme::System);
        assert_eq!(p.zoom, 100);
        assert!(!p.gpu);
        let p: Prefs = serde_json::from_str(r#"{"gpu":true}"#).unwrap();
        assert!(p.gpu);
    }

    #[test]
    fn zoom_snaps_to_steps() {
        assert_eq!(ZOOM_STEPS[zoom_index(100)], 100);
        assert_eq!(ZOOM_STEPS[zoom_index(130)], 125);
        assert_eq!(ZOOM_STEPS[zoom_index(10)], 80);
        assert_eq!(ZOOM_STEPS[zoom_index(999)], 200);
    }
}
