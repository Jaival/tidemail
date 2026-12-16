//! Per-account token bucket. Gmail documents 6,000 units per minute and user;
//! measured, it accepts about 10,000 (docs/research/gmail-quota-and-sync-speed.md).
//! The bucket starts at that rate and adapts: a quota error lowers the rate by
//! a quarter, then it creeps back up.

use std::time::{Duration, Instant};

use tokio::sync::Mutex;

/// Documented Gmail quota unit costs.
pub mod cost {
    pub const GET_PROFILE: u32 = 1;
    pub const LABELS_LIST: u32 = 1;
    pub const LABELS_CREATE: u32 = 5;
    pub const LABELS_PATCH: u32 = 5;
    pub const LABELS_DELETE: u32 = 5;
    pub const HISTORY_LIST: u32 = 2;
    pub const MESSAGES_LIST: u32 = 5;
    /// `format=metadata`.
    pub const MESSAGES_GET: u32 = 20;
    /// `format=full`.
    pub const MESSAGES_GET_FULL: u32 = 60;
    pub const ATTACHMENTS_GET: u32 = 20;
    pub const MESSAGES_BATCH_MODIFY: u32 = 50;
    pub const THREADS_MODIFY: u32 = 10;
    pub const THREADS_TRASH: u32 = 20;
    pub const THREADS_UNTRASH: u32 = 10;
    pub const MESSAGES_SEND: u32 = 100;
    pub const DRAFTS_LIST: u32 = 5;
    pub const DRAFTS_CREATE: u32 = 10;
    pub const DRAFTS_UPDATE: u32 = 15;
    pub const DRAFTS_SEND: u32 = 100;
    pub const DRAFTS_DELETE: u32 = 10;
}

const UNITS_PER_SECOND: f64 = 170.0;
/// Floor of the adaptive rate: half the documented limit.
const MIN_RATE: f64 = 50.0;
/// Quota errors within this time count once: Gmail can refuse everything for
/// some seconds, which says nothing new about the rate.
const SLOW_DOWN_GAP: Duration = Duration::from_secs(10);
/// Rate regained per second without a quota error (units/s per s).
const RECOVERY: f64 = 1.0;
/// Factor on the rate after a quota error.
const SLOW_DOWN: f64 = 0.75;

/// Calls up to this many units (a send is the largest) may overdraw the bucket.
const SMALL: f64 = 100.0;
/// How far they may overdraw, in seconds of budget.
const MAX_DEBT_SECS: f64 = 10.0;

struct State {
    tokens: f64,
    at: Instant,
    rate: f64,
    /// Last `slow_down` that lowered the rate (`SLOW_DOWN_GAP`).
    slowed: Option<Instant>,
}

pub struct Quota {
    max: f64,
    state: Mutex<State>,
}

impl Default for Quota {
    fn default() -> Self {
        Self::new(UNITS_PER_SECOND)
    }
}

impl Quota {
    pub fn new(units_per_second: f64) -> Self {
        Self {
            max: units_per_second,
            state: Mutex::new(State {
                tokens: units_per_second,
                at: Instant::now(),
                rate: units_per_second,
                slowed: None,
            }),
        }
    }

    /// Wait until `units` can be spent. A call above one second of budget waits
    /// for a full bucket and leaves a debt that later calls wait for. A small
    /// call (a user action, a poll, one opened mail) does not wait for the debt
    /// of bulk work.
    pub async fn acquire(&self, units: u32) {
        loop {
            let wait = {
                let mut s = self.state.lock().await;
                let now = Instant::now();
                let dt = now.duration_since(s.at).as_secs_f64();
                s.rate = (s.rate + dt * RECOVERY).min(self.max);
                s.tokens = (s.tokens + dt * s.rate).min(s.rate);
                s.at = now;
                let units = f64::from(units);
                let need = if units <= SMALL {
                    units - MAX_DEBT_SECS * s.rate
                } else {
                    units.min(s.rate)
                };
                if s.tokens >= need {
                    s.tokens -= units;
                    return;
                }
                Duration::from_secs_f64((need - s.tokens) / s.rate)
            };
            tokio::time::sleep(wait).await;
        }
    }

    /// Gmail said the quota is used up: lower the rate and empty the bucket.
    pub async fn slow_down(&self) {
        let mut s = self.state.lock().await;
        let now = Instant::now();
        if s.slowed.is_none_or(|t| now.duration_since(t) >= SLOW_DOWN_GAP) {
            s.slowed = Some(now);
            s.rate = (s.rate * SLOW_DOWN).max(MIN_RATE);
        }
        s.tokens = s.tokens.min(0.0);
        s.at = now;
    }

    #[cfg(test)]
    async fn rate(&self) -> f64 {
        self.state.lock().await.rate
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bucket_throttles_to_rate() {
        let q = Quota::new(100.0);
        let start = Instant::now();
        // 100 free (full bucket); the rest of the 150 is a debt, and the next
        // call waits for that and a full bucket: 1.5 s.
        q.acquire(150).await;
        q.acquire(10).await;
        assert!(start.elapsed() < Duration::from_millis(100), "a small call waited");
        q.acquire(110).await;
        let t = start.elapsed();
        assert!(t >= Duration::from_millis(1400), "{t:?}");
        assert!(t < Duration::from_millis(2100), "{t:?}");
    }

    #[tokio::test]
    async fn slow_down_counts_once_per_burst_and_has_a_floor() {
        let q = Quota::new(100.0);
        q.slow_down().await;
        q.slow_down().await; // same batch: ignored
        assert!((q.rate().await - 75.0).abs() < 0.1);
        let q = Quota::new(55.0);
        q.slow_down().await;
        assert!((q.rate().await - MIN_RATE).abs() < 0.1);
    }
}
