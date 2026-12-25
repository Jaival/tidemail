//! Status area: "Synced 12 s ago", "Offline", "3 actions pending",
//! "Sending 1 message", "1 message not sent" with Retry / Edit, and
//! "1 action failed" with Retry / Dismiss. The shell repaints it every few
//! seconds so the age stays current.

mod details;

use std::time::Duration;

use gpui_kit::{prelude::FluentBuilder, *};
use tidemail_db::types::{AccountSyncState, SyncStatus};

use crate::{
    format,
    state::{AppState, Overlay},
    theme::colors,
    ui,
};

pub use details::SyncDetails;

/// How often the shell repaints for the "Synced N s ago" text.
pub const TICK: Duration = Duration::from_secs(5);
/// The same while a message waits to be sent ("in 8 s").
pub const SEND_TICK: Duration = Duration::from_secs(1);

/// Fewer actions or message texts than this are done before a bar helps.
const MIN_BAR: u32 = 10;

/// Most work seen since there was none, to turn "N left" into a percentage.
#[derive(Clone, Copy, Default)]
pub struct Peaks {
    actions: u32,
    bodies: u32,
}

fn bodies_left(s: &SyncStatus) -> u32 {
    s.accounts.iter().map(|a| a.bodies_left).sum()
}

fn actions_left(s: &SyncStatus) -> u32 {
    s.actions.iter().map(|a| a.threads).sum()
}

impl Peaks {
    pub fn update(&mut self, s: &SyncStatus) {
        let peak = |before: u32, left: u32| if left == 0 { 0 } else { before.max(left) };
        self.actions = peak(self.actions, actions_left(s));
        self.bodies = peak(self.bodies, bodies_left(s));
    }
}

/// `None` when there is too little work for a bar.
fn percent(peak: u32, left: u32) -> Option<u8> {
    (peak >= MIN_BAR).then(|| (u64::from(peak.saturating_sub(left)) * 100 / u64::from(peak)) as u8)
}

fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// The status sentence, and the progress for the bar. `now_ms` is the current
/// time in epoch ms.
fn describe(s: &SyncStatus, peaks: &Peaks, now_ms: i64) -> (String, Option<u8>) {
    let bodies = percent(peaks.bodies, bodies_left(s));
    let actions = actions_left(s) as usize;
    let offline = s.sends.iter().filter(|send| send.retrying).count();
    let any = |state| s.accounts.iter().any(|a| a.state == state);
    let text = if !s.failed_sends.is_empty() {
        format!("{} not sent", plural(s.failed_sends.len(), "message"))
    } else if !s.failed_actions.is_empty() {
        format!("{} failed", plural(s.failed_actions.len(), "action"))
    } else if any(AccountSyncState::AuthError) {
        match (s.sends.len(), actions) {
            (0, 0) => "Sign-in needed".into(),
            (0, n) => format!("Sign-in needed · {} waiting", plural(n, "action")),
            (n, _) => format!("Sign-in needed · {} waiting", plural(n, "message")),
        }
    } else if offline > 0 {
        format!("{} queued (offline)", plural(offline, "message"))
    } else if let Some(next) = s.sends.first() {
        let sending = format!("Sending {}", plural(s.sends.len(), "message"));
        return match s.sends.iter().find_map(|send| send.percent) {
            Some(p) => (format!("{sending} · {p} %"), Some(p)),
            None if next.due > now_ms => {
                (format!("{sending} in {}", format::age(next.due - now_ms)), None)
            }
            None => (sending, None),
        };
    } else if actions > 0 {
        return (
            format!("{} pending", plural(actions, "action")),
            percent(peaks.actions, actions_left(s)),
        );
    } else if any(AccountSyncState::Offline) {
        "Offline".into()
    } else if let Some(b) = s
        .accounts
        .iter()
        .filter_map(|a| a.backfill)
        .min_by_key(|b| b.percent)
    {
        // The account furthest behind.
        let what = if b.older { "Downloading older mail" } else { "First sync" };
        return (format!("{what} {} % · needs internet", b.percent), Some(b.percent));
    } else if let Some(p) = bodies {
        return (format!("Downloading message text {p} %"), bodies);
    } else if any(AccountSyncState::Syncing) {
        "Syncing…".into()
    } else {
        match s.accounts.iter().filter_map(|a| a.last_sync_at).max() {
            Some(at) if now_ms - at < 5_000 => "Synced just now".into(),
            Some(at) => format!("Synced {} ago", format::age(now_ms - at)),
            None => "Not synced yet".into(),
        }
    };
    (text, None)
}

