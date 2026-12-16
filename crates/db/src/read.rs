//! Read queries used by the UI. All use cached prepared statements and an
//! index range scan (checked by tests with EXPLAIN QUERY PLAN).

use rusqlite::{params, Connection, OptionalExtension, Result, Row};

use crate::types::*;

/// Hard cap on rows per IPC call.
pub const MAX_PAGE: u32 = 100;

/// A local draft (alias `d`) is shown: not discarded, and not on its way out
/// (in the outbox and not failed).
macro_rules! draft_visible {
    () => {
        "d.discarded_at IS NULL AND (d.outbox_id IS NULL OR EXISTS \
         (SELECT 1 FROM outbox o WHERE o.id = d.outbox_id AND o.failed = 1))"
    };
}

/// Columns `thread_row` reads, from `threads` aliased `t`.
macro_rules! thread_cols {
    () => {
        concat!(
            "t.id, t.account_id, t.last_date, t.subject, t.snippet, t.participants, \
             t.message_count, t.unread_count, t.has_attachment, t.is_starred, \
             EXISTS (SELECT 1 FROM drafts d WHERE d.thread_id = t.id AND ",
            draft_visible!(),
            "), t.project"
        )
    };
}

/// Columns `thread_row` reads, from `threads` aliased `t`.
pub const THREAD_COLS: &str = thread_cols!();

pub const SQL_LIST_UNIFIED: &str = concat!(
    "SELECT ",
    thread_cols!(),
    " FROM thread_labels tl JOIN threads t ON t.id = tl.thread_id \
     WHERE tl.label_key = ?1 AND (tl.last_date, tl.thread_id) < (?2, ?3) \
     ORDER BY tl.last_date DESC, tl.thread_id DESC LIMIT ?4"
);

pub const SQL_LIST_ACCOUNT: &str = concat!(
    "SELECT ",
    thread_cols!(),
    " FROM thread_labels tl JOIN threads t ON t.id = tl.thread_id \
     WHERE tl.account_id = ?5 AND tl.label_key = ?1 AND (tl.last_date, tl.thread_id) < (?2, ?3) \
     ORDER BY tl.last_date DESC, tl.thread_id DESC LIMIT ?4"
);

/// Most drafts the Drafts view lists.
pub const MAX_DRAFTS: u32 = 500;

pub const SQL_LIST_DRAFTS: &str = concat!(
    "SELECT d.id, d.account_id, d.thread_id, d.to_addr, d.subject, d.snippet, d.updated_at, \
     EXISTS (SELECT 1 FROM outbox o WHERE o.id = d.outbox_id AND o.failed = 1) \
     FROM drafts d WHERE (?1 IS NULL OR d.account_id = ?1) AND ",
    draft_visible!(),
    " ORDER BY d.updated_at DESC LIMIT ?2"
);

const SQL_THREAD_DRAFTS: &str = concat!(
    "SELECT d.id, d.account_id, d.thread_id, d.to_addr, d.subject, d.snippet, d.updated_at, \
     EXISTS (SELECT 1 FROM outbox o WHERE o.id = d.outbox_id AND o.failed = 1) \
     FROM drafts d WHERE d.thread_id = ?1 AND ",
    draft_visible!(),
    " ORDER BY d.updated_at, d.id"
);

fn draft_row(r: &Row) -> Result<DraftRow> {
    Ok(DraftRow {
        id: r.get(0)?,
        account_id: r.get(1)?,
        thread_id: r.get(2)?,
        to: r.get(3)?,
        subject: r.get(4)?,
        snippet: r.get(5)?,
        updated_at: r.get(6)?,
        failed: r.get(7)?,
    })
}

/// Drafts of one account, or of all, newest first (the Drafts view).
pub fn list_drafts(conn: &Connection, account_id: Option<i64>) -> Result<Vec<DraftRow>> {
    conn.prepare_cached(SQL_LIST_DRAFTS)?
        .query_map(params![account_id, MAX_DRAFTS], draft_row)?
        .collect()
}

