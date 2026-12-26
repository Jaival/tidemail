//! Engine tests against the fake Gmail. Tokio time is paused, so seconds of
//! engine time cost nothing. The DB is a temp file (several connections
//! need a shared WAL file; `:memory:` cannot be shared).

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tidemail_db::rusqlite::Connection;
use tidemail_db::types::{AccountSyncState, ActionKind, ActionRequest, OutgoingMail, SyncStatus};
use tidemail_db::write::{self, NewAccount};
use tokio::runtime::Handle;

use crate::api::{ApiError, RemoteAttachment};
use crate::fake::{label_set, FakeGmail, FakeMsg, FakeProvider};
use crate::{Config, Engine, Notifier};

#[derive(Default)]
struct Rec {
    data: Mutex<Vec<(Vec<i64>, Vec<String>)>>,
    status: Mutex<Vec<SyncStatus>>,
    sends: Mutex<Vec<crate::SendOutcome>>,
    new_mail: Mutex<Vec<crate::NewMail>>,
    /// State of the first account and bodies fetched at each status change.
    states: Mutex<Vec<(AccountSyncState, usize)>>,
    gmail: std::sync::OnceLock<Arc<FakeGmail>>,
}

impl Notifier for Rec {
    fn data_changed(&self, t: Vec<i64>, k: Vec<String>) {
        self.data.lock().unwrap().push((t, k));
    }
    fn status_changed(&self, s: SyncStatus) {
        if let (Some(a), Some(g)) = (s.accounts.first(), self.gmail.get()) {
            let bodies = g.st().gets.iter().filter(|(full, _)| *full).map(|(_, n)| n).sum();
            self.states.lock().unwrap().push((a.state, bodies));
        }
        self.status.lock().unwrap().push(s);
    }
    fn send_finished(&self, o: crate::SendOutcome) {
        self.sends.lock().unwrap().push(o);
    }
    fn new_mail(&self, mail: Vec<crate::NewMail>) {
        self.new_mail.lock().unwrap().extend(mail);
    }
}

static N: AtomicU32 = AtomicU32::new(0);

struct H {
    dir: PathBuf,
    path: PathBuf,
    engine: Engine,
    gmail: Arc<FakeGmail>,
    rec: Arc<Rec>,
    ro: Connection,
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

thread_local! {
    /// The folders of the test on this thread. They are deleted when the
    /// thread ends: only then is the runtime gone, whose tasks have the
    /// database open (Windows does not delete an open file).
    static DIRS: RefCell<Vec<TempDir>> = const { RefCell::new(Vec::new()) };
}

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tidemail-sync-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    DIRS.with_borrow_mut(|d| d.push(TempDir(dir.clone())));
    dir
}

fn setup(cfg: Config, with_account: bool, gmail: Arc<FakeGmail>) -> H {
    let dir = temp_dir();
    let path = dir.join("mail.db");
    {
        let conn = tidemail_db::open(&path).unwrap();
        if with_account {
            write::insert_account(
                &conn,
                &NewAccount {
                    email: "me@example.com",
                    display_name: None,
                    color: "#000000",
                    sort_order: 0,
                },
            )
            .unwrap();
        }
    }
    let rec = Arc::new(Rec::default());
    let _ = rec.gmail.set(gmail.clone());
    let provider = Arc::new(FakeProvider {
        api: gmail.clone(),
        email: "me@example.com".into(),
    });
    let engine = Engine::start_on(
        Handle::current(),
        path.clone(),
        rec.clone(),
        Some(provider),
        cfg,
    );
    let ro = tidemail_db::open(&path).unwrap();
    H {
        dir,
        path,
        engine,
        gmail,
        rec,
        ro,
    }
}

fn cfg() -> Config {
    Config {
        sync_window: None,
        ..Config::default()
    }
}

async fn until(mut f: impl FnMut() -> bool) {
    for _ in 0..4000 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("condition not reached");
}

/// Like `until`, for waits of minutes (backoff).
async fn until_long(mut f: impl FnMut() -> bool) {
    for _ in 0..2000 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    panic!("condition not reached");
}

async fn secs(n: u64) {
    tokio::time::sleep(Duration::from_secs(n)).await;
}

/// Text and HTML parts of a `multipart/alternative` message we built.
fn mime_parts(raw: &str) -> (String, String) {
    use base64::Engine as _;
    let parts: Vec<String> = raw
        .split("\r\n--=_tidemail_")
        .skip(1)
        .filter_map(|p| p.split_once("\r\n\r\n").map(|(_, b)| b.to_owned()))
        .map(|b64| {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(b64.replace("\r\n", ""))
                .unwrap();
            String::from_utf8(bytes).unwrap()
        })
        .collect();
    assert_eq!(parts.len(), 2, "{raw}");
    (parts[0].clone(), parts[1].replace("\r\n", "\n"))
}

/// Threads that Gmail does not have yet.
fn pending(s: &SyncStatus) -> u32 {
    s.actions.iter().map(|a| a.threads).sum()
}

fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn msg(i: i64, thread: i64, labels: &[&str], age_min: i64, base: i64) -> FakeMsg {
    FakeMsg {
        id: format!("m{i}"),
        thread_id: format!("t{thread}"),
        labels: label_set(labels),
        date: base - age_min * 60_000,
        from: format!("\"Sender {i}\" <s{i}@example.com>"),
        to: "me@example.com".into(),
        cc: String::new(),
        reply_to: String::new(),
        subject: format!("Subject {i}"),
        html: Some(format!(
            "<p>hello pineapple{i}</p><script>evil()</script><img src=\"cid:logo\">"
        )),
        text: None,
        attachments: vec![],
    }
}

/// 130 messages in 44 threads, newest first by index.
fn big_mailbox(g: &FakeGmail) {
    let base = tidemail_db::now_ms();
    for i in 0..130 {
        let mut labels = vec!["INBOX"];
        if i % 5 == 0 {
            labels.push("UNREAD");
        }
        if i % 7 == 0 {
            labels.push("STARRED");
        }
        let mut m = msg(i, i / 3, &labels, i, base);
        if i % 10 == 0 {
            m.attachments.push(RemoteAttachment {
                part_id: "1".into(),
                filename: "logo.png".into(),
                mime_type: "image/png".into(),
                size: 1000,
                content_id: Some("logo".into()),
                is_inline: true,
                data: Some(vec![1; 1000]),
                ..Default::default()
            });
        }
        if i == 3 {
            m.attachments.push(RemoteAttachment {
                part_id: "2".into(),
                attachment_id: Some("att3".into()),
                filename: "report.pdf".into(),
                mime_type: "application/pdf".into(),
                size: 5000,
                ..Default::default()
            });
        }
        if i == 4 {
            m.attachments.push(RemoteAttachment {
                part_id: "1".into(),
                attachment_id: Some("att4".into()),
                filename: "sig.png".into(),
                mime_type: "image/png".into(),
                size: 100,
                content_id: Some("logo".into()),
                is_inline: true,
                data: None,
            });
        }
        g.add(m);
    }
}

