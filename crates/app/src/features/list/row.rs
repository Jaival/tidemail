//! Thread rows, one renderer per `RowStyle`. No borders: the selected row is a
//! tinted, rounded fill; unread is an accent dot and bold text; in unified
//! views a 2 px bar on the left shows the account colour.

use std::ops::Range;

use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::ThreadRow;

use crate::{
    actions::{
        Archive, Forward, PickGroup, PickLabel, PickMove, PickProject, Reply, ReplyAll,
        ToggleRead, ToggleStar, Trash,
    },
    format,
    preset::RowStyle,
    state::AppState,
    theme::{colors, Colors},
    ui,
};

/// What a row draws: a thread fills it with [`Row::of`], a draft sets only what
/// it has.
#[derive(Default)]
pub struct Row<'a> {
    /// Of the thread or the draft.
    pub id: i64,
    pub sender: &'a str,
    pub subject: &'a str,
    pub snippet: &'a str,
    /// Search results: the byte ranges of `snippet` that match.
    pub marks: &'a [Range<usize>],
    pub date: i64,
    pub messages: u32,
    pub unread: bool,
    pub starred: bool,
    /// A local draft answers the thread (or the row is one).
    pub draft: bool,
    /// Project name tag (hidden when viewing that project itself).
    pub project: Option<&'a str>,
    /// Account colour, in unified views only.
    pub account: Option<Hsla>,
    pub selected: bool,
}

/// The `row` of `thread` in the thread list or the results: `on_click` opens the
/// thread, a right click shows its menu.
pub fn thread(
    id: impl Into<ElementId>,
    row: &Row,
    thread: &ThreadRow,
    state: &Entity<AppState>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let spec = state.read(cx).spec();
    let (state, thread) = (state.clone(), thread.clone());
    render(spec.row, spec.row_height, row, cx)
        .id(id)
        .on_click(on_click)
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            menu(&state, &thread, window, cx)
        })
}

/// Right-click on a row: select it (it stays unread), then a menu with the
/// actions for the selected thread.
fn menu(state: &Entity<AppState>, thread: &ThreadRow, window: &Window, cx: &mut App) {
    state.update(cx, |s, cx| s.select(thread, cx));
    let star = if thread.is_starred { "Unstar\ts" } else { "Star\ts" };
    let read = if thread.unread_count > 0 { "Mark read\tu" } else { "Mark unread\tu" };
    let archive = if state.read(cx).in_archive() { "Move to Inbox\te" } else { "Archive\te" };
    let entries: [Option<(&str, Box<dyn Action>)>; 14] = [
        Some(("Reply\tr", Box::new(Reply))),
        Some(("Reply all\ta", Box::new(ReplyAll))),
        Some(("Forward\tf", Box::new(Forward))),
        None,
        Some((archive, Box::new(Archive))),
        Some(("Trash\t#", Box::new(Trash))),
        None,
        Some((star, Box::new(ToggleStar))),
        Some((read, Box::new(ToggleRead))),
        None,
        Some(("Label…\tl", Box::new(PickLabel))),
        Some(("Move to…\tv", Box::new(PickMove))),
        Some(("Project…\tp", Box::new(PickProject))),
        Some(("Inbox group…\tt", Box::new(PickGroup))),
    ];
    let owner = crate::win::hwnd(window);
    let (state, id) = (state.clone(), thread.id);
    // The menu runs a nested message loop: not inside this update.
    window
        .spawn(cx, async move |cx| {
            let items: Vec<(&str, u32)> = entries
                .iter()
                .zip(1..)
                .map(|(e, id)| e.as_ref().map_or(("", 0), |(text, _)| (*text, id)))
                .collect();
            let picked = crate::win::context_menu(owner, &items);
            if let Some((_, action)) = picked.and_then(|id| entries[id as usize - 1].as_ref()) {
                let action = action.boxed_clone();
                let _ = cx.update(|window, cx| {
                    // Sync can remove the thread while the menu is open; the
                    // selection then moves to another one.
                    if state.read(cx).selected == Some(id) {
                        window.dispatch_action(action, cx)
                    }
                });
            }
        })
        .detach();
}

impl<'a> Row<'a> {
    /// The values of `thread`. The caller sets the account, the project and the
    /// selection, which depend on the view.
    pub fn of(thread: &'a ThreadRow) -> Self {
        Self {
            id: thread.id,
            sender: match thread.participants.as_str() {
                "" => "Unknown sender",
                p => p,
            },
            subject: &thread.subject,
            snippet: &thread.snippet,
            date: thread.last_date,
            messages: thread.message_count,
            unread: thread.unread_count > 0,
            starred: thread.is_starred,
            draft: thread.has_draft,
            ..Self::default()
        }
    }

    fn sender(&self) -> SharedString {
        self.sender.to_owned().into()
    }

    fn subject(&self) -> SharedString {
        match self.subject {
            "" => "(no subject)".into(),
            s => s.to_owned().into(),
        }
    }

    fn weight(&self) -> FontWeight {
        if self.unread {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        }
    }
}

