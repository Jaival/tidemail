//! SQL for the sync engine: ingest remote messages, delete, local action
//! application, snapshots. Move to `tidemail_db` on merge if shared.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use tidemail_db::rusqlite::{params, Connection, OptionalExtension};
use tidemail_db::types::{
    is_local_label, project_key, project_name, BodyState, InboxGroup, MessageHeaders, ARCHIVE_KEY,
};
use tidemail_db::write::{self, NewAttachment, NewMessage};
use tidemail_render::{html_to_text, sanitize};
use tidemail_search::fts::{self, FtsRow};

use crate::api::{RemoteLabel, RemoteMessage};
use crate::{Error, Result};

/// Parts with a `Content-ID` below this size are stored in `inline_blobs`.
pub const INLINE_MAX: u32 = 200 * 1024;

const SYSTEM_IDS: &[&str] = &[
    "INBOX",
    "SENT",
    "DRAFT",
    "STARRED",
    "UNREAD",
    "IMPORTANT",
    "TRASH",
    "SPAM",
    "CHAT",
    "CATEGORY_PERSONAL",
    "CATEGORY_SOCIAL",
    "CATEGORY_PROMOTIONS",
    "CATEGORY_UPDATES",
    "CATEGORY_FORUMS",
];

/// Gmail label id -> (label row id, label_key).
pub type LabelMap = HashMap<String, (i64, String)>;