#[derive(Clone, Copy)]
enum Fix {
    RetryActions,
    DismissActions,
    RetrySends,
    /// Open the first failed message in compose (it leaves the queue).
    EditSend,
    /// Google sign-in in the browser.
    SignIn,
}

/// One status line with a progress bar under it; a click on the text opens the
/// Sync details. With failed sends it shows Retry and Edit; with failed
/// actions Retry and Dismiss; else Sign in when Google refused a token. Retry
/// and Dismiss call the engine for every failed item (the engine reports the
/// new status).
pub fn line(state: &Entity<AppState>, cx: &App) -> impl IntoElement {
    let c = colors(cx);
    let st = state.read(cx);
    let s = &st.status;
    let sends: Vec<i64> = s.failed_sends.iter().map(|f| f.id).collect();
    let actions: Vec<i64> = s.failed_actions.iter().map(|f| f.id).collect();
    let engine = st.engine.clone();
    let button = |id: &'static str, label: &'static str, fix: Fix| {
        let (engine, state) = (engine.clone(), state.clone());
        let ids = match fix {
            Fix::RetrySends | Fix::EditSend => sends.clone(),
            Fix::RetryActions | Fix::DismissActions => actions.clone(),
            Fix::SignIn => Vec::new(),
        };
        ui::text_button(id, label, c)
            // Not stronger than the status text beside it.
            .font_weight(FontWeight::NORMAL)
            .on_click(move |_, _, cx| {
                if let (Fix::EditSend, Some(&id)) = (fix, ids.first()) {
                    state.update(cx, |s, cx| s.take_back_send(id, cx));
                    return;
                }
                if let Fix::SignIn = fix {
                    state.update(cx, |s, cx| s.add_account(cx));
                    return;
                }
                let (engine, ids) = (engine.clone(), ids.clone());
                cx.background_spawn(async move {
                    for id in ids {
                        let result = match fix {
                            Fix::RetryActions => engine.retry_failed(id),
                            Fix::DismissActions => engine.dismiss_failed(id),
                            Fix::RetrySends => engine.retry_send(id),
                            Fix::EditSend | Fix::SignIn => Ok(()),
                        };
                        if let Err(e) = result {
                            eprintln!("tidemail: retry {id}: {e}");
                        }
                    }
                })
                .detach();
            })
    };
    let (text, percent) = describe(s, &st.status_peaks, tidemail_db::now_ms());
    let failed = !sends.is_empty() || !actions.is_empty();
    let refused = s.accounts.iter().any(|a| a.state == AccountSyncState::AuthError);
    let line = div()
        .flex()
        // The sidebar is narrow: the buttons go under a long text.
        .flex_wrap()
        .items_center()
        .gap_1()
        .text_size(ui::rem(ui::TEXT_XS))
        .text_color(if failed { c.danger } else { c.muted_fg })
        .child(
            div()
                .id("status-text")
                .cursor_pointer()
                .hover(|d| d.text_color(c.fg))
                .child(text)
                .on_click({
                    let state = state.clone();
                    move |_, _, cx| {
                        state.update(cx, |s, cx| s.push_overlay(Overlay::SyncDetails, cx))
                    }
                }),
        )
        .map(|d| match (sends.is_empty(), actions.is_empty()) {
            (false, _) => d
                .child(button("status-retry", "Retry", Fix::RetrySends))
                .child(button("status-edit", "Edit", Fix::EditSend)),
            (true, false) => d
                .child(button("status-retry", "Retry", Fix::RetryActions))
                .child(button("status-dismiss", "Dismiss", Fix::DismissActions)),
            (true, true) if refused => d.child(button("status-sign-in", "Sign in", Fix::SignIn)),
            (true, true) => d,
        });
    // The bar keeps its place when there is nothing to show, so the text does
    // not jump.
    div().flex().flex_col().gap(px(3.)).child(line).child(
        div()
            .h(px(3.))
            .w_full()
            .rounded(px(1.5))
            .overflow_hidden()
            .when_some(percent, |d, p| {
                d.bg(c.line).child(
                    div()
                        .h_full()
                        .w(relative(f32::from(p) / 100.))
                        .rounded(px(1.5))
                        .bg(c.accent),
                )
            }),
    )
}

