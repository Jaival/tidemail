//! Thread rows, one renderer per `RowStyle`. The selected row has the colour of
//! the sheet. Unread is bold text and the date in the accent, and in Command a
//! dot. In unified views the account's colour is the ring of the avatar (Tide)
//! or a dot before the date (Command).

use std::ops::Range;

use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::ThreadRow;

use crate::{
    actions::{
        Archive, Forward, PickGroup, PickLabel, PickMove, PickProject, Reply, ReplyAll,
        ToggleRead, ToggleStar, Trash,
    },
    format, motion,
    preset::RowStyle,
    state::AppState,
    theme::{colors, Colors},
    ui,
};

/// Around the selected row, and inside it, in px. Tide has no space on the
/// right: the row meets the sheet.
const TIDE_MARGIN: f32 = 4.0;
const TIDE_PAD: f32 = 10.0;
const COMMAND_MARGIN: f32 = 14.0;
const COMMAND_PAD: f32 = 12.0;

/// From the left and the right edge of the list to the content of its rows, in
/// px. What stands above the list lines up with it.
pub fn inset(style: RowStyle) -> (f32, f32) {
    match style {
        RowStyle::TwoLine => (TIDE_MARGIN + TIDE_PAD, TIDE_PAD),
        RowStyle::OneLine => (COMMAND_MARGIN + COMMAND_PAD, COMMAND_MARGIN + COMMAND_PAD),
    }
}

/// What a row draws: a thread fills it with [`Row::of`], a draft sets only what
/// it has.
#[derive(Default)]
pub struct Row<'a> {
    /// Of the thread or the draft.
    pub id: i64,
    pub sender: &'a str,
    /// The avatar shows its initial.
    pub name: &'a str,
    pub subject: &'a str,
    pub snippet: &'a str,
    /// Search results: the byte ranges of `snippet` that match.
    pub marks: &'a [Range<usize>],
    pub date: i64,
    pub messages: u32,
    pub unread: bool,
    pub starred: bool,
    /// The user starred it a moment ago.
    pub new_star: bool,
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
            name: &thread.participants,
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
}

/// The initial in a ring of the account's colour; a hairline in one account's
/// view.
fn avatar(row: &Row, c: &Colors) -> Div {
    div()
        .size(ui::rem(34.))
        .flex_none()
        .p(px(2.))
        .rounded_full()
        .border(px(1.5))
        .border_color(row.account.unwrap_or(c.line))
        .child(
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(c.raised)
                .text_size(ui::rem(ui::TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if row.unread { c.fg } else { c.muted_fg })
                .child(ui::initial(row.name)),
        )
}

fn date(row: &Row, c: &Colors) -> Div {
    div()
        .flex_none()
        .text_size(ui::rem(ui::TEXT_XS))
        .map(|d| match row.unread {
            true => d.text_color(c.accent).font_weight(FontWeight::SEMIBOLD),
            false => d.text_color(c.muted_fg),
        })
        .child(format::list_date(row.date))
}

fn star(row: &Row, c: &Colors) -> Option<AnyElement> {
    row.starred.then(|| {
        let star = ui::icon("icons/tide-star-fill.svg", 13., c.warning);
        match row.new_star {
            true => motion::star_on(star).into_any_element(),
            false => star.into_any_element(),
        }
    })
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

/// Project name: neutral, no colour of its own (colour marks the account).
fn project(row: &Row, c: &Colors) -> Option<Div> {
    Some(ui::tag(row.project?.to_owned(), c).max_w(ui::rem(120.)))
}

/// Marked runs (search results) on a tint of the accent.
fn snippet_text(row: &Row, c: &Colors) -> StyledText {
    let style = HighlightStyle {
        color: Some(c.fg),
        background_color: Some(c.accent.opacity(0.26)),
        ..Default::default()
    };
    StyledText::new(row.snippet.to_owned())
        .with_highlights(row.marks.iter().map(|m| (m.clone(), style)))
}

/// The subject, up to `max` of the width, and the snippet in what is left.
fn subject_and_snippet(row: &Row, max: f32, weight: FontWeight, c: &Colors) -> Div {
    div()
        .flex()
        .gap_2()
        .min_w_0()
        .child(
            div()
                .flex_none()
                .max_w(relative(max))
                .truncate()
                .when(row.unread, |d| d.font_weight(weight))
                .child(row.subject()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(c.muted_fg)
                .child(snippet_text(row, c)),
        )
}

/// Tide: avatar, sender and date, then subject and snippet. The selected row
/// is open to the right, where it meets the sheet.
fn two_line(row: &Row, c: &Colors) -> Div {
    let line1 = div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(row.unread, |d| d.font_weight(FontWeight::SEMIBOLD))
                .child(row.sender()),
        )
        .children(project(row, c))
        .children(draft(row, c))
        .children(star(row, c))
        .children(count(row, c))
        .child(date(row, c));
    let line2 = subject_and_snippet(row, 0.7, FontWeight::MEDIUM, c)
        .text_size(ui::rem(ui::TEXT_SM));
    div().pl(px(TIDE_MARGIN)).child(
        frame(row, c)
            .rounded_l(px(ui::RADIUS_LG))
            .border_r_0()
            .gap(px(10.))
            .px(px(TIDE_PAD))
            .child(avatar(row, c))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(line1)
                    .child(line2),
            ),
    )
}

/// Command: one line, with the unread dot at its start and the account's dot
/// before the date.
fn one_line(row: &Row, c: &Colors) -> Div {
    div().px(px(COMMAND_MARGIN)).child(
        frame(row, c)
            .rounded(px(ui::RADIUS_LG))
            .gap(px(12.))
            .px(px(COMMAND_PAD))
            .child(ui::dot(row.unread.then_some(c.accent), 7.))
            .child(
                div()
                    .w(ui::rem(168.))
                    .flex_none()
                    .truncate()
                    .when(row.unread, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(row.sender()),
            )
            .child(subject_and_snippet(row, 0.6, FontWeight::SEMIBOLD, c).flex_1())
            .children(project(row, c))
            .children(draft(row, c))
            .children(star(row, c))
            .children(count(row, c))
            .children(row.account.map(|color| ui::dot(Some(color), 6.)))
            .child(date(row, c)),
    )
}

/// The box of a row; the selected one has the colour of the sheet. In High
/// contrast that is the window's colour, so a line goes around it.
fn frame(row: &Row, c: &Colors) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .map(|d| match row.selected {
            true => d.bg(c.sheet),
            false => d.hover(|d| d.bg(c.hover)),
        })
        .when(c.sheet_is_window(), |d| {
            d.border_1()
                .border_color(if row.selected { c.line } else { transparent_black() })
        })
}

pub fn render(style: RowStyle, height: f32, row: &Row, cx: &App) -> Div {
    let c = colors(cx);
    match style {
        RowStyle::TwoLine => two_line(row, c),
        RowStyle::OneLine => one_line(row, c),
    }
    .h(ui::rem(height))
    .w_full()
    .debug_selector(|| format!("row-{}", row.id))
}