pub fn thread_row(r: &Row) -> Result<ThreadRow> {
    Ok(ThreadRow {
        id: r.get(0)?,
        account_id: r.get(1)?,
        last_date: r.get(2)?,
        subject: r.get(3)?,
        snippet: r.get(4)?,
        participants: r.get(5)?,
        message_count: r.get(6)?,
        unread_count: r.get(7)?,
        has_attachment: r.get(8)?,
        is_starred: r.get(9)?,
        has_draft: r.get(10)?,
        project: r.get(11)?,
    })
}

pub fn list_accounts(conn: &Connection) -> Result<Vec<Account>> {
    let mut st = conn.prepare_cached(
        "SELECT id, email, display_name, color, signature, signed_out FROM accounts          ORDER BY sort_order, id",
    )?;
    let rows = st.query_map([], |r| {
        Ok(Account {
            id: r.get(0)?,
            email: r.get(1)?,
            display_name: r.get(2)?,
            color: r.get(3)?,
            signature: r.get(4)?,
            signed_out: r.get(5)?,
        })
    })?;
    rows.collect()
}

/// Labels of one account, or of all accounts when `account_id` is `None`.
pub fn list_labels(conn: &Connection, account_id: Option<i64>) -> Result<Vec<Label>> {
    let mut st = conn.prepare_cached(
        "SELECT id, account_id, gmail_id, label_key, name, is_system, color, hidden FROM labels \
         WHERE ?1 IS NULL OR account_id = ?1 ORDER BY account_id, is_system DESC, name",
    )?;
    let rows = st.query_map([account_id], |r| {
        Ok(Label {
            id: r.get(0)?,
            account_id: r.get(1)?,
            gmail_id: r.get(2)?,
            label_key: r.get(3)?,
            name: r.get(4)?,
            is_system: r.get(5)?,
            color: r.get(6)?,
            hidden: r.get(7)?,
        })
    })?;
    rows.collect()
}

/// One page of threads in a view, newest first.
pub fn list_threads(
    conn: &Connection,
    view: &View,
    cursor: Option<Cursor>,
    limit: u32,
) -> Result<ThreadPage> {
    let limit = limit.clamp(1, MAX_PAGE);
    let (date, id) = cursor.map_or((i64::MAX, i64::MAX), |c| (c.last_date, c.thread_id));
    // Fetch one extra row to learn whether another page exists.
    let fetch = limit + 1;
    let mut items: Vec<ThreadRow> = match view.account_id {
        None => {
            let mut st = conn.prepare_cached(SQL_LIST_UNIFIED)?;
            let rows = st.query_map(params![view.label_key, date, id, fetch], thread_row)?;
            rows.collect::<Result<_>>()?
        }
        Some(acct) => {
            let mut st = conn.prepare_cached(SQL_LIST_ACCOUNT)?;
            let rows = st.query_map(params![view.label_key, date, id, fetch, acct], thread_row)?;
            rows.collect::<Result<_>>()?
        }
    };
    let has_more = items.len() as u32 > limit;
    items.truncate(limit as usize);
    let next = has_more.then(|| {
        let last = items.last().expect("non-empty page");
        Cursor {
            last_date: last.last_date,
            thread_id: last.id,
        }
    });
    Ok(ThreadPage { items, next })
}

pub const SQL_UNREAD_UNIFIED: &str = "SELECT t.id FROM thread_labels tl \
     JOIN threads t ON t.id = tl.thread_id WHERE tl.label_key = ?1 AND t.unread_count > 0 \
     AND NOT EXISTS (SELECT 1 FROM accounts a WHERE a.id = t.account_id AND a.signed_out = 1)";

pub const SQL_UNREAD_ACCOUNT: &str = "SELECT t.id FROM thread_labels tl \
     JOIN threads t ON t.id = tl.thread_id \
     WHERE tl.account_id = ?2 AND tl.label_key = ?1 AND t.unread_count > 0 \
     AND NOT EXISTS (SELECT 1 FROM accounts a WHERE a.id = t.account_id AND a.signed_out = 1)";

