//! The built-in themes. Values: the "Theme options" board
//! (`docs/design/themes-canvas-values.md`), copied as CSS HSL. The board has
//! no danger colour; each mode gets one here. The two Paper themes are the
//! colours of the removed Paper layout (ADR 0002). Daylight and Linen have
//! muted text 1 % darker than the board, so it reads on the search field.

use serde::{Deserialize, Serialize};

use super::Palette;

/// A built-in theme, as named in `settings.json` (`"name": "high-contrast"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeId {
    Midnight,
    Graphite,
    Fjord,
    Forest,
    Rose,
    HighContrast,
    PaperDark,
    Daylight,
    Linen,
    PaperLight,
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
    muted_fg: hsl(222., 8., 60.),
    border: hsl(225., 9., 16.5),
    accent: hsl(228., 92., 69.),
    accent_fg: hsl(228., 45., 10.),
    selected: Some(hsl(228., 38., 17.5)),
    warning: hsl(42., 95., 58.),
    danger: DANGER_DARK,
};

const GRAPHITE: Palette = Palette {
    bg: hsl(30., 4., 10.),
    chrome: hsl(30., 4., 7.5),
    fg: hsl(40., 10., 91.),
    muted_fg: hsl(35., 5., 61.),
    border: hsl(30., 4., 17.),
    accent: hsl(36., 92., 60.),
    accent_fg: hsl(30., 40., 10.),
    selected: Some(hsl(36., 32., 16.)),
    warning: hsl(48., 95., 60.),
    danger: DANGER_DARK,
};

const FJORD: Palette = Palette {
    bg: hsl(218., 22., 15.),
    chrome: hsl(220., 23., 12.),
    fg: hsl(215., 25., 90.),
    muted_fg: hsl(215., 14., 66.),
    border: hsl(218., 18., 22.),
    accent: hsl(193., 60., 62.),
    accent_fg: hsl(218., 30., 12.),
    selected: Some(hsl(205., 35., 23.)),
    warning: hsl(40., 85., 66.),
    danger: DANGER_DARK,
};

const FOREST: Palette = Palette {
    bg: hsl(160., 14., 9.),
    chrome: hsl(160., 16., 6.5),
    fg: hsl(150., 12., 91.),
    muted_fg: hsl(155., 7., 61.),
    border: hsl(160., 10., 16.),
    accent: hsl(152., 60., 52.),
    accent_fg: hsl(160., 40., 8.),
    selected: Some(hsl(155., 35., 16.)),
    warning: hsl(45., 90., 60.),
    danger: DANGER_DARK,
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

const PAPER_DARK: Palette = Palette {
    bg: 0x1b1816,
    chrome: 0x151210,
    fg: 0xece4da,
    muted_fg: 0xa39787,
    border: 0x2e2823,
    accent: 0xdc7b4e,
    accent_fg: 0x2a1206,
    selected: None,
    warning: 0xe2a948,
    danger: 0xe8695f,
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

const LINEN: Palette = Palette {
    bg: hsl(40., 30., 98.),
    chrome: hsl(40., 22., 94.),
    fg: hsl(30., 15., 14.),
    muted_fg: hsl(30., 8., 37.),
    border: hsl(40., 14., 86.),
    accent: hsl(178., 65., 30.),
    accent_fg: WHITE,
    selected: Some(hsl(178., 40., 90.)),
    warning: hsl(36., 95., 38.),
    danger: DANGER_LIGHT,
};

const PAPER_LIGHT: Palette = Palette {
    bg: 0xfaf7f2,
    chrome: 0xf1eae0,
    fg: 0x2a211b,
    muted_fg: 0x6e5f52,
    border: 0xe5dccd,
    accent: 0xb5532a,
    accent_fg: 0xffffff,
    selected: None,
    warning: 0xa06f12,
    danger: 0xb9382f,
};

impl ThemeId {
    pub const ALL: [ThemeId; 10] = [
        ThemeId::Midnight,
        ThemeId::Graphite,
        ThemeId::Fjord,
        ThemeId::Forest,
        ThemeId::Rose,
        ThemeId::HighContrast,
        ThemeId::PaperDark,
        ThemeId::Daylight,
        ThemeId::Linen,
        ThemeId::PaperLight,
    ];

    pub fn palette(self) -> Palette {
        match self {
            ThemeId::Midnight => MIDNIGHT,
            ThemeId::Graphite => GRAPHITE,
            ThemeId::Fjord => FJORD,
            ThemeId::Forest => FOREST,
            ThemeId::Rose => ROSE,
            ThemeId::HighContrast => HIGH_CONTRAST,
            ThemeId::PaperDark => PAPER_DARK,
            ThemeId::Daylight => DAYLIGHT,
            ThemeId::Linen => LINEN,
            ThemeId::PaperLight => PAPER_LIGHT,
        }
    }

    pub fn is_dark(self) -> bool {
        !matches!(
            self,
            ThemeId::Daylight | ThemeId::Linen | ThemeId::PaperLight
        )
    }

    pub fn title(self) -> &'static str {
        match self {
            ThemeId::Midnight => "Midnight",
            ThemeId::Graphite => "Graphite",
            ThemeId::Fjord => "Fjord",
            ThemeId::Forest => "Forest",
            ThemeId::Rose => "Rosé",
            ThemeId::HighContrast => "High contrast",
            ThemeId::PaperDark => "Paper dark",
            ThemeId::Daylight => "Daylight",
            ThemeId::Linen => "Linen",
            ThemeId::PaperLight => "Paper",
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
