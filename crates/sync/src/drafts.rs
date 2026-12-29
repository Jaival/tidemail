//! Drafts (ADR 0004, slices 3 and 4). Compose saves while you type and on
//! Esc; every write carries the compose session's `draft_key` and a revision
//! (`draft_rev`), so writes can arrive out of order and the newest wins.
//!
//! A sent draft stays (hidden, `outbox_id` set) until Gmail confirms; a
//! failed send shows it in Drafts again. Discard hides the row; it is
//! deleted once the undo window has passed.
//!
//! Gmail two-way sync runs in each account's sync loop: a draft is saved
//! to Gmail (`drafts.create` / `drafts.update`) `DRAFT_PUSH_DELAY` after
//! its last local write, a discarded one is deleted there after the undo
//! window, and `drafts.list` brings in drafts made or edited elsewhere
//! (last edit wins, no merge). Gmail's draft messages are not stored as
//! mail (`syncer` skips messages with `DRAFT`).

use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::Mutex;
use std::time::Duration;

use tidemail_db::rusqlite::{params, Connection, OptionalExtension};
use tidemail_db::types::{OutgoingMail, ReplyKind, ReplyRef};
use tidemail_db::write;

use crate::api::{ApiError, Format, GmailApi, RemoteDraft, RemoteMessage, Upload};
use crate::{files, outbox, store, Error, Inner, Result};

/// Discard can be undone this long.
pub const DISCARD_UNDO: Duration = Duration::from_secs(5);

/// A draft goes to Gmail this long after its last local write (ADR 0004).
pub const DRAFT_PUSH_DELAY: Duration = Duration::from_secs(3);

/// Wait after a Gmail error that retrying at once will not fix.
const PUSH_RETRY: Duration = Duration::from_secs(60);

/// The draft list label key (Drafts view).
pub const DRAFT: &str = "DRAFT";

fn snippet(body: &str) -> String {
    let flat: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    flat.chars().take(200).collect()
}

fn ms(d: Duration) -> i64 {
    d.as_millis() as i64
}

/// Insert or update the row of `mail.draft_key` unless it holds a newer
/// revision; it goes to Gmail at `push_at`. Returns the row id and whether
/// the row is new.
pub(crate) fn upsert(
    conn: &Connection,
    mail: &OutgoingMail,
    outbox_id: Option<i64>,
    push_at: i64,
) -> Result<(i64, bool)> {
    let existing: Option<i64> = conn
        .prepare_cached("SELECT id FROM drafts WHERE key = ?1")?
        .query_row([&mail.draft_key], |r| r.get(0))
        .optional()?;
    // The thread must belong to the account (a reply never crosses accounts).
    let thread: Option<i64> = match &mail.reply {
        Some(r) => conn
            .prepare_cached("SELECT id FROM threads WHERE id = ?1 AND account_id = ?2")?
            .query_row(params![r.thread_id, mail.account_id], |r| r.get(0))
            .optional()?,
        None => None,
    };
    let reply = mail.reply.as_ref().map(serde_json::to_string).transpose()?;
    let written = conn.prepare_cached(
        "INSERT INTO drafts (key, account_id, thread_id, to_addr, cc, bcc, subject, body, \
         reply_json, snippet, updated_at, outbox_id, push_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13) \
         ON CONFLICT(key) DO UPDATE SET account_id = excluded.account_id, \
         thread_id = excluded.thread_id, to_addr = excluded.to_addr, cc = excluded.cc, \
         bcc = excluded.bcc, subject = excluded.subject, body = excluded.body, \
         reply_json = excluded.reply_json, snippet = excluded.snippet, \
         updated_at = excluded.updated_at, outbox_id = excluded.outbox_id, \
         push_at = excluded.push_at \
         WHERE excluded.updated_at >= drafts.updated_at",
    )?
    .execute(params![
        mail.draft_key,
        mail.account_id,
        thread,
        mail.to,
        mail.cc,
        mail.bcc,
        mail.subject,
        mail.body,
        reply,
        snippet(&mail.body),
        mail.draft_rev,
        outbox_id,
        push_at,
    ])?;
    let id = match existing {
        Some(id) => id,
        None => conn
            .prepare_cached("SELECT id FROM drafts WHERE key = ?1")?
            .query_row([&mail.draft_key], |r| r.get(0))?,
    };
    // The files are part of the revision: replaced only when it won.
    if written > 0 {
        files::store(conn, id, &mail.attachments)?;
    }
    Ok((id, existing.is_none()))
}

