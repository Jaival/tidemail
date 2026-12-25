//! Per-account sync loop: backfill (metadata pages, then bodies), live
//! `history.list` polling, full id diff, restore after failed actions.
//! Also the body prefetch worker.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tidemail_db::rusqlite::{params, Connection, OptionalExtension};
use tidemail_db::types::{is_local_label, AccountSyncState, ActionKind, ActionRequest, SyncError};
use tidemail_db::{rules, write};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::actions::reapply_pending;
use crate::api::{ApiError, Format, GmailApi, RemoteMessage};
use crate::store::{self, INLINE_MAX};
use crate::{drafts, Error, Inner, Result};

type Db = Arc<Mutex<Connection>>;

/// Labels compared by the full id diff to find messages whose labels changed.
const DIFF_LABELS: &[&str] = &["INBOX", "UNREAD", "STARRED", "TRASH", "SPAM"];
const BATCH: usize = 50;
/// Messages per transaction when label changes from the history are applied.
const LABEL_BATCH: usize = 500;
/// Bodies per step: they cost three times the metadata, and a poll waits for
/// the step to end.
const BODY_BATCH: usize = 20;
/// Wait after a failure; it doubles up to `MAX_WAIT`.
const FIRST_WAIT: Duration = Duration::from_secs(5);
const MAX_WAIT: Duration = Duration::from_secs(300);
/// Longest wait while offline. A try without a connection costs no quota, and
/// new mail must come soon after the connection is back.
const OFFLINE_WAIT: Duration = Duration::from_secs(30);
/// Time until a failed draft import runs again.
const IMPORT_RETRY: Duration = Duration::from_secs(60);

fn lock(db: &Db) -> std::sync::MutexGuard<'_, Connection> {
    db.lock().expect("db connection poisoned")
}

enum Step {
    /// More mail to list.
    More,
    /// More to do, but only message text: the account counts as synced.
    Background,
    Idle,
}

/// Threads and label keys touched by a batch; reconciled and announced at the end.
#[derive(Default)]
struct Affected {
    threads: BTreeSet<i64>,
    keys: BTreeSet<String>,
}

impl Affected {
    fn touch(&mut self, conn: &Connection, thread_id: i64) -> Result<()> {
        if self.threads.insert(thread_id) {
            self.keys.extend(store::thread_label_keys(conn, thread_id)?);
        }
        Ok(())
    }

    /// Re-apply pending actions on top of the remote state, recompute.
    fn reconcile(&mut self, conn: &Connection) -> Result<()> {
        for &t in &self.threads {
            reapply_pending(conn, t)?;
            if write::recompute_thread(conn, t)? {
                // Mail of ours moved other threads to another group.
                self.keys.extend(store::group_keys());
            }
            self.keys.extend(store::thread_label_keys(conn, t)?);
        }
        Ok(())
    }

    /// Tell the UI, if anything changed.
    fn announce(self, inner: &Inner) {
        if !self.threads.is_empty() {
            inner
                .notifier
                .data_changed(self.threads.into_iter().collect(), self.keys.into_iter().collect());
        }
    }
}

struct AccountLoop {
    inner: Arc<Inner>,
    id: i64,
    db: Db,
    wake: Arc<tokio::sync::Notify>,
    initialized: bool,
    last_poll: Option<Instant>,
    last_labels: Option<Instant>,
    /// Gmail drafts may have changed: run `drafts::import` (set at start,
    /// and when the sync sees a draft message change).
    drafts_stale: AtomicBool,
    /// The last import failed: not before this.
    import_after: Option<Instant>,
    /// Gmail ids of mail that polls found new, until its notifications are
    /// done. A poll that stops half way has stored a part: the next try does
    /// not see that part as new.
    arrived: BTreeSet<String>,
    /// Next draft push / delete (engine clock, ms).
    next_draft: Option<i64>,
}

pub async fn run_account(inner: Arc<Inner>, account_id: i64) {
    let db = match tidemail_db::open(&inner.db_path) {
        Ok(c) => Arc::new(Mutex::new(c)),
        Err(e) => {
            eprintln!("tidemail-sync: account {account_id}: cannot open db: {e}");
            return;
        }
    };
    let mut a = AccountLoop {
        wake: inner.account_wake(account_id),
        inner: inner.clone(),
        id: account_id,
        db,
        initialized: false,
        last_poll: None,
        last_labels: None,
        drafts_stale: AtomicBool::new(true),
        import_after: None,
        arrived: BTreeSet::new(),
        next_draft: None,
    };
    let mut backoff = FIRST_WAIT;
    loop {
        match a.step().await {
            Ok(Step::More) => {
                inner.set_state(account_id, AccountSyncState::Syncing);
                backoff = FIRST_WAIT;
                tokio::task::yield_now().await;
            }
            Ok(Step::Background) => {
                inner.set_state(account_id, AccountSyncState::Idle);
                backoff = FIRST_WAIT;
                tokio::task::yield_now().await;
            }
            Ok(Step::Idle) => {
                inner.set_state(account_id, AccountSyncState::Idle);
                backoff = FIRST_WAIT;
                let mut next = a.last_poll.map_or(Duration::ZERO, |t| {
                    inner.cfg.poll_interval.saturating_sub(t.elapsed())
                });
                if let Some(due) = a.next_draft {
                    let wait = (due - inner.clock.now_ms()).max(0) as u64;
                    next = next.min(Duration::from_millis(wait));
                }
                tokio::select! {
                    _ = tokio::time::sleep(next) => {}
                    _ = a.wake.notified() => {}
                }
            }
            Err(e) => {
                let (state, wait) = after_error(&e, backoff);
                eprintln!("tidemail-sync: account {account_id}: {e}");
                let at = inner.clock.now_ms();
                {
                    let mut checks = inner.checks.lock().expect("lock");
                    let check = checks.entry(account_id).or_default();
                    check.next = at + wait.as_millis() as i64;
                    check.failing_since.get_or_insert(at);
                    check.last_error = Some(SyncError { text: error_text(&e), at });
                }
                inner.set_state(account_id, state);
                inner.notifier.status_changed(inner.status());
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = a.wake.notified() => {}
                }
                backoff = (backoff * 2).min(MAX_WAIT);
            }
        }
    }
}

