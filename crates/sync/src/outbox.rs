//! Send queue (ADR 0004): the sent copy goes into `messages` at once with
//! `SENT` (gmail id `local-<outbox id>`), `drafts.send` runs after the
//! 10 s undo window, offline mail waits and retries, and Gmail's ids replace
//! the local ones when it confirms. Rows survive a restart: mail queued
//! before quit goes out on the next launch.
//!
//! Every message goes out through a Gmail draft. Gmail removes the draft when
//! it sends it, so a retry after a lost answer can tell that the message was
//! sent. (Gmail replaces a client `Message-ID`, so searching for it fails.)

use std::future::Future;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tidemail_db::rusqlite::{params, Connection, OptionalExtension};
use tidemail_db::types::{
    BodyState, FailedSend, MessageHeaders, OutgoingMail, RunningSend, SendTicket,
};
use tidemail_db::write::{self, NewMessage};
use tidemail_gmail::compose::{field_text, parse_addresses, Mailbox, PlainMessage};
use tidemail_search::fts::{self, FtsRow};

use crate::api::{ApiError, ApiResult, GmailApi, MessageRef, Upload};
use crate::queue::backoff;
use crate::{files, store, Error, Inner, Result};

const OFFLINE_RETRY: Duration = Duration::from_secs(10);
const AUTH_RETRY: Duration = Duration::from_secs(60);
/// A send that keeps failing is shown quickly (a bad request will not heal).
const MAX_ATTEMPTS: u32 = 3;
/// Why a failed message that may have reached Gmail cannot be edited.
const MAYBE_SENT: &str = "This message may already be sent. Choose Retry: Tidemail then checks \
                          with Gmail, and does not send it twice";
/// How often a running upload reports its progress.
const PROGRESS: Duration = Duration::from_millis(200);

/// Gmail id of the sent copy before Gmail confirms; full diff skips these.
pub const LOCAL_PREFIX: &str = "local-";

/// Lists that change when the local copy of a message comes or goes: a reply
/// also moves its thread to Main.
pub(crate) fn sent_keys() -> Vec<String> {
    let lists = ["SENT", crate::drafts::DRAFT].map(str::to_owned);
    lists.into_iter().chain(store::group_keys()).collect()
}

fn snippet(body: &str) -> String {
    let flat: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    flat.chars().take(200).collect()
}

/// `Error::Invalid` when Gmail may already have message `id`: opening it to
/// edit would make a second copy.
pub(crate) fn check_not_maybe_sent(conn: &Connection, id: i64) -> Result<()> {
    let maybe = conn
        .prepare_cached("SELECT 1 FROM outbox WHERE id = ?1 AND maybe_sent_draft IS NOT NULL")?
        .exists([id])?;
    if maybe {
        return Err(Error::Invalid(MAYBE_SENT.into()));
    }
    Ok(())
}

/// Remove the local copy of a queued message and its outbox row.
pub(crate) fn delete_local(conn: &Connection, id: i64) -> Result<Option<(OutgoingMail, i64)>> {
    let row: Option<(i64, String)> = conn
        .prepare_cached("SELECT account_id, mail_json FROM outbox WHERE id = ?1")?
        .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((account_id, json)) = row else {
        return Ok(None);
    };
    conn.execute("DELETE FROM outbox WHERE id = ?1", [id])?;
    let local = format!("{LOCAL_PREFIX}{id}");
    let thread = store::delete_message(conn, account_id, &local)?.unwrap_or(-1);
    if thread >= 0 {
        write::recompute_thread(conn, thread)?;
        // The thread was only this message: its actions have nothing to change.
        conn.execute(
            "DELETE FROM action_queue WHERE thread_id = ?1 \
             AND NOT EXISTS (SELECT 1 FROM threads WHERE id = ?1)",
            [thread],
        )?;
    }
    Ok(Some((serde_json::from_str(&json)?, thread)))
}