/// The draft as compose fields, with its key and revision.
fn load(conn: &Connection, id: i64) -> Result<Option<OutgoingMail>> {
    let row = conn
        .prepare_cached(
            "SELECT account_id, to_addr, cc, bcc, subject, body, reply_json, key, updated_at, \
             sync_state FROM drafts WHERE id = ?1",
        )?
        .query_row([id], |r| {
            Ok((
                (
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ),
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)?,
            ))
        })
        .optional()?;
    let Some(((account_id, to, cc, bcc, subject), body, reply, key, rev, state)) = row else {
        return Ok(None);
    };
    Ok(Some(OutgoingMail {
        account_id,
        to,
        cc,
        bcc,
        subject,
        body,
        reply: reply.as_deref().map(serde_json::from_str).transpose()?,
        draft_key: key,
        draft_rev: rev,
        simplified: state == 1,
        attachments: files::load(conn, id)?,
    }))
}

fn thread_of(conn: &Connection, key: &str) -> Result<Option<i64>> {
    Ok(conn
        .prepare_cached("SELECT thread_id FROM drafts WHERE key = ?1")?
        .query_row([key], |r| r.get(0))
        .optional()?
        .flatten())
}

fn account_of(conn: &Connection, key: &str) -> Result<Option<i64>> {
    Ok(conn
        .prepare_cached("SELECT account_id FROM drafts WHERE key = ?1")?
        .query_row([key], |r| r.get(0))
        .optional()?)
}

impl Inner {
    /// Delete discarded drafts whose undo window has passed. Drafts saved
    /// to Gmail wait for the sync loop (`drafts.delete` first).
    fn purge_discarded(&self, conn: &Connection) -> Result<()> {
        let before = self.clock.now_ms() - ms(DISCARD_UNDO);
        let n = conn.execute(
            "DELETE FROM drafts WHERE discarded_at IS NOT NULL AND discarded_at <= ?1 \
             AND gmail_draft_id IS NULL",
            [before],
        )?;
        if n > 0 {
            self.sweep_files(conn);
        }
        Ok(())
    }

    fn push_at(&self) -> i64 {
        self.clock.now_ms() + ms(DRAFT_PUSH_DELAY)
    }

    /// Tell the UI: the Drafts view always; the reply's thread only when
    /// the draft appeared or went (its "Draft" marker).
    fn drafts_changed(&self, thread: Option<i64>, shown_changed: bool) {
        let threads = thread.filter(|_| shown_changed).into_iter().collect();
        self.notifier.data_changed(threads, vec![DRAFT.into()]);
    }

    pub fn save_draft(&self, mail: &OutgoingMail) -> Result<()> {
        if mail.draft_key.is_empty() {
            return Err(Error::Invalid("draft without a key".into()));
        }
        let (new, thread) = {
            let conn = self.fg();
            self.purge_discarded(&conn)?;
            let (_, new) = upsert(&conn, mail, None, self.push_at())?;
            self.row_written(&mail.draft_key);
            (new, thread_of(&conn, &mail.draft_key)?)
        };
        self.drafts_changed(thread, new);
        self.account_wake(mail.account_id).notify_one();
        Ok(())
    }

