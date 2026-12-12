//! Reply, reply all and forward (ADR 0004, Phase 3 slice 2): find the
//! message a reply answers, make sure its headers and body are stored, and
//! fill the compose fields from it.

use std::collections::HashMap;

use tidemail_db::rusqlite::{params, OptionalExtension};
use tidemail_db::types::{
    MessageHeaders, OutgoingMail, ReplyKind, ReplyRef, ReplySource,
};
use tidemail_db::write;
use tidemail_gmail::compose::{
    field_text, forward_subject, quote_reply, references, reply_recipients, reply_subject,
    Forwarded, Mailbox, Original,
};

use crate::api::Format;
use crate::outbox::LOCAL_PREFIX;
use crate::{store, syncer, Error, Inner, Result};

/// Compose fields for a reply / reply all / forward of `src`. `date` is the
/// original's date as the quote shows it (local time, formatted by the app).
pub fn reply_mail(src: &ReplySource, kind: ReplyKind, date: &str) -> OutgoingMail {
    let h = &src.headers;
    let sender = Mailbox {
        name: src.from_name.clone(),
        email: src.from_email.clone(),
    };
    let (to, cc, subject, body, quote) = match kind {
        ReplyKind::Reply | ReplyKind::ReplyAll => {
            let from = field_text(std::slice::from_ref(&sender));
            let (to, cc) = reply_recipients(
                &Original {
                    from: &from,
                    reply_to: &h.reply_to,
                    to: &h.to,
                    cc: &h.cc,
                },
                kind == ReplyKind::ReplyAll,
                &src.account_email,
            );
            let quote = quote_reply(&format!("On {date}, {sender} wrote:"), &src.body);
            (
                field_text(&to),
                field_text(&cc),
                reply_subject(&src.subject),
                String::new(),
                quote,
            )
        }
        ReplyKind::Forward => {
            let forwarded = Forwarded {
                from: &sender.to_string(),
                date,
                subject: &src.subject,
                to: &h.to,
                cc: &h.cc,
                body: &src.body,
            }
            .text();
            (
                String::new(),
                String::new(),
                forward_subject(&src.subject),
                format!("\n\n{forwarded}"),
                String::new(),
            )
        }
    };
    OutgoingMail {
        account_id: src.account_id,
        to,
        cc,
        bcc: String::new(),
        subject,
        body,
        reply: Some(ReplyRef {
            kind,
            thread_id: src.thread_id,
            in_reply_to: h.message_id.clone(),
            references: references(&h.references, &h.in_reply_to, &h.message_id),
            quote,
            source_message: (kind == ReplyKind::Forward).then_some(src.message_id),
        }),
        ..OutgoingMail::default()
    }
}

struct Last {
    id: i64,
    account_id: i64,
    gmail_id: String,
    stored: bool,
    has_headers: bool,
}

impl Inner {
    /// The last message of a thread (our unsent copies only when nothing
    /// else is there), with its headers and body. Messages stored before
    /// migration 0009, or without a body yet, are fetched from Gmail first
    /// (one `messages.get`, 5 units); offline, the reply is built from what
    /// is stored (To from the joined To / Cc text, no threading ids).
    pub async fn reply_source(&self, thread_id: i64) -> Result<ReplySource> {
        let last = {
            let conn = self.fg();
            let last = conn.prepare_cached(
                "SELECT m.id, m.account_id, m.gmail_id, m.body_state = 1, \
                 EXISTS (SELECT 1 FROM message_headers h WHERE h.message_id = m.id) \
                 FROM messages m WHERE m.thread_id = ?1 \
                 ORDER BY m.gmail_id LIKE 'local-%', m.internal_date DESC, m.id DESC LIMIT 1",
            )?
            .query_row([thread_id], |r| {
                Ok(Last {
                    id: r.get(0)?,
                    account_id: r.get(1)?,
                    gmail_id: r.get(2)?,
                    stored: r.get(3)?,
                    has_headers: r.get(4)?,
                })
            })
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("thread {thread_id}")))?;
            last
        };
        if !(last.stored && last.has_headers) && !last.gmail_id.starts_with(LOCAL_PREFIX) {
            if let Err(e) = self.fetch_original(&last).await {
                eprintln!("tidemail-sync: reply: original not fetched: {e}");
            }
        }
        let conn = self.fg();
        let src = conn
            .prepare_cached(
                "SELECT a.email, m.from_name, m.from_email, m.internal_date, m.subject, \
                 m.to_text, COALESCE(b.text, m.snippet), \
                 h.to_raw, h.cc_raw, h.reply_to, h.rfc_id, h.refs, h.in_reply_to \
                 FROM messages m JOIN accounts a ON a.id = m.account_id \
                 LEFT JOIN bodies b ON b.message_id = m.id \
                 LEFT JOIN message_headers h ON h.message_id = m.id WHERE m.id = ?1",
            )?
            .query_row([last.id], |r| {
                let to_text: String = r.get(5)?;
                let headers = match r.get::<_, Option<String>>(7)? {
                    Some(to) => MessageHeaders {
                        to,
                        cc: r.get(8)?,
                        reply_to: r.get(9)?,
                        message_id: r.get(10)?,
                        references: r.get(11)?,
                        in_reply_to: r.get(12)?,
                    },
                    None => MessageHeaders {
                        to: to_text,
                        ..MessageHeaders::default()
                    },
                };
                Ok(ReplySource {
                    account_id: last.account_id,
                    account_email: r.get(0)?,
                    thread_id,
                    message_id: last.id,
                    from_name: r.get(1)?,
                    from_email: r.get(2)?,
                    date_ms: r.get(3)?,
                    subject: r.get(4)?,
                    body: r.get(6)?,
                    headers,
                })
            })?;
        Ok(src)
    }

    /// `messages.get` (full) for one message: body and headers.
    async fn fetch_original(&self, last: &Last) -> Result<()> {
        let api = {
            let conn = self.fg();
            self.api_for(&conn, last.account_id)?
        };
        let fetched = api
            .get_messages(std::slice::from_ref(&last.gmail_id), Format::Full)
            .await?;
        let Some(m) = fetched.first() else {
            return Ok(());
        };
        let blobs: HashMap<String, Vec<u8>> = syncer::inline_blobs(&*api, m).await;
        let thread = {
            let mut conn = self.fg();
            let tx = conn.transaction()?;
            store::ingest_full(&tx, last.id, m, &blobs)?;
            let t: i64 = tx.query_row(
                "SELECT thread_id FROM messages WHERE id = ?1",
                params![last.id],
                |r| r.get(0),
            )?;
            write::recompute_thread(&tx, t)?;
            tx.commit()?;
            t
        };
        self.notifier.data_changed(vec![thread], vec![]);
        Ok(())
    }
}
