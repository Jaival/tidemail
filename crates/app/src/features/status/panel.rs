//! The Activity panel over the status line: what needs the user, what runs or
//! waits, what was just done, and the accounts. It does not take the focus:
//! the keys of the list work while it is open.

use std::{f32::consts::TAU, time::Duration};

use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::{Account, AccountSync, AccountSyncState};

use super::{
    fix_button,
    jobs::{self, Group, Job},
    words,
};
use crate::{
    format::{self, plural, until},
    motion,
    preset::ReaderPlacement,
    state::{AppState, StateEvent},
    theme::{colors, Colors},
    ui,
};

/// In px at 100 %.
const WIDTH: f32 = 392.0;
const MAX_HEIGHT: f32 = 616.0;
/// Of the title bar and of Command's hint bar.
const TITLE_BAR: f32 = 34.0;
const HINT_BAR: f32 = 30.0;
/// From the panel to what is around it, in px.
const GAP: f32 = 10.0;
/// The status line of the sidebar with its margins, in px at 100 %.
const SIDEBAR_FOOT: f32 = 36.0;

pub struct ActivityPanel {
    state: Entity<AppState>,
    /// The account that shows its details.
    account: Option<i64>,
    _subscription: Subscription,
}

impl ActivityPanel {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&state, |_, _, event, cx| {
            let draws = matches!(
                event,
                StateEvent::ActivityChanged
                    | StateEvent::StatusChanged
                    | StateEvent::AccountsChanged
                    | StateEvent::SettingsChanged
            );
            if draws {
                cx.notify();
            }
        });
        // "Synced 12 s ago", "In 8 s".
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        })
        .detach();
        Self { state, account: None, _subscription: subscription }
    }

    fn header(&self, offline: bool, c: &Colors, cx: &Context<Self>) -> Div {
        let sync = if offline { "Try now" } else { "Sync now" };
        div()
            .flex_none()
            .h(ui::rem(48.))
            .pl(px(18.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .text_size(ui::rem(ui::TEXT_LG))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Activity"),
            )
            .child(
                ui::text_button("activity-sync", sync, c)
                    .h(ui::rem(28.))
                    .px_2()
                    .text_size(ui::rem(ui::TEXT_SM))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(c.muted_fg)
                    .child(ui::key("F5", c))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.sync_now(None, cx))
                    })),
            )
            .child(
                ui::small_icon_button("activity-close", "icons/tide-close.svg", 28., 14., c)
                    .debug_selector(|| "activity-close".into())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |s, cx| s.close_activity(cx));
                    })),
            )
    }

    fn job(&self, job: &Job, c: &Colors, cx: &App) -> Stateful<Div> {
        let bad = job.group == Group::NeedsYou;
        // The main one stands at the end.
        let fixes = job.fixes.iter().enumerate().rev().map(|(n, fix)| {
            fix_button(fix, &self.state, cx)
                .h(ui::rem(26.))
                .px_2()
                .text_size(ui::rem(ui::TEXT_SM))
                .when(n > 0, |d| d.text_color(c.muted_fg).font_weight(FontWeight::MEDIUM))
        });
        let words = div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .when(!bad, |d| d.truncate())
                    .font_weight(FontWeight::MEDIUM)
                    .child(job.title.clone()),
            )
            .child(
                div()
                    .when(!bad, |d| d.truncate())
                    .text_size(ui::rem(ui::TEXT_SM))
                    .text_color(c.muted_fg)
                    .child(job.detail.clone()),
            );
        let percent = job.percent.map(|p| {
            div()
                .flex_none()
                .text_size(ui::rem(ui::TEXT_SM))
                .text_color(c.muted_fg)
                .child(format!("{p} %"))
        });
        // By its key: the list can change between mouse down and up.
        div()
            .id(ElementId::Name(format!("{:?}", job.key).into()))
            .flex()
            .gap(px(12.))
            .px(px(18.))
            .py(px(7.))
            .min_h(ui::rem(46.))
            .child(
                div()
                    .flex_none()
                    .mt(px(2.))
                    .child(ui::icon(job.icon, 16., if bad { c.danger } else { c.muted_fg })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(words)
                            .children(percent)
                            // The words of the buttons end where the percentages do.
                            .when(!job.fixes.is_empty(), |d| {
                                d.child(div().flex_none().flex().mr_neg_2().children(fixes))
                            }),
                    )
                    .when(job.group == Group::Now, |d| d.child(meter(job, c))),
            )
    }

    fn account(
        &self,
        a: &Account,
        sync: Option<&AccountSync>,
        now: i64,
        c: &Colors,
        cx: &Context<Self>,
    ) -> Div {
        let id = a.id;
        let open = self.account == Some(id);
        let (text, bad) = account_text(a, sync, now);
        let chevron = match open {
            true => "icons/tide-chevron-down.svg",
            false => "icons/tide-chevron-right.svg",
        };
        let head = div()
            .id(("activity-account", id as usize))
            .debug_selector(|| format!("activity-account-{id}"))
            .h(ui::rem(30.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(ui::RADIUS))
            .cursor_pointer()
            .hover(|d| d.bg(c.hover))
            // As wide as the icon of a job: the words stand below each other.
            .child(
                div()
                    .flex_none()
                    .w(ui::rem(16.))
                    .flex()
                    .justify_center()
                    .child(ui::dot(Some(format::parse_color(&a.color)), 8.)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(a.display_name.clone().unwrap_or_else(|| a.email.clone())),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(c.muted_fg)
                    .when(bad, |d| d.text_color(c.danger).font_weight(FontWeight::MEDIUM))
                    .child(text),
            )
            .child(ui::icon(chevron, 12., c.muted_fg))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.account = (!open).then_some(id);
                cx.notify();
            }));
        div().child(head).when(open, |d| {
            let sign_in = self.state.read(cx).needs_sign_in(a);
            let button = ui::text_button("activity-account-sync", if sign_in { "Sign in" } else { "Sync now" }, c)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |s, cx| match sign_in {
                        true => s.add_account(cx),
                        false => s.sync_now(Some(id), cx),
                    })
                }));
            let rows = account_details(a, sync, now).into_iter().map(|(label, value)| {
                div()
                    .flex()
                    .child(div().flex_none().w(ui::rem(112.)).text_color(c.muted_fg).child(label))
                    .child(div().flex_1().min_w_0().child(value))
            });
            let details = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .children(rows)
                // The word lines up with the text above it.
                .child(div().flex().ml(px(-4.)).child(button));
            d.child(
                div()
                    .px(px(10.))
                    .pt(px(2.))
                    .pb(px(8.))
                    .flex()
                    .gap(px(12.))
                    .child(div().flex_none().w(ui::rem(16.)))
                    .child(details),
            )
        })
    }
}

