//! Tidemail database: one SQLite file, schema migrations, list/read queries
//! and the shared row types that cross the IPC boundary.

pub mod read;
pub mod rules;
pub mod types;
pub mod write;

use std::path::Path;

pub use rusqlite;
pub use rusqlite::{Connection, Error, Result};
use rusqlite::TransactionBehavior;

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_threads_last_date.sql"),
    include_str!("../migrations/0003_bodies_sanitizer_version.sql"),
    include_str!("../migrations/0004_threads_unread.sql"),
    include_str!("../migrations/0005_sync_state_total.sql"),
    include_str!("../migrations/0006_unescape_snippets.sql"),
    include_str!("../migrations/0007_sync_window.sql"),
    include_str!("../migrations/0008_outbox.sql"),
    include_str!("../migrations/0009_message_headers.sql"),
    include_str!("../migrations/0010_drafts.sql"),
    include_str!("../migrations/0011_drafts_sync.sql"),
    include_str!("../migrations/0012_account_signature.sql"),
    include_str!("../migrations/0013_draft_attachments.sql"),
    include_str!("../migrations/0014_attachments_own_folder.sql"),
    include_str!("../migrations/0015_account_signed_out.sql"),
    include_str!("../migrations/0016_outbox_maybe_sent.sql"),
    include_str!("../migrations/0017_body_todo_per_account.sql"),
    include_str!("../migrations/0018_inbox_groups.sql"),
    include_str!("../migrations/0019_archive_key.sql"),
    include_str!("../migrations/0020_label_hidden.sql"),
    include_str!("../migrations/0021_projects.sql"),
    include_str!("../migrations/0022_project_rules.sql"),
];

/// Databases older than this have no inbox groups yet.
const GROUPS_VERSION: usize = 18;
/// Databases older than this have no `ARCHIVE` key yet.
const ARCHIVE_VERSION: usize = 19;
/// Databases older than this have no project keys or `threads.project` yet.
const PROJECTS_VERSION: usize = 21;

/// Schema version this build expects.
pub const SCHEMA_VERSION: usize = MIGRATIONS.len();

/// Open (or create) the database, set pragmas and run pending migrations.
pub fn open(path: &Path) -> Result<Connection> {
    let mut conn = Connection::open(path)?;
    configure(&conn)?;
    migrate(&mut conn)?;
    // Every transaction here writes. A deferred one that reads first fails
    // with "database is locked" (no busy_timeout) when another connection
    // wrote in between.
    conn.set_transaction_behavior(TransactionBehavior::Immediate);
    Ok(conn)
}

/// In-memory database with the full schema (tests).
pub fn open_in_memory() -> Result<Connection> {
    let mut conn = Connection::open_in_memory()?;
    configure(&conn)?;
    migrate(&mut conn)?;
    Ok(conn)
}

fn configure(conn: &Connection) -> Result<()> {
    // journal_mode and mmap_size return a row (or none for :memory:);
    // execute_batch ignores result rows.
    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA mmap_size = 268435456; \
         PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;",
    )?;
    conn.set_prepared_statement_cache_capacity(128);
    Ok(())
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let current: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if current as usize > SCHEMA_VERSION {
        return Err(Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_MISMATCH),
            Some(format!(
                "database schema v{current} is newer than this build (v{SCHEMA_VERSION})"
            )),
        ));
    }
    let current = current as usize;
    if current == SCHEMA_VERSION {
        return Ok(());
    }
    // One transaction for the whole upgrade. If the app stops in the middle,
    // the next start sees the old version and does everything again; with a
    // commit per migration it skipped the steps after the loop.
    let tx = conn.transaction()?;
    for sql in &MIGRATIONS[current..] {
        tx.execute_batch(sql)?;
    }
    // After the last migration, so the code sees the schema it expects.
    if current < GROUPS_VERSION {
        write::regroup_all(&tx)?;
    }
    if current < ARCHIVE_VERSION {
        write::mark_all_archived(&tx)?;
    }
    if current < PROJECTS_VERSION {
        write::index_all_projects(&tx)?;
    }
    tx.pragma_update(None, "user_version", SCHEMA_VERSION as i64)?;
    tx.commit()
}