pub fn label_map(conn: &Connection, account_id: i64) -> Result<LabelMap> {
    let mut st =
        conn.prepare_cached("SELECT gmail_id, id, label_key FROM labels WHERE account_id = ?1")?;
    let rows = st.query_map([account_id], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

/// Result of inserting or updating one label row.
pub struct PutLabel {
    pub key: String,
    pub threads: Vec<i64>,
    pub keys: Vec<String>,
}

/// Result of syncing an account's label list with Gmail.
pub struct SyncLabels {
    pub threads: Vec<i64>,
    pub keys: Vec<String>,
    /// Local placeholder label ids promoted to real Gmail ids `(old_gmail_id, new_gmail_id)`.
    pub promoted: Vec<(String, String)>,
}

/// Make the stored labels match Gmail's list: new, renamed and hidden labels,
/// and user labels Gmail no longer has (their mail stays). Writes only what
/// changed.
pub fn sync_labels(
    conn: &Connection,
    account_id: i64,
    labels: &[RemoteLabel],
) -> Result<SyncLabels> {
    type Stored = (i64, String, String, Option<String>, bool, bool);
    let stored: Vec<Stored> = conn
        .prepare_cached(
            "SELECT id, gmail_id, name, color, hidden, is_system FROM labels WHERE account_id = ?1",
        )?
        .query_map([account_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    let mut threads = Vec::new();
    let mut keys = Vec::new();
    let mut promoted = Vec::new();
    for l in labels {
        // An offline-created local project label whose name Gmail now has:
        // promote it in place so local messages and queued actions keep it.
        if !l.is_system {
            let lower = l.name.to_lowercase();
            if let Some((local_row, local_gid, ..)) = stored.iter().find(|(_, g, name, _, _, sys)| {
                !*sys
                    && is_local_label(g)
                    && name.to_lowercase() == lower
                    && !promoted.iter().any(|(old, _)| old == g)
            }) {
                let (t, k) = promote_local_label(conn, account_id, *local_row, local_gid, l)?;
                threads.extend(t);
                keys.extend(k);
                promoted.push((local_gid.clone(), l.id.clone()));
                continue;
            }
        }
        let same = stored.iter().any(|(_, g, name, color, hidden, _)| {
            (g, name, color, *hidden) == (&l.id, &l.name, &l.color, l.hidden)
        });
        if same {
            continue;
        }
        let put = put_label(conn, account_id, l)?;
        threads.extend(put.threads);
        keys.extend(put.keys);
    }
    // Gmail always lists its system labels: without them the answer is not
    // the whole list, and nothing is deleted.
    if !labels.iter().any(|l| l.id == "INBOX") {
        return Ok(SyncLabels { threads, keys, promoted });
    }
    for (id, gmail_id, ..) in stored.iter().filter(|s| !s.5) {
        if is_local_label(gmail_id) || labels.iter().any(|l| &l.id == gmail_id) {
            continue;
        }
        let (t, extra) = remove_label(conn, *id)?;
        threads.extend(t);
        keys.push(write::label_key(account_id, gmail_id, false));
        keys.extend(extra);
    }
    Ok(SyncLabels { threads, keys, promoted })
}

/// Threads that have at least one message with `label_row`.
pub fn label_threads(conn: &Connection, label_row: i64) -> Result<Vec<i64>> {
    Ok(conn
        .prepare_cached(
            "SELECT DISTINCT m.thread_id FROM message_labels ml \
             JOIN messages m ON m.id = ml.message_id WHERE ml.label_id = ?1",
        )?
        .query_map([label_row], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

/// Insert or update one label as Gmail has it. Recomputes its threads when its
/// project name or ended state changes.
pub fn put_label(conn: &Connection, account_id: i64, l: &RemoteLabel) -> Result<PutLabel> {
    let old: Option<(String, bool)> = conn
        .prepare_cached("SELECT name, hidden FROM labels WHERE account_id = ?1 AND gmail_id = ?2")?
        .query_row(params![account_id, l.id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let id = write::upsert_label(conn, account_id, &l.id, &l.name, l.is_system, l.color.as_deref())?;
    conn.prepare_cached("UPDATE labels SET hidden = ?2 WHERE id = ?1")?
        .execute(params![id, l.hidden])?;
    let key = write::label_key(account_id, &l.id, l.is_system);
    let old_proj = old
        .as_ref()
        .filter(|_| !l.is_system)
        .and_then(|(n, _)| project_name(n).map(str::to_owned));
    let new_proj = (!l.is_system)
        .then(|| project_name(&l.name).map(str::to_owned))
        .flatten();
    let mut keys = vec![key.clone()];
    if let Some(p) = &old_proj {
        keys.push(project_key(p));
    }
    if let Some(p) = &new_proj {
        let pk = project_key(p);
        if !keys.contains(&pk) {
            keys.push(pk);
        }
    }
    let proj_changed = old.is_some()
        && (old_proj != new_proj
            || (new_proj.is_some() && old.as_ref().is_some_and(|(_, h)| *h != l.hidden)));
    let threads = if proj_changed {
        let threads = label_threads(conn, id)?;
        for t in &threads {
            write::recompute_thread(conn, *t)?;
        }
        threads
    } else {
        Vec::new()
    };
    Ok(PutLabel { key, threads, keys })
}

/// Delete a label row (its mail stays) and recompute the threads that had
/// it; returns those threads and any project key the label belonged to.
pub fn remove_label(conn: &Connection, label_row: i64) -> Result<(Vec<i64>, Vec<String>)> {
    let info: Option<(String, bool)> = conn
        .prepare_cached("SELECT name, is_system FROM labels WHERE id = ?1")?
        .query_row([label_row], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let extra: Vec<String> = info
        .filter(|(_, sys)| !*sys)
        .and_then(|(name, _)| project_name(&name).map(project_key))
        .into_iter()
        .collect();
    let threads = label_threads(conn, label_row)?;
    conn.prepare_cached("DELETE FROM labels WHERE id = ?1")?.execute([label_row])?;
    for t in &threads {
        write::recompute_thread(conn, *t)?;
    }
    Ok((threads, extra))
}

/// Promote a local placeholder label (`local-...`) to Gmail's real `RemoteLabel`:
/// keeps `message_labels`, updates pending `action_queue` payloads, and
/// recomputes its threads.
pub fn promote_local_label(
    conn: &Connection,
    account_id: i64,
    local_row: i64,
    old_gmail_id: &str,
    remote: &RemoteLabel,
) -> Result<(Vec<i64>, Vec<String>)> {
    let old_key = write::label_key(account_id, old_gmail_id, false);
    let new_key = write::label_key(account_id, &remote.id, remote.is_system);
    let existing_real: Option<i64> = conn
        .prepare_cached(
            "SELECT id FROM labels WHERE account_id = ?1 AND gmail_id = ?2 AND id <> ?3",
        )?
        .query_row(params![account_id, remote.id, local_row], |r| r.get(0))
        .optional()?;
    let target_row = if let Some(real_row) = existing_real {
        // Both rows exist (e.g. concurrent sync): merge messages into the real row.
        conn.prepare_cached(
            "INSERT OR IGNORE INTO message_labels (message_id, label_id) \
             SELECT message_id, ?2 FROM message_labels WHERE label_id = ?1",
        )?
        .execute(params![local_row, real_row])?;
        conn.prepare_cached("DELETE FROM labels WHERE id = ?1")?
            .execute([local_row])?;
        conn.prepare_cached(
            "UPDATE labels SET name = ?2, color = ?3, hidden = ?4 WHERE id = ?1",
        )?
        .execute(params![real_row, remote.name, remote.color, remote.hidden])?;
        real_row
    } else {
        conn.prepare_cached(
            "UPDATE labels SET gmail_id = ?2, label_key = ?3, name = ?4, color = ?5, hidden = ?6 \
             WHERE id = ?1",
        )?
        .execute(params![
            local_row,
            remote.id,
            new_key,
            remote.name,
            remote.color,
            remote.hidden,
        ])?;
        local_row
    };
    crate::actions::replace_queued_label(conn, account_id, old_gmail_id, &remote.id)?;
    let threads = label_threads(conn, target_row)?;
    for t in &threads {
        write::recompute_thread(conn, *t)?;
    }
    let mut keys = vec![old_key, new_key];
    if let Some(p) = project_name(&remote.name) {
        keys.push(project_key(p));
    }
    Ok((threads, keys))
}

/// Delete a local placeholder label if no message and no queued action still
/// references it (e.g. after an in-window undo of offline project creation).
pub fn cleanup_orphan_local_label(
    conn: &Connection,
    account_id: i64,
    gmail_id: &str,
) -> Result<Vec<String>> {
    if !is_local_label(gmail_id) {
        return Ok(Vec::new());
    }
    let row: Option<(i64, String, String)> = conn
        .prepare_cached(
            "SELECT id, label_key, name FROM labels WHERE account_id = ?1 AND gmail_id = ?2",
        )?
        .query_row(params![account_id, gmail_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?;
    let Some((id, key, name)) = row else {
        return Ok(Vec::new());
    };
    let has_msgs: bool = conn
        .prepare_cached("SELECT 1 FROM message_labels WHERE label_id = ?1 LIMIT 1")?
        .exists([id])?;
    if has_msgs || crate::actions::queue_references_label(conn, account_id, gmail_id)? {
        return Ok(Vec::new());
    }
    conn.prepare_cached("DELETE FROM labels WHERE id = ?1")?.execute([id])?;
    let mut keys = vec![key];
    if let Some(p) = project_name(&name) {
        keys.push(project_key(p));
    }
    Ok(keys)
}

/// Row id of a label; creates known system labels that are missing.
pub(crate) fn label_row(conn: &Connection, account_id: i64, gmail_id: &str) -> Result<i64> {
    let found = conn
        .prepare_cached("SELECT id FROM labels WHERE account_id = ?1 AND gmail_id = ?2")?
        .query_row(params![account_id, gmail_id], |r| r.get(0))
        .optional()?;
    match found {
        Some(id) => Ok(id),
        None if SYSTEM_IDS.contains(&gmail_id) => Ok(write::upsert_label(
            conn, account_id, gmail_id, gmail_id, true, None,
        )?),
        None => Err(Error::NotFound(format!("label {gmail_id}"))),
    }
}

/// Gmail label id for a `label_key` of this account.
pub fn gmail_label_id(conn: &Connection, account_id: i64, label_key: &str) -> Result<String> {
    conn.prepare_cached("SELECT gmail_id FROM labels WHERE account_id = ?1 AND label_key = ?2")?
        .query_row(params![account_id, label_key], |r| r.get(0))
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("label {label_key}")))
}

/// `"Name" <a@b.c>` -> (name, email).
pub fn parse_address(raw: &str) -> (String, String) {
    let raw = raw.trim();
    match (raw.rfind('<'), raw.rfind('>')) {
        (Some(a), Some(b)) if a < b => (
            raw[..a].trim().trim_matches('"').trim().to_owned(),
            raw[a + 1..b].trim().to_owned(),
        ),
        _ => (String::new(), raw.to_owned()),
    }
}

/// Insert or update a message from metadata. Does not recompute the thread.
/// Returns the local thread id.
pub fn ingest_meta(
    conn: &Connection,
    account_id: i64,
    labels: &LabelMap,
    m: &RemoteMessage,
) -> Result<i64> {
    let thread_id = write::ensure_thread(conn, account_id, &m.thread_id)?;
    let ids: Vec<i64> = m
        .label_ids
        .iter()
        .filter_map(|g| labels.get(g).map(|(id, _)| *id))
        .collect();
    let unread = m.label_ids.iter().any(|l| l == "UNREAD");
    let starred = m.label_ids.iter().any(|l| l == "STARRED");

    let existing: Option<i64> = conn
        .prepare_cached("SELECT id FROM messages WHERE account_id = ?1 AND gmail_id = ?2")?
        .query_row(params![account_id, m.id], |r| r.get(0))
        .optional()?;
    let message_id = if let Some(id) = existing {
        conn.prepare_cached("UPDATE messages SET is_unread = ?2, is_starred = ?3 WHERE id = ?1")?
            .execute(params![id, unread, starred])?;
        id
    } else {
        let (from_name, from_email) = parse_address(&m.from);
        let to_text = [m.to.as_str(), m.cc.as_str()]
            .iter()
            .filter(|s| !s.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(", ");
        let id = write::insert_message(
            conn,
            &NewMessage {
                account_id,
                gmail_id: &m.id,
                thread_id,
                from_name: &from_name,
                from_email: &from_email,
                to_text: &to_text,
                subject: &m.subject,
                snippet: &m.snippet,
                internal_date: m.internal_date_ms,
                is_unread: unread,
                is_starred: starred,
                has_attachment: m.has_attachment,
                body_state: BodyState::Missing,
            },
        )?;
        fts::insert(
            conn,
            id,
            &FtsRow {
                from_name: &from_name,
                from_email: &from_email.to_ascii_lowercase(),
                to_text: &to_text,
                subject: &m.subject,
                body_text: "",
            },
        )?;
        id
    };
    write::set_message_labels(conn, message_id, &ids)?;
    write::upsert_headers(conn, message_id, &headers_of(m))?;
    Ok(thread_id)
}

/// Reply / threading headers of a fetched message.
fn headers_of(m: &RemoteMessage) -> MessageHeaders {
    MessageHeaders {
        to: m.to.clone(),
        cc: m.cc.clone(),
        reply_to: m.reply_to.clone(),
        message_id: m.message_id.clone(),
        references: m.references.clone(),
        in_reply_to: m.in_reply_to.clone(),
    }
}

/// Store the body of a message fetched with `Format::Full`.
/// `blobs` maps `part_id` to inline bytes (already fetched).
pub fn ingest_full(
    conn: &Connection,
    message_id: i64,
    m: &RemoteMessage,
    blobs: &HashMap<String, Vec<u8>>,
) -> Result<()> {
    let body = m
        .body
        .as_ref()
        .ok_or_else(|| Error::NotFound("body".into()))?;
    let html = body
        .html
        .as_deref()
        .filter(|h| !h.trim().is_empty())
        .map(|h| sanitize(h, message_id));
    let text = match (&body.text, &body.html) {
        (Some(t), _) if !t.trim().is_empty() => t.clone(),
        (_, Some(h)) => html_to_text(h),
        _ => String::new(),
    };

    let (from_name, from_email, to_text, subject): (String, String, String, String) = conn
        .prepare_cached(
            "SELECT from_name, from_email, to_text, subject FROM messages WHERE id = ?1",
        )?
        .query_row([message_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
    let old_text: String = conn
        .prepare_cached("SELECT text FROM bodies WHERE message_id = ?1")?
        .query_row([message_id], |r| r.get(0))
        .optional()?
        .unwrap_or_default();
    let old = FtsRow {
        from_name: &from_name,
        from_email: &from_email,
        to_text: &to_text,
        subject: &subject,
        body_text: &old_text,
    };
    write::upsert_body(
        conn,
        message_id,
        html.as_deref(),
        &text,
        tidemail_render::SANITIZER_VERSION,
    )?;
    fts::replace_body(conn, message_id, &old, &text)?;

    conn.prepare_cached("DELETE FROM attachments WHERE message_id = ?1")?
        .execute([message_id])?;
    for a in &body.attachments {
        let id = write::insert_attachment(
            conn,
            &NewAttachment {
                message_id,
                part_id: &a.part_id,
                gmail_attachment_id: a.attachment_id.as_deref(),
                filename: &a.filename,
                mime_type: &a.mime_type,
                size: a.size,
                content_id: a.content_id.as_deref(),
                is_inline: a.is_inline,
            },
        )?;
        if let Some(data) = blobs.get(&a.part_id) {
            write::insert_inline_blob(conn, id, data)?;
        }
    }
    write::upsert_headers(conn, message_id, &headers_of(m))?;
    let has_att = body.attachments.iter().any(|a| !a.is_inline);
    conn.prepare_cached("UPDATE messages SET has_attachment = ?2 WHERE id = ?1")?
        .execute(params![message_id, has_att])?;
    Ok(())
}

type DeleteRow = (i64, i64, String, String, String, String, String);

/// Delete a message (and its FTS row). Returns its local thread id.
pub fn delete_message(conn: &Connection, account_id: i64, gmail_id: &str) -> Result<Option<i64>> {
    let row: Option<DeleteRow> = conn
        .prepare_cached(
            "SELECT m.id, m.thread_id, m.from_name, m.from_email, m.to_text, m.subject, \
             COALESCE(b.text, '') FROM messages m LEFT JOIN bodies b ON b.message_id = m.id \
             WHERE m.account_id = ?1 AND m.gmail_id = ?2",
        )?
        .query_row(params![account_id, gmail_id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .optional()?;
    let Some((id, thread_id, from_name, from_email, to_text, subject, body_text)) = row else {
        return Ok(None);
    };
    fts::delete(
        conn,
        id,
        &FtsRow {
            from_name: &from_name,
            from_email: &from_email,
            to_text: &to_text,
            subject: &subject,
            body_text: &body_text,
        },
    )?;
    conn.prepare_cached("DELETE FROM messages WHERE id = ?1")?
        .execute([id])?;
    Ok(Some(thread_id))
}

/// Delete every message of an account from FTS (before the account row goes).
pub fn delete_account_fts(conn: &Connection, account_id: i64) -> Result<()> {
    let ids: Vec<String> = conn
        .prepare_cached("SELECT gmail_id FROM messages WHERE account_id = ?1")?
        .query_map([account_id], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    for g in ids {
        delete_message(conn, account_id, &g)?;
    }
    Ok(())
}

/// Keys without a Gmail label (inbox groups, Archive), for a change that can
/// move threads between them.
pub fn group_keys() -> impl Iterator<Item = String> {
    InboxGroup::ALL.into_iter().map(InboxGroup::key).chain([ARCHIVE_KEY]).map(str::to_owned)
}

pub fn thread_label_keys(conn: &Connection, thread_id: i64) -> Result<Vec<String>> {
    Ok(conn
        .prepare_cached("SELECT label_key FROM thread_labels WHERE thread_id = ?1")?
        .query_map([thread_id], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

// ---- local actions ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Remote {
    Modify,
    Trash,
    Untrash,
}

/// What an action does to Gmail labels (Gmail label ids).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Op {
    pub add: Vec<String>,
    pub remove: Vec<String>,
    pub remote: Remote,
}

impl Op {
    pub fn inverse(&self) -> Op {
        Op {
            add: self.remove.clone(),
            remove: self.add.clone(),
            remote: match self.remote {
                Remote::Modify => Remote::Modify,
                Remote::Trash => Remote::Untrash,
                Remote::Untrash => Remote::Trash,
            },
        }
    }
}

/// Label set of one message before an action (for exact local undo).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MsgState {
    pub id: i64,
    pub labels: Vec<i64>,
}

pub fn snapshot(conn: &Connection, thread_id: i64) -> Result<Vec<MsgState>> {
    let mut st = conn.prepare_cached(
        "SELECT m.id, ml.label_id FROM messages m \
         LEFT JOIN message_labels ml ON ml.message_id = m.id WHERE m.thread_id = ?1 ORDER BY m.id",
    )?;
    let mut out: Vec<MsgState> = Vec::new();
    let mut rows = st.query([thread_id])?;
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        let label: Option<i64> = r.get(1)?;
        if out.last().map(|m| m.id) != Some(id) {
            out.push(MsgState { id, labels: vec![] });
        }
        if let (Some(l), Some(m)) = (label, out.last_mut()) {
            m.labels.push(l);
        }
    }
    Ok(out)
}

fn sync_flags(conn: &Connection, account_id: i64, thread_id: i64) -> Result<()> {
    let unread = label_row(conn, account_id, "UNREAD")?;
    let starred = label_row(conn, account_id, "STARRED")?;
    conn.prepare_cached(
        "UPDATE messages SET \
         is_unread = EXISTS (SELECT 1 FROM message_labels WHERE message_id = messages.id AND label_id = ?2), \
         is_starred = EXISTS (SELECT 1 FROM message_labels WHERE message_id = messages.id AND label_id = ?3) \
         WHERE thread_id = ?1",
    )?
    .execute(params![thread_id, unread, starred])?;
    Ok(())
}

/// Set (`true`) or clear labels on one message. Its thread still has to be
/// recomputed. Labels that are not in `labels` are skipped.
pub fn change_labels(
    conn: &Connection,
    account_id: i64,
    thread_id: i64,
    message_id: i64,
    labels: &LabelMap,
    change: &BTreeMap<String, bool>,
) -> Result<()> {
    for (g, on) in change {
        let Some((l, _)) = labels.get(g) else { continue };
        conn.prepare_cached(if *on {
            "INSERT OR IGNORE INTO message_labels (message_id, label_id) VALUES (?1, ?2)"
        } else {
            "DELETE FROM message_labels WHERE message_id = ?1 AND label_id = ?2"
        })?
        .execute(params![message_id, l])?;
    }
    sync_flags(conn, account_id, thread_id)
}

/// Apply an op to every message of a thread, then recompute the thread. A
/// user label that is gone (deleted in Gmail) is skipped: a queued action or
/// an undo may still name it.
pub fn apply_op(conn: &Connection, account_id: i64, thread_id: i64, op: &Op) -> Result<()> {
    let stored = |g: &str| match label_row(conn, account_id, g) {
        Err(Error::NotFound(_)) => Ok(None),
        r => r.map(Some),
    };
    for g in &op.add {
        let Some(l) = stored(g)? else { continue };
        conn.prepare_cached(
            "INSERT OR IGNORE INTO message_labels (message_id, label_id) \
             SELECT id, ?2 FROM messages WHERE thread_id = ?1",
        )?
        .execute(params![thread_id, l])?;
    }
    for g in &op.remove {
        let Some(l) = stored(g)? else { continue };
        conn.prepare_cached(
            "DELETE FROM message_labels WHERE label_id = ?2 \
             AND message_id IN (SELECT id FROM messages WHERE thread_id = ?1)",
        )?
        .execute(params![thread_id, l])?;
    }
    // Skipped when it cannot change anything: "Archive all" runs this
    // thousands of times in one transaction.
    if op.add.iter().chain(&op.remove).any(|g| g == "UNREAD" || g == "STARRED") {
        sync_flags(conn, account_id, thread_id)?;
    }
    write::recompute_thread(conn, thread_id)?;
    Ok(())
}

/// Put messages back to a snapshot (in-window undo); a message that is gone
/// since is left out. `true` when the thread has mail from after the snapshot:
/// the action changed it here, and only Gmail knows its labels.
pub fn restore_snapshot(
    conn: &Connection,
    account_id: i64,
    thread_id: i64,
    before: &[MsgState],
) -> Result<bool> {
    let now = snapshot(conn, thread_id)?;
    for m in before {
        if now.iter().any(|n| n.id == m.id && n.labels != m.labels) {
            write::set_message_labels(conn, m.id, &m.labels)?;
        }
    }
    sync_flags(conn, account_id, thread_id)?;
    write::recompute_thread(conn, thread_id)?;
    // Both are in id order.
    Ok(now.iter().any(|n| before.binary_search_by_key(&n.id, |m| m.id).is_err()))
}
