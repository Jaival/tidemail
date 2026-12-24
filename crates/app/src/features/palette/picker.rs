//! The list widget of every picker: filter input, up/down/enter, mouse.

use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{prelude::FluentBuilder, *};

use super::filter;
use crate::{
    actions::*,
    state::{AppState, Overlay},
    theme::colors,
    ui,
};

pub(super) type Run = Rc<dyn Fn(&mut Window, &mut App)>;
/// An entry made from the typed text ("Create label …"), after the matches.
pub(super) type Typed = Rc<dyn Fn(&str) -> Option<Item>>;

/// Space above a picker.
const TOP: f32 = 72.;
const ROW_HEIGHT: f32 = 32.;
/// Rows shown before the list scrolls; the half row shows there is more.
const VISIBLE_ROWS: f32 = 10.5;

/// One row of a picker.
pub struct Item {
    pub(super) label: SharedString,
    /// Muted text at the right, also searched.
    pub(super) detail: Option<SharedString>,
    pub(super) keys: Vec<&'static str>,
    /// Current value (theme, layout, label already on the thread).
    pub(super) checked: bool,
    pub(super) dot: Option<Hsla>,
    pub(super) run: Run,
}

impl Item {
    pub(super) fn new(label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            label: label.into(),
            detail: None,
            keys: Vec::new(),
            checked: false,
            dot: None,
            run: Rc::new(run),
        }
    }

    pub(super) fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub(super) fn dot(mut self, color: Option<Hsla>) -> Self {
        self.dot = color;
        self
    }

    pub(super) fn detail(mut self, text: impl Into<SharedString>) -> Self {
        self.detail = Some(text.into());
        self
    }

    pub(super) fn keys(mut self, keys: Vec<&'static str>) -> Self {
        self.keys = keys;
        self
    }
}

pub struct Picker {
    state: Entity<AppState>,
    overlay: Overlay,
    input: Entity<InputState>,
    /// What the choices do, under them.
    note: Option<&'static str>,
    items: Vec<Item>,
    /// Indices into `items` that match the filter, best first.
    filtered: Vec<usize>,
    /// Index into `filtered`.
    selected: usize,
    scroll: ScrollHandle,
    pub(super) typed: Option<Typed>,
    /// The last entry of `items` came from `typed`.
    typed_on: bool,
    _subscription: Subscription,
}

impl Picker {
    pub(super) fn new(
        overlay: Overlay,
        placeholder: SharedString,
        note: Option<&'static str>,
        items: Vec<Item>,
        state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        input.update(cx, |i, cx| i.focus(window, cx));
        let sub = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.refilter(cx);
            }
        });
        let mut picker = Self {
            state,
            overlay,
            input,
            note,
            items,
            filtered: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
            typed: None,
            typed_on: false,
            _subscription: sub,
        };
        picker.refilter(cx);
        picker
    }

    /// Replace the entries (the label picker learns the thread's labels late).
    pub(super) fn set_items(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        self.items = items;
        self.typed_on = false;
        self.refilter(cx);
    }

    pub(super) fn refilter(&mut self, cx: &mut Context<Self>) {
        if self.typed_on {
            self.items.pop();
            self.typed_on = false;
        }
        let query = self.input.read(cx).value();
        let haystacks: Vec<String> = self
            .items
            .iter()
            .map(|i| format!("{} {}", i.label, i.detail.as_deref().unwrap_or("")))
            .collect();
        self.filtered = filter::rank(&query, haystacks.iter().map(String::as_str));
        if let Some(item) = self.typed.as_ref().and_then(|typed| typed(query.trim())) {
            self.filtered.push(self.items.len());
            self.items.push(item);
            self.typed_on = true;
        }
        self.selected = 0;
        self.scroll.scroll_to_item(0);
        cx.notify();
    }

    fn close(&self, cx: &mut Context<Self>) {
        let overlay = self.overlay.clone();
        self.state.update(cx, |s, cx| s.close_overlay(&overlay, cx));
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let last = self.filtered.len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(delta).min(last);
        self.scroll.scroll_to_item(self.selected);
        cx.notify();
    }

    /// Close, then run the entry (so focus is back on the shell first).
    fn run(&mut self, filtered_ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&i) = self.filtered.get(filtered_ix) else {
            return;
        };
        let run = self.items[i].run.clone();
        self.close(cx);
        run(window, cx);
    }

    fn render_item(&self, ix: usize, item: &Item, cx: &Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        div()
            .id(("pick", ix as u64))
            .h(ui::rem(ROW_HEIGHT))
            .flex_none()
            .mx_1()
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(ui::RADIUS))
            .cursor_pointer()
            .when(ix == self.selected, |d| d.bg(c.selection))
            .hover(|d| d.bg(c.hover))
            .child(div().size(ui::rem(14.)).flex_none().when(item.checked, |d| {
                d.child(ui::icon("icons/tide-check.svg", 14., c.accent))
            }))
            .when_some(item.dot, |d, color| d.child(ui::dot(Some(color), 8.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(item.label.clone()),
            )
            .when_some(item.detail.clone(), |d, text| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(ui::rem(ui::TEXT_XS))
                        .text_color(c.muted_fg)
                        .child(text),
                )
            })
            .when(!item.keys.is_empty(), |d| {
                d.child(ui::key_hint(&item.keys, "", cx))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.run(ix, window, cx)))
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = colors(cx);
        let rem = window.rem_size();
        // Large text in a low window: keep room for the input and the note.
        let list_max = ui::rem(ROW_HEIGHT * VISIBLE_ROWS + 8.)
            .to_pixels(rem)
            .min(window.viewport_size().height - px(TOP) - ui::rem(100.).to_pixels(rem));
        let rows: Vec<_> = self
            .filtered
            .iter()
            .enumerate()
            .map(|(ix, &i)| self.render_item(ix, &self.items[i], cx))
            .collect();
        let panel = div()
            .id("picker")
            .w(ui::rem(560.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(ui::RADIUS_LG))
            .border_1()
            .border_color(c.border)
            .bg(c.bg)
            .shadow_lg()
            .text_color(c.fg)
            // Clicks inside must not reach the backdrop, which closes.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(c.border)
                    .child(Input::new(&self.input).appearance(false).prefix(ui::icon(
                        "icons/tide-search.svg",
                        14.,
                        c.muted_fg,
                    ))),
            )
            .child(
                div()
                    .id("picker-items")
                    // The list itself is capped: a `max_h` on the panel did not
                    // limit it, and the last row drew past the panel's edge.
                    .max_h(list_max)
                    .py_1()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows)
                    .when(self.filtered.is_empty() && self.typed.is_none(), |d| {
                        d.child(
                            div()
                                .px_4()
                                .py_3()
                                .text_color(c.muted_fg)
                                .child("No matches"),
                        )
                    }),
            )
            .when_some(self.note, |d, note| {
                d.child(
                    div()
                        .px_4()
                        .py_2()
                        .border_t_1()
                        .border_color(c.border)
                        .text_size(ui::rem(ui::TEXT_SM))
                        .text_color(c.muted_fg)
                        .child(note),
                )
            });
        deferred(
            div()
                .id("picker-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                // Not stretched: the panel is as tall as its items.
                .items_start()
                .pt(px(TOP))
                .bg(black().opacity(0.25))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close(cx)),
                )
                .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.move_selection(1, cx)))
                .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.move_selection(-1, cx)))
                .on_action(cx.listener(|this, _: &OpenThread, window, cx| {
                    this.run(this.selected, window, cx)
                }))
                .child(panel),
        )
    }
}