/// What an account does, for the end of its row; `true`: it is a problem.
fn account_text(a: &Account, sync: Option<&AccountSync>, now: i64) -> (String, bool) {
    if a.signed_out {
        return ("Signed out".into(), false);
    }
    let Some(s) = sync else {
        return ("Not synced yet".into(), false);
    };
    if let Some(age) = jobs::late(s, now) {
        return (format!("Not synced for {age}"), true);
    }
    let text = match (s.state, s.backfill, s.last_sync_at) {
        (AccountSyncState::AuthError, ..) => return ("Sign in again".into(), true),
        (AccountSyncState::Offline, ..) => "Offline".into(),
        (_, Some(b), _) if b.older => format!("Older mail, {} %", b.percent),
        (_, Some(b), _) => format!("First sync, {} %", b.percent),
        (AccountSyncState::Syncing, ..) => "Getting mail".into(),
        (_, _, None) => "Not synced yet".into(),
        (_, _, Some(at)) if now - at < 5_000 => "Synced just now".into(),
        (_, _, Some(at)) => format!("Synced {} ago", format::age(now - at)),
    };
    (text, false)
}

/// The details of an account: label and value.
fn account_details(
    a: &Account,
    sync: Option<&AccountSync>,
    now: i64,
) -> Vec<(&'static str, String)> {
    let Some(s) = sync.filter(|_| !a.signed_out) else {
        return Vec::new();
    };
    let next = match s.next_check_at {
        _ if s.state == AccountSyncState::AuthError => "After you sign in".into(),
        Some(at) if at > now => format!("In {}", until(at, now)),
        _ => "Now".into(),
    };
    let mail = match s.sync_from {
        None => "All".to_owned(),
        Some(from) => format!("Since {}", format::long_date(from)),
    };
    let text = match s.bodies_left {
        0 => "Complete".into(),
        n => format!("{} left", plural(n as usize, "message")),
    };
    let mut rows = vec![("Next check", next), ("Mail on this PC", mail), ("Message text", text)];
    if let Some(e) = &s.last_error {
        let ago = format::age(now - e.at);
        rows.push(("Last error", format!("{} ({ago} ago)", words::reason(&e.text))));
    }
    rows
}

