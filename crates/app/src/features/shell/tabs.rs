//! Command navigation: mailbox tabs and account dots in the title bar.
//! Labels are reached with "Go to label" (`g l`).

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::is_project_key;

use super::nav;
use crate::{actions::GoProject, format, state::AppState, theme::colors, ui};

pub fn render(state: &Entity<AppState>, cx: &App) -> impl IntoElement {
    let c = colors(cx);
    let s = state.read(cx);
    let items = nav::items(s);
    let account_filter = s.nav.view.account_id;

    let tabs = items.mailboxes.into_iter().map(|item| {
        let state = state.clone();
        let nav = item.nav;
        // A mailbox tab stays active while the view is that mailbox of one account.
        let active = nav::same_mailbox(&nav.view.label_key, &s.nav.view.label_key);
        let target = nav::nav(&nav.view.label_key, account_filter, nav.title.clone());
        div()
            .id(SharedString::from(format!("tab-{}", nav.view.label_key)))
            .flex_none()
            .h(ui::rem(26.))
            .px_2p5()
            .flex()
            .items_center()
            .gap_1p5()
            .rounded(px(ui::RADIUS))
            .cursor_pointer()
            .when(active, |d| {
                d.bg(c.nav_selected).text_color(c.fg).font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |d| {
                d.text_color(c.muted_fg).hover(|d| d.bg(c.hover))
            })
            .child(nav.title.clone())
            .when(item.unread > 0, |d| {
                d.child(ui::count(item.unread, active, cx))
            })
            .on_click(move |_, _, cx| {
                let target = target.clone();
                state.update(cx, |s, cx| s.navigate(target, cx));
            })
    });

    let dots = s.accounts.iter().map(|a| {
        let state = state.clone();
        let id = a.id;
        let on = account_filter == Some(id);
        let name = a.display_name.clone().unwrap_or_else(|| a.email.clone());
        let name: SharedString = if a.signed_out {
            format!("{name} (signed out)").into()
        } else {
            name.into()
        };
        let color = format::parse_color(&a.color);
        let color = if a.signed_out { color.opacity(0.4) } else { color };
        div()
            .id(("acct", id as u64))
            .flex_none()
            .size(ui::rem(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .when(on, |d| d.border_1().border_color(c.fg))
            .hover(|d| d.bg(c.hover))
            .child(ui::dot(Some(color), 10.))
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(name.clone()).build(window, cx)
            })
            .on_click(move |_, _, cx| {
                state.update(cx, |s, cx| {
                    let target = nav::toggle_account(s, id);
                    s.navigate(target, cx)
                })
            })
    });

    let in_project = is_project_key(&s.nav.view.label_key);
    let project_label: SharedString = if in_project {
        s.nav.title.clone()
    } else {
        "Projects".into()
    };
    let projects_tab = div()
        .id("tab-projects")
        .flex_none()
        .h(ui::rem(26.))
        .px_2p5()
        .flex()
        .items_center()
        .gap_1p5()
        .rounded(px(ui::RADIUS))
        .cursor_pointer()
        .when(in_project, |d| {
            d.bg(c.nav_selected).text_color(c.fg).font_weight(FontWeight::SEMIBOLD)
        })
        .when(!in_project, |d| {
            d.text_color(c.muted_fg).hover(|d| d.bg(c.hover))
        })
        .child(project_label)
        .tooltip(|window, cx| Tooltip::new("Go to project  g p").build(window, cx))
        .on_click(|_, window, cx| window.dispatch_action(Box::new(GoProject), cx));

    div()
        .flex()
        // Large text in a narrow window: the last tabs are cut off, not the
        // search box and the window buttons.
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .gap_1()
        .children(tabs)
        .child(projects_tab)
        .child(div().flex_none().w(ui::rem(12.)))
        .children(dots)
        .child(div().flex_none().w(ui::rem(12.)))
        .child(ui::key_hint(&["g", "l"], "Labels", cx))
}