/// Current time in ms since the Unix epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// A new `drafts.key`: unique per compose session, made before anything is
/// stored (time plus a random 64-bit value).
pub fn new_draft_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_i64(now_ms());
    format!("{:x}-{:016x}", now_ms(), h.finish())
}

#[cfg(test)]
mod tests {
    #[test]
    fn refuses_newer_schema() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
        assert!(super::migrate(&mut conn).is_err());
    }

    /// A transaction that reads before it writes survives a write by another
    /// connection in between ("database is locked" otherwise, at once).
    #[test]
    fn transaction_takes_the_write_lock_first() {
        let path = std::env::temp_dir().join(format!("tidemail-db-lock-{}.db", std::process::id()));
        let insert = "INSERT INTO accounts (email, color, sort_order) VALUES (?1, '#1', 0)";
        let mut a = super::open(&path).unwrap();
        let b = super::open(&path).unwrap();
        let tx = a.transaction().unwrap();
        tx.query_row("SELECT count(*) FROM accounts", [], |r| r.get::<_, i64>(0)).unwrap();
        let other = std::thread::spawn(move || b.execute(insert, ["b@x.io"]).map(|_| ()));
        std::thread::sleep(std::time::Duration::from_millis(100));
        let wrote = tx.execute(insert, ["a@x.io"]).and_then(|_| tx.commit());
        let other = other.join().unwrap();
        drop(a);
        let _ = std::fs::remove_file(&path);
        wrote.unwrap();
        other.unwrap();
    }

    /// Run migrations 1..=n only, like an old build would have.
    fn migrate_to(conn: &mut rusqlite::Connection, n: usize) {
        for (i, sql) in super::MIGRATIONS.iter().enumerate().take(n) {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", i as i64 + 1).unwrap();
            tx.commit().unwrap();
        }
    }

    #[test]
    fn upgrades_v5_database_with_rows() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        super::configure(&conn).unwrap();
        migrate_to(&mut conn, 5);
        conn.execute_batch(
            "INSERT INTO accounts VALUES (1, 'a@x.io', NULL, '#123456', 0), (2, 'b@x.io', NULL, '#654321', 1);
             INSERT INTO threads (id, account_id, gmail_id, last_date, subject, snippet, participants,
                                  message_count, unread_count, has_attachment, is_starred)
               VALUES (1, 1, 't1', 0, 's', 'Don&#39;t &amp; &lt;b&gt;', '', 1, 0, 0, 0);
             INSERT INTO messages (id, account_id, gmail_id, thread_id, from_name, from_email, to_text,
                                   subject, snippet, internal_date, is_unread, is_starred,
                                   has_attachment, body_state)
               VALUES (1, 1, 'm1', 1, 'A', 'a@x.io', '', 's', 'Don&#39;t &amp; &lt;b&gt;', 0, 0, 0, 0, 0);
             INSERT INTO sync_state (account_id, history_id, backfill_cursor, last_sync_at, messages_total)
               VALUES (1, NULL, 'cursor-abc', NULL, NULL), (2, NULL, 'done', NULL, NULL);",
        )
        .unwrap();

        super::migrate(&mut conn).unwrap();

        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version, super::SCHEMA_VERSION as i64);
        for table in ["messages", "threads"] {
            let snippet: String = conn
                .query_row(&format!("SELECT snippet FROM {table} WHERE id = 1"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(snippet, "Don't & <b>", "{table}");
        }
        let sync = |id: i64| -> (Option<String>, Option<i64>) {
            conn.query_row(
                "SELECT backfill_cursor, sync_from FROM sync_state WHERE account_id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        let (cursor, from) = sync(1);
        assert_eq!(cursor, None);
        assert!(from.is_some_and(|v| v > 0));
        assert_eq!(sync(2), (Some("done".into()), None));
        let violations: i64 = conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(violations, 0);
    }

    #[test]
    fn upgrade_clears_old_attachment_paths() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        super::configure(&conn).unwrap();
        migrate_to(&mut conn, 13);
        conn.execute_batch(
            "INSERT INTO accounts (id, email, color, sort_order) VALUES (1, 'a@x.io', '#123456', 0);
             INSERT INTO threads (id, account_id, gmail_id, last_date, subject, snippet, participants,
                                  message_count, unread_count, has_attachment, is_starred)
               VALUES (1, 1, 't1', 0, 's', '', '', 1, 0, 1, 0);
             INSERT INTO messages (id, account_id, gmail_id, thread_id, from_name, from_email, to_text,
                                   subject, snippet, internal_date, is_unread, is_starred,
                                   has_attachment, body_state)
               VALUES (1, 1, 'm1', 1, 'A', 'a@x.io', '', 's', '', 0, 0, 0, 1, 0);
             INSERT INTO attachments (id, message_id, part_id, filename, mime_type, size, is_inline, local_path)
               VALUES (1, 1, '1', 'old.txt', 'text/plain', 3, 0, 'C:\\old.txt');",
        )
        .unwrap();

        super::migrate(&mut conn).unwrap();

        let path: Option<String> = conn
            .query_row("SELECT local_path FROM attachments WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(path, None);
    }

    #[test]
    fn upgrade_groups_stored_inbox_threads() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        super::configure(&conn).unwrap();
        migrate_to(&mut conn, 17);
        conn.execute_batch(
            "INSERT INTO accounts (id, email, color, sort_order) VALUES (1, 'me@x.io', '#123456', 0);
             INSERT INTO labels (id, account_id, gmail_id, label_key, name, is_system)
               VALUES (1, 1, 'INBOX', 'INBOX', 'Inbox', 1), (2, 1, 'SENT', 'SENT', 'Sent', 1),
                      (3, 1, 'CATEGORY_UPDATES', 'CATEGORY_UPDATES', 'U', 1),
                      (4, 1, 'CATEGORY_PROMOTIONS', 'CATEGORY_PROMOTIONS', 'P', 1),
                      (5, 1, 'CATEGORY_PERSONAL', 'CATEGORY_PERSONAL', 'M', 1);",
        )
        .unwrap();
        // (id, from, to, labels): 3 was written to in 6; 5 is archived.
        for (id, from, to, labels) in [
            (1, "ann@y.io", "me@x.io", vec![1, 5]),
            (2, "shop@y.io", "me@x.io", vec![1, 4]),
            (3, "hr@y.io", "me@x.io", vec![1, 3]),
            (4, "bot@y.io", "me@x.io", vec![1, 3]),
            (5, "bot@y.io", "me@x.io", vec![3]),
            (6, "me@x.io", "HR <HR@y.io>", vec![2]),
        ] {
            conn.execute(
                "INSERT INTO threads VALUES (?1, 1, ?1, ?1, '', '', '', 1, 0, 0, 0)",
                [id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO messages VALUES (?1, 1, ?1, ?1, '', ?2, ?3, '', '', ?1, 0, 0, 0, 0)",
                rusqlite::params![id, from, to],
            )
            .unwrap();
            for l in labels {
                conn.execute("INSERT INTO message_labels VALUES (?1, ?2)", [id, l]).unwrap();
            }
            conn.execute(
                "INSERT INTO thread_labels (label_key, last_date, thread_id, account_id)
                 SELECT l.label_key, ?1, ?1, 1 FROM message_labels ml
                 JOIN labels l ON l.id = ml.label_id WHERE ml.message_id = ?1",
                [id],
            )
            .unwrap();
        }

        super::migrate(&mut conn).unwrap();

        let got: Vec<(i64, String, i64)> = conn
            .prepare(
                "SELECT thread_id, label_key, last_date FROM thread_labels
                 WHERE label_key LIKE 'INBOX/%' ORDER BY thread_id",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let want = [(1, "main"), (2, "bulk"), (3, "main"), (4, "updates")]
            .map(|(id, g)| (id, format!("INBOX/{g}"), id));
        assert_eq!(got, want);
        // 5 is archived; 6 is only sent mail.
        let archived: Vec<(i64, i64)> = conn
            .prepare("SELECT thread_id, last_date FROM thread_labels WHERE label_key = 'ARCHIVE'")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(archived, [(5, 5)]);
    }

    #[test]
    fn upgrade_indexes_stored_projects() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        super::configure(&conn).unwrap();
        migrate_to(&mut conn, 20);
        conn.execute_batch(
            "INSERT INTO accounts (id, email, color, sort_order) VALUES (1, 'me@x.io', '#1', 0);
             INSERT INTO labels (id, account_id, gmail_id, label_key, name, is_system, hidden)
               VALUES (1, 1, 'L1', 'u:1:L1', 'Projects/House', 0, 0),
                      (2, 1, 'L2', 'u:1:L2', 'Work', 0, 0);
             INSERT INTO threads (id, account_id, gmail_id, last_date, subject, snippet, participants,
                                  message_count, unread_count, has_attachment, is_starred)
               VALUES (1, 1, 't1', 5, 's', '', '', 1, 0, 0, 0),
                      (2, 1, 't2', 6, 's', '', '', 1, 0, 0, 0);
             INSERT INTO messages (id, account_id, gmail_id, thread_id, from_name, from_email, to_text,
                                   subject, snippet, internal_date, is_unread, is_starred,
                                   has_attachment, body_state)
               VALUES (1, 1, 'm1', 1, '', 'a@y.io', '', 's', '', 5, 0, 0, 0, 0),
                      (2, 1, 'm2', 2, '', 'a@y.io', '', 's', '', 6, 0, 0, 0, 0);
             INSERT INTO message_labels VALUES (1, 1), (2, 2);
             INSERT INTO thread_labels (label_key, last_date, thread_id, account_id)
               VALUES ('u:1:L1', 5, 1, 1), ('u:1:L2', 6, 2, 1);",
        )
        .unwrap();

        super::migrate(&mut conn).unwrap();

        let page = crate::read::list_threads(
            &conn,
            &crate::types::View { label_key: "p:house".into(), account_id: None },
            None,
            10,
        )
        .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, 1);
        assert_eq!(page.items[0].project.as_deref(), Some("House"));
        assert_eq!(crate::read::get_thread(&conn, 2).unwrap().unwrap().thread.project, None);
    }

    /// An upgrade that stops in the middle leaves the old version, so the next
    /// start also fills the groups, Archive and projects.
    #[test]
    fn stopped_upgrade_starts_again() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        super::configure(&conn).unwrap();
        migrate_to(&mut conn, 17);
        // Thread 1 is in the inbox, 2 is archived and in a project. The table
        // makes migration 0022 fail.
        conn.execute_batch(
            "INSERT INTO accounts (id, email, color, sort_order) VALUES (1, 'me@x.io', '#1', 0);
             INSERT INTO labels (id, account_id, gmail_id, label_key, name, is_system)
               VALUES (1, 1, 'INBOX', 'INBOX', 'Inbox', 1),
                      (2, 1, 'L1', 'u:1:L1', 'Projects/House', 0);
             INSERT INTO threads VALUES (1, 1, 't1', 5, '', '', '', 1, 0, 0, 0),
                                        (2, 1, 't2', 6, '', '', '', 1, 0, 0, 0);
             INSERT INTO messages VALUES (1, 1, 'm1', 1, '', 'a@y.io', '', '', '', 5, 0, 0, 0, 0),
                                         (2, 1, 'm2', 2, '', 'a@y.io', '', '', '', 6, 0, 0, 0, 0);
             INSERT INTO message_labels VALUES (1, 1), (2, 2);
             INSERT INTO thread_labels (label_key, last_date, thread_id, account_id)
               VALUES ('INBOX', 5, 1, 1), ('u:1:L1', 6, 2, 1);
             CREATE TABLE project_rules (x);",
        )
        .unwrap();
        assert!(super::migrate(&mut conn).is_err());
        conn.execute_batch("DROP TABLE project_rules").unwrap();

        super::migrate(&mut conn).unwrap();

        let keys: Vec<(i64, String)> = conn
            .prepare(
                "SELECT thread_id, label_key FROM thread_labels
                 WHERE label_key NOT IN ('INBOX', 'u:1:L1') ORDER BY thread_id, label_key",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let want = [(1, "INBOX/main"), (2, "ARCHIVE"), (2, "p:house")];
        assert_eq!(keys, want.map(|(id, k)| (id, k.to_string())));
    }
}