/// How far a job is, as a wave. Without a percentage only mail that comes in
/// has one, and the rest keeps its place free. In high contrast each is a bar:
/// full for new mail, of which nobody knows how much there is.
fn meter(job: &Job, c: &Colors) -> Div {
    let part = job.percent.map(|p| f32::from(p) / 100.);
    // Each has its line in the middle of the same place: no row changes its
    // height when a percentage comes. The wave is higher than the rest of it.
    let place = div().h(ui::rem(9.));
    if (job.water || part.is_some()) && !c.sheet_is_window() {
        let (rest, done) = (c.fg.opacity(0.2), c.accent);
        let line = div().h(ui::rem(7.5));
        let wave = motion::flow(line, move |d, seconds| d.child(wave(part, seconds, rest, done)));
        return place.pt(ui::rem(3.75)).child(wave);
    }
    let bar = div()
        .h(ui::rem(3.))
        .rounded(px(2.))
        .overflow_hidden()
        .when_some(part.or(job.water.then_some(1.)), |d, part| {
            d.bg(c.nav_selected)
                .child(div().h_full().w(relative(part)).rounded(px(2.)).bg(c.accent))
        });
    place.pt(ui::rem(6.)).child(bar)
}

/// The line of a job after `seconds`: waves in `done`, and straight in `rest`
/// beside them. With a percentage the end has a dot. Sizes as in Material 3
/// Expressive, for a height of 10.
fn wave(part: Option<f32>, seconds: f32, rest: Hsla, done: Hsla) -> impl IntoElement {
    canvas(
        move |_, window, cx| motion::wave(part, seconds, window, cx),
        move |b, wave, window, _| {
            let (width, unit) = (f32::from(b.size.width), f32::from(b.size.height) / 10.);
            let (line, gap, middle) = (4. * unit, 4. * unit, 5. * unit);
            let length = if part.is_some() { 40. } else { 20. } * unit;
            // The ends are round: the line starts and stops half its height
            // before those of its place.
            let (first, last) = (line / 2., width - line / 2.);
            let at = |x: f32| {
                let up = 3. * unit * wave.height * ((x / length + wave.phase) * TAU).sin();
                b.origin + point(px(x), px(middle - up))
            };
            let round = |from: Point<Pixels>, length: f32, color, window: &mut Window| {
                let half = px(line / 2.);
                let bounds = Bounds::new(from - point(half, half), size(px(length + line), px(line)));
                window.paint_quad(fill(bounds, color).corner_radii(half));
            };
            let straight = |from: f32, to: f32, window: &mut Window| {
                if to > from {
                    round(b.origin + point(px(from), px(middle)), to - from, rest, window);
                }
            };
            let mut from = first;
            for (start, end) in &wave.pieces {
                let [start, end] = [start, end].map(|x| (x * width).clamp(first, last));
                // It is still at the left end, or already at the right one.
                if end - start < 0.5 {
                    continue;
                }
                straight(from, start - gap - line, window);
                let steps = (end - start).ceil();
                let mut path = PathBuilder::stroke(px(line));
                path.move_to(at(start));
                for n in 1..=steps as usize {
                    path.line_to(at(start + (end - start) * n as f32 / steps));
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, done);
                }
                round(at(start), 0., done, window);
                round(at(end), 0., done, window);
                from = end + gap + line;
            }
            straight(from, last, window);
            if part.is_some() && from <= last {
                round(b.origin + point(px(last), px(middle)), 0., done, window);
            }
        },
    )
    .size_full()
}

