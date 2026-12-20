//! Tabs over the inbox: Main, Updates, Bulk (ADR 0005). In Tide they take the
//! place of the list's title; in Command they are a row above the list.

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
            .h(ui::rem(26.))
            .flex_none()
            .px_2()
            .flex()
            .items_center()
            .gap_1p5()
            .rounded(px(ui::RADIUS))
            .cursor_pointer()
            .when(active, |d| {
                d.bg(c.selection).text_color(c.fg).font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |d| d.text_color(c.muted_fg).hover(|d| d.bg(c.hover)))
            .when(keys, |d| d.child(ui::key(key, c)))
            .child(group.name())
            .when(unread > 0, |d| d.child(ui::count(unread, active, cx)))
            .on_click(move |_, _, cx| state.update(cx, |s, cx| s.go_group(group, cx)))
    });
    Some(div().flex().items_center().gap_0p5().children(tabs))
}
