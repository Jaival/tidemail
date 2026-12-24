//! Write helpers shared by the sync engine and the fake mailbox generator.
//! FTS rows are not touched here; see `tidemail-search::fts`.

use rusqlite::{params, Connection, OptionalExtension, Result};

use crate::{
    read,
    types::{
        domain_pattern, project_key, project_name, BodyState, InboxGroup, MessageHeaders,
        ARCHIVE_KEY,
    },
};

pub struct NewAccount<'a> {
    pub email: &'a str,
    pub display_name: Option<&'a str>,
    pub color: &'a str,
    pub sort_order: i64,
}

pub fn insert_account(conn: &Connection, a: &NewAccount) -> Result<i64> {
    conn.prepare_cached(
        "INSERT INTO accounts (email, display_name, color, sort_order) VALUES (?1, ?2, ?3, ?4)",
    )?
    .execute(params![a.email, a.display_name, a.color, a.sort_order])?;
    Ok(conn.last_insert_rowid())
}

/// The account's signature (Markdown subset; empty: none).
pub fn set_signature(conn: &Connection, account_id: i64, signature: &str) -> Result<()> {
    conn.prepare_cached("UPDATE accounts SET signature = ?2 WHERE id = ?1")?
        .execute(params![account_id, signature])?;
    Ok(())
}

/// Mark an account signed out (kept, read-only) or signed in again.
pub fn set_signed_out(conn: &Connection, account_id: i64, signed_out: bool) -> Result<()> {
    conn.prepare_cached("UPDATE accounts SET signed_out = ?2 WHERE id = ?1")?
        .execute(params![account_id, signed_out])?;
    Ok(())
}

/// Key used in `thread_labels`: system labels are shared across accounts.
pub fn label_key(account_id: i64, gmail_id: &str, is_system: bool) -> String {
    if is_system {
        gmail_id.to_owned()
    } else {
        format!("u:{account_id}:{gmail_id}")
    }
}

pub fn upsert_label(
    conn: &Connection,
    account_id: i64,
    gmail_id: &str,
    name: &str,
    is_system: bool,
    color: Option<&str>,
) -> Result<i64> {
    let key = label_key(account_id, gmail_id, is_system);
    conn.prepare_cached(
        "INSERT INTO labels (account_id, gmail_id, label_key, name, is_system, color) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT (account_id, gmail_id) DO UPDATE SET name = excluded.name, color = excluded.color \
         RETURNING id",
    )?
    .query_row(params![account_id, gmail_id, key, name, is_system, color], |r| r.get(0))
}

/// Id of the thread row for a Gmail thread id, creating an empty shell if
/// needed. Call `recompute_thread` after its messages change.
pub fn ensure_thread(conn: &Connection, account_id: i64, gmail_thread_id: &str) -> Result<i64> {
    if let Some(id) = conn
        .prepare_cached("SELECT id FROM threads WHERE account_id = ?1 AND gmail_id = ?2")?
        .query_row(params![account_id, gmail_thread_id], |r| r.get(0))
        .optional()?
    {
        return Ok(id);
    }
    conn.prepare_cached(
        "INSERT INTO threads (account_id, gmail_id, last_date, subject, snippet, participants, \
         message_count, unread_count, has_attachment, is_starred) \
         VALUES (?1, ?2, 0, '', '', '', 0, 0, 0, 0)",
    )?
    .execute(params![account_id, gmail_thread_id])?;
    Ok(conn.last_insert_rowid())
}

pub struct NewMessage<'a> {
    pub account_id: i64,
    pub gmail_id: &'a str,
    pub thread_id: i64,
    pub from_name: &'a str,
    pub from_email: &'a str,
    pub to_text: &'a str,
    pub subject: &'a str,
    pub snippet: &'a str,
    pub internal_date: i64,
    pub is_unread: bool,
    pub is_starred: bool,
    pub has_attachment: bool,
    pub body_state: BodyState,
}

