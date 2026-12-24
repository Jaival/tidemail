//! Layout presets (docs/adr/0002-layout-presets.md). A preset is data: the
//! shell, list and reader read the spec of the active preset.

use serde::{Deserialize, Serialize};

use crate::theme::Palette;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Preset {
    #[default]
    Tide,
    Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavStyle {
    Sidebar,
    Tabs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowStyle {
    TwoLine,
    OneLine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaderPlacement {
    /// Right pane, always on screen.
    Split,
    /// Replaces the list while `AppState::reading`.
    Replace,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PresetSpec {
    pub nav: NavStyle,
    pub row: RowStyle,
    pub row_height: f32,
    pub reader: ReaderPlacement,
    /// j/k open the thread (else they only move the selection, unless reading).
    pub open_on_move: bool,
    pub hint_bar: bool,
    /// Widths of the navigation and list panes (0: not a pane).
    pub nav_width: f32,
    pub list_width: f32,
    pub dark: Palette,
    pub light: Palette,
}

/// The reader keeps this width (at 100 % text size) while the list pane can
/// still shrink.
const READER_MIN: f32 = 420.0;
const LIST_MIN: f32 = 280.0;

impl PresetSpec {
    /// Width of the list pane in a window `viewport` px wide, at text size
    /// `scale`: a narrow window takes it from the list first.
    pub fn list_width_in(&self, viewport: f32, scale: f32) -> f32 {
        (viewport - (self.nav_width + READER_MIN) * scale).clamp(LIST_MIN, self.list_width * scale)
    }
}

const TIDE: PresetSpec = PresetSpec {
    nav: NavStyle::Sidebar,
    row: RowStyle::TwoLine,
    row_height: 56.0,
    reader: ReaderPlacement::Split,
    open_on_move: true,
    hint_bar: false,
    nav_width: 208.0,
    list_width: 400.0,
    dark: Palette {
        bg: 0x111719,
        chrome: 0x0c1113,
        fg: 0xe3ebed,
        muted_fg: 0x8f9fa4,
        border: 0x1e292d,
        accent: 0x2fb5a5,
        accent_fg: 0x04201c,
        selected: None,
        warning: 0xe8b04a,
        danger: 0xef6b6b,
    },
    light: Palette {
        bg: 0xffffff,
        chrome: 0xf2f6f7,
        fg: 0x14211f,
        muted_fg: 0x57676b,
        border: 0xe1e8ea,
        accent: 0x0b7f74,
        accent_fg: 0xffffff,
        selected: None,
        warning: 0xb47a0e,
        danger: 0xc03939,
    },
};

const COMMAND: PresetSpec = PresetSpec {
    nav: NavStyle::Tabs,
    row: RowStyle::OneLine,
    row_height: 32.0,
    reader: ReaderPlacement::Replace,
    open_on_move: false,
    hint_bar: true,
    nav_width: 0.0,
    list_width: 0.0,
    dark: Palette {
        bg: 0x0e0e13,
        chrome: 0x13131a,
        fg: 0xe4e4ee,
        muted_fg: 0x9090a5,
        border: 0x23232f,
        accent: 0x8f7ff7,
        accent_fg: 0x120c2e,
        selected: None,
        warning: 0xe8b04a,
        danger: 0xef6b6b,
    },
    light: Palette {
        bg: 0xfbfbfd,
        chrome: 0xf1f0f7,
        fg: 0x18181f,
        muted_fg: 0x606074,
        border: 0xe3e2ed,
        accent: 0x6a4ddd,
        accent_fg: 0xffffff,
        selected: None,
        warning: 0xb2790e,
        danger: 0xbf3434,
    },
};

impl Preset {
    pub const ALL: [Preset; 2] = [Preset::Tide, Preset::Command];

    pub fn spec(self) -> &'static PresetSpec {
        match self {
            Preset::Tide => &TIDE,
            Preset::Command => &COMMAND,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Preset::Tide => "Tide",
            Preset::Command => "Command",
        }
    }

    /// Case-insensitive name, for `--preset`.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|p| p.name().eq_ignore_ascii_case(s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_names() {
        assert_eq!(Preset::parse("tide"), Some(Preset::Tide));
        assert_eq!(Preset::parse("COMMAND"), Some(Preset::Command));
        assert_eq!(Preset::parse("console"), None);
    }

    #[test]
    fn a_narrow_window_takes_width_from_the_list() {
        let width = |viewport| TIDE.list_width_in(viewport, 1.);
        assert_eq!(width(900.), 280.);
        assert_eq!(width(1000.), 372.);
        assert_eq!(width(1028.), 400.);
        assert_eq!(width(1360.), 400.);
        // Large text: the reader toolbar needs its room too.
        assert_eq!(TIDE.list_width_in(1360., 1.5), 418.);
    }

    #[test]
    fn settings_name_is_camel_case() {
        assert_eq!(serde_json::to_string(&Preset::Tide).unwrap(), "\"tide\"");
    }
}
