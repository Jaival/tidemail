//! Tide navigation: unified mailboxes, accounts (with their mailboxes when
//! current), user labels, status line.

use gpui_kit::{prelude::FluentBuilder, *};

use super::nav::{self, Item};
use crate::{
    actions::ComposeNew,
    assets,
    features::palette,
    motion,
    state::{AppState, Nav, Section},
    theme::{colors, Colors},
    ui,
};

/// Height of a row, in px at 100 %.
const ROW: f32 = 28.;

/// `water` is how far the water in the icon of the current mailbox is below its
/// place.
fn row(item: Item, sub: bool, water: f32, state: &Entity<AppState>, cx: &App) -> Stateful<Div> {
    let c = colors(cx);
    let state = state.clone();
    let view = &item.nav.view;
    let id = SharedString::from(format!(
        "nav-{}-{}",
        view.label_key,
        view.account_id.unwrap_or(0)
    ));
    let lead = match (item.icon, item.color) {
        (Some(path), _) if item.active => {
            ui::icon(assets::with_water(path, water), 16., c.accent).into_any_element()
        }
        (Some(path), _) => ui::icon(path, 16., c.muted_fg).into_any_element(),
        (None, color) => ui::dot(color, 8.).into_any_element(),
    };
    let nav = item.nav;
    div()
        .debug_selector(|| id.to_string())
        .id(id.clone())
        .flex()
        .items_center()
        .gap_2()
        .flex_none()
        .h(ui::rem(ROW))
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

/// Section heading with a chevron; a click collapses or expands the section,
/// which is `open` from 0 to 1.
fn heading(
    text: &'static str,
    section: Section,
    open: f32,
    state: &Entity<AppState>,
    cx: &App,
) -> impl IntoElement {
    let c = colors(cx);
    let state = state.clone();
    div()
        .id(text)
        .flex()
        .items_center()
        .justify_between()
        .rounded(px(ui::RADIUS))
        .cursor_pointer()
        .hover(|d| d.bg(c.hover))
        .child(ui::heading(text, cx))
        .child(div().pr_2().pt_2().child(ui::chevron(open, 14., c.muted_fg)))
        .on_click(move |_, _, cx| state.update(cx, |s, cx| s.toggle_section(section, cx)))
}

/// The rows of a section that is `open` from 0 to 1. Those marked `true` stay
/// when it is closed; the runs of rows between them fold.
fn section(rows: Vec<(Stateful<Div>, bool)>, open: f32, scale: f32) -> Vec<AnyElement> {
    if open == 1. {
        return rows.into_iter().map(|(row, _)| row.into_any_element()).collect();
    }
    let mut out = Vec::new();
    let mut rows = rows.into_iter().peekable();
    while let Some((row, stays)) = rows.next() {
        if stays {
            out.push(row.into_any_element());
            continue;
        }
        let mut run = vec![row];
        while let Some((row, _)) = rows.next_if(|(_, stays)| !stays) {
            run.push(row);
        }
        let gaps = run.len() as f32 - 1.;
        let height = run.len() as f32 * ROW * scale + gaps;
        if open > 0. {
            let fold = div().flex().flex_col().gap_px().overflow_hidden().h(px(height * open));
            out.push(fold.children(run).into_any_element());
        }
    }
    out
}

/// How far Accounts, Projects and Labels are open, 0 to 1, and the water for
/// `row`.
pub struct Sections {
    accounts: f32,
    projects: f32,
    labels: f32,
    water: f32,
}

impl Sections {
    pub fn sample(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Self {
        let s = state.read(cx);
        let view = &s.nav.view;
        let mailbox = nav::MAILBOXES.iter().position(|(k, ..)| nav::same_mailbox(k, &view.label_key));
        let folder = (mailbox, view.account_id);
        let s = &s.settings;
        let (accounts, projects, labels) =
            (!s.accounts_collapsed, !s.projects_collapsed, !s.labels_collapsed);
        Self {
            accounts: motion::section("accounts", accounts, window, cx),
            projects: motion::section("projects", projects, window, cx),
            labels: motion::section("labels", labels, window, cx),
            water: motion::water(folder, window, cx),
        }
    }
}

pub fn render(state: &Entity<AppState>, open: &Sections, cx: &App) -> impl IntoElement {
    let c = colors(cx);
    let s = state.read(cx);
    let scale = s.settings.text_scale();
    let items = nav::items(s);

    let mut list = div().flex().flex_col().gap_px().px_2().pt_2();
    for item in items.mailboxes {
        list = list.child(row(item, false, open.water, state, cx));
    }
    if !items.accounts.is_empty() {
        list = list.child(heading("Accounts", Section::Accounts, open.accounts, state, cx));
    }
    let mut accounts = Vec::new();
    for a in items.accounts {
        // Closed: only the account that holds the current view, and the
        // active row under it.
        let holds_active = a.item.active || a.sub.iter().any(|i| i.active);
        let account = row(a.item, false, open.water, state, cx)
            .when(a.signed_out, |d| d.text_color(c.muted_fg))
            .when(a.needs_sign_in, |d| d.child(sign_in(state, cx)));
        accounts.push((account, holds_active));
        for item in a.sub {
            let active = item.active;
            accounts.push((row(item, true, open.water, state, cx), active));
        }
    }
    list = list.children(section(accounts, open.accounts, scale));
    for (name, kind, items, open) in [
        ("Projects", Section::Projects, items.projects, open.projects),
        ("Labels", Section::Labels, items.labels, open.labels),
    ] {
        let mut items = items.into_iter().filter(|i| !i.hidden).peekable();
        if items.peek().is_some() {
            list = list.child(heading(name, kind, open, state, cx));
        }
        // Closed, only the active one is drawn: there can be hundreds.
        let rows = items.filter(|i| open > 0. || i.active).map(|item| {
            let (active, nav, state) = (item.active, item.nav.clone(), state.clone());
            let row = row(item, false, 0., &state, cx).on_mouse_down(
                MouseButton::Right,
                move |_, window, cx| nav_menu(&state, nav.clone(), window, cx),
            );
            (row, active)
        });
        list = list.children(section(rows.collect(), open, scale));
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
