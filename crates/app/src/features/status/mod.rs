//! What Tidemail does at the moment. The status line says the most important
//! part: a problem with its button, "Offline since 14:20", the first job, or
//! "Up to date". A click opens the rest: the Activity panel.

mod jobs;
mod panel;
mod track;
mod words;

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::{Account, SyncStatus};

use crate::{format, state::AppState, theme::colors, ui};

pub use jobs::{Download, Facts, Fix, Key};
pub use panel::ActivityPanel;
pub use track::Activity;

use jobs::{Group, Job};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tone {
    Calm,
    Busy,
    Bad,
}

/// What the status line says.
#[derive(Debug, PartialEq)]
struct Headline {
    tone: Tone,
    icon: &'static str,
    text: String,
    percent: Option<u8>,
    /// Number of other jobs.
    more: Option<String>,
    fix: Option<Fix>,
}

impl Headline {
    fn new(tone: Tone, icon: &'static str, text: impl Into<String>) -> Self {
        Self { tone, icon, text: text.into(), percent: None, more: None, fix: None }
    }
}

fn headline(jobs: &[Job], status: &SyncStatus, accounts: &[Account]) -> Headline {
    let problems = jobs.iter().take_while(|j| j.group == Group::NeedsYou).count();
    let bad = |text: String| Headline::new(Tone::Bad, "icons/tide-alert.svg", text);
    match (jobs, status.offline_since) {
        (_, _) if problems > 1 => bad(format!("{problems} things need you")),
        ([job, ..], _) if problems == 1 => {
            Headline { fix: job.fixes.first().cloned(), ..bad(job.title.clone()) }
        }
        (_, Some(at)) => Headline {
            more: (!jobs.is_empty()).then(|| jobs.len().to_string()),
            ..Headline::new(
                Tone::Calm,
                "icons/tide-info.svg",
                format!("Offline since {}", format::list_date(at)),
            )
        },
        ([job, others @ ..], None) => Headline {
            percent: job.percent,
            more: (!others.is_empty()).then(|| format!("+{}", others.len())),
            ..Headline::new(Tone::Busy, job.icon, job.title.clone())
        },
        ([], None) => {
            let mut on = accounts.iter().filter(|a| !a.signed_out).peekable();
            let synced = |a: &Account| {
                let sync = status.accounts.iter().find(|s| s.account_id == a.id);
                sync.is_some_and(|s| s.last_sync_at.is_some())
            };
            let calm = |icon, text: &str| Headline::new(Tone::Calm, icon, text);
            if accounts.is_empty() {
                calm("icons/tide-info.svg", "No account")
            } else if on.peek().is_none() {
                calm("icons/tide-info.svg", "Signed out")
            } else if on.all(synced) {
                calm("icons/tide-done.svg", "Up to date")
            } else {
                calm("icons/tide-info.svg", "Not synced yet")
            }
        }
    }
}

/// The button of a job. Its id says what it does: the job can change between
/// mouse down and up, and the click must not go to another one.
fn fix_button(fix: &Fix, state: &Entity<AppState>, cx: &App) -> Stateful<Div> {
    let id = ElementId::Name(format!("{fix:?}").into());
    let (fix, state) = (fix.clone(), state.clone());
    ui::text_button(id, fix.label(), colors(cx))
        .debug_selector(|| fix.label().into())
        .font_weight(FontWeight::SEMIBOLD)
        .on_click(move |_, _, cx| state.update(cx, |s, cx| s.run_fix(fix.clone(), cx)))
}