/// Gmail confirmed: its ids replace the local ones. If the sync already
/// stored Gmail's copy, the local one goes.
fn confirm(
    inner: &Inner,
    conn: &Connection,
    id: i64,
    account_id: i64,
    sent: &MessageRef,
) -> Result<Vec<i64>> {
    let local = format!("{LOCAL_PREFIX}{id}");
    // Sent: its draft is done.
    conn.execute("DELETE FROM drafts WHERE outbox_id = ?1", [id])?;
    conn.execute("DELETE FROM outbox WHERE id = ?1", [id])?;
    let row: Option<(i64, i64)> = conn
        .prepare_cached("SELECT id, thread_id FROM messages WHERE account_id = ?1 AND gmail_id = ?2")?
        .query_row(params![account_id, local], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((message, local_thread)) = row else {
        return Ok(vec![]);
    };
    let local_gmail: String = conn
        .prepare_cached("SELECT gmail_id FROM threads WHERE id = ?1")?
        .query_row([local_thread], |r| r.get(0))?;
    // A new message has its own thread until Gmail names one.
    let own_thread = local_gmail.starts_with(LOCAL_PREFIX);
    let synced: Option<i64> = conn
        .prepare_cached("SELECT thread_id FROM messages WHERE account_id = ?1 AND gmail_id = ?2")?
        .query_row(params![account_id, sent.id], |r| r.get(0))
        .optional()?;
    if let Some(target) = synced {
        store::delete_message(conn, account_id, &local)?;
        write::recompute_thread(conn, local_thread)?;
        if own_thread {
            inner.thread_confirmed(conn, local_thread, target, &sent.thread_id)?;
        }
        return Ok(vec![local_thread, target]);
    }
    // With files: fetch Gmail's copy (`format=full`) so the reader lists
    // them as attachments of the sent message.
    conn.execute(
        "UPDATE messages SET gmail_id = ?2, \
         body_state = CASE WHEN has_attachment = 1 THEN 0 ELSE body_state END WHERE id = ?1",
        params![message, sent.id],
    )?;
    let existing: Option<i64> = conn
        .prepare_cached("SELECT id FROM threads WHERE account_id = ?1 AND gmail_id = ?2")?
        .query_row(params![account_id, sent.thread_id], |r| r.get(0))
        .optional()?;
    let target = match existing {
        Some(t) if t == local_thread => return Ok(vec![local_thread]),
        Some(t) => t,
        // Our own thread: it takes Gmail's id.
        None if own_thread => {
            conn.execute(
                "UPDATE threads SET gmail_id = ?2 WHERE id = ?1",
                params![local_thread, sent.thread_id],
            )?;
            inner.thread_confirmed(conn, local_thread, local_thread, &sent.thread_id)?;
            return Ok(vec![local_thread]);
        }
        // A reply Gmail put in a new thread (e.g. the subject was changed):
        // the original thread keeps its id, the copy moves out.
        None => write::ensure_thread(conn, account_id, &sent.thread_id)?,
    };
    conn.execute(
        "UPDATE messages SET thread_id = ?2 WHERE id = ?1",
        params![message, target],
    )?;
    if own_thread {
        inner.thread_confirmed(conn, local_thread, target, &sent.thread_id)?;
    }
    write::recompute_thread(conn, target)?;
    write::recompute_thread(conn, local_thread)?;
    Ok(vec![local_thread, target])
}

/// A message built from compose's fields.
pub(crate) struct Built {
    pub raw: Vec<u8>,
    pub from: Mailbox,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    /// What is sent: your text, then the quote of a reply.
    pub body: String,
    /// The HTML part (Markdown rendered, `gmail_quote` for the quote).
    pub html: String,
}

/// The RFC 822 message for `mail` (send, and drafts saved to Gmail).
/// Address errors are `Error::Invalid`.
pub(crate) fn build(conn: &Connection, mail: &OutgoingMail, now: i64) -> Result<Built> {
    let list = |s: &str| parse_addresses(s).map_err(Error::Invalid);
    let (to, cc, bcc) = (list(&mail.to)?, list(&mail.cc)?, list(&mail.bcc)?);
    let (email, name): (String, Option<String>) = conn
        .prepare_cached("SELECT email, display_name FROM accounts WHERE id = ?1")?
        .query_row([mail.account_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("account {}", mail.account_id)))?;
    let from = Mailbox {
        name: name.unwrap_or_default(),
        email,
    };
    let reply = mail.reply.clone().unwrap_or_default();
    let body = match reply.quote.as_str() {
        "" => mail.body.clone(),
        quote => format!("{}\n\n{quote}", mail.body.trim_end()),
    };
    let html = tidemail_render::outgoing::compose_html(&mail.body, &reply.quote);
    let data = files::read_all(&mail.attachments)?;
    let raw = PlainMessage {
        from: &from,
        to: &to,
        cc: &cc,
        bcc: &bcc,
        subject: &mail.subject,
        body: &body,
        html: &html,
        date_ms: now,
        in_reply_to: &reply.in_reply_to,
        references: &reply.references,
        attachments: &files::parts(&mail.attachments, &data),
    }
    .to_rfc822();
    Ok(Built {
        raw,
        from,
        to,
        cc,
        body,
        html,
    })
}

/// The messages in the queue, for `SyncStatus`. `uploading`: outbox id and
/// percent of the one that goes out now.
pub fn running(conn: &Connection, uploading: Option<(i64, u8)>) -> Result<Vec<RunningSend>> {
    let mut st = conn.prepare_cached(
        "SELECT id, account_id, mail_json, next_attempt_at, last_error IS NOT NULL, \
         attempts = 0 AND maybe_sent_draft IS NULL \
         FROM outbox WHERE failed = 0 ORDER BY next_attempt_at, id",
    )?;
    let mut rows = st.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let id = r.get(0)?;
        let mail: OutgoingMail = serde_json::from_str(&r.get::<_, String>(2)?)?;
        out.push(RunningSend {
            id,
            account_id: r.get(1)?,
            to: recipients(&mail),
            subject: mail.subject,
            due: r.get(3)?,
            retrying: r.get(4)?,
            can_undo: r.get(5)?,
            percent: uploading.filter(|(of, _)| *of == id).map(|(_, percent)| percent),
        });
    }
    Ok(out)
}

