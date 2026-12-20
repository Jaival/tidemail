//! Sync engine: backfill, `history.list` polling, full id diff, action queue
//! (undo delay, reconciliation, failure), body prefetch.
//!
//! Gmail is reached only through the traits in [`api`]; the app crate adapts
//! `tidemail_gmail` to them. All SQL for the engine lives in [`store`] and
//! the modules here (move to `tidemail_db` on merge where shared).
//!
//! Threading: [`Engine`] methods are sync and use a foreground SQLite
//! connection. Background tasks (sender, one sync loop per account, prefetch)
//! run on tokio and each own a connection to the same WAL file.

mod actions;
pub mod api;
pub use reply::reply_mail;
#[cfg(test)]
mod fake;
mod drafts;
mod files;
mod labels;
mod outbox;
mod queue;
mod reply;
mod store;
mod syncer;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tidemail_db::rusqlite::{params, Connection, OptionalExtension};
use tidemail_db::types::{
    Account, AccountSync, AccountSyncState, ActionRequest, ActionTicket, Backfill, FailedAction,
    OutgoingAttachment, OutgoingMail, ReplySource, SendTicket, SyncError, SyncStatus,
};
use tokio::runtime::{Handle, Runtime};
use tokio::sync::{mpsc, Notify};

use crate::api::{ApiError, GmailApi, GmailProvider, Revoke};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Db(#[from] tidemail_db::Error),
    #[error(transparent)]
    Gmail(#[from] tidemail_gmail::Error),
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error("not found: {0}")]
    NotFound(String),
    /// Bad input from the user (an address that is not one); shown as is.
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
    /// The account was signed out with its mail kept (its email).
    #[error("{0} is signed out")]
    SignedOut(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Push channel to the UI. The app crate implements it with Tauri events.
pub trait Notifier: Send + Sync + 'static {
    /// Rows changed; the UI re-queries what is on screen.
    fn data_changed(&self, thread_ids: Vec<i64>, label_keys: Vec<String>);
    fn status_changed(&self, status: SyncStatus);
    /// A queued message was sent, or its last attempt failed. Retries
    /// (offline, sign-in, maybe sent) only change the status.
    fn send_finished(&self, _outcome: SendOutcome) {}
    /// Unread mail that just arrived in an inbox, found by a regular poll
    /// (not backfill, not a full id diff, not the first poll after start or
    /// sign-in).
    fn new_mail(&self, _mail: Vec<NewMail>) {}
}

/// A message for a "new mail" notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMail {
    pub account_id: i64,
    pub thread_id: i64,
    /// Sender name, else address.
    pub from: String,
    pub subject: String,
}

/// How a send ended, for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendOutcome {
    Sent,
    /// No more attempts: the message is back in Drafts as "Not sent".
    Failed,
}

/// Tunables. `Default` holds the spec values.
#[derive(Debug, Clone)]
pub struct Config {
    /// `history.list` poll period per account.
    pub poll_interval: Duration,
    /// Delay before an action's first send (the undo window). Twice as long
    /// for an action on more than one thread ("Archive all").
    pub undo_delay: Duration,
    /// Delay before a queued message is sent ("Undo send", ADR 0004: 10 s).
    pub send_delay: Duration,
    pub max_attempts: u32,
    /// Gmail's label list is read again after this long (it changes rarely,
    /// and the answer is the whole list), and on "Sync now".
    pub label_interval: Duration,
    /// An account counts as synced when its mail is listed and the bodies of
    /// this much recent mail are stored; older bodies follow in the background.
    pub recent_bodies: Duration,
    /// Above this many messages, bodies older than `body_window` are deferred
    /// (fetched when opened). Default: every account, 6 months (decided
    /// 2026-11-21: all metadata, recent bodies).
    pub body_policy_threshold: u64,
    pub body_window: Duration,
    /// A new account's backfill lists only this much recent mail; settings
    /// extend it (`Engine::extend_sync`). `None`: all mail. Default 183 days
    /// (decided 2026-11-21).
    pub sync_window: Option<Duration>,
    /// Message ids queued for prefetch before new ones are dropped.
    pub prefetch_queue: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(7),
            undo_delay: Duration::from_secs(5),
            send_delay: Duration::from_secs(10),
            max_attempts: 8,
            label_interval: Duration::from_secs(300),
            recent_bodies: Duration::from_secs(30 * 24 * 3600),
            body_policy_threshold: 0,
            body_window: Duration::from_secs(183 * 24 * 3600),
            sync_window: Some(Duration::from_secs(183 * 24 * 3600)),
            prefetch_queue: 512,
        }
    }
}

