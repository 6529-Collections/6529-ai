//! The inference requests in flight, and when the last one started: what
//! the safe gap of automatic updates reads (`docs/updates.md`, section
//! 7.2). The API takes an [`ActivityGuard`] for each inference request on
//! the local API, the gateway and the network, and holds it until the
//! reply's last byte, so a streamed reply counts until it ends.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Requests in flight, and the start of the last one.
#[derive(Debug, Default)]
pub struct Activity {
    in_flight: AtomicUsize,
    last_start: AtomicU64,
}

/// One request in flight; dropping it ends it.
#[derive(Debug)]
pub struct ActivityGuard {
    activity: Arc<Activity>,
}

impl Drop for ActivityGuard {
    fn drop(&mut self) {
        self.activity.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Activity {
    /// A request starts now.
    pub fn begin(self: &Arc<Self>) -> ActivityGuard {
        self.begin_at(now_unix())
    }

    /// A request starts at `now` (Unix seconds).
    pub fn begin_at(self: &Arc<Self>, now: u64) -> ActivityGuard {
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        self.last_start.fetch_max(now, Ordering::SeqCst);
        ActivityGuard { activity: self.clone() }
    }

    /// Requests in flight now.
    pub fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::SeqCst)
    }

    /// When the last request started, Unix seconds, or 0 for none since
    /// the service started.
    pub fn last_start(&self) -> u64 {
        self.last_start.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_counts_until_its_guard_drops() {
        let a = Arc::new(Activity::default());
        assert_eq!((a.in_flight(), a.last_start()), (0, 0));
        let one = a.begin_at(100);
        let two = a.begin_at(90);
        assert_eq!((a.in_flight(), a.last_start()), (2, 100), "the latest start is kept");
        drop(one);
        assert_eq!(a.in_flight(), 1);
        drop(two);
        assert_eq!(a.in_flight(), 0);
    }
}