/// Names, else addresses, of everyone who gets `mail`.
fn recipients(mail: &OutgoingMail) -> String {
    [&mail.to, &mail.cc, &mail.bcc]
        .into_iter()
        .flat_map(|field| parse_addresses(field).unwrap_or_default())
        .map(|m| if m.name.is_empty() { m.email } else { m.name })
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn failed(conn: &Connection) -> Result<Vec<FailedSend>> {
    let mut st = conn.prepare_cached(
        "SELECT id, mail_json, COALESCE(last_error, ''), maybe_sent_draft IS NOT NULL \
         FROM outbox WHERE failed = 1 ORDER BY id",
    )?;
    let mut rows = st.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let mail: OutgoingMail = serde_json::from_str(&r.get::<_, String>(1)?)?;
        out.push(FailedSend {
            id: r.get(0)?,
            subject: mail.subject,
            error: r.get(2)?,
            maybe_sent: r.get(3)?,
        });
    }
    Ok(out)
}

/// Send `raw` as the Gmail draft of outbox row `id` (made here if it has none).
/// `Ok(None)`: an earlier attempt already sent it. `percent` follows the upload.
async fn send_through_draft(
    db: &Mutex<Connection>,
    id: i64,
    api: &dyn GmailApi,
    raw: &[u8],
    thread: Option<&str>,
    percent: &Arc<AtomicU8>,
) -> Result<ApiResult<Option<MessageRef>>> {
    let upload = |from, to| Upload { percent: percent.clone(), from, to };
    let (maybe_sent, saved): (Option<String>, Option<String>) = db
        .lock()
        .expect("lock")
        .prepare_cached(
            "SELECT o.maybe_sent_draft, d.gmail_draft_id FROM outbox o \
             LEFT JOIN drafts d ON d.outbox_id = o.id WHERE o.id = ?1",
        )?
        .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    // Stored before the call: a crash during it is an unknown outcome too.
    let mark = |draft: Option<&str>| -> Result<()> {
        db.lock().expect("lock").execute(
            "UPDATE outbox SET maybe_sent_draft = ?2 WHERE id = ?1",
            params![id, draft],
        )?;
        Ok(())
    };
    if let Some(draft) = maybe_sent.as_deref().or(saved.as_deref()) {
        mark(Some(draft))?;
        let result = api.drafts_send(draft, raw, thread, &upload(0, 100)).await;
        if !matches!(result, Err(ApiError::MaybeSent(_))) {
            mark(maybe_sent.as_deref())?;
        }
        match result {
            Err(ApiError::NotFound) if maybe_sent.is_some() => return Ok(Ok(None)),
            // Deleted in Gmail before the first attempt: send it with a new draft.
            Err(ApiError::NotFound) => {}
            r => return Ok(r.map(Some)),
        }
    }
    // Two uploads of the same size: the new draft, then the send.
    let draft = match api.drafts_create(raw, thread, &upload(0, 50)).await {
        Ok(draft) => draft,
        Err(e) => return Ok(Err(e)),
    };
    db.lock().expect("lock").execute(
        "UPDATE drafts SET gmail_draft_id = ?2, gmail_message_id = ?3 WHERE outbox_id = ?1",
        params![id, draft.id, draft.message.id],
    )?;
    mark(Some(&draft.id))?;
    let result = api.drafts_send(&draft.id, raw, thread, &upload(50, 100)).await;
    if !matches!(result, Err(ApiError::MaybeSent(_))) {
        mark(None)?;
    }
    Ok(result.map(Some))
}

