//! Action queue: optimistic local apply, 5 s undo window, sender loop with
//! exponential backoff, failure handling, reconciliation helper.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tidemail_db::rusqlite::{params, Connection, OptionalExtension};
use tidemail_db::types::{
    is_local_label, project_key, project_label_name, project_name, ActionKind, ActionRequest,
    ActionTicket, FailedAction, RunningAction, LOCAL_LABEL_PREFIX,
};
use tidemail_db::write;

use crate::api::{ApiError, ApiResult, GmailApi};
use crate::labels::valid_project_name;
use crate::outbox::LOCAL_PREFIX;
use crate::queue::backoff;
use crate::store::{self, MsgState, Op, Remote};
use crate::{Error, Inner, Result};

/// `action_queue.payload_json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Payload {
    pub kind: ActionKind,
    pub thread_gmail_id: String,
    pub op: Op,
    /// Label sets before the action; used for undo inside the window.
    pub before: Vec<MsgState>,
}

/// The actions of one ticket, by id: (account, thread, payload).
pub(crate) type Ticket = BTreeMap<i64, (i64, i64, Payload)>;

/// Actions kept in memory for undo. Tickets stay whole: the oldest one goes
/// when the newer ones alone hold this many.
const RECENT_MAX: usize = 500;
/// Most message ids one `messages.batchModify` takes.
const BATCH_MAX: usize = 1000;
/// Gmail joins mail with the same subject to a thread for up to a week, also
/// without reply headers.
const THREAD_GAP_MS: i64 = 7 * 86_400_000;
const OFFLINE_RETRY: Duration = Duration::from_secs(10);
const AUTH_RETRY: Duration = Duration::from_secs(60);

fn inverse_kind(k: &ActionKind) -> ActionKind {
    use ActionKind::*;
    match k {
        Archive => Unarchive,
        Unarchive => Archive,
        Trash => Untrash,
        Untrash => Trash,
        Star => Unstar,
        Unstar => Star,
        MarkRead => MarkUnread,
        MarkUnread => MarkRead,
        AddLabel { label_key } => RemoveLabel {
            label_key: label_key.clone(),
        },
        RemoveLabel { label_key } | Move { label_key } => AddLabel {
            label_key: label_key.clone(),
        },
        SetProject { .. } => SetProject { name: None },
    }
}

fn kind_name(k: &ActionKind) -> String {
    serde_json::to_value(k)
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str().map(str::to_owned)))
        .unwrap_or_default()
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| (*x).to_owned()).collect()
}

