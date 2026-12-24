//! The native plain-text body: a read-only editor, so the text can be
//! selected and copied exactly (docs/research/plain-text-selection.md).

use gpui_kit::base::input::{Copy, SelectAll};
use gpui_kit::component::input::{Editor, EditorState};
// No glob: it would shadow the `#[test]` that `#[gpui_kit::test]` expands to.
use gpui_kit::{
    div, point, px, App, AppContext, Entity, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, Styled, Window,
};

use crate::{actions::READER_TEXT, ui};

/// The editor's own padding left and right, in px. Without it the text lines
/// up with the subject.
const EDITOR_INSET: f32 = 12.0;

pub struct TextBody {
    editor: Entity<EditorState>,
    /// Message the editor holds.
    message: Option<i64>,
}

impl TextBody {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .soft_wrap(true)
                .line_number(false)
                .folding(false)
                .indent_guides(false)
                // Its search field would sit inside the shell's key context,
                // where letters are shortcuts.
                .searchable(false)
        });
        Self { editor, message: None }
    }

    /// Show `text`, from the top and with nothing selected. The same content
    /// again (a data-changed burst) keeps the selection and scroll position.
    pub fn set(&mut self, message: i64, text: &str, window: &mut Window, cx: &mut App) {
        if self.message == Some(message) && self.editor.read(cx).value() == text {
            return;
        }
        self.message = Some(message);
        self.editor.update(cx, |e, cx| {
            e.set_value(text.to_string(), window, cx);
            e.set_selected_range(0..0, cx);
            e.set_scroll_offset(point(px(0.), px(0.)), cx);
        });
    }

    pub fn element(&self, font: SharedString, size: f32, color: Hsla) -> impl IntoElement {
        div().key_context(READER_TEXT).h_full().mx(px(-EDITOR_INSET)).child(
            Editor::new(&self.editor)
                .readonly(true)
                .appearance(false)
                .bordered(false)
                // The default menu is for code ("Go to Definition").
                .context_menu(|menu, _, _| {
                    menu.menu("Copy", Box::new(Copy))
                        .separator()
                        .menu("Select all", Box::new(SelectAll))
                })
                .font_family(font)
                .text_size(ui::rem(size))
                .text_color(color)
                .h_full(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui_kit::{
        black, ClipboardItem, Context, FocusHandle, KeyContext, Render, Subscription,
        TestAppContext, VisualTestContext,
    };

    use super::*;
    use crate::actions::{
        self, Archive, CloseReader, OpenThread, ReaderCopy, ReaderSelectAll, SelectNext, SelectPrev,
        Undo,
    };

    /// The shell's part that matters here: key context, focus and actions.
    struct Harness {
        body: TextBody,
        show_body: bool,
        focus: FocusHandle,
        seen: Rc<RefCell<Vec<&'static str>>>,
        _lost: Subscription,
    }

    impl Render for Harness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let mut context = KeyContext::default();
            context.add(actions::CONTEXT);
            context.add(actions::READING);
            let log = |name: &'static str| {
                let seen = self.seen.clone();
                move || seen.borrow_mut().push(name)
            };
            let (next, prev, open, undo, close, archive) = (
                log("next"),
                log("prev"),
                log("open"),
                log("undo"),
                log("close"),
                log("archive"),
            );
            let (copy, select_all) = (log("copy"), log("select all"));
            div()
                .key_context(context)
                .track_focus(&self.focus)
                .size_full()
                .on_action(move |_: &SelectNext, _, _| next())
                .on_action(move |_: &SelectPrev, _, _| prev())
                .on_action(move |_: &OpenThread, _, _| open())
                .on_action(move |_: &Undo, _, _| undo())
                .on_action(move |_: &CloseReader, _, _| close())
                .on_action(move |_: &Archive, _, _| archive())
                .on_action(move |_: &ReaderCopy, _, _| copy())
                .on_action(move |_: &ReaderSelectAll, _, _| select_all())
                .children(
                    self.show_body
                        .then(|| self.body.element("Inter".into(), 14., black())),
                )
        }
    }

    fn harness(cx: &mut TestAppContext) -> (Entity<Harness>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            actions::bind_keys(cx);
        });
        let (view, cx) = cx.add_window_view(|window, cx| Harness {
            body: TextBody::new(window, cx),
            show_body: true,
            focus: cx.focus_handle(),
            seen: Rc::default(),
            _lost: cx.on_focus_lost(window, |this: &mut Harness, window, cx| {
                this.focus.focus(window, cx)
            }),
        });
        cx.run_until_parked();
        (view, cx)
    }

    fn set(view: &Entity<Harness>, message: i64, text: &str, cx: &mut VisualTestContext) {
        view.update_in(cx, |h, window, cx| {
            h.body.set(message, text, window, cx);
            cx.notify();
        });
        cx.run_until_parked();
    }

    fn focus_body(view: &Entity<Harness>, cx: &mut VisualTestContext) {
        view.update_in(cx, |h, window, cx| {
            h.body.editor.update(cx, |e, cx| e.focus(window, cx))
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn copies_the_exact_text(cx: &mut TestAppContext) {
        let (view, cx) = harness(cx);
        let texts = [
            "  lead\n\ttab\ttab   \n中文 👍🏽\n```\n# x\n```\n\n\n",
            "  lead\r\n\r\nlast  \r\n\r\n",
        ];
        for (i, text) in texts.into_iter().enumerate() {
            set(&view, i as i64, text, cx);
            focus_body(&view, cx);
            cx.simulate_keystrokes("ctrl-a ctrl-c");
            // The test platform's own clipboard, not the system's.
            let copied = cx.read_from_clipboard().and_then(|c| c.text());
            assert_eq!(copied.as_deref(), Some(text));
        }
    }

    #[gpui_kit::test]
    fn ctrl_c_goes_to_the_shell_only_without_a_focused_body(cx: &mut TestAppContext) {
        let (view, cx) = harness(cx);
        set(&view, 1, "text", cx);
        // Focus on the shell (an HTML body: focus returns to GPUI).
        view.update_in(cx, |h, window, cx| h.focus.focus(window, cx));
        cx.simulate_keystrokes("ctrl-a ctrl-c");
        assert_eq!(view.read_with(cx, |h, _| h.seen.borrow().clone()), ["select all", "copy"]);
        // The plain-text editor keeps its own keys.
        focus_body(&view, cx);
        cx.simulate_keystrokes("ctrl-a ctrl-c");
        assert_eq!(view.read_with(cx, |h, _| h.seen.borrow().len()), 2);
        assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("text"));
    }

    #[gpui_kit::test]
    fn is_read_only(cx: &mut TestAppContext) {
        let (view, cx) = harness(cx);
        set(&view, 1, "body", cx);
        focus_body(&view, cx);
        cx.write_to_clipboard(ClipboardItem::new_string("pasted".into()));
        cx.simulate_keystrokes("ctrl-a ctrl-v ctrl-x backspace delete tab x");
        cx.simulate_input("typed");
        let value = view.read_with(cx, |h, cx| h.body.editor.read(cx).value());
        assert_eq!(value, "body");
    }

    #[gpui_kit::test]
    fn only_new_content_clears_the_selection(cx: &mut TestAppContext) {
        let (view, cx) = harness(cx);
        let selected = |cx: &mut VisualTestContext| {
            view.read_with(cx, |h, cx| h.body.editor.read(cx).selected_range())
        };
        set(&view, 1, "same text", cx);
        focus_body(&view, cx);
        cx.simulate_keystrokes("ctrl-a");
        set(&view, 1, "same text", cx);
        assert_eq!(selected(cx), 0..9);
        // Another message, even with the same text.
        set(&view, 2, "same text", cx);
        assert_eq!(selected(cx), 0..0);
        cx.simulate_keystrokes("ctrl-a");
        set(&view, 2, "changed", cx);
        assert_eq!(selected(cx), 0..0);
        assert_eq!(view.read_with(cx, |h, cx| h.body.editor.read(cx).value()), "changed");
    }

    #[gpui_kit::test]
    fn shortcuts_work_while_the_body_has_focus(cx: &mut TestAppContext) {
        let (view, cx) = harness(cx);
        set(&view, 1, "one\ntwo\nthree", cx);
        focus_body(&view, cx);
        cx.simulate_keystrokes("j k down up enter ctrl-z e escape");
        let seen = view.read_with(cx, |h, _| h.seen.borrow().clone());
        assert_eq!(
            seen,
            ["next", "prev", "next", "prev", "open", "undo", "archive", "close"]
        );
    }

    #[gpui_kit::test]
    fn focus_returns_when_the_body_goes_away(cx: &mut TestAppContext) {
        let (view, cx) = harness(cx);
        set(&view, 1, "text", cx);
        focus_body(&view, cx);
        // The next message is HTML.
        view.update(cx, |h, cx| {
            h.show_body = false;
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("j");
        assert_eq!(view.read_with(cx, |h, _| h.seen.borrow().clone()), ["next"]);
    }
}
