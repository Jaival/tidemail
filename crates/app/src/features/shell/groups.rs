//! Tabs over the inbox: Main, Updates, Bulk (ADR 0005). They take the place of
//! the list's title.

use std::{cell::Cell, rc::Rc};

use gpui_kit::base::motion::Interpolate;
use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::{InboxGroup, View};

use crate::{motion, state::AppState, theme::colors, ui};

/// The tabs, or `None` when the current view is not the inbox. `keys`: show
/// the key of each tab.
pub fn render(state: &Entity<AppState>, keys: bool, cx: &App) -> Option<Div> {
    let c = colors(cx);
    let s = state.read(cx);
    let current = InboxGroup::from_key(&s.nav.view.label_key)?;
    // Where the tabs are, for the line under the current one.
    let places: Rc<[Cell<Bounds<Pixels>>; 3]> = Rc::default();
    let tabs = InboxGroup::ALL.into_iter().zip(["1", "2", "3"]).enumerate();
    let tabs = tabs.map(|(ix, (group, key))| {
        let places = places.clone();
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
                true => d.font_weight(FontWeight::SEMIBOLD),
                false => d.text_color(c.muted_fg).hover(|d| d.text_color(c.fg)),
            })
            .child(canvas(move |tab, _, _| places[ix].set(tab), |_, _, _, _| {}).absolute().size_full())
            .on_click(move |_, _, cx| state.update(cx, |s, cx| s.go_group(group, cx)))
    });
    let row = div().relative().flex().items_center().gap(px(16.)).children(tabs);
    let at = InboxGroup::ALL.into_iter().position(|group| group == current)?;
    let color = c.accent;
    let line = canvas(
        // After the tabs, so their places are of this frame.
        move |_, window, cx| {
            let at = motion::tab_line(at, window, cx);
            let (from, to) = (&places[at.floor() as usize], &places[at.ceil() as usize]);
            from.get().interpolate(&to.get(), at.fract())
        },
        move |_, tab, window, _| {
            let top = point(tab.left(), tab.bottom() - px(2.));
            let line = Bounds::new(top, size(tab.size.width, px(2.)));
            window.paint_quad(fill(line, color).corner_radii(px(1.)));
        },
    );
    Some(row.child(line.absolute().size_full()))
}