/// Wall time that follows tokio's clock, so paused-time tests can drive it.
pub(crate) struct Clock {
    base_ms: i64,
    start: tokio::time::Instant,
}

impl Clock {
    fn new() -> Self {
        Self {
            base_ms: tidemail_db::now_ms(),
            start: tokio::time::Instant::now(),
        }
    }
    pub fn now_ms(&self) -> i64 {
        self.base_ms + self.start.elapsed().as_millis() as i64
    }
}

async fn revoked(revoke: Option<Revoke>) -> bool {
    match revoke {
        Some(r) => r.await,
        None => true,
    }
}

pub(crate) struct Inner {
    pub db_path: PathBuf,
    pub notifier: Arc<dyn Notifier>,
    pub provider: Option<Arc<dyn GmailProvider>>,
    pub cfg: Config,
    pub clock: Clock,
    /// Foreground connection (Engine methods).
    pub fg: Mutex<Connection>,
    pub states: Mutex<HashMap<i64, AccountSyncState>>,
    /// Per account: next poll or retry (epoch ms), and the last error.
    pub checks: Mutex<HashMap<i64, (i64, Option<SyncError>)>>,
    /// Accounts to poll without waiting for `Config::poll_interval`.
    pub poll_now: Mutex<HashSet<i64>>,
    /// 0..=99 while a message uploads.
    pub send_percent: Mutex<Option<u8>>,
    pub sender_wake: Notify,
    pub outbox_wake: Notify,
    pub account_wake: Mutex<HashMap<i64, Arc<Notify>>>,
    /// Threads whose Gmail state must be re-fetched (failed / dismissed actions).
    pub restore: Mutex<HashMap<i64, HashSet<i64>>>,
    /// Recently created actions by ticket, for undo after the row is gone.
    pub recent: Mutex<VecDeque<actions::Ticket>>,
    pub prefetch_tx: mpsc::Sender<i64>,
    /// The opened message: its own worker, so it does not wait for prefetch.
    pub open_tx: mpsc::Sender<i64>,
    pub tasks: Mutex<HashMap<i64, tokio::task::JoinHandle<()>>>,
    pub handle: Handle,
    /// Draft keys with copied files but no draft row yet (`files::sweep`).
    pub fresh_keys: Mutex<HashSet<String>>,
}

pub struct Engine {
    inner: Arc<Inner>,
    runtime: Option<Runtime>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background();
        }
    }
}

impl Engine {
    /// Open own DB connections and start background tasks. Must return at
    /// once: it is on the cold-launch path. Without a Gmail provider the
    /// engine only applies actions locally (no network tasks run); use
    /// [`Engine::start_with`] to inject the provider.
    pub fn start(db_path: PathBuf, notifier: Arc<dyn Notifier>) -> Self {
        Self::start_with(db_path, notifier, None, Config::default())
    }