/// Ids of every unread thread in a view (for "mark all read"). Not those of
/// signed-out accounts: they are read-only.
pub fn unread_thread_ids(conn: &Connection, view: &View) -> Result<Vec<i64>> {
    match view.account_id {
        None => conn
            .prepare_cached(SQL_UNREAD_UNIFIED)?
            .query_map(params![view.label_key], |r| r.get(0))?
            .collect(),
        Some(acct) => conn
            .prepare_cached(SQL_UNREAD_ACCOUNT)?
            .query_map(params![view.label_key, acct], |r| r.get(0))?
            .collect(),
    }
}

pub const SQL_UNSTARRED_UNIFIED: &str = "SELECT t.id, t.last_date FROM thread_labels tl \
     JOIN threads t ON t.id = tl.thread_id WHERE tl.label_key = ?1 AND t.is_starred = 0 \
     AND NOT EXISTS (SELECT 1 FROM accounts a WHERE a.id = t.account_id AND a.signed_out = 1)";

pub const SQL_UNSTARRED_ACCOUNT: &str = "SELECT t.id, t.last_date FROM thread_labels tl \
     JOIN threads t ON t.id = tl.thread_id \
     WHERE tl.account_id = ?2 AND tl.label_key = ?1 AND t.is_starred = 0 \
     AND NOT EXISTS (SELECT 1 FROM accounts a WHERE a.id = t.account_id AND a.signed_out = 1)";

/// Id and date of every thread in a view that "Archive all" takes: not the
/// starred ones, and not those of signed-out accounts (read-only).
pub fn unstarred_threads(conn: &Connection, view: &View) -> Result<Vec<(i64, i64)>> {
    let row = |r: &Row| Ok((r.get(0)?, r.get(1)?));
    match view.account_id {
        None => conn
            .prepare_cached(SQL_UNSTARRED_UNIFIED)?
            .query_map(params![view.label_key], row)?
            .collect(),
        Some(acct) => conn
            .prepare_cached(SQL_UNSTARRED_ACCOUNT)?
            .query_map(params![view.label_key, acct], row)?
            .collect(),
    }
}

pub fn get_thread(conn: &Connection, thread_id: i64) -> Result<Option<ThreadDetail>> {
    let thread = conn
        .prepare_cached(&format!(
            "SELECT {THREAD_COLS} FROM threads t WHERE t.id = ?1"
        ))?
        .query_row([thread_id], thread_row)
        .optional()?;
    let Some(thread) = thread else {
        return Ok(None);
    };

    let mut messages: Vec<MessageMeta> = conn
        .prepare_cached(
            "SELECT m.id, m.from_name, m.from_email, m.to_text, m.subject, m.snippet, \
             m.internal_date, m.is_unread, m.is_starred, m.has_attachment, m.body_state, \
             o.failed, o.offline FROM messages m LEFT JOIN outbox o ON o.message_id = m.id \
             WHERE m.thread_id = ?1 ORDER BY m.internal_date, m.id",
        )?
        .query_map([thread_id], |r| {
            Ok(MessageMeta {
                id: r.get(0)?,
                from_name: r.get(1)?,
                from_email: r.get(2)?,
                to_text: r.get(3)?,
                subject: r.get(4)?,
                snippet: r.get(5)?,
                internal_date: r.get(6)?,
                is_unread: r.get(7)?,
                is_starred: r.get(8)?,
                has_attachment: r.get(9)?,
                body_state: BodyState::from_db(r.get(10)?),
                attachments: Vec::new(),
                send_state: match (r.get::<_, Option<bool>>(11)?, r.get::<_, Option<bool>>(12)?) {
                    (None, _) => None,
                    (Some(true), _) => Some(SendState::Failed),
                    (Some(false), Some(true)) => Some(SendState::Queued),
                    (Some(false), _) => Some(SendState::Sending),
                },
            })
        })?
        .collect::<Result<_>>()?;

    if messages.iter().any(|m| m.has_attachment) {
        let mut st = conn.prepare_cached(
            "SELECT a.id, a.message_id, a.filename, a.mime_type, a.size, a.content_id, \
             a.is_inline, a.local_path \
             FROM messages m JOIN attachments a ON a.message_id = m.id \
             WHERE m.thread_id = ?1 ORDER BY a.id",
        )?;
        let atts = st.query_map([thread_id], |r| {
            Ok(Attachment {
                id: r.get(0)?,
                message_id: r.get(1)?,
                filename: r.get(2)?,
                mime_type: r.get(3)?,
                size: r.get(4)?,
                content_id: r.get(5)?,
                is_inline: r.get(6)?,
                local_path: r.get(7)?,
            })
        })?;
        for a in atts {
            let a = a?;
            if let Some(m) = messages.iter_mut().find(|m| m.id == a.message_id) {
                m.attachments.push(a);
            }
        }
    }

    let label_keys = conn
        .prepare_cached("SELECT label_key FROM thread_labels WHERE thread_id = ?1")?
        .query_map([thread_id], |r| r.get(0))?
        .collect::<Result<_>>()?;

    let drafts = conn
        .prepare_cached(SQL_THREAD_DRAFTS)?
        .query_map([thread_id], draft_row)?
        .collect::<Result<_>>()?;

    Ok(Some(ThreadDetail {
        thread,
        messages,
        label_keys,
        drafts,
    }))
}