    /// Remove a draft at once (compose closed with nothing worth keeping).
    /// One saved to Gmail is hidden and deleted there first.
    pub fn delete_draft(&self, key: &str) -> Result<()> {
        let (thread, account, deleted) = {
            let conn = self.fg();
            let thread = thread_of(&conn, key)?;
            let account = account_of(&conn, key)?;
            let n = conn.execute(
                "DELETE FROM drafts WHERE key = ?1 AND outbox_id IS NULL \
                 AND gmail_draft_id IS NULL",
                [key],
            )?;
            let hidden = conn.execute(
                "UPDATE drafts SET discarded_at = ?2 WHERE key = ?1 AND outbox_id IS NULL \
                 AND gmail_draft_id IS NOT NULL",
                params![key, self.clock.now_ms() - ms(DISCARD_UNDO)],
            )?;
            if n > 0 {
                self.sweep_files(&conn);
            }
            (thread, account, n + hidden > 0)
        };
        if deleted {
            self.drafts_changed(thread, true);
        }
        if let Some(a) = account {
            self.account_wake(a).notify_one();
        }
        Ok(())
    }

    /// Save `mail` as it is, then hide it; deleted (also in Gmail) after
    /// `DISCARD_UNDO` unless `restore_draft` comes first.
    pub fn discard_draft(&self, mail: &OutgoingMail) -> Result<()> {
        let thread = {
            let conn = self.fg();
            self.purge_discarded(&conn)?;
            upsert(&conn, mail, None, self.push_at())?;
            self.row_written(&mail.draft_key);
            conn.execute(
                "UPDATE drafts SET discarded_at = ?2 WHERE key = ?1",
                params![mail.draft_key, self.clock.now_ms()],
            )?;
            thread_of(&conn, &mail.draft_key)?
        };
        self.drafts_changed(thread, true);
        self.account_wake(mail.account_id).notify_one();
        Ok(())
    }

    /// Undo a discard. `None` when the undo window has passed.
    pub fn restore_draft(&self, key: &str) -> Result<Option<OutgoingMail>> {
        let (mail, thread) = {
            let conn = self.fg();
            self.purge_discarded(&conn)?;
            let restored = conn.execute(
                "UPDATE drafts SET discarded_at = NULL WHERE key = ?1 \
                 AND (discarded_at IS NULL OR discarded_at > ?2)",
                params![key, self.clock.now_ms() - ms(DISCARD_UNDO)],
            )?;
            let id: Option<i64> = match restored {
                0 => None,
                _ => conn
                    .prepare_cached("SELECT id FROM drafts WHERE key = ?1")?
                    .query_row([key], |r| r.get(0))
                    .optional()?,
            };
            let mail = match id {
                Some(id) => load(&conn, id)?,
                None => None,
            };
            (mail, thread_of(&conn, key)?)
        };
        if mail.is_some() {
            self.drafts_changed(thread, true);
        }
        Ok(mail)
    }

    /// Open a draft in compose. A draft whose send failed is taken out of
    /// the outbox (its local sent copy goes) first; `Error::Invalid` when that
    /// message may have reached Gmail. `None` while it is being sent.
    pub fn open_draft(&self, id: i64) -> Result<Option<OutgoingMail>> {
        let mut conn = self.fg();
        let tx = conn.transaction()?;
        let queued: Option<(i64, bool)> = tx
            .prepare_cached(
                "SELECT o.id, o.failed FROM drafts d JOIN outbox o ON o.id = d.outbox_id \
                 WHERE d.id = ?1",
            )?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let taken = match queued {
            Some((_, false)) => return Ok(None),
            Some((o, true)) => {
                outbox::check_not_maybe_sent(&tx, o)?;
                outbox::delete_local(&tx, o)?
            }
            None => None,
        };
        let mail = load(&tx, id)?;
        tx.commit()?;
        drop(conn);
        if let Some((_, thread)) = taken {
            self.notifier.data_changed(vec![thread], outbox::sent_keys());
            self.notifier.status_changed(self.status());
        }
        Ok(mail)
    }
}