    /// Like [`Engine::start`] with the sign-in / API seam and tunables.
    /// Runs its tasks on its own small tokio runtime.
    pub fn start_with(
        db_path: PathBuf,
        notifier: Arc<dyn Notifier>,
        provider: Option<Arc<dyn GmailProvider>>,
        cfg: Config,
    ) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("tidemail-sync")
            .enable_all()
            .build()
            .expect("tokio runtime");
        let mut engine = Self::start_on(runtime.handle().clone(), db_path, notifier, provider, cfg);
        engine.runtime = Some(runtime);
        engine
    }

    /// Run on an existing tokio runtime (tests).
    pub fn start_on(
        handle: Handle,
        db_path: PathBuf,
        notifier: Arc<dyn Notifier>,
        provider: Option<Arc<dyn GmailProvider>>,
        cfg: Config,
    ) -> Self {
        let fg = tidemail_db::open(&db_path).expect("open database");
        let (prefetch_tx, prefetch_rx) = mpsc::channel(cfg.prefetch_queue.max(1));
        let (open_tx, open_rx) = mpsc::channel(cfg.prefetch_queue.max(1));
        let inner = Arc::new(Inner {
            db_path,
            notifier,
            provider,
            cfg,
            clock: Clock::new(),
            fg: Mutex::new(fg),
            states: Mutex::default(),
            checks: Mutex::default(),
            poll_now: Mutex::default(),
            send_percent: Mutex::default(),
            sender_wake: Notify::new(),
            outbox_wake: Notify::new(),
            account_wake: Mutex::default(),
            restore: Mutex::default(),
            recent: Mutex::default(),
            prefetch_tx,
            open_tx,
            tasks: Mutex::default(),
            handle: handle.clone(),
            fresh_keys: Mutex::default(),
        });
        // Files of drafts that went while the app was closed.
        inner.sweep_files(&inner.fg());
        if inner.provider.is_some() {
            let i = inner.clone();
            handle.spawn(async move {
                let ids: Vec<i64> = {
                    let conn = i.fg();
                    let Ok(mut st) = conn
                        .prepare("SELECT id FROM accounts WHERE signed_out = 0 ORDER BY sort_order")
                    else {
                        return;
                    };
                    let Ok(rows) = st.query_map([], |r| r.get(0)) else {
                        return;
                    };
                    rows.flatten().collect()
                };
                for id in ids {
                    i.spawn_account(id);
                }
                tokio::spawn(queue::run(i.clone(), queue::Queue::Actions));
                tokio::spawn(queue::run(i.clone(), queue::Queue::Outbox));
                tokio::spawn(syncer::prefetch_loop(i.clone(), prefetch_rx));
                tokio::spawn(syncer::prefetch_loop(i, open_rx));
            });
        }
        Self {
            inner,
            runtime: None,
        }
    }

    /// Apply locally at once, enqueue for Gmail with a 5 s undo delay.
    pub fn apply_action(&self, req: ActionRequest) -> Result<ActionTicket> {
        self.inner.apply_action(req)
    }

    /// Inside 5 s: delete the queue rows. Later: enqueue the inverse.
    pub fn undo_action(&self, action_ids: &[i64]) -> Result<()> {
        self.inner.undo_action(action_ids)
    }

    pub fn retry_failed(&self, action_id: i64) -> Result<()> {
        self.inner.retry_failed(action_id)
    }

    /// Store the sent copy (with `SENT`) and queue the message; it goes to
    /// Gmail after `Config::send_delay`, or on a later launch.
    pub fn queue_send(&self, mail: OutgoingMail) -> Result<SendTicket> {
        self.inner.queue_send(mail)
    }

    /// Undo send / edit a failed send: removes it from the queue and
    /// returns its fields. `None` when it is already on its way.
    pub fn cancel_send(&self, outbox_id: i64) -> Result<Option<OutgoingMail>> {
        self.inner.cancel_send(outbox_id)
    }

    pub fn retry_send(&self, outbox_id: i64) -> Result<()> {
        self.inner.retry_send(outbox_id)
    }

    /// Save compose's fields as the draft `mail.draft_key` (an older
    /// revision than the stored one is ignored).
    pub fn save_draft(&self, mail: &OutgoingMail) -> Result<()> {
        self.inner.save_draft(mail)
    }

    /// Delete a draft at once (compose closed empty).
    pub fn delete_draft(&self, key: &str) -> Result<()> {
        self.inner.delete_draft(key)
    }

    /// Save and hide a draft; it is deleted after the undo window.
    pub fn discard_draft(&self, mail: &OutgoingMail) -> Result<()> {
        self.inner.discard_draft(mail)
    }

    /// Undo a discard; returns the draft, or `None` when it is gone.
    pub fn restore_draft(&self, key: &str) -> Result<Option<OutgoingMail>> {
        self.inner.restore_draft(key)
    }

    /// The draft's fields for compose (a failed send leaves the outbox).
    pub fn open_draft(&self, draft_id: i64) -> Result<Option<OutgoingMail>> {
        self.inner.open_draft(draft_id)
    }

    pub fn dismiss_failed(&self, action_id: i64) -> Result<()> {
        self.inner.dismiss_failed(action_id)
    }

    /// Fetch bodies for these messages soon (next 10 in the list). Ids beyond
    /// the bounded queue are dropped.
    pub fn prefetch_bodies(&self, message_ids: &[i64]) {
        for id in message_ids {
            if self.inner.prefetch_tx.try_send(*id).is_err() {
                break;
            }
        }
    }

    /// Fetch the body of the message on screen now.
    pub fn fetch_body(&self, message_id: i64) {
        let _ = self.inner.open_tx.try_send(message_id);
    }

    pub fn status(&self) -> SyncStatus {
        self.inner.status()
    }

    /// Check every syncing account now, also one that waits after an error.
    pub fn sync_now(&self) {
        let ids: Vec<i64> = self.inner.tasks.lock().expect("lock").keys().copied().collect();
        for id in ids {
            self.inner.poll_now.lock().expect("lock").insert(id);
            self.inner.set_state(id, AccountSyncState::Syncing);
            self.inner.account_wake(id).notify_one();
        }
    }

    /// Download older mail: the backfill lists back to `from` (epoch ms;
    /// `None`: all mail). Only widens the window. The backfill starts again
    /// from the newest page and skips ids already stored.
    pub fn extend_sync(&self, account_id: i64, from: Option<i64>) -> Result<()> {
        let changed = self.inner.fg().execute(
            "UPDATE sync_state SET sync_from = ?2, backfill_cursor = NULL \
             WHERE account_id = ?1 AND sync_from IS NOT NULL AND (?2 IS NULL OR ?2 < sync_from)",
            params![account_id, from],
        )?;
        if changed > 0 {
            self.inner.notifier.status_changed(self.inner.status());
            self.inner.account_wake(account_id).notify_one();
        }
        Ok(())
    }

    /// Set the account's signature (compose adds it when it opens).
    pub fn set_signature(&self, account_id: i64, signature: &str) -> Result<()> {
        tidemail_db::write::set_signature(&self.inner.fg(), account_id, signature)?;
        Ok(())
    }

    /// Browser sign-in, insert the account, start its backfill.
    pub async fn add_account(&self) -> Result<Account> {
        let inner = self.inner.clone();
        inner
            .handle
            .clone()
            .spawn(async move { inner.add_account().await })
            .await
            .map_err(|e| Error::NotFound(e.to_string()))?
    }

    /// Sign out. `keep_mail`: the account stays, read-only, with its mail,
    /// drafts and files; sync stops and the token goes. Else as
    /// [`Self::remove_account`]. `false`: signed out here, but Google did not
    /// confirm that Tidemail's access ended (offline).
    pub async fn sign_out(&self, account_id: i64, keep_mail: bool) -> Result<bool> {
        if !keep_mail {
            return self.remove_account(account_id).await;
        }
        let inner = self.inner.clone();
        inner
            .handle
            .clone()
            .spawn(async move { Ok(revoked(inner.sign_out_keeping_mail(account_id)?).await) })
            .await
            .map_err(|e| Error::NotFound(e.to_string()))?
    }

    /// Delete the account, its mail, its downloaded attachments and its token.
    /// The result is as for [`Self::sign_out`].
    pub async fn remove_account(&self, account_id: i64) -> Result<bool> {
        let inner = self.inner.clone();
        inner
            .handle
            .clone()
            .spawn(async move { Ok(revoked(inner.remove_account(account_id)?).await) })
            .await
            .map_err(|e| Error::NotFound(e.to_string()))?
    }

    /// The last message of a thread with what a reply or forward needs;
    /// fetches it from Gmail when its headers or body are not stored.
    pub async fn reply_source(&self, thread_id: i64) -> Result<ReplySource> {
        let inner = self.inner.clone();
        inner
            .handle
            .clone()
            .spawn(async move { inner.reply_source(thread_id).await })
            .await
            .map_err(|e| Error::NotFound(e.to_string()))?
    }

    /// Copy a file into draft `draft_key` (compose's picker and drag-and-drop).
    pub async fn attach_file(&self, draft_key: String, src: PathBuf) -> Result<OutgoingAttachment> {
        let inner = self.inner.clone();
        inner
            .handle
            .clone()
            .spawn_blocking(move || inner.attach_file(&draft_key, &src))
            .await
            .map_err(|e| Error::NotFound(e.to_string()))?
    }

    /// The files of message `message_id` (not inline images), downloaded
    /// and copied into draft `draft_key`: a forward sends them.
    pub async fn forward_attachments(
        &self,
        message_id: i64,
        draft_key: String,
    ) -> Result<Vec<OutgoingAttachment>> {
        let inner = self.inner.clone();
        inner
            .handle
            .clone()
            .spawn(async move { inner.forward_attachments(message_id, &draft_key).await })
            .await
            .map_err(|e| Error::NotFound(e.to_string()))?
    }

    /// Create a user label in Gmail and here; returns its key. Online only.
    pub async fn create_label(&self, account_id: i64, name: String) -> Result<String> {
        let inner = self.inner.clone();
        self.on_engine(async move { inner.create_label(account_id, &name).await }).await
    }

    /// Rename a user label in Gmail and here. A name that exists is refused.
    pub async fn rename_label(&self, account_id: i64, label_key: String, name: String) -> Result<()> {
        let inner = self.inner.clone();
        self.on_engine(async move { inner.rename_label(account_id, &label_key, &name).await })
            .await
    }

    /// Hide a user label from the label list, in Gmail too, or show it.
    pub async fn set_label_hidden(&self, account_id: i64, label_key: String, hidden: bool) -> Result<()> {
        let inner = self.inner.clone();
        self.on_engine(async move { inner.set_label_hidden(account_id, &label_key, hidden).await })
            .await
    }

    /// Delete a user label in Gmail and here. No mail is deleted.
    pub async fn delete_label(&self, account_id: i64, label_key: String) -> Result<()> {
        let inner = self.inner.clone();
        self.on_engine(async move { inner.delete_label(account_id, &label_key).await }).await
    }

    /// Turn a regular user label into a project (`Projects/<name>`), keeping
    /// its mail and Gmail filters. Returns the new project key (`p:<lower>`).
    pub async fn make_label_project(&self, account_id: i64, label_key: String) -> Result<String> {
        let inner = self.inner.clone();
        self.on_engine(async move { inner.make_label_project(account_id, &label_key).await })
            .await
    }

    /// Rename a project (`Projects/<name>`) across every account that has it.
    /// Returns the new project key (`p:<lower>`).
    pub async fn rename_project(&self, project_key: String, name: String) -> Result<String> {
        let inner = self.inner.clone();
        self.on_engine(async move { inner.rename_project(&project_key, &name).await })
            .await
    }

    /// End a project (hide in Gmail and leave navigation/pickers) or reopen it.
    pub async fn set_project_ended(&self, project_key: String, ended: bool) -> Result<()> {
        let inner = self.inner.clone();
        self.on_engine(async move { inner.set_project_ended(&project_key, ended).await })
            .await
    }

    /// Delete a project's label in every account that has it. No mail is deleted.
    pub async fn delete_project(&self, project_key: String) -> Result<()> {
        let inner = self.inner.clone();
        self.on_engine(async move { inner.delete_project(&project_key).await })
            .await
    }

    /// Run on the engine's runtime (the caller may be on the UI's executor).
    async fn on_engine<T: Send + 'static>(
        &self,
        f: impl std::future::Future<Output = Result<T>> + Send + 'static,
    ) -> Result<T> {
        self.inner
            .handle
            .clone()
            .spawn(f)
            .await
            .map_err(|e| Error::NotFound(e.to_string()))?
    }

    /// Download to the attachment cache (with Mark-of-the-Web); returns the path.
    pub async fn download_attachment(
        &self,
        attachment_id: i64,
        received: Arc<AtomicU64>,
    ) -> Result<PathBuf> {
        let inner = self.inner.clone();
        inner
            .handle
            .clone()
            .spawn(async move { inner.download_attachment(attachment_id, &received).await })
            .await
            .map_err(|e| Error::NotFound(e.to_string()))?
    }
}

