//! App assets: Tidemail's own icons in `assets/icons` (drawing rules:
//! `DESIGN.md`), over the `gpui-kit` component icons.

use std::borrow::Cow;

use gpui_kit::{AssetSource, SharedString};

/// Our icons by name; they win over the kit's. `Icon::path` takes `icons/<name>.svg`.
const EXTRA: &[(&str, &[u8])] = &[
    ("icons/tide-alert.svg", include_bytes!("../assets/icons/tide-alert.svg")),
    ("icons/tide-archive.svg", include_bytes!("../assets/icons/tide-archive.svg")),
    ("icons/tide-attach.svg", include_bytes!("../assets/icons/tide-attach.svg")),
    ("icons/tide-bold.svg", include_bytes!("../assets/icons/tide-bold.svg")),
    ("icons/tide-bullets.svg", include_bytes!("../assets/icons/tide-bullets.svg")),
    ("icons/tide-archive-on.svg", include_bytes!("../assets/icons/tide-archive-on.svg")),
    ("icons/tide-check.svg", include_bytes!("../assets/icons/tide-check.svg")),
    ("icons/tide-chevron-down.svg", include_bytes!("../assets/icons/tide-chevron-down.svg")),
    ("icons/tide-chevron-right.svg", include_bytes!("../assets/icons/tide-chevron-right.svg")),
    ("icons/tide-close.svg", include_bytes!("../assets/icons/tide-close.svg")),
    ("icons/tide-code.svg", include_bytes!("../assets/icons/tide-code.svg")),
    ("icons/tide-compose.svg", include_bytes!("../assets/icons/tide-compose.svg")),
    ("icons/tide-done.svg", include_bytes!("../assets/icons/tide-done.svg")),
    ("icons/tide-drafts.svg", include_bytes!("../assets/icons/tide-drafts.svg")),
    ("icons/tide-drafts-on.svg", include_bytes!("../assets/icons/tide-drafts-on.svg")),
    ("icons/tide-envelope.svg", include_bytes!("../assets/icons/tide-envelope.svg")),
    ("icons/tide-envelope-paper.svg", include_bytes!("../assets/icons/tide-envelope-paper.svg")),
    ("icons/tide-forward.svg", include_bytes!("../assets/icons/tide-forward.svg")),
    ("icons/tide-inbox.svg", include_bytes!("../assets/icons/tide-inbox.svg")),
    ("icons/tide-inbox-on.svg", include_bytes!("../assets/icons/tide-inbox-on.svg")),
    ("icons/tide-info.svg", include_bytes!("../assets/icons/tide-info.svg")),
    ("icons/tide-italic.svg", include_bytes!("../assets/icons/tide-italic.svg")),
    ("icons/tide-label.svg", include_bytes!("../assets/icons/tide-label.svg")),
    ("icons/tide-link.svg", include_bytes!("../assets/icons/tide-link.svg")),
    ("icons/tide-move.svg", include_bytes!("../assets/icons/tide-move.svg")),
    ("icons/tide-numbers.svg", include_bytes!("../assets/icons/tide-numbers.svg")),
    ("icons/tide-project.svg", include_bytes!("../assets/icons/tide-project.svg")),
    ("icons/tide-quote.svg", include_bytes!("../assets/icons/tide-quote.svg")),
    ("icons/tide-reply.svg", include_bytes!("../assets/icons/tide-reply.svg")),
    ("icons/tide-replyall.svg", include_bytes!("../assets/icons/tide-replyall.svg")),
    ("icons/tide-search.svg", include_bytes!("../assets/icons/tide-search.svg")),
    ("icons/tide-sent.svg", include_bytes!("../assets/icons/tide-sent.svg")),
    ("icons/tide-sent-on.svg", include_bytes!("../assets/icons/tide-sent-on.svg")),
    ("icons/tide-star.svg", include_bytes!("../assets/icons/tide-star.svg")),
    ("icons/tide-star-fill.svg", include_bytes!("../assets/icons/tide-star-fill.svg")),
    ("icons/tide-star-on.svg", include_bytes!("../assets/icons/tide-star-on.svg")),
    ("icons/tide-trash.svg", include_bytes!("../assets/icons/tide-trash.svg")),
    // The kit's name for the clear button of an input.
    ("icons/close.svg", include_bytes!("../assets/icons/tide-close.svg")),
];

pub struct Assets;

/// The path of `icon` with the water `low` px below its place, for
/// [`Assets`]. In quarters of a px: each one is an image that GPUI keeps.
pub fn with_water(icon: &'static str, low: f32) -> SharedString {
    match (low * 4.).round() / 4. {
        0. => icon.into(),
        low => format!("{icon}@{low}").into(),
    }
}

/// Moves the water of a `tide-…-on.svg`, and not the shape that it is in.
fn lower_water(svg: &[u8], low: &str) -> Vec<u8> {
    let svg = String::from_utf8_lossy(svg);
    let (before, water) = svg.split_once(WATER).unwrap_or((&svg, ""));
    let (water, lines) = water.split_once("/>").unwrap_or((water, ""));
    format!(r##"{before}<g clip-path="url(#a)"><path transform="translate(0 {low})"{water}/></g>{lines}"##)
        .into_bytes()
}

const WATER: &str = r##"<path clip-path="url(#a)""##;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        if let Some((icon, low)) = path.split_once('@') {
            return Ok(self.load(icon)?.map(|svg| lower_water(&svg, low).into()));
        }
        match EXTRA.iter().find(|(p, _)| *p == path) {
            Some((_, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut all = gpui_kit::assets::Assets.list(path)?;
        all.extend(
            EXTRA
                .iter()
                .filter(|(p, _)| p.starts_with(path))
                .map(|(p, _)| SharedString::from(*p)),
        );
        all.sort();
        all.dedup();
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_water_of_every_mailbox_moves_in_its_icon() {
        for (_, _, [_, icon]) in crate::features::shell::nav::MAILBOXES {
            assert_eq!(with_water(icon, 0.1), icon);
            let path = with_water(icon, -1.2);
            assert_eq!(path, format!("{icon}@-1.25"));
            let svg = Assets.load(&path).unwrap().unwrap();
            let svg = std::str::from_utf8(&svg).unwrap();
            let moved = r##"<g clip-path="url(#a)"><path transform="translate(0 -1.25)" fill="#000""##;
            assert!(svg.contains(moved) && svg.trim_end().ends_with("</svg>"), "{svg}");
            // The lines over the water are still there.
            assert_eq!(svg.matches("<path").count(), 3, "{svg}");
        }
    }

    /// A missing icon draws nothing and logs nothing: check every
    /// `"icons/….svg"` literal in `src/` resolves.
    #[test]
    fn every_icon_in_the_source_loads() {
        fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for part in text.split("\"icons/").skip(1) {
                        if let Some(name) = part.split('"').next() {
                            let plain = name
                                .trim_end_matches(".svg")
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || c == '-');
                            if name.ends_with(".svg") && plain {
                                out.push(format!("icons/{name}"));
                            }
                        }
                    }
                }
            }
        }
        let mut names = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut names,
        );
        assert!(!names.is_empty());
        for name in names {
            assert!(
                matches!(Assets.load(&name), Ok(Some(_))),
                "icon {name} is not in the asset source"
            );
        }
    }
}