fn heading(text: &'static str, c: &Colors) -> Div {
    div()
        .px(px(18.))
        .pt(px(10.))
        .pb(px(3.))
        .text_size(ui::rem(ui::TEXT_XS))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c.muted_fg)
        .child(text)
}

impl Render for ActivityPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *colors(cx);
        let now = tidemail_db::now_ms();
        let s = self.state.read(cx);
        let spec = s.spec();
        let scale = s.settings.text_scale();
        let view = window.viewport_size();
        let command = spec.reader == ReaderPlacement::Replace;
        // Below the layer, and from its bottom to the panel. The status line
        // of Command stays free: it closes Activity too, and the toasts are
        // beside it.
        let (below, foot) = if command { (HINT_BAR, 0.) } else { (0., SIDEBAR_FOOT) };
        let max_height = (f32::from(view.height) - (TITLE_BAR + below + foot) * scale - 2. * GAP)
            .min(MAX_HEIGHT * scale);
        // In Tide not over the reader: its webview lies above everything.
        let room = match command {
            true => view.width.into(),
            false => spec.nav_width * scale + spec.list_width_in(view.width.into(), scale),
        };
        let offline = s.status.offline_since.is_some();
        let mut jobs = Vec::new();
        for group in s.activity.jobs.chunk_by(|a, b| a.group == b.group) {
            let title = match group[0].group {
                Group::NeedsYou => "Needs you",
                Group::Now => "Now",
                Group::Waiting if offline => "Waiting for the network",
                Group::Waiting => "Waiting",
            };
            // The first one stands right below the header.
            let title = heading(title, &c).when(jobs.is_empty(), |d| d.pt_0());
            jobs.push(title.into_any_element());
            jobs.extend(group.iter().map(|j| self.job(j, &c, cx).into_any_element()));
        }
        let done = s.activity.done.iter().map(|d| {
            div()
                .h(ui::rem(28.))
                .px(px(18.))
                .flex()
                .items_center()
                .gap(px(12.))
                .text_size(ui::rem(ui::TEXT_SM))
                .text_color(c.muted_fg)
                .child(ui::icon(d.icon, 16., c.muted_fg))
                .child(div().flex_1().min_w_0().truncate().child(d.text.clone()))
                .child(
                    div()
                        .flex_none()
                        .text_size(ui::rem(ui::TEXT_XS))
                        .child(format::list_date(d.at)),
                )
        });
        let mut accounts: Vec<_> = s
            .accounts
            .iter()
            .map(|a| (a, s.status.accounts.iter().find(|s| s.account_id == a.id)))
            .collect();
        accounts.sort_by_key(|(a, sync)| !account_text(a, *sync, now).1);
        let accounts: Vec<Div> =
            accounts.into_iter().map(|(a, sync)| self.account(a, sync, now, &c, cx)).collect();
        let panel = ui::panel("activity", &c)
            .debug_selector(|| "activity".into())
            .absolute()
            .bottom(px(foot * scale + GAP))
            .map(|d| if command { d.right(px(12.)) } else { d.left(px(GAP)) })
            .w(ui::rem(WIDTH))
            .max_w(px(room - 2. * GAP))
            .max_h(px(max_height))
            .rounded(px(14.))
            .child(self.header(offline, &c, cx))
            .child(
                div()
                    .id("activity-jobs")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pb(px(6.))
                    .when(jobs.is_empty(), |d| {
                        d.child(
                            div()
                                .px(px(18.))
                                .pt(px(2.))
                                .pb(px(12.))
                                .text_size(ui::rem(ui::TEXT_SM))
                                .text_color(c.muted_fg)
                                .child(
                                    "Nothing is running. Mail that you send, move or delete \
                                     shows here until Gmail has it.",
                                ),
                        )
                    })
                    .children(jobs)
                    .when(!s.activity.done.is_empty(), |d| {
                        d.child(heading("Just done", &c)).children(done)
                    }),
            )
            .when(!accounts.is_empty(), |d| {
                d.child(
                    div()
                        .id("activity-accounts")
                        .flex_none()
                        .max_h(px(max_height / 2.))
                        .overflow_y_scroll()
                        .px(px(8.))
                        .pt(px(6.))
                        .pb(px(8.))
                        .border_t_1()
                        .border_color(c.line)
                        .text_size(ui::rem(ui::TEXT_SM))
                        .children(accounts),
                )
            });
        div()
            .id("activity-layer")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom(ui::rem(below))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    // The focus stays where it is.
                    cx.stop_propagation();
                    this.state.update(cx, |s, cx| s.close_activity(cx));
                }),
            )
            .child(motion::panel_in(panel))
    }
}