/// What a failed step does to the account: the state to show and the time to
/// wait. `backoff` grows with every failure in a row.
fn after_error(e: &Error, backoff: Duration) -> (AccountSyncState, Duration) {
    match e {
        Error::Api(ApiError::Offline(_)) => (AccountSyncState::Offline, backoff.min(OFFLINE_WAIT)),
        Error::Api(ApiError::Auth(_)) => {
            (AccountSyncState::AuthError, backoff.max(Duration::from_secs(60)))
        }
        _ => (AccountSyncState::Idle, backoff),
    }
}

/// A sync error for the Sync details panel.
fn error_text(e: &Error) -> String {
    match e {
        Error::Api(ApiError::Offline(_)) => "No connection to Gmail".into(),
        Error::Api(ApiError::Auth(_)) => "Google refused the sign-in".into(),
        Error::Api(ApiError::RateLimited) => "Gmail's rate limit is reached".into(),
        e => e.to_string().chars().take(200).collect(),
    }
}

impl AccountLoop {
    fn cfg(&self) -> &crate::Config {
        &self.inner.cfg
    }

    async fn step(&mut self) -> Result<Step> {
        let api = {
            let conn = lock(&self.db);
            self.inner.api_for(&conn, self.id)?
        };
        if !self.initialized {
            self.init(&*api).await?;
            self.initialized = true;
            self.last_labels = Some(Instant::now());
        }
        self.restore(&*api).await?;
        let now = self.inner.poll_now.lock().expect("lock").remove(&self.id);
        if now || self.last_labels.is_none_or(|t| t.elapsed() >= self.cfg().label_interval) {
            self.sync_labels(&*api).await?;
            self.last_labels = Some(Instant::now());
        }
        if now || self
            .last_poll
            .is_none_or(|t| t.elapsed() >= self.cfg().poll_interval)
        {
            self.poll(&*api).await?;
            self.last_poll = Some(Instant::now());
        }
        self.drafts(&*api).await?;
        // The first sync lists all mail, then fetches the recent bodies. With
        // a wider window the list can take hours: bodies of new mail go first.
        let now = self.inner.clock.now_ms();
        let recent = now - self.cfg().recent_bodies.as_millis() as i64;
        let wider = self.inner.is_wider_window(self.sync_from()?, now);
        if wider && self.body_batch(&*api, recent).await? {
            return Ok(Step::Background);
        }
        if self.backfill_page(&*api).await? {
            return Ok(Step::More);
        }
        if self.body_batch(&*api, recent).await?
            || self.body_batch(&*api, i64::MIN).await?
            || self.resanitize_batch(&*api).await?
        {
            return Ok(Step::Background);
        }
        Ok(Step::Idle)
    }

    async fn init(&self, api: &dyn GmailApi) -> Result<()> {
        let has_history: bool = {
            let conn = lock(&self.db);
            // A new account lists only the default window of recent mail.
            let from = self
                .cfg()
                .sync_window
                .map(|w| self.inner.clock.now_ms() - w.as_millis() as i64);
            conn.execute(
                "INSERT OR IGNORE INTO sync_state (account_id, sync_from) VALUES (?1, ?2)",
                params![self.id, from],
            )?;
            conn.query_row(
                "SELECT history_id IS NOT NULL FROM sync_state WHERE account_id = ?1",
                [self.id],
                |r| r.get(0),
            )?
        };
        // Read before listing, so changes during the backfill are not missed.
        // The total is refreshed on every start (status line progress).
        let profile = api.get_profile().await?;
        if !has_history {
            self.set_history(&profile.history_id)?;
        }
        lock(&self.db).execute(
            "UPDATE sync_state SET messages_total = ?2 WHERE account_id = ?1",
            params![self.id, profile.messages_total],
        )?;
        self.sync_labels(api).await
    }

    /// Gmail's history does not report label list changes: read the list.
    async fn sync_labels(&self, api: &dyn GmailApi) -> Result<()> {
        let labels = api.list_labels().await?;
        let changed = {
            let mut conn = lock(&self.db);
            let tx = conn.transaction()?;
            let changed = store::sync_labels(&tx, self.id, &labels)?;
            tx.commit()?;
            changed
        };
        for (old_gid, new_gid) in changed.promoted {
            self.inner.replace_recent_label(self.id, &old_gid, &new_gid);
        }
        if !changed.keys.is_empty() {
            self.inner.notifier.data_changed(changed.threads, changed.keys);
        }
        Ok(())
    }

