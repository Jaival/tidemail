//! Tabs over the inbox: Main, Updates, Bulk (ADR 0005). They take the place of
//! the list's title.

use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::{InboxGroup, View};

use crate::{state::AppState, theme::colors, ui};

/// The tabs, or `None` when the current view is not the inbox. `keys`: show
/// the key of each tab.
pub fn render(state: &Entity<AppState>, keys: bool, cx: &App) -> Option<Div> {
    let c = colors(cx);
    let s = state.read(cx);
    let current = InboxGroup::from_key(&s.nav.view.label_key)?;
    let tabs = InboxGroup::ALL.into_iter().zip(["1", "2", "3"]).map(|(group, key)| {
        let active = group == current;
        let unread = s.unread(&View {
            label_key: group.key().into(),
            account_id: s.nav.view.account_id,
        });
        let state = state.clone();
        div()
            .id(group.key())
            .relative()
            .h(ui::rem(34.))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .when(keys, |d| d.child(ui::key(key, c).mr_0p5()))
            .child(group.name())
            .when(unread > 0, |d| d.child(ui::count(unread, false, cx)))
            .map(|d| match active {
                true => d.font_weight(FontWeight::SEMIBOLD).child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(2.))
                        .rounded(px(1.))
                        .bg(c.accent),
                ),
                false => d.text_color(c.muted_fg).hover(|d| d.text_color(c.fg)),
            })
            .on_click(move |_, _, cx| state.update(cx, |s, cx| s.go_group(group, cx)))
    });
    Some(div().flex().items_center().gap(px(16.)).children(tabs))
}