fn backfill_done(c: &Connection) -> bool {
    c.query_row(
        "SELECT backfill_cursor = 'done' AND NOT EXISTS (SELECT 1 FROM messages WHERE body_state = 0) \
         FROM sync_state",
        [],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

fn fts_hits(c: &Connection, q: &str) -> i64 {
    c.query_row(
        "SELECT count(*) FROM messages_fts WHERE messages_fts MATCH ?1",
        [q],
        |r| r.get(0),
    )
    .unwrap()
}

fn thread_id(c: &Connection, gmail: &str) -> i64 {
    c.query_row("SELECT id FROM threads WHERE gmail_id = ?1", [gmail], |r| {
        r.get(0)
    })
    .unwrap()
}

fn in_label(c: &Connection, thread: i64, key: &str) -> bool {
    count(
        c,
        &format!(
            "SELECT count(*) FROM thread_labels WHERE thread_id = {thread} AND label_key = '{key}'"
        ),
    ) > 0
}

async fn backfilled() -> H {
    let g = FakeGmail::new();
    big_mailbox(&g);
    let h = setup(cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    h
}

// ---- backfill ----

#[tokio::test(start_paused = true)]
async fn old_sanitizer_bodies_are_refetched_and_resanitized() {
    let h = backfilled().await;
    let rw = tidemail_db::open(&h.path).unwrap();
    rw.execute(
        "UPDATE bodies SET sanitizer_version = 1, html_sanitized = '<p>old</p>'          WHERE message_id = (SELECT id FROM messages WHERE gmail_id = 'm1')",
        [],
    )
    .unwrap();
    let current = tidemail_render::SANITIZER_VERSION as i64;
    until_long(|| {
        count(
            &h.ro,
            &format!("SELECT count(*) FROM bodies WHERE sanitizer_version < {current}"),
        ) == 0
    })
    .await;
    let html: String = h
        .ro
        .query_row(
            "SELECT html_sanitized FROM bodies b JOIN messages m ON m.id = b.message_id WHERE m.gmail_id = 'm1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!html.contains("<p>old</p>") && !html.contains("script"), "{html}");
    assert_eq!(fts_hits(&h.ro, "pineapple1"), 1);
}

/// An update of the app stores old mail again: a file that an older version
/// hid as inline shows up, and mail that Gmail does not have yet stays.
#[tokio::test(start_paused = true)]
async fn old_bodies_are_stored_again_but_not_unsent_mail() {
    let h = backfilled().await;
    let rw = tidemail_db::open(&h.path).unwrap();
    rw.execute_batch(
        "INSERT INTO messages (account_id, gmail_id, thread_id, from_name, from_email, to_text, \
         subject, snippet, internal_date, is_unread, is_starred, has_attachment, body_state) \
         SELECT account_id, 'local-1', thread_id, from_name, from_email, to_text, subject, \
         snippet, internal_date, 0, 0, 0, 1 FROM messages WHERE gmail_id = 'm3'; \
         INSERT INTO bodies (message_id, html_sanitized, text, sanitizer_version) \
         SELECT id, '<p>mine</p>', 'mine', 2 FROM messages WHERE gmail_id = 'local-1'; \
         UPDATE attachments SET is_inline = 1 WHERE filename = 'report.pdf'; \
         UPDATE messages SET has_attachment = 0; UPDATE threads SET has_attachment = 0; \
         UPDATE bodies SET sanitizer_version = 2;",
    )
    .unwrap();
    let old = format!(
        "SELECT count(*) FROM bodies b JOIN messages m ON m.id = b.message_id \
         WHERE b.sanitizer_version < {} AND m.gmail_id NOT LIKE 'local-%'",
        tidemail_render::SANITIZER_VERSION
    );
    until_long(|| count(&h.ro, &old) == 0).await;
    let t = thread_id(&h.ro, "t1");
    assert_eq!(
        count(&h.ro, &format!("SELECT has_attachment FROM threads WHERE id = {t}")),
        1
    );
    assert_eq!(
        count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'local-1'"),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn backfill_stores_messages_bodies_and_fts() {
    let h = backfilled().await;
    let c = &h.ro;
    assert_eq!(count(c, "SELECT count(*) FROM messages"), 130);
    assert_eq!(count(c, "SELECT count(*) FROM threads"), 44);
    assert_eq!(count(c, "SELECT count(*) FROM bodies"), 130);
    assert!(h.gmail.st().max_batch <= 50);
    // newest message first in the inbox
    let page = tidemail_db::read::list_threads(
        c,
        &tidemail_db::types::View {
            label_key: "INBOX".into(),
            account_id: None,
        },
        None,
        100,
    )
    .unwrap();
    assert_eq!(page.items.len(), 44);
    assert!(page.items[0].last_date >= page.items[1].last_date);
    // sanitized, text searchable, metadata searchable
    let html: String = c
        .query_row(
            "SELECT html_sanitized FROM bodies b JOIN messages m ON m.id = b.message_id WHERE m.gmail_id = 'm1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!html.contains("script") && !html.contains("evil"));
    assert_eq!(fts_hits(c, "pineapple17"), 1);
    assert_eq!(fts_hits(c, "subject:\"Subject 17\""), 1);
    assert_eq!(fts_hits(c, "from_email:s17*"), 1);
    c.execute(
        "INSERT INTO messages_fts(messages_fts) VALUES('integrity-check')",
        [],
    )
    .unwrap();
    // inline blobs: m0,m10,... inline data; m4 fetched via get_attachment
    assert_eq!(count(c, "SELECT count(*) FROM inline_blobs"), 14);
    assert_eq!(
        count(
            c,
            "SELECT has_attachment FROM messages WHERE gmail_id = 'm3'"
        ),
        1
    );
    assert_eq!(
        count(
            c,
            "SELECT has_attachment FROM messages WHERE gmail_id = 'm4'"
        ),
        0
    );
    // flags and labels
    assert_eq!(
        count(c, "SELECT is_unread FROM messages WHERE gmail_id = 'm5'"),
        1
    );
    assert_eq!(
        count(c, "SELECT is_starred FROM messages WHERE gmail_id = 'm7'"),
        1
    );
    assert!(h.engine.status().accounts[0].state == AccountSyncState::Idle);
    assert!(h.engine.status().accounts[0].last_sync_at.is_some());
}

#[tokio::test(start_paused = true)]
async fn backfill_resumes_after_offline() {
    let g = FakeGmail::new();
    big_mailbox(&g);
    g.st().offline_after_gets = Some(2);
    let h = setup(cfg(), true, g);
    until(|| h.engine.status().accounts[0].state == AccountSyncState::Offline).await;
    let partial = count(&h.ro, "SELECT count(*) FROM messages");
    assert!(partial > 0 && partial < 130, "partial = {partial}");
    let cursor: Option<String> =
        h.ro.query_row("SELECT backfill_cursor FROM sync_state", [], |r| r.get(0))
            .unwrap();
    assert_ne!(cursor.as_deref(), Some("done"));
    h.gmail.st().offline = false;
    until(|| backfill_done(&h.ro)).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 130);
    assert_eq!(count(&h.ro, "SELECT count(*) FROM bodies"), 130);
}

#[tokio::test(start_paused = true)]
async fn big_accounts_defer_old_bodies_until_opened() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    let year = 365 * 24 * 60;
    for i in 0..30 {
        let age = if i < 10 { i } else { 3 * year + i };
        g.add(msg(i, i, &["INBOX"], age, base));
    }
    let h = setup(
        Config {
            body_policy_threshold: 20,
            ..cfg()
        },
        true,
        g,
    );
    until(|| count(&h.ro, "SELECT count(*) FROM messages WHERE body_state = 1") == 10).await;
    secs(30).await;
    assert_eq!(
        count(&h.ro, "SELECT count(*) FROM messages WHERE body_state = 2"),
        20
    );
    assert_eq!(
        count(&h.ro, "SELECT count(*) FROM messages WHERE body_state = 1"),
        10
    );
    // opening an old message prefetches its body
    let old: i64 =
        h.ro.query_row(
            "SELECT id FROM messages WHERE body_state = 2 LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    h.engine.fetch_body(old);
    until(|| {
        count(
            &h.ro,
            &format!("SELECT body_state FROM messages WHERE id = {old}"),
        ) == 1
    })
    .await;
    assert_eq!(
        count(&h.ro, "SELECT count(*) FROM messages WHERE body_state = 2"),
        19
    );
}

#[tokio::test(start_paused = true)]
async fn first_sync_lists_all_mail_and_counts_as_synced_then_recent_bodies() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    // 30 recent and 90 older messages, all inside the 6-month window.
    for i in 0..120 {
        let age = if i < 30 { i } else { 60 * DAY_MIN + i };
        g.add(msg(i, i, &["INBOX"], age, base));
    }
    g.st().page_size = 40;
    let h = setup(window_cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    let gets = h.gmail.st().gets.clone();
    let full = gets.iter().position(|(full, _)| *full).unwrap();
    assert!(gets[full..].iter().all(|(full, _)| *full), "a list page after a body batch");
    assert_eq!(gets[..full].iter().map(|(_, n)| n).sum::<usize>(), 120);
    // Syncing until all mail is listed (with a first batch of bodies), then
    // Idle while the others come.
    let states = h.rec.states.lock().unwrap().clone();
    let synced = states
        .iter()
        .skip_while(|(s, _)| *s != AccountSyncState::Syncing)
        .find(|(s, _)| *s == AccountSyncState::Idle);
    assert_eq!(synced, Some(&(AccountSyncState::Idle, 20)), "{states:?}");
    assert_eq!(states.last().unwrap().0, AccountSyncState::Idle);
}

#[tokio::test(start_paused = true)]
async fn sync_now_ends_the_wait_after_an_error_and_the_error_stays_listed() {
    let h = backfilled().await;
    h.gmail.st().offline = true;
    let account = || h.engine.status().accounts[0].clone();
    until(|| account().state == AccountSyncState::Offline).await;
    secs(400).await; // the wait between tries has grown to 30 s
    let a = account();
    assert_eq!(a.last_error.unwrap().text, "No connection to Gmail");
    assert_eq!(a.bodies_left, 0);
    h.gmail.st().offline = false;
    h.gmail.add(msg(500, 500, &["INBOX"], 0, tidemail_db::now_ms()));
    h.engine.sync_now(Some(a.account_id + 1));
    secs(1).await;
    assert_eq!(account().state, AccountSyncState::Offline, "another account was asked");
    h.engine.sync_now(Some(a.account_id));
    secs(1).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'm500'"), 1);
    assert!(account().last_error.is_some());

    // Within the poll interval it polls at once too.
    h.gmail.add(msg(501, 501, &["INBOX"], 0, tidemail_db::now_ms()));
    h.engine.sync_now(None);
    secs(1).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'm501'"), 1);
}

// ---- live changes ----

#[tokio::test(start_paused = true)]
async fn history_applies_add_label_change_and_delete() {
    let h = backfilled().await;
    let base = tidemail_db::now_ms();
    h.gmail.add(msg(500, 900, &["INBOX", "UNREAD"], 0, base));
    h.gmail.modify_thread("t1", &[], &["UNREAD", "INBOX"]);
    h.gmail.delete("m129");
    h.rec.data.lock().unwrap().clear();
    until(|| {
        count(
            &h.ro,
            "SELECT count(*) FROM messages WHERE gmail_id = 'm500'",
        ) == 1
    })
    .await;
    until(|| {
        count(
            &h.ro,
            "SELECT count(*) FROM messages WHERE gmail_id = 'm129'",
        ) == 0
    })
    .await;
    until(|| backfill_done(&h.ro)).await;

    let t1 = thread_id(&h.ro, "t1");
    assert!(!in_label(&h.ro, t1, "INBOX"));
    assert_eq!(
        count(
            &h.ro,
            &format!("SELECT unread_count FROM threads WHERE id = {t1}")
        ),
        0
    );
    let t900 = thread_id(&h.ro, "t900");
    assert!(in_label(&h.ro, t900, "INBOX"));
    assert_eq!(fts_hits(&h.ro, "pineapple129"), 0);
    assert_eq!(fts_hits(&h.ro, "pineapple500"), 1);
    // the UI heard about the inbox
    assert!(h
        .rec
        .data
        .lock()
        .unwrap()
        .iter()
        .any(|(t, k)| t.contains(&t1) && k.iter().any(|k| k == "INBOX")));
    h.ro.execute(
        "INSERT INTO messages_fts(messages_fts) VALUES('integrity-check')",
        [],
    )
    .unwrap();
}

#[tokio::test(start_paused = true)]
async fn only_new_unread_inbox_mail_from_a_poll_is_announced() {
    let h = backfilled().await;
    // Backfill and the first poll announce nothing.
    assert!(h.rec.new_mail.lock().unwrap().is_empty());
    let base = tidemail_db::now_ms();
    h.gmail.add(msg(700, 910, &["INBOX", "UNREAD"], 0, base));
    h.gmail.add(msg(701, 911, &["INBOX"], 0, base));
    h.gmail.add(msg(702, 912, &["UNREAD"], 0, base));
    // Only Main gives a notification.
    h.gmail.add(msg(704, 914, &["INBOX", "UNREAD", "CATEGORY_PROMOTIONS"], 0, base));
    h.gmail.add(msg(705, 915, &["INBOX", "UNREAD", "CATEGORY_UPDATES"], 0, base));
    // An old thread coming back to the inbox is not new mail.
    h.gmail.modify_thread("t1", &["INBOX", "UNREAD"], &[]);
    until(|| count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'm702'") == 1).await;
    secs(1).await;
    let got = h.rec.new_mail.lock().unwrap().clone();
    assert_eq!(
        got,
        vec![crate::NewMail {
            account_id: 1,
            thread_id: thread_id(&h.ro, "t910"),
            from: "Sender 700".into(),
            subject: "Subject 700".into(),
        }]
    );

    // Mail found by a full id diff is not announced.
    h.gmail.add(msg(703, 913, &["INBOX", "UNREAD"], 0, base));
    h.gmail.expire_history();
    until(|| count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'm703'") == 1).await;
    secs(1).await;
    assert_eq!(h.rec.new_mail.lock().unwrap().len(), 1);
}

/// A rule for mail of ann@y.io, with its project in Gmail.
async fn backfilled_with_a_rule() -> H {
    let h = backfilled().await;
    let t1 = thread_id(&h.ro, "t1");
    act(&h, &[t1], ActionKind::SetProject { name: Some("House".into()) });
    until(|| count(&h.ro, "SELECT count(*) FROM action_queue") == 0).await;
    tidemail_db::rules::set_rule(&h.ro, "ann@y.io", Some("House")).unwrap();
    h
}

fn from_ann(i: i64, thread: i64, base: i64) -> FakeMsg {
    FakeMsg {
        from: "\"Ann\" <ann@y.io>".into(),
        ..msg(i, thread, &["INBOX", "UNREAD"], 0, base)
    }
}

const IN_HOUSE: &str = "SELECT count(*) FROM threads WHERE project = 'House'";

/// The connection goes while a poll fetches 120 new messages: the ones stored
/// before that get their rule and their notification with the rest.
#[tokio::test(start_paused = true)]
async fn poll_that_stops_half_way_loses_no_rule_and_no_notification() {
    let h = backfilled_with_a_rule().await;
    let base = tidemail_db::now_ms();
    h.gmail.st().offline_after_gets = Some(1);
    for i in 700..820 {
        h.gmail.add(from_ann(i, i, base));
    }
    let new = "SELECT count(*) FROM messages WHERE from_email = 'ann@y.io'";
    until(|| h.gmail.st().offline).await;
    assert_eq!(count(&h.ro, new), 50);
    h.gmail.st().offline = false;
    until(|| count(&h.ro, IN_HOUSE) == 121).await;
    secs(20).await;
    let mut told: Vec<String> =
        h.rec.new_mail.lock().unwrap().iter().map(|m| m.subject.clone()).collect();
    told.sort();
    assert_eq!(told, (700..820).map(|i| format!("Subject {i}")).collect::<Vec<_>>());
}

const BREAK_RULES: &str = "CREATE TRIGGER no_actions BEFORE INSERT ON action_queue \
     BEGIN SELECT RAISE(ABORT, 'no actions today'); END";

/// Rules that fail run again, and the notification comes once.
#[tokio::test(start_paused = true)]
async fn rules_that_fail_run_again() {
    let h = backfilled_with_a_rule().await;
    h.ro.execute_batch(BREAK_RULES).unwrap();
    h.gmail.add(from_ann(700, 920, tidemail_db::now_ms()));
    let error = || h.engine.status().accounts[0].last_error.clone();
    until(|| error().is_some_and(|e| e.text.contains("no actions today"))).await;
    assert_eq!(count(&h.ro, IN_HOUSE), 1);
    h.ro.execute_batch("DROP TRIGGER no_actions").unwrap();
    until(|| count(&h.ro, IN_HOUSE) == 2).await;
    secs(20).await;
    assert_eq!(h.rec.new_mail.lock().unwrap().len(), 1);
}

/// Closed between the storing of new mail and its rules: the next start
/// applies them, also to mail that came during the last good sync.
#[tokio::test(start_paused = true)]
async fn rules_missed_before_a_quit_run_at_the_next_start() {
    let mut h = backfilled_with_a_rule().await;
    h.ro.execute_batch(BREAK_RULES).unwrap();
    let last: i64 =
        h.ro.query_row("SELECT last_sync_at FROM sync_state", [], |r| r.get(0)).unwrap();
    h.gmail.add(from_ann(700, 920, last - 1000));
    until(|| h.engine.status().accounts[0].last_error.is_some()).await;
    for (_, task) in h.engine.inner.tasks.lock().unwrap().drain() {
        task.abort();
    }
    h.ro.execute_batch("DROP TRIGGER no_actions").unwrap();
    h.engine = Engine::start_on(
        Handle::current(),
        h.path.clone(),
        h.rec.clone(),
        Some(Arc::new(FakeProvider { api: h.gmail.clone(), email: "me@example.com".into() })),
        cfg(),
    );
    until(|| count(&h.ro, IN_HOUSE) == 2).await;
    assert!(h.rec.new_mail.lock().unwrap().is_empty());
}

/// The reader asks once for the body of a message on screen: it comes when the
/// connection is back, also when another opened message always fails.
#[tokio::test(start_paused = true)]
async fn opened_message_loads_when_the_connection_is_back() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    for i in 0..10 {
        g.add(msg(i, i, &["INBOX"], 3 * 365 * DAY_MIN + i, base));
    }
    let h = setup(Config { body_policy_threshold: 1, ..cfg() }, true, g);
    until(|| count(&h.ro, "SELECT count(*) FROM messages WHERE body_state = 2") == 10).await;
    let id = |gmail: &str| count(&h.ro, &format!("SELECT id FROM messages WHERE gmail_id = '{gmail}'"));
    let stored = |gmail: &str| {
        let sql = format!("SELECT count(*) FROM messages WHERE body_state = 1 AND gmail_id = '{gmail}'");
        count(&h.ro, &sql) == 1
    };
    h.gmail.st().offline = true;
    h.gmail.st().bad_message = Some("m1".into());
    for m in ["m2", "m1", "m4"] {
        h.engine.fetch_body(id(m));
    }
    // The first one tried after this is m1.
    secs(630).await;
    assert!(!stored("m2"));
    h.gmail.st().offline = false;
    secs(60).await;
    assert!(stored("m2") && stored("m4"));
    assert!(!stored("m1"));
    // What is opened now does not wait for the retries.
    h.engine.fetch_body(id("m3"));
    secs(1).await;
    assert!(stored("m3"));
    h.gmail.st().bad_message = None;
    until_long(|| stored("m1")).await;
}

/// Drafts that cannot be read do not slow down the mail, and are tried again.
#[tokio::test(start_paused = true)]
async fn failed_draft_import_does_not_stop_the_polls() {
    let h = backfilled().await;
    h.gmail.st().fail_drafts_list = Some(ApiError::Other("no drafts today".into()));
    h.gmail.put_draft("g1", gmail_draft("gm1", "gt1", "Plans", "<p>Hello</p>"));
    let error = || h.engine.status().accounts[0].last_error.clone();
    until(|| error().is_some_and(|e| e.text.contains("no drafts today"))).await;
    secs(200).await;
    h.gmail.add(msg(700, 920, &["INBOX"], 0, tidemail_db::now_ms()));
    secs(8).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'm700'"), 1);
    assert_eq!(h.engine.status().accounts[0].state, AccountSyncState::Idle);
    h.gmail.st().fail_drafts_list = None;
    secs(70).await;
    assert_eq!(drafts(&h.ro).len(), 1);
}

/// New mail comes soon after the connection is back, also after hours.
#[tokio::test(start_paused = true)]
async fn offline_account_tries_again_within_30_seconds() {
    let h = backfilled().await;
    h.gmail.st().offline = true;
    secs(4000).await;
    h.gmail.st().offline = false;
    h.gmail.add(msg(700, 920, &["INBOX"], 0, tidemail_db::now_ms()));
    secs(31).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'm700'"), 1);
}

/// The full diff also sees changes of the user's own labels.
#[tokio::test(start_paused = true)]
async fn full_diff_follows_user_labels() {
    let h = backfilled().await;
    h.gmail.modify_thread("t1", &["Label_1"], &[]);
    let key = "u:1:Label_1";
    let (t1, t2) = (thread_id(&h.ro, "t1"), thread_id(&h.ro, "t2"));
    until(|| in_label(&h.ro, t1, key)).await;
    h.gmail.modify_thread("t1", &[], &["Label_1"]);
    h.gmail.modify_thread("t2", &["Label_1"], &[]);
    h.gmail.expire_history();
    secs(20).await;
    assert!(!in_label(&h.ro, t1, key));
    assert!(in_label(&h.ro, t2, key));

    // Labels made and deleted since the list was read count too.
    h.gmail.st().user_labels = vec![user_label("Label_2", "Trips", false)];
    h.gmail.modify_thread("t2", &["Label_2"], &["Label_1"]);
    h.gmail.expire_history();
    secs(20).await;
    assert!(in_label(&h.ro, t2, "u:1:Label_2"));
}

#[tokio::test(start_paused = true)]
async fn expired_history_runs_full_id_diff() {
    let h = backfilled().await;
    let base = tidemail_db::now_ms();
    h.gmail.add(msg(600, 901, &["INBOX"], 0, base));
    h.gmail.delete("m100");
    h.gmail.modify_thread("t2", &["STARRED"], &["INBOX"]);
    h.gmail.expire_history();
    until(|| {
        count(
            &h.ro,
            "SELECT count(*) FROM messages WHERE gmail_id = 'm600'",
        ) == 1
    })
    .await;
    until(|| {
        count(
            &h.ro,
            "SELECT count(*) FROM messages WHERE gmail_id = 'm100'",
        ) == 0
    })
    .await;
    until(|| backfill_done(&h.ro)).await;
    let t2 = thread_id(&h.ro, "t2");
    assert!(!in_label(&h.ro, t2, "INBOX"));
    assert!(in_label(&h.ro, t2, "STARRED"));
    // history id moved on: normal polling resumes
    h.gmail.modify_thread("t3", &[], &["INBOX"]);
    let t3 = thread_id(&h.ro, "t3");
    until(|| !in_label(&h.ro, t3, "INBOX")).await;
}

// ---- action queue ----

#[tokio::test(start_paused = true)]
async fn action_applies_locally_then_sends_after_undo_window() {
    let h = backfilled().await;
    let t = thread_id(&h.ro, "t1"); // m3,m4,m5: m5 unread
    let ticket = h
        .engine
        .apply_action(ActionRequest {
            thread_ids: vec![t],
            kind: ActionKind::Archive,
        })
        .unwrap();
    assert_eq!(ticket.action_ids.len(), 1);
    assert!(!in_label(&h.ro, t, "INBOX"));
    assert_eq!(pending(&h.engine.status()), 1);
    let due: i64 =
        h.ro.query_row(
            "SELECT next_attempt_at - created_at FROM action_queue",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(due, 5000);
    assert!(h
        .rec
        .data
        .lock()
        .unwrap()
        .iter()
        .any(|(ts, _)| ts == &vec![t]));
    secs(4).await;
    assert!(h.gmail.st().modify_calls.is_empty());
    secs(2).await;
    let calls = h.gmail.st().modify_calls.clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (&calls[0].1[..], &calls[0].2, &calls[0].3),
        ("t1", &vec![], &vec!["INBOX".to_owned()])
    );
    assert_eq!(pending(&h.engine.status()), 0);
}

#[tokio::test(start_paused = true)]
async fn undo_inside_window_sends_nothing_and_restores_exactly() {
    let h = backfilled().await;
    let t = thread_id(&h.ro, "t1");
    let unread_before = count(
        &h.ro,
        &format!("SELECT unread_count FROM threads WHERE id = {t}"),
    );
    assert_eq!(unread_before, 1);
    let ticket = h
        .engine
        .apply_action(ActionRequest {
            thread_ids: vec![t],
            kind: ActionKind::MarkRead,
        })
        .unwrap();
    assert_eq!(
        count(
            &h.ro,
            &format!("SELECT unread_count FROM threads WHERE id = {t}")
        ),
        0
    );
    secs(2).await;
    h.engine.undo_action(&ticket.action_ids).unwrap();
    // only m5 was unread: exact restore, not "mark all unread"
    assert_eq!(
        count(
            &h.ro,
            &format!("SELECT unread_count FROM threads WHERE id = {t}")
        ),
        1
    );
    assert_eq!(count(&h.ro, "SELECT count(*) FROM action_queue"), 0);
    secs(30).await;
    assert!(h.gmail.st().modify_calls.is_empty());
}

/// The user's label and one of the messages go from Gmail inside the undo
/// window: undo puts back what is still there.
#[tokio::test(start_paused = true)]
async fn undo_works_when_a_label_or_message_went_meanwhile() {
    let h = backfilled().await;
    h.gmail.modify_thread("t1", &["Label_1"], &[]);
    let t1 = thread_id(&h.ro, "t1");
    until(|| in_label(&h.ro, t1, "u:1:Label_1")).await;
    let ids = act(&h, &[t1], ActionKind::Archive);
    {
        let mut s = h.gmail.st();
        s.user_labels.clear();
        s.msgs.iter_mut().for_each(|m| {
            m.labels.remove("Label_1");
        });
    }
    h.gmail.delete("m4");
    h.engine.sync_now(None);
    secs(1).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM labels WHERE gmail_id = 'Label_1'"), 0);
    assert_eq!(count(&h.ro, &format!("SELECT count(*) FROM messages WHERE thread_id = {t1}")), 2);
    h.engine.undo_action(&ids).unwrap();
    assert!(in_label(&h.ro, t1, "INBOX"));
    secs(20).await;
    assert!(h.gmail.st().modify_calls.is_empty());
    assert!(in_label(&h.ro, t1, "INBOX"));
}

#[tokio::test(start_paused = true)]
async fn undo_after_window_sends_inverse() {
    let h = backfilled().await;
    let t = thread_id(&h.ro, "t1");
    let ticket = h
        .engine
        .apply_action(ActionRequest {
            thread_ids: vec![t],
            kind: ActionKind::Archive,
        })
        .unwrap();
    secs(6).await;
    assert_eq!(h.gmail.st().modify_calls.len(), 1);
    h.engine.undo_action(&ticket.action_ids).unwrap();
    assert!(in_label(&h.ro, t, "INBOX"));
    secs(1).await;
    let calls = h.gmail.st().modify_calls.clone();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        (&calls[1].2, &calls[1].3),
        (&vec!["INBOX".to_owned()], &vec![])
    );
    assert!(h.gmail.labels_of("t1").contains("INBOX"));
}

#[tokio::test(start_paused = true)]
async fn move_is_one_modify_and_trash_uses_trash_endpoint() {
    let h = backfilled().await;
    let (t1, t2) = (thread_id(&h.ro, "t1"), thread_id(&h.ro, "t2"));
    let key = "u:1:Label_1".to_owned();
    h.engine
        .apply_action(ActionRequest {
            thread_ids: vec![t1],
            kind: ActionKind::Move {
                label_key: key.clone(),
            },
        })
        .unwrap();
    h.engine
        .apply_action(ActionRequest {
            thread_ids: vec![t2],
            kind: ActionKind::Trash,
        })
        .unwrap();
    assert!(in_label(&h.ro, t1, &key) && !in_label(&h.ro, t1, "INBOX"));
    assert!(in_label(&h.ro, t2, "TRASH") && !in_label(&h.ro, t2, "INBOX"));
    secs(7).await;
    let s = h.gmail.st();
    assert_eq!(s.modify_calls.len(), 1);
    assert_eq!(s.modify_calls[0].2, vec!["Label_1".to_owned()]);
    assert_eq!(s.modify_calls[0].3, vec!["INBOX".to_owned()]);
    assert_eq!(s.other_calls, vec!["trash t2".to_owned()]);
}

#[tokio::test(start_paused = true)]
async fn failing_action_backs_off_then_fails_and_gmail_state_returns() {
    let h = backfilled().await;
    let t = thread_id(&h.ro, "t0"); // m0 starred+unread, m1, m2
    h.gmail.st().fail_modify = Some(ApiError::Other("boom".into()));
    let ticket = h
        .engine
        .apply_action(ActionRequest {
            thread_ids: vec![t],
            kind: ActionKind::Archive,
        })
        .unwrap();
    assert!(!in_label(&h.ro, t, "INBOX"));
    until_long(|| !h.engine.status().failed_actions.is_empty()).await;

    let calls = h.gmail.st().modify_calls.clone();
    assert_eq!(calls.len(), 8);
    let gaps: Vec<u64> = calls
        .windows(2)
        .map(|w| (w[1].0 - w[0].0).as_secs())
        .collect();
    assert!(
        gaps.windows(2).all(|g| g[1] >= g[0]),
        "gaps must not shrink: {gaps:?}"
    );
    assert!(gaps[2] >= 2 * gaps[0], "exponential: {gaps:?}");

    let st = h.engine.status();
    assert_eq!(pending(&st), 0);
    assert_eq!(st.failed_actions.len(), 1);
    assert_eq!(st.failed_actions[0].id, ticket.action_ids[0]);
    assert_eq!(st.failed_actions[0].error, "boom");
    // next sync restores Gmail's state (still in the inbox)
    until(|| in_label(&h.ro, t, "INBOX")).await;

    // Retry: re-applied locally and sent
    h.gmail.st().fail_modify = None;
    h.engine.retry_failed(ticket.action_ids[0]).unwrap();
    assert!(!in_label(&h.ro, t, "INBOX"));
    secs(1).await;
    assert_eq!(h.gmail.st().modify_calls.len(), 9);
    assert!(h.engine.status().failed_actions.is_empty());
    assert!(!h.gmail.labels_of("t0").contains("INBOX"));
}

#[tokio::test(start_paused = true)]
async fn action_on_a_thread_gone_from_gmail_is_dropped_and_the_thread_goes() {
    let h = backfilled().await;
    let t = thread_id(&h.ro, "t0");
    // Gone in Gmail, and the sync has not heard of it yet.
    h.gmail.st().msgs.retain(|m| m.thread_id != "t0");
    h.gmail.st().fail_modify = Some(ApiError::NotFound);
    h.engine
        .apply_action(ActionRequest {
            thread_ids: vec![t],
            kind: ActionKind::MarkRead,
        })
        .unwrap();
    secs(7).await;
    let st = h.engine.status();
    assert_eq!((pending(&st), st.failed_actions.len()), (0, 0));
    assert_eq!(h.gmail.st().modify_calls.len(), 1);
    until(|| count(&h.ro, "SELECT count(*) FROM threads WHERE gmail_id = 't0'") == 0).await;
}

#[tokio::test(start_paused = true)]
async fn dismiss_failed_restores_gmail_state() {
    let h = backfilled().await;
    let t = thread_id(&h.ro, "t0");
    h.gmail.st().fail_modify = Some(ApiError::Other("nope".into()));
    h.engine
        .apply_action(ActionRequest {
            thread_ids: vec![t],
            kind: ActionKind::Star,
        })
        .unwrap();
    until_long(|| !h.engine.status().failed_actions.is_empty()).await;
    let id = h.engine.status().failed_actions[0].id;
    h.engine.dismiss_failed(id).unwrap();
    assert!(h.engine.status().failed_actions.is_empty());
    assert_eq!(count(&h.ro, "SELECT count(*) FROM action_queue"), 0);
}

#[tokio::test(start_paused = true)]
async fn offline_actions_wait_without_using_attempts() {
    let h = backfilled().await;
    let t = thread_id(&h.ro, "t1");
    h.gmail.st().offline = true;
    h.engine
        .apply_action(ActionRequest {
            thread_ids: vec![t],
            kind: ActionKind::Star,
        })
        .unwrap();
    secs(120).await;
    let attempts: i64 =
        h.ro.query_row("SELECT attempts FROM action_queue", [], |r| r.get(0))
            .unwrap();
    assert_eq!(attempts, 0);
    assert_eq!(pending(&h.engine.status()), 1);
    h.gmail.st().offline = false;
    secs(70).await;
    assert_eq!(pending(&h.engine.status()), 0);
    assert!(h.gmail.labels_of("t1").contains("STARRED"));
}

#[tokio::test(start_paused = true)]
async fn offline_since_is_the_start_of_the_outage() {
    let h = backfilled().await;
    let account = || h.engine.status().accounts[0].clone();
    // An error of the first good minutes is not an outage.
    assert_eq!((h.engine.status().offline_since, account().failing_since), (None, None));
    h.gmail.st().offline = true;
    until(|| h.engine.status().offline_since.is_some()).await;
    let since = h.engine.status().offline_since;
    assert_eq!(account().failing_since, since);
    secs(300).await; // many more tries
    assert_eq!(h.engine.status().offline_since, since);
    assert!(account().last_error.unwrap().at > since.unwrap());
    // One try on request: not offline while it runs, and the same time after.
    h.engine.sync_now(None);
    assert_eq!(h.engine.status().offline_since, None);
    secs(1).await;
    assert_eq!(h.engine.status().offline_since, since);
    h.gmail.st().offline = false;
    until(|| account().state == AccountSyncState::Idle).await;
    assert_eq!((h.engine.status().offline_since, account().failing_since), (None, None));
    // Signed out: nothing of the outage stays.
    h.gmail.st().offline = true;
    until(|| h.engine.status().offline_since.is_some()).await;
    h.engine.sign_out(account().account_id, true).await.unwrap();
    assert_eq!((h.engine.status().offline_since, account().last_error), (None, None));
}

#[tokio::test(start_paused = true)]
async fn status_has_one_entry_per_request() {
    let (h, ids) = many_threads(300).await;
    let actions = || h.engine.status().actions;
    // Trash goes out thread by thread. The fake clock stands still between
    // the two requests.
    let trash = act(&h, &ids[..240], ActionKind::Trash);
    let more = act(&h, &ids[240..241], ActionKind::Trash);
    let now = actions();
    assert_eq!(now.iter().map(|a| a.threads).collect::<Vec<_>>(), [240, 1]);
    assert!(now[0].created_at < now[1].created_at);
    assert_eq!((&now[0].undo_ids, &now[1].undo_ids), (&trash, &more));
    assert_eq!(now[0].kind, ActionKind::Trash);
    assert_eq!(now[0].account_id, Some(1));
    let subject: String =
        h.ro.query_row("SELECT subject FROM threads WHERE id = ?1", [ids[240]], |r| r.get(0)).unwrap();
    assert_eq!(now[1].subject, subject);
    // Undo removes the entry.
    h.engine.undo_action(&more).unwrap();
    assert_eq!(actions().len(), 1);

    // The count goes down, and undo is over.
    h.rec.status.lock().unwrap().clear();
    until(|| actions().is_empty()).await;
    let seen: Vec<_> = h.rec.status.lock().unwrap().iter().flat_map(|s| s.actions.clone()).collect();
    assert!(seen.len() > 200 && seen.windows(2).all(|w| w[1].threads < w[0].threads), "{seen:?}");
    assert!(seen.iter().all(|a| a.undo_ids.is_empty() && !a.retrying));

    // Offline: it waits, and can still be taken back.
    h.gmail.st().offline = true;
    act(&h, &ids[241..244], ActionKind::Star);
    until(|| actions()[0].retrying).await;
    secs(1).await;
    assert_eq!((actions()[0].threads, actions()[0].undo_ids.len()), (3, 3));
    h.gmail.st().offline = false;
    until(|| actions().is_empty()).await;

    // The connection goes when Gmail has a part: undo of the rest is no undo.
    h.gmail.st().other_calls.clear();
    h.gmail.st().offline_after_trash = Some(4);
    act(&h, &ids[244..250], ActionKind::Trash);
    until(|| h.gmail.st().offline).await;
    secs(1).await;
    let rest = &actions()[0];
    assert!(rest.retrying && rest.threads == 2 && rest.undo_ids.is_empty(), "{rest:?}");
    assert!(rest.due > h.engine.inner.clock.now_ms());
}

#[tokio::test(start_paused = true)]
async fn an_action_behind_one_that_fails_waits_with_it() {
    let (h, ids) = many_threads(2).await;
    h.gmail.st().fail_modify = Some(ApiError::Other("boom".into()));
    act(&h, &ids[..1], ActionKind::Star);
    act(&h, &ids[..1], ActionKind::Archive);
    until(|| h.engine.status().actions[0].retrying).await;
    // Past the undo window of the second.
    secs(6).await;
    let waiting = h.engine.status().actions;
    assert_eq!(waiting.len(), 2);
    assert!(waiting[1].retrying && waiting[1].due == waiting[0].due, "{waiting:?}");
    // In its undo window, a request with such a thread does not wait yet.
    act(&h, &ids, ActionKind::MarkRead);
    let held = h.engine.status().actions.pop().unwrap();
    assert!(held.threads == 2 && !held.retrying, "{held:?}");
    h.gmail.st().fail_modify = None;
    until(|| h.engine.status().actions.is_empty()).await;
}

/// `n` threads of one message each, all in the inbox. No polls: they write
/// to the database at their own times.
async fn many_threads(n: i64) -> (H, Vec<i64>) {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    for i in 0..n {
        g.add(msg(i, i, &["INBOX"], i, base));
    }
    let h = setup(Config { poll_interval: Duration::from_secs(3600), ..cfg() }, true, g);
    until(|| backfill_done(&h.ro)).await;
    let ids = h
        .ro
        .prepare("SELECT id FROM threads ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<Vec<i64>, _>>()
        .unwrap();
    assert_eq!(ids.len() as i64, n);
    (h, ids)
}

fn act(h: &H, thread_ids: &[i64], kind: ActionKind) -> Vec<i64> {
    let req = ActionRequest { thread_ids: thread_ids.to_vec(), kind };
    h.engine.apply_action(req).unwrap().action_ids
}

fn in_remote_inbox(h: &H) -> usize {
    h.gmail.st().msgs.iter().filter(|m| m.labels.contains("INBOX")).count()
}

const IN_INBOX: &str = "SELECT count(*) FROM thread_labels WHERE label_key = 'INBOX'";

#[tokio::test(start_paused = true)]
async fn equal_actions_go_out_together_and_undo_takes_all_back() {
    let (h, ids) = many_threads(2500).await;
    let archive = (vec![], vec!["INBOX".to_owned()]);

    // Undo inside the window sends nothing.
    let ticket = act(&h, &ids, ActionKind::Archive);
    assert_eq!(count(&h.ro, IN_INBOX), 0);
    h.engine.undo_action(&ticket).unwrap();
    assert_eq!(count(&h.ro, IN_INBOX), 2500);
    secs(20).await;
    assert!(h.gmail.st().batch_calls.is_empty());

    let ticket = act(&h, &ids, ActionKind::Archive);
    secs(12).await;
    let sizes = |h: &H| h.gmail.st().batch_calls.iter().map(|c| c.0).collect::<Vec<_>>();
    assert_eq!(sizes(&h), [1000, 1000, 500]);
    assert!(h.gmail.st().batch_calls.iter().all(|c| (&c.1, &c.2) == (&archive.0, &archive.1)));
    assert!(h.gmail.st().modify_calls.is_empty());
    assert_eq!((pending(&h.engine.status()), in_remote_inbox(&h)), (0, 0));

    // After it: the inverse goes out the same way.
    h.engine.undo_action(&ticket).unwrap();
    assert_eq!(count(&h.ro, IN_INBOX), 2500);
    secs(12).await;
    assert_eq!(sizes(&h), [1000, 1000, 500, 1000, 1000, 500]);
    assert_eq!((pending(&h.engine.status()), in_remote_inbox(&h)), (0, 2500));
}

#[tokio::test(start_paused = true)]
async fn refused_batch_goes_one_by_one_and_only_the_bad_thread_fails() {
    let (h, ids) = many_threads(20).await;
    h.gmail.st().bad_thread = Some("t7".into());
    act(&h, &ids, ActionKind::Archive);
    secs(12).await;
    assert_eq!(h.gmail.st().batch_calls.len(), 1);
    assert_eq!(in_remote_inbox(&h), 1);
    until_long(|| !h.engine.status().failed_actions.is_empty()).await;
    let status = h.engine.status();
    assert_eq!((pending(&status), status.failed_actions.len()), (0, 1));
    assert_eq!(status.failed_actions[0].thread_id, thread_id(&h.ro, "t7"));
    assert_eq!(status.failed_actions[0].subject, "Subject 7");
    assert_eq!(h.gmail.st().batch_calls.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn batch_waits_offline_and_for_the_quota_without_using_attempts() {
    let (h, ids) = many_threads(20).await;
    let unused = |h: &H| count(&h.ro, "SELECT count(*) FROM action_queue WHERE attempts = 0");
    h.gmail.st().offline = true;
    act(&h, &ids, ActionKind::Archive);
    secs(120).await;
    assert_eq!(unused(&h), 20);
    {
        let mut st = h.gmail.st();
        st.offline = false;
        st.fail_modify = Some(ApiError::RateLimited);
    }
    secs(70).await;
    assert_eq!(unused(&h), 20);
    h.gmail.st().fail_modify = None;
    secs(70).await;
    assert_eq!((unused(&h), in_remote_inbox(&h)), (0, 0));
    assert!(h.gmail.st().modify_calls.is_empty());
}

#[tokio::test(start_paused = true)]
async fn two_batched_actions_on_the_same_threads_keep_their_order() {
    let (h, ids) = many_threads(20).await;
    act(&h, &ids, ActionKind::Archive);
    act(&h, &ids, ActionKind::Unarchive);
    act(&h, &ids[..10], ActionKind::Archive);
    secs(12).await;
    let calls = h.gmail.st().batch_calls.clone();
    let inbox = || vec!["INBOX".to_owned()];
    assert_eq!(calls, [(20, vec![], inbox()), (20, inbox(), vec![]), (10, vec![], inbox())]);
    assert_eq!(in_remote_inbox(&h), 10);
}

/// An undo of thousands of threads takes seconds. One that starts in the
/// window and commits after it must not meet a batch on its way to Gmail.
#[tokio::test(start_paused = true)]
async fn batch_waits_for_an_undo_that_commits_after_the_window() {
    let (h, ids) = many_threads(20).await;
    act(&h, &ids, ActionKind::Archive);
    let path = h.path.clone();
    let (started, undo_runs) = std::sync::mpsc::channel();
    let undo = std::thread::spawn(move || {
        let mut conn = tidemail_db::open(&path).unwrap();
        let tx = conn.transaction().unwrap();
        tx.execute("DELETE FROM action_queue", []).unwrap();
        started.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        tx.commit().unwrap();
    });
    undo_runs.recv().unwrap();
    secs(12).await;
    undo.join().unwrap();
    secs(12).await;
    assert!(h.gmail.st().batch_calls.is_empty());
    assert_eq!(in_remote_inbox(&h), 20);
}

#[tokio::test(start_paused = true)]
async fn small_actions_do_not_drop_a_large_one_from_undo() {
    let (h, ids) = many_threads(600).await;
    let ticket = act(&h, &ids, ActionKind::Archive);
    act(&h, &ids[..1], ActionKind::MarkRead);
    secs(12).await;
    assert_eq!(in_remote_inbox(&h), 0);
    h.engine.undo_action(&ticket).unwrap();
    assert_eq!(count(&h.ro, IN_INBOX), 600);
}

#[tokio::test(start_paused = true)]
async fn undo_keeps_a_reply_from_inside_the_window_in_the_inbox() {
    let h = {
        let g = FakeGmail::new();
        big_mailbox(&g);
        setup(Config { undo_delay: Duration::from_secs(600), ..cfg() }, true, g)
    };
    until(|| backfill_done(&h.ro)).await;
    let t = thread_id(&h.ro, "t2");
    let ticket = act(&h, &[t], ActionKind::Archive);
    h.gmail.add(msg(700, 2, &["INBOX", "UNREAD"], 0, tidemail_db::now_ms()));
    until(|| count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'm700'") == 1).await;
    // A message only this PC has: Gmail does not know its id.
    h.ro
        .execute(
            "INSERT INTO messages (account_id, gmail_id, thread_id, from_name, from_email, \
             to_text, subject, snippet, internal_date, is_unread, is_starred, has_attachment, \
             body_state) SELECT account_id, 'local-1', thread_id, from_name, from_email, to_text, \
             subject, snippet, internal_date, 0, 0, 0, 1 FROM messages WHERE gmail_id = 'm700'",
            [],
        )
        .unwrap();
    h.engine.undo_action(&ticket).unwrap();
    until(|| {
        count(
            &h.ro,
            "SELECT count(*) FROM message_labels ml JOIN labels l ON l.id = ml.label_id \
             JOIN messages m ON m.id = ml.message_id \
             WHERE m.gmail_id = 'm700' AND l.gmail_id = 'INBOX'",
        ) == 1
    })
    .await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'local-1'"), 1);
    assert!(h.gmail.st().modify_calls.is_empty());
}

/// `batchModify` takes message ids, and mail older than the window is not
/// stored: `threads.modify` changes it too.
#[tokio::test(start_paused = true)]
async fn thread_with_mail_older_than_the_window_goes_alone() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    for i in 0..6 {
        g.add(msg(i, i, &["INBOX"], i * DAY_MIN, base));
    }
    // t4: an older message; the stored one answers it. t50: from the first
    // days of the window.
    g.add(msg(40, 4, &["INBOX"], 300 * DAY_MIN, base));
    g.add(msg(50, 50, &["INBOX"], 180 * DAY_MIN, base));
    g.add(msg(51, 50, &["INBOX"], 185 * DAY_MIN, base));
    let h = setup(window_cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    secs(30).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 7);
    tidemail_db::open(&h.path)
        .unwrap()
        .execute(
            "UPDATE message_headers SET in_reply_to = '<m40@fake>' \
             WHERE message_id = (SELECT id FROM messages WHERE gmail_id = 'm4')",
            [],
        )
        .unwrap();
    let ids: Vec<i64> = [0, 1, 2, 3, 4, 5, 50].map(|t| thread_id(&h.ro, &format!("t{t}"))).to_vec();
    act(&h, &ids, ActionKind::Archive);
    secs(12).await;
    let mut alone: Vec<String> = h.gmail.st().modify_calls.iter().map(|c| c.1.clone()).collect();
    alone.sort();
    assert_eq!(alone, ["t4", "t50"]);
    assert_eq!(h.gmail.st().batch_calls.len(), 1);
    assert_eq!(in_remote_inbox(&h), 0);
}

fn label_names(c: &Connection) -> Vec<(String, bool)> {
    c.prepare("SELECT name, hidden FROM labels WHERE is_system = 0 ORDER BY name")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn user_label(id: &str, name: &str, hidden: bool) -> crate::api::RemoteLabel {
    crate::api::RemoteLabel {
        id: id.into(),
        name: name.into(),
        is_system: false,
        color: None,
        hidden,
    }
}

/// Labels made, renamed, hidden or deleted in Gmail show after the label
/// interval, or at once on "Sync now". A deleted label's mail stays.
#[tokio::test(start_paused = true)]
async fn label_list_follows_gmail() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    g.add(msg(1, 1, &["INBOX", "Label_1"], 1, base));
    g.add(msg(2, 2, &["Label_1"], 2, base));
    g.st().user_labels.push(user_label("Label_2", "Travel", false));
    let h = setup(cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    let t1 = thread_id(&h.ro, "t1");
    assert!(in_label(&h.ro, t1, "u:1:Label_1"));
    assert_eq!(label_names(&h.ro), [("Travel".into(), false), ("Work".into(), false)]);

    // Nothing changed: nothing written, no notice.
    let notices = h.rec.data.lock().unwrap().len();
    h.engine.sync_now(None);
    until(|| h.gmail.st().label_lists >= 2).await;
    secs(1).await;
    assert_eq!(h.rec.data.lock().unwrap().len(), notices);

    h.gmail.st().user_labels = vec![user_label("Label_2", "Trips", true), user_label("Label_3", "New", false)];
    secs(60).await;
    assert_eq!(label_names(&h.ro).len(), 2, "read again before the interval");
    secs(300).await;
    assert_eq!(
        label_names(&h.ro),
        [("New".into(), false), ("Trips".into(), true)]
    );
    // Work is gone: its threads lose the key, the mail stays.
    assert!(!in_label(&h.ro, t1, "u:1:Label_1"));
    assert!(in_label(&h.ro, t1, "INBOX"));
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 2);
    assert!(h.rec.data.lock().unwrap().iter().any(|(t, k)| t.contains(&t1) && k.contains(&"u:1:Label_1".to_owned())));
    // System labels are never deleted.
    assert_eq!(count(&h.ro, "SELECT count(*) FROM labels WHERE gmail_id = 'INBOX'"), 1);

    // "Sync now" reads at once.
    h.gmail.st().user_labels.clear();
    h.engine.sync_now(None);
    until(|| label_names(&h.ro).is_empty()).await;
}

/// Labels made, renamed, hidden and deleted in Tidemail reach Gmail and the
/// local list at once. Delete keeps the mail.
#[tokio::test(start_paused = true)]
async fn label_changes_from_tidemail_reach_gmail() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    g.add(msg(1, 1, &["INBOX", "Label_1"], 1, base));
    let h = setup(cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    let t1 = thread_id(&h.ro, "t1");

    let key = h.engine.create_label(1, " Travel ".into()).await.unwrap();
    let id = h.gmail.st().user_labels.iter().find(|l| l.name == "Travel").unwrap().id.clone();
    assert_eq!(key, format!("u:1:{id}"));
    assert_eq!(label_names(&h.ro), [("Travel".into(), false), ("Work".into(), false)]);

    h.engine.rename_label(1, "u:1:Label_1".into(), "Jobs".into()).await.unwrap();
    h.engine.set_label_hidden(1, key.clone(), true).await.unwrap();
    assert_eq!(label_names(&h.ro), [("Jobs".into(), false), ("Travel".into(), true)]);
    let names: Vec<_> = h.gmail.st().user_labels.iter().map(|l| (l.name.clone(), l.hidden)).collect();
    assert_eq!(names, [("Jobs".into(), false), ("Travel".into(), true)]);
    assert!(in_label(&h.ro, t1, "u:1:Label_1"), "a rename keeps the key");

    h.engine.delete_label(1, "u:1:Label_1".into()).await.unwrap();
    assert_eq!(label_names(&h.ro), [("Travel".into(), true)]);
    assert!(!in_label(&h.ro, t1, "u:1:Label_1"));
    assert!(in_label(&h.ro, t1, "INBOX"));
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 1);
    assert!(h.gmail.st().msgs.iter().all(|m| !m.labels.iter().any(|l| l == "Label_1")));
    let notices = h.rec.data.lock().unwrap();
    assert!(notices.iter().any(|(t, k)| t.contains(&t1) && k.contains(&"u:1:Label_1".to_owned())));
}

/// A name that exists (case does not count) is refused before any request;
/// offline changes nothing.
#[tokio::test(start_paused = true)]
async fn label_changes_refuse_taken_names_and_offline() {
    let g = FakeGmail::new();
    g.st().user_labels.push(user_label("Label_2", "Travel", false));
    let h = setup(cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    let calls = h.gmail.st().other_calls.len();

    let err = h.engine.create_label(1, "work".into()).await.unwrap_err();
    assert!(matches!(err, crate::Error::Invalid(_)), "{err}");
    let err = h.engine.rename_label(1, "u:1:Label_2".into(), "WORK".into()).await.unwrap_err();
    assert!(matches!(err, crate::Error::Invalid(_)), "{err}");
    let err = h.engine.create_label(1, "  ".into()).await.unwrap_err();
    assert!(matches!(err, crate::Error::Invalid(_)), "{err}");
    // Only the case changes: allowed.
    h.engine.rename_label(1, "u:1:Label_2".into(), "travel".into()).await.unwrap();
    assert_eq!(h.gmail.st().other_calls.len(), calls + 1);
    // System labels are not changed.
    assert!(h.engine.delete_label(1, "INBOX".into()).await.is_err());

    h.gmail.st().offline = true;
    assert!(h.engine.delete_label(1, "u:1:Label_1".into()).await.is_err());
    assert!(h.engine.create_label(1, "New".into()).await.is_err());
    assert_eq!(label_names(&h.ro), [("Work".into(), false), ("travel".into(), false)]);

    // A signed-out account (mail kept) is read-only: no request.
    h.gmail.st().offline = false;
    h.engine.sign_out(1, true).await.unwrap();
    let calls = h.gmail.st().other_calls.len();
    let err = h.engine.rename_label(1, "u:1:Label_1".into(), "Jobs".into()).await.unwrap_err();
    assert!(matches!(err, crate::Error::SignedOut(_)), "{err}");
    let err = h.engine.create_label(1, "New".into()).await.unwrap_err();
    assert!(matches!(err, crate::Error::SignedOut(_)), "{err}");
    assert_eq!(h.gmail.st().other_calls.len(), calls);
}

/// An action on a label that Gmail then deletes does not stop the sync.
#[tokio::test(start_paused = true)]
async fn queued_action_on_a_deleted_label_does_not_stop_the_sync() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    g.add(msg(1, 1, &["INBOX"], 1, base));
    let h = setup(Config { undo_delay: Duration::from_secs(600), ..cfg() }, true, g);
    until(|| backfill_done(&h.ro)).await;
    let t1 = thread_id(&h.ro, "t1");
    act(&h, &[t1], ActionKind::AddLabel { label_key: "u:1:Label_1".into() });
    h.gmail.st().user_labels.clear();
    h.engine.sync_now(None);
    until(|| label_names(&h.ro).is_empty()).await;
    // A reply makes the poll put the queued action on top again.
    h.gmail.add(msg(2, 1, &["INBOX"], 0, base));
    until(|| count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'm2'") == 1).await;
    assert!(in_label(&h.ro, t1, "INBOX"));
}

#[tokio::test(start_paused = true)]
async fn remote_change_keeps_pending_action_on_top() {
    let g = FakeGmail::new();
    big_mailbox(&g);
    let h = setup(
        Config {
            undo_delay: Duration::from_secs(600),
            ..cfg()
        },
        true,
        g,
    );
    until(|| backfill_done(&h.ro)).await;
    let t = thread_id(&h.ro, "t2");
    h.engine
        .apply_action(ActionRequest {
            thread_ids: vec![t],
            kind: ActionKind::Archive,
        })
        .unwrap();
    // elsewhere: star the thread and a reply arrives (in the inbox)
    h.gmail.modify_thread("t2", &["STARRED"], &[]);
    h.gmail
        .add(msg(700, 2, &["INBOX", "UNREAD"], 0, tidemail_db::now_ms()));
    until(|| {
        count(
            &h.ro,
            "SELECT count(*) FROM messages WHERE gmail_id = 'm700'",
        ) == 1
    })
    .await;
    until(|| in_label(&h.ro, t, "STARRED")).await;
    // remote change applied, pending archive applied on top (also to the reply)
    assert!(!in_label(&h.ro, t, "INBOX"));
    assert_eq!(
        count(
            &h.ro,
            &format!("SELECT message_count FROM threads WHERE id = {t}")
        ),
        4
    );
    assert!(h.gmail.st().modify_calls.is_empty());
}

#[tokio::test(start_paused = true)]
async fn action_write_works_without_a_provider() {
    let path = temp_dir().join("mail.db");
    let t;
    {
        let conn = tidemail_db::open(&path).unwrap();
        let a = write::insert_account(
            &conn,
            &NewAccount {
                email: "a@x.com",
                display_name: None,
                color: "#000",
                sort_order: 0,
            },
        )
        .unwrap();
        let inbox = write::upsert_label(&conn, a, "INBOX", "Inbox", true, None).unwrap();
        t = write::ensure_thread(&conn, a, "t").unwrap();
        let m = write::insert_message(
            &conn,
            &write::NewMessage {
                account_id: a,
                gmail_id: "m",
                thread_id: t,
                from_name: "A",
                from_email: "a@x.com",
                to_text: "",
                subject: "s",
                snippet: "",
                internal_date: 1,
                is_unread: true,
                is_starred: false,
                has_attachment: false,
                body_state: tidemail_db::types::BodyState::Missing,
            },
        )
        .unwrap();
        let unread = write::upsert_label(&conn, a, "UNREAD", "Unread", true, None).unwrap();
        write::set_message_labels(&conn, m, &[inbox, unread]).unwrap();
        write::recompute_thread(&conn, t).unwrap();
    }
    let engine = Engine::start_on(
        Handle::current(),
        path.clone(),
        Arc::new(Rec::default()),
        None,
        cfg(),
    );
    let tk = engine
        .apply_action(ActionRequest {
            thread_ids: vec![t],
            kind: ActionKind::MarkRead,
        })
        .unwrap();
    let c = tidemail_db::open(&path).unwrap();
    assert_eq!(count(&c, "SELECT unread_count FROM threads"), 0);
    engine.undo_action(&tk.action_ids).unwrap();
    assert_eq!(count(&c, "SELECT unread_count FROM threads"), 1);
}

// ---- accounts, attachments ----

#[tokio::test(start_paused = true)]
async fn add_and_remove_account() {
    let g = FakeGmail::new();
    big_mailbox(&g);
    let h = setup(cfg(), false, g);
    assert!(h.engine.status().accounts.is_empty());
    let a = h.engine.add_account().await.unwrap();
    assert_eq!(a.email, "me@example.com");
    until(|| backfill_done(&h.ro)).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 130);
    assert_eq!(h.engine.status().accounts.len(), 1);

    h.engine.remove_account(a.id).await.unwrap();
    assert_eq!(count(&h.ro, "SELECT count(*) FROM accounts"), 0);
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 0);
    assert_eq!(count(&h.ro, "SELECT count(*) FROM thread_labels"), 0);
    assert_eq!(fts_hits(&h.ro, "pineapple17"), 0);
    h.ro.execute(
        "INSERT INTO messages_fts(messages_fts) VALUES('integrity-check')",
        [],
    )
    .unwrap();
}

/// Also the files of mail that went before the account, and of its drafts.
#[tokio::test(start_paused = true)]
async fn deleted_account_leaves_no_files() {
    let h = backfilled().await;
    let a = h.engine.attach_file("k".into(), src_file(&h, "a.txt", b"a")).await.unwrap();
    let mail = tidemail_db::types::OutgoingMail {
        attachments: vec![a],
        ..draft("k", 1, "hi")
    };
    h.engine.save_draft(&mail).unwrap();
    tidemail_render::save_attachment_in(&h.dir, 1, 999, 999, "old.pdf", b"old").unwrap();
    h.engine.remove_account(1).await.unwrap();
    assert!(!outbox_dir(&h, "k").exists());
    assert!(!h.dir.join("attachments").join("1").exists());
}

/// Google refused the sign-in: the account waits for minutes. A new sign-in
/// ends the wait.
#[tokio::test(start_paused = true)]
async fn signing_in_again_syncs_at_once() {
    let h = backfilled().await;
    h.gmail.st().refused = true;
    until(|| h.engine.status().accounts[0].state == AccountSyncState::AuthError).await;
    secs(1000).await;
    h.gmail.st().refused = false;
    h.gmail.add(msg(500, 500, &["INBOX"], 0, tidemail_db::now_ms()));
    h.engine.add_account().await.unwrap();
    secs(1).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'm500'"), 1);
}

#[tokio::test(start_paused = true)]
async fn download_attachment_saves_file_once() {
    let h = backfilled().await;
    let id: i64 =
        h.ro.query_row(
            "SELECT id FROM attachments WHERE filename = 'report.pdf'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let received = Arc::new(AtomicU64::default());
    let p = h.engine.download_attachment(id, received.clone()).await.unwrap();
    assert_eq!(received.load(Ordering::Relaxed), b"bytes-of-att3".len() as u64);
    assert_eq!(std::fs::read(&p).unwrap(), b"bytes-of-att3");
    assert!(p.starts_with(&h.dir));
    let fetches = h.gmail.st().attachment_fetches;
    let again = h.engine.download_attachment(id, Arc::default()).await.unwrap();
    assert_eq!(again, p);
    assert_eq!(h.gmail.st().attachment_fetches, fetches);
    let stored: String =
        h.ro.query_row(
            "SELECT local_path FROM attachments WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(PathBuf::from(stored), p);
    let _ = &h.path;
}

/// Gmail sends the bytes of a small file with the message, without an id.
#[tokio::test(start_paused = true)]
async fn file_that_comes_with_the_message_opens() {
    let g = FakeGmail::new();
    let mut m = msg(1, 1, &["INBOX"], 0, tidemail_db::now_ms());
    m.attachments.push(RemoteAttachment {
        part_id: "1".into(),
        filename: "note.txt".into(),
        mime_type: "text/plain".into(),
        size: 4,
        data: Some(b"note".to_vec()),
        ..Default::default()
    });
    g.add(m);
    let h = setup(cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    let id = count(&h.ro, "SELECT id FROM attachments WHERE filename = 'note.txt'");
    let p = h.engine.download_attachment(id, Arc::default()).await.unwrap();
    assert_eq!(std::fs::read(p).unwrap(), b"note");
}

#[tokio::test(start_paused = true)]
async fn same_name_attachments_get_separate_files() {
    let h = backfilled().await;
    let rw = tidemail_db::open(&h.path).unwrap();
    let message_id: i64 = rw
        .query_row("SELECT id FROM messages WHERE gmail_id = 'm1'", [], |r| r.get(0))
        .unwrap();
    let mut ids = Vec::new();
    for (part, data) in [("x1", b"first".as_slice()), ("x2", b"second".as_slice())] {
        rw.execute(
            "INSERT INTO attachments (message_id, part_id, filename, mime_type, size, is_inline)
             VALUES (?1, ?2, 'same.txt', 'text/plain', 5, 0)",
            tidemail_db::rusqlite::params![message_id, part],
        )
        .unwrap();
        let id = rw.last_insert_rowid();
        rw.execute(
            "INSERT INTO inline_blobs (attachment_id, data) VALUES (?1, ?2)",
            tidemail_db::rusqlite::params![id, data],
        )
        .unwrap();
        ids.push(id);
    }
    let a = h.engine.download_attachment(ids[0], Arc::default()).await.unwrap();
    let b = h.engine.download_attachment(ids[1], Arc::default()).await.unwrap();
    assert_ne!(a, b);
    assert_eq!(std::fs::read(&a).unwrap(), b"first");
    assert_eq!(std::fs::read(&b).unwrap(), b"second");
}

// ---- sync window ----

const DAY_MIN: i64 = 24 * 60;

fn window_cfg() -> Config {
    Config {
        sync_window: Some(Duration::from_secs(183 * 24 * 3600)),
        ..cfg()
    }
}

fn account_id(c: &Connection) -> i64 {
    count(c, "SELECT id FROM accounts")
}

#[tokio::test(start_paused = true)]
async fn new_account_lists_only_the_window_and_settings_extend_it() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    for i in 0..30 {
        let age = if i < 10 { i * DAY_MIN } else { 400 * DAY_MIN + i };
        g.add(msg(i, i, &["INBOX"], age, base));
    }
    let h = setup(window_cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    secs(30).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 10);
    let a = h.engine.status().accounts[0].clone();
    assert!(a.sync_from.is_some_and(|f| f < base - 182 * DAY_MIN * 60_000));
    assert_eq!(a.backfill, None);

    // A narrower window is refused; a wider one starts the backfill again.
    let id = account_id(&h.ro);
    h.engine.extend_sync(id, Some(base)).unwrap();
    assert_eq!(h.engine.status().accounts[0].sync_from, a.sync_from);
    h.engine.extend_sync(id, None).unwrap();
    let b = h.engine.status().accounts[0].clone();
    assert_eq!(b.sync_from, None);
    assert!(b.backfill.is_some_and(|b| b.older));
    until(|| count(&h.ro, "SELECT count(*) FROM messages") == 30).await;
    until(|| backfill_done(&h.ro)).await;
    assert_eq!(h.engine.status().accounts[0].backfill, None);

    // New mail and its text do not count as a sync, with a wider window too.
    secs(30).await;
    h.rec.states.lock().unwrap().clear();
    h.gmail.add(msg(900, 900, &["INBOX"], 0, base));
    until(|| count(&h.ro, "SELECT count(*) FROM messages") == 31).await;
    secs(30).await;
    assert_eq!(h.engine.status().accounts[0].bodies_left, 0);
    let states = h.rec.states.lock().unwrap().clone();
    assert!(states.iter().all(|(s, _)| *s == AccountSyncState::Idle), "{states:?}");
}

#[tokio::test(start_paused = true)]
async fn label_changes_on_mail_older_than_the_window_do_not_download_it() {
    let g = FakeGmail::new();
    let now = tidemail_db::now_ms();
    let day = 86_400_000;
    for i in 0..60 {
        g.add(msg(i, i, &["INBOX", "UNREAD"], 0, now - 400 * day));
    }
    g.add(msg(900, 900, &["INBOX", "UNREAD"], 0, now - day));
    let h = setup(window_cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 1);

    // "Mark all as read" in Gmail, then new mail. Only the new mail is fetched.
    secs(20).await;
    h.gmail.st().gets.clear();
    for i in (0..60).chain([900]) {
        h.gmail.modify_thread(&format!("t{i}"), &[], &["UNREAD"]);
    }
    h.gmail.add(msg(901, 901, &["INBOX", "UNREAD"], 0, now));
    until(|| count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'm901'") == 1).await;
    secs(20).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 2);
    assert_eq!(h.gmail.st().gets, [(false, 1), (true, 1)]);
    assert_eq!(
        count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'm900' AND is_unread = 0"),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn first_sync_progress_follows_the_window() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    for i in 0..10 {
        g.add(msg(i, i, &["INBOX"], i * DAY_MIN, base));
    }
    g.st().offline = true;
    let h = setup(window_cfg(), true, g);
    // Offline before the first page: the window is set, nothing stored.
    until(|| count(&h.ro, "SELECT count(*) FROM sync_state") == 1).await;
    let s = h.engine.status().accounts[0].clone();
    assert_eq!(s.backfill.map(|b| (b.percent, b.older)), Some((0, false)));
}

#[tokio::test(start_paused = true)]
async fn full_diff_keeps_stored_mail_older_than_the_window() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    for i in 0..10 {
        g.add(msg(i, i, &["INBOX"], i * DAY_MIN, base));
    }
    let h = setup(window_cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    // Mail of days 6..9 is stored but now outside the window.
    h.ro.execute(
        "UPDATE sync_state SET sync_from = ?1",
        [base - 5 * DAY_MIN * 60_000],
    )
    .unwrap();
    h.gmail.delete("m1");
    h.gmail.expire_history();
    until(|| count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'm1'") == 0).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 9);
}

// ---- send queue (outbox) ----

fn mail(to: &str) -> tidemail_db::types::OutgoingMail {
    tidemail_db::types::OutgoingMail {
        account_id: 1,
        to: to.into(),
        cc: String::new(),
        bcc: String::new(),
        subject: "Lunch".into(),
        body: "Noon at the usual place?\n".into(),
        reply: None,
        ..Default::default()
    }
}

fn send_state(c: &Connection, thread: i64) -> Option<tidemail_db::types::SendState> {
    tidemail_db::read::get_thread(c, thread).unwrap().unwrap().messages[0].send_state
}

#[tokio::test(start_paused = true)]
async fn send_waits_for_undo_window_then_gmail_ids_replace_local_ones() {
    use tidemail_db::types::SendState;
    let h = backfilled().await;
    let ticket = h.engine.queue_send(mail("Ann <ann@example.com>")).unwrap();
    let t = ticket.thread_id;
    assert!(in_label(&h.ro, t, "SENT"));
    assert_eq!(send_state(&h.ro, t), Some(SendState::Sending));
    assert_eq!(
        count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id LIKE 'local-%'"),
        1
    );
    assert_eq!(h.engine.status().sends.len(), 1);
    assert!(tidemail_db::read::get_body(&h.ro, tidemail_db::read::get_thread(&h.ro, t).unwrap().unwrap().messages[0].id)
        .unwrap()
        .is_some_and(|b| b.text.contains("usual place")));
    secs(9).await;
    assert!(h.gmail.st().sent.is_empty());
    secs(2).await;
    let raw = String::from_utf8(h.gmail.st().sent[0].clone()).unwrap();
    assert!(raw.contains("To: \"Ann\" <ann@example.com>\r\n"));
    assert!(raw.contains("Subject: Lunch\r\n"));
    // Same local thread, now with Gmail's ids; no outbox row left.
    assert_eq!(thread_id(&h.ro, "st1"), t);
    assert_eq!(send_state(&h.ro, t), None);
    assert_eq!(count(&h.ro, "SELECT count(*) FROM outbox"), 0);
    assert_eq!(h.engine.status().sends.len(), 0);
    assert_eq!(*h.rec.sends.lock().unwrap(), [crate::SendOutcome::Sent]);
    // The next sync sees Gmail's copy and keeps one message.
    secs(30).await;
    assert_eq!(
        count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id IN ('sent1') OR gmail_id LIKE 'local-%'"),
        1
    );
    assert!(in_label(&h.ro, t, "SENT"));
}

#[tokio::test(start_paused = true)]
async fn undo_send_inside_window_sends_nothing_and_returns_the_mail() {
    let h = backfilled().await;
    let ticket = h.engine.queue_send(mail("ann@example.com")).unwrap();
    secs(3).await;
    let back = h.engine.cancel_send(ticket.outbox_id).unwrap();
    assert_eq!(unkeyed(back), Some(mail("ann@example.com")));
    assert_eq!(count(&h.ro, "SELECT count(*) FROM outbox"), 0);
    assert_eq!(
        count(&h.ro, &format!("SELECT count(*) FROM threads WHERE id = {}", ticket.thread_id)),
        0
    );
    secs(30).await;
    assert!(h.gmail.st().sent.is_empty());
}

#[tokio::test(start_paused = true)]
async fn offline_send_waits_then_goes_out() {
    use tidemail_db::types::SendState;
    let h = backfilled().await;
    h.gmail.st().offline = true;
    let ticket = h.engine.queue_send(mail("ann@example.com")).unwrap();
    secs(12).await;
    assert_eq!(send_state(&h.ro, ticket.thread_id), Some(SendState::Queued));
    let send = h.engine.status().sends[0].clone();
    assert!(send.retrying && send.can_undo);
    // Offline mail can still be taken back.
    assert_eq!(count(&h.ro, "SELECT attempts FROM outbox"), 0);
    h.gmail.st().offline = false;
    until(|| h.gmail.st().sent.len() == 1).await;
    until(|| count(&h.ro, "SELECT count(*) FROM outbox") == 0).await;
}

#[tokio::test(start_paused = true)]
async fn send_that_may_have_reached_gmail_cannot_be_taken_back() {
    use tidemail_db::types::SendState;
    let h = backfilled().await;
    h.gmail.st().fail_send = Some(ApiError::MaybeSent("timed out".into()));
    let ticket = h.engine.queue_send(mail("ann@example.com")).unwrap();
    secs(12).await;
    assert_eq!(send_state(&h.ro, ticket.thread_id), Some(SendState::Queued));
    assert_eq!(count(&h.ro, "SELECT attempts FROM outbox"), 1);
    assert!(h.engine.cancel_send(ticket.outbox_id).unwrap().is_none());
    h.gmail.st().fail_send = None;
    until(|| h.gmail.st().sent.len() == 1).await;
    until(|| count(&h.ro, "SELECT count(*) FROM outbox") == 0).await;
}

#[tokio::test(start_paused = true)]
async fn lost_answer_to_a_send_does_not_send_it_again() {
    let h = backfilled().await;
    // Gmail sends the message, but the answer is lost.
    h.gmail.st().send_then_fail = Some(ApiError::MaybeSent("timed out".into()));
    h.engine.queue_send(mail("ann@example.com")).unwrap();
    until(|| count(&h.ro, "SELECT count(*) FROM outbox WHERE maybe_sent_draft = 'd1'") == 1).await;
    // The sync sees that the draft is gone before the retry runs.
    until(|| count(&h.ro, "SELECT count(*) FROM drafts WHERE gmail_draft_id IS NULL") == 1).await;
    until_long(|| count(&h.ro, "SELECT count(*) FROM outbox") == 0).await;
    assert_eq!(draft_calls(&h), ["create d1", "send d1", "send d1"]);
    assert_eq!(h.gmail.st().sent.len(), 1);
    assert_eq!(*h.rec.sends.lock().unwrap(), [crate::SendOutcome::Sent]);
    // One copy (Gmail's), no draft left.
    secs(30).await;
    assert_eq!(
        count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'sent1' OR gmail_id LIKE 'local-%'"),
        1
    );
    assert_eq!(count(&h.ro, "SELECT count(*) FROM drafts"), 0);
}

#[tokio::test(start_paused = true)]
async fn failed_send_that_may_have_reached_gmail_can_only_be_retried() {
    let h = backfilled().await;
    // Gmail sends the message, but no try gets a clear answer.
    h.gmail.st().send_then_fail = Some(ApiError::MaybeSent("timed out".into()));
    let ticket = h.engine.queue_send(mail("ann@example.com")).unwrap();
    until(|| h.gmail.st().sent.len() == 1).await;
    h.gmail.st().fail_send = Some(ApiError::MaybeSent("503".into()));
    until_long(|| count(&h.ro, "SELECT attempts FROM outbox") == 2).await;
    h.gmail.st().fail_send = Some(ApiError::Other("403 refused".into()));
    until_long(|| !h.engine.status().failed_sends.is_empty()).await;
    // Editing it would make a second copy.
    let invalid = |r| matches!(r, Err(crate::Error::Invalid(_)));
    assert!(invalid(h.engine.cancel_send(ticket.outbox_id)));
    let draft = count(&h.ro, "SELECT id FROM drafts");
    assert!(invalid(h.engine.open_draft(draft)));
    // Retry finds the draft gone: it was sent.
    h.gmail.st().fail_send = None;
    h.engine.retry_send(ticket.outbox_id).unwrap();
    assert!(h.engine.cancel_send(ticket.outbox_id).unwrap().is_none());
    assert!(h.engine.open_draft(draft).unwrap().is_none());
    until(|| count(&h.ro, "SELECT count(*) FROM outbox") == 0).await;
    assert_eq!(h.gmail.st().sent.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn action_on_a_message_being_sent_waits_for_its_gmail_thread() {
    let h = backfilled().await;
    let ticket = h.engine.queue_send(mail("ann@example.com")).unwrap();
    let star = ActionRequest { thread_ids: vec![ticket.thread_id], kind: ActionKind::Star };
    let star = h.engine.apply_action(star).unwrap();
    secs(8).await;
    // Its undo window is over, but Gmail does not know the thread yet.
    assert!(h.gmail.st().modify_calls.is_empty());
    assert_eq!(pending(&h.engine.status()), 1);
    until(|| h.gmail.st().sent.len() == 1).await;
    until(|| h.gmail.labels_of("st1").contains("STARRED")).await;
    until(|| pending(&h.engine.status()) == 0).await;
    // Undo after that goes to the same thread.
    h.engine.undo_action(&star.action_ids).unwrap();
    until(|| !h.gmail.labels_of("st1").contains("STARRED")).await;
}

#[tokio::test(start_paused = true)]
async fn action_moves_to_the_copy_the_sync_stored_first() {
    let h = backfilled().await;
    let ticket = h.engine.queue_send(mail("ann@example.com")).unwrap();
    let star = ActionRequest { thread_ids: vec![ticket.thread_id], kind: ActionKind::Star };
    let star = h.engine.apply_action(star).unwrap();
    // The sync stores Gmail's copy before the send gets its answer.
    let mut copy = msg(950, 0, &["SENT"], 0, tidemail_db::now_ms());
    (copy.id, copy.thread_id) = ("sent1".into(), "st1".into());
    h.gmail.add(copy);
    h.engine.sync_now(None);
    until(|| count(&h.ro, "SELECT count(*) FROM threads WHERE gmail_id = 'st1'") == 1).await;
    assert!(h.gmail.st().sent.is_empty());
    until(|| h.gmail.st().sent.len() == 1).await;
    until(|| h.gmail.labels_of("st1").contains("STARRED")).await;
    let copy = thread_id(&h.ro, "st1");
    assert!(copy != ticket.thread_id && in_label(&h.ro, copy, "STARRED"));
    until(|| pending(&h.engine.status()) == 0).await;
    h.engine.undo_action(&star.action_ids).unwrap();
    assert!(!in_label(&h.ro, copy, "STARRED"));
    until(|| !h.gmail.labels_of("st1").contains("STARRED")).await;
}

#[tokio::test(start_paused = true)]
async fn undo_send_takes_the_actions_on_the_message_with_it() {
    let h = backfilled().await;
    let ticket = h.engine.queue_send(mail("ann@example.com")).unwrap();
    let star = ActionRequest { thread_ids: vec![ticket.thread_id], kind: ActionKind::Star };
    let star = h.engine.apply_action(star).unwrap();
    h.engine.cancel_send(ticket.outbox_id).unwrap().unwrap();
    assert_eq!(count(&h.ro, "SELECT count(*) FROM action_queue"), 0);
    // The next message gets the same thread row. The undo of the star has
    // nothing to do, and leaves that message alone.
    let next = h.engine.queue_send(mail("bob@example.com")).unwrap();
    assert_eq!(next.thread_id, ticket.thread_id);
    until(|| h.gmail.st().sent.len() == 1).await;
    until(|| count(&h.ro, "SELECT count(*) FROM outbox") == 0).await;
    h.engine.undo_action(&star.action_ids).unwrap();
    assert_eq!(count(&h.ro, "SELECT count(*) FROM action_queue"), 0);
}

#[tokio::test(start_paused = true)]
async fn undo_send_of_a_reply_keeps_the_actions_on_the_thread() {
    use tidemail_db::types::{ReplyKind, ReplyRef};
    let h = backfilled().await;
    let t = thread_id(&h.ro, "t2");
    act(&h, &[t], ActionKind::Archive);
    let reply = ReplyRef {
        kind: ReplyKind::Reply,
        thread_id: t,
        in_reply_to: String::new(),
        references: String::new(),
        quote: String::new(),
        source_message: None,
    };
    let mut answer = mail("ann@example.com");
    answer.reply = Some(reply);
    let ticket = h.engine.queue_send(answer).unwrap();
    assert_eq!(ticket.thread_id, t);
    h.engine.cancel_send(ticket.outbox_id).unwrap().unwrap();
    assert_eq!(count(&h.ro, "SELECT count(*) FROM action_queue"), 1);
    until(|| !h.gmail.labels_of("t2").contains("INBOX")).await;
}

#[tokio::test(start_paused = true)]
async fn refused_send_whose_draft_is_then_deleted_goes_with_a_new_draft() {
    let h = backfilled().await;
    h.gmail.st().fail_send = Some(ApiError::Other("400 invalid".into()));
    h.engine.queue_send(mail("ann@example.com")).unwrap();
    until(|| draft_calls(&h) == ["create d1", "send d1"]).await;
    // Gmail said no, so a missing draft does not mean "sent".
    h.gmail.drop_draft("d1");
    h.gmail.st().fail_send = None;
    until_long(|| h.gmail.st().sent.len() == 1).await;
    until(|| count(&h.ro, "SELECT count(*) FROM outbox") == 0).await;
    assert_eq!(draft_calls(&h).last().map(String::as_str), Some("send d2"));
}

#[tokio::test(start_paused = true)]
async fn failed_send_shows_and_retries() {
    use tidemail_db::types::SendState;
    let h = backfilled().await;
    h.gmail.st().fail_send = Some(ApiError::Other("400 invalid".into()));
    let ticket = h.engine.queue_send(mail("ann@example.com")).unwrap();
    until_long(|| !h.engine.status().failed_sends.is_empty()).await;
    let failed = h.engine.status().failed_sends;
    assert_eq!((failed[0].id, failed[0].subject.as_str()), (ticket.outbox_id, "Lunch"));
    assert_eq!(send_state(&h.ro, ticket.thread_id), Some(SendState::Failed));
    h.gmail.st().fail_send = None;
    h.engine.retry_send(ticket.outbox_id).unwrap();
    until(|| h.gmail.st().sent.len() == 1).await;
}

#[tokio::test(start_paused = true)]
async fn bad_addresses_are_refused_before_queueing() {
    let h = backfilled().await;
    assert!(matches!(h.engine.queue_send(mail("bob")), Err(crate::Error::Invalid(_))));
    assert!(matches!(h.engine.queue_send(mail("")), Err(crate::Error::Invalid(_))));
    assert_eq!(count(&h.ro, "SELECT count(*) FROM outbox"), 0);
}

#[tokio::test(start_paused = true)]
async fn mail_queued_before_quit_goes_out_on_next_launch() {
    let g = FakeGmail::new();
    let h = setup(cfg(), true, g.clone());
    // First run: no network tasks (as if quit inside the undo window).
    let offline_run = Engine::start_on(Handle::current(), h.path.clone(), h.rec.clone(), None, cfg());
    offline_run.queue_send(mail("ann@example.com")).unwrap();
    drop(offline_run);
    // `h.engine` (the "next launch") picks it up once it is due.
    h.engine.inner.outbox_wake.notify_one();
    until(|| g.st().sent.len() == 1).await;
    until(|| count(&h.ro, "SELECT count(*) FROM outbox") == 0).await;
}

// ---- reply, reply all, forward (slice 2) ----

/// Backfilled mailbox plus thread `tr`: Ann writes to me and Bob, Cc Carl,
/// with a Reply-To list address.
async fn with_reply_thread() -> (H, i64) {
    let g = FakeGmail::new();
    big_mailbox(&g);
    let base = tidemail_db::now_ms();
    let mut m = msg(900, 0, &["INBOX"], 1, base);
    m.thread_id = "tr".into();
    m.from = "Ann Lee <ann@example.org>".into();
    m.to = "me@example.com, \"Lee, Bob\" <bob@example.org>".into();
    m.cc = "carl@example.org, Me <ME@example.com>".into();
    m.subject = "Lunch".into();
    m.text = Some("Noon?\nOr one?".into());
    g.add(m);
    let h = setup(cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    let t = thread_id(&h.ro, "tr");
    (h, t)
}

fn sent_in(c: &Connection, thread: i64) -> i64 {
    count(
        c,
        &format!(
            "SELECT count(*) FROM message_labels ml JOIN labels l ON l.id = ml.label_id \
             JOIN messages m ON m.id = ml.message_id WHERE l.gmail_id = 'SENT' AND m.thread_id = {thread}"
        ),
    )
}

#[tokio::test(start_paused = true)]
async fn reply_source_has_headers_and_fills_reply_all() {
    use tidemail_db::types::ReplyKind;
    let (h, t) = with_reply_thread().await;
    // As if stored before migration 0009: the reply fetches the original.
    h.ro.execute("DELETE FROM message_headers", []).unwrap();
    let src = h.engine.reply_source(t).await.unwrap();
    assert_eq!(src.headers.message_id, "<m900@fake>");
    assert_eq!(src.body, "Noon?\nOr one?");
    assert_eq!(count(&h.ro, "SELECT count(*) FROM message_headers"), 1);

    let all = crate::reply_mail(&src, ReplyKind::ReplyAll, "Tue, 24 Nov 2026 at 09:05");
    assert_eq!(all.to, "Ann Lee <ann@example.org>, \"Lee, Bob\" <bob@example.org>");
    assert_eq!(all.cc, "carl@example.org");
    assert_eq!(all.subject, "Re: Lunch");
    assert_eq!(all.body, "");
    let r = all.reply.as_ref().unwrap();
    assert_eq!((r.thread_id, r.in_reply_to.as_str()), (t, "<m900@fake>"));
    assert_eq!(r.references, "<m900@fake>");
    assert_eq!(
        r.quote,
        "On Tue, 24 Nov 2026 at 09:05, Ann Lee <ann@example.org> wrote:\n> Noon?\n> Or one?\n"
    );
    let one = crate::reply_mail(&src, ReplyKind::Reply, "x");
    assert_eq!((one.to.as_str(), one.cc.as_str()), ("Ann Lee <ann@example.org>", ""));
    let fwd = crate::reply_mail(&src, ReplyKind::Forward, "x");
    assert_eq!((fwd.to.as_str(), fwd.subject.as_str()), ("", "Fwd: Lunch"));
    assert!(fwd.body.contains("---------- Forwarded message ---------\nFrom: Ann Lee <ann@example.org>\n"));
    assert!(fwd.body.contains("Cc: carl@example.org, Me <ME@example.com>\n\nNoon?\nOr one?\n"));
    assert!(fwd.reply.unwrap().quote.is_empty());
}

#[tokio::test(start_paused = true)]
async fn reply_goes_into_the_thread_with_threading_headers() {
    use tidemail_db::types::ReplyKind;
    let (h, t) = with_reply_thread().await;
    let src = h.engine.reply_source(t).await.unwrap();
    let mut mail = crate::reply_mail(&src, ReplyKind::Reply, "Tue");
    mail.body = "Noon works.".into();
    let ticket = h.engine.queue_send(mail).unwrap();
    // The copy sits in the original thread; SENT is on it alone.
    assert_eq!(ticket.thread_id, t);
    assert_eq!(count(&h.ro, &format!("SELECT count(*) FROM messages WHERE thread_id = {t}")), 2);
    assert_eq!(sent_in(&h.ro, t), 1);
    secs(11).await;
    assert_eq!(h.gmail.st().sent_threads, vec![Some("tr".to_string())]);
    let raw = String::from_utf8(h.gmail.st().sent[0].clone()).unwrap();
    assert!(raw.contains("Subject: Re: Lunch\r\nIn-Reply-To: <m900@fake>\r\nReferences: <m900@fake>\r\n"));
    assert!(raw.contains("To: \"Ann Lee\" <ann@example.org>\r\n"));
    let (text, html) = mime_parts(&raw);
    assert_eq!(
        text,
        "Noon works.\r\n\r\nOn Tue, Ann Lee <ann@example.org> wrote:\r\n> Noon?\r\n> Or one?\r\n"
    );
    assert!(html.starts_with("<div dir=\"auto\"><p>Noon works.</p>\n</div><br><div class=\"gmail_quote\">"), "{html}");
    assert!(html.contains("Ann Lee &lt;ann@example.org&gt; wrote:<br></div><blockquote class=\"gmail_quote\""), "{html}");
    assert!(html.contains(">Noon?<br>\nOr one?</blockquote>"), "{html}");
    // The sent copy shows the HTML in the reader.
    let shown: String = h
        .ro
        .query_row(
            &format!(
                "SELECT b.html_sanitized FROM bodies b JOIN messages m ON m.id = b.message_id \
                 WHERE m.id = (SELECT max(id) FROM messages WHERE thread_id = {t})"
            ),
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(shown.contains("<blockquote class=\"gmail_quote\""), "{shown}");
    // Confirmed in place; the next sync keeps one copy, thread id unchanged.
    until(|| count(&h.ro, "SELECT count(*) FROM outbox") == 0).await;
    secs(30).await;
    assert_eq!(thread_id(&h.ro, "tr"), t);
    assert_eq!(count(&h.ro, &format!("SELECT count(*) FROM messages WHERE thread_id = {t}")), 2);
    assert_eq!(sent_in(&h.ro, t), 1);
}

#[tokio::test(start_paused = true)]
async fn undo_reply_keeps_the_original_thread() {
    use tidemail_db::types::{InboxGroup, ReplyKind};
    let (h, t) = with_reply_thread().await;
    let src = h.engine.reply_source(t).await.unwrap();
    let mail = crate::reply_mail(&src, ReplyKind::ReplyAll, "Tue");
    let group = || {
        let sql = "SELECT label_key FROM thread_labels WHERE thread_id = ?1 AND label_key LIKE 'INBOX/%'";
        h.ro.query_row(sql, [t], |r| r.get::<_, String>(0)).unwrap()
    };
    write::set_sender_group(&h.ro, "ann@example.org", Some(InboxGroup::Bulk)).unwrap();
    assert_eq!(group(), "INBOX/bulk");
    let ticket = h.engine.queue_send(mail.clone()).unwrap();
    assert_eq!(group(), "INBOX/main", "you wrote in it");
    assert_eq!(unkeyed(h.engine.cancel_send(ticket.outbox_id).unwrap()), Some(mail));
    assert_eq!(group(), "INBOX/bulk");
    assert_eq!(count(&h.ro, "SELECT count(*) FROM written_to"), 0);
    assert_eq!(count(&h.ro, &format!("SELECT count(*) FROM messages WHERE thread_id = {t}")), 1);
    assert_eq!(sent_in(&h.ro, t), 0);
}

#[tokio::test(start_paused = true)]
async fn reply_gmail_puts_in_a_new_thread_moves_out() {
    use tidemail_db::types::ReplyKind;
    let (h, t) = with_reply_thread().await;
    let src = h.engine.reply_source(t).await.unwrap();
    let mut mail = crate::reply_mail(&src, ReplyKind::Reply, "Tue");
    mail.subject = "Different".into();
    h.gmail.st().send_new_thread = true;
    h.engine.queue_send(mail).unwrap();
    until(|| count(&h.ro, "SELECT count(*) FROM outbox") == 0).await;
    // The original keeps its Gmail id and message; the copy has its own thread.
    assert_eq!(thread_id(&h.ro, "tr"), t);
    assert_eq!(count(&h.ro, &format!("SELECT count(*) FROM messages WHERE thread_id = {t}")), 1);
    let new = thread_id(&h.ro, "st1");
    assert_ne!(new, t);
    assert!(in_label(&h.ro, new, "SENT"));
    assert!(!in_label(&h.ro, t, "SENT"));
}

// ---- local drafts (slice 3) ----

/// The mail without its draft key and revision (queue_send fills them).
fn unkeyed(m: Option<tidemail_db::types::OutgoingMail>) -> Option<tidemail_db::types::OutgoingMail> {
    m.map(|m| tidemail_db::types::OutgoingMail {
        draft_key: String::new(),
        draft_rev: 0,
        ..m
    })
}

fn draft(key: &str, rev: i64, body: &str) -> tidemail_db::types::OutgoingMail {
    tidemail_db::types::OutgoingMail {
        body: body.into(),
        draft_key: key.into(),
        draft_rev: rev,
        ..mail("ann@example.com")
    }
}

fn drafts(c: &Connection) -> Vec<tidemail_db::types::DraftRow> {
    tidemail_db::read::list_drafts(c, None).unwrap()
}

#[tokio::test(start_paused = true)]
async fn draft_keeps_the_newest_revision() {
    let h = backfilled().await;
    h.engine.save_draft(&draft("k", 2, "second")).unwrap();
    // A slower, older save lands last: ignored.
    h.engine.save_draft(&draft("k", 1, "first")).unwrap();
    let d = drafts(&h.ro);
    assert_eq!(d.len(), 1);
    assert_eq!((d[0].snippet.as_str(), d[0].to.as_str()), ("second", "ann@example.com"));
    let opened = h.engine.open_draft(d[0].id).unwrap().unwrap();
    assert_eq!((opened.body.as_str(), opened.draft_key.as_str(), opened.draft_rev), ("second", "k", 2));
    h.engine.delete_draft("k").unwrap();
    assert!(drafts(&h.ro).is_empty());
}

#[tokio::test(start_paused = true)]
async fn reply_draft_marks_its_thread() {
    use tidemail_db::types::{ReplyKind, View};
    let (h, t) = with_reply_thread().await;
    let src = h.engine.reply_source(t).await.unwrap();
    let mail = tidemail_db::types::OutgoingMail {
        body: "Noon works".into(),
        draft_key: "r".into(),
        draft_rev: 1,
        ..crate::reply_mail(&src, ReplyKind::Reply, "Tue")
    };
    h.engine.save_draft(&mail).unwrap();
    let detail = tidemail_db::read::get_thread(&h.ro, t).unwrap().unwrap();
    assert_eq!(detail.drafts.len(), 1);
    assert!(detail.thread.has_draft);
    let inbox = View { label_key: "INBOX".into(), account_id: None };
    let page = tidemail_db::read::list_threads(&h.ro, &inbox, None, 100).unwrap();
    assert!(page.items.iter().find(|r| r.id == t).unwrap().has_draft);
    assert_eq!(page.items.iter().filter(|r| r.has_draft).count(), 1);
    // Reopened with its reply link (quote, threading ids).
    let back = h.engine.open_draft(detail.drafts[0].id).unwrap().unwrap();
    assert_eq!(back.reply, mail.reply);
}

#[tokio::test(start_paused = true)]
async fn discard_hides_undo_restores_then_it_is_deleted() {
    let h = backfilled().await;
    h.engine.save_draft(&draft("k", 1, "hello")).unwrap();
    h.engine.discard_draft(&draft("k", 2, "hello there")).unwrap();
    assert!(drafts(&h.ro).is_empty());
    let back = h.engine.restore_draft("k").unwrap().unwrap();
    assert_eq!(back.body, "hello there");
    assert_eq!(drafts(&h.ro).len(), 1);
    h.engine.discard_draft(&draft("k", 3, "hello there")).unwrap();
    secs(6).await;
    assert_eq!(h.engine.restore_draft("k").unwrap(), None);
    assert_eq!(count(&h.ro, "SELECT count(*) FROM drafts"), 0);
}

#[tokio::test(start_paused = true)]
async fn sent_draft_is_hidden_then_deleted_when_gmail_confirms() {
    let h = backfilled().await;
    h.engine.save_draft(&draft("k", 1, "hi")).unwrap();
    h.engine.queue_send(draft("k", 2, "hi")).unwrap();
    assert!(drafts(&h.ro).is_empty());
    // A save still in flight from before the send does not bring it back.
    h.engine.save_draft(&draft("k", 1, "hi")).unwrap();
    assert!(drafts(&h.ro).is_empty());
    until(|| h.gmail.st().sent.len() == 1).await;
    until(|| count(&h.ro, "SELECT count(*) FROM drafts") == 0).await;
}

#[tokio::test(start_paused = true)]
async fn undo_send_keeps_the_draft() {
    let h = backfilled().await;
    let ticket = h.engine.queue_send(draft("k", 2, "hi")).unwrap();
    let back = h.engine.cancel_send(ticket.outbox_id).unwrap().unwrap();
    assert_eq!(back.draft_key, "k");
    assert_eq!(drafts(&h.ro).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn failed_send_goes_back_to_drafts() {
    let h = backfilled().await;
    h.gmail.st().fail_send = Some(ApiError::Other("400 invalid".into()));
    let ticket = h.engine.queue_send(mail("ann@example.com")).unwrap();
    assert!(drafts(&h.ro).is_empty());
    until_long(|| !h.engine.status().failed_sends.is_empty()).await;
    // Only the last attempt reports.
    assert_eq!(*h.rec.sends.lock().unwrap(), [crate::SendOutcome::Failed]);
    let d = drafts(&h.ro);
    assert_eq!(d.len(), 1);
    assert!(d[0].failed);
    // Opening it takes it out of the outbox (and its local sent copy).
    let opened = h.engine.open_draft(d[0].id).unwrap().unwrap();
    assert_eq!(unkeyed(Some(opened)), Some(mail("ann@example.com")));
    assert_eq!(count(&h.ro, "SELECT count(*) FROM outbox"), 0);
    assert_eq!(
        count(&h.ro, &format!("SELECT count(*) FROM threads WHERE id = {}", ticket.thread_id)),
        0
    );
    let d = drafts(&h.ro);
    assert_eq!((d.len(), d[0].failed), (1, false));
}

// ---- Gmail drafts two-way sync (slice 4) ----

fn draft_calls(h: &H) -> Vec<String> {
    h.gmail.st().draft_calls.clone()
}

fn raw_of(h: &H, draft: &str) -> String {
    String::from_utf8(h.gmail.st().draft_raws[draft].clone()).unwrap()
}

#[tokio::test(start_paused = true)]
async fn draft_goes_to_gmail_after_idle_and_updates_in_place() {
    let h = backfilled().await;
    let rev = tidemail_db::now_ms();
    h.engine.save_draft(&draft("k", rev, "hi")).unwrap();
    secs(2).await;
    assert!(draft_calls(&h).is_empty());
    until(|| draft_calls(&h) == ["create d1"]).await;
    assert!(raw_of(&h, "d1").contains("Subject: Lunch\r\n"));
    let row = |c: &Connection| -> (String, String, Option<i64>) {
        c.query_row("SELECT gmail_draft_id, gmail_message_id, push_at FROM drafts", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap()
    };
    assert_eq!(row(&h.ro), ("d1".into(), "dm1-1".into(), None));
    // Typing again: one update after the next idle, same Gmail draft.
    h.engine.save_draft(&draft("k", rev + 1, "hi there")).unwrap();
    until(|| draft_calls(&h).len() == 2).await;
    assert_eq!(draft_calls(&h)[1], "update d1");
    assert_eq!(row(&h.ro).1, "dm1-1u");
    // The sync sees Gmail's draft message: not stored as mail, no second draft.
    secs(20).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id LIKE 'dm%'"), 0);
    assert_eq!(drafts(&h.ro).len(), 1);
    assert_eq!(draft_calls(&h).len(), 2);
}

#[tokio::test(start_paused = true)]
async fn draft_with_a_half_typed_address_stays_local() {
    let h = backfilled().await;
    let mail = tidemail_db::types::OutgoingMail {
        to: "ann@".into(),
        ..draft("k", tidemail_db::now_ms(), "hi")
    };
    h.engine.save_draft(&mail).unwrap();
    secs(20).await;
    assert!(draft_calls(&h).is_empty());
    assert_eq!(count(&h.ro, "SELECT count(*) FROM drafts WHERE push_at IS NULL"), 1);
}

#[tokio::test(start_paused = true)]
async fn draft_saved_to_gmail_is_sent_with_drafts_send() {
    let h = backfilled().await;
    let rev = tidemail_db::now_ms();
    h.engine.save_draft(&draft("k", rev, "hi")).unwrap();
    until(|| draft_calls(&h) == ["create d1"]).await;
    h.engine.queue_send(draft("k", rev + 1, "final")).unwrap();
    until(|| h.gmail.st().sent.len() == 1).await;
    assert_eq!(draft_calls(&h), ["create d1", "send d1"]);
    let raw = String::from_utf8(h.gmail.st().sent[0].clone()).unwrap();
    assert!(raw.contains("Subject: Lunch\r\n"));
    until(|| count(&h.ro, "SELECT count(*) FROM drafts") == 0).await;
    assert!(h.gmail.st().drafts.is_empty());
    // Gmail's sent message has a new id: stored once, as mail.
    secs(20).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'sent1'"), 1);
    assert_eq!(count(&h.ro, "SELECT count(*) FROM outbox"), 0);
}

#[tokio::test(start_paused = true)]
async fn status_follows_a_send() {
    let h = backfilled().await;
    h.gmail.st().slow_upload = true;
    let mail = OutgoingMail {
        to: "Ann <ann@example.com>, bob@example.com".into(),
        cc: "\"Rao, Cy\" <cy@example.com>".into(),
        ..draft("k", tidemail_db::now_ms(), "hi")
    };
    h.engine.queue_send(mail).unwrap();
    // The undo window: no upload yet.
    let s = h.engine.status().sends[0].clone();
    assert_eq!((&*s.subject, &*s.to), ("Lunch", "Ann, bob@example.com, Rao, Cy"));
    assert!(s.can_undo && !s.retrying && s.percent.is_none());
    h.rec.status.lock().unwrap().clear();
    until(|| count(&h.ro, "SELECT count(*) FROM outbox") == 0).await;
    secs(1).await;
    let mut seen: Vec<_> = h
        .rec
        .status
        .lock()
        .unwrap()
        .iter()
        .map(|s| s.sends.first().map(|send| (send.percent, send.can_undo)))
        .collect();
    seen.dedup();
    // Two uploads: the draft, then the send. Gone when it is sent.
    let seen: Vec<_> = match seen.split_last() {
        Some((None, rest)) => rest.iter().flatten().copied().filter(|(p, _)| p.is_some()).collect(),
        _ => panic!("still uploading: {seen:?}"),
    };
    assert_eq!(seen, [0, 25, 50, 75, 99].map(|p| (Some(p), false)));
}

#[tokio::test(start_paused = true)]
async fn draft_deleted_in_gmail_before_send_goes_with_a_new_draft() {
    let h = backfilled().await;
    let rev = tidemail_db::now_ms();
    h.engine.save_draft(&draft("k", rev, "hi")).unwrap();
    until(|| draft_calls(&h) == ["create d1"]).await;
    h.engine.queue_send(draft("k", rev + 1, "final")).unwrap();
    h.gmail.drop_draft("d1");
    until(|| h.gmail.st().sent.len() == 1).await;
    until(|| count(&h.ro, "SELECT count(*) FROM outbox") == 0).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM drafts"), 0);
}

#[tokio::test(start_paused = true)]
async fn discarded_draft_is_deleted_in_gmail_after_the_undo_window() {
    let h = backfilled().await;
    let rev = tidemail_db::now_ms();
    h.engine.save_draft(&draft("k", rev, "hi")).unwrap();
    until(|| draft_calls(&h) == ["create d1"]).await;
    // Undo inside the window: nothing happens in Gmail.
    h.engine.discard_draft(&draft("k", rev + 1, "hi")).unwrap();
    secs(2).await;
    assert!(h.engine.restore_draft("k").unwrap().is_some());
    secs(10).await;
    assert!(!draft_calls(&h).iter().any(|c| c.starts_with("delete")));
    h.engine.discard_draft(&draft("k", rev + 2, "hi")).unwrap();
    until(|| draft_calls(&h).iter().any(|c| c == "delete d1")).await;
    assert!(h.gmail.st().drafts.is_empty());
    until(|| count(&h.ro, "SELECT count(*) FROM drafts") == 0).await;
    assert_eq!(h.engine.restore_draft("k").unwrap(), None);
}

#[tokio::test(start_paused = true)]
async fn emptied_draft_is_deleted_in_gmail() {
    let h = backfilled().await;
    h.engine.save_draft(&draft("k", tidemail_db::now_ms(), "hi")).unwrap();
    until(|| draft_calls(&h) == ["create d1"]).await;
    h.engine.delete_draft("k").unwrap();
    assert!(drafts(&h.ro).is_empty());
    until(|| draft_calls(&h).iter().any(|c| c == "delete d1")).await;
    until(|| count(&h.ro, "SELECT count(*) FROM drafts") == 0).await;
}

fn gmail_draft(id: &str, thread: &str, subject: &str, html: &str) -> FakeMsg {
    FakeMsg {
        id: id.into(),
        thread_id: thread.into(),
        labels: label_set(&[]),
        date: tidemail_db::now_ms(),
        from: "me@example.com".into(),
        to: "zoe@example.org".into(),
        cc: "yan@example.org".into(),
        reply_to: String::new(),
        subject: subject.into(),
        html: Some(html.into()),
        text: None,
        attachments: vec![],
    }
}

#[tokio::test(start_paused = true)]
async fn gmail_drafts_come_in_follow_edits_and_go_when_deleted() {
    let (h, t) = with_reply_thread().await;
    // A new message and a reply in "tr", written in Gmail.
    h.gmail.put_draft("g1", gmail_draft("gm1", "gt1", "Plans", "<p>Hello <b>Zoe</b></p>"));
    h.gmail.put_draft("g2", gmail_draft("gm2", "tr", "Re: Lunch", "<p>One works</p>"));
    until(|| drafts(&h.ro).len() == 2).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id LIKE 'gm%'"), 0);
    let id_of = |subject: &str| -> i64 {
        h.ro.query_row("SELECT id FROM drafts WHERE subject = ?1", [subject], |r| r.get(0))
            .unwrap()
    };
    let new = h.engine.open_draft(id_of("Plans")).unwrap().unwrap();
    assert_eq!((new.to.as_str(), new.cc.as_str()), ("zoe@example.org", "yan@example.org"));
    assert!(new.body.contains("Hello") && new.body.contains("Zoe") && !new.body.contains('<'));
    assert!(new.simplified && new.reply.is_none());
    let reply = h.engine.open_draft(id_of("Re: Lunch")).unwrap().unwrap();
    assert_eq!(reply.reply.as_ref().map(|r| r.thread_id), Some(t));
    assert!(tidemail_db::read::get_thread(&h.ro, t).unwrap().unwrap().thread.has_draft);
    // Nothing goes back to Gmail for drafts that came from it.
    secs(10).await;
    assert!(draft_calls(&h).is_empty());

    // Edited in Gmail: same local draft, new text.
    h.gmail.put_draft("g1", gmail_draft("gm1b", "gt1", "Plans v2", "<p>Changed</p>"));
    until(|| count(&h.ro, "SELECT count(*) FROM drafts WHERE subject = 'Plans v2'") == 1).await;
    let edited = h.engine.open_draft(id_of("Plans v2")).unwrap().unwrap();
    assert_eq!(
        (edited.draft_key.as_str(), edited.body.as_str()),
        (new.draft_key.as_str(), "Changed")
    );
    assert_eq!(drafts(&h.ro).len(), 2);

    // Edited here: pushed to the same Gmail draft.
    let mine = tidemail_db::types::OutgoingMail {
        body: "Changed here".into(),
        draft_rev: edited.draft_rev + 1,
        simplified: false,
        ..edited
    };
    h.engine.save_draft(&mine).unwrap();
    until(|| draft_calls(&h) == ["update g1"]).await;
    assert_eq!(count(&h.ro, "SELECT sync_state FROM drafts WHERE subject = 'Plans v2'"), 0);
    secs(20).await;
    assert_eq!(drafts(&h.ro).len(), 2);

    // Deleted (or sent) in Gmail: gone here.
    h.gmail.drop_draft("g2");
    until(|| drafts(&h.ro).len() == 1).await;
    assert!(!tidemail_db::read::get_thread(&h.ro, t).unwrap().unwrap().thread.has_draft);
}

#[tokio::test(start_paused = true)]
async fn draft_messages_stored_before_slice_4_are_removed() {
    let g = FakeGmail::new();
    big_mailbox(&g);
    // Label m0 DRAFT, as an older build stored Gmail drafts as mail.
    let h = setup(cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    h.ro.execute(
        "INSERT OR IGNORE INTO labels (account_id, gmail_id, label_key, name, is_system) \
         VALUES (1, 'DRAFT', 'DRAFT', 'Drafts', 1)",
        [],
    )
    .unwrap();
    let label: i64 = h
        .ro
        .query_row("SELECT id FROM labels WHERE gmail_id = 'DRAFT'", [], |r| r.get(0))
        .unwrap();
    let m: i64 = h
        .ro
        .query_row("SELECT id FROM messages WHERE gmail_id = 'm0'", [], |r| r.get(0))
        .unwrap();
    h.ro.execute(
        "INSERT INTO message_labels (message_id, label_id) VALUES (?1, ?2)",
        [m, label],
    )
    .unwrap();
    // The next start imports drafts and drops it.
    let again = Engine::start_on(
        Handle::current(),
        h.path.clone(),
        h.rec.clone(),
        Some(Arc::new(FakeProvider {
            api: h.gmail.clone(),
            email: "me@example.com".into(),
        })),
        cfg(),
    );
    until(|| count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'm0'") == 0).await;
    drop(again);
}

// ---- attachments (slice 7) ----

fn src_file(h: &H, name: &str, data: &[u8]) -> PathBuf {
    let dir = h.dir.join("src");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, data).unwrap();
    p
}

fn outbox_dir(h: &H, key: &str) -> PathBuf {
    h.dir.join("outbox").join(key)
}

#[tokio::test(start_paused = true)]
async fn attached_files_are_copied_pushed_sent_and_swept() {
    let h = backfilled().await;
    let src = src_file(&h, "plan.pdf", b"%PDF-plan");
    let a = h.engine.attach_file("k".into(), src.clone()).await.unwrap();
    assert_eq!((a.filename.as_str(), a.mime_type.as_str(), a.size), ("plan.pdf", "application/pdf", 9));
    assert!(PathBuf::from(&a.path).starts_with(outbox_dir(&h, "k")));
    // Same name twice: two files.
    let b = h.engine.attach_file("k".into(), src.clone()).await.unwrap();
    assert_ne!(a.path, b.path);
    // The copy does not depend on the original.
    std::fs::remove_file(&src).unwrap();
    let rev = tidemail_db::now_ms();
    let with = tidemail_db::types::OutgoingMail {
        attachments: vec![a.clone()],
        ..draft("k", rev, "see file")
    };
    h.engine.save_draft(&with).unwrap();
    let id: i64 = h.ro.query_row("SELECT id FROM drafts", [], |r| r.get(0)).unwrap();
    assert_eq!(h.engine.open_draft(id).unwrap().unwrap().attachments, vec![a.clone()]);
    // Gmail's draft carries the file.
    until(|| draft_calls(&h) == ["create d1"]).await;
    let pushed = raw_of(&h, "d1");
    assert!(pushed.contains("Content-Type: multipart/mixed"), "{pushed}");
    assert!(pushed.contains("filename=\"plan.pdf\""));
    // An older write does not change the file list.
    h.engine.save_draft(&draft("k", rev - 1, "old")).unwrap();
    assert_eq!(h.engine.open_draft(id).unwrap().unwrap().attachments.len(), 1);

    h.engine
        .queue_send(tidemail_db::types::OutgoingMail { draft_rev: rev + 1, ..with })
        .unwrap();
    until(|| h.gmail.st().sent.len() == 1).await;
    let raw = String::from_utf8(h.gmail.st().sent[0].clone()).unwrap();
    use base64::Engine as _;
    assert!(raw.contains(&base64::engine::general_purpose::STANDARD.encode(b"%PDF-plan")));
    // Sent: the draft and its folder go; the copy (now with Gmail's id) is
    // marked for a full fetch, which lists its attachments.
    until(|| count(&h.ro, "SELECT count(*) FROM drafts") == 0).await;
    assert!(!outbox_dir(&h, "k").exists());
    assert_eq!(
        count(&h.ro, "SELECT count(*) FROM messages WHERE has_attachment = 1 AND gmail_id = 'sent1'"),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn attachments_over_25_mb_are_refused() {
    let h = backfilled().await;
    let big = tidemail_db::types::OutgoingAttachment {
        filename: "big.bin".into(),
        mime_type: "application/octet-stream".into(),
        size: crate::files::MAX_TOTAL,
        path: "nowhere".into(),
    };
    let small = tidemail_db::types::OutgoingAttachment { size: 1, ..big.clone() };
    let mail = tidemail_db::types::OutgoingMail {
        attachments: vec![big, small],
        ..draft("k", 1, "hi")
    };
    assert!(matches!(h.engine.queue_send(mail), Err(crate::Error::Invalid(_))));
    assert_eq!(count(&h.ro, "SELECT count(*) FROM outbox"), 0);
}

#[tokio::test(start_paused = true)]
async fn discarded_draft_files_go_after_the_undo_window() {
    let h = backfilled().await;
    let src = src_file(&h, "a.txt", b"a");
    let a = h.engine.attach_file("k".into(), src).await.unwrap();
    let mail = tidemail_db::types::OutgoingMail {
        attachments: vec![a],
        ..draft("k", 1, "hi")
    };
    h.engine.save_draft(&mail).unwrap();
    h.engine.discard_draft(&tidemail_db::types::OutgoingMail { draft_rev: 2, ..mail }).unwrap();
    assert!(outbox_dir(&h, "k").exists());
    secs(6).await;
    // The next draft write purges the discarded row and its files.
    h.engine.save_draft(&draft("other", 3, "x")).unwrap();
    assert!(!outbox_dir(&h, "k").exists());
    // A key with files but no row yet (compose has not saved) is kept.
    let b = h.engine.attach_file("fresh".into(), src_file(&h, "b.txt", b"b")).await.unwrap();
    h.engine.delete_draft("other").unwrap();
    assert!(PathBuf::from(&b.path).exists());
}

#[tokio::test(start_paused = true)]
async fn forward_carries_the_originals_files() {
    let h = backfilled().await;
    let message: i64 = h
        .ro
        .query_row(
            "SELECT message_id FROM attachments WHERE filename = 'report.pdf'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let files = h.engine.forward_attachments(message, "kf".into()).await.unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].filename, "report.pdf");
    assert_eq!(std::fs::read(&files[0].path).unwrap(), b"bytes-of-att3");
    assert!(PathBuf::from(&files[0].path).starts_with(outbox_dir(&h, "kf")));
    // Inline images are not forwarded.
    let inline: i64 = h
        .ro
        .query_row("SELECT message_id FROM attachments WHERE filename = 'sig.png'", [], |r| r.get(0))
        .unwrap();
    assert!(h.engine.forward_attachments(inline, "kg".into()).await.unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn gmail_draft_files_come_in() {
    let h = backfilled().await;
    let mut m = gmail_draft("gm1", "gt1", "Files", "<p>See</p>");
    m.attachments = vec![
        RemoteAttachment {
            part_id: "2".into(),
            filename: "notes.txt".into(),
            mime_type: "text/plain".into(),
            size: 5,
            data: Some(b"notes".to_vec()),
            ..Default::default()
        },
        RemoteAttachment {
            part_id: "3".into(),
            attachment_id: Some("big".into()),
            filename: "deck.pdf".into(),
            mime_type: "application/pdf".into(),
            size: 12,
            ..Default::default()
        },
    ];
    h.gmail.put_draft("g1", m);
    until(|| drafts(&h.ro).len() == 1).await;
    let id: i64 = h.ro.query_row("SELECT id FROM drafts", [], |r| r.get(0)).unwrap();
    let mail = h.engine.open_draft(id).unwrap().unwrap();
    let got: Vec<(String, Vec<u8>)> = mail
        .attachments
        .iter()
        .map(|a| (a.filename.clone(), std::fs::read(&a.path).unwrap()))
        .collect();
    assert_eq!(
        got,
        [("notes.txt".into(), b"notes".to_vec()), ("deck.pdf".into(), b"bytes-of-big".to_vec())]
    );
}

// ---- sign-out that keeps the mail (UX fixes item 2) ----

fn signed_out(c: &Connection) -> bool {
    c.query_row("SELECT signed_out FROM accounts", [], |r| r.get(0)).unwrap()
}

#[tokio::test(start_paused = true)]
async fn sign_out_keeping_mail_stops_sync_and_refuses_new_work() {
    let h = backfilled().await;
    h.engine.sign_out(1, true).await.unwrap();
    assert!(signed_out(&h.ro));
    assert_eq!(h.gmail.st().sign_outs, 1);
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 130);
    // No sync: new mail stays in Gmail.
    h.gmail.add(msg(500, 500, &["INBOX", "UNREAD"], 0, tidemail_db::now_ms()));
    secs(300).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 130);
    // New actions and mail are refused.
    let t = thread_id(&h.ro, "t1");
    let refused = h.engine.apply_action(ActionRequest {
        thread_ids: vec![t],
        kind: ActionKind::Archive,
    });
    assert!(matches!(refused, Err(crate::Error::SignedOut(_))));
    assert!(in_label(&h.ro, t, "INBOX"));
    assert!(matches!(
        h.engine.queue_send(mail("ann@example.com")),
        Err(crate::Error::SignedOut(_))
    ));
    // Signing in again continues from the stored history.
    h.engine.add_account().await.unwrap();
    assert!(!signed_out(&h.ro));
    until(|| count(&h.ro, "SELECT count(*) FROM messages") == 131).await;
}

#[tokio::test(start_paused = true)]
async fn sign_out_revokes_at_google_and_works_offline() {
    let h = backfilled().await;
    assert!(h.engine.sign_out(1, true).await.unwrap());
    assert_eq!(h.gmail.st().revokes, 1);
    // Offline: signed out here all the same; the caller learns that Google
    // still lists Tidemail.
    h.engine.add_account().await.unwrap();
    h.gmail.st().offline = true;
    assert!(!h.engine.sign_out(1, true).await.unwrap());
    assert!(signed_out(&h.ro));
    assert!(!h.engine.sign_out(1, false).await.unwrap());
    assert_eq!(count(&h.ro, "SELECT count(*) FROM accounts"), 0);
    assert_eq!(h.gmail.st().revokes, 1);
}

#[tokio::test(start_paused = true)]
async fn held_action_waits_for_sign_in() {
    let h = backfilled().await;
    let t = thread_id(&h.ro, "t1");
    h.engine
        .apply_action(ActionRequest {
            thread_ids: vec![t],
            kind: ActionKind::Archive,
        })
        .unwrap();
    h.engine.sign_out(1, true).await.unwrap();
    secs(60).await;
    assert!(h.gmail.st().modify_calls.is_empty());
    assert_eq!(count(&h.ro, "SELECT count(*) FROM action_queue"), 1);
    h.engine.add_account().await.unwrap();
    until(|| h.gmail.st().modify_calls.len() == 1).await;
}

#[tokio::test(start_paused = true)]
async fn mail_that_may_have_reached_gmail_is_held_until_sign_in() {
    let h = backfilled().await;
    h.gmail.st().fail_send = Some(ApiError::MaybeSent("timed out".into()));
    h.engine.queue_send(mail("ann@example.com")).unwrap();
    secs(12).await;
    assert_eq!(count(&h.ro, "SELECT attempts FROM outbox"), 1);
    h.gmail.st().fail_send = None;
    h.engine.sign_out(1, true).await.unwrap();
    // Not taken back (it may be in Gmail), not sent while signed out.
    assert_eq!(count(&h.ro, "SELECT count(*) FROM outbox"), 1);
    assert!(drafts(&h.ro).is_empty());
    secs(600).await;
    assert!(h.gmail.st().sent.is_empty());
    h.engine.add_account().await.unwrap();
    until(|| h.gmail.st().sent.len() == 1).await;
}

#[tokio::test(start_paused = true)]
async fn untried_mail_becomes_a_draft_on_sign_out() {
    let h = backfilled().await;
    h.engine.queue_send(mail("ann@example.com")).unwrap();
    assert!(drafts(&h.ro).is_empty());
    h.engine.sign_out(1, true).await.unwrap();
    assert_eq!(count(&h.ro, "SELECT count(*) FROM outbox"), 0);
    let d = drafts(&h.ro);
    assert_eq!(d.len(), 1);
    assert!(!d[0].failed);
    secs(60).await;
    assert!(h.gmail.st().sent.is_empty());
}

#[tokio::test(start_paused = true)]
async fn signed_out_account_does_not_sync_after_restart() {
    let h = backfilled().await;
    h.engine.sign_out(1, true).await.unwrap();
    h.gmail.add(msg(500, 500, &["INBOX"], 0, tidemail_db::now_ms()));
    let again = Engine::start_on(
        Handle::current(),
        h.path.clone(),
        h.rec.clone(),
        Some(Arc::new(FakeProvider {
            api: h.gmail.clone(),
            email: "me@example.com".into(),
        })),
        cfg(),
    );
    secs(300).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 130);
    drop(again);
}

#[tokio::test(start_paused = true)]
async fn failed_token_delete_keeps_the_account_signed_in() {
    let h = backfilled().await;
    h.gmail.st().fail_sign_out = true;
    assert!(h.engine.sign_out(1, true).await.is_err());
    assert!(h.engine.sign_out(1, false).await.is_err());
    assert_eq!(h.gmail.st().revokes, 0);
    assert!(!signed_out(&h.ro));
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 130);
    // Sync runs again.
    h.gmail.add(msg(500, 500, &["INBOX"], 0, tidemail_db::now_ms()));
    until(|| count(&h.ro, "SELECT count(*) FROM messages") == 131).await;
}

#[tokio::test(start_paused = true)]
async fn sign_out_with_delete_removes_downloaded_files() {
    let h = backfilled().await;
    let id: i64 =
        h.ro.query_row("SELECT id FROM attachments WHERE filename = 'report.pdf'", [], |r| r.get(0))
            .unwrap();
    let path = h.engine.download_attachment(id, Arc::default()).await.unwrap();
    assert!(path.exists());
    h.engine.sign_out(1, false).await.unwrap();
    assert!(!path.exists());
    assert_eq!(count(&h.ro, "SELECT count(*) FROM accounts"), 0);
}

#[tokio::test(start_paused = true)]
async fn sign_in_after_a_sign_out_mid_backfill_finishes_the_backfill() {
    let g = FakeGmail::new();
    big_mailbox(&g);
    g.st().offline_after_gets = Some(1);
    let h = setup(cfg(), true, g);
    until(|| count(&h.ro, "SELECT count(*) FROM messages") > 0).await;
    h.engine.sign_out(1, true).await.unwrap();
    assert!(!backfill_done(&h.ro));
    {
        let mut st = h.gmail.st();
        st.offline_after_gets = None;
        st.offline = false;
    }
    h.engine.add_account().await.unwrap();
    until(|| backfill_done(&h.ro)).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 130);
}

fn thread_project(ro: &Connection, tid: i64) -> Option<String> {
    ro.query_row("SELECT project FROM threads WHERE id = ?1", [tid], |r| r.get(0))
        .unwrap()
}

/// Creating a project offline queues the label creation with the action: both
/// threads work at once locally, then on reconnect Gmail creates `Projects/House`
/// once, promotes the local label, and applies the real label id to both threads.
#[tokio::test(start_paused = true)]
async fn offline_project_creation_syncs_and_promotes_multiple_threads() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    g.add(msg(1, 1, &["INBOX"], 1, base));
    g.add(msg(2, 2, &["INBOX"], 2, base));
    let h = setup(cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    let t1 = thread_id(&h.ro, "t1");
    let t2 = thread_id(&h.ro, "t2");

    h.gmail.st().offline = true;
    let ticket1 = act(&h, &[t1], ActionKind::SetProject { name: Some("House".into()) });
    act(&h, &[t2], ActionKind::SetProject { name: Some("House".into()) });

    // Local state updates immediately, without archiving either thread.
    assert!(in_label(&h.ro, t1, "p:house"));
    assert!(in_label(&h.ro, t2, "p:house"));
    assert!(in_label(&h.ro, t1, "INBOX"));
    assert_eq!(thread_project(&h.ro, t1).as_deref(), Some("House"));
    assert_eq!(thread_project(&h.ro, t2).as_deref(), Some("House"));
    assert_eq!(
        count(&h.ro, "SELECT count(*) FROM labels WHERE gmail_id LIKE 'local-%'"),
        1
    );

    // Wait past the undo delay while offline: nothing sent yet, no failed actions.
    secs(8).await;
    assert_eq!(count(&h.ro, "SELECT count(*) FROM action_queue WHERE failed = 0"), 2);

    // Back online: Gmail creates Projects/House once and labels both threads.
    h.gmail.st().offline = false;
    until(|| count(&h.ro, "SELECT count(*) FROM action_queue") == 0).await;

    let remote_id = h
        .gmail
        .st()
        .user_labels
        .iter()
        .find(|l| l.name == "Projects/House")
        .expect("project label created in Gmail")
        .id
        .clone();
    let creates = h
        .gmail
        .st()
        .other_calls
        .iter()
        .filter(|c| c.as_str() == "label create Projects/House")
        .count();
    assert_eq!(creates, 1, "created once for both offline threads");
    assert_eq!(
        count(&h.ro, "SELECT count(*) FROM labels WHERE gmail_id LIKE 'local-%'"),
        0
    );
    assert!(in_label(&h.ro, t1, &format!("u:1:{remote_id}")));
    assert!(in_label(&h.ro, t2, &format!("u:1:{remote_id}")));
    assert!(h.gmail.st().msgs.iter().all(|m| m.labels.contains(&remote_id)));

    // Post-window undo uses the promoted real label id to remove it from t1.
    h.engine.undo_action(&ticket1).unwrap();
    until(|| count(&h.ro, "SELECT count(*) FROM action_queue") == 0).await;
    assert!(!in_label(&h.ro, t1, "p:house"));
    assert_eq!(thread_project(&h.ro, t1), None);
    assert!(!h.gmail.st().msgs.iter().find(|m| m.id == "m1").unwrap().labels.contains(&remote_id));
}

/// In-window undo removes an orphaned local-only project; switching projects
/// replaces the previous one without archiving; a 409 conflict on reconnect
/// adopts the label Gmail already has.
#[tokio::test(start_paused = true)]
async fn offline_project_undo_replace_and_conflict_adopt() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    g.add(msg(1, 1, &["INBOX"], 1, base));
    g.add(msg(2, 2, &["INBOX"], 2, base));
    let h = setup(cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    let t1 = thread_id(&h.ro, "t1");
    let t2 = thread_id(&h.ro, "t2");

    // In-window undo removes the uncreated local label row cleanly.
    h.gmail.st().offline = true;
    let ticket = act(&h, &[t1], ActionKind::SetProject { name: Some("Temp".into()) });
    assert_eq!(count(&h.ro, "SELECT count(*) FROM labels WHERE name = 'Projects/Temp'"), 1);
    h.engine.undo_action(&ticket).unwrap();
    assert_eq!(count(&h.ro, "SELECT count(*) FROM labels WHERE name = 'Projects/Temp'"), 0);
    assert_eq!(thread_project(&h.ro, t1), None);

    // Offline create collides with a label created on another device: adopt it.
    act(&h, &[t1], ActionKind::SetProject { name: Some("Clash".into()) });
    h.gmail.st().user_labels.push(user_label("Label_77", "Projects/Clash", false));
    h.gmail.st().offline = false;
    until(|| count(&h.ro, "SELECT count(*) FROM action_queue") == 0).await;
    assert!(in_label(&h.ro, t1, "u:1:Label_77"));
    assert!(h.gmail.st().msgs.iter().find(|m| m.id == "m1").unwrap().labels.contains("Label_77"));

    // Replacing a project removes the old one and adds the new one, keeping INBOX.
    act(&h, &[t1], ActionKind::SetProject { name: Some("Next".into()) });
    until(|| count(&h.ro, "SELECT count(*) FROM action_queue") == 0).await;
    assert!(!in_label(&h.ro, t1, "p:clash"));
    assert!(in_label(&h.ro, t1, "p:next"));
    assert!(in_label(&h.ro, t1, "INBOX"));
    assert_eq!(thread_project(&h.ro, t1).as_deref(), Some("Next"));
    assert!(!h.gmail.st().msgs.iter().find(|m| m.id == "m1").unwrap().labels.contains("Label_77"));

    // A pending local project survives `sync_labels` and can be deleted locally while offline.
    h.gmail.st().offline = true;
    act(&h, &[t2], ActionKind::SetProject { name: Some("LocalOnly".into()) });
    // Even if Gmail does not have it yet, deleting locally cleans up label + queue.
    h.engine.delete_project("p:localonly".into()).await.unwrap();
    assert_eq!(count(&h.ro, "SELECT count(*) FROM labels WHERE name = 'Projects/LocalOnly'"), 0);
    assert_eq!(count(&h.ro, "SELECT count(*) FROM action_queue"), 0);
    assert_eq!(thread_project(&h.ro, t2), None);
}

/// Label -> project, rename (refusing taken names), end/reopen (new reply does
/// not reopen), and delete (keeps mail).
#[tokio::test(start_paused = true)]
async fn project_lifecycle_and_label_to_project() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    g.add(msg(1, 1, &["INBOX", "Label_1"], 1, base));
    g.add(msg(2, 2, &["INBOX"], 2, base));
    g.st().user_labels.push(user_label("Label_2", "Projects/Other", false));
    let h = setup(cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    let t1 = thread_id(&h.ro, "t1");
    let t2 = thread_id(&h.ro, "t2");

    // Turn existing label "Work" into a project: renamed in Gmail, mail stays.
    let key = h.engine.make_label_project(1, "u:1:Label_1".into()).await.unwrap();
    assert_eq!(key, "p:work");
    assert!(in_label(&h.ro, t1, "p:work"));
    assert_eq!(thread_project(&h.ro, t1).as_deref(), Some("Work"));
    assert!(h.gmail.st().user_labels.iter().any(|l| l.id == "Label_1" && l.name == "Projects/Work"));

    // Rename refuses an existing project name (case-insensitive).
    let err = h.engine.rename_project("p:work".into(), "other".into()).await.unwrap_err();
    assert!(matches!(err, crate::Error::Invalid(_)), "{err}");

    // Rename succeeds and updates thread keys and threads.project.
    let renamed = h.engine.rename_project("p:work".into(), "Jobs".into()).await.unwrap();
    assert_eq!(renamed, "p:jobs");
    assert!(!in_label(&h.ro, t1, "p:work"));
    assert!(in_label(&h.ro, t1, "p:jobs"));
    assert_eq!(thread_project(&h.ro, t1).as_deref(), Some("Jobs"));

    // End project: hidden in Gmail, threads keep label, assigning new thread refused.
    h.engine.set_project_ended("p:jobs".into(), true).await.unwrap();
    assert!(h.gmail.st().user_labels.iter().find(|l| l.id == "Label_1").unwrap().hidden);
    assert!(in_label(&h.ro, t1, "p:jobs"));
    let err = h
        .engine
        .apply_action(ActionRequest {
            thread_ids: vec![t2],
            kind: ActionKind::SetProject { name: Some("Jobs".into()) },
        })
        .unwrap_err();
    assert!(matches!(err, crate::Error::Invalid(_)), "{err}");

    // A new reply in Gmail does not reopen an ended project.
    h.gmail.add(msg(3, 1, &["INBOX", "Label_1"], 3, base + 10));
    until(|| count(&h.ro, "SELECT count(*) FROM messages WHERE gmail_id = 'm3'") == 1).await;
    let hidden: bool = h
        .ro
        .query_row("SELECT hidden FROM labels WHERE gmail_id = 'Label_1'", [], |r| r.get(0))
        .unwrap();
    assert!(hidden);

    // Reopen project.
    h.engine.set_project_ended("p:jobs".into(), false).await.unwrap();
    assert!(!h.gmail.st().user_labels.iter().find(|l| l.id == "Label_1").unwrap().hidden);

    // Delete project: removes Gmail label, threads lose only the project, mail stays.
    h.engine.delete_project("p:jobs".into()).await.unwrap();
    assert!(!in_label(&h.ro, t1, "p:jobs"));
    assert!(in_label(&h.ro, t1, "INBOX"));
    assert_eq!(thread_project(&h.ro, t1), None);
    assert_eq!(count(&h.ro, "SELECT count(*) FROM messages"), 3);
    assert!(!h.gmail.st().user_labels.iter().any(|l| l.id == "Label_1"));
}

/// A project is ended only when every account hides its label, matching the
/// picker: assigning a thread in an account whose label is hidden succeeds while
/// another account still has the project active, and fails once every account hides it.
#[tokio::test(start_paused = true)]
async fn project_active_in_one_account_allows_hidden_account_and_refuses_all_hidden() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    g.add(msg(1, 1, &["INBOX"], 1, base));
    g.st().user_labels.push(user_label("Label_H1", "Projects/House", false));
    let h = setup(cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    let t1 = thread_id(&h.ro, "t1");

    // Add a second account with a hidden `Projects/House` label and a thread `t2`.
    let t2 = {
        let conn = h.engine.inner.fg.lock().unwrap();
        let acc2 = tidemail_db::write::insert_account(
            &conn,
            &tidemail_db::write::NewAccount {
                email: "other@example.com",
                display_name: Some("Other"),
                color: "#2266aa",
                sort_order: 1,
            },
        )
        .unwrap();
        tidemail_db::write::upsert_label(&conn, acc2, "Label_H2", "Projects/House", false, None).unwrap();
        conn.execute(
            "UPDATE labels SET hidden = 1 WHERE account_id = ?1 AND gmail_id = 'Label_H2'",
            [acc2],
        )
        .unwrap();
        let inbox = tidemail_db::write::upsert_label(&conn, acc2, "INBOX", "INBOX", true, None).unwrap();
        let t2 = tidemail_db::write::ensure_thread(&conn, acc2, "t2").unwrap();
        let m2 = tidemail_db::write::insert_message(
            &conn,
            &tidemail_db::write::NewMessage {
                account_id: acc2,
                thread_id: t2,
                gmail_id: "m2",
                from_name: "Ann",
                from_email: "ann@example.com",
                to_text: "other@example.com",
                subject: "Hello",
                snippet: "Hi",
                internal_date: base,
                is_unread: true,
                is_starred: false,
                has_attachment: false,
                body_state: tidemail_db::types::BodyState::Missing,
            },
        )
        .unwrap();
        tidemail_db::write::set_message_labels(&conn, m2, &[inbox]).unwrap();
        tidemail_db::write::recompute_thread(&conn, t2).unwrap();
        t2
    };

    // Account 1 still has House active, so assigning in account 2 succeeds.
    h.engine
        .apply_action(ActionRequest {
            thread_ids: vec![t2],
            kind: ActionKind::SetProject {
                name: Some("House".into()),
            },
        })
        .unwrap();
    assert!(in_label(&h.ro, t2, "p:house"));
    assert_eq!(thread_project(&h.ro, t2).as_deref(), Some("House"));

    // Once account 1 also hides House, every account is hidden -> refused.
    h.engine
        .inner
        .fg
        .lock()
        .unwrap()
        .execute(
            "UPDATE labels SET hidden = 1 WHERE account_id = 1 AND gmail_id = 'Label_H1'",
            [],
        )
        .unwrap();
    let err = h
        .engine
        .apply_action(ActionRequest {
            thread_ids: vec![t1],
            kind: ActionKind::SetProject {
                name: Some("House".into()),
            },
        })
        .unwrap_err();
    assert!(matches!(err, crate::Error::Invalid(_)), "{err}");
}

/// One account cannot rename: the others get the old name back, so the project
/// stays whole and the next try is not refused because of the name.
#[tokio::test(start_paused = true)]
async fn failed_project_rename_changes_no_account() {
    let g = FakeGmail::new();
    g.st().user_labels.push(user_label("Label_H1", "Projects/House", false));
    let h = setup(cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    {
        let conn = h.engine.inner.fg();
        let other = NewAccount {
            email: "other@example.com",
            display_name: None,
            color: "#2266aa",
            sort_order: 1,
        };
        let other = write::insert_account(&conn, &other).unwrap();
        // Gmail does not have this label.
        write::upsert_label(&conn, other, "Label_H2", "Projects/House", false, None).unwrap();
    }
    let named = |name: &str| {
        count(&h.ro, &format!("SELECT count(*) FROM labels WHERE name = 'Projects/{name}'"))
    };
    for _ in 0..2 {
        let err = h.engine.rename_project("p:house".into(), "Home".into()).await.unwrap_err();
        assert!(matches!(err, crate::Error::Api(_)), "{err}");
        assert_eq!((named("House"), named("Home")), (2, 0));
        assert!(h.gmail.st().user_labels.iter().any(|l| l.name == "Projects/House"));
    }
}

/// If `sync_labels` promotes a `local-` project label between `send_one` reading
/// the queue row and `resolve_local_labels` looking up the row, `resolve_local_labels`
/// re-reads the updated queue payload and keeps the promoted Gmail id.
#[tokio::test(start_paused = true)]
async fn resolve_local_labels_recovers_id_after_concurrent_sync_promotion() {
    let g = FakeGmail::new();
    let base = tidemail_db::now_ms();
    g.add(msg(1, 1, &["INBOX"], 1, base));
    let h = setup(cfg(), true, g);
    until(|| backfill_done(&h.ro)).await;
    let t1 = thread_id(&h.ro, "t1");

    h.gmail.st().offline = true;
    let ids = act(&h, &[t1], ActionKind::SetProject { name: Some("Race".into()) });
    let aid = ids[0];

    // Snapshot the stale payload before `sync_labels` promotes `local-p:race`.
    let stale_json: String = h
        .ro
        .query_row("SELECT payload_json FROM action_queue WHERE id = ?1", [aid], |r| r.get(0))
        .unwrap();
    let stale: crate::actions::Payload = serde_json::from_str(&stale_json).unwrap();
    assert!(stale.op.add.iter().any(|g| tidemail_db::types::is_local_label(g)));

    // Simulate `sync_labels` promoting `local-p:race` -> `Label_99` in DB & queue.
    {
        let mut conn = h.engine.inner.fg.lock().unwrap();
        let tx = conn.transaction().unwrap();
        let synced = crate::store::sync_labels(
            &tx,
            1,
            &[user_label("Label_99", "Projects/Race", false)],
        )
        .unwrap();
        assert_eq!(synced.promoted, vec![("local-p:race".into(), "Label_99".into())]);
        tx.commit().unwrap();
    }

    // Now `resolve_local_labels` runs with the stale `op`: it must recover `Label_99`.
    let api: Arc<dyn crate::api::GmailApi> = h.gmail.clone();
    let (add, remove) = h
        .engine
        .inner
        .resolve_local_labels(&h.engine.inner.fg, aid, 1, &api, &stale.op)
        .await
        .unwrap();
    assert_eq!(add, vec!["Label_99".to_string()]);
    assert!(remove.is_empty());
}

/// The queue creates a project's label in Gmail after a rename has listed the
/// labels (another account answers first): the new name goes to Gmail too.
#[tokio::test(start_paused = true)]
async fn project_rename_reaches_a_label_created_meanwhile() {
    let h = backfilled().await;
    h.gmail.st().offline = true;
    act(&h, &[thread_id(&h.ro, "t1")], ActionKind::SetProject { name: Some("House".into()) });
    let inner = &h.engine.inner;
    let labels = inner.project_labels(&inner.fg(), "p:house").unwrap();
    h.gmail.st().offline = false;
    until(|| count(&h.ro, "SELECT count(*) FROM action_queue") == 0).await;
    let mut changed = Default::default();
    inner
        .patch_project_label(&labels[0], Some("Projects/Home"), None, &mut changed)
        .await
        .unwrap();
    assert!(h.gmail.st().user_labels.iter().any(|l| l.name == "Projects/Home"));
}

/// A confirmed rule puts new mail from its sender in the project, through
/// Gmail too. A thread in another project stays there; an ended project gets
/// nothing (ADR 0005).
#[tokio::test(start_paused = true)]
async fn rules_put_new_mail_in_active_projects() {
    let h = backfilled().await;
    let (t1, t2) = (thread_id(&h.ro, "t1"), thread_id(&h.ro, "t2"));
    act(&h, &[t1], ActionKind::SetProject { name: Some("House".into()) });
    act(&h, &[t2], ActionKind::SetProject { name: Some("Tax".into()) });
    until(|| count(&h.ro, "SELECT count(*) FROM action_queue") == 0).await;
    h.engine.set_project_ended("p:tax".into(), true).await.unwrap();
    tidemail_db::rules::set_rule(&h.ro, "ann@y.io", Some("House")).unwrap();
    tidemail_db::rules::set_rule(&h.ro, "@z.io", Some("Tax")).unwrap();

    let base = tidemail_db::now_ms();
    let from = |who: &str, i, thread| FakeMsg {
        from: format!("\"X\" <{who}>"),
        ..msg(i, thread, &["INBOX", "UNREAD"], 0, base)
    };
    h.gmail.add(from("ann@y.io", 700, 920));
    h.gmail.add(from("ann@y.io", 701, 2));
    h.gmail.add(from("bob@z.io", 702, 921));
    h.gmail.add(msg(703, 922, &["INBOX"], 0, base));
    until(|| count(&h.ro, "SELECT count(*) FROM threads WHERE project = 'House'") == 2).await;
    until(|| count(&h.ro, "SELECT count(*) FROM action_queue") == 0).await;

    let project = |t: &str| thread_project(&h.ro, thread_id(&h.ro, t));
    assert_eq!(project("t920").as_deref(), Some("House"));
    assert_eq!(project("t2").as_deref(), Some("Tax"));
    assert_eq!(project("t921"), None);
    assert_eq!(project("t922"), None);
    let house = h
        .gmail
        .st()
        .user_labels
        .iter()
        .find(|l| l.name == "Projects/House")
        .unwrap()
        .id
        .clone();
    assert!(h.gmail.st().msgs.iter().any(|m| m.id == "m700" && m.labels.contains(&house)));
}

/// Closed too long, so Gmail dropped the history: the full diff applies rules
/// to mail since the last sync. Older mail it finds stays where it is.
#[tokio::test(start_paused = true)]
async fn rules_apply_after_a_full_diff_to_new_mail_only() {
    let h = backfilled().await;
    let t1 = thread_id(&h.ro, "t1");
    act(&h, &[t1], ActionKind::SetProject { name: Some("House".into()) });
    until(|| count(&h.ro, "SELECT count(*) FROM action_queue") == 0).await;
    tidemail_db::rules::set_rule(&h.ro, "ann@y.io", Some("House")).unwrap();

    let last: i64 =
        h.ro.query_row("SELECT last_sync_at FROM sync_state", [], |r| r.get(0)).unwrap();
    let ann = |i, thread, age_min| FakeMsg {
        from: "\"Ann\" <ann@y.io>".into(),
        ..msg(i, thread, &["INBOX", "UNREAD"], age_min, last)
    };
    h.gmail.add(ann(700, 920, -60));
    h.gmail.add(ann(701, 921, 7 * DAY_MIN));
    h.gmail.expire_history();
    until(|| count(&h.ro, "SELECT count(*) FROM threads WHERE project = 'House'") == 2).await;
    assert_eq!(thread_project(&h.ro, thread_id(&h.ro, "t920")).as_deref(), Some("House"));
    assert_eq!(thread_project(&h.ro, thread_id(&h.ro, "t921")), None);
}
