//! UI settings in `settings.json` next to the database.
//!
//! Loaded field by field: a missing, unknown or malformed value loads as its
//! default and leaves the other fields alone (ADR 0003).

use std::path::{Path, PathBuf};

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;

use crate::{
    fonts,
    preset::Preset,
    theme::{derive::Accent, ThemeId},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

/// The colours of one mode (ADR 0003).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ColorChoice {
    /// The active preset's own palette.
    #[default]
    Preset,
    Theme {
        name: ThemeId,
    },
    /// Derived from `Settings::accent`.
    Accent,
}

/// How many threads after the opened one get their bodies prefetched.
pub const PREFETCH_CHOICES: [u32; 5] = [5, 10, 20, 25, 50];

/// Text sizes in percent, smallest first.
pub const TEXT_SIZES: [u32; 5] = [90, 100, 110, 125, 150];

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub theme: ThemePref,
    pub prefetch: u32,
    pub preset: Preset,
    pub colors_dark: ColorChoice,
    pub colors_light: ColorChoice,
    pub accent: Accent,
    /// A font id from `fonts::UI_FONTS`.
    pub ui_font: String,
    /// A font id from `fonts::CODE_FONTS`.
    pub mono_font: String,
    /// Percent, from `TEXT_SIZES`: the interface and mail bodies.
    pub text_size: u32,
    /// Obel Mono draws tokens and secrets as mask dots.
    pub mask_secrets: bool,
    /// Plain-text mail bodies draw in the code font (else the interface font).
    pub plain_text_mono: bool,
    /// Last spell check language picked (BCP 47); `None`: the Windows one.
    pub spell_language: Option<String>,
    /// Tide sidebar: the ACCOUNTS section shows only its active row.
    pub accounts_collapsed: bool,
    /// Tide sidebar: the PROJECTS section shows only its active row.
    pub projects_collapsed: bool,
    /// Tide sidebar: the LABELS section shows only its active row.
    pub labels_collapsed: bool,
    /// A Windows notification for new unread inbox mail while the window
    /// is not in front.
    pub notifications: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemePref::System,
            prefetch: 10,
            preset: Preset::Tide,
            colors_dark: ColorChoice::Preset,
            colors_light: ColorChoice::Preset,
            accent: Accent::default(),
            ui_font: fonts::UI_FONTS[0].id.to_owned(),
            mono_font: fonts::CODE_FONTS[0].id.to_owned(),
            text_size: 100,
            mask_secrets: true,
            plain_text_mono: true,
            spell_language: None,
            accounts_collapsed: false,
            projects_collapsed: false,
            labels_collapsed: false,
            notifications: true,
        }
    }
}

pub fn path_for(db: &Path) -> PathBuf {
    db.with_file_name("settings.json")
}

/// `v[key]` as a `T`, if present and valid.
fn field<T: DeserializeOwned>(v: &Value, key: &str) -> Option<T> {
    serde_json::from_value(v.get(key)?.clone()).ok()
}