/// Stores `from_email` lowercased, so `sender_prefs` lookups match.
/// Pass the lowercased address to `tidemail_search::fts` as well.
pub fn insert_message(conn: &Connection, m: &NewMessage) -> Result<i64> {
    conn.prepare_cached(
        "INSERT INTO messages (account_id, gmail_id, thread_id, from_name, from_email, to_text, \
         subject, snippet, internal_date, is_unread, is_starred, has_attachment, body_state) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )?
    .execute(params![
        m.account_id,
        m.gmail_id,
        m.thread_id,
        m.from_name,
        m.from_email.to_ascii_lowercase(),
        m.to_text,
        m.subject,
        m.snippet,
        m.internal_date,
        m.is_unread,
        m.is_starred,
        m.has_attachment,
        m.body_state.to_db(),
    ])?;
    Ok(conn.last_insert_rowid())
}

/// Replace the label set of a message. Labels that are gone are left out (an
/// undo can hold one that Gmail deleted since). Call `recompute_thread`
/// afterwards.
pub fn set_message_labels(conn: &Connection, message_id: i64, label_ids: &[i64]) -> Result<()> {
    conn.prepare_cached("DELETE FROM message_labels WHERE message_id = ?1")?
        .execute([message_id])?;
    let mut st = conn.prepare_cached(
        "INSERT OR IGNORE INTO message_labels (message_id, label_id) \
         SELECT ?1, id FROM labels WHERE id = ?2",
    )?;
    for l in label_ids {
        st.execute([message_id, *l])?;
    }
    Ok(())
}

pub fn upsert_body(
    conn: &Connection,
    message_id: i64,
    html_sanitized: Option<&str>,
    text: &str,
    sanitizer_version: u32,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO bodies (message_id, html_sanitized, text, sanitizer_version) \
         VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (message_id) DO UPDATE SET html_sanitized = excluded.html_sanitized, \
         text = excluded.text, sanitizer_version = excluded.sanitizer_version",
    )?
    .execute(params![message_id, html_sanitized, text, sanitizer_version])?;
    conn.prepare_cached("UPDATE messages SET body_state = 1 WHERE id = ?1")?
        .execute([message_id])?;
    Ok(())
}

/// Store the reply / threading headers of a message (replaces old values).
pub fn upsert_headers(conn: &Connection, message_id: i64, h: &MessageHeaders) -> Result<()> {
    conn.prepare_cached(
        "INSERT OR REPLACE INTO message_headers          (message_id, to_raw, cc_raw, reply_to, rfc_id, refs, in_reply_to)          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        message_id,
        h.to,
        h.cc,
        h.reply_to,
        h.message_id,
        h.references,
        h.in_reply_to
    ])?;
    Ok(())
}

pub struct NewAttachment<'a> {
    pub message_id: i64,
    pub part_id: &'a str,
    pub gmail_attachment_id: Option<&'a str>,
    pub filename: &'a str,
    pub mime_type: &'a str,
    pub size: u32,
    pub content_id: Option<&'a str>,
    pub is_inline: bool,
}

pub fn insert_attachment(conn: &Connection, a: &NewAttachment) -> Result<i64> {
    conn.prepare_cached(
        "INSERT INTO attachments (message_id, part_id, gmail_attachment_id, filename, mime_type, \
         size, content_id, is_inline) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?
    .execute(params![
        a.message_id,
        a.part_id,
        a.gmail_attachment_id,
        a.filename,
        a.mime_type,
        a.size,
        a.content_id,
        a.is_inline
    ])?;
    Ok(conn.last_insert_rowid())
}

pub fn insert_inline_blob(conn: &Connection, attachment_id: i64, data: &[u8]) -> Result<()> {
    conn.prepare_cached(
        "INSERT OR REPLACE INTO inline_blobs (attachment_id, data) VALUES (?1, ?2)",
    )?
    .execute(params![attachment_id, data])?;
    Ok(())
}

pub fn set_sender_images(conn: &Connection, email: &str, load_images: bool) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO sender_prefs (email, load_images) VALUES (?1, ?2) \
         ON CONFLICT (email) DO UPDATE SET load_images = excluded.load_images",
    )?
    .execute(params![email.to_ascii_lowercase(), load_images])?;
    Ok(())
}