/// Body of one message, or `None` when it is not stored yet.
// CROSS JOIN fixes the join order: without ANALYZE stats SQLite would scan
// thread_labels.
pub const SQL_UNREAD_COUNTS: &str = "SELECT tl.account_id, tl.label_key, COUNT(*)      FROM threads t CROSS JOIN thread_labels tl ON tl.thread_id = t.id      WHERE t.unread_count > 0 GROUP BY tl.account_id, tl.label_key";

/// Unread threads per account and label. Labels with none are absent.
pub fn unread_counts(conn: &Connection) -> Result<Vec<UnreadCount>> {
    let mut st = conn.prepare_cached(SQL_UNREAD_COUNTS)?;
    let rows = st.query_map([], |r| {
        Ok(UnreadCount {
            account_id: r.get(0)?,
            label_key: r.get(1)?,
            count: r.get(2)?,
        })
    })?;
    rows.collect()
}

/// The sender whose group `t` sets for a thread; `None` without received mail.
pub fn thread_sender(conn: &Connection, thread_id: i64) -> Result<Option<ThreadSender>> {
    let email: Option<String> = conn
        .prepare_cached(
            "SELECT m.from_email FROM messages m WHERE m.thread_id = ?1 AND m.from_email <> '' \
             AND NOT EXISTS (SELECT 1 FROM message_labels ml JOIN labels l ON l.id = ml.label_id \
                             WHERE ml.message_id = m.id AND l.gmail_id IN ('SENT', 'DRAFT')) \
             ORDER BY m.internal_date DESC, m.id DESC LIMIT 1",
        )?
        .query_row([thread_id], |r| r.get(0))
        .optional()?;
    email
        .map(|email| {
            Ok(ThreadSender {
                sender_choice: sender_group(conn, &email)?,
                domain_choice: sender_group(conn, domain_pattern(&email))?,
                email,
            })
        })
        .transpose()
}

/// The user's group choice for a sender or a domain ("@x.io").
pub fn sender_group(conn: &Connection, pattern: &str) -> Result<Option<InboxGroup>> {
    conn.prepare_cached("SELECT grp FROM sender_groups WHERE pattern = ?1")?
        .query_row([pattern], |r| Ok(InboxGroup::from_db(r.get(0)?)))
        .optional()
}

pub fn get_body(conn: &Connection, message_id: i64) -> Result<Option<Body>> {
    conn.prepare_cached(
        "SELECT b.message_id, b.html_sanitized, b.text, b.sanitizer_version, \
         COALESCE(sp.load_images, 0) \
         FROM bodies b JOIN messages m ON m.id = b.message_id \
         LEFT JOIN sender_prefs sp ON sp.email = m.from_email \
         WHERE b.message_id = ?1",
    )?
    .query_row([message_id], |r| {
        Ok(Body {
            message_id: r.get(0)?,
            html: r.get(1)?,
            text: r.get(2)?,
            sanitizer_version: r.get(3)?,
            load_images: r.get(4)?,
        })
    })
    .optional()
}

