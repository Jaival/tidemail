//! Tide navigation: unified mailboxes, accounts (with their mailboxes when
//! current), user labels, status line.

use gpui_kit::{prelude::FluentBuilder, *};

use super::nav::{self, Item};
use crate::{
    actions::ComposeNew,
    features::palette,
    state::{AppState, Nav, Section},
    theme::{colors, Colors},
    ui,
};

fn row(item: Item, sub: bool, state: &Entity<AppState>, cx: &App) -> Stateful<Div> {
    let c = colors(cx);
    let state = state.clone();
    let view = &item.nav.view;
    let id = SharedString::from(format!(
        "nav-{}-{}",
        view.label_key,
        view.account_id.unwrap_or(0)
    ));
    let lead = match (item.icon, item.color) {
        (Some(path), _) => {
            ui::icon(path, 16., if item.active { c.accent } else { c.muted_fg }).into_any_element()
        }
        (None, color) => ui::dot(color, 8.).into_any_element(),
    };
    let nav = item.nav;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .h(ui::rem(28.))
        .px_2()
        .when(sub, |d| d.pl(ui::rem(26.)))
        .rounded(px(ui::RADIUS))
        .cursor_pointer()
        .when(item.active, |d| {
            d.bg(c.nav_selected).font_weight(FontWeight::SEMIBOLD)
        })
        .when(!item.active, |d| d.hover(|d| d.bg(c.hover)))
        .child(div().w(ui::rem(16.)).flex().justify_center().child(lead))
        .child(div().flex_1().min_w_0().truncate().child(nav.title.clone()))
        .when(item.unread > 0, |d| {
            d.child(ui::count(item.unread, item.active, cx))
        })
        .on_click(move |_, _, cx| {
            let nav = nav.clone();
            state.update(cx, |s, cx| s.navigate(nav, cx));
        })
}

/// Right-click on a project or label: open it, then a menu with its commands.
fn nav_menu(state: &Entity<AppState>, nav: Nav, window: &Window, cx: &mut App) {
    state.update(cx, |s, cx| s.navigate(nav, cx));
    let commands = palette::nav_commands(state, cx);
    if commands.is_empty() {
        return;
    }
    let owner = crate::win::hwnd(window);
    // The menu runs a nested message loop: not inside this update.
    window
        .spawn(cx, async move |cx| {
            // `&` marks a menu key in Windows menus.
            let texts: Vec<String> = commands.iter().map(|(t, _)| t.replace('&', "&&")).collect();
            let items: Vec<(&str, u32)> = texts.iter().map(String::as_str).zip(1..).collect();
            if let Some(id) = crate::win::context_menu(owner, &items) {
                let run = commands[id as usize - 1].1.clone();
                let _ = cx.update(|window, cx| run(window, cx));
            }
        })
        .detach();
}

/// Small "Sign in" button on a signed-out account's row.
fn sign_in(state: &Entity<AppState>, cx: &App) -> impl IntoElement {
    let c = colors(cx);
    let state = state.clone();
    div()
        .id("sidebar-sign-in")
        .px_1p5()
        .rounded(px(ui::RADIUS_SM))
        .border_1()
        .border_color(c.line)
        .text_size(ui::rem(ui::TEXT_SM))
        .text_color(c.fg)
        .hover(|d| d.bg(c.hover))
        .child("Sign in")
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            state.update(cx, |s, cx| s.add_account(cx));
        })
}

fn compose_button(c: &Colors) -> impl IntoElement {
    div()
        .id("sidebar-compose")
        .flex_none()
        .mx_2()
        .mt_2()
        .h(ui::rem(34.))
        // The icon lines up with those of the rows below.
        .px_2()
        .flex()
        .items_center()
        .gap_2()
        .rounded(px(ui::RADIUS))
        .bg(c.accent)
        .text_color(c.accent_fg)
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|d| d.bg(c.accent.opacity(0.9)))
        .child(ui::icon("icons/tide-compose.svg", 16., c.accent_fg))
        .child(div().flex_1().child("Compose"))
        .child(
            div()
                .text_size(ui::rem(ui::TEXT_XS))
                .font_weight(FontWeight::NORMAL)
                .child("c"),
        )
        .on_click(|_, window, cx| window.dispatch_action(Box::new(ComposeNew), cx))
}

