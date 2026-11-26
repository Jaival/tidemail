//! Prose editor setup shared by compose and the signature fields: slice 0's
//! code-editor-as-prose settings plus a highlighter that dims Markdown
//! markers (`tidemail_render::outgoing::markdown_markers`). Slice 6 adds
//! spelling squiggles to the same highlighter.

use std::{ops::Range, rc::Rc};

use gpui_kit::base::input::{FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope};
use gpui_kit::component::input::EditorState;
use gpui_kit::*;

use crate::theme::colors;

const LANGUAGE: &str = "tidemail-markdown";

/// A prose-mode `EditorState` with Markdown markers dimmed.
pub fn prose_editor(window: &mut Window, cx: &mut Context<EditorState>) -> EditorState {
    let mut state = EditorState::new(window, cx)
        .soft_wrap(true)
        .line_number(false)
        .folding(false)
        .indent_guides(false)
        .auto_close(false)
        .smart_indent(false)
        .language(LANGUAGE);
    // Without the tree-sitter / syntect features there is no highlighter.
    state.set_highlighter_factory(
        Rc::new(|_: &str| Some(Box::new(Markers::default()) as Box<dyn InputHighlighter>)),
        cx,
    );
    state
}

#[derive(Default)]
struct Markers {
    /// Ascending, disjoint byte ranges of the whole text.
    marks: Vec<Range<usize>>,
    dim: HighlightStyle,
}

impl InputHighlighter for Markers {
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
        self.marks = tidemail_render::outgoing::markdown_markers(&text.to_string());
        self.dim = HighlightStyle {
            color: Some(colors(cx).muted_fg),
            ..Default::default()
        };
    }

    fn styles(
        &self,
        range: &Range<usize>,
        _: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let first = self.marks.partition_point(|m| m.end <= range.start);
        let mut out = Vec::new();
        let mut at = range.start;
        for m in &self.marks[first..] {
            if m.start >= range.end {
                break;
            }
            let (a, b) = (m.start.max(range.start), m.end.min(range.end));
            if a > at {
                out.push((at..a, HighlightStyle::default()));
            }
            out.push((a..b, self.dim));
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