    /// Oldest mail to list (epoch ms); `None`: all mail.
    fn sync_from(&self) -> Result<Option<i64>> {
        Ok(lock(&self.db).query_row(
            "SELECT sync_from FROM sync_state WHERE account_id = ?1",
            [self.id],
            |r| r.get(0),
        )?)
    }

    fn set_history(&self, history_id: &str) -> Result<()> {
        lock(&self.db).execute(
            "UPDATE sync_state SET history_id = ?2 WHERE account_id = ?1",
            params![self.id, history_id],
        )?;
        Ok(())
    }

    fn mark_synced(&self) -> Result<()> {
        let now = self.inner.clock.now_ms();
        lock(&self.db).execute(
            "UPDATE sync_state SET last_sync_at = ?2 WHERE account_id = ?1",
            params![self.id, now],
        )?;
        let next = now + self.cfg().poll_interval.as_millis() as i64;
        {
            let mut checks = self.inner.checks.lock().expect("lock");
            let check = checks.entry(self.id).or_default();
            check.next = next;
            check.failing_since = None;
        }
        self.inner.notifier.status_changed(self.inner.status());
        Ok(())
    }

    // ---- drafts (slice 4) ----

    async fn drafts(&mut self, api: &dyn GmailApi) -> Result<()> {
        let inner = &self.inner;
        let may_import = self.import_after.is_none_or(|t| Instant::now() >= t);
        if may_import && self.drafts_stale.swap(false, Ordering::Relaxed) {
            self.import_after = None;
            if let Err(e) = drafts::import(inner, &self.db, self.id, api).await {
                self.drafts_stale.store(true, Ordering::Relaxed);
                if matches!(e, Error::Api(ApiError::Offline(_) | ApiError::Auth(_))) {
                    return Err(e);
                }
                // Mail goes on without the drafts.
                eprintln!("tidemail-sync: account {}: draft import: {e}", self.id);
                self.import_after = Some(Instant::now() + IMPORT_RETRY);
                let error = SyncError { text: error_text(&e), at: inner.clock.now_ms() };
                inner.checks.lock().expect("lock").entry(self.id).or_default().last_error = Some(error);
                inner.notifier.status_changed(inner.status());
            }
        }
        drafts::delete_due(inner, &self.db, self.id, api).await?;
        drafts::push_due(inner, &self.db, self.id, api).await?;
        self.next_draft = drafts::next_due(&lock(&self.db), self.id)?;
        Ok(())
    }

    // ---- backfill ----

    /// One page of `messages.list` plus metadata for its new ids. True if work was done.
    async fn backfill_page(&self, api: &dyn GmailApi) -> Result<bool> {
        let cursor: Option<String> = lock(&self.db).query_row(
            "SELECT backfill_cursor FROM sync_state WHERE account_id = ?1",
            [self.id],
            |r| r.get(0),
        )?;
        if cursor.as_deref() == Some("done") {
            return Ok(false);
        }
        let token = cursor
            .as_deref()
            .and_then(|c| c.strip_prefix("meta:"))
            .filter(|t| !t.is_empty());
        let query = self.sync_from()?.map(window_query);
        let page = api.list_message_ids(None, query.as_deref(), token).await?;
        let new_ids: Vec<String> = {
            let conn = lock(&self.db);
            let mut st = conn
                .prepare_cached("SELECT 1 FROM messages WHERE account_id = ?1 AND gmail_id = ?2")?;
            let mut out = Vec::new();
            for m in &page.ids {
                if !st.exists(params![self.id, m.id])? {
                    out.push(m.id.clone());
                }
            }
            out
        };
        self.apply_remote(api, &new_ids, &[]).await?;

        let next = match &page.next_page_token {
            Some(t) => format!("meta:{t}"),
            None => "done".to_owned(),
        };
        let conn = lock(&self.db);
        conn.execute(
            "UPDATE sync_state SET backfill_cursor = ?2 WHERE account_id = ?1",
            params![self.id, next],
        )?;
        // Every page: the body pass must not fetch old bodies in between.
        self.apply_body_policy(&conn)?;
        Ok(true)
    }

    /// Bodies older than `Config::body_window` are deferred in accounts with more
    /// than `Config::body_policy_threshold` messages.
    fn apply_body_policy(&self, conn: &Connection) -> Result<()> {
        let total: i64 = conn.query_row(
            "SELECT count(*) FROM messages WHERE account_id = ?1",
            [self.id],
            |r| r.get(0),
        )?;
        if total as u64 > self.cfg().body_policy_threshold {
            let cutoff = self.inner.clock.now_ms() - self.cfg().body_window.as_millis() as i64;
            conn.execute(
                "UPDATE messages SET body_state = 2 WHERE account_id = ?1 AND body_state = 0 \
                 AND internal_date < ?2",
                params![self.id, cutoff],
            )?;
        }
        Ok(())
    }

