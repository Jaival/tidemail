//! Tidemail database: one SQLite file, schema migrations, list/read queries
//! and the shared row types that cross the IPC boundary.

pub mod read;
pub mod types;
pub mod write;

use std::path::Path;

pub use rusqlite;
pub use rusqlite::{Connection, Error, Result};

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
];

/// Schema version this build expects.
pub const SCHEMA_VERSION: usize = MIGRATIONS.len();

/// Open (or create) the database, set pragmas and run pending migrations.
pub fn open(path: &Path) -> Result<Connection> {
    let mut conn = Connection::open(path)?;
    configure(&conn)?;
    migrate(&mut conn)?;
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
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", i as i64 + 1)?;
        tx.commit()?;
    }
    Ok(())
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
}
