//! The jobs of the status line and of Activity: what needs the user, what
//! Tidemail does now, and what waits. [`list`] works them out from the
//! engine's status and the downloads.

use std::collections::{BTreeMap, HashMap};

use tidemail_db::types::{
    Account, AccountSync, AccountSyncState, ActionKind, Backfill, FailedAction, Label,
    RunningAction, RunningSend, SyncStatus,
};

use super::words::{self, words};
use crate::format::{self, number, plural, until};

/// One account that cannot sync shows after this time, not at once.
const LATE_MS: i64 = 2 * 60_000;
/// A star, a label or "read" on one thread shows when it takes longer than
/// this. Else the line would flash each time a mail is opened.
const QUIET_MS: i64 = 1_000;
/// Message texts below this number come without a word.
const MIN_BODIES: u32 = 50;

/// Says which job of the list before a job is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    FailedSend(i64),
    /// Google refused the sign-in of this account.
    SignIn(i64),
    /// This account was not synced for a while.
    Late(i64),
    /// The failed threads of a request (its `created_at`).
    FailedRequest(i64),
    Send(i64),
    /// By `created_at`.
    Request(i64),
    /// All the threads that were marked read one by one.
    Reads,
    Download(i64),
    /// New mail, of all accounts.
    Mail,
    FirstSync(i64),
    OlderMail(i64),
    Bodies(i64),
}

/// In the order of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    NeedsYou,
    Now,
    /// For the network, a sign-in or the next try.
    Waiting,
}

/// What a button of a job does (`AppState::run_fix`).
#[derive(Debug, Clone, PartialEq)]
pub enum Fix {
    /// `Engine::undo_action`.
    Undo(Vec<i64>),
    /// Take a queued message back.
    TakeBack(i64),
    /// Open a failed message in compose.
    EditSend(i64),
    RetrySend(i64),
    RetryActions(Vec<i64>),
    DismissActions(Vec<i64>),
    SignIn,
    SyncNow(i64),
}

impl Fix {
    pub fn label(&self) -> &'static str {
        match self {
            Fix::Undo(_) | Fix::TakeBack(_) => "Undo",
            Fix::EditSend(_) => "Edit",
            Fix::RetrySend(_) | Fix::RetryActions(_) | Fix::SyncNow(_) => "Retry",
            Fix::DismissActions(_) => "Dismiss",
            Fix::SignIn => "Sign in",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub key: Key,
    pub group: Group,
    pub icon: &'static str,
    pub title: String,
    pub detail: String,
    pub percent: Option<u8>,
    /// Mail that comes in: its wave runs also without a percentage.
    pub water: bool,
    /// The first one is the main one.
    pub fixes: Vec<Fix>,
    /// What "Just done" says when it ends well.
    pub done: Option<String>,
    /// Its account, if it is one.
    pub account: Option<i64>,
}

impl Job {
    fn new(key: Key, icon: &'static str, title: impl Into<String>, detail: String) -> Self {
        Self {
            key,
            group: Group::Now,
            icon,
            title: title.into(),
            detail,
            percent: None,
            water: false,
            fixes: Vec::new(),
            done: None,
            account: None,
        }
    }
}

/// An attachment on its way.
#[derive(Debug, Clone, Default)]
pub struct Download {
    /// Of the attachment.
    pub id: i64,
    pub name: String,
    /// Subject of its message.
    pub subject: String,
    pub size: u32,
    pub received: u64,
}

impl Download {
    /// `None` before the first bytes: Gmail can take a while to answer.
    pub fn percent(&self) -> Option<u8> {
        let size = u64::from(self.size.max(1));
        // Of the encoded answer, which is longer than the file.
        (self.received > 0).then(|| (self.received * 100 / size).min(99) as u8)
    }
}

/// Accounts that get new mail together (`Activity` keeps it).
#[derive(Debug, Default)]
pub struct MailRun {
    /// Epoch ms.
    pub since: i64,
    pub accounts: Vec<i64>,
    /// New messages so far.
    pub new: usize,
}

/// What the jobs are made from.
#[derive(Clone, Copy)]
pub struct Facts<'a> {
    pub status: &'a SyncStatus,
    pub accounts: &'a [Account],
    pub labels: &'a [Label],
    pub downloads: &'a [Download],
}

