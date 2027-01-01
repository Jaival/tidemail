//! Small view primitives shared by every preset: icons, icon buttons, key
//! hints, chips, avatars, section headings. Colours come from
//! [`crate::theme::colors`]. Text, icons and the boxes around them are sized
//! with [`rem`], so they follow the text size setting; hairlines, radii and
//! gaps may stay px.

use std::f32::consts::FRAC_PI_2;

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{prelude::FluentBuilder, *};

use crate::{
    motion,
    theme::{colors, Colors},
};

/// Corner radii in px: keys and small chips; rows, buttons and inputs; panels
/// and the toast. Dots, pills, hairlines and the theme pictures have their own.
pub const RADIUS_SM: f32 = 4.0;
pub const RADIUS: f32 = 6.0;
pub const RADIUS_LG: f32 = 10.0;

/// Widest the column of the reader and of a new message gets, in px at 100 %.
pub const COLUMN_MAX: f32 = 760.0;
/// From the edge of the [`sheet`] to that column, in px.
pub const SHEET_PAD: f32 = 24.0;

/// The library editor's own padding left and right, in px. Without it the text
/// lines up with what stands above it.
pub const EDITOR_INSET: f32 = 12.0;

/// From the edge of a [`panel`] to what is in it, in px.
pub const PANEL_PAD: f32 = 22.0;

/// Text sizes in px at 100 % (use them through [`rem`]).
pub const TEXT_XS: f32 = 11.0;
pub const TEXT_SM: f32 = 12.0;
pub const TEXT_LG: f32 = 15.0;
/// Code-font body text: monospace reads larger than the interface font.
pub const TEXT_MONO: f32 = 14.0;
pub const TEXT_XL: f32 = 19.0;

/// `px` at 100 % text size, as a length that grows with the setting
/// (`theme::apply` sets the window rem).
pub fn rem(px: f32) -> Rems {
    rems(px / REM)
}

/// The window rem at 100 % text size. Not free to choose: the library's `Root`
/// sets the rem to the theme font size on every frame.
pub const REM: f32 = crate::theme::FONT_SIZE;

/// Icon from the asset source, e.g. `"icons/tide-inbox.svg"`.
pub fn icon(path: impl Into<SharedString>, size: f32, color: Hsla) -> Svg {
    svg()
        .path(path)
        .flex_none()
        .size(rem(size))
        .text_color(color)
}

/// Size of the icon in an [`icon_button`], in px at 100 %.
pub const ICON_BUTTON: f32 = 16.0;

/// Square button with an icon and a tooltip ("Archive  e").
pub fn icon_button(
    id: impl Into<ElementId>,
    path: &'static str,
    tooltip: &'static str,
    cx: &App,
) -> Stateful<Div> {
    icon_button_of(id, icon(path, ICON_BUTTON, colors(cx).muted_fg), tooltip, cx)
}

