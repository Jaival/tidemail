//! The native plain-text body: a read-only editor, so the text can be
//! selected and copied exactly (docs/research/plain-text-selection.md).
//! A quote at the end of the mail stays out of it until the user opens it.

use std::{cell::Cell, rc::Rc};

use gpui_kit::base::input::{Copy, SelectAll};
use gpui_kit::component::input::{Editor, EditorState};
// No glob: it would shadow the `#[test]` that `#[gpui_kit::test]` expands to.
use gpui_kit::{
    canvas, div, point, px, AnyElement, App, AppContext, Entity, Hsla, InteractiveElement,
    IntoElement, ParentElement, Pixels, SharedString, Styled, Window,
};

use super::quote::{self, Quote};
use crate::{actions::READER_TEXT, motion, ui};

/// The editor's padding above and below the text, in px, and its line height.
const EDITOR_PAD: f32 = 8.0;
const EDITOR_LINE: f32 = 1.5;
/// Height of the button under a text with a quote, in px at 100 %.
pub const QUOTE_BUTTON: f32 = 24.0;

pub struct TextBody {
    /// Holds the text on screen: without the quote while that is closed.
    editor: Entity<EditorState>,
    message: Option<i64>,
    /// The whole text of the message.
    text: String,
    quote: Option<Quote>,
    quote_open: bool,
    /// Height of the text on screen before the quote opened or closed: the
    /// new height is reached from there.
    folded_from: Pixels,
    /// Counts the times the quote opened or closed without motion: the motion
    /// starts new from there.
    still: usize,
    /// How far the quote is open in this frame, 0 to 1.
    pub unfolded: f32,
    /// Words of the running search, lowercase.
    words: Vec<String>,
    /// Height of a line and of the room for text and button, as last drawn.
    line: Cell<Pixels>,
    room: Rc<Cell<Pixels>>,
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
        Self {
            editor,
            message: None,
            text: String::new(),
            quote: None,
            quote_open: false,
            folded_from: px(0.),
            still: 0,
            unfolded: 0.,
            words: Vec::new(),
            line: Cell::default(),
            room: Rc::default(),
        }
    }

    /// Show `text`, from the top, with nothing selected and its quote closed.
    /// The same content again (a data-changed burst) keeps all of that.
    pub fn set(&mut self, message: i64, text: &str, window: &mut Window, cx: &mut App) {
        if self.message == Some(message) && self.text == text {
            return;
        }
        self.message = Some(message);
        self.text = text.to_string();
        self.quote = quote::trailing(text);
        self.quote_open = self.hit_in_quote();
        self.still += 1;
        self.show(window, cx);
        self.scroll_to(px(0.), cx);
    }

    /// The words of the running search changed: a closed quote that has one
    /// of them opens.
    pub fn search(&mut self, words: Vec<String>, window: &mut Window, cx: &mut App) {
        if self.words == words {
            return;
        }
        self.words = words;
        if !self.quote_open && self.hit_in_quote() {
            self.toggle_quote(window, cx);
            // Nothing moves while the user types.
            self.still += 1;
        }
    }

    fn hit_in_quote(&self) -> bool {
        self.quote.as_ref().is_some_and(|q| {
            let quote = self.text[q.start..].to_lowercase();
            self.words.iter().any(|w| quote.contains(w.as_str()))
        })
    }

    /// The quote at the end of the text, and whether it is on screen.
    pub fn quote(&self) -> Option<(&Quote, bool)> {
        self.quote.as_ref().map(|q| (q, self.quote_open))
    }

    /// Open or close the quote. The text above it stays where it is, unless
    /// the quote would open out of sight or leave a blank page when it closes.
    pub fn toggle_quote(&mut self, window: &mut Window, cx: &mut App) {
        let above = self.height(cx);
        let room = self.room.get() - ui::rem(QUOTE_BUTTON).to_pixels(window.rem_size());
        self.folded_from = above.min(room);
        // A new value starts at the top.
        let mut top = self.top(cx);
        self.quote_open = !self.quote_open;
        self.show(window, cx);
        if self.quote_open {
            top = top.min(room / 2. - above);
        }
        self.scroll_to(top.max(room - self.height(cx)).min(px(0.)), cx);
    }

    /// Move the quote on. Call it in each frame, before [`Self::element`].
    pub fn unfold(&mut self, window: &mut Window, cx: &mut App) {
        self.unfolded = motion::quote(self.still, self.quote_open, window, cx);
    }

    /// Height of all lines of the text on screen.
    fn height(&self, cx: &App) -> Pixels {
        let rows = self.editor.read(cx).display_map().wrap_row_count();
        self.line.get() * rows as f32 + px(2. * EDITOR_PAD)
    }

    /// Where the text starts: 0, or less when it is scrolled.
    pub fn top(&self, cx: &App) -> Pixels {
        self.editor.read(cx).scroll_offset().y
    }

    fn scroll_to(&self, top: Pixels, cx: &mut App) {
        self.editor.update(cx, |e, cx| e.set_scroll_offset(point(px(0.), top), cx));
    }

    fn show(&mut self, window: &mut Window, cx: &mut App) {
        let text = match &self.quote {
            Some(q) if !self.quote_open => self.text[..q.start].trim_end(),
            _ => &self.text,
        };
        self.editor.update(cx, |e, cx| {
            e.set_value(text.to_string(), window, cx);
            e.set_selected_range(0..0, cx);
        });
    }

    /// The text fills the space it gets. With a quote it is only as high as
    /// its lines, and `button` stands under the last one.
    pub fn element(
        &self,
        font: SharedString,
        size: f32,
        color: Hsla,
        button: Option<AnyElement>,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement {
        self.line
            .set((ui::rem(size).to_pixels(window.rem_size()) * EDITOR_LINE).round());
        let text = div()
            .debug_selector(|| "text-body".into())
            .key_context(READER_TEXT)
            .mx(px(-ui::EDITOR_INSET))
            .min_h_0()
            .overflow_hidden()
            .h_full();
        let page = div().relative().size_full().flex().flex_col();
        let (text, page) = if button.is_none() {
            (text, page)
        } else {
            let (editor, room) = (self.editor.clone(), self.room.clone());
            let rows = editor.read(cx).display_map().wrap_row_count();
            let measure = canvas(
                move |bounds, _, _| room.set(bounds.size.height),
                // The editor wraps its text at a new width in the prepaint,
                // after the height was set here: draw once more.
                move |_, _, window, cx| {
                    if editor.read(cx).display_map().wrap_row_count() != rows {
                        window.defer(cx, |window, _| window.refresh());
                    }
                },
            );
            // The quote goes at once when it closes; the button follows.
            let left = (f32::from(u8::from(self.quote_open)) - self.unfolded).abs();
            let mut height = self.height(cx);
            if left > 0. {
                let room = self.room.get() - ui::rem(QUOTE_BUTTON).to_pixels(window.rem_size());
                height = height.min(room);
                height += (self.folded_from - height) * left;
            }
            (text.h(height), page.child(measure.absolute().size_full()))
        };
        page.child(text.child(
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
        ))
        .children(button)
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc, time::Duration};

    use gpui_kit::{
        black, size, ClipboardItem, Context, FocusHandle, KeyContext, Render, Subscription,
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
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.body.unfold(window, cx);
            let button = self
                .body
                .quote()
                .map(|_| div().flex_none().h(ui::rem(QUOTE_BUTTON)).into_any_element());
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
                        .then(|| self.body.element("Inter".into(), 14., black(), button, window, cx)),
                )
        }
    }

    fn harness(cx: &mut TestAppContext) -> (Entity<Harness>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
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

    const REPLY: &str = "Noon works.\n\nOn Tuesday, Ann wrote:\n> Noon at the harbour?\n";

    fn on_screen(view: &Entity<Harness>, cx: &VisualTestContext) -> String {
        view.read_with(cx, |h, cx| h.body.editor.read(cx).value().to_string())
    }

    fn toggle(view: &Entity<Harness>, cx: &mut VisualTestContext) {
        view.update_in(cx, |h, window, cx| {
            h.body.toggle_quote(window, cx);
            cx.notify();
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn a_quote_starts_closed_and_opens_in_place(cx: &mut TestAppContext) {
        let (view, cx) = harness(cx);
        set(&view, 1, REPLY, cx);
        focus_body(&view, cx);
        cx.simulate_keystrokes("ctrl-a ctrl-c");
        // Copy takes what is on screen.
        assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("Noon works."));
        toggle(&view, cx);
        assert_eq!(on_screen(&view, cx), REPLY);
        // The same mail again keeps it open; the next one starts closed.
        set(&view, 1, REPLY, cx);
        assert_eq!(on_screen(&view, cx), REPLY);
        set(&view, 2, REPLY, cx);
        assert_eq!(on_screen(&view, cx), "Noon works.");
        toggle(&view, cx);
        toggle(&view, cx);
        assert_eq!(on_screen(&view, cx), "Noon works.");
    }

    #[gpui_kit::test]
    fn a_search_hit_in_the_quote_opens_it(cx: &mut TestAppContext) {
        let (view, cx) = harness(cx);
        let search = |words: &[&str], cx: &mut VisualTestContext| {
            let words = words.iter().map(|w| w.to_string()).collect();
            view.update_in(cx, |h, window, cx| h.body.search(words, window, cx));
        };
        search(&["harbour"], cx);
        set(&view, 1, REPLY, cx);
        assert_eq!(on_screen(&view, cx), REPLY);
        // The mail is on screen when the search starts.
        search(&[], cx);
        set(&view, 2, REPLY, cx);
        search(&["works"], cx);
        assert_eq!(on_screen(&view, cx), "Noon works.");
        search(&["works", "harb"], cx);
        assert_eq!(on_screen(&view, cx), REPLY);
    }

    /// The button of the quote stands under the last line, not under a gap
    /// and not over the text.
    #[gpui_kit::test]
    fn with_a_quote_the_text_is_as_high_as_its_lines(cx: &mut TestAppContext) {
        let (view, cx) = harness(cx);
        cx.update(|window, _| window.set_rem_size(px(ui::REM)));
        let long = format!("{}\n\n{REPLY}", "word ".repeat(200));
        for (i, (text, width)) in [(REPLY, 800.), (&long, 800.), (&long, 500.)].into_iter().enumerate() {
            set(&view, i as i64, text, cx);
            cx.simulate_resize(size(px(width), px(600.)));
            cx.run_until_parked();
            let end = on_screen(&view, cx).len();
            let last = view
                .read_with(cx, |h, cx| h.body.editor.read(cx).range_to_bounds(&(end - 1..end)))
                .expect("last line drawn");
            let body = cx.debug_bounds("text-body").expect("body drawn");
            assert_eq!(last.bottom() + px(EDITOR_PAD), body.bottom(), "{width}: {text}");
        }
    }

    #[gpui_kit::test]
    fn a_quote_opens_in_sight_and_closes_without_a_gap(cx: &mut TestAppContext) {
        let (view, cx) = harness(cx);
        let own = "line\n".repeat(200);
        let text = format!("{own}On Tuesday, Ann wrote:\n{}", "> line\n".repeat(200));
        set(&view, 1, &text, cx);
        let line = |at: usize, cx: &mut VisualTestContext| {
            view.read_with(cx, |h, cx| h.body.editor.read(cx).range_to_bounds(&(at..at + 1)))
        };
        toggle(&view, cx);
        let first = line(own.len(), cx).expect("first line of the quote drawn");
        let body = cx.debug_bounds("text-body").expect("body drawn");
        assert!(first.top() > body.top() && first.bottom() < body.center().y + px(40.), "{first:?}");
        toggle(&view, cx);
        let last = line(own.len() - 2, cx).expect("last line drawn");
        assert!((last.bottom() + px(EDITOR_PAD) - body.bottom()).abs() < px(0.1), "{last:?}");
    }

    #[gpui_kit::test]
    fn the_button_glides_when_the_quote_opens_and_closes(cx: &mut TestAppContext) {
        let (view, cx) = harness(cx);
        cx.update(|_, cx| cx.set_reduce_motion(false));
        set(&view, 1, REPLY, cx);
        let height = |cx: &mut VisualTestContext| {
            cx.debug_bounds("text-body").expect("body drawn").size.height
        };
        let frame = |ms: u64, cx: &mut VisualTestContext| {
            cx.executor().advance_clock(Duration::from_millis(ms));
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
        };
        let closed = height(cx);
        toggle(&view, cx);
        assert!((height(cx) - closed).abs() < px(1.));
        frame(40, cx);
        let half = height(cx);
        frame(160, cx);
        let open = height(cx);
        assert!(closed < half && half < open, "{closed} {half} {open}");
        toggle(&view, cx);
        assert!((height(cx) - open).abs() < px(1.));
        frame(200, cx);
        assert_eq!(height(cx), closed);
        // A search opens it at once: nothing moves while the user types.
        view.update_in(cx, |h, window, cx| {
            h.body.search(vec!["harbour".into()], window, cx);
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!((height(cx), view.read_with(cx, |h, _| h.body.unfolded)), (open, 1.));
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