    /// Fetch one batch of missing bodies of mail since `from` (epoch ms),
    /// newest first. True if work was done.
    async fn body_batch(&self, api: &dyn GmailApi, from: i64) -> Result<bool> {
        let rows: Vec<(i64, String)> = {
            let conn = lock(&self.db);
            let mut st = conn.prepare_cached(
                "SELECT id, gmail_id FROM messages WHERE account_id = ?1 AND body_state = 0 \
                 AND internal_date >= ?3 ORDER BY internal_date DESC LIMIT ?2",
            )?;
            let rows = st.query_map(params![self.id, BODY_BATCH as i64, from], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        if rows.is_empty() {
            return Ok(false);
        }
        let threads = store_bodies(&self.db, self.id, api, &rows).await?;
        self.inner.notifier.data_changed(threads, vec![]);
        self.inner.notifier.status_changed(self.inner.status());
        Ok(true)
    }

    /// Re-sanitize bodies stored by an older `SANITIZER_VERSION`: refetch the
    /// raw HTML (format=full), newest first, after backfill and body passes
    /// are done. Messages Gmail no longer has are deleted by `store_bodies`,
    /// so not the ones it does not have yet (`local-`).
    async fn resanitize_batch(&self, api: &dyn GmailApi) -> Result<bool> {
        let rows: Vec<(i64, String)> = {
            let conn = lock(&self.db);
            let mut st = conn.prepare_cached(
                "SELECT m.id, m.gmail_id FROM bodies b JOIN messages m ON m.id = b.message_id                  WHERE b.sanitizer_version < ?1 AND m.account_id = ?2 AND m.gmail_id NOT LIKE 'local-%'                  ORDER BY m.internal_date DESC LIMIT ?3",
            )?;
            let rows = st.query_map(
                params![tidemail_render::SANITIZER_VERSION, self.id, BODY_BATCH as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        if rows.is_empty() {
            return Ok(false);
        }
        let threads = store_bodies(&self.db, self.id, api, &rows).await?;
        self.inner.notifier.data_changed(threads, vec![]);
        Ok(true)
    }

    // ---- remote changes ----

    /// Fetch metadata for `ids` and store it; `deleted` and ids Gmail no
    /// longer knows are removed. Pending actions are re-applied on top.
    async fn apply_remote(
        &self,
        api: &dyn GmailApi,
        ids: &[String],
        deleted: &[String],
    ) -> Result<()> {
        let mut affected = Affected::default();
        for chunk in ids.chunks(BATCH) {
            let fetched = api.get_messages(chunk, Format::Metadata).await?;
            let mut labels = store::label_map(&lock(&self.db), self.id)?;
            if fetched
                .iter()
                .any(|m| m.label_ids.iter().any(|l| !labels.contains_key(l)))
            {
                self.sync_labels(api).await?;
                labels = store::label_map(&lock(&self.db), self.id)?;
            }
            let known: HashSet<&str> = fetched.iter().map(|m| m.id.as_str()).collect();
            let gone: Vec<&String> = chunk
                .iter()
                .filter(|id| !known.contains(id.as_str()))
                .collect();
            {
                let mut conn = lock(&self.db);
                // Draft messages are drafts (`drafts::import`), not mail. A
                // draft's message that changed or went: sent or edited
                // elsewhere.
                let mut stale = false;
                for m in &fetched {
                    stale |= m.label_ids.iter().any(|l| l == "DRAFT")
                        || drafts::is_draft_message(&conn, self.id, &m.id)?;
                }
                for g in &gone {
                    stale |= drafts::is_draft_message(&conn, self.id, g)?;
                }
                if stale {
                    self.drafts_stale.store(true, Ordering::Relaxed);
                }
                let tx = conn.transaction()?;
                for m in fetched.iter().filter(|m| !m.label_ids.iter().any(|l| l == "DRAFT")) {
                    if let Some(t) = thread_by_gmail(&tx, self.id, &m.thread_id)? {
                        affected.touch(&tx, t)?;
                    }
                    let t = store::ingest_meta(&tx, self.id, &labels, m)?;
                    affected.touch(&tx, t)?;
                }
                for g in gone {
                    self.delete_local(&tx, g, &mut affected)?;
                }
                affected.reconcile(&tx)?;
                tx.commit()?;
            }
        }
        if !deleted.is_empty() {
            let mut conn = lock(&self.db);
            for g in deleted {
                if drafts::is_draft_message(&conn, self.id, g)? {
                    self.drafts_stale.store(true, Ordering::Relaxed);
                }
            }
            let tx = conn.transaction()?;
            for g in deleted {
                self.delete_local(&tx, g, &mut affected)?;
            }
            affected.reconcile(&tx)?;
            tx.commit()?;
        }
        affected.announce(&self.inner);
        Ok(())
    }

    fn delete_local(
        &self,
        conn: &Connection,
        gmail_id: &str,
        affected: &mut Affected,
    ) -> Result<()> {
        let thread: Option<i64> = conn
            .prepare_cached(
                "SELECT thread_id FROM messages WHERE account_id = ?1 AND gmail_id = ?2",
            )?
            .query_row(params![self.id, gmail_id], |r| r.get(0))
            .optional()?;
        if let Some(t) = thread {
            affected.touch(conn, t)?;
            store::delete_message(conn, self.id, gmail_id)?;
        }
        Ok(())
    }

    /// Re-fetch Gmail state for threads whose actions failed or were dismissed,
    /// or that got mail before an undo. Mail Gmail does not have yet (`local-`)
    /// stays out: it would count as deleted there.
    async fn restore(&self, api: &dyn GmailApi) -> Result<()> {
        let threads: Vec<i64> = match self.inner.restore.lock().expect("lock").remove(&self.id) {
            Some(t) => t.into_iter().collect(),
            None => return Ok(()),
        };
        let ids: Vec<String> = {
            let conn = lock(&self.db);
            let mut out = Vec::new();
            for t in &threads {
                let mut st = conn.prepare_cached(
                    "SELECT gmail_id FROM messages WHERE thread_id = ?1 AND gmail_id NOT LIKE 'local-%'",
                )?;
                let rows = st.query_map([t], |r| r.get::<_, String>(0))?;
                for r in rows {
                    out.push(r?);
                }
            }
            out
        };
        if let Err(e) = self.apply_remote(api, &ids, &[]).await {
            self.inner
                .restore
                .lock()
                .expect("lock")
                .entry(self.id)
                .or_default()
                .extend(threads);
            return Err(e);
        }
        Ok(())
    }

    /// `history.list` since the stored id; 404 means a full id diff.
    async fn poll(&mut self, api: &dyn GmailApi) -> Result<()> {
        let start: Option<String> = lock(&self.db).query_row(
            "SELECT history_id FROM sync_state WHERE account_id = ?1",
            [self.id],
            |r| r.get(0),
        )?;
        let Some(start) = start else { return Ok(()) };
        // Per message: the last change of each label.
        let mut relabelled: BTreeMap<String, BTreeMap<String, bool>> = BTreeMap::new();
        let mut added = BTreeSet::new();
        let mut deleted = BTreeSet::new();
        let newest;
        let mut token: Option<String> = None;
        loop {
            match api.list_history(&start, token.as_deref()).await {
                Err(ApiError::HistoryExpired) => return self.full_diff(api).await,
                Err(e) => return Err(e.into()),
                Ok(p) => {
                    added.extend(p.added);
                    for d in p.label_changed {
                        let m = relabelled.entry(d.message_id).or_default();
                        m.extend(d.label_ids.into_iter().map(|l| (l, d.added)));
                    }
                    deleted.extend(p.deleted);
                    token = p.next_page_token;
                    if token.is_none() {
                        newest = p.history_id;
                        break;
                    }
                }
            }
        }
        // Project rules: all of it. A try that failed before the rules, also
        // one before a quit, may have stored a part.
        let fresh: Vec<String> = added.difference(&deleted).cloned().collect();
        // Notifications: what was not stored before.
        let unknown = self.unknown(&fresh)?;
        self.arrived.extend(unknown);
        // Newest first.
        let mut fetch: Vec<String> =
            added.iter().rev().filter(|id| !deleted.contains(*id)).cloned().collect();
        relabelled.retain(|id, _| !added.contains(id) && !deleted.contains(id));
        let deleted: Vec<String> = deleted.into_iter().collect();
        self.apply_remote(api, &[], &deleted).await?;
        fetch.extend(self.apply_label_changes(api, relabelled).await?);
        if fetch.len() > BATCH {
            self.inner.set_state(self.id, AccountSyncState::Syncing);
        }
        for chunk in fetch.chunks(BATCH) {
            self.apply_remote(api, chunk, &[]).await?;
        }
        // The first poll after start or sign-in only catches up.
        self.finish_sync(&newest, &fresh, self.last_poll.is_none())
    }

    /// The end of a poll and of a full diff, when their mail is stored:
    /// project rules for the new mail (`fresh`), the history id, notifications
    /// for `arrived` (not when `quiet`). A failure before the history id moves
    /// makes the next try list the same changes again, with `arrived` still
    /// full. When the id has moved, `arrived` is empty: nothing is announced
    /// twice.
    fn finish_sync(&mut self, history_id: &str, fresh: &[String], quiet: bool) -> Result<()> {
        self.apply_project_rules(fresh)?;
        let mail = if quiet { Vec::new() } else { self.new_inbox_mail(&self.arrived)? };
        self.set_history(history_id)?;
        self.arrived.clear();
        if !mail.is_empty() {
            self.inner.notifier.new_mail(mail);
        }
        self.mark_synced()
    }

    /// Put new received mail in the project its sender's rule names (ADR
    /// 0005), through the action queue like `p`. A thread already in a
    /// project stays; an ended project gets nothing.
    fn apply_project_rules(&self, gmail_ids: &[String]) -> Result<()> {
        if gmail_ids.is_empty() {
            return Ok(());
        }
        let targets = rules::new_mail_targets(&lock(&self.db), self.id, gmail_ids)?;
        for (name, thread_ids) in targets {
            let kind = ActionKind::SetProject { name: Some(name) };
            self.inner.apply_action(ActionRequest { thread_ids, kind })?;
        }
        Ok(())
    }

    /// Gmail ids not in the local store.
    fn unknown(&self, ids: &[String]) -> Result<Vec<String>> {
        let conn = lock(&self.db);
        let mut st = conn
            .prepare_cached("SELECT 1 FROM messages WHERE account_id = ?1 AND gmail_id = ?2")?;
        let mut out = Vec::new();
        for id in ids {
            if !st.exists(params![self.id, id])? {
                out.push(id.clone());
            }
        }
        Ok(out)
    }

    /// Apply label changes from the history to stored mail, without a fetch:
    /// "mark all as read" in Gmail reports every message of the mailbox. Mail
    /// that is not stored is skipped: it is older than the window, or the
    /// backfill still has to list it. Returns drafts' messages, to fetch.
    async fn apply_label_changes(
        &self,
        api: &dyn GmailApi,
        changes: BTreeMap<String, BTreeMap<String, bool>>,
    ) -> Result<Vec<String>> {
        let mut drafts = Vec::new();
        if changes.is_empty() {
            return Ok(drafts);
        }
        let mut labels = store::label_map(&lock(&self.db), self.id)?;
        if changes.values().flat_map(BTreeMap::keys).any(|l| !labels.contains_key(l)) {
            self.sync_labels(api).await?;
            labels = store::label_map(&lock(&self.db), self.id)?;
        }
        let changes: Vec<_> = changes.into_iter().collect();
        for chunk in changes.chunks(LABEL_BATCH) {
            let mut affected = Affected::default();
            {
                let mut conn = lock(&self.db);
                let tx = conn.transaction()?;
                for (gmail_id, change) in chunk {
                    if drafts::is_draft_message(&tx, self.id, gmail_id)? {
                        drafts.push(gmail_id.clone());
                        continue;
                    }
                    let row: Option<(i64, i64)> = tx
                        .prepare_cached(
                            "SELECT id, thread_id FROM messages WHERE account_id = ?1 AND gmail_id = ?2",
                        )?
                        .query_row(params![self.id, gmail_id], |r| Ok((r.get(0)?, r.get(1)?)))
                        .optional()?;
                    let Some((message, thread)) = row else { continue };
                    affected.touch(&tx, thread)?;
                    store::change_labels(&tx, self.id, thread, message, &labels, change)?;
                }
                affected.reconcile(&tx)?;
                tx.commit()?;
            }
            affected.announce(&self.inner);
        }
        Ok(drafts)
    }

    /// Of these stored messages, the unread ones in Main, oldest first. Updates
    /// and Bulk are quiet (ADR 0005).
    fn new_inbox_mail(&self, ids: &BTreeSet<String>) -> Result<Vec<crate::NewMail>> {
        let conn = lock(&self.db);
        let mut st = conn.prepare_cached(
            "SELECT m.thread_id, m.from_name, m.from_email, m.subject, m.internal_date \
             FROM messages m WHERE m.account_id = ?1 AND m.gmail_id = ?2 AND m.is_unread = 1 \
             AND EXISTS (SELECT 1 FROM message_labels ml JOIN labels l ON l.id = ml.label_id \
                         WHERE ml.message_id = m.id AND l.gmail_id = 'INBOX') \
             AND EXISTS (SELECT 1 FROM thread_labels tl \
                         WHERE tl.thread_id = m.thread_id AND +tl.label_key = 'INBOX/main')",
        )?;
        let mut out = Vec::new();
        for id in ids {
            let row = st
                .query_row(params![self.id, id], |r| {
                    let (name, email): (String, String) = (r.get(1)?, r.get(2)?);
                    Ok((
                        r.get::<_, i64>(4)?,
                        crate::NewMail {
                            account_id: self.id,
                            thread_id: r.get(0)?,
                            from: if name.is_empty() { email } else { name },
                            subject: r.get(3)?,
                        },
                    ))
                })
                .optional()?;
            out.extend(row);
        }
        out.sort_by_key(|(date, _)| *date);
        Ok(out.into_iter().map(|(_, m)| m).collect())
    }

    /// History expired: list all ids, fetch new, delete removed, refetch
    /// messages whose label membership differs for the tracked labels.
    async fn full_diff(&mut self, api: &dyn GmailApi) -> Result<()> {
        self.inner.set_state(self.id, AccountSyncState::Syncing);
        let history_id = api.get_profile().await?.history_id;
        let from = self.sync_from()?;
        let query = from.map(window_query);
        let remote = list_all(api, None, query.as_deref()).await?;
        // Stored mail older than the window is not in `remote`; it is not
        // deleted. A day of margin covers how Gmail rounds `after:`.
        let keep_before = from.map_or(i64::MIN, |f| f + 86_400_000);
        let (local, in_window): (HashSet<String>, HashSet<String>) = {
            let conn = lock(&self.db);
            let mut st = conn.prepare_cached(
                // Local sent copies (`outbox`) are not in Gmail yet.
                "SELECT gmail_id, internal_date FROM messages WHERE account_id = ?1                  AND gmail_id NOT LIKE 'local-%'",
            )?;
            let rows = st.query_map([self.id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            let (mut all, mut window) = (HashSet::new(), HashSet::new());
            for row in rows {
                let (id, date) = row?;
                if date > keep_before {
                    window.insert(id.clone());
                }
                all.insert(id);
            }
            (all, window)
        };
        let mut fetch: BTreeSet<String> = remote.difference(&local).cloned().collect();
        let removed: Vec<String> = in_window.difference(&remote).cloned().collect();
        for label in DIFF_LABELS {
            let differs = self.label_diff(api, label, query.as_deref()).await?;
            fetch.extend(differs.into_iter().filter(|id| remote.contains(id)));
        }
        let fetch: Vec<String> = fetch.into_iter().collect();
        self.apply_remote(api, &fetch, &removed).await?;
        // The user's labels after that: the inbox is right first. The stored
        // list can be minutes old, and a deleted label cannot be listed.
        self.sync_labels(api).await?;
        let own: Vec<String> = {
            let conn = lock(&self.db);
            let mut st = conn.prepare_cached(
                "SELECT gmail_id FROM labels WHERE account_id = ?1 AND is_system = 0",
            )?;
            let ids = st.query_map([self.id], |r| r.get(0))?;
            ids.collect::<std::result::Result<_, _>>()?
        };
        let mut fetch = BTreeSet::new();
        for label in own.iter().filter(|l| !is_local_label(l)) {
            let differs = self.label_diff(api, label, query.as_deref()).await?;
            fetch.extend(differs.into_iter().filter(|id| remote.contains(id)));
        }
        let fetch: Vec<String> = fetch.into_iter().collect();
        self.apply_remote(api, &fetch, &[]).await?;
        // Project rules: mail since the last good sync. By date, not by what
        // this run stored: a failed try may have stored a part, and the diff
        // can also list old mail that the backfill has not reached.
        let fresh: Vec<String> = {
            let conn = lock(&self.db);
            let mut st = conn.prepare_cached(
                "SELECT m.gmail_id FROM messages m JOIN sync_state s ON s.account_id = m.account_id \
                 WHERE m.account_id = ?1 AND m.internal_date > s.last_sync_at ORDER BY m.internal_date",
            )?;
            let ids = st.query_map([self.id], |r| r.get(0))?;
            ids.collect::<std::result::Result<_, _>>()?
        };
        self.finish_sync(&history_id, &fresh, true)
    }

    /// Messages that have `label` only in Gmail or only here.
    async fn label_diff(
        &self,
        api: &dyn GmailApi,
        label: &str,
        query: Option<&str>,
    ) -> Result<Vec<String>> {
        let remote = list_all(api, Some(label), query).await?;
        let conn = lock(&self.db);
        let mut st = conn.prepare_cached(
            "SELECT m.gmail_id FROM messages m JOIN message_labels ml ON ml.message_id = m.id \
             JOIN labels l ON l.id = ml.label_id WHERE m.account_id = ?1 AND l.gmail_id = ?2",
        )?;
        let rows = st.query_map(params![self.id, label], |r| r.get(0))?;
        let local: HashSet<String> = rows.collect::<std::result::Result<_, _>>()?;
        Ok(remote.symmetric_difference(&local).cloned().collect())
    }
}

fn thread_by_gmail(conn: &Connection, account_id: i64, gmail_thread: &str) -> Result<Option<i64>> {
    Ok(conn
        .prepare_cached("SELECT id FROM threads WHERE account_id = ?1 AND gmail_id = ?2")?
        .query_row(params![account_id, gmail_thread], |r| r.get(0))
        .optional()?)
}

/// Gmail search for mail newer than `from_ms`.
fn window_query(from_ms: i64) -> String {
    format!("after:{}", from_ms.div_euclid(1000))
}

async fn list_all(
    api: &dyn GmailApi,
    label: Option<&str>,
    query: Option<&str>,
) -> Result<HashSet<String>> {
    let mut out = HashSet::new();
    let mut token: Option<String> = None;
    loop {
        let page = api.list_message_ids(label, query, token.as_deref()).await?;
        out.extend(page.ids.into_iter().map(|m| m.id));
        token = page.next_page_token;
        if token.is_none() {
            return Ok(out);
        }
    }
}

/// Fetch `Format::Full` for local messages (`(row id, gmail id)`) and store
/// bodies. Messages Gmail no longer has are deleted. Returns touched thread ids.
async fn store_bodies(
    db: &Db,
    account_id: i64,
    api: &dyn GmailApi,
    rows: &[(i64, String)],
) -> Result<Vec<i64>> {
    let by_gmail: HashMap<&str, i64> = rows.iter().map(|(id, g)| (g.as_str(), *id)).collect();
    let ids: Vec<String> = rows.iter().map(|(_, g)| g.clone()).collect();
    let mut threads = BTreeSet::new();
    for chunk in ids.chunks(BATCH) {
        let fetched = api.get_messages(chunk, Format::Full).await?;
        // Inline cid: parts under 200 KB; bytes come inline or via get_attachment.
        let mut blobs: Vec<HashMap<String, Vec<u8>>> = Vec::with_capacity(fetched.len());
        for m in &fetched {
            blobs.push(inline_blobs(api, m).await);
        }
        let known: HashSet<&str> = fetched.iter().map(|m| m.id.as_str()).collect();
        let mut conn = lock(db);
        let tx = conn.transaction()?;
        for (m, b) in fetched.iter().zip(&blobs) {
            let Some(&mid) = by_gmail.get(m.id.as_str()) else {
                continue;
            };
            store::ingest_full(&tx, mid, m, b)?;
            let t: i64 =
                tx.query_row("SELECT thread_id FROM messages WHERE id = ?1", [mid], |r| {
                    r.get(0)
                })?;
            write::recompute_thread(&tx, t)?;
            threads.insert(t);
        }
        for g in chunk.iter().filter(|g| !known.contains(g.as_str())) {
            let t: Option<i64> = tx
                .query_row(
                    "SELECT thread_id FROM messages WHERE account_id = ?1 AND gmail_id = ?2",
                    params![account_id, g],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(t) = t {
                store::delete_message(&tx, account_id, g)?;
                write::recompute_thread(&tx, t)?;
                threads.insert(t);
            }
        }
        tx.commit()?;
    }
    Ok(threads.into_iter().collect())
}

/// The bytes to store with a message, by part: small parts with a `Content-ID`
/// (the HTML can show them, `is_inline` or not), and parts that come only with
/// the message, without an id to download them later.
pub(crate) async fn inline_blobs(api: &dyn GmailApi, m: &RemoteMessage) -> HashMap<String, Vec<u8>> {
    let mut out = HashMap::new();
    let Some(body) = &m.body else { return out };
    for a in body
        .attachments
        .iter()
        .filter(|a| (a.content_id.is_some() && a.size < INLINE_MAX) || a.attachment_id.is_none())
    {
        let data = match (&a.data, &a.attachment_id) {
            (Some(d), _) => Some(d.clone()),
            // One missing image must not fail the batch; the reader shows a broken image.
            (None, Some(att)) => {
                api.get_attachment(&m.id, att, &AtomicU64::default()).await.ok()
            }
            (None, None) => None,
        };
        if let Some(d) = data {
            out.insert(a.part_id.clone(), d);
        }
    }
    out
}

/// Worker that fetches the bodies of the messages `rx` names. With `retry` a
/// body that fails is tried again until it is stored, else it is dropped. The
/// opened messages need that: the reader asks once and shows "Loading
/// message…" until the body is there.
pub async fn body_loop(inner: Arc<Inner>, mut rx: mpsc::Receiver<i64>, retry: bool) {
    let db: Db = match tidemail_db::open(&inner.db_path) {
        Ok(c) => Arc::new(Mutex::new(c)),
        Err(e) => {
            eprintln!("tidemail-sync: prefetch cannot open db: {e}");
            return;
        }
    };
    // When to try again, and the wait after the next failure. Each message has
    // its own: one that always fails must not hold up the others.
    let mut failed: HashMap<i64, (Instant, Duration)> = HashMap::new();
    loop {
        let next = failed.iter().map(|(id, (at, _))| (*at, *id)).min();
        let ids = tokio::select! {
            // What the user opens now goes before the retries.
            biased;
            ids = next_ids(&mut rx) => match ids {
                Some(ids) => ids,
                None => return,
            },
            Some(id) = async {
                let (at, id) = next?;
                tokio::time::sleep_until(at).await;
                Some(id)
            } => vec![id],
        };
        match prefetch(&inner, &db, &ids).await {
            Ok(()) => failed.retain(|id, _| !ids.contains(id)),
            Err(e) => {
                eprintln!("tidemail-sync: prefetch: {e}");
                for id in ids.into_iter().filter(|_| retry) {
                    let backoff = failed.get(&id).map_or(FIRST_WAIT, |(_, wait)| *wait);
                    let again = Instant::now() + after_error(&e, backoff).1;
                    failed.insert(id, (again, (backoff * 2).min(MAX_WAIT)));
                }
            }
        }
    }
}

/// Waits for an id and takes the ones that came with it. `None`: the engine
/// is gone.
async fn next_ids(rx: &mut mpsc::Receiver<i64>) -> Option<Vec<i64>> {
    let mut ids = vec![rx.recv().await?];
    while ids.len() < BATCH {
        match rx.try_recv() {
            Ok(id) => ids.push(id),
            Err(_) => break,
        }
    }
    Some(ids)
}

async fn prefetch(inner: &Inner, db: &Db, ids: &[i64]) -> Result<()> {
    let mut per_account: HashMap<i64, Vec<(i64, String)>> = HashMap::new();
    {
        let conn = lock(db);
        let mut st = conn.prepare_cached(
            "SELECT account_id, gmail_id FROM messages WHERE id = ?1 AND body_state != 1 \
             AND account_id NOT IN (SELECT id FROM accounts WHERE signed_out = 1)",
        )?;
        for id in ids {
            if let Some((a, g)) = st
                .query_row([id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
                .optional()?
            {
                per_account.entry(a).or_default().push((*id, g));
            }
        }
    }
    for (account_id, rows) in per_account {
        let api = {
            let conn = lock(db);
            inner.api_for(&conn, account_id)?
        };
        let threads = store_bodies(db, account_id, &*api, &rows).await?;
        inner.notifier.data_changed(threads, vec![]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_and_wait_after_an_error() {
        let secs = Duration::from_secs;
        let of = |e: ApiError, backoff| after_error(&Error::Api(e), secs(backoff));
        assert_eq!(of(ApiError::Offline("x".into()), 5), (AccountSyncState::Offline, secs(5)));
        assert_eq!(of(ApiError::Offline("x".into()), 160), (AccountSyncState::Offline, secs(30)));
        assert_eq!(of(ApiError::Auth("x".into()), 5), (AccountSyncState::AuthError, secs(60)));
        assert_eq!(of(ApiError::Auth("x".into()), 160), (AccountSyncState::AuthError, secs(160)));
        assert_eq!(of(ApiError::RateLimited, 160), (AccountSyncState::Idle, secs(160)));
    }
}