/// `icon_button` around an icon of [`ICON_BUTTON`] px.
pub fn icon_button_of(
    id: impl Into<ElementId>,
    icon: impl IntoElement,
    tooltip: &'static str,
    cx: &App,
) -> Stateful<Div> {
    let c = colors(cx);
    div()
        .id(id)
        .size(rem(28.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .cursor_pointer()
        .hover(|d| d.bg(c.hover))
        .child(icon)
        .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
}

/// Points down when what it stands for is open (1), right when closed (0).
pub fn chevron(open: f32, size: f32, color: Hsla) -> Svg {
    // At rest its own drawing: a turned one is less sharp.
    if open == 1. {
        return icon("icons/tide-chevron-down.svg", size, color);
    }
    icon("icons/tide-chevron-right.svg", size, color)
        .with_transformation(Transformation::rotate(radians(open * FRAC_PI_2)))
}

/// A small icon button inside a line (close, remove): the box and the icon in
/// px at 100 %.
pub fn small_icon_button(
    id: impl Into<ElementId>,
    path: &'static str,
    size: f32,
    icon_size: f32,
    c: &Colors,
) -> Stateful<Div> {
    let hover = c.hover;
    div()
        .id(id)
        .size(rem(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_SM))
        .cursor_pointer()
        .hover(move |d| d.bg(hover))
        .child(icon(path, icon_size, c.muted_fg))
}

/// A key as a small box.
pub fn key(k: &'static str, c: &Colors) -> Div {
    div()
        .px_1()
        .min_w(rem(16.))
        .h(rem(16.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(c.line)
        .text_size(rem(TEXT_XS))
        .text_color(c.fg)
        .child(k)
}

/// Keys as small boxes, then the description: `[Ctrl] [K] Commands`.
pub fn key_hint(keys: &[&'static str], text: &'static str, cx: &App) -> Div {
    let c = colors(cx);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .text_size(rem(TEXT_XS))
        .text_color(c.muted_fg)
        .children(keys.iter().map(|k| key(k, c)))
        .child(div().ml_0p5().child(text))
}

/// Rounded label: text on a tint of `color`.
pub fn chip(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .h(rem(18.))
        .flex()
        .items_center()
        .rounded(px(9.))
        .bg(Hsla { a: crate::theme::CHIP_ALPHA, ..color })
        .text_color(color)
        .text_size(rem(TEXT_XS))
        .font_weight(FontWeight::MEDIUM)
        .child(text.into())
}

/// Neutral label on a raised fill: a project, "Ended".
pub fn tag(text: impl Into<SharedString>, c: &Colors) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .rounded(px(RADIUS_SM))
        .bg(c.raised)
        .text_size(rem(TEXT_XS))
        .font_weight(FontWeight::NORMAL)
        .text_color(c.muted_fg)
        .truncate()
        .child(text.into())
}

/// Count after a nav item. `strong` on the selected one.
pub fn count(n: i64, strong: bool, cx: &App) -> Div {
    let c = colors(cx);
    div()
        .flex_none()
        .text_size(rem(TEXT_XS))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if strong { c.fg } else { c.muted_fg })
        .child(n.to_string())
}

/// Stable hue for a name (FNV-1a), so a sender keeps its colour.
fn hue(name: &str) -> f32 {
    let h = name.bytes().fold(0x811c9dc5u32, |h, b| {
        (h ^ b as u32).wrapping_mul(0x01000193)
    });
    (h % 360) as f32 / 360.0
}

/// The first letter of `name`, for an avatar.
pub fn initial(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map_or_else(|| "?".to_string(), |c| c.to_uppercase().collect())
}

/// Circle with the first letter of `name` on a colour from its hash.
pub fn avatar(name: &str, size: f32) -> Div {
    div()
        .size(rem(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(hsla(hue(name), 0.45, 0.42, 1.0))
        .text_color(white())
        .text_size(rem(size * 0.42))
        .font_weight(FontWeight::SEMIBOLD)
        .child(initial(name))
}

/// Section heading in the sidebar.
pub fn heading(text: &'static str, cx: &App) -> Div {
    div()
        .px_2()
        .pt_3()
        .pb_1()
        .text_size(rem(TEXT_XS))
        .font_weight(FontWeight::MEDIUM)
        .text_color(colors(cx).muted_fg)
        .child(text)
}

/// 8 px dot, or a hidden spacer of the same size when `color` is `None`.
pub fn dot(color: Option<Hsla>, size: f32) -> Div {
    div()
        .size(rem(size))
        .flex_none()
        .rounded_full()
        .when_some(color, |d, c| d.bg(c))
}

/// A text button for panels: `primary` is filled with the accent, the
/// others with a grey.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
    c: &Colors,
) -> Stateful<Div> {
    let id = id.into();
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .h(rem(28.))
        .px(px(14.))
        .flex()
        .items_center()
        .rounded(px(RADIUS))
        .text_size(rem(TEXT_SM))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .when(primary, |d| d.bg(c.accent).text_color(c.accent_fg))
        .when(!primary, |d| {
            d.bg(c.nav_selected)
                .hover(|s| s.bg(c.fg.opacity(1.6 * c.nav_selected.a)))
                .when(c.sheet_is_window(), |d| d.border_1().border_color(c.line))
        })
        .child(label.into())
}

/// A word in the accent colour that is a button, inside a line of text. It is
/// underlined where the accent is the text colour (Graphite). The caller may
/// add a [`key_hint`].
pub fn text_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    c: &Colors,
) -> Stateful<Div> {
    let hover = c.hover;
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .gap_1()
        .px_1()
        .rounded(px(RADIUS_SM))
        .cursor_pointer()
        .hover(move |d| d.bg(hover))
        .text_color(c.accent)
        .font_weight(FontWeight::MEDIUM)
        .child(div().when(c.accent_is_text(), |d| d.underline()).child(label.into()))
}

/// The box of an overlay: a sheet over the window, with a hairline and a
/// shadow. Its children stand in a column. The caller sets the size and the
/// layer behind it. Clicks inside must not reach that layer, which closes the
/// overlay.
pub fn panel(id: impl Into<ElementId>, c: &Colors) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(c.line)
        .bg(c.sheet)
        .text_color(c.fg)
        .shadow_xl()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// The layer of a [`panel`] at the right, as high as the window: the app beside
/// it stays in view and shows each change.
pub fn side_layer(id: &'static str, panel: Stateful<Div>) -> impl IntoElement {
    deferred(
        div()
            .id(id)
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_end()
            .pt(px(52.))
            .pr(px(8.))
            .pb(px(8.))
            .child(motion::side_panel_in(panel)),
    )
}

/// The title of a [`panel`].
pub fn panel_title(text: &'static str) -> Div {
    div()
        .text_size(rem(TEXT_XL))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

/// The buttons at the bottom of a [`panel`].
pub fn panel_foot() -> Div {
    div()
        .flex_none()
        .px(px(PANEL_PAD))
        .pt(px(10.))
        .pb(px(16.))
        .flex()
        .items_center()
        .gap(px(8.))
}

/// A heading and the controls below it, in a [`panel`].
pub fn section(title: &'static str, c: &Colors) -> Div {
    div().flex().flex_col().gap(px(8.)).child(
        div()
            .text_size(rem(TEXT_SM))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(c.muted_fg)
            .child(title),
    )
}

/// The surface of the open mail, a new message, or what the reader's place
/// says while nothing is open. It fills its parent.
pub fn sheet(c: &Colors) -> Div {
    div()
        .size_full()
        .rounded(px(RADIUS_LG))
        .bg(c.sheet)
        .when(c.sheet_is_window(), |d| d.border_1().border_color(c.line))
}

/// What an empty pane says, in its middle. A second line is a child.
pub fn empty(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .px_4()
        .text_center()
        .text_color(colors(cx).muted_fg)
        .child(text.into())
}

/// Empty state of the list and Drafts panes while no account is signed in:
/// what to do, and the button that starts Google sign-in (`on_add`).
pub fn no_accounts(
    on_add: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    empty("Add a Gmail account to see your mail here.", cx).child(
        button("add-account", "Add account", true, colors(cx))
            .mt_1()
            .on_click(on_add),
    )
}

#[cfg(test)]
mod tests {
    use super::hue;

    #[test]
    fn hue_is_stable_and_in_range() {
        assert_eq!(hue("Ada"), hue("Ada"));
        assert_ne!(hue("Ada"), hue("Bob"));
        assert!((0.0..1.0).contains(&hue("anything")));
    }
}

#[cfg(test)]
mod no_accounts_tests {
    use std::{cell::Cell, rc::Rc};

    // No glob: it would shadow the `#[test]` that `#[gpui_kit::test]` expands to.
    use gpui_kit::{
        base::Root, AppContext, Context, IntoElement, Modifiers, Render, TestAppContext, Window,
    };

    struct Harness(Rc<Cell<u32>>);

    impl Render for Harness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let clicks = self.0.clone();
            super::no_accounts(move |_, _, _| clicks.set(clicks.get() + 1), cx)
        }
    }

    #[gpui_kit::test]
    fn add_account_button_calls_back(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let clicks = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view(|window, cx| {
            crate::theme::apply(&crate::settings::Settings::default(), window, cx);
            Harness(clicks.clone())
        });
        cx.run_until_parked();
        let bounds = cx.debug_bounds("add-account").expect("button drawn");
        cx.simulate_click(bounds.center(), Modifiers::none());
        assert_eq!(clicks.get(), 1);
    }

    /// In a `Root`, like the app window: it sets the rem on every frame.
    #[gpui_kit::test]
    fn controls_grow_with_the_text_size(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|window, cx| {
            crate::theme::apply(&crate::settings::Settings::default(), window, cx);
            let view = cx.new(|_| Harness(Rc::default()));
            Root::new(view, window, cx)
        });
        cx.run_until_parked();
        let height = |cx: &mut gpui_kit::VisualTestContext| {
            f32::from(cx.debug_bounds("add-account").expect("button drawn").size.height)
        };
        assert_eq!(height(cx), 28.);
        cx.update(|window, cx| {
            let settings = crate::settings::Settings { text_size: 150, ..Default::default() };
            crate::theme::apply(&settings, window, cx);
            window.refresh();
        });
        cx.run_until_parked();
        assert_eq!(height(cx), 42.);
    }
}