impl Settings {
    /// Missing or unreadable file: defaults.
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .map(|v| Self::from_json(&v))
            .unwrap_or_default()
    }

    pub fn from_json(v: &Value) -> Self {
        let d = Self::default();
        let font = |key: &str, list: &[fonts::FontInfo], default: String| {
            field::<String>(v, key)
                .filter(|id| list.iter().any(|f| f.id == id))
                .unwrap_or(default)
        };
        Self {
            theme: field(v, "theme").unwrap_or(d.theme),
            prefetch: field(v, "prefetch")
                .filter(|n| PREFETCH_CHOICES.contains(n))
                .unwrap_or(d.prefetch),
            preset: field(v, "preset").unwrap_or(d.preset),
            colors_dark: field(v, "colorsDark").unwrap_or(d.colors_dark),
            colors_light: field(v, "colorsLight").unwrap_or(d.colors_light),
            accent: field::<Accent>(v, "accent")
                .filter(|a| a.hue < 360)
                .unwrap_or(d.accent),
            ui_font: font("uiFont", &fonts::UI_FONTS, d.ui_font),
            mono_font: font("monoFont", &fonts::CODE_FONTS, d.mono_font),
            text_size: field(v, "textSize")
                .filter(|n| TEXT_SIZES.contains(n))
                .unwrap_or(d.text_size),
            mask_secrets: field(v, "maskSecrets").unwrap_or(d.mask_secrets),
            plain_text_mono: field(v, "plainTextMono").unwrap_or(d.plain_text_mono),
            spell_language: field::<String>(v, "spellLanguage").filter(|s| !s.is_empty()),
            accounts_collapsed: field(v, "accountsCollapsed").unwrap_or(d.accounts_collapsed),
            projects_collapsed: field(v, "projectsCollapsed").unwrap_or(d.projects_collapsed),
            labels_collapsed: field(v, "labelsCollapsed").unwrap_or(d.labels_collapsed),
            notifications: field(v, "notifications").unwrap_or(d.notifications),
        }
    }

    /// `text_size` as a factor.
    pub fn text_scale(&self) -> f32 {
        self.text_size as f32 / 100.
    }

    /// The next larger (or smaller) text size; the same one at the end.
    pub fn next_text_size(&self, larger: bool) -> u32 {
        let next = if larger {
            TEXT_SIZES.into_iter().find(|&n| n > self.text_size)
        } else {
            TEXT_SIZES.into_iter().rev().find(|&n| n < self.text_size)
        };
        next.unwrap_or(self.text_size)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, serde_json::to_vec_pretty(self)?)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::theme::derive::Chroma;

    #[test]
    fn missing_fields_load_as_defaults() {
        assert_eq!(Settings::from_json(&json!({})), Settings::default());
        let s = Settings::from_json(&json!({ "preset": "command" }));
        assert_eq!(s.preset, Preset::Command);
        assert_eq!(s.colors_dark, ColorChoice::Preset);
        // Paper was a layout until 2026-12-12.
        let s = Settings::from_json(&json!({ "preset": "paper", "theme": "dark", "prefetch": 25 }));
        assert_eq!(s.preset, Preset::Tide);
        assert_eq!((s.theme, s.prefetch), (ThemePref::Dark, 25));
    }

    #[test]
    fn bad_values_fall_back_one_by_one() {
        let s = Settings::from_json(&json!({
            "theme": "dark",
            "prefetch": 7,
            // A theme until 2026-12-24.
            "colorsDark": { "kind": "theme", "name": "fjord" },
            "colorsLight": { "kind": "theme", "name": "graphite-light" },
            "accent": { "hue": 400, "chroma": "normal", "tint": true },
            "uiFont": "comic-sans",
            "monoFont": 3,
            "maskSecrets": false,
            "textSize": 400,
        }));
        assert_eq!(s.theme, ThemePref::Dark);
        assert_eq!(s.prefetch, 10);
        assert_eq!(s.colors_dark, ColorChoice::Preset);
        assert_eq!(s.colors_light, ColorChoice::Theme { name: ThemeId::GraphiteLight });
        assert_eq!(s.accent, Accent::default());
        assert_eq!(s.ui_font, "inter");
        assert_eq!(s.mono_font, "obel-mono");
        assert!(!s.mask_secrets);
        assert_eq!(s.text_size, 100);
    }

    #[test]
    fn text_size_steps_stop_at_the_ends() {
        let step = |text_size, larger| {
            Settings { text_size, ..Settings::default() }.next_text_size(larger)
        };
        assert_eq!((step(100, true), step(100, false)), (110, 90));
        assert_eq!((step(150, true), step(90, false)), (150, 90));
    }

    #[test]
    fn accent_and_choices_parse() {
        let s = Settings::from_json(&json!({
            "colorsDark": { "kind": "accent" },
            "colorsLight": { "kind": "preset" },
            "accent": { "hue": 150, "chroma": "muted", "tint": false },
        }));
        assert_eq!(s.colors_dark, ColorChoice::Accent);
        assert_eq!(
            s.accent,
            Accent {
                hue: 150,
                chroma: Chroma::Muted,
                tint: false
            }
        );
        // Missing key in the accent: the whole accent is the default.
        let s = Settings::from_json(&json!({ "accent": { "hue": 150 } }));
        assert_eq!(s.accent, Accent::default());
    }

    #[test]
    fn save_and_load_round_trip() {
        let s = Settings {
            colors_dark: ColorChoice::Theme {
                name: ThemeId::HighContrast,
            },
            colors_light: ColorChoice::Accent,
            accent: Accent {
                hue: 25,
                chroma: Chroma::Muted,
                tint: true,
            },
            text_size: 125,
            projects_collapsed: true,
            labels_collapsed: true,
            ..Settings::default()
        };
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["colorsDark"], json!({ "kind": "theme", "name": "high-contrast" }));
        assert_eq!(v["projectsCollapsed"], json!(true));
        assert_eq!(v["labelsCollapsed"], json!(true));
        assert_eq!(v["accountsCollapsed"], json!(false));
        assert_eq!(Settings::from_json(&v), s);
    }
}