#[cfg(test)]
mod tests {
    use tidemail_db::types::{
        AccountSync, AccountSyncState, ActionKind, Backfill, FailedAction, RunningAction,
        RunningSend, SyncStatus,
    };

    use super::{describe, Peaks};

    fn text(s: &SyncStatus, now_ms: i64) -> String {
        describe(s, &Peaks::default(), now_ms).0
    }

    #[test]
    fn a_send_counts_down_then_shows_its_upload() {
        let mut s = status(vec![], 0, 0);
        s.sends = vec![send(false)];
        let line = |s: &SyncStatus, now| describe(s, &Peaks::default(), now);
        assert_eq!(line(&s, 2_500), ("Sending 1 message in 8 s".into(), None));
        assert_eq!(line(&s, 10_000), ("Sending 1 message".into(), None));
        s.sends[0].percent = Some(40);
        assert_eq!(line(&s, 10_000), ("Sending 1 message · 40 %".into(), Some(40)));
    }

    #[test]
    fn work_left_becomes_a_percentage_of_the_most_seen() {
        let mut peaks = Peaks::default();
        let mut line = |pending, bodies| {
            let mut a = account(AccountSyncState::Idle, Some(0));
            a.bodies_left = bodies;
            let s = status(vec![a], pending, 0);
            peaks.update(&s);
            describe(&s, &peaks, 12_000)
        };
        assert_eq!(line(40, 0), ("40 actions pending".into(), Some(0)));
        assert_eq!(line(10, 0), ("10 actions pending".into(), Some(75)));
        assert_eq!(line(0, 200), ("Downloading message text 0 %".into(), Some(0)));
        assert_eq!(line(0, 50), ("Downloading message text 75 %".into(), Some(75)));
        assert_eq!(line(0, 0), ("Synced 12 s ago".into(), None));
        // Too little for a bar.
        assert_eq!(line(3, 0), ("3 actions pending".into(), None));
        assert_eq!(line(0, 3), ("Synced 12 s ago".into(), None));
    }

    fn account(state: AccountSyncState, at: Option<i64>) -> AccountSync {
        AccountSync {
            account_id: 1,
            state,
            last_sync_at: at,
            ..Default::default()
        }
    }

    fn send(retrying: bool) -> RunningSend {
        RunningSend {
            id: 1,
            account_id: 1,
            subject: "Hi".into(),
            to: "Ann".into(),
            due: 10_000,
            retrying,
            can_undo: true,
            percent: None,
        }
    }

    fn actions(threads: u32) -> Vec<RunningAction> {
        let action = RunningAction {
            created_at: 1,
            kind: ActionKind::Archive,
            account_id: Some(1),
            threads,
            subject: "Hi".into(),
            due: 0,
            retrying: false,
            undo_ids: vec![],
        };
        if threads == 0 { vec![] } else { vec![action] }
    }