/// Ensure `Projects/<name>` exists in `account_id` (creating a `local-`
/// placeholder row if needed, so project assignment works offline), and return
/// its `gmail_id`. Refuses an ended project.
fn ensure_project_label(conn: &Connection, account_id: i64, raw_name: &str) -> Result<String> {
    let clean = valid_project_name(raw_name)?;
    let target_key = project_key(clean);
    let rows: Vec<(i64, String, String, bool)> = conn
        .prepare_cached(
            "SELECT account_id, gmail_id, name, hidden FROM labels \
             WHERE is_system = 0 AND name LIKE 'Projects/%'",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let matching: Vec<_> = rows
        .into_iter()
        .filter(|(_, _, name, _)| project_name(name).is_some_and(|p| project_key(p) == target_key))
        .collect();
    if !matching.is_empty() && matching.iter().all(|(_, _, _, hidden)| *hidden) {
        return Err(Error::Invalid(format!(
            "Project \"{clean}\" is ended. Open it from Ctrl+K to reopen."
        )));
    }
    if let Some((_, gid, _, hidden)) = matching.iter().find(|(a, ..)| *a == account_id) {
        if *hidden && is_local_label(gid) {
            conn.execute(
                "UPDATE labels SET hidden = 0 WHERE account_id = ?1 AND gmail_id = ?2",
                params![account_id, gid],
            )?;
        }
        return Ok(gid.clone());
    }
    // Reuse the canonical display casing if another account already has it.
    let label_name = matching
        .first()
        .and_then(|(_, _, name, _)| project_name(name))
        .map(project_label_name)
        .unwrap_or_else(|| project_label_name(clean));
    let base = format!("{LOCAL_LABEL_PREFIX}{target_key}");
    let mut local_gid = base.clone();
    let mut n = 2u32;
    while conn
        .prepare_cached("SELECT 1 FROM labels WHERE account_id = ?1 AND gmail_id = ?2")?
        .exists(params![account_id, local_gid])?
    {
        local_gid = format!("{base}-{n}");
        n += 1;
    }
    write::upsert_label(conn, account_id, &local_gid, &label_name, false, None)?;
    Ok(local_gid)
}

fn make_op(conn: &Connection, account_id: i64, thread_id: i64, kind: &ActionKind) -> Result<Op> {
    use ActionKind::*;
    let modify = |add: Vec<String>, remove: Vec<String>| Op {
        add,
        remove,
        remote: Remote::Modify,
    };
    Ok(match kind {
        Archive => modify(vec![], s(&["INBOX"])),
        Unarchive => modify(s(&["INBOX"]), vec![]),
        Trash => Op {
            add: s(&["TRASH"]),
            remove: s(&["INBOX"]),
            remote: Remote::Trash,
        },
        Untrash => Op {
            add: vec![],
            remove: s(&["TRASH"]),
            remote: Remote::Untrash,
        },
        Star => modify(s(&["STARRED"]), vec![]),
        Unstar => modify(vec![], s(&["STARRED"])),
        MarkRead => modify(vec![], s(&["UNREAD"])),
        MarkUnread => modify(s(&["UNREAD"]), vec![]),
        AddLabel { label_key } => modify(
            vec![store::gmail_label_id(conn, account_id, label_key)?],
            vec![],
        ),
        RemoveLabel { label_key } => modify(
            vec![],
            vec![store::gmail_label_id(conn, account_id, label_key)?],
        ),
        Move { label_key } => modify(
            vec![store::gmail_label_id(conn, account_id, label_key)?],
            s(&["INBOX"]),
        ),
        SetProject { name } => {
            let current: Vec<String> = conn
                .prepare_cached(
                    "SELECT DISTINCT l.gmail_id, l.name FROM messages m \
                     JOIN message_labels ml ON ml.message_id = m.id \
                     JOIN labels l ON l.id = ml.label_id \
                     WHERE m.thread_id = ?1 AND l.is_system = 0 AND l.name LIKE 'Projects/%'",
                )?
                .query_map([thread_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<std::result::Result<Vec<_>, _>>()?
                .into_iter()
                .filter(|(_, raw)| project_name(raw).is_some())
                .map(|(gid, _)| gid)
                .collect();
            match name {
                None => modify(vec![], current),
                Some(name) => {
                    let target = ensure_project_label(conn, account_id, name)?;
                    let add = if current.iter().any(|g| g == &target) {
                        vec![]
                    } else {
                        vec![target.clone()]
                    };
                    let remove = current.into_iter().filter(|g| g != &target).collect();
                    modify(add, remove)
                }
            }
        }
    })
}

/// Replace `old_gmail_id` with `new_gmail_id` in every queued action of `account_id`.
pub fn replace_queued_label(
    conn: &Connection,
    account_id: i64,
    old_gmail_id: &str,
    new_gmail_id: &str,
) -> Result<()> {
    let rows: Vec<(i64, String)> = conn
        .prepare_cached("SELECT id, payload_json FROM action_queue WHERE account_id = ?1")?
        .query_map([account_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (id, json) in rows {
        let mut p: Payload = serde_json::from_str(&json)?;
        let mut changed = false;
        for g in p.op.add.iter_mut().chain(&mut p.op.remove) {
            if g == old_gmail_id {
                *g = new_gmail_id.to_owned();
                changed = true;
            }
        }
        if changed {
            conn.prepare_cached("UPDATE action_queue SET payload_json = ?2 WHERE id = ?1")?
                .execute(params![id, serde_json::to_string(&p)?])?;
        }
    }
    Ok(())
}

/// Remove `gmail_id` from queued ops of `account_id` (when a local-only project
/// is deleted before it reached Gmail); drops rows that become no-ops.
pub fn strip_queued_label(conn: &Connection, account_id: i64, gmail_id: &str) -> Result<()> {
    let rows: Vec<(i64, String)> = conn
        .prepare_cached("SELECT id, payload_json FROM action_queue WHERE account_id = ?1")?
        .query_map([account_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (id, json) in rows {
        let mut p: Payload = serde_json::from_str(&json)?;
        let before = (p.op.add.len(), p.op.remove.len());
        p.op.add.retain(|g| g != gmail_id);
        p.op.remove.retain(|g| g != gmail_id);
        if (p.op.add.len(), p.op.remove.len()) == before {
            continue;
        }
        if p.op.remote == Remote::Modify && p.op.add.is_empty() && p.op.remove.is_empty() {
            conn.prepare_cached("DELETE FROM action_queue WHERE id = ?1")?
                .execute([id])?;
        } else {
            conn.prepare_cached("UPDATE action_queue SET payload_json = ?2 WHERE id = ?1")?
                .execute(params![id, serde_json::to_string(&p)?])?;
        }
    }
    Ok(())
}

/// True when any queued action of `account_id` still references `gmail_id`.
pub fn queue_references_label(
    conn: &Connection,
    account_id: i64,
    gmail_id: &str,
) -> Result<bool> {
    let rows: Vec<String> = conn
        .prepare_cached(
            "SELECT payload_json FROM action_queue WHERE account_id = ?1 AND failed = 0",
        )?
        .query_map([account_id], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    for json in rows {
        let p: Payload = serde_json::from_str(&json)?;
        if p.op.add.iter().chain(&p.op.remove).any(|g| g == gmail_id) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn insert_row(
    conn: &Connection,
    account_id: i64,
    thread_id: i64,
    p: &Payload,
    next_attempt_at: i64,
    created_at: i64,
) -> Result<i64> {
    conn.prepare_cached(
        "INSERT INTO action_queue (account_id, thread_id, kind, payload_json, attempts, \
         next_attempt_at, created_at) VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6)",
    )?
    .execute(params![
        account_id,
        thread_id,
        kind_name(&p.kind),
        serde_json::to_string(p)?,
        next_attempt_at,
        created_at
    ])?;
    Ok(conn.last_insert_rowid())
}

/// The requests in the queue, for `SyncStatus`. It runs after every finished
/// action, with up to thousands of rows: only one payload per request is read.
/// `recent`: the tickets kept for undo.
pub fn running(
    conn: &Connection,
    now: i64,
    recent: &VecDeque<Ticket>,
) -> Result<Vec<RunningAction>> {
    // An earlier action of the thread that waits for its next try holds this
    // one back (`UNBLOCKED`). An undo window that ends later still counts.
    let mut groups = conn.prepare_cached(
        "SELECT q.created_at, min(q.id), count(*), min(q.account_id), max(q.account_id), \
         min(max(q.next_attempt_at, COALESCE(e.next_attempt_at, 0))), \
         max(q.last_error IS NOT NULL) \
           OR min(e.id IS NOT NULL AND e.next_attempt_at >= q.next_attempt_at), \
         max(q.attempts) = 0 AND min(q.next_attempt_at) > ?1 \
         FROM action_queue q LEFT JOIN action_queue e ON e.id = ( \
           SELECT min(b.id) FROM action_queue b WHERE b.thread_id = q.thread_id \
           AND b.failed = 0 AND b.id < q.id AND b.last_error IS NOT NULL) \
         WHERE q.failed = 0 GROUP BY q.created_at ORDER BY q.created_at",
    )?;
    let mut first = conn.prepare_cached(
        "SELECT json_extract(q.payload_json, '$.kind'), COALESCE(t.subject, '') \
         FROM action_queue q LEFT JOIN threads t ON t.id = q.thread_id WHERE q.id = ?1",
    )?;
    let mut rows = groups.query([now])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let (first_id, threads): (i64, u32) = (r.get(1)?, r.get(2)?);
        let (kind, subject): (String, String) =
            first.query_row([first_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let (account, last_account): (i64, i64) = (r.get(3)?, r.get(4)?);
        // Rows that waited for a connection can follow others that Gmail has:
        // the ticket still holds those too. The newest: row ids come back.
        let whole = recent
            .iter()
            .rev()
            .find(|t| t.contains_key(&first_id))
            .filter(|t| t.len() == threads as usize);
        out.push(RunningAction {
            created_at: r.get(0)?,
            kind: serde_json::from_str(&kind)?,
            account_id: (account == last_account).then_some(account),
            threads,
            subject,
            due: r.get(5)?,
            retrying: r.get(6)?,
            undo_ids: match (r.get(7)?, whole) {
                (true, Some(ticket)) => ticket.keys().copied().collect(),
                _ => vec![],
            },
        });
    }
    Ok(out)
}

pub fn failed(conn: &Connection) -> Result<Vec<FailedAction>> {
    let mut st = conn.prepare_cached(
        "SELECT q.id, q.created_at, q.account_id, q.thread_id, COALESCE(t.subject, ''), \
         json_extract(q.payload_json, '$.kind'), COALESCE(q.last_error, '') \
         FROM action_queue q LEFT JOIN threads t ON t.id = q.thread_id \
         WHERE q.failed = 1 ORDER BY q.id",
    )?;
    let mut rows = st.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        out.push(FailedAction {
            id: r.get(0)?,
            created_at: r.get(1)?,
            account_id: r.get(2)?,
            thread_id: r.get(3)?,
            subject: r.get(4)?,
            kind: serde_json::from_str(&r.get::<_, String>(5)?)?,
            error: r.get(6)?,
        });
    }
    Ok(out)
}

/// Reconciliation: after a remote change for a thread, apply its pending
/// (not failed) actions on top, oldest first.
pub fn reapply_pending(conn: &Connection, thread_id: i64) -> Result<()> {
    let rows: Vec<(i64, String)> = conn
        .prepare_cached(
            "SELECT account_id, payload_json FROM action_queue \
             WHERE thread_id = ?1 AND failed = 0 ORDER BY id",
        )?
        .query_map([thread_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (account_id, json) in rows {
        let p: Payload = serde_json::from_str(&json)?;
        store::apply_op(conn, account_id, thread_id, &p.op)?;
    }
    Ok(())
}

/// All of a thread's Gmail mail is stored here. Mail from before the sync
/// window is not: the oldest stored message then answers an older one, or is
/// from the first days of the window. Unknown (no headers stored) is `false`.
fn stored_whole(conn: &Connection, thread_id: i64) -> Result<bool> {
    let whole: Option<Option<bool>> = conn
        .prepare_cached(
            "SELECT s.backfill_cursor IS 'done' AND (s.sync_from IS NULL \
               OR (m.internal_date >= s.sync_from + ?2 AND h.refs = '' AND h.in_reply_to = '')) \
             FROM messages m JOIN sync_state s ON s.account_id = m.account_id \
             LEFT JOIN message_headers h ON h.message_id = m.id \
             WHERE m.thread_id = ?1 AND m.gmail_id NOT LIKE 'local-%' \
             ORDER BY m.internal_date, m.id LIMIT 1",
        )?
        .query_row(params![thread_id, THREAD_GAP_MS], |r| r.get(0))
        .optional()?;
    Ok(whole.flatten().unwrap_or(false))
}

/// SQL: action `q` can go now. It waits for earlier actions of its thread, and
/// for Gmail's id of a thread that is not sent yet.
const UNBLOCKED: &str = "NOT EXISTS (SELECT 1 FROM action_queue e WHERE e.thread_id = q.thread_id \
     AND e.failed = 0 AND e.id < q.id) \
     AND NOT EXISTS (SELECT 1 FROM threads t WHERE t.id = q.thread_id AND t.gmail_id LIKE 'local-%')";

/// Actions that go to Gmail in one request.
struct Batch {
    account_id: i64,
    op: Op,
    rows: Vec<i64>,
    message_ids: Vec<String>,
}

/// The due row `id` with every other due row of its account that makes the
/// same label change. `None` when it goes alone: it is the only one, its batch
/// was refused before (`attempts`), or its thread has mail that is not stored.
fn batch_of(conn: &Connection, id: i64, now: i64) -> Result<Option<Batch>> {
    let (account_id, thread_id, op_json, attempts): (i64, i64, String, u32) = conn
        .prepare_cached(
            "SELECT account_id, thread_id, json_extract(payload_json, '$.op'), attempts \
             FROM action_queue WHERE id = ?1",
        )?
        .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    let op: Op = serde_json::from_str(&op_json)?;
    if attempts > 0
        || op.remote != Remote::Modify
        || op.add.iter().chain(&op.remove).any(|g| is_local_label(g))
        || !stored_whole(conn, thread_id)?
    {
        return Ok(None);
    }
    let mut due = conn.prepare_cached(&format!(
        "SELECT q.id, q.thread_id FROM action_queue q WHERE q.failed = 0 AND q.attempts = 0 \
         AND q.next_attempt_at <= ?2 AND q.account_id = ?3 AND q.id <> ?1 \
         AND json_extract(q.payload_json, '$.op') = ?4 AND {UNBLOCKED} ORDER BY q.id LIMIT 1000"
    ))?;
    let others = due
        .query_map(params![id, now, account_id, op_json], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<Vec<(i64, i64)>, _>>()?;
    let mut batch = Batch {
        account_id,
        op,
        rows: vec![],
        message_ids: vec![],
    };
    for (row, thread) in std::iter::once((id, thread_id)).chain(others) {
        if row != id && !stored_whole(conn, thread)? {
            continue;
        }
        let ids = conn
            .prepare_cached(
                "SELECT gmail_id FROM messages WHERE thread_id = ?1 AND gmail_id NOT LIKE 'local-%'",
            )?
            .query_map([thread], |r| r.get(0))?
            .collect::<std::result::Result<Vec<String>, _>>()?;
        if batch.message_ids.len() + ids.len() > BATCH_MAX {
            break;
        }
        batch.rows.push(row);
        batch.message_ids.extend(ids);
    }
    Ok((batch.rows.len() > 1).then_some(batch))
}

impl Inner {
    pub fn apply_action(&self, req: ActionRequest) -> Result<ActionTicket> {
        let windows = if req.thread_ids.len() > 1 { 2 } else { 1 };
        let mut keys = BTreeSet::new();
        let mut applied = Vec::new();
        let ids;
        {
            let mut conn = self.fg();
            let tx = conn.transaction()?;
            for &tid in &req.thread_ids {
                let (account_id, gmail_id): (i64, String) = tx
                    .prepare_cached("SELECT account_id, gmail_id FROM threads WHERE id = ?1")?
                    .query_row([tid], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?
                    .ok_or_else(|| Error::NotFound(format!("thread {tid}")))?;
                Inner::check_signed_in(&tx, account_id)?;
                keys.extend(store::thread_label_keys(&tx, tid)?);
                let p = Payload {
                    op: make_op(&tx, account_id, tid, &req.kind)?,
                    kind: req.kind.clone(),
                    thread_gmail_id: gmail_id,
                    before: store::snapshot(&tx, tid)?,
                };
                if p.op.remote == Remote::Modify && p.op.add.is_empty() && p.op.remove.is_empty() {
                    continue;
                }
                store::apply_op(&tx, account_id, tid, &p.op)?;
                keys.extend(store::thread_label_keys(&tx, tid)?);
                applied.push((account_id, tid, p));
            }
            // The undo window starts now: thousands of threads take seconds.
            let created_at = self.request_time();
            let due = created_at + windows * self.cfg.undo_delay.as_millis() as i64;
            let mut done = Vec::new();
            for (account_id, tid, p) in applied {
                let id = insert_row(&tx, account_id, tid, &p, due, created_at)?;
                done.push((id, (account_id, tid, p)));
            }
            ids = done.iter().map(|(id, _)| *id).collect();
            // Before the commit: `thread_confirmed` changes both or none.
            self.remember(done);
            tx.commit()?;
        }
        self.notifier
            .data_changed(req.thread_ids, keys.into_iter().collect());
        self.notifier.status_changed(self.status());
        self.sender_wake.notify_one();
        Ok(ActionTicket { action_ids: ids })
    }

    /// The time of a new request, for `created_at`. No two requests share
    /// it: `running` tells them apart by it.
    fn request_time(&self) -> i64 {
        let mut last = self.last_request.lock().expect("lock");
        *last = self.clock.now_ms().max(*last + 1);
        *last
    }

    /// Keep the actions of one ticket for undo.
    fn remember(&self, ticket: Vec<(i64, (i64, i64, Payload))>) {
        let mut recent = self.recent.lock().expect("lock");
        recent.push_back(ticket.into_iter().collect());
        while recent.iter().skip(1).map(Ticket::len).sum::<usize>() >= RECENT_MAX {
            recent.pop_front();
        }
    }

    /// Update in-memory undo tickets after a local label is promoted to Gmail's id.
    pub(crate) fn replace_recent_label(&self, account_id: i64, old_gid: &str, new_gid: &str) {
        let mut recent = self.recent.lock().expect("lock");
        for ticket in recent.iter_mut() {
            for (acct, _, p) in ticket.values_mut() {
                if *acct != account_id {
                    continue;
                }
                for g in p.op.add.iter_mut().chain(&mut p.op.remove) {
                    if g == old_gid {
                        *g = new_gid.to_owned();
                    }
                }
            }
        }
    }

    /// Gmail gave a new message its thread `gmail_id`, stored as `to`: the
    /// actions on its local thread `from`, queued or kept for undo, get it too.
    pub(crate) fn thread_confirmed(&self, conn: &Connection, from: i64, to: i64, gmail_id: &str) -> Result<()> {
        // All of them are still queued: they waited for this (`UNBLOCKED`).
        let ids = conn
            .prepare_cached(
                "UPDATE action_queue SET thread_id = ?2, \
                 payload_json = json_set(payload_json, '$.thread_gmail_id', ?3) \
                 WHERE thread_id = ?1 RETURNING id",
            )?
            .query_map(params![from, to, gmail_id], |r| r.get(0))?
            .collect::<std::result::Result<Vec<i64>, _>>()?;
        if !ids.is_empty() && from != to {
            reapply_pending(conn, to)?;
        }
        // By action, not by thread: the thread of a message that was taken
        // back can have had the row id `from` before.
        let mut recent = self.recent.lock().expect("lock");
        for id in ids {
            if let Some((_, thread, p)) = recent.iter_mut().rev().find_map(|t| t.get_mut(&id)) {
                *thread = to;
                p.thread_gmail_id = gmail_id.to_owned();
            }
        }
        Ok(())
    }

    pub fn undo_action(&self, action_ids: &[i64]) -> Result<()> {
        let mut threads = Vec::new();
        let mut keys = BTreeSet::new();
        let mut inverses = Vec::new();
        let mut refetch = Vec::new();
        {
            let mut conn = self.fg();
            let tx = conn.transaction()?;
            // Read under the write lock: the sender checks "due" under it too,
            // so a row is either taken back here or sent, never both.
            let now = self.clock.now_ms();
            let created_at = self.request_time();
            for &id in action_ids {
                let row: Option<(i64, i64, String, i64, i64)> = tx
                    .prepare_cached(
                        "SELECT account_id, thread_id, payload_json, attempts, next_attempt_at \
                         FROM action_queue WHERE id = ?1",
                    )?
                    .query_row([id], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                    })
                    .optional()?;
                let recent = {
                    let recent = self.recent.lock().expect("lock");
                    recent.iter().rev().find_map(|t| t.get(&id)).cloned()
                };
                let (account_id, thread_id, p, in_window) = match (row, recent) {
                    // The message was not sent (`outbox::delete_local`): its
                    // thread is gone, and its row id can be another thread's.
                    (None, Some((_, _, p))) if p.thread_gmail_id.starts_with(LOCAL_PREFIX) => continue,
                    (Some((a, t, json, attempts, due)), _) => (
                        a,
                        t,
                        serde_json::from_str::<Payload>(&json)?,
                        attempts == 0 && due > now,
                    ),
                    (None, Some((a, th, p))) => (a, th, p, false),
                    (None, None) => return Err(Error::NotFound(format!("action {id}"))),
                };
                keys.extend(store::thread_label_keys(&tx, thread_id)?);
                if in_window {
                    tx.execute("DELETE FROM action_queue WHERE id = ?1", [id])?;
                    if store::restore_snapshot(&tx, account_id, thread_id, &p.before)? {
                        refetch.push((account_id, thread_id));
                    }
                    for g in &p.op.add {
                        keys.extend(store::cleanup_orphan_local_label(&tx, account_id, g)?);
                    }
                } else {
                    let inv = Payload {
                        kind: inverse_kind(&p.kind),
                        thread_gmail_id: p.thread_gmail_id.clone(),
                        op: p.op.inverse(),
                        before: vec![],
                    };
                    store::apply_op(&tx, account_id, thread_id, &inv.op)?;
                    let new_id = insert_row(&tx, account_id, thread_id, &inv, now, created_at)?;
                    inverses.push((new_id, (account_id, thread_id, inv)));
                }
                keys.extend(store::thread_label_keys(&tx, thread_id)?);
                threads.push(thread_id);
            }
            tx.commit()?;
        }
        {
            let mut recent = self.recent.lock().expect("lock");
            for id in action_ids {
                if let Some(t) = recent.iter_mut().rev().find(|t| t.contains_key(id)) {
                    t.remove(id);
                }
            }
            recent.retain(|t| !t.is_empty());
        }
        for (account_id, thread_id) in refetch {
            self.request_restore(account_id, thread_id);
        }
        self.remember(inverses);
        self.notifier
            .data_changed(threads, keys.into_iter().collect());
        self.notifier.status_changed(self.status());
        self.sender_wake.notify_one();
        Ok(())
    }

    pub fn retry_failed(&self, action_id: i64) -> Result<()> {
        let now = self.clock.now_ms();
        let thread_id = {
            let mut conn = self.fg();
            let tx = conn.transaction()?;
            let (account_id, thread_id, json): (i64, i64, String) = tx
                .prepare_cached(
                    "SELECT account_id, thread_id, payload_json FROM action_queue \
                     WHERE id = ?1 AND failed = 1",
                )?
                .query_row([action_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()?
                .ok_or_else(|| Error::NotFound(format!("failed action {action_id}")))?;
            tx.execute(
                "UPDATE action_queue SET failed = 0, attempts = 0, next_attempt_at = ?2, \
                 last_error = NULL WHERE id = ?1",
                params![action_id, now],
            )?;
            // The failure restored Gmail state locally; show the action again.
            let p: Payload = serde_json::from_str(&json)?;
            store::apply_op(&tx, account_id, thread_id, &p.op)?;
            tx.commit()?;
            thread_id
        };
        let keys = store::thread_label_keys(&self.fg(), thread_id)?;
        self.notifier.data_changed(vec![thread_id], keys);
        self.notifier.status_changed(self.status());
        self.sender_wake.notify_one();
        Ok(())
    }

    pub fn dismiss_failed(&self, action_id: i64) -> Result<()> {
        let row: Option<(i64, i64)> = {
            let conn = self.fg();
            let row = conn
                .prepare_cached(
                    "SELECT account_id, thread_id FROM action_queue WHERE id = ?1 AND failed = 1",
                )?
                .query_row([action_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            conn.execute(
                "DELETE FROM action_queue WHERE id = ?1 AND failed = 1",
                [action_id],
            )?;
            row
        };
        if let Some((account_id, thread_id)) = row {
            self.request_restore(account_id, thread_id);
        }
        self.notifier.status_changed(self.status());
        Ok(())
    }

    /// Next unblocked row: (id, next_attempt_at).
    pub(crate) fn next_row(&self, db: &Mutex<Connection>) -> Result<Option<(i64, i64)>> {
        let conn = db.lock().expect("lock");
        let row = conn
            .prepare_cached(&format!(
                "SELECT q.id, q.next_attempt_at FROM action_queue q WHERE q.failed = 0 \
                 AND q.account_id NOT IN (SELECT id FROM accounts WHERE signed_out = 1) \
                 AND {UNBLOCKED} ORDER BY q.next_attempt_at, q.id LIMIT 1"
            ))?
            .query_row([], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        Ok(row)
    }

    /// Send the due row `id`, together with the due rows that make the same
    /// change ("Archive all" is thousands of them).
    pub(crate) async fn send_due(&self, db: &Mutex<Connection>, id: i64) -> Result<()> {
        let batch = {
            let mut conn = db.lock().expect("lock");
            // The write lock waits for an undo that is still running. It may
            // have taken the row back.
            let tx = conn.transaction()?;
            let now = self.clock.now_ms();
            let due = tx
                .prepare_cached("SELECT 1 FROM action_queue WHERE id = ?1 AND next_attempt_at <= ?2")?
                .exists(params![id, now])?;
            if !due {
                return Ok(());
            }
            match batch_of(&tx, id, now)? {
                Some(batch) => Some((self.api_for(&tx, batch.account_id), batch)),
                None => None,
            }
        };
        match batch {
            Some((api, batch)) => self.send_batch(db, api, batch).await,
            None => self.send_one(db, id).await,
        }
    }

    async fn send_batch(
        &self,
        db: &Mutex<Connection>,
        api: ApiResult<Arc<dyn GmailApi>>,
        batch: Batch,
    ) -> Result<()> {
        let result = match api {
            Ok(api) => {
                api.messages_modify(&batch.message_ids, &batch.op.add, &batch.op.remove)
                    .await
            }
            Err(e) => Err(e),
        };
        let now = self.clock.now_ms();
        {
            let mut conn = db.lock().expect("lock");
            let tx = conn.transaction()?;
            for row in &batch.rows {
                let Err(e) = &result else {
                    tx.prepare_cached("DELETE FROM action_queue WHERE id = ?1")?.execute([row])?;
                    continue;
                };
                // `attempts = 1`: one bad id may refuse the whole request, so
                // each row goes alone now.
                let (attempts, wait) = match e {
                    ApiError::Offline(_) => (0, OFFLINE_RETRY),
                    ApiError::Auth(_) | ApiError::RateLimited => (0, AUTH_RETRY),
                    _ => (1, Duration::ZERO),
                };
                tx.prepare_cached(
                    "UPDATE action_queue SET attempts = ?2, next_attempt_at = ?3, last_error = ?4 \
                     WHERE id = ?1",
                )?
                .execute(params![row, attempts, now + wait.as_millis() as i64, e.to_string()])?;
            }
            tx.commit()?;
        }
        self.notifier.status_changed(self.status());
        Ok(())
    }

    async fn send_one(&self, db: &Mutex<Connection>, id: i64) -> Result<()> {
        let (account_id, thread_id, json, attempts, api) = {
            let conn = db.lock().expect("lock");
            let (account_id, thread_id, json, attempts): (i64, i64, String, u32) = conn
            .prepare_cached(
                "SELECT account_id, thread_id, payload_json, attempts FROM action_queue WHERE id = ?1",
            )?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            conn.execute(
                "UPDATE action_queue SET attempts = ?2 WHERE id = ?1",
                params![id, attempts + 1],
            )?;
            let api = self.api_for(&conn, account_id);
            (account_id, thread_id, json, attempts, api)
        };
        let attempt = attempts + 1;
        let p: Payload = serde_json::from_str(&json)?;

        let result = match api {
            Err(e) => Err(e),
            Ok(api) => match p.op.remote {
                Remote::Modify => {
                    match self.resolve_local_labels(db, id, account_id, &api, &p.op).await {
                        Err(e) => Err(e),
                        Ok((add, remove)) if add.is_empty() && remove.is_empty() => Ok(()),
                        Ok((add, remove)) => {
                            api.threads_modify(&p.thread_gmail_id, &add, &remove).await
                        }
                    }
                }
                Remote::Trash => api.threads_trash(&p.thread_gmail_id).await,
                Remote::Untrash => api.threads_untrash(&p.thread_gmail_id).await,
            },
        };
        let now = self.clock.now_ms();
        let conn = db.lock().expect("lock");
        match result {
            Ok(()) => {
                conn.execute("DELETE FROM action_queue WHERE id = ?1", [id])?;
            }
            Err(ApiError::NotFound) => {
                // The thread is gone from Gmail: nothing to change. The next
                // sync step removes it here too.
                conn.execute("DELETE FROM action_queue WHERE id = ?1", [id])?;
                self.request_restore(account_id, thread_id);
            }
            Err(e @ (ApiError::Offline(_) | ApiError::Auth(_))) => {
                // Not the action's fault: do not use up an attempt.
                let wait = if matches!(e, ApiError::Auth(_)) {
                    AUTH_RETRY
                } else {
                    OFFLINE_RETRY
                };
                conn.execute(
                    "UPDATE action_queue SET attempts = ?2, next_attempt_at = ?3, last_error = ?4 \
                     WHERE id = ?1",
                    params![id, attempts, now + wait.as_millis() as i64, e.to_string()],
                )?;
            }
            Err(e) if attempt >= self.cfg.max_attempts => {
                conn.execute(
                    "UPDATE action_queue SET failed = 1, last_error = ?2 WHERE id = ?1",
                    params![id, e.to_string()],
                )?;
                // Next sync restores Gmail's state for this thread.
                self.request_restore(account_id, thread_id);
            }
            Err(e) => {
                conn.execute(
                    "UPDATE action_queue SET next_attempt_at = ?2, last_error = ?3 WHERE id = ?1",
                    params![id, now + backoff(attempt).as_millis() as i64, e.to_string()],
                )?;
            }
        }
        drop(conn);
        self.notifier.status_changed(self.status());
        Ok(())
    }

    /// Create (or adopt) any `local-` project labels referenced by `op` in Gmail
    /// and promote them locally, returning the resolved `(add, remove)` Gmail ids.
    pub(crate) async fn resolve_local_labels(
        &self,
        db: &Mutex<Connection>,
        action_id: i64,
        account_id: i64,
        api: &Arc<dyn GmailApi>,
        op: &Op,
    ) -> ApiResult<(Vec<String>, Vec<String>)> {
        enum LocalLookup {
            Row(i64, String, bool),
            Missing(Option<Op>),
        }
        let mut op = op.clone();
        loop {
            let Some(local_gid) = op
                .add
                .iter()
                .chain(&op.remove)
                .find(|g| is_local_label(g))
                .cloned()
            else {
                return Ok((op.add, op.remove));
            };
            let lookup: Result<LocalLookup> = {
                let conn = db.lock().expect("lock");
                let row = conn
                    .prepare_cached(
                        "SELECT id, name, hidden FROM labels WHERE account_id = ?1 AND gmail_id = ?2",
                    )
                    .and_then(|mut s| {
                        s.query_row(params![account_id, &local_gid], |r| {
                            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                        })
                        .optional()
                    })
                    .map_err(Error::from);
                match row {
                    Ok(Some((id, name, hidden))) => Ok(LocalLookup::Row(id, name, hidden)),
                    Ok(None) => {
                        // The local row may have been promoted by `sync_labels` or
                        // stripped by `delete_project` since `send_one` read the row.
                        // Re-read the authoritative queue payload under the same lock.
                        conn.prepare_cached(
                            "SELECT payload_json FROM action_queue WHERE id = ?1",
                        )
                        .and_then(|mut s| {
                            s.query_row([action_id], |r| r.get::<_, String>(0))
                                .optional()
                        })
                        .map_err(Error::from)
                        .and_then(|j| {
                            j.map(|s| {
                                serde_json::from_str::<Payload>(&s)
                                    .map(|p| p.op)
                                    .map_err(Error::from)
                            })
                            .transpose()
                        })
                        .map(LocalLookup::Missing)
                    }
                    Err(e) => Err(e),
                }
            };
            let (row_id, name, hidden) = match lookup.map_err(|e| ApiError::Other(e.to_string()))? {
                LocalLookup::Row(id, name, hidden) => (id, name, hidden),
                LocalLookup::Missing(None) => return Ok((Vec::new(), Vec::new())),
                LocalLookup::Missing(Some(fresh))
                    if !fresh
                        .add
                        .iter()
                        .chain(&fresh.remove)
                        .any(|g| g == &local_gid) =>
                {
                    op = fresh;
                    continue;
                }
                LocalLookup::Missing(Some(_)) => {
                    op.add.retain(|g| g != &local_gid);
                    op.remove.retain(|g| g != &local_gid);
                    continue;
                }
            };
            let mut remote = match api.labels_create(&name).await {
                Ok(l) => l,
                Err(e @ (ApiError::Offline(_) | ApiError::Auth(_) | ApiError::RateLimited)) => {
                    return Err(e);
                }
                Err(e) => {
                    // Another device may have created it meanwhile (409): adopt it.
                    let list = api.list_labels().await?;
                    let lower = name.to_lowercase();
                    list.into_iter()
                        .find(|l| !l.is_system && l.name.to_lowercase() == lower)
                        .ok_or(e)?
                }
            };
            if hidden && !remote.hidden {
                remote = api
                    .labels_patch(&remote.id, None, Some(true))
                    .await
                    .map_err(|e| match e {
                        ApiError::NotFound => ApiError::Other("label not found".into()),
                        other => other,
                    })?;
            }
            let (threads, keys) = {
                let mut conn = db.lock().expect("lock");
                let tx = conn
                    .transaction()
                    .map_err(|e| ApiError::Other(e.to_string()))?;
                let res = store::promote_local_label(&tx, account_id, row_id, &local_gid, &remote)
                    .map_err(|e| ApiError::Other(e.to_string()))?;
                tx.commit().map_err(|e| ApiError::Other(e.to_string()))?;
                res
            };
            self.replace_recent_label(account_id, &local_gid, &remote.id);
            self.notifier.data_changed(threads, keys);
            for g in op.add.iter_mut().chain(&mut op.remove) {
                if *g == local_gid {
                    *g = remote.id.clone();
                }
            }
        }
    }
}