impl Inner {
    /// Build the message, store the sent copy and queue it. Address errors
    /// come back as `Error::Invalid` before anything is stored.
    pub fn queue_send(&self, mut mail: OutgoingMail) -> Result<SendTicket> {
        let list = |s: &str| parse_addresses(s).map_err(Error::Invalid);
        if list(&mail.to)?.is_empty() && list(&mail.cc)?.is_empty() && list(&mail.bcc)?.is_empty()
        {
            return Err(Error::Invalid("Add at least one recipient".into()));
        }
        files::check_total(&mail.attachments)?;
        Inner::check_signed_in(&self.fg(), mail.account_id)?;
        let now = self.clock.now_ms();
        let due = now + self.cfg.send_delay.as_millis() as i64;
        // The message stays a (hidden) draft until Gmail has it: a failed
        // send shows in Drafts again.
        if mail.draft_key.is_empty() {
            mail.draft_key = tidemail_db::new_draft_key();
        }
        if mail.draft_rev == 0 {
            mail.draft_rev = now;
        }
        let mut conn = self.fg();
        let tx = conn.transaction()?;
        let Built {
            raw,
            from,
            to,
            cc,
            body,
            html,
        } = build(&tx, &mail, now)?;
        let reply = mail.reply.clone().unwrap_or_default();
        tx.prepare_cached(
            "INSERT INTO outbox (account_id, mail_json, raw, next_attempt_at, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?
        .execute(params![mail.account_id, serde_json::to_string(&mail)?, raw, due, now])?;
        let id = tx.last_insert_rowid();
        // After an undo it goes to Gmail as a draft again.
        let push_at = now + crate::drafts::DRAFT_PUSH_DELAY.as_millis() as i64;
        crate::drafts::upsert(&tx, &mail, Some(id), push_at)?;
        self.row_written(&mail.draft_key);
        let local = format!("{LOCAL_PREFIX}{id}");
        // A reply goes into its original's thread (same account only: a
        // Gmail thread id means nothing to another account).
        let original: Option<i64> = match &mail.reply {
            Some(r) => tx
                .prepare_cached("SELECT id FROM threads WHERE id = ?1 AND account_id = ?2")?
                .query_row(params![r.thread_id, mail.account_id], |r| r.get(0))
                .optional()?,
            None => None,
        };
        let thread_id = match original {
            Some(t) => t,
            None => write::ensure_thread(&tx, mail.account_id, &local)?,
        };
        let to_text = to
            .iter()
            .chain(&cc)
            .map(Mailbox::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let snippet = snippet(&body);
        let message_id = write::insert_message(
            &tx,
            &NewMessage {
                account_id: mail.account_id,
                gmail_id: &local,
                thread_id,
                from_name: &from.name,
                from_email: &from.email,
                to_text: &to_text,
                subject: &mail.subject,
                snippet: &snippet,
                internal_date: now,
                is_unread: false,
                is_starred: false,
                has_attachment: !mail.attachments.is_empty(),
                body_state: BodyState::Stored,
            },
        )?;
        let shown = tidemail_render::sanitize(&html, message_id);
        write::upsert_body(&tx, message_id, Some(&shown), &body, tidemail_render::SANITIZER_VERSION)?;
        write::upsert_headers(
            &tx,
            message_id,
            &MessageHeaders {
                to: field_text(&to),
                cc: field_text(&cc),
                in_reply_to: reply.in_reply_to.clone(),
                references: reply.references.clone(),
                ..MessageHeaders::default()
            },
        )?;
        fts::insert(
            &tx,
            message_id,
            &FtsRow {
                from_name: &from.name,
                from_email: &from.email.to_ascii_lowercase(),
                to_text: &to_text,
                subject: &mail.subject,
                body_text: &body,
            },
        )?;
        // SENT on this message only (the thread may hold received mail).
        let sent = store::label_row(&tx, mail.account_id, "SENT")?;
        tx.execute(
            "INSERT OR IGNORE INTO message_labels (message_id, label_id) VALUES (?1, ?2)",
            params![message_id, sent],
        )?;
        write::recompute_thread(&tx, thread_id)?;
        tx.execute(
            "UPDATE outbox SET message_id = ?2 WHERE id = ?1",
            params![id, message_id],
        )?;
        tx.commit()?;
        drop(conn);
        self.notifier.data_changed(vec![thread_id], sent_keys());
        self.notifier.status_changed(self.status());
        self.outbox_wake.notify_one();
        Ok(SendTicket {
            outbox_id: id,
            thread_id,
        })
    }

    /// Take a message back out of the queue (undo, or edit after a
    /// failure): deletes the sent copy and returns what compose had. `None`
    /// when it is being sent or already sent; `Error::Invalid` when it failed
    /// but may have reached Gmail.
    pub fn cancel_send(&self, id: i64) -> Result<Option<OutgoingMail>> {
        let mut conn = self.fg();
        let tx = conn.transaction()?;
        // Not failed, and tried or maybe sent: in flight or waiting for a
        // retry after an error that may have reached Gmail.
        let failed: Option<bool> = tx
            .prepare_cached(
                "SELECT failed FROM outbox WHERE id = ?1 \
                 AND (failed = 1 OR (attempts = 0 AND maybe_sent_draft IS NULL))",
            )?
            .query_row([id], |r| r.get(0))
            .optional()?;
        let Some(failed) = failed else {
            return Ok(None);
        };
        if failed {
            check_not_maybe_sent(&tx, id)?;
        }
        let taken = delete_local(&tx, id)?;
        tx.commit()?;
        drop(conn);
        let Some((mail, thread)) = taken else {
            return Ok(None);
        };
        self.notifier.data_changed(vec![thread], sent_keys());
        self.notifier.status_changed(self.status());
        Ok(Some(mail))
    }

    pub fn retry_send(&self, id: i64) -> Result<()> {
        let now = self.clock.now_ms();
        let thread: Option<i64> = {
            let conn = self.fg();
            conn.execute(
                "UPDATE outbox SET failed = 0, attempts = 0, offline = 0, next_attempt_at = ?2, \
                 last_error = NULL WHERE id = ?1 AND failed = 1",
                params![id, now],
            )?;
            let thread = conn
                .prepare_cached(
                    "SELECT m.thread_id FROM outbox o JOIN messages m ON m.id = o.message_id                      WHERE o.id = ?1",
                )?
                .query_row([id], |r| r.get(0))
                .optional()?;
            thread
        };
        // It leaves Drafts until it fails again.
        self.notifier
            .data_changed(thread.into_iter().collect(), vec![crate::drafts::DRAFT.to_owned()]);
        self.notifier.status_changed(self.status());
        self.outbox_wake.notify_one();
        Ok(())
    }

    pub(crate) fn next_send(&self, db: &Mutex<Connection>) -> Result<Option<(i64, i64)>> {
        let conn = db.lock().expect("lock");
        let row = conn
            .prepare_cached(
                "SELECT id, next_attempt_at FROM outbox WHERE failed = 0 \
                 AND account_id NOT IN (SELECT id FROM accounts WHERE signed_out = 1) \
                 ORDER BY next_attempt_at, id LIMIT 1",
            )?
            .query_row([], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        Ok(row)
    }

    /// Run `send` of message `id`; `percent` goes into the status while it runs.
    async fn with_progress<T>(
        &self,
        id: i64,
        percent: &AtomicU8,
        send: impl Future<Output = T>,
    ) -> T {
        let mut send = std::pin::pin!(send);
        let mut tick = tokio::time::interval(PROGRESS);
        loop {
            tokio::select! {
                // The first tick is at once: the status says 0 % right away.
                biased;
                _ = tick.tick() => {
                    let now = Some((id, percent.load(Ordering::Relaxed).min(99)));
                    let before = std::mem::replace(&mut *self.send_percent.lock().expect("lock"), now);
                    if before != now {
                        self.notifier.status_changed(self.status());
                    }
                }
                result = &mut send => {
                    *self.send_percent.lock().expect("lock") = None;
                    return result;
                }
            }
        }
    }

    pub(crate) async fn send_queued(&self, db: &Mutex<Connection>, id: i64) -> Result<()> {
        let (account_id, raw, attempts, gmail_thread, api) = {
            let conn = db.lock().expect("lock");
            let (account_id, raw, attempts): (i64, Vec<u8>, u32) = conn
                .prepare_cached("SELECT account_id, raw, attempts FROM outbox WHERE id = ?1")?
                .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            // A reply sits in its original's thread: send with that Gmail id.
            let gmail_thread: Option<String> = conn
                .prepare_cached(
                    "SELECT t.gmail_id FROM outbox o JOIN messages m ON m.id = o.message_id \
                     JOIN threads t ON t.id = m.thread_id WHERE o.id = ?1",
                )?
                .query_row([id], |r| r.get(0))
                .optional()?
                .filter(|g: &String| !g.starts_with(LOCAL_PREFIX));
            // Marks it in flight: `cancel_send` refuses from here on.
            conn.execute(
                "UPDATE outbox SET attempts = ?2 WHERE id = ?1",
                params![id, attempts + 1],
            )?;
            let api = self.api_for(&conn, account_id);
            (account_id, raw, attempts, gmail_thread, api)
        };
        let result = match api {
            Ok(api) => {
                let percent = Arc::default();
                let send =
                    send_through_draft(db, id, &*api, &raw, gmail_thread.as_deref(), &percent);
                self.with_progress(id, &percent, send).await?
            }
            Err(e) => Err(e),
        };
        let now = self.clock.now_ms();
        let mut outcome = None;
        let threads = {
            let mut conn = db.lock().expect("lock");
            let thread_of = |c: &Connection| -> Result<Vec<i64>> {
                Ok(c.prepare_cached(
                    "SELECT m.thread_id FROM outbox o JOIN messages m ON m.id = o.message_id \
                     WHERE o.id = ?1",
                )?
                .query_row([id], |r| r.get(0))
                .optional()?
                .into_iter()
                .collect())
            };
            match result {
                Ok(sent) => {
                    let tx = conn.transaction()?;
                    let t = match sent {
                        Some(sent) => confirm(self, &tx, id, account_id, &sent)?,
                        // Its Gmail ids are unknown: the sync brings Gmail's copy.
                        None => {
                            tx.execute("DELETE FROM drafts WHERE outbox_id = ?1", [id])?;
                            let local = delete_local(&tx, id)?;
                            self.account_wake(account_id).notify_one();
                            local.map(|(_, thread)| thread).into_iter().collect()
                        }
                    };
                    tx.commit()?;
                    self.sweep_files(&conn);
                    // Actions on the new message waited for its Gmail thread id.
                    self.sender_wake.notify_one();
                    outcome = Some(crate::SendOutcome::Sent);
                    t
                }
                Err(e @ ApiError::MaybeSent(_)) => {
                    // Gmail may have it: keep `attempts` raised so `cancel_send` refuses.
                    // Retry until Gmail gives a clear answer; each try uploads the
                    // message again, so wait longer each time.
                    conn.execute(
                        "UPDATE outbox SET offline = 1, next_attempt_at = ?2, last_error = ?3 WHERE id = ?1",
                        params![id, now + backoff(attempts + 1).as_millis() as i64, e.to_string()],
                    )?;
                    thread_of(&conn)?
                }
                Err(e @ (ApiError::Offline(_) | ApiError::Auth(_))) => {
                    // Not the message's fault: the attempt does not count.
                    let wait = match e {
                        ApiError::Auth(_) => AUTH_RETRY,
                        _ => OFFLINE_RETRY,
                    };
                    conn.execute(
                        "UPDATE outbox SET attempts = ?2, offline = 1, next_attempt_at = ?3, \
                         last_error = ?4 WHERE id = ?1",
                        params![id, attempts, now + wait.as_millis() as i64, e.to_string()],
                    )?;
                    thread_of(&conn)?
                }
                Err(e) if attempts + 1 >= MAX_ATTEMPTS => {
                    conn.execute(
                        "UPDATE outbox SET failed = 1, offline = 0, last_error = ?2 WHERE id = ?1",
                        params![id, e.to_string()],
                    )?;
                    outcome = Some(crate::SendOutcome::Failed);
                    thread_of(&conn)?
                }
                Err(e) => {
                    conn.execute(
                        "UPDATE outbox SET offline = 0, next_attempt_at = ?2, last_error = ?3 \
                         WHERE id = ?1",
                        params![id, now + backoff(attempts + 1).as_millis() as i64, e.to_string()],
                    )?;
                    thread_of(&conn)?
                }
            }
        };
        self.notifier.data_changed(threads, sent_keys());
        self.notifier.status_changed(self.status());
        if let Some(outcome) = outcome {
            self.notifier.send_finished(outcome);
        }
        Ok(())
    }
}
