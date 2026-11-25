//! Local drafts (ADR 0004, slice 3). Compose saves while you type and on
//! Esc; every write carries the compose session's `draft_key` and a revision
//! (`draft_rev`), so writes can arrive out of order and the newest wins.
//!
//! A sent draft stays (hidden, `outbox_id` set) until Gmail confirms; a
//! failed send shows it in Drafts again. Discard hides the row; it is
//! deleted once the undo window has passed. Gmail drafts come in slice 4.

use std::time::Duration;

use tidemail_db::rusqlite::{params, Connection, OptionalExtension};
use tidemail_db::types::OutgoingMail;

use crate::{outbox, Error, Inner, Result};

/// Discard can be undone this long.
pub const DISCARD_UNDO: Duration = Duration::from_secs(5);

/// The draft list label key (Drafts view).
pub const DRAFT: &str = "DRAFT";

fn snippet(body: &str) -> String {
    let flat: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    flat.chars().take(200).collect()
}

/// Insert or update the row of `mail.draft_key` unless it holds a newer
/// revision. Returns the row id and whether the row is new.
pub(crate) fn upsert(
    conn: &Connection,
    mail: &OutgoingMail,
    outbox_id: Option<i64>,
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
    conn.prepare_cached(
        "INSERT INTO drafts (key, account_id, thread_id, to_addr, cc, bcc, subject, body, \
         reply_json, snippet, updated_at, outbox_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12) \
         ON CONFLICT(key) DO UPDATE SET account_id = excluded.account_id, \
         thread_id = excluded.thread_id, to_addr = excluded.to_addr, cc = excluded.cc, \
         bcc = excluded.bcc, subject = excluded.subject, body = excluded.body, \
         reply_json = excluded.reply_json, snippet = excluded.snippet, \
         updated_at = excluded.updated_at, outbox_id = excluded.outbox_id \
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
    ])?;
    let id = match existing {
        Some(id) => id,
        None => conn
            .prepare_cached("SELECT id FROM drafts WHERE key = ?1")?
            .query_row([&mail.draft_key], |r| r.get(0))?,
    };
    Ok((id, existing.is_none()))
}

/// The draft as compose fields, with its key and revision.
fn load(conn: &Connection, id: i64) -> Result<Option<OutgoingMail>> {
    let row = conn
        .prepare_cached(
            "SELECT account_id, to_addr, cc, bcc, subject, body, reply_json, key, updated_at \
             FROM drafts WHERE id = ?1",
        )?
        .query_row([id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, i64>(8)?,
            ))
        })
        .optional()?;
    let Some((account_id, to, cc, bcc, subject, body, reply, key, rev)) = row else {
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
    }))
}

fn thread_of(conn: &Connection, key: &str) -> Result<Option<i64>> {
    Ok(conn
        .prepare_cached("SELECT thread_id FROM drafts WHERE key = ?1")?
        .query_row([key], |r| r.get(0))
        .optional()?
        .flatten())
}

impl Inner {
    /// Delete discarded drafts whose undo window has passed.
    fn purge_discarded(&self, conn: &Connection) -> Result<()> {
        let before = self.clock.now_ms() - DISCARD_UNDO.as_millis() as i64;
        conn.execute(
            "DELETE FROM drafts WHERE discarded_at IS NOT NULL AND discarded_at <= ?1",
            [before],
        )?;
        Ok(())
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
            let (_, new) = upsert(&conn, mail, None)?;
            (new, thread_of(&conn, &mail.draft_key)?)
        };
        self.drafts_changed(thread, new);
        Ok(())
    }

    /// Remove a draft at once (compose closed with nothing worth keeping).
    pub fn delete_draft(&self, key: &str) -> Result<()> {
        let (thread, deleted) = {
            let conn = self.fg();
            let thread = thread_of(&conn, key)?;
            let n = conn.execute(
                "DELETE FROM drafts WHERE key = ?1 AND outbox_id IS NULL",
                [key],
            )?;
            (thread, n > 0)
        };
        if deleted {
            self.drafts_changed(thread, true);
        }
        Ok(())
    }

    /// Save `mail` as it is, then hide it; deleted after `DISCARD_UNDO`
    /// unless `restore_draft` comes first.
    pub fn discard_draft(&self, mail: &OutgoingMail) -> Result<()> {
        let thread = {
            let conn = self.fg();
            self.purge_discarded(&conn)?;
            upsert(&conn, mail, None)?;
            conn.execute(
                "UPDATE drafts SET discarded_at = ?2 WHERE key = ?1",
                params![mail.draft_key, self.clock.now_ms()],
            )?;
            thread_of(&conn, &mail.draft_key)?
        };
        self.drafts_changed(thread, true);
        Ok(())
    }

    /// Undo a discard. `None` when the draft is already deleted.
    pub fn restore_draft(&self, key: &str) -> Result<Option<OutgoingMail>> {
        let (mail, thread) = {
            let conn = self.fg();
            self.purge_discarded(&conn)?;
            conn.execute("UPDATE drafts SET discarded_at = NULL WHERE key = ?1", [key])?;
            let id: Option<i64> = conn
                .prepare_cached("SELECT id FROM drafts WHERE key = ?1")?
                .query_row([key], |r| r.get(0))
                .optional()?;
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
    /// the outbox (its local sent copy goes) first.
    pub fn open_draft(&self, id: i64) -> Result<Option<OutgoingMail>> {
        let mut conn = self.fg();
        let tx = conn.transaction()?;
        let failed: Option<i64> = tx
            .prepare_cached(
                "SELECT o.id FROM drafts d JOIN outbox o ON o.id = d.outbox_id \
                 WHERE d.id = ?1 AND o.failed = 1",
            )?
            .query_row([id], |r| r.get(0))
            .optional()?;
        let taken = match failed {
            Some(o) => outbox::delete_local(&tx, o)?,
            None => None,
        };
        let mail = load(&tx, id)?;
        tx.commit()?;
        drop(conn);
        if let Some((_, thread)) = taken {
            self.notifier.data_changed(vec![thread], vec!["SENT".into()]);
            self.notifier.status_changed(self.status());
        }
        Ok(mail)
    }
}