impl Facts<'_> {
    /// `None` for a signed-out account: nothing runs for it.
    fn name(&self, account_id: i64) -> Option<String> {
        let a = self.accounts.iter().find(|a| a.id == account_id && !a.signed_out)?;
        Some(a.display_name.clone().unwrap_or_else(|| a.email.clone()))
    }

    /// Where work that is due at `due` stands. `account_id`: `None` for work of
    /// several accounts.
    fn when(&self, account_id: Option<i64>, due: i64, retrying: bool, now: i64) -> When {
        let mut accounts = self.status.accounts.iter();
        let state = accounts.find(|a| Some(a.account_id) == account_id).map(|a| a.state);
        if due > now && !retrying {
            When::Held
        } else if self.status.offline_since.is_some() || state == Some(AccountSyncState::Offline) {
            When::Online
        } else if state == Some(AccountSyncState::AuthError) {
            When::SignIn
        } else if due > now {
            When::Retry
        } else {
            When::Now
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum When {
    /// In the undo window.
    Held,
    Now,
    Online,
    SignIn,
    /// After an error that can pass.
    Retry,
}

impl When {
    fn group(self) -> Group {
        match self {
            When::Held | When::Now => Group::Now,
            When::Online | When::SignIn | When::Retry => Group::Waiting,
        }
    }
}

/// The most work seen for a job, to turn "N left" into a percentage.
#[derive(Default)]
pub struct Peaks {
    before: HashMap<Key, u32>,
    now: HashMap<Key, u32>,
}

impl Peaks {
    fn of(&mut self, key: Key, left: u32) -> u32 {
        let peak = self.before.get(&key).map_or(left, |p| left.max(*p));
        self.now.insert(key, peak);
        peak
    }
}

/// "3 h" for an account that was not synced for that long and has a problem.
/// Not while it tries again. Without a network the line says "Offline"; when
/// that comes back, this account follows the first one in seconds.
pub fn late(a: &AccountSync, now: i64) -> Option<String> {
    let since = a.failing_since.filter(|_| a.state == AccountSyncState::Idle)?;
    (now - since >= LATE_MS).then(|| format::age(now - a.last_sync_at.unwrap_or(since)))
}

/// `left` is not more than `peak`, and `peak` not 0.
fn percent(peak: u32, left: u32) -> u8 {
    (u64::from(peak - left) * 100 / u64::from(peak)) as u8
}

fn subject(s: &str) -> &str {
    if s.is_empty() { "(no subject)" } else { s }
}

/// `now` is in epoch ms.
pub fn list(f: Facts, peaks: &mut Peaks, mail: Option<&MailRun>, now: i64) -> Vec<Job> {
    peaks.before = std::mem::take(&mut peaks.now);
    let mut jobs = problems(f, now);
    jobs.extend(f.status.sends.iter().filter_map(|s| send(f, s, now)));
    jobs.extend(requests(f, peaks, now));
    jobs.extend(f.downloads.iter().map(download));
    jobs.extend(mail.and_then(|run| new_mail(f, run)));
    let accounts = f.status.accounts.iter().filter_map(|a| Some((a, f.name(a.account_id)?)));
    for (a, name) in accounts.clone() {
        jobs.extend(a.backfill.and_then(|b| backfill(a, b, &name)));
    }
    for (a, name) in accounts {
        jobs.extend(bodies(a, &name, peaks));
    }
    jobs.sort_by_key(|j| j.group);
    jobs
}

fn problems(f: Facts, now: i64) -> Vec<Job> {
    let mut jobs = Vec::new();
    let mut need = |key, icon, title: String, detail: String, fixes| {
        jobs.push(Job { group: Group::NeedsYou, fixes, ..Job::new(key, icon, title, detail) })
    };
    for s in &f.status.failed_sends {
        let (why, fixes) = match s.maybe_sent {
            // An edited copy could send it twice.
            true => (
                "It can be in Sent. Retry looks there first".into(),
                vec![Fix::RetrySend(s.id)],
            ),
            false => (words::reason(&s.error), vec![Fix::EditSend(s.id), Fix::RetrySend(s.id)]),
        };
        let detail = format!("{} · {why}", subject(&s.subject));
        need(Key::FailedSend(s.id), "icons/tide-sent.svg", "Message not sent".into(), detail, fixes);
    }
    for a in &f.status.accounts {
        let (id, Some(name)) = (a.account_id, f.name(a.account_id)) else {
            continue;
        };
        if a.state == AccountSyncState::AuthError {
            let (title, why) = (format!("{name}: sign in again"), "Google refused the sign-in");
            need(Key::SignIn(id), "icons/tide-alert.svg", title, why.into(), vec![Fix::SignIn]);
            continue;
        }
        let Some(age) = late(a, now) else {
            continue;
        };
        let why = a.last_error.as_ref().map(|e| words::reason(&e.text));
        let next = a.next_check_at.filter(|at| *at > now);
        let next = next.map(|at| format!("next try in {}", until(at, now)));
        need(
            Key::Late(id),
            "icons/tide-alert.svg",
            format!("{name}: not synced for {age}"),
            why.into_iter().chain(next).collect::<Vec<_>>().join(" · "),
            vec![Fix::SyncNow(id)],
        );
    }
    let mut failed = BTreeMap::<i64, Vec<&FailedAction>>::new();
    for a in f.status.failed_actions.iter().filter(|a| f.name(a.account_id).is_some()) {
        failed.entry(a.created_at).or_default().push(a);
    }
    for (created_at, threads) in failed {
        let first = threads[0];
        let what = match threads.len() {
            1 => subject(&first.subject).to_owned(),
            _ if threads.iter().any(|a| a.account_id != first.account_id) => "Several accounts".into(),
            _ => f.name(first.account_id).unwrap_or_default(),
        };
        let ids: Vec<i64> = threads.iter().map(|a| a.id).collect();
        need(
            Key::FailedRequest(created_at),
            words::icon(&first.kind),
            words(&first.kind, threads.len(), "", f.labels).failed,
            format!("{what} · {}", words::reason(&first.error)),
            vec![Fix::RetryActions(ids.clone()), Fix::DismissActions(ids)],
        );
    }
    jobs
}

fn send(f: Facts, s: &RunningSend, now: i64) -> Option<Job> {
    f.name(s.account_id)?;
    let when = f.when(Some(s.account_id), s.due, s.retrying, now);
    let title = match when {
        When::Held => format!("Sending in {}", until(s.due, now)),
        When::Now => "Sending".into(),
        When::Online => "Sends when you are online".into(),
        When::SignIn => "Sends after you sign in".into(),
        When::Retry => format!("Sends again in {}", until(s.due, now)),
    };
    let subject = subject(&s.subject);
    Some(Job {
        group: when.group(),
        percent: s.percent.filter(|_| when == When::Now),
        fixes: s.can_undo.then_some(Fix::TakeBack(s.id)).into_iter().collect(),
        done: Some(format!("Sent {subject}")),
        account: Some(s.account_id),
        ..Job::new(
            Key::Send(s.id),
            "icons/tide-sent.svg",
            title,
            format!("{subject} · to {}", s.to),
        )
    })
}

fn requests(f: Facts, peaks: &mut Peaks, now: i64) -> Vec<Job> {
    let mut jobs = Vec::new();
    let mut reads: Option<RunningAction> = None;
    for a in &f.status.actions {
        if a.account_id.is_some_and(|id| f.name(id).is_none()) {
            continue;
        }
        let key = Key::Request(a.created_at);
        let peak = peaks.of(key, a.threads);
        let moves = matches!(
            a.kind,
            ActionKind::Archive
                | ActionKind::Unarchive
                | ActionKind::Trash
                | ActionKind::Untrash
                | ActionKind::Move { .. }
        );
        if moves || peak > 1 {
            jobs.push(request(f, key, a, peak, now));
            continue;
        }
        let when = f.when(a.account_id, a.due, a.retrying, now);
        if !a.retrying && (when == When::Held || when == When::Now && now <= a.due + QUIET_MS) {
            continue;
        }
        if a.kind != ActionKind::MarkRead {
            let job = request(f, key, a, peak, now);
            // It was not worth a word: it is not worth one now, unless it waited.
            jobs.push(Job { done: job.done.filter(|_| a.retrying), ..job });
            continue;
        }
        match &mut reads {
            None => reads = Some(a.clone()),
            Some(r) => {
                r.threads += a.threads;
                r.due = r.due.max(a.due);
                r.retrying |= a.retrying;
                r.undo_ids.extend(&a.undo_ids);
                r.account_id = r.account_id.filter(|id| Some(*id) == a.account_id);
            }
        }
    }
    if let Some(r) = reads {
        let peak = peaks.of(Key::Reads, r.threads);
        jobs.push(Job { done: None, ..request(f, Key::Reads, &r, peak, now) });
    }
    jobs
}

fn request(f: Facts, key: Key, a: &RunningAction, peak: u32, now: i64) -> Job {
    let when = f.when(a.account_id, a.due, a.retrying, now);
    let subject = subject(&a.subject);
    let account = match a.account_id {
        Some(id) => f.name(id).unwrap_or_default(),
        None => "Several accounts".into(),
    };
    let what = if a.threads == 1 { subject } else { &account };
    let of = |n: u32| words(&a.kind, n as usize, subject, f.labels);
    let all = of(peak);
    let (title, detail) = match when {
        When::Held => (all.running, format!("{what} · in {}", until(a.due, now))),
        When::Now if peak > 1 => {
            let (done, peak) = (number((peak - a.threads) as usize), number(peak as usize));
            (all.running, format!("{done} of {peak} · {account}"))
        }
        When::Now => (all.running, subject.to_owned()),
        When::Online => (of(a.threads).waiting, what.to_owned()),
        When::SignIn => (of(a.threads).waiting, format!("{what} · after you sign in")),
        When::Retry => {
            (of(a.threads).waiting, format!("{what} · next try in {}", until(a.due, now)))
        }
    };
    let undo = when != When::Now && !a.undo_ids.is_empty();
    Job {
        group: when.group(),
        percent: (when == When::Now && peak > 1).then(|| percent(peak, a.threads)),
        fixes: undo.then(|| Fix::Undo(a.undo_ids.clone())).into_iter().collect(),
        done: Some(all.done),
        account: a.account_id,
        ..Job::new(key, words::icon(&a.kind), title, detail)
    }
}

fn download(d: &Download) -> Job {
    let received = d.received.min(d.size.into()) as u32;
    let (received, size) = (format::file_size(received), format::file_size(d.size));
    Job {
        percent: d.percent(),
        done: Some(format!("Downloaded {}", d.name)),
        ..Job::new(
            Key::Download(d.id),
            "icons/tide-attach.svg",
            format!("Downloading {}", d.name),
            format!("{received} of {size} · {}", subject(&d.subject)),
        )
    }
}

fn new_mail(f: Facts, run: &MailRun) -> Option<Job> {
    let names: Vec<_> = run.accounts.iter().filter_map(|id| f.name(*id)).collect();
    if names.is_empty() {
        return None;
    }
    let (names, new) = (names.join(", "), plural(run.new, "new message"));
    let so_far = if run.new == 0 { "looking for new mail" } else { &new };
    Some(Job {
        water: true,
        done: (run.new > 0).then(|| format!("Got {new} in {names}")),
        ..Job::new(
            Key::Mail,
            "icons/tide-inbox.svg",
            "Getting mail",
            format!("{names} · {so_far}"),
        )
    })
}

/// The list of all mail: the first sync, or older mail on request.
fn backfill(a: &AccountSync, b: Backfill, name: &str) -> Option<Job> {
    let group = match a.state {
        AccountSyncState::AuthError => return None,
        AccountSyncState::Offline => Group::Waiting,
        AccountSyncState::Idle | AccountSyncState::Syncing => Group::Now,
    };
    let id = a.account_id;
    let (key, icon, title, done) = match b.older {
        false => (
            Key::FirstSync(id),
            "icons/tide-inbox.svg",
            "First sync",
            format!("First sync of {name} is done"),
        ),
        true => (
            Key::OlderMail(id),
            "icons/tide-archive.svg",
            "Older mail",
            format!("Older mail of {name} is here"),
        ),
    };
    let mail = match a.sync_from {
        Some(from) => format!("since {}", format::long_date(from)),
        None => "all mail".into(),
    };
    Some(Job {
        group,
        percent: (group == Group::Now).then_some(b.percent),
        water: true,
        done: Some(done),
        account: Some(id),
        ..Job::new(key, icon, title, format!("{name} · {mail}"))
    })
}

/// Message text, after the list is complete.
fn bodies(a: &AccountSync, name: &str, peaks: &mut Peaks) -> Option<Job> {
    let (left, key) = (a.bodies_left, Key::Bodies(a.account_id));
    if left == 0 || a.backfill.is_some() {
        return None;
    }
    let peak = peaks.of(key, left);
    // While it fails, "Offline" or "not synced" says more.
    let fails = a.failing_since.is_some() || a.state == AccountSyncState::AuthError;
    if peak < MIN_BODIES || fails {
        return None;
    }
    Some(Job {
        percent: Some(percent(peak, left)),
        water: true,
        done: Some(format!("Message text of {name} is complete")),
        account: Some(a.account_id),
        ..Job::new(
            key,
            "icons/tide-drafts.svg",
            "Message text",
            format!("{name} · {} left", plural(left as usize, "message")),
        )
    })
}

#[cfg(test)]
pub mod tests {
    use tidemail_db::types::{FailedSend, SyncError};

    use super::*;

    const MIN: i64 = 60_000;
    const HOUR: i64 = 60 * MIN;
    /// The time in these tests.
    pub const NOW: i64 = 100 * HOUR;

    pub fn accounts() -> Vec<Account> {
        let account = |id, name: &str| Account {
            id,
            email: format!("{id}@x.io"),
            display_name: Some(name.into()),
            color: "#888888".into(),
            signature: String::new(),
            signed_out: false,
        };
        vec![account(1, "Personal"), account(2, "Atlas Work")]
    }

    pub fn synced(account_id: i64) -> AccountSync {
        AccountSync { account_id, last_sync_at: Some(NOW - 5_000), ..Default::default() }
    }

    /// Both accounts are up to date.
    pub fn calm() -> SyncStatus {
        SyncStatus { accounts: vec![synced(1), synced(2)], ..Default::default() }
    }

    pub fn offline() -> SyncStatus {
        let state = AccountSyncState::Offline;
        let off = |id| AccountSync { state, failing_since: Some(NOW - HOUR), ..synced(id) };
        SyncStatus {
            accounts: vec![off(1), off(2)],
            offline_since: Some(NOW - HOUR),
            ..Default::default()
        }
    }

    /// A request on account 1 that is due now.
    pub fn action(kind: ActionKind, threads: u32) -> RunningAction {
        RunningAction {
            created_at: NOW - 5_000,
            kind,
            account_id: Some(1),
            threads,
            subject: "Flight to Lisbon".into(),
            due: NOW,
            retrying: false,
            undo_ids: vec![7],
        }
    }

    pub fn message(due: i64) -> RunningSend {
        RunningSend {
            id: 3,
            account_id: 1,
            subject: "Saturday".into(),
            to: "Uma Diaz, Farah Ito".into(),
            due,
            retrying: false,
            can_undo: true,
            percent: None,
        }
    }

    fn jobs_of(status: &SyncStatus, peaks: &mut Peaks) -> Vec<Job> {
        let accounts = accounts();
        let f = Facts { status, accounts: &accounts, labels: &[], downloads: &[] };
        list(f, peaks, None, NOW)
    }

    /// Group, title, second line, percent and buttons of each job.
    fn rows(status: &SyncStatus) -> Vec<(Group, String, String, Option<u8>, String)> {
        jobs_of(status, &mut Peaks::default()).into_iter().map(row).collect()
    }

    fn row(j: Job) -> (Group, String, String, Option<u8>, String) {
        let fixes: Vec<_> = j.fixes.iter().map(Fix::label).collect();
        (j.group, j.title, j.detail, j.percent, fixes.join(" "))
    }

    fn a(
        group: Group,
        title: &str,
        detail: &str,
        percent: Option<u8>,
        fixes: &str,
    ) -> (Group, String, String, Option<u8>, String) {
        (group, title.into(), detail.into(), percent, fixes.into())
    }

    use Group::{NeedsYou, Now, Waiting};

    #[test]
    fn a_send_counts_down_then_uploads() {
        let mut s = calm();
        assert_eq!(rows(&s), []);
        let detail = "Saturday · to Uma Diaz, Farah Ito";
        s.sends = vec![message(NOW + 7_500)];
        assert_eq!(rows(&s), [a(Now, "Sending in 8 s", detail, None, "Undo")]);
        let up = RunningSend { can_undo: false, percent: Some(40), ..message(NOW) };
        s.sends = vec![up];
        assert_eq!(rows(&s), [a(Now, "Sending", detail, Some(40), "")]);
    }

    #[test]
    fn a_send_that_waits_says_for_what() {
        let title = |mut s: SyncStatus, retrying, due| {
            s.sends = vec![RunningSend { retrying, ..message(due) }];
            let (group, title, ..) = rows(&s).pop().unwrap();
            (group, title)
        };
        let later = NOW + 40_000;
        let online = (Waiting, "Sends when you are online".into());
        assert_eq!(title(offline(), true, later), online);
        assert_eq!(title(offline(), false, NOW), online);
        // The undo window runs as usual.
        assert_eq!(title(offline(), false, NOW + 3_000), (Now, "Sending in 3 s".into()));
        let mut refused = calm();
        refused.accounts[0].state = AccountSyncState::AuthError;
        assert_eq!(title(refused, true, later), (Waiting, "Sends after you sign in".into()));
        assert_eq!(title(calm(), true, later), (Waiting, "Sends again in 40 s".into()));
    }

    #[test]
    fn a_request_counts_its_threads() {
        let mut peaks = Peaks::default();
        let mut one = |a: RunningAction| {
            let s = SyncStatus { actions: vec![a], ..calm() };
            jobs_of(&s, &mut peaks).pop().map(row).unwrap()
        };
        let held = RunningAction { due: NOW + 4_000, ..action(ActionKind::Trash, 240) };
        let title = "Moving 240 threads to Trash";
        assert_eq!(one(held), a(Now, title, "Personal · in 4 s", None, "Undo"));
        let running = RunningAction { undo_ids: vec![], ..action(ActionKind::Trash, 144) };
        assert_eq!(one(running), a(Now, title, "96 of 240 · Personal", Some(40), ""));
    }

    #[test]
    fn a_request_on_one_thread_names_it() {
        let mut s = calm();
        s.actions = vec![RunningAction { due: NOW + 4_000, ..action(ActionKind::Trash, 1) }];
        let row = a(Now, "Moving to Trash", "Flight to Lisbon · in 4 s", None, "Undo");
        assert_eq!(rows(&s), [row]);
        s.actions = vec![action(ActionKind::Archive, 1)];
        assert_eq!(rows(&s), [a(Now, "Archiving", "Flight to Lisbon", None, "")]);
    }

    #[test]
    fn a_request_waits_for_the_network_a_sign_in_or_the_next_try() {
        let trash = RunningAction {
            due: NOW + 40_000,
            retrying: true,
            ..action(ActionKind::Trash, 3)
        };
        let mut s = SyncStatus { actions: vec![trash], ..offline() };
        assert_eq!(rows(&s), [a(Waiting, "3 threads to Trash", "Personal", None, "Undo")]);
        s = SyncStatus { actions: s.actions, ..calm() };
        let detail = "Personal · next try in 40 s";
        assert_eq!(rows(&s), [a(Waiting, "3 threads to Trash", detail, None, "Undo")]);
        s.accounts[0].state = AccountSyncState::AuthError;
        let detail = "Personal · after you sign in";
        assert_eq!(rows(&s)[1], a(Waiting, "3 threads to Trash", detail, None, "Undo"));
    }

    #[test]
    fn a_star_shows_only_when_it_takes_long_or_waits() {
        let star = |due, retrying| {
            let star = RunningAction { due, retrying, ..action(ActionKind::Star, 1) };
            SyncStatus { actions: vec![star], ..calm() }
        };
        assert_eq!(rows(&star(NOW + 3_000, false)), [], "undo window");
        assert_eq!(rows(&star(NOW - 1_000, false)), []);
        let row = || a(Now, "Starring", "Flight to Lisbon", None, "");
        assert_eq!(rows(&star(NOW - 1_001, false)), [row()]);
        // It waited before: it stays in the list for its next try.
        assert_eq!(rows(&star(NOW, true)), [row()]);
        let waits = SyncStatus { actions: star(NOW, false).actions, ..offline() };
        assert_eq!(rows(&waits), [a(Waiting, "Star 1 thread", "Flight to Lisbon", None, "Undo")]);
    }

    #[test]
    fn mails_that_were_opened_offline_are_one_job() {
        let read = |created_at, account_id| RunningAction {
            created_at,
            account_id: Some(account_id),
            undo_ids: vec![created_at],
            ..action(ActionKind::MarkRead, 1)
        };
        let mut s = SyncStatus { actions: vec![read(1, 1), read(2, 1)], ..offline() };
        let title = "Mark 2 threads as read";
        assert_eq!(rows(&s), [a(Waiting, title, "Personal", None, "Undo")]);
        s.actions.push(read(3, 2));
        let job = jobs_of(&s, &mut Peaks::default()).pop().unwrap();
        assert_eq!((job.detail.as_str(), &job.fixes[..]), ("Several accounts", &[Fix::Undo(vec![1, 2, 3])][..]));
        s.actions.truncate(1);
        assert_eq!(rows(&s)[0].2, "Flight to Lisbon");
    }

    #[test]
    fn a_failed_send_offers_what_can_help() {
        let mut s = calm();
        let failed = |id, maybe_sent| FailedSend {
            id,
            subject: "Invoice".into(),
            error: "Gmail API 400 (invalidArgument): Too large".into(),
            maybe_sent,
        };
        s.failed_sends = vec![failed(1, false), failed(2, true)];
        assert_eq!(
            rows(&s),
            [
                a(NeedsYou, "Message not sent", "Invoice · Gmail said: Too large", None, "Edit Retry"),
                a(
                    NeedsYou,
                    "Message not sent",
                    "Invoice · It can be in Sent. Retry looks there first",
                    None,
                    "Retry"
                ),
            ]
        );
    }

    #[test]
    fn the_failed_threads_of_a_request_are_one_job() {
        let mut s = calm();
        let failed = |id, created_at| FailedAction {
            id,
            created_at,
            account_id: 1,
            thread_id: id,
            subject: "Garden".into(),
            kind: ActionKind::AddLabel { label_key: "u:1:gone".into() },
            error: "not found".into(),
        };
        s.failed_actions = vec![failed(4, 1), failed(5, 2), failed(6, 2)];
        let why = "Not in Gmail any more";
        assert_eq!(
            rows(&s),
            [
                a(NeedsYou, "Label not added", &format!("Garden · {why}"), None, "Retry Dismiss"),
                a(
                    NeedsYou,
                    "Label not added to 2 threads",
                    &format!("Personal · {why}"),
                    None,
                    "Retry Dismiss"
                ),
            ]
        );
        let jobs = jobs_of(&s, &mut Peaks::default());
        assert_eq!(jobs[1].fixes[0], Fix::RetryActions(vec![5, 6]));
    }

    #[test]
    fn a_refused_sign_in_shows_at_once_a_failing_account_after_two_minutes() {
        let mut s = calm();
        s.accounts[0].state = AccountSyncState::AuthError;
        let row = a(NeedsYou, "Personal: sign in again", "Google refused the sign-in", None, "Sign in");
        assert_eq!(rows(&s), [row]);
        let mut s = calm();
        s.accounts[1] = AccountSync {
            last_sync_at: Some(NOW - 3 * HOUR),
            next_check_at: Some(NOW + 40_000),
            failing_since: Some(NOW - 2 * MIN + 1),
            last_error: Some(SyncError { text: "rate limited".into(), at: NOW - 1 }),
            ..synced(2)
        };
        assert_eq!(rows(&s), []);
        s.accounts[1].failing_since = Some(NOW - 2 * MIN);
        let detail = "Gmail is busy · next try in 40 s";
        let late = a(NeedsYou, "Atlas Work: not synced for 3 h", detail, None, "Retry");
        assert_eq!(rows(&s), [late]);
        for state in [AccountSyncState::Offline, AccountSyncState::Syncing] {
            s.accounts[1].state = state;
            assert_eq!(rows(&s), [], "{state:?}");
        }
    }

    #[test]
    fn mail_that_comes_in() {
        let from = Some(1_750_000_000_000);
        let since = format!("since {}", format::long_date(1_750_000_000_000));
        let first = Some(Backfill { percent: 61, older: false });
        let older = Some(Backfill { percent: 12, older: true });
        let mut s = calm();
        s.accounts[0] = AccountSync { backfill: first, sync_from: from, bodies_left: 900, ..synced(1) };
        s.accounts[1] = AccountSync { backfill: older, ..synced(2) };
        let personal = format!("Personal · {since}");
        assert_eq!(
            rows(&s),
            [
                a(Now, "First sync", &personal, Some(61), ""),
                a(Now, "Older mail", "Atlas Work · all mail", Some(12), ""),
            ]
        );
        s.accounts[0].state = AccountSyncState::Offline;
        assert_eq!(rows(&s)[1], a(Waiting, "First sync", &personal, None, ""));
    }

    #[test]
    fn message_text_shows_when_there_is_much_of_it() {
        let mut peaks = Peaks::default();
        let mut one = |left| {
            let mut s = calm();
            s.accounts[0].bodies_left = left;
            jobs_of(&s, &mut peaks).pop().map(row)
        };
        assert_eq!(one(49), None, "a normal poll");
        let title = "Message text";
        let row = |detail, percent| Some(a(Now, title, detail, Some(percent), ""));
        assert_eq!(one(4_812), row("Personal · 4,812 messages left", 0));
        assert_eq!(one(1), row("Personal · 1 message left", 99));
        assert_eq!(one(0), None);
        assert_eq!(one(20), None, "the count starts again");
    }

    #[test]
    fn a_download_shows_a_percentage_once_bytes_arrive() {
        let accounts = accounts();
        let s = calm();
        let row = |received| {
            let d = Download {
                id: 1,
                name: "photos.zip".into(),
                subject: "Offsite".into(),
                size: 4 << 20,
                received,
            };
            let f = Facts { status: &s, accounts: &accounts, labels: &[], downloads: &[d] };
            row(list(f, &mut Peaks::default(), None, NOW).pop().unwrap())
        };
        let title = "Downloading photos.zip";
        assert_eq!(row(0), a(Now, title, "0 B of 4.0 MB · Offsite", None, ""));
        assert_eq!(row(1 << 20), a(Now, title, "1.0 MB of 4.0 MB · Offsite", Some(25), ""));
        // The answer is longer than the file.
        assert_eq!(row(5 << 20), a(Now, title, "4.0 MB of 4.0 MB · Offsite", Some(99), ""));
    }

    #[test]
    fn problems_come_first_then_what_runs_then_what_waits() {
        let mut s = calm();
        let waits = RunningAction { retrying: true, due: NOW + 9_000, ..action(ActionKind::Trash, 3) };
        s.actions = vec![waits, RunningAction { created_at: 9, ..action(ActionKind::Archive, 1) }];
        s.sends = vec![message(NOW)];
        s.accounts[1].state = AccountSyncState::AuthError;
        let titles: Vec<_> = rows(&s).into_iter().map(|r| r.1).collect();
        assert_eq!(
            titles,
            ["Atlas Work: sign in again", "Sending", "Archiving", "3 threads to Trash"]
        );
    }

    #[test]
    fn a_signed_out_account_has_no_jobs() {
        let mut accounts = accounts();
        accounts[0].signed_out = true;
        let mut s = calm();
        s.accounts[0].state = AccountSyncState::AuthError;
        s.accounts[0].bodies_left = 900;
        s.actions = vec![action(ActionKind::Trash, 3)];
        s.sends = vec![message(NOW)];
        let f = Facts { status: &s, accounts: &accounts, labels: &[], downloads: &[] };
        assert_eq!(list(f, &mut Peaks::default(), None, NOW), []);
    }
}