/// Drafts and unsent messages that signing out of the account deletes.
/// Drafts, unsent messages and downloaded attachment files of an account:
/// what "Sign out and delete data" removes.
pub fn sign_out_losses(conn: &Connection, account_id: i64) -> Result<(i64, i64, i64)> {
    let drafts = conn.query_row(
        "SELECT count(*) FROM drafts WHERE account_id = ?1 AND outbox_id IS NULL \
         AND discarded_at IS NULL",
        [account_id],
        |r| r.get(0),
    )?;
    let unsent = conn.query_row(
        "SELECT count(*) FROM outbox WHERE account_id = ?1",
        [account_id],
        |r| r.get(0),
    )?;
    let files = conn.query_row(
        "SELECT count(*) FROM attachments a JOIN messages m ON m.id = a.message_id \
         WHERE m.account_id = ?1 AND a.local_path IS NOT NULL",
        [account_id],
        |r| r.get(0),
    )?;
    Ok((drafts, unsent, files))
}

/// Every stored message's sender, recipients (`to_text`: To and Cc) and
/// date, for recipient autocomplete (ADR 0004). A full scan: run it off the
/// UI thread.
pub fn for_each_address_row(
    conn: &Connection,
    mut f: impl FnMut(&str, &str, &str, i64),
) -> Result<()> {
    let mut st = conn.prepare_cached(
        "SELECT from_name, from_email, to_text, internal_date FROM messages",
    )?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        f(
            r.get_ref(0)?.as_str().unwrap_or_default(),
            r.get_ref(1)?.as_str().unwrap_or_default(),
            r.get_ref(2)?.as_str().unwrap_or_default(),
            r.get(3)?,
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_out_losses_counts_nothing_for_empty_account() {
        let conn = crate::open_in_memory().unwrap();
        assert_eq!(sign_out_losses(&conn, 1).unwrap(), (0, 0, 0));
    }

    #[test]
    fn address_rows_give_sender_recipients_and_date() {
        let conn = crate::open_in_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO accounts (id, email, color, sort_order) VALUES (1, 'me@x.io', '#123456', 0);
             INSERT INTO threads (id, account_id, gmail_id, last_date, subject, snippet, participants,
                                  message_count, unread_count, has_attachment, is_starred)
               VALUES (1, 1, 't1', 0, 's', '', '', 1, 0, 0, 0);
             INSERT INTO messages (id, account_id, gmail_id, thread_id, from_name, from_email, to_text,
                                   subject, snippet, internal_date, is_unread, is_starred,
                                   has_attachment, body_state)
               VALUES (1, 1, 'm1', 1, 'Ann', 'ann@y.io', 'me@x.io, Bo <bo@z.io>', 's', '', 42, 0, 0, 0, 0);",
        )
        .unwrap();
        let mut seen = Vec::new();
        for_each_address_row(&conn, |n, e, to, d| seen.push((n.to_owned(), e.to_owned(), to.to_owned(), d)))
            .unwrap();
        assert_eq!(
            seen,
            [("Ann".into(), "ann@y.io".into(), "me@x.io, Bo <bo@z.io>".into(), 42)]
        );
    }

    #[test]
    fn unread_thread_ids_skip_read_threads_and_signed_out_accounts() {
        let conn = crate::open_in_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO accounts (id, email, color, sort_order, signed_out)
               VALUES (1, 'a@x.io', '#1', 0, 0), (2, 'b@x.io', '#2', 1, 1), (3, 'c@x.io', '#3', 2, 0);
             INSERT INTO threads (id, account_id, gmail_id, last_date, subject, snippet, participants,
                                  message_count, unread_count, has_attachment, is_starred)
               VALUES (1, 1, 't1', 0, '', '', '', 1, 1, 0, 0), (2, 1, 't2', 0, '', '', '', 1, 0, 0, 0),
                      (3, 2, 't3', 0, '', '', '', 1, 1, 0, 0), (4, 3, 't4', 0, '', '', '', 1, 1, 0, 0);
             INSERT INTO thread_labels (thread_id, account_id, label_key, last_date)
               VALUES (1, 1, 'INBOX', 0), (2, 1, 'INBOX', 0), (3, 2, 'INBOX', 0), (4, 3, 'INBOX', 0);",
        )
        .unwrap();
        let ids = |account_id| {
            let view = View { label_key: "INBOX".into(), account_id };
            unread_thread_ids(&conn, &view).unwrap()
        };
        assert_eq!(ids(None), [4, 1]);
        assert_eq!(ids(Some(1)), [1]);
        assert!(ids(Some(2)).is_empty());

        // "Archive all": read ones too, but not a starred one.
        conn.execute("UPDATE threads SET is_starred = 1, last_date = 7 WHERE id = 4", []).unwrap();
        let unstarred = |account_id| {
            let view = View { label_key: "INBOX".into(), account_id };
            unstarred_threads(&conn, &view).unwrap()
        };
        assert_eq!(unstarred(None), [(2, 0), (1, 0)]);
        assert!(unstarred(Some(2)).is_empty() && unstarred(Some(3)).is_empty());
        conn.execute("UPDATE threads SET is_starred = 0 WHERE id = 4", []).unwrap();
        assert_eq!(unstarred(Some(3)), [(4, 7)]);
    }

    fn plan(conn: &Connection, sql: &str) -> String {
        let mut st = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let n = st.parameter_count();
        let args: Vec<i64> = vec![1; n];
        let rows = st
            .query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3))
            .unwrap();
        rows.map(|r| r.unwrap()).collect::<Vec<_>>().join("\n")
    }

    fn assert_no_scan(conn: &Connection, sql: &str) {
        let p = plan(conn, sql);
        for line in p.lines() {
            assert!(
                !line.starts_with("SCAN") && !line.contains("TEMP B-TREE"),
                "full scan or sort in plan for {sql}:\n{p}"
            );
        }
    }

    #[test]
    fn list_queries_use_indexes() {
        let conn = crate::open_in_memory().unwrap();
        assert_no_scan(&conn, SQL_LIST_UNIFIED);
        assert_no_scan(&conn, SQL_LIST_ACCOUNT);
        assert_no_scan(&conn, SQL_UNREAD_UNIFIED);
        assert_no_scan(&conn, SQL_UNREAD_ACCOUNT);
        assert_no_scan(&conn, SQL_UNSTARRED_UNIFIED);
        assert_no_scan(&conn, SQL_UNSTARRED_ACCOUNT);
    }

    /// Reads only unread threads (partial index), then their labels by index.
    #[test]
    fn unread_counts_use_partial_index() {
        let conn = crate::open_in_memory().unwrap();
        let p = plan(&conn, SQL_UNREAD_COUNTS);
        assert!(
            p.contains("USING INDEX threads_unread")
                || p.contains("USING COVERING INDEX threads_unread"),
            "{p}"
        );
        assert!(
            p.contains("SEARCH tl USING INDEX thread_labels_thread"),
            "{p}"
        );
    }

    #[test]
    fn thread_and_body_queries_use_indexes() {
        let conn = crate::open_in_memory().unwrap();
        for sql in [
            "SELECT id FROM messages WHERE thread_id = ?1 ORDER BY internal_date, id",
            "SELECT a.id FROM messages m JOIN attachments a ON a.message_id = m.id WHERE m.thread_id = ?1",
            "SELECT label_key FROM thread_labels WHERE thread_id = ?1",
            "SELECT b.text, COALESCE(sp.load_images, 0) FROM bodies b JOIN messages m ON m.id = b.message_id \
             LEFT JOIN sender_prefs sp ON sp.email = m.from_email WHERE b.message_id = ?1",
        ] {
            assert_no_scan(&conn, sql);
        }
    }
}
