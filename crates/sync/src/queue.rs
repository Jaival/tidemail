//! The durable queues (actions, outbox) share one background loop and one
//! backoff: pick the next due row, run it, else sleep until it is due or
//! the queue's `Notify` fires.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tidemail_db::rusqlite::Connection;
use tokio::sync::Notify;

use crate::{Inner, Result};

/// Retry delay after `attempts` failures: 5 s doubling, max 300 s.
pub(crate) fn backoff(attempts: u32) -> Duration {
    Duration::from_secs((5u64 << attempts.saturating_sub(1).min(6)).min(300))
}

#[derive(Clone, Copy)]
pub(crate) enum Queue {
    /// Thread actions (`actions.rs`).
    Actions,
    /// Mail sends (`outbox.rs`).
    Outbox,
}

impl Queue {
    fn name(self) -> &'static str {
        match self {
            Queue::Actions => "sender",
            Queue::Outbox => "outbox",
        }
    }

    fn wake(self, inner: &Inner) -> &Notify {
        match self {
            Queue::Actions => &inner.sender_wake,
            Queue::Outbox => &inner.outbox_wake,
        }
    }

    fn next(self, inner: &Inner, db: &Mutex<Connection>) -> Result<Option<(i64, i64)>> {
        match self {
            Queue::Actions => inner.next_row(db),
            Queue::Outbox => inner.next_send(db),
        }
    }

    async fn run(self, inner: &Inner, db: &Mutex<Connection>, id: i64) -> Result<()> {
        match self {
            Queue::Actions => inner.send_due(db, id).await,
            Queue::Outbox => inner.send_queued(db, id).await,
        }
    }
}

/// Background task for one queue, for all accounts.
pub(crate) async fn run(inner: Arc<Inner>, q: Queue) {
    let conn = match tidemail_db::open(&inner.db_path) {
        Ok(c) => Mutex::new(c),
        Err(e) => {
            eprintln!("tidemail-sync: {} cannot open db: {e}", q.name());
            return;
        }
    };
    loop {
        match q.next(&inner, &conn) {
            Ok(Some((id, due))) => {
                let now = inner.clock.now_ms();
                if due <= now {
                    if let Err(e) = q.run(&inner, &conn, id).await {
                        eprintln!("tidemail-sync: {}: {e}", q.name());
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                } else {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis((due - now) as u64)) => {}
                        _ = q.wake(&inner).notified() => {}
                    }
                }
            }
            Ok(None) => q.wake(&inner).notified().await,
            Err(e) => {
                eprintln!("tidemail-sync: {}: {e}", q.name());
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_to_cap() {
        assert_eq!(backoff(1), Duration::from_secs(5));
        assert_eq!(backoff(2), Duration::from_secs(10));
        assert_eq!(backoff(20), Duration::from_secs(300));
    }
}