// ---- Gmail sync (run by the account's sync loop) ----

fn lock(db: &Mutex<Connection>) -> std::sync::MutexGuard<'_, Connection> {
    db.lock().expect("db connection poisoned")
}

/// Offline and sign-in errors stop the step (the loop backs off); others
/// are the draft's problem and must not block the account.
fn transient(e: &ApiError) -> bool {
    matches!(e, ApiError::Offline(_) | ApiError::Auth(_) | ApiError::RateLimited)
}

/// When the account loop must run the next draft job (engine clock, ms).
pub(crate) fn next_due(conn: &Connection, account_id: i64) -> Result<Option<i64>> {
    Ok(conn
        .prepare_cached(
            "SELECT min(t) FROM (SELECT min(push_at) AS t FROM drafts WHERE account_id = ?1 \
             AND push_at IS NOT NULL AND outbox_id IS NULL AND discarded_at IS NULL \
             UNION ALL SELECT min(discarded_at) + ?2 FROM drafts WHERE account_id = ?1 \
             AND discarded_at IS NOT NULL AND gmail_draft_id IS NOT NULL)",
        )?
        .query_row(params![account_id, ms(DISCARD_UNDO)], |r| r.get(0))?)
}

/// True when a change to Gmail message `gmail_id` may be a draft change.
pub(crate) fn is_draft_message(conn: &Connection, account_id: i64, gmail_id: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM drafts WHERE account_id = ?1 AND gmail_message_id = ?2")?
        .query_row(params![account_id, gmail_id], |_| Ok(()))
        .optional()?
        .is_some())
}

/// Gmail thread id for a draft's reply thread (none for our own local ones).
fn gmail_thread(conn: &Connection, thread: Option<i64>) -> Result<Option<String>> {
    let Some(t) = thread else { return Ok(None) };
    Ok(conn
        .prepare_cached("SELECT gmail_id FROM threads WHERE id = ?1")?
        .query_row([t], |r| r.get::<_, String>(0))
        .optional()?
        .filter(|g| !g.starts_with(outbox::LOCAL_PREFIX)))
}