/// Rebuild the denormalized `threads` row and its `thread_labels` from the
/// thread's messages. Deletes the thread when it has no messages left.
/// Call after every message insert, delete or label change. True when mail of
/// ours in this thread moved other threads to another inbox group.
pub fn recompute_thread(conn: &Connection, thread_id: i64) -> Result<bool> {
    let (count, unread, has_att, starred, last): (i64, i64, bool, bool, Option<i64>) = conn
        .prepare_cached(
            "SELECT count(*), COALESCE(sum(is_unread), 0), COALESCE(max(has_attachment), 0), \
             COALESCE(max(is_starred), 0), max(internal_date) FROM messages WHERE thread_id = ?1",
        )?
        .query_row([thread_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
    if count == 0 {
        conn.prepare_cached("DELETE FROM threads WHERE id = ?1")?
            .execute([thread_id])?;
        return Ok(false);
    }
    let last = last.unwrap_or(0);

    let mut subject = String::new();
    let mut snippet = String::new();
    let mut names: Vec<String> = Vec::new();
    {
        let mut st = conn.prepare_cached(
            "SELECT subject, snippet, from_name, from_email FROM messages \
             WHERE thread_id = ?1 ORDER BY internal_date, id",
        )?;
        let mut rows = st.query([thread_id])?;
        let mut first = true;
        while let Some(r) = rows.next()? {
            let s: String = r.get(0)?;
            if first {
                subject = s;
                first = false;
            }
            snippet = r.get(1)?;
            let name: String = r.get(2)?;
            let name = if name.is_empty() { r.get(3)? } else { name };
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let participants = if names.len() > 4 {
        format!("{} … {}", names[0], names[names.len() - 2..].join(", "))
    } else {
        names.join(", ")
    };

    let account_id: i64 = conn
        .prepare_cached(
            "UPDATE threads SET last_date = ?2, subject = ?3, snippet = ?4, participants = ?5, \
             message_count = ?6, unread_count = ?7, has_attachment = ?8, is_starred = ?9 \
             WHERE id = ?1 RETURNING account_id",
        )?
        .query_row(
            params![
                thread_id,
                last,
                subject,
                snippet,
                participants,
                count,
                unread,
                has_att,
                starred
            ],
            |r| r.get(0),
        )?;

    conn.prepare_cached("DELETE FROM thread_labels WHERE thread_id = ?1")?
        .execute([thread_id])?;
    conn.prepare_cached(
        "INSERT INTO thread_labels (label_key, last_date, thread_id, account_id) \
         SELECT DISTINCT l.label_key, ?2, ?1, ?3 \
         FROM messages m JOIN message_labels ml ON ml.message_id = m.id \
         JOIN labels l ON l.id = ml.label_id WHERE m.thread_id = ?1",
    )?
    .execute(params![thread_id, last, account_id])?;
    mark_projects(conn, thread_id, last, account_id)?;
    mark_archived(conn, thread_id)?;

    // Not the local copy of a message in the send queue: it can be undone.
    let sent_to: Vec<String> = conn
        .prepare_cached(
            "SELECT m.to_text FROM messages m WHERE m.thread_id = ?1 \
             AND m.gmail_id NOT LIKE 'local-%' AND EXISTS \
             (SELECT 1 FROM message_labels ml JOIN labels l ON l.id = ml.label_id \
              WHERE ml.message_id = m.id AND l.gmail_id = 'SENT')",
        )?
        .query_map([thread_id], |r| r.get(0))?
        .collect::<Result<_>>()?;
    let mut moved = false;
    for to in &sent_to {
        for email in add_written_to(conn, to)? {
            for t in threads_from(conn, &email)? {
                moved |= regroup_thread(conn, t)?;
            }
        }
    }
    regroup_thread(conn, thread_id)?;
    Ok(moved)
}

/// Write `p:<lowercase name>` keys of a thread's projects into `thread_labels`
/// and store the display name on `threads.project`.
fn mark_projects(conn: &Connection, thread_id: i64, last_date: i64, account_id: i64) -> Result<()> {
    let names: Vec<String> = conn
        .prepare_cached(
            "SELECT DISTINCT l.name, l.hidden FROM messages m \
             JOIN message_labels ml ON ml.message_id = m.id \
             JOIN labels l ON l.id = ml.label_id \
             WHERE m.thread_id = ?1 AND l.is_system = 0 AND l.name LIKE 'Projects/%' \
             ORDER BY l.hidden, l.name",
        )?
        .query_map([thread_id], |r| r.get(0))?
        .collect::<Result<_>>()?;
    let mut display: Option<&str> = None;
    let mut st = conn.prepare_cached(
        "INSERT OR IGNORE INTO thread_labels (label_key, last_date, thread_id, account_id) \
         VALUES (?1, ?2, ?3, ?4)",
    )?;
    for raw in &names {
        let Some(name) = project_name(raw) else {
            continue;
        };
        if display.is_none() {
            display = Some(name);
        }
        st.execute(params![project_key(name), last_date, thread_id, account_id])?;
    }
    conn.prepare_cached("UPDATE threads SET project = ?2 WHERE id = ?1")?
        .execute(params![thread_id, display])?;
    Ok(())
}

/// Write project keys and `threads.project` for every stored thread that has a
/// `Projects/<name>` label (migration 0021).
pub(crate) fn index_all_projects(conn: &Connection) -> Result<()> {
    let threads: Vec<(i64, i64, i64)> = conn
        .prepare(
            "SELECT DISTINCT t.id, t.last_date, t.account_id FROM threads t \
             JOIN messages m ON m.thread_id = t.id \
             JOIN message_labels ml ON ml.message_id = m.id \
             JOIN labels l ON l.id = ml.label_id \
             WHERE l.is_system = 0 AND l.name LIKE 'Projects/%'",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_>>()?;
    for (id, last, account_id) in threads {
        mark_projects(conn, id, last, account_id)?;
    }
    Ok(())
}

/// Write the `ARCHIVE` key of a thread that has none, if it belongs there.
// `+label_key` keeps SQLite on the thread_id index.
fn mark_archived(conn: &Connection, thread_id: i64) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO thread_labels (label_key, last_date, thread_id, account_id) \
         SELECT ?2, last_date, id, account_id FROM threads WHERE id = ?1 \
         AND NOT EXISTS (SELECT 1 FROM thread_labels \
           WHERE thread_id = ?1 AND +label_key IN ('INBOX', 'TRASH', 'SPAM')) \
         AND EXISTS (SELECT 1 FROM messages m WHERE m.thread_id = ?1 AND NOT EXISTS \
           (SELECT 1 FROM message_labels ml JOIN labels l ON l.id = ml.label_id \
            WHERE ml.message_id = m.id AND l.gmail_id IN ('SENT', 'DRAFT')))",
    )?
    .execute(params![thread_id, ARCHIVE_KEY])?;
    Ok(())
}

/// Write the `ARCHIVE` key of every stored thread (migration 0019).
pub(crate) fn mark_all_archived(conn: &Connection) -> Result<()> {
    let threads: Vec<i64> =
        conn.prepare("SELECT id FROM threads")?.query_map([], |r| r.get(0))?.collect::<Result<_>>()?;
    for t in threads {
        mark_archived(conn, t)?;
    }
    Ok(())
}

// ---- inbox groups (ADR 0005) ----

/// Remember the recipients of a sent message (`messages.to_text`), without the
/// user's own addresses. Returns the new ones.
fn add_written_to(conn: &Connection, to_text: &str) -> Result<Vec<String>> {
    let mut st = conn.prepare_cached(
        "INSERT OR IGNORE INTO written_to (email) \
         SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM accounts WHERE lower(email) = ?1)",
    )?;
    let mut new = Vec::new();
    for word in to_text.split(|c: char| c.is_whitespace() || "<>,;\"()".contains(c)) {
        if word.split_once('@').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty()) {
            let email = word.to_ascii_lowercase();
            if st.execute([&email])? > 0 {
                new.push(email);
            }
        }
    }
    Ok(new)
}

fn threads_from(conn: &Connection, email: &str) -> Result<Vec<i64>> {
    conn.prepare_cached("SELECT DISTINCT thread_id FROM messages WHERE from_email = ?1")?
        .query_map([email], |r| r.get(0))?
        .collect()
}

/// Group of a thread: Main when starred or when the user wrote in it, else the
/// best group of its received messages.
fn thread_group(conn: &Connection, thread_id: i64) -> Result<InboxGroup> {
    let mut st = conn.prepare_cached(
        "SELECT m.from_email, m.is_starred, \
         COALESCE(MAX(l.gmail_id = 'SENT'), 0), COALESCE(MAX(l.gmail_id = 'DRAFT'), 0), \
         COALESCE(MAX(l.gmail_id = 'CATEGORY_UPDATES'), 0), \
         COALESCE(MAX(l.gmail_id IN \
           ('CATEGORY_PROMOTIONS', 'CATEGORY_SOCIAL', 'CATEGORY_FORUMS')), 0) \
         FROM messages m LEFT JOIN message_labels ml ON ml.message_id = m.id \
         LEFT JOIN labels l ON l.id = ml.label_id WHERE m.thread_id = ?1 GROUP BY m.id",
    )?;
    let mut rows = st.query([thread_id])?;
    let mut best = None;
    while let Some(r) = rows.next()? {
        let (starred, sent, draft): (bool, bool, bool) = (r.get(1)?, r.get(2)?, r.get(3)?);
        if starred || sent {
            return Ok(InboxGroup::Main);
        }
        if draft {
            continue;
        }
        let email: String = r.get(0)?;
        let group = match sender_choice(conn, &email)? {
            Some(choice) => choice,
            None if r.get(4)? => InboxGroup::Updates,
            None if r.get(5)? => InboxGroup::Bulk,
            None => InboxGroup::Main,
        };
        best = Some(best.map_or(group, |b: InboxGroup| b.min(group)));
    }
    Ok(best.unwrap_or(InboxGroup::Main))
}

/// What overrides Gmail's category: the user's choice for the sender, then for
/// the domain, then Main for someone the user has written to.
fn sender_choice(conn: &Connection, email: &str) -> Result<Option<InboxGroup>> {
    for pattern in [email, domain_pattern(email)] {
        if let Some(choice) = read::sender_group(conn, pattern)? {
            return Ok(Some(choice));
        }
    }
    let written = conn
        .prepare_cached("SELECT 1 FROM written_to WHERE email = ?1")?
        .exists([email])?;
    Ok(written.then_some(InboxGroup::Main))
}

/// Write the group key of a thread, if it is in the inbox. True if it changed.
// `+label_key` keeps SQLite on the thread_id index.
fn regroup_thread(conn: &Connection, thread_id: i64) -> Result<bool> {
    let old: Option<String> = conn
        .prepare_cached(
            "SELECT label_key FROM thread_labels \
             WHERE thread_id = ?1 AND +label_key IN ('INBOX/main', 'INBOX/updates', 'INBOX/bulk')",
        )?
        .query_row([thread_id], |r| r.get(0))
        .optional()?;
    let inbox: Option<(i64, i64)> = conn
        .prepare_cached(
            "SELECT last_date, account_id FROM thread_labels \
             WHERE thread_id = ?1 AND +label_key = 'INBOX'",
        )?
        .query_row([thread_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((last_date, account_id)) = inbox else {
        return Ok(false);
    };
    let key = thread_group(conn, thread_id)?.key();
    if old.as_deref() == Some(key) {
        return Ok(false);
    }
    if let Some(old) = old {
        conn.prepare_cached("DELETE FROM thread_labels WHERE thread_id = ?1 AND +label_key = ?2")?
            .execute(params![thread_id, old])?;
    }
    conn.prepare_cached(
        "INSERT INTO thread_labels (label_key, last_date, thread_id, account_id) \
         VALUES (?1, ?2, ?3, ?4)",
    )?
    .execute(params![key, last_date, thread_id, account_id])?;
    Ok(true)
}

/// Set or clear the user's group for a sender ("ann@x.io") or a domain
/// ("@x.io"). Returns the choice before and the threads that moved.
pub fn set_sender_group(
    conn: &Connection,
    pattern: &str,
    group: Option<InboxGroup>,
) -> Result<(Option<InboxGroup>, Vec<i64>)> {
    let tx = conn.unchecked_transaction()?;
    let before = read::sender_group(&tx, pattern)?;
    match group {
        Some(g) => tx.execute(
            "INSERT OR REPLACE INTO sender_groups (pattern, grp) VALUES (?1, ?2)",
            params![pattern, g.to_db()],
        )?,
        None => tx.execute("DELETE FROM sender_groups WHERE pattern = ?1", [pattern])?,
    };
    let threads: Vec<i64> = if pattern.starts_with('@') {
        tx.prepare(
            "SELECT DISTINCT thread_id FROM messages \
             WHERE substr(from_email, -length(?1)) = ?1",
        )?
        .query_map([pattern], |r| r.get(0))?
        .collect::<Result<_>>()?
    } else {
        threads_from(&tx, pattern)?
    };
    let mut moved = Vec::new();
    for t in threads {
        if regroup_thread(&tx, t)? {
            moved.push(t);
        }
    }
    tx.commit()?;
    Ok((before, moved))
}

/// Fill `written_to` and the group of every inbox thread (migration 0018).
pub(crate) fn regroup_all(conn: &Connection) -> Result<()> {
    let sent: Vec<String> = conn
        .prepare(
            "SELECT m.to_text FROM labels l JOIN message_labels ml ON ml.label_id = l.id \
             JOIN messages m ON m.id = ml.message_id \
             WHERE l.gmail_id = 'SENT' AND m.gmail_id NOT LIKE 'local-%'",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_>>()?;
    for to in &sent {
        add_written_to(conn, to)?;
    }
    let inbox: Vec<i64> = conn
        .prepare("SELECT thread_id FROM thread_labels WHERE label_key = 'INBOX'")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_>>()?;
    for t in inbox {
        regroup_thread(conn, t)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::View;

    #[test]
    fn signature_round_trips() {
        let conn = crate::open_in_memory().unwrap();
        let new = |email| NewAccount { email, display_name: None, color: "#f00", sort_order: 0 };
        let a = insert_account(&conn, &new("a@x.com")).unwrap();
        insert_account(&conn, &new("b@x.com")).unwrap();
        set_signature(&conn, a, "Ann\n*Tide*").unwrap();
        let sigs: Vec<String> = read::list_accounts(&conn)
            .unwrap()
            .into_iter()
            .map(|a| a.signature)
            .collect();
        assert_eq!(sigs, ["Ann\n*Tide*", ""]);
    }

    #[test]
    fn inbox_group_follows_the_rules_in_order() {
        use InboxGroup::*;
        let conn = crate::open_in_memory().unwrap();
        let new = NewAccount { email: "Me@x.io", display_name: None, color: "#f00", sort_order: 0 };
        let acct = insert_account(&conn, &new).unwrap();
        let label = |id: &str| upsert_label(&conn, acct, id, id, true, None).unwrap();
        let (inbox, sent) = (label("INBOX"), label("SENT"));
        let (updates, promos) = (label("CATEGORY_UPDATES"), label("CATEGORY_PROMOTIONS"));
        let mut n = 0;
        let mut add = |thread: &str, from: &str, to: &str, labels: &[i64]| {
            n += 1;
            let t = ensure_thread(&conn, acct, thread).unwrap();
            let m = insert_message(
                &conn,
                &NewMessage {
                    account_id: acct,
                    gmail_id: &format!("m{n}"),
                    thread_id: t,
                    from_name: "",
                    from_email: from,
                    to_text: to,
                    subject: "",
                    snippet: "",
                    internal_date: n,
                    is_unread: false,
                    is_starred: false,
                    has_attachment: false,
                    body_state: BodyState::Missing,
                },
            )
            .unwrap();
            set_message_labels(&conn, m, labels).unwrap();
            (t, recompute_thread(&conn, t).unwrap())
        };
        let group = |t: i64| {
            let keys: Vec<String> = conn
                .prepare("SELECT label_key FROM thread_labels WHERE thread_id = ?1 AND label_key LIKE 'INBOX/%'")
                .unwrap()
                .query_map([t], |r| r.get(0))
                .unwrap()
                .collect::<Result<_>>()
                .unwrap();
            assert!(keys.len() <= 1, "{keys:?}");
            keys.first().and_then(|k| InboxGroup::from_key(k))
        };
        // Gmail's category; none is Main; archived has no group.
        let (person, _) = add("person", "ann@y.io", "", &[inbox]);
        let (update, _) = add("update", "bot@y.io", "", &[inbox, updates]);
        let (promo, _) = add("promo", "shop@y.io", "", &[inbox, promos]);
        let (gone, _) = add("gone", "shop@y.io", "", &[promos]);
        assert_eq!([person, update, promo, gone].map(&group), [Some(Main), Some(Updates), Some(Bulk), None]);
        // The best message decides.
        add("promo", "bot@y.io", "", &[inbox, updates]);
        assert_eq!(group(promo), Some(Updates));

        // A sender choice wins over a domain choice; clearing both restores.
        let (before, moved) = set_sender_group(&conn, "@y.io", Some(Bulk)).unwrap();
        assert_eq!((before, moved.len()), (None, 3));
        assert_eq!(set_sender_group(&conn, "bot@y.io", Some(Main)).unwrap().1.len(), 2);
        assert_eq!([person, update, promo].map(&group), [Some(Bulk), Some(Main), Some(Main)]);
        let who = read::thread_sender(&conn, update).unwrap().unwrap();
        assert_eq!((who.sender_choice, who.domain_choice), (Some(Main), Some(Bulk)));
        assert_eq!(set_sender_group(&conn, "bot@y.io", None).unwrap().0, Some(Main));
        // Another domain with the same ending is not "@y.io".
        let (other, _) = add("other", "bot@sub.y.io", "", &[inbox, updates]);
        assert_eq!(group(other), Some(Updates));
        set_sender_group(&conn, "@y.io", None).unwrap();
        assert_eq!([person, update, promo].map(&group), [Some(Main), Some(Updates), Some(Updates)]);

        // Writing to a sender brings their other threads to Main...
        let (_, moved) = add("new", "me@x.io", "me@x.io, Bot <BOT@y.io>", &[sent]);
        assert!(moved);
        assert_eq!([update, promo].map(&group), [Some(Main), Some(Main)]);
        // ...but a choice for the sender wins over that.
        set_sender_group(&conn, "bot@y.io", Some(Bulk)).unwrap();
        assert_eq!(group(update), Some(Bulk));
        // A star and an own reply win over a choice.
        let star = |on: bool| {
            conn.execute("UPDATE messages SET is_starred = ?2 WHERE thread_id = ?1", params![update, on])
                .unwrap();
            recompute_thread(&conn, update).unwrap();
        };
        star(true);
        assert_eq!(group(update), Some(Main));
        star(false);
        assert_eq!(group(update), Some(Bulk));
        add("update", "me@x.io", "bot@y.io", &[sent]);
        assert_eq!(group(update), Some(Main));
    }

    #[test]
    fn archive_key_is_for_received_mail_outside_inbox_trash_and_spam() {
        let conn = crate::open_in_memory().unwrap();
        let new = NewAccount { email: "me@x.io", display_name: None, color: "#f00", sort_order: 0 };
        let acct = insert_account(&conn, &new).unwrap();
        let t = ensure_thread(&conn, acct, "t1").unwrap();
        let add = |gmail_id: &str| {
            insert_message(
                &conn,
                &NewMessage {
                    account_id: acct,
                    gmail_id,
                    thread_id: t,
                    from_name: "",
                    from_email: "ann@y.io",
                    to_text: "",
                    subject: "",
                    snippet: "",
                    internal_date: 1,
                    is_unread: false,
                    is_starred: false,
                    has_attachment: false,
                    body_state: BodyState::Missing,
                },
            )
            .unwrap()
        };
        let archived = |message: i64, labels: &[&str]| {
            let ids: Vec<i64> =
                labels.iter().map(|l| upsert_label(&conn, acct, l, l, true, None).unwrap()).collect();
            set_message_labels(&conn, message, &ids).unwrap();
            recompute_thread(&conn, t).unwrap();
            conn.query_row(
                "SELECT count(*) FROM thread_labels WHERE label_key = 'ARCHIVE'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
                == 1
        };
        let m1 = add("m1");
        assert!(archived(m1, &[]));
        assert!(!archived(m1, &["INBOX"]));
        assert!(archived(m1, &["CATEGORY_UPDATES", "UNREAD"]));
        for label in ["TRASH", "SPAM", "SENT", "DRAFT"] {
            assert!(!archived(m1, &[label]), "{label}");
        }
        // An answer to my mail, then archived.
        archived(m1, &["SENT"]);
        assert!(archived(add("m2"), &[]));
    }

    #[test]
    fn recompute_builds_thread_and_labels() {
        let conn = crate::open_in_memory().unwrap();
        let acct = insert_account(
            &conn,
            &NewAccount {
                email: "a@x.com",
                display_name: None,
                color: "#f00",
                sort_order: 0,
            },
        )
        .unwrap();
        let inbox = upsert_label(&conn, acct, "INBOX", "Inbox", true, None).unwrap();
        let work = upsert_label(&conn, acct, "Label_1", "Work", false, None).unwrap();
        let t = ensure_thread(&conn, acct, "t1").unwrap();
        for (i, labels) in [vec![inbox], vec![inbox, work]].iter().enumerate() {
            let gid = format!("m{i}");
            let m = insert_message(
                &conn,
                &NewMessage {
                    account_id: acct,
                    gmail_id: &gid,
                    thread_id: t,
                    from_name: if i == 0 { "Ann" } else { "Bob" },
                    from_email: "x@y.z",
                    to_text: "",
                    subject: "Hello",
                    snippet: &format!("snip {i}"),
                    internal_date: 1000 + i as i64,
                    is_unread: i == 1,
                    is_starred: false,
                    has_attachment: false,
                    body_state: BodyState::Missing,
                },
            )
            .unwrap();
            set_message_labels(&conn, m, labels).unwrap();
        }
        recompute_thread(&conn, t).unwrap();

        let page = read::list_threads(
            &conn,
            &View {
                label_key: "INBOX".into(),
                account_id: None,
            },
            None,
            50,
        )
        .unwrap();
        assert_eq!(page.items.len(), 1);
        let row = &page.items[0];
        assert_eq!(row.message_count, 2);
        assert_eq!(row.unread_count, 1);
        assert_eq!(row.last_date, 1001);
        assert_eq!(row.snippet, "snip 1");
        assert_eq!(row.participants, "Ann, Bob");
        assert!(page.next.is_none());
        // A full last page has no next cursor (no extra empty fetch).
        let exact = read::list_threads(
            &conn,
            &View {
                label_key: "INBOX".into(),
                account_id: None,
            },
            None,
            1,
        )
        .unwrap();
        assert_eq!(exact.items.len(), 1);
        assert!(exact.next.is_none());

        let per_acct = read::list_threads(
            &conn,
            &View {
                label_key: format!("u:{acct}:Label_1"),
                account_id: Some(acct),
            },
            None,
            50,
        )
        .unwrap();
        assert_eq!(per_acct.items.len(), 1);
    }

    #[test]
    fn projects_join_accounts_allow_two_and_do_not_promote_to_main() {
        let conn = crate::open_in_memory().unwrap();
        let a1 = insert_account(
            &conn,
            &NewAccount { email: "a@x.io", display_name: None, color: "#1", sort_order: 0 },
        )
        .unwrap();
        let a2 = insert_account(
            &conn,
            &NewAccount { email: "b@x.io", display_name: None, color: "#2", sort_order: 1 },
        )
        .unwrap();
        let inbox1 = upsert_label(&conn, a1, "INBOX", "Inbox", true, None).unwrap();
        let updates1 = upsert_label(&conn, a1, "CATEGORY_UPDATES", "Updates", true, None).unwrap();
        let house1 = upsert_label(&conn, a1, "L1", "Projects/House", false, None).unwrap();
        let tax1 = upsert_label(&conn, a1, "L2", "Projects/Tax", false, None).unwrap();
        let house2 = upsert_label(&conn, a2, "L9", "projects/house", false, None).unwrap();
        let parent1 = upsert_label(&conn, a1, "L0", "Projects", false, None).unwrap();

        let add = |acct: i64, gid: &str, date: i64, labels: &[i64]| {
            let t = ensure_thread(&conn, acct, gid).unwrap();
            let m = insert_message(
                &conn,
                &NewMessage {
                    account_id: acct,
                    gmail_id: gid,
                    thread_id: t,
                    from_name: "Bot",
                    from_email: "bot@y.io",
                    to_text: "",
                    subject: gid,
                    snippet: "",
                    internal_date: date,
                    is_unread: true,
                    is_starred: false,
                    has_attachment: false,
                    body_state: BodyState::Missing,
                },
            )
            .unwrap();
            set_message_labels(&conn, m, labels).unwrap();
            recompute_thread(&conn, t).unwrap();
            t
        };

        // Account 1 thread in Updates + Projects/House + Projects/Tax (Gmail put it in two).
        let t1 = add(a1, "t1", 10, &[inbox1, updates1, house1, tax1]);
        // Account 2 thread in projects/house (case-insensitive join across accounts).
        let t2 = add(a2, "t2", 20, &[house2]);
        // Plain "Projects" container label is not a project.
        let t3 = add(a1, "t3", 30, &[inbox1, parent1]);

        // Unified project view joins both accounts, newest first.
        let house_view = View { label_key: project_key("House"), account_id: None };
        let page = read::list_threads(&conn, &house_view, None, 50).unwrap();
        let got: Vec<(i64, Option<String>)> =
            page.items.iter().map(|r| (r.id, r.project.clone())).collect();
        assert_eq!(got, [(t2, Some("house".into())), (t1, Some("House".into()))]);

        // Thread in two projects shows in both.
        let tax_view = View { label_key: project_key("Tax"), account_id: None };
        let tax_page = read::list_threads(&conn, &tax_view, None, 50).unwrap();
        assert_eq!(tax_page.items.len(), 1);
        assert_eq!(tax_page.items[0].id, t1);

        // Plain "Projects" label sets no project tag.
        assert_eq!(read::get_thread(&conn, t3).unwrap().unwrap().thread.project, None);

        // A project does not bring an Updates thread to Main.
        let main_view = View { label_key: InboxGroup::Main.key().into(), account_id: None };
        let main_ids: Vec<i64> =
            read::list_threads(&conn, &main_view, None, 50).unwrap().items.into_iter().map(|r| r.id).collect();
        assert!(!main_ids.contains(&t1));
        let updates_view = View { label_key: InboxGroup::Updates.key().into(), account_id: None };
        let updates_ids: Vec<i64> =
            read::list_threads(&conn, &updates_view, None, 50).unwrap().items.into_iter().map(|r| r.id).collect();
        assert_eq!(updates_ids, [t1]);
    }
}