pub(crate) const ACCOUNT_COLORS: &[&str] = &[
    "#4f8cff", "#e5484d", "#30a46c", "#f5a524", "#8e4ec6", "#12a594", "#e93d82", "#6e56cf",
];

impl Inner {
    /// The Tidemail data folder (next to the database).
    pub fn data_dir(&self) -> PathBuf {
        self.db_path.parent().map(PathBuf::from).unwrap_or_default()
    }

    /// Delete outbox files of drafts that are gone. Logged, never fatal.
    pub fn sweep_files(&self, conn: &Connection) {
        let fresh = self.fresh_keys.lock().expect("lock").clone();
        if let Err(e) = files::sweep(&self.data_dir(), conn, &fresh) {
            eprintln!("tidemail-sync: outbox sweep: {e}");
        }
    }

    /// The draft row of `key` exists now: the sweep can rely on it.
    pub fn row_written(&self, key: &str) {
        self.fresh_keys.lock().expect("lock").remove(key);
    }

    fn attach_file(&self, key: &str, src: &Path) -> Result<OutgoingAttachment> {
        self.fresh_keys.lock().expect("lock").insert(key.to_owned());
        files::copy_in(&self.data_dir(), key, src)
    }

    async fn forward_attachments(&self, message_id: i64, key: &str) -> Result<Vec<OutgoingAttachment>> {
        let list: Vec<(i64, String, String)> = self
            .fg()
            .prepare_cached(
                "SELECT id, filename, mime_type FROM attachments WHERE message_id = ?1 \
                 AND is_inline = 0 AND filename != '' ORDER BY id",
            )?
            .query_map([message_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<_, _>>()?;
        self.fresh_keys.lock().expect("lock").insert(key.to_owned());
        let mut out = Vec::new();
        for (id, filename, mime) in list {
            let cached = self.download_attachment(id, &AtomicU64::default()).await?;
            let data = std::fs::read(&cached)?;
            out.push(files::write_in(&self.data_dir(), key, &filename, &mime, &data)?);
        }
        Ok(out)
    }

    pub fn fg(&self) -> MutexGuard<'_, Connection> {
        self.fg.lock().expect("fg connection poisoned")
    }

    pub fn account_wake(&self, account_id: i64) -> Arc<Notify> {
        self.account_wake
            .lock()
            .expect("lock")
            .entry(account_id)
            .or_default()
            .clone()
    }

    pub fn spawn_account(self: &Arc<Self>, account_id: i64) {
        let task = self
            .handle
            .spawn(syncer::run_account(self.clone(), account_id));
        self.tasks.lock().expect("lock").insert(account_id, task);
    }

    pub fn set_state(&self, account_id: i64, state: AccountSyncState) {
        let changed = self.states.lock().expect("lock").insert(account_id, state) != Some(state);
        if changed {
            self.notifier.status_changed(self.status());
        }
    }

    /// Wider than the default window (30 days of slack: the first sync of a
    /// big mailbox can run for days).
    pub fn is_wider_window(&self, from: Option<i64>, now: i64) -> bool {
        let default_from = self
            .cfg
            .sync_window
            .map(|w| now - w.as_millis() as i64 - 30 * 86_400_000);
        match (from, default_from) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some(f), Some(d)) => f < d,
        }
    }

    pub fn status(&self) -> SyncStatus {
        let states = self.states.lock().expect("lock").clone();
        let checks = self.checks.lock().expect("lock").clone();
        let send_percent = *self.send_percent.lock().expect("lock");
        let conn = self.fg();
        let q = || -> Result<SyncStatus> {
            let rows = conn
                .prepare_cached(
                    "SELECT a.id, s.last_sync_at, s.sync_from, \
                     s.account_id IS NOT NULL AND s.backfill_cursor IS NOT 'done' \
                     AND NOT a.signed_out, \
                     s.messages_total \
                     FROM accounts a LEFT JOIN sync_state s ON s.account_id = a.id \
                     ORDER BY a.sort_order, a.id",
                )?
                .query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                        r.get::<_, bool>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                    ))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let now = self.clock.now_ms();
            let mut accounts = Vec::with_capacity(rows.len());
            for (id, last, from, running, total) in rows {
                let percent = match (running, from) {
                    (false, _) => None,
                    // A window: how far back (newest first) the stored mail reaches.
                    (true, Some(from)) => {
                        let oldest: Option<i64> = conn
                            .prepare_cached(
                                "SELECT min(internal_date) FROM messages \
                                 WHERE account_id = ?1 AND internal_date >= ?2",
                            )?
                            .query_row(params![id, from], |r| r.get(0))?;
                        let span = (now - from).max(1);
                        Some(oldest.map_or(0, |o| (now - o).clamp(0, span) * 100 / span))
                    }
                    // All mail: stored against Gmail's total.
                    (true, None) => match total.filter(|t| *t > 0) {
                        None => None,
                        Some(t) => {
                            let stored: i64 = conn
                                .prepare_cached(
                                    "SELECT count(*) FROM messages WHERE account_id = ?1",
                                )?
                                .query_row([id], |r| r.get(0))?;
                            Some(stored * 100 / t)
                        }
                    },
                };
                let older = self.is_wider_window(from, now);
                let bodies_left = conn
                    .prepare_cached(
                        "SELECT count(*) FROM messages WHERE body_state = 0 AND account_id = ?1 \
                         AND NOT (SELECT signed_out FROM accounts WHERE id = ?1)",
                    )?
                    .query_row([id], |r| r.get(0))?;
                let (next_check_at, last_error) = match checks.get(&id) {
                    Some((at, error)) => (Some(*at), error.clone()),
                    None => (None, None),
                };
                accounts.push(AccountSync {
                    account_id: id,
                    state: states.get(&id).copied().unwrap_or(AccountSyncState::Idle),
                    last_sync_at: last,
                    sync_from: from,
                    backfill: percent.map(|p| Backfill {
                        percent: p.clamp(0, 99) as u8,
                        older,
                    }),
                    bodies_left,
                    next_check_at,
                    last_error,
                });
            }
            let pending: u32 = conn
                .prepare_cached("SELECT count(*) FROM action_queue WHERE failed = 0")?
                .query_row([], |r| r.get(0))?;
            let failed_actions = conn
                .prepare_cached(
                    "SELECT id, thread_id, payload_json, COALESCE(last_error, '') \
                     FROM action_queue WHERE failed = 1 ORDER BY id",
                )?
                .query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?
                .into_iter()
                .filter_map(|(id, thread_id, json, error)| {
                    let p: actions::Payload = serde_json::from_str(&json).ok()?;
                    Some(FailedAction {
                        id,
                        thread_id,
                        kind: p.kind,
                        error,
                    })
                })
                .collect();
            let (pending_sends, queued_offline, next_send_at, failed_sends) = outbox::status(&conn)?;
            Ok(SyncStatus {
                accounts,
                pending_actions: pending,
                failed_actions,
                pending_sends,
                queued_offline,
                next_send_at,
                send_percent,
                failed_sends,
            })
        };
        q().unwrap_or_default()
    }

    /// API handle for an account (by local id).
    pub fn api_for(
        &self,
        conn: &Connection,
        account_id: i64,
    ) -> std::result::Result<Arc<dyn GmailApi>, ApiError> {
        let provider = self
            .provider
            .as_ref()
            .ok_or_else(|| ApiError::Auth("no Gmail provider configured".into()))?;
        let email: String = conn
            .prepare_cached("SELECT email FROM accounts WHERE id = ?1")
            .and_then(|mut s| s.query_row([account_id], |r| r.get(0)))
            .map_err(|e| ApiError::Other(e.to_string()))?;
        provider.api(&email)
    }

    pub fn request_restore(&self, account_id: i64, thread_id: i64) {
        self.restore
            .lock()
            .expect("lock")
            .entry(account_id)
            .or_default()
            .insert(thread_id);
        self.account_wake(account_id).notify_one();
    }

    async fn add_account(self: Arc<Self>) -> Result<Account> {
        let provider = self
            .provider
            .clone()
            .ok_or_else(|| ApiError::Auth("no Gmail provider configured".into()))?;
        let signed = provider.sign_in().await?;
        let account = {
            let conn = self.fg();
            let existing = conn
                .prepare_cached("SELECT id FROM accounts WHERE email = ?1")?
                .query_row([&signed.email], |r| r.get::<_, i64>(0))
                .optional()?;
            let (id, fresh) = match existing {
                Some(id) => {
                    // Signed in again after a sign-out that kept the mail:
                    // sync continues from the stored history id. A backfill
                    // that was not done restarts its listing (page tokens
                    // expire; stored messages are skipped).
                    let was_out = conn
                        .prepare_cached("SELECT signed_out FROM accounts WHERE id = ?1")?
                        .query_row([id], |r| r.get::<_, bool>(0))?;
                    if was_out {
                        tidemail_db::write::set_signed_out(&conn, id, false)?;
                        conn.execute(
                            "UPDATE sync_state SET backfill_cursor = NULL \
                             WHERE account_id = ?1 AND backfill_cursor IS NOT 'done'",
                            [id],
                        )?;
                    }
                    (id, false)
                }
                None => {
                    let n: i64 =
                        conn.query_row("SELECT count(*) FROM accounts", [], |r| r.get(0))?;
                    let color = ACCOUNT_COLORS[n as usize % ACCOUNT_COLORS.len()];
                    let id = tidemail_db::write::insert_account(
                        &conn,
                        &tidemail_db::write::NewAccount {
                            email: &signed.email,
                            display_name: signed.display_name.as_deref(),
                            color,
                            sort_order: n,
                        },
                    )?;
                    (id, true)
                }
            };
            let account = tidemail_db::read::list_accounts(&conn)?
                .into_iter()
                .find(|a| a.id == id)
                .ok_or_else(|| Error::NotFound("account".into()))?;
            (account, fresh)
        };
        let (account, fresh) = account;
        if fresh || !self.tasks.lock().expect("lock").contains_key(&account.id) {
            self.spawn_account(account.id);
        }
        // Held actions and mail of a signed-out account can go now.
        self.sender_wake.notify_one();
        self.outbox_wake.notify_one();
        self.notifier.data_changed(vec![], vec![]);
        self.notifier.status_changed(self.status());
        Ok(account)
    }

    /// `Err(SignedOut)` when the account was signed out with its mail kept:
    /// it takes no actions and sends nothing until the user signs in.
    pub(crate) fn check_signed_in(conn: &Connection, account_id: i64) -> Result<()> {
        let row: Option<(bool, String)> = conn
            .prepare_cached("SELECT signed_out, email FROM accounts WHERE id = ?1")?
            .query_row([account_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        match row {
            Some((true, email)) => Err(Error::SignedOut(email)),
            _ => Ok(()),
        }
    }

    /// Stop sync, delete the token, mark the account. Unsent mail that can
    /// still be taken back returns to Drafts; mail that may have reached
    /// Gmail stays queued (held) and goes after the next sign-in.
    fn sign_out_keeping_mail(self: &Arc<Self>, account_id: i64) -> Result<Option<Revoke>> {
        let email: String = self
            .fg()
            .prepare_cached("SELECT email FROM accounts WHERE id = ?1")?
            .query_row([account_id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("account {account_id}")))?;
        if let Some(t) = self.tasks.lock().expect("lock").remove(&account_id) {
            t.abort();
        }
        let revoke = match self.provider.as_ref().map(|p| p.sign_out(&email)).transpose() {
            Ok(r) => r,
            Err(e) => {
                // Still signed in: keep syncing.
                self.spawn_account(account_id);
                return Err(e.into());
            }
        };
        tidemail_db::write::set_signed_out(&self.fg(), account_id, true)?;
        self.states.lock().expect("lock").remove(&account_id);
        let unsent: Vec<i64> = {
            let conn = self.fg();
            let mut st = conn.prepare_cached(
                "SELECT id FROM outbox WHERE account_id = ?1 AND failed = 0 AND attempts = 0",
            )?;
            let ids = st.query_map([account_id], |r| r.get(0))?;
            ids.collect::<std::result::Result<_, _>>()?
        };
        for id in unsent {
            // Its hidden draft shows again once the outbox row is gone.
            self.cancel_send(id)?;
        }
        self.notifier
            .data_changed(vec![], vec!["SENT".into(), crate::drafts::DRAFT.into()]);
        self.notifier.status_changed(self.status());
        Ok(revoke)
    }

    fn remove_account(self: &Arc<Self>, account_id: i64) -> Result<Option<Revoke>> {
        let email: Option<String> = self
            .fg()
            .prepare_cached("SELECT email FROM accounts WHERE id = ?1")?
            .query_row([account_id], |r| r.get(0))
            .optional()?;
        let task = self.tasks.lock().expect("lock").remove(&account_id);
        if let Some(t) = &task {
            t.abort();
        }
        // The token first: when that fails, nothing is deleted.
        let revoke = match (&self.provider, email) {
            (Some(p), Some(email)) => match p.sign_out(&email) {
                Ok(r) => Some(r),
                Err(e) => {
                    // An account signed out before had no sync to resume.
                    if task.is_some() {
                        self.spawn_account(account_id);
                    }
                    return Err(e.into());
                }
            },
            _ => None,
        };
        {
            let mut conn = self.fg();
            // Downloaded attachments of its mail go too.
            let files: Vec<String> = conn
                .prepare_cached(
                    "SELECT a.local_path FROM attachments a JOIN messages m ON m.id = a.message_id \
                     WHERE m.account_id = ?1 AND a.local_path IS NOT NULL",
                )?
                .query_map([account_id], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            for f in files {
                let _ = std::fs::remove_file(f);
            }
            let tx = conn.transaction()?;
            store::delete_account_fts(&tx, account_id)?;
            tx.execute("DELETE FROM accounts WHERE id = ?1", params![account_id])?;
            tx.commit()?;
        }
        self.states.lock().expect("lock").remove(&account_id);
        self.notifier.data_changed(vec![], vec![]);
        self.notifier.status_changed(self.status());
        Ok(revoke)
    }

    async fn download_attachment(
        &self,
        attachment_id: i64,
        received: &AtomicU64,
    ) -> Result<PathBuf> {
        struct Row {
            account_id: i64,
            message_id: i64,
            msg_gmail: String,
            att_gmail: Option<String>,
            filename: String,
            local: Option<String>,
            inline: Option<Vec<u8>>,
        }
        let row = {
            let conn = self.fg();
            let row = conn
                .prepare_cached(
                    "SELECT m.account_id, m.id, m.gmail_id, a.gmail_attachment_id, a.filename,                      a.local_path, b.data FROM attachments a JOIN messages m ON m.id = a.message_id                      LEFT JOIN inline_blobs b ON b.attachment_id = a.id WHERE a.id = ?1",
                )?
                .query_row([attachment_id], |r| {
                    Ok(Row {
                        account_id: r.get(0)?,
                        message_id: r.get(1)?,
                        msg_gmail: r.get(2)?,
                        att_gmail: r.get(3)?,
                        filename: r.get(4)?,
                        local: r.get(5)?,
                        inline: r.get(6)?,
                    })
                })
                .optional()?
                .ok_or_else(|| Error::NotFound(format!("attachment {attachment_id}")))?;
            row
        };
        let Row {
            account_id,
            message_id,
            msg_gmail,
            att_gmail,
            filename,
            local,
            inline,
        } = row;
        if let Some(p) = local.map(PathBuf::from).filter(|p| p.exists()) {
            return Ok(p);
        }
        let data = match (inline, att_gmail) {
            (Some(d), _) => d,
            (None, Some(att)) => {
                let api = {
                    let conn = self.fg();
                    self.api_for(&conn, account_id)?
                };
                api.get_attachment(&msg_gmail, &att, received).await?
            }
            (None, None) => {
                return Err(Error::NotFound(format!("attachment {attachment_id} data")))
            }
        };
        let base = self.db_path.parent().map(PathBuf::from).unwrap_or_default();
        let path = tidemail_render::save_attachment_in(
            &base,
            account_id,
            message_id,
            attachment_id,
            &filename,
            &data,
        )?;
        self.fg()
            .prepare_cached("UPDATE attachments SET local_path = ?2 WHERE id = ?1")?
            .execute(params![attachment_id, path.to_string_lossy()])?;
        Ok(path)
    }
}
