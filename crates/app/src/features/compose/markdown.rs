//! Prose editor setup shared by compose and the signature fields: slice 0's
//! code-editor-as-prose settings plus a highlighter that dims Markdown
//! markers (`tidemail_render::outgoing::markdown_markers`) and, in compose,
//! draws spelling squiggles (slice 6) from a shared [`SpellMarks`].

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
};

use gpui_kit::base::input::{FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope};
use gpui_kit::component::input::EditorState;
use gpui_kit::*;

use crate::{spell, theme::colors};

const LANGUAGE: &str = "tidemail-markdown";

/// Spell results compose fills and the highlighter draws.
#[derive(Default)]
pub struct SpellMarks {
    /// Misspellings per masked line text (line-relative), current language.
    pub cache: HashMap<String, Vec<Range<usize>>>,
    /// Words "Ignore in this draft" keeps unmarked.
    pub ignored: HashSet<String>,
    /// The word under the caret when its line was checked: (line, range).
    pub held: Option<(String, Range<usize>)>,
    /// Squiggles as last drawn (absolute byte ranges, ascending).
    pub current: Vec<Range<usize>>,
}

pub type Spell = Rc<RefCell<SpellMarks>>;

/// A prose-mode `EditorState` with Markdown markers dimmed, and squiggles
/// from `spell` when given.
pub fn prose_editor(
    window: &mut Window,
    cx: &mut Context<EditorState>,
    spell: Option<Spell>,
) -> EditorState {
    let mut state = EditorState::new(window, cx)
        .soft_wrap(true)
        .line_number(false)
        .folding(false)
        .indent_guides(false)
        .auto_close(false)
        .smart_indent(false)
        .language(LANGUAGE);
    install(&mut state, spell, cx);
    state
}

/// Re-run the highlighter on the whole text (new spell results).
pub fn refresh(state: &mut EditorState, spell: Spell, cx: &mut Context<EditorState>) {
    install(state, Some(spell), cx);
}

fn install(state: &mut EditorState, spell: Option<Spell>, cx: &mut Context<EditorState>) {
    // Without the tree-sitter / syntect features there is no highlighter.
    state.set_highlighter_factory(
        Rc::new(move |_: &str| {
            Some(Box::new(Highlighter {
                spell: spell.clone(),
                runs: Vec::new(),
            }) as Box<dyn InputHighlighter>)
        }),
        cx,
    );
}

/// Misspelled words of `text` per the cache (held and ignored words left out).
fn squiggles(text: &str, marks: &SpellMarks) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for line in spell::masked_lines(text) {
        let Some(errors) = marks.cache.get(&line.masked) else {
            continue;
        };
        for r in errors {
            if marks
                .held
                .as_ref()
                .is_some_and(|(l, h)| *l == line.masked && h == r)
            {
                continue;
            }
            let abs = line.start + r.start..line.start + r.end;
            if !marks.ignored.contains(&text[abs.clone()]) {
                out.push(abs);
            }
        }
    }
    out
}

struct Highlighter {
    spell: Option<Spell>,
    /// Ascending, disjoint styled byte ranges of the whole text.
    runs: Vec<(Range<usize>, HighlightStyle)>,
}

impl InputHighlighter for Highlighter {
    fn language(&self) -> SharedString {
        LANGUAGE.into()
    }

    fn update(
        &mut self,
        _: Option<InputEdit>,
        text: &Rope,
        _: bool,
        _: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        // Whole-text parse: well under a millisecond for 5,000 words.
        let text = text.to_string();
        let c = colors(cx);
        let dim = HighlightStyle {
            color: Some(c.muted_fg),
            ..Default::default()
        };
        let wavy = HighlightStyle {
            underline: Some(UnderlineStyle {
                color: Some(c.danger),
                thickness: px(1.),
                wavy: true,
            }),
            ..Default::default()
        };
        let mut runs: Vec<(Range<usize>, HighlightStyle)> =
            tidemail_render::outgoing::markdown_markers(&text)
                .into_iter()
                .map(|r| (r, dim))
                .collect();
        if let Some(spell) = &self.spell {
            let mut marks = spell.borrow_mut();
            marks.current = squiggles(&text, &marks);
            // Markers are never checked, so the two lists do not overlap.
            runs.extend(marks.current.iter().map(|r| (r.clone(), wavy)));
            runs.sort_by_key(|(r, _)| r.start);
        }
        self.runs = runs;
    }

    fn styles(
        &self,
        range: &Range<usize>,
        _: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let first = self.runs.partition_point(|(m, _)| m.end <= range.start);
        let mut out = Vec::new();
        let mut at = range.start;
        for (m, style) in &self.runs[first..] {
            if m.start >= range.end {
                break;
            }
            let (a, b) = (m.start.max(range.start), m.end.min(range.end));
            if a > at {
                out.push((at..a, HighlightStyle::default()));
            }
            out.push((a..b, *style));
            at = b;
        }
        if at < range.end {
            out.push((at..range.end, HighlightStyle::default()));
        }
        out
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{squiggles, SpellMarks};

    #[test]
    fn squiggles_follow_the_cache_held_and_ignored() {
        let text = "Teh cat\n\nsaw teh dgo";
        let mut marks = SpellMarks::default();
        assert!(squiggles(text, &marks).is_empty());
        marks.cache.insert("Teh cat".into(), std::iter::once(0..3).collect());
        marks.cache.insert("saw teh dgo".into(), vec![4..7, 8..11]);
        let words = |m: &SpellMarks| -> Vec<String> {
            squiggles(text, m).into_iter().map(|r| text[r].to_string()).collect()
        };
        assert_eq!(words(&marks), ["Teh", "teh", "dgo"]);
        marks.held = Some(("saw teh dgo".into(), 8..11));
        marks.ignored.insert("Teh".into());
        assert_eq!(words(&marks), ["teh"]);
    }
}