/// Section heading with a chevron; a click collapses or expands the section.
fn heading(
    text: &'static str,
    section: Section,
    collapsed: bool,
    state: &Entity<AppState>,
    cx: &App,
) -> impl IntoElement {
    let c = colors(cx);
    let state = state.clone();
    let chevron = if collapsed {
        "icons/tide-chevron-right.svg"
    } else {
        "icons/tide-chevron-down.svg"
    };
    div()
        .id(text)
        .flex()
        .items_center()
        .justify_between()
        .rounded(px(ui::RADIUS))
        .cursor_pointer()
        .hover(|d| d.bg(c.hover))
        .child(ui::heading(text, cx))
        .child(div().pr_2().pt_2().child(ui::icon(chevron, 14., c.muted_fg)))
        .on_click(move |_, _, cx| state.update(cx, |s, cx| s.toggle_section(section, cx)))
}

pub fn render(state: &Entity<AppState>, cx: &App) -> impl IntoElement {
    let c = colors(cx);
    let s = state.read(cx);
    let (accounts_collapsed, projects_collapsed, labels_collapsed) = (
        s.settings.accounts_collapsed,
        s.settings.projects_collapsed,
        s.settings.labels_collapsed,
    );
    let items = nav::items(s);

    let mut list = div().flex().flex_col().gap_px().px_2().pt_2();
    for item in items.mailboxes {
        list = list.child(row(item, false, state, cx));
    }
    if !items.accounts.is_empty() {
        list = list.child(heading("Accounts", Section::Accounts, accounts_collapsed, state, cx));
    }
    for a in items.accounts {
        // Collapsed: only the account that holds the current view, and the
        // active row under it.
        let holds_active = a.item.active || a.sub.iter().any(|i| i.active);
        if accounts_collapsed && !holds_active {
            continue;
        }
        let account = row(a.item, false, state, cx)
            .when(a.signed_out, |d| d.text_color(c.muted_fg))
            .when(a.needs_sign_in, |d| d.child(sign_in(state, cx)));
        list = list.child(account);
        for item in a.sub {
            if !accounts_collapsed || item.active {
                list = list.child(row(item, true, state, cx));
            }
        }
    }
    let projects: Vec<_> = items.projects.into_iter().filter(|i| !i.hidden).collect();
    if !projects.is_empty() {
        list = list.child(heading("Projects", Section::Projects, projects_collapsed, state, cx));
    }
    for item in projects {
        if !projects_collapsed || item.active {
            let (nav, state) = (item.nav.clone(), state.clone());
            list = list.child(row(item, false, &state, cx).on_mouse_down(
                MouseButton::Right,
                move |_, window, cx| nav_menu(&state, nav.clone(), window, cx),
            ));
        }
    }
    let labels: Vec<_> = items.labels.into_iter().filter(|i| !i.hidden).collect();
    if !labels.is_empty() {
        list = list.child(heading("Labels", Section::Labels, labels_collapsed, state, cx));
    }
    for item in labels {
        if !labels_collapsed || item.active {
            let (nav, state) = (item.nav.clone(), state.clone());
            list = list.child(row(item, false, &state, cx).on_mouse_down(
                MouseButton::Right,
                move |_, window, cx| nav_menu(&state, nav.clone(), window, cx),
            ));
        }
    }

    div()
        .w(ui::rem(s.spec().nav_width))
        .flex_none()
        .h_full()
        .flex()
        .flex_col()
        .child(compose_button(c))
        .child(
            div()
                .id("sidebar-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(list),
        )
        .child(
            div()
                .flex_none()
                .m_2()
                .h(ui::rem(28.))
                .child(crate::features::status::line(state, cx)),
        )
}