/// The status line. It fills its box; a click opens Activity and closes it.
pub fn line(state: &Entity<AppState>, cx: &App) -> impl IntoElement {
    let c = colors(cx);
    let s = state.read(cx);
    let h = headline(&s.activity.jobs, &s.status, &s.accounts);
    let (color, icon) = match h.tone {
        Tone::Calm => (c.muted_fg, c.muted_fg),
        Tone::Busy => (c.fg, c.accent),
        Tone::Bad => (c.danger, c.danger),
    };
    let (open, toggle) = (s.activity_open, state.clone());
    div()
        .size_full()
        .flex()
        .items_center()
        .text_size(ui::rem(ui::TEXT_SM))
        .child(
            div()
                .id("status-line")
                .debug_selector(|| "status-line".into())
                .flex_1()
                .min_w_0()
                .h_full()
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(ui::RADIUS))
                .cursor_pointer()
                .map(|d| match open {
                    true => d.bg(c.nav_selected),
                    // The tooltip would cover the panel.
                    false => d.hover(|d| d.bg(c.hover)).tooltip(|window, cx| {
                        Tooltip::new("Activity  Ctrl+J").build(window, cx)
                    }),
                })
                .text_color(color)
                .child(div().flex_none().child(ui::icon(h.icon, 16., icon)))
                .child(div().flex_1().min_w_0().truncate().child(h.text))
                .when_some(h.percent, |d, p| d.child(div().flex_none().child(format!("{p} %"))))
                .when_some(h.more, |d, more| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(ui::rem(ui::TEXT_XS))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.muted_fg)
                            .child(more),
                    )
                })
                // The focus stays in the compose field.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |_, _, cx| toggle.update(cx, |s, cx| s.toggle_activity(cx))),
        )
        .when_some(h.fix, |d, fix| d.child(fix_button(&fix, state, cx).h_full().px_2()))
}

#[cfg(test)]
mod tests {
    use tidemail_db::types::{Account, AccountSyncState, ActionKind, SyncStatus};

    use super::{
        headline,
        jobs::{self, tests::*, Facts, Fix, Peaks},
        Headline, Tone,
    };
    use crate::format;

    fn head(status: &SyncStatus) -> Headline {
        let accounts = accounts();
        let f = Facts { status, accounts: &accounts, labels: &[], downloads: &[] };
        headline(&jobs::list(f, &mut Peaks::default(), None, NOW), status, &accounts)
    }

    fn text(status: &SyncStatus) -> (Tone, String) {
        let h = head(status);
        (h.tone, h.text)
    }

    #[test]
    fn it_names_the_first_job_and_counts_the_others() {
        let mut s = calm();
        s.sends = vec![message(NOW)];
        s.sends[0].percent = Some(40);
        let sending = head(&s);
        assert_eq!((sending.tone, sending.text.as_str()), (Tone::Busy, "Sending"));
        assert_eq!((sending.percent, sending.more), (Some(40), None));
        s.actions = vec![action(ActionKind::Trash, 3), action(ActionKind::Archive, 2)];
        assert_eq!(head(&s).more, Some("+2".into()));
    }

    #[test]
    fn a_problem_comes_first_with_its_button() {
        let mut s = calm();
        s.sends = vec![message(NOW)];
        s.accounts[0].state = AccountSyncState::AuthError;
        let one = head(&s);
        assert_eq!((one.tone, one.text.as_str()), (Tone::Bad, "Personal: sign in again"));
        assert_eq!((one.fix, one.more), (Some(Fix::SignIn), None));
        s.accounts[1].state = AccountSyncState::AuthError;
        let two = head(&s);
        assert_eq!((two.text.as_str(), two.fix), ("2 things need you", None));
    }

    #[test]
    fn offline_says_since_when_and_how_much_waits() {
        let mut s = offline();
        let since = format::list_date(s.offline_since.unwrap());
        assert_eq!(text(&s), (Tone::Calm, format!("Offline since {since}")));
        assert_eq!(head(&s).more, None);
        s.actions = vec![action(ActionKind::Trash, 3)];
        assert_eq!(head(&s).more, Some("1".into()));
    }

    #[test]
    fn calm_says_that_all_is_here() {
        assert_eq!(text(&calm()), (Tone::Calm, "Up to date".into()));
        let mut new = calm();
        new.accounts[1].last_sync_at = None;
        assert_eq!(text(&new), (Tone::Calm, "Not synced yet".into()));
        let text = |accounts: &[Account]| headline(&[], &calm(), accounts).text;
        let mut accounts = accounts();
        // What a signed-out account has does not count.
        accounts[1].signed_out = true;
        assert_eq!(text(&accounts), "Up to date");
        accounts[0].signed_out = true;
        assert_eq!(text(&accounts), "Signed out");
        assert_eq!(text(&[]), "No account");
    }
}
