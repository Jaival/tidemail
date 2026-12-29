//! The built-in themes (ADR 0003). Midnight, Rosé, High contrast and Daylight:
//! the "Theme options" board (`docs/design/themes-canvas-values.md`), copied as
//! CSS HSL. The board has no danger colour; each mode gets one here. Daylight
//! has muted text 1 % darker than the board, so it reads on the search field;
//! Midnight's is 1.5 % lighter, so it reads as a chip on the sheet.
//! Graphite is grey only: its accent is its text colour.

use serde::{Deserialize, Serialize};

use super::Palette;

/// A built-in theme, as named in `settings.json` (`"name": "high-contrast"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeId {
    Midnight,
    Graphite,
    Rose,
    HighContrast,
    Daylight,
    GraphiteLight,
}

/// CSS `hsl(h, s%, l%)` as `0xRRGGBB`.
const fn hsl(h: f32, s: f32, l: f32) -> u32 {
    let (s, l) = (s / 100., l / 100.);
    let c = (1. - (2. * l - 1.).abs()) * s;
    let hp = h / 60.;
    let x = c * (1. - (hp % 2. - 1.).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let m = l - c / 2.;
    (channel(r + m) << 16) | (channel(g + m) << 8) | channel(b + m)
}

const fn channel(v: f32) -> u32 {
    (v * 255. + 0.5) as u32
}

const WHITE: u32 = 0xffffff;
const DANGER_DARK: u32 = hsl(0., 85., 68.);
const DANGER_LIGHT: u32 = hsl(0., 65., 45.);

const MIDNIGHT: Palette = Palette {
    bg: hsl(225., 12., 10.),
    chrome: hsl(225., 13., 7.5),
    fg: hsl(220., 14., 92.),
    muted_fg: hsl(222., 8., 61.5),
    border: hsl(225., 9., 16.5),
    accent: hsl(228., 92., 69.),
    accent_fg: hsl(228., 45., 10.),
    selected: Some(hsl(228., 38., 17.5)),
    warning: hsl(42., 95., 58.),
    danger: DANGER_DARK,
};

const GRAPHITE: Palette = Palette {
    bg: 0x151515,
    chrome: 0x0e0e0e,
    fg: 0xededed,
    muted_fg: 0xa0a0a0,
    border: 0x272727,
    accent: 0xededed,
    accent_fg: 0x111111,
    // Not a tint: muted text does not read on a tint of the white accent.
    selected: Some(0x2a2a2a),
    warning: 0xe8b04a,
    danger: 0xef6b6b,
};

const GRAPHITE_LIGHT: Palette = Palette {
    bg: WHITE,
    chrome: 0xf4f4f4,
    fg: 0x171717,
    muted_fg: 0x636363,
    border: 0xe4e4e4,
    accent: 0x171717,
    accent_fg: WHITE,
    selected: Some(0xe0e0e0),
    warning: 0xb47a0e,
    danger: 0xc03939,
};

const ROSE: Palette = Palette {
    bg: hsl(300., 10., 10.),
    chrome: hsl(300., 11., 7.5),
    fg: hsl(320., 15., 92.),
    muted_fg: hsl(310., 7., 63.),
    border: hsl(300., 8., 17.),
    accent: hsl(336., 85., 70.),
    accent_fg: hsl(336., 50., 12.),
    selected: Some(hsl(330., 35., 18.)),
    warning: hsl(42., 95., 62.),
    danger: DANGER_DARK,
};

const HIGH_CONTRAST: Palette = Palette {
    bg: 0x000000,
    chrome: 0x000000,
    fg: WHITE,
    muted_fg: hsl(0., 0., 82.),
    border: hsl(0., 0., 55.),
    accent: hsl(55., 100., 55.),
    accent_fg: 0x000000,
    selected: Some(hsl(55., 100., 16.)),
    warning: hsl(55., 100., 55.),
    danger: hsl(0., 100., 72.),
};

const DAYLIGHT: Palette = Palette {
    bg: WHITE,
    chrome: hsl(225., 25., 97.),
    fg: hsl(225., 25., 12.),
    muted_fg: hsl(222., 10., 41.),
    border: hsl(225., 14., 90.),
    accent: hsl(228., 78., 56.),
    accent_fg: WHITE,
    selected: Some(hsl(228., 95., 95.)),
    warning: hsl(38., 95., 38.),
    danger: DANGER_LIGHT,
};

impl ThemeId {
    pub const ALL: [ThemeId; 6] = [
        ThemeId::Midnight,
        ThemeId::Graphite,
        ThemeId::Rose,
        ThemeId::HighContrast,
        ThemeId::Daylight,
        ThemeId::GraphiteLight,
    ];

    pub fn palette(self) -> Palette {
        match self {
            ThemeId::Midnight => MIDNIGHT,
            ThemeId::Graphite => GRAPHITE,
            ThemeId::Rose => ROSE,
            ThemeId::HighContrast => HIGH_CONTRAST,
            ThemeId::Daylight => DAYLIGHT,
            ThemeId::GraphiteLight => GRAPHITE_LIGHT,
        }
    }

    pub fn is_dark(self) -> bool {
        !matches!(self, ThemeId::Daylight | ThemeId::GraphiteLight)
    }

    pub fn title(self) -> &'static str {
        match self {
            ThemeId::Midnight => "Midnight",
            ThemeId::Graphite | ThemeId::GraphiteLight => "Graphite",
            ThemeId::Rose => "Rosé",
            ThemeId::HighContrast => "High contrast",
            ThemeId::Daylight => "Daylight",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsl_matches_css() {
        assert_eq!(hsl(0., 0., 100.), 0xffffff);
        assert_eq!(hsl(0., 100., 50.), 0xff0000);
        assert_eq!(hsl(120., 100., 25.), 0x008000);
        assert_eq!(hsl(240., 100., 50.), 0x0000ff);
        assert_eq!(hsl(300., 100., 50.), 0xff00ff);
    }

    #[test]
    fn names_round_trip() {
        for id in ThemeId::ALL {
            let name = serde_json::to_value(id).unwrap();
            assert_eq!(serde_json::from_value::<ThemeId>(name).unwrap(), id);
        }
        let hc = serde_json::to_value(ThemeId::HighContrast).unwrap();
        assert_eq!(hc, "high-contrast");
        assert!(serde_json::from_value::<ThemeId>("paper".into()).is_err());
    }
}