/// Unread dot column (keeps text aligned when read).
fn unread_dot(row: &Row, c: &Colors) -> Div {
    ui::dot(row.unread.then_some(c.accent), 7.)
}

fn date(row: &Row, c: &Colors) -> Div {
    div()
        .flex_none()
        .text_size(ui::rem(ui::TEXT_XS))
        .text_color(if row.unread { c.fg } else { c.muted_fg })
        .child(format::list_date(row.date))
}

fn star(row: &Row, c: &Colors) -> Option<Svg> {
    row.starred
        .then(|| ui::icon("icons/tide-star-fill.svg", 13., c.warning))
}

fn count(row: &Row, c: &Colors) -> Option<Div> {
    (row.messages > 1).then(|| {
        div()
            .flex_none()
            .text_size(ui::rem(ui::TEXT_XS))
            .text_color(c.muted_fg)
            .child(row.messages.to_string())
    })
}

fn draft(row: &Row, c: &Colors) -> Option<Div> {
    row.draft.then(|| {
        div()
            .flex_none()
            .text_size(ui::rem(ui::TEXT_XS))
            .font_weight(FontWeight::MEDIUM)
            .text_color(c.danger)
            .child("Draft")
    })
}

/// Project name tag: neutral text, no colour of its own (colour marks the account).
fn project(row: &Row, c: &Colors) -> Option<Div> {
    let name = row.project?;
    Some(
        div()
            .flex_none()
            .max_w(ui::rem(120.))
            .truncate()
            .px(px(5.))
            .h(ui::rem(16.))
            .flex()
            .items_center()
            .rounded(px(ui::RADIUS_SM))
            .border_1()
            .border_color(c.line)
            .text_size(ui::rem(ui::TEXT_XS))
            .text_color(c.muted_fg)
            .child(name.to_owned()),
    )
}

/// The snippet after `prefix`; marked runs (search results) in the accent colour.
fn snippet_text(row: &Row, prefix: &str, c: &Colors) -> StyledText {
    let style = HighlightStyle {
        color: Some(c.accent),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let n = prefix.len();
    StyledText::new(format!("{prefix}{}", row.snippet))
        .with_highlights(row.marks.iter().map(|m| (m.start + n..m.end + n, style)))
}

/// Tide: sender and date, then subject — snippet. 56 px.
fn two_line(row: &Row, height: f32, c: &Colors) -> Div {
    let line1 = div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(row.weight())
                .child(row.sender()),
        )
        .children(project(row, c))
        .children(draft(row, c))
        .children(count(row, c))
        .children(star(row, c))
        .child(date(row, c));
    let line2 = div()
        .flex()
        .min_w_0()
        .text_size(ui::rem(ui::TEXT_SM))
        .child(
            div()
                .flex_none()
                .max_w(relative(0.7))
                .truncate()
                .when(row.unread, |d| d.font_weight(FontWeight::MEDIUM))
                .child(row.subject()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(c.muted_fg)
                .child(snippet_text(row, " — ", c)),
        );
    content(row, height, c, |d| {
        d.child(unread_dot(row, c)).child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(line1)
                .child(line2),
        )
    })
}

/// Command: one dense line. 32 px.
fn one_line(row: &Row, height: f32, c: &Colors) -> Div {
    content(row, height, c, |d| {
        d.child(unread_dot(row, c))
            .child(
                div()
                    .w(ui::rem(168.))
                    .flex_none()
                    .truncate()
                    .font_weight(row.weight())
                    .child(row.sender()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .child(
                        div()
                            .flex_none()
                            .max_w(relative(0.6))
                            .truncate()
                            .font_weight(row.weight())
                            .child(row.subject()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(c.muted_fg)
                            .child(snippet_text(row, "  ", c)),
                    ),
            )
            .children(project(row, c))
            .children(draft(row, c))
            .children(count(row, c))
            .children(star(row, c))
            .child(date(row, c))
    })
}

/// Row frame (fixed height, inset rounded fill, account bar) with `build`
/// applied to the fill.
fn content(row: &Row, height: f32, c: &Colors, build: impl FnOnce(Div) -> Div) -> Div {
    let inner = div()
        .relative()
        .size_full()
        .flex()
        .items_center()
        .gap_2()
        .pl(px(10.))
        .pr(px(10.))
        .rounded(px(ui::RADIUS))
        .when(row.selected, |d| d.bg(c.selection))
        .when(!row.selected, |d| d.hover(|d| d.bg(c.hover)))
        .when_some(row.account, |d, color| {
            d.child(
                div()
                    .absolute()
                    .left(px(2.))
                    .top(px(6.))
                    .bottom(px(6.))
                    .w(px(2.))
                    .rounded(px(1.))
                    .bg(color),
            )
        });
    div()
        .h(ui::rem(height))
        .w_full()
        .px(px(6.))
        .py(px(1.))
        .child(build(inner))
}

pub fn render(style: RowStyle, height: f32, row: &Row, cx: &App) -> Div {
    let c = colors(cx);
    match style {
        RowStyle::TwoLine => two_line(row, height, c),
        RowStyle::OneLine => one_line(row, height, c),
    }
    .debug_selector(|| format!("row-{}", row.id))
}
