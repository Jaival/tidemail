//! App assets: the `gpui-kit` component icons, and our own in `assets/icons`.
//! `tide-*` are Tidemail's drawings (rules: `DESIGN.md`). The others are Lucide
//! (ISC licence next to them) with a 1.8 stroke, so both have the same weight.

use std::borrow::Cow;

use gpui_kit::{AssetSource, SharedString};

/// Our icons by name; they win over the kit's. `Icon::path` takes `icons/<name>.svg`.
const EXTRA: &[(&str, &[u8])] = &[
    ("icons/bold.svg", include_bytes!("../assets/icons/bold.svg")),
    ("icons/check.svg", include_bytes!("../assets/icons/check.svg")),
    ("icons/chevron-down.svg", include_bytes!("../assets/icons/chevron-down.svg")),
    ("icons/chevron-right.svg", include_bytes!("../assets/icons/chevron-right.svg")),
    ("icons/circle-alert.svg", include_bytes!("../assets/icons/circle-alert.svg")),
    ("icons/circle-check.svg", include_bytes!("../assets/icons/circle-check.svg")),
    ("icons/code.svg", include_bytes!("../assets/icons/code.svg")),
    ("icons/info.svg", include_bytes!("../assets/icons/info.svg")),
    ("icons/italic.svg", include_bytes!("../assets/icons/italic.svg")),
    ("icons/link.svg", include_bytes!("../assets/icons/link.svg")),
    ("icons/list.svg", include_bytes!("../assets/icons/list.svg")),
    ("icons/list-ordered.svg", include_bytes!("../assets/icons/list-ordered.svg")),
    ("icons/text-quote.svg", include_bytes!("../assets/icons/text-quote.svg")),
    ("icons/x.svg", include_bytes!("../assets/icons/x.svg")),
    ("icons/tide-archive.svg", include_bytes!("../assets/icons/tide-archive.svg")),
    ("icons/tide-attach.svg", include_bytes!("../assets/icons/tide-attach.svg")),
    ("icons/tide-compose.svg", include_bytes!("../assets/icons/tide-compose.svg")),
    ("icons/tide-drafts.svg", include_bytes!("../assets/icons/tide-drafts.svg")),
    ("icons/tide-drafts-on.svg", include_bytes!("../assets/icons/tide-drafts-on.svg")),
    ("icons/tide-forward.svg", include_bytes!("../assets/icons/tide-forward.svg")),
    ("icons/tide-inbox.svg", include_bytes!("../assets/icons/tide-inbox.svg")),
    ("icons/tide-inbox-on.svg", include_bytes!("../assets/icons/tide-inbox-on.svg")),
    ("icons/tide-label.svg", include_bytes!("../assets/icons/tide-label.svg")),
    ("icons/tide-move.svg", include_bytes!("../assets/icons/tide-move.svg")),
    ("icons/tide-reply.svg", include_bytes!("../assets/icons/tide-reply.svg")),
    ("icons/tide-replyall.svg", include_bytes!("../assets/icons/tide-replyall.svg")),
    ("icons/tide-search.svg", include_bytes!("../assets/icons/tide-search.svg")),
    ("icons/tide-sent.svg", include_bytes!("../assets/icons/tide-sent.svg")),
    ("icons/tide-sent-on.svg", include_bytes!("../assets/icons/tide-sent-on.svg")),
    ("icons/tide-star.svg", include_bytes!("../assets/icons/tide-star.svg")),
    ("icons/tide-star-fill.svg", include_bytes!("../assets/icons/tide-star-fill.svg")),
    ("icons/tide-star-on.svg", include_bytes!("../assets/icons/tide-star-on.svg")),
    ("icons/tide-trash.svg", include_bytes!("../assets/icons/tide-trash.svg")),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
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