/// Save due drafts to Gmail.
pub(crate) async fn push_due(
    inner: &Inner,
    db: &Mutex<Connection>,
    account_id: i64,
    api: &dyn GmailApi,
) -> Result<()> {
    let now = inner.clock.now_ms();
    let due: Vec<i64> = lock(db)
        .prepare_cached(
            "SELECT id FROM drafts WHERE account_id = ?1 AND push_at <= ?2 \
             AND outbox_id IS NULL AND discarded_at IS NULL ORDER BY push_at LIMIT 20",
        )?
        .query_map(params![account_id, now], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    for id in due {
        let job = {
            let conn = lock(db);
            let row: Option<(Option<String>, Option<i64>)> = conn
                .prepare_cached("SELECT gmail_draft_id, thread_id FROM drafts WHERE id = ?1")?
                .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let (Some(mail), Some((draft, thread))) = (load(&conn, id)?, row) else {
                continue;
            };
            let built = outbox::build(&conn, &mail, now);
            (mail, draft, gmail_thread(&conn, thread)?, built)
        };
        let (mail, draft, thread, built) = job;
        let raw = match built {
            Ok(b) => b.raw,
            // An address still being typed: stays local until the next save.
            Err(Error::Invalid(_)) => {
                lock(db).execute(
                    "UPDATE drafts SET push_at = NULL WHERE id = ?1 AND updated_at = ?2",
                    params![id, mail.draft_rev],
                )?;
                continue;
            }
            Err(e) => return Err(e),
        };
        let result = match &draft {
            Some(d) => match api.drafts_update(d, &raw, thread.as_deref()).await {
                // Deleted in Gmail meanwhile: make it again.
                Err(ApiError::NotFound) => api.drafts_create(&raw, thread.as_deref(), &Upload::default()).await,
                r => r,
            },
            None => api.drafts_create(&raw, thread.as_deref(), &Upload::default()).await,
        };
        let saved = match result {
            Ok(saved) => saved,
            Err(e) if transient(&e) => return Err(e.into()),
            Err(e) => {
                eprintln!("tidemail-sync: draft {id} not saved to Gmail: {e}");
                lock(db).execute(
                    "UPDATE drafts SET push_at = ?2 WHERE id = ?1",
                    params![id, inner.clock.now_ms() + ms(PUSH_RETRY)],
                )?;
                continue;
            }
        };
        // A newer local write during the call keeps its own push time.
        let n = lock(db).execute(
            "UPDATE drafts SET gmail_draft_id = ?2, gmail_message_id = ?3, sync_state = 0, \
             push_at = CASE WHEN updated_at = ?4 THEN NULL ELSE push_at END WHERE id = ?1",
            params![id, saved.id, saved.message.id, mail.draft_rev],
        )?;
        if n == 0 && draft.is_none() {
            // Sent or deleted while it was being created: no orphan in Gmail.
            api.drafts_delete(&saved.id).await?;
        }
    }
    Ok(())
}

/// Delete discarded drafts in Gmail once the undo window has passed, then
/// locally.
pub(crate) async fn delete_due(
    inner: &Inner,
    db: &Mutex<Connection>,
    account_id: i64,
    api: &dyn GmailApi,
) -> Result<()> {
    let before = inner.clock.now_ms() - ms(DISCARD_UNDO);
    let due: Vec<(i64, String)> = lock(db)
        .prepare_cached(
            "SELECT id, gmail_draft_id FROM drafts WHERE account_id = ?1 \
             AND discarded_at IS NOT NULL AND discarded_at <= ?2 AND gmail_draft_id IS NOT NULL",
        )?
        .query_map(params![account_id, before], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (id, draft) in due {
        match api.drafts_delete(&draft).await {
            Ok(()) => {}
            Err(e) if transient(&e) => return Err(e.into()),
            // The local row goes anyway; the next import may bring it back.
            Err(e) => eprintln!("tidemail-sync: draft {id} not deleted in Gmail: {e}"),
        }
        let conn = lock(db);
        conn.execute(
            "DELETE FROM drafts WHERE id = ?1 AND discarded_at IS NOT NULL",
            [id],
        )?;
        inner.sweep_files(&conn);
    }
    Ok(())
}

struct LocalDraft {
    id: i64,
    message: Option<String>,
    updated_at: i64,
    pending: bool,
    sending: bool,
    discarded: bool,
    thread: Option<i64>,
}

/// Compose fields of a Gmail draft. Its text part is used as is; HTML only
/// drafts are flattened to text (formatting is lost: `simplified`).
fn remote_fields(conn: &Connection, account_id: i64, m: &RemoteMessage) -> Result<OutgoingMail> {
    let body = m.body.as_ref();
    let text = match (body.and_then(|b| b.text.clone()), body.and_then(|b| b.html.as_deref())) {
        (Some(t), _) => t,
        (None, Some(h)) => tidemail_render::html_to_text(h),
        (None, None) => String::new(),
    };
    // A reply: its thread is stored (Gmail's draft-only threads are not).
    let thread: Option<i64> = conn
        .prepare_cached("SELECT id FROM threads WHERE account_id = ?1 AND gmail_id = ?2")?
        .query_row(params![account_id, m.thread_id], |r| r.get(0))
        .optional()?;
    let lower = m.subject.to_ascii_lowercase();
    let kind = match lower.starts_with("fwd:") || lower.starts_with("fw:") {
        true => ReplyKind::Forward,
        false => ReplyKind::Reply,
    };
    Ok(OutgoingMail {
        account_id,
        to: m.to.clone(),
        cc: m.cc.clone(),
        bcc: m.bcc.clone(),
        subject: m.subject.clone(),
        body: text.trim_end().to_owned(),
        reply: thread.map(|thread_id| ReplyRef {
            kind,
            thread_id,
            in_reply_to: m.in_reply_to.clone(),
            references: m.references.clone(),
            quote: String::new(),
            source_message: None,
        }),
        draft_key: tidemail_db::new_draft_key(),
        draft_rev: m.internal_date_ms,
        simplified: true,
        attachments: Vec::new(),
    })
}

/// Write a Gmail draft into its row (new or existing `key`). It is in Gmail
/// as is: nothing to push. A newer local edit (made while the import
/// fetched) keeps its text and its push.
fn store_remote(conn: &Connection, mail: &OutgoingMail, remote: &RemoteDraft) -> Result<()> {
    upsert(conn, mail, None, 0)?;
    conn.execute(
        "UPDATE drafts SET gmail_draft_id = ?2, gmail_message_id = ?3, sync_state = 1, \
         push_at = NULL WHERE key = ?1 AND updated_at = ?4",
        params![mail.draft_key, remote.id, remote.message.id, mail.draft_rev],
    )?;
    Ok(())
}

/// `drafts.list` against the local rows: new and changed Gmail drafts come
/// in, drafts deleted (or sent) in Gmail go. Also removes draft messages
/// stored as mail before slice 4.
pub(crate) async fn import(
    inner: &Inner,
    db: &Mutex<Connection>,
    account_id: i64,
    api: &dyn GmailApi,
) -> Result<()> {
    let mut threads: Vec<i64> = Vec::new();
    let mut touched = false;
    {
        let conn = lock(db);
        let old: Vec<String> = conn
            .prepare_cached(
                "SELECT m.gmail_id FROM messages m JOIN message_labels ml ON ml.message_id = m.id \
                 JOIN labels l ON l.id = ml.label_id WHERE m.account_id = ?1 AND l.gmail_id = 'DRAFT'",
            )?
            .query_map([account_id], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        for g in old {
            if let Some(t) = store::delete_message(&conn, account_id, &g)? {
                write::recompute_thread(&conn, t)?;
                threads.push(t);
            }
        }
    }
    let remote = api.drafts_list().await?;
    let local: HashMap<String, LocalDraft> = lock(db)
        .prepare_cached(
            "SELECT gmail_draft_id, id, gmail_message_id, updated_at, push_at IS NOT NULL, \
             outbox_id IS NOT NULL, discarded_at IS NOT NULL, thread_id FROM drafts \
             WHERE account_id = ?1 AND gmail_draft_id IS NOT NULL",
        )?
        .query_map([account_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                LocalDraft {
                    id: r.get(1)?,
                    message: r.get(2)?,
                    updated_at: r.get(3)?,
                    pending: r.get(4)?,
                    sending: r.get(5)?,
                    discarded: r.get(6)?,
                    thread: r.get(7)?,
                },
            ))
        })?
        .collect::<std::result::Result<_, _>>()?;
    // New in Gmail, or its message changed there (edited elsewhere).
    let changed: Vec<&RemoteDraft> = remote
        .iter()
        .filter(|r| match local.get(&r.id) {
            None => true,
            Some(l) => {
                l.message.as_deref() != Some(r.message.id.as_str()) && !l.sending && !l.discarded
            }
        })
        .collect();
    for chunk in changed.chunks(50) {
        let ids: Vec<String> = chunk.iter().map(|r| r.message.id.clone()).collect();
        let fetched = api.get_messages(&ids, Format::Full).await?;
        // The draft's files (not inline images: the body is text here).
        let mut data: HashMap<String, Vec<(String, String, Vec<u8>)>> = HashMap::new();
        for m in &fetched {
            let list = m.body.as_ref().map(|b| b.attachments.as_slice()).unwrap_or_default();
            for a in list.iter().filter(|a| !a.is_inline && !a.filename.is_empty()) {
                let bytes = match (&a.data, &a.attachment_id) {
                    (Some(d), _) => d.clone(),
                    (None, Some(id)) => api.get_attachment(&m.id, id, &AtomicU64::default()).await?,
                    (None, None) => continue,
                };
                data.entry(m.id.clone()).or_default().push((
                    a.filename.clone(),
                    a.mime_type.clone(),
                    bytes,
                ));
            }
        }
        let base = inner.data_dir();
        let conn = lock(db);
        for r in chunk {
            // Gone since the list: the next import sees it.
            let Some(m) = fetched.iter().find(|m| m.id == r.message.id) else {
                continue;
            };
            let mut mail = remote_fields(&conn, account_id, m)?;
            if let Some(l) = local.get(&r.id) {
                // Last edit wins: a newer local edit is pushed over Gmail's.
                if l.pending && l.updated_at > m.internal_date_ms {
                    continue;
                }
                let key: String = conn.query_row(
                    "SELECT key FROM drafts WHERE id = ?1",
                    [l.id],
                    |r| r.get(0),
                )?;
                mail.draft_key = key;
                mail.draft_rev = mail.draft_rev.max(l.updated_at + 1);
                threads.extend(l.thread);
            }
            for (name, mime, bytes) in data.get(&m.id).into_iter().flatten() {
                mail.attachments.push(files::write_in(&base, &mail.draft_key, name, mime, bytes)?);
            }
            store_remote(&conn, &mail, r)?;
            touched = true;
            threads.extend(mail.reply.as_ref().map(|r| r.thread_id));
        }
    }
    // Gone from Gmail (deleted or sent elsewhere).
    {
        let conn = lock(db);
        for (draft, l) in &local {
            if remote.iter().any(|r| &r.id == draft) {
                continue;
            }
            if l.sending || (l.pending && !l.discarded) {
                // Being sent (the outbox keeps the id it tried), or edited
                // here since: saved to Gmail again as a new draft.
                conn.execute(
                    "UPDATE drafts SET gmail_draft_id = NULL, gmail_message_id = NULL WHERE id = ?1",
                    [l.id],
                )?;
            } else {
                conn.execute("DELETE FROM drafts WHERE id = ?1", [l.id])?;
                touched = true;
                threads.extend(l.thread);
            }
        }
    }
    if touched {
        inner.sweep_files(&lock(db));
    }
    if touched || !threads.is_empty() {
        threads.sort_unstable();
        threads.dedup();
        inner.notifier.data_changed(threads, vec![DRAFT.into()]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::MessageRef;

    /// A local edit newer than Gmail's copy, made while the import fetched.
    #[test]
    fn store_remote_keeps_a_newer_local_edit_pending() {
        let conn = tidemail_db::open_in_memory().unwrap();
        conn.execute(
            "INSERT INTO accounts (id, email, color, sort_order) VALUES (1, 'me@x.io', '#000000', 0)",
            [],
        )
        .unwrap();
        let mine = OutgoingMail {
            account_id: 1,
            body: "newer local text".into(),
            draft_key: "k".into(),
            draft_rev: 2_000,
            ..Default::default()
        };
        upsert(&conn, &mine, None, 5_000).unwrap(); // pending push at t=5000
        let gmail = OutgoingMail { body: "older gmail text".into(), draft_rev: 1_000, ..mine.clone() };
        let remote = RemoteDraft {
            id: "g1".into(),
            message: MessageRef { id: "gm1".into(), thread_id: "gt1".into() },
        };
        store_remote(&conn, &gmail, &remote).unwrap();
        let (body, push_at): (String, Option<i64>) = conn
            .query_row("SELECT body, push_at FROM drafts WHERE key = 'k'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(body, "newer local text");
        assert_eq!(push_at, Some(5_000));
    }
}