#[cfg(test)]
mod tests {
    use tidemail_db::types::{AccountSync, AccountSyncState, Backfill, SyncError};

    use super::{account_details, account_text};
    use crate::features::status::jobs::tests::{accounts, synced, NOW};

    #[test]
    fn an_account_says_what_it_does() {
        let mut a = accounts().remove(0);
        let text = |s: &AccountSync| account_text(&accounts()[0], Some(s), NOW);
        assert_eq!(text(&synced(1)), ("Synced 5 s ago".into(), false));
        let mut s = AccountSync { last_sync_at: Some(NOW - 4_999), ..synced(1) };
        assert_eq!(text(&s).0, "Synced just now");
        s.state = AccountSyncState::Syncing;
        assert_eq!(text(&s).0, "Getting mail");
        s.backfill = Some(Backfill { percent: 61, older: false });
        assert_eq!(text(&s).0, "First sync, 61 %");
        s.state = AccountSyncState::AuthError;
        assert_eq!(text(&s), ("Sign in again".into(), true));
        let failing_since = Some(NOW - 3 * 3_600_000);
        s = AccountSync { failing_since, last_sync_at: failing_since, ..synced(1) };
        assert_eq!(text(&s), ("Not synced for 3 h".into(), true));
        a.signed_out = true;
        assert_eq!(account_text(&a, Some(&s), NOW), ("Signed out".into(), false));
        assert_eq!(account_details(&a, Some(&s), NOW), []);
    }

    #[test]
    fn the_details_say_what_is_left_and_what_failed() {
        let a = accounts().remove(0);
        let mut s = AccountSync { next_check_at: Some(NOW + 1_500), ..synced(1) };
        let values = |s: &AccountSync| {
            account_details(&a, Some(s), NOW).into_iter().map(|(_, v)| v).collect::<Vec<_>>()
        };
        assert_eq!(values(&s), ["In 2 s", "All", "Complete"]);
        s.next_check_at = Some(NOW - 1);
        s.bodies_left = 4_812;
        s.last_error = Some(SyncError { text: "No connection to Gmail".into(), at: NOW - 300_000 });
        assert_eq!(
            values(&s),
            ["Now", "All", "4,812 messages left", "No connection to Gmail (5 min ago)"]
        );
        s.state = AccountSyncState::AuthError;
        assert_eq!(values(&s)[0], "After you sign in");
    }
}