    fn status(accounts: Vec<AccountSync>, pending: u32, failed: usize) -> SyncStatus {
        SyncStatus {
            accounts,
            actions: actions(pending),
            failed_actions: (0..failed)
                .map(|i| FailedAction {
                    id: i as i64,
                    created_at: 1,
                    account_id: 1,
                    thread_id: 1,
                    subject: "Hi".into(),
                    kind: ActionKind::Archive,
                    error: "x".into(),
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn sends_come_before_actions() {
        let off = account(AccountSyncState::Offline, Some(1));
        let mut s = status(vec![off], 2, 1);
        s.sends = vec![send(false)];
        assert_eq!(text(&s, 9), "1 action failed");
        s.failed_actions.clear();
        assert_eq!(text(&s, 10_000), "Sending 1 message");
        s.sends = vec![send(true)];
        assert_eq!(text(&s, 9), "1 message queued (offline)");
        s.failed_sends.push(tidemail_db::types::FailedSend {
            id: 1,
            subject: "Hi".into(),
            error: "x".into(),
            maybe_sent: false,
        });
        assert_eq!(text(&s, 9), "1 message not sent");
    }

    #[test]
    fn refused_sign_in_comes_before_the_queue() {
        let refused = account(AccountSyncState::AuthError, Some(1));
        let mut s = status(vec![refused], 0, 0);
        assert_eq!(text(&s, 9), "Sign-in needed");
        s.actions = actions(2);
        assert_eq!(text(&s, 9), "Sign-in needed · 2 actions waiting");
        s.sends = vec![send(true)];
        assert_eq!(text(&s, 9), "Sign-in needed · 1 message waiting");
        s.failed_actions = status(vec![], 0, 1).failed_actions;
        assert_eq!(text(&s, 9), "1 action failed");
    }

    #[test]
    fn synced_age() {
        let s = status(vec![account(AccountSyncState::Idle, Some(100_000))], 0, 0);
        assert_eq!(text(&s, 102_000), "Synced just now");
        assert_eq!(text(&s, 112_000), "Synced 12 s ago");
        assert_eq!(text(&s, 100_000 + 5 * 60_000), "Synced 5 min ago");
    }

    #[test]
    fn newest_account_counts() {
        let s = status(
            vec![
                account(AccountSyncState::Idle, Some(10_000)),
                account(AccountSyncState::Idle, Some(50_000)),
            ],
            0,
            0,
        );
        assert_eq!(text(&s, 60_000), "Synced 10 s ago");
    }

    #[test]
    fn priority_failed_pending_offline() {
        let off = account(AccountSyncState::Offline, Some(1));
        assert_eq!(text(&status(vec![off.clone()], 0, 0), 9), "Offline");
        assert_eq!(
            text(&status(vec![off.clone()], 3, 0), 9),
            "3 actions pending"
        );
        assert_eq!(
            text(&status(vec![off.clone()], 1, 0), 9),
            "1 action pending"
        );
        assert_eq!(text(&status(vec![off.clone()], 3, 1), 9), "1 action failed");
        assert_eq!(text(&status(vec![off], 0, 2), 9), "2 actions failed");
    }

    #[test]
    fn backfill_shows_the_account_furthest_behind() {
        let mut a = account(AccountSyncState::Syncing, None);
        a.backfill = Some(Backfill {
            percent: 40,
            older: false,
        });
        let mut b = account(AccountSyncState::Idle, Some(1));
        b.backfill = Some(Backfill {
            percent: 10,
            older: false,
        });
        let s = status(vec![a.clone(), b.clone()], 0, 0);
        assert_eq!(text(&s, 9), "First sync 10 % · needs internet");
        b.backfill = Some(Backfill {
            percent: 10,
            older: true,
        });
        let s = status(vec![a.clone(), b], 0, 0);
        assert_eq!(text(&s, 9), "Downloading older mail 10 % · needs internet");
        let mut off = a;
        off.state = AccountSyncState::Offline;
        assert_eq!(text(&status(vec![off], 0, 0), 9), "Offline");
    }

    #[test]
    fn never_synced() {
        let s = status(vec![account(AccountSyncState::Idle, None)], 0, 0);
        assert_eq!(text(&s, 9), "Not synced yet");
    }
}
