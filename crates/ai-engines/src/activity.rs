//! The inference requests in flight, and when the last one started: what
//! the safe gap of automatic updates reads (`docs/updates.md`, section
//! 7.2). The API takes an [`ActivityGuard`] for each inference request on
//! the local API, the gateway and the network, and holds it until the
//! reply's last byte, so a streamed reply counts until it ends.

use std::fs::{File, TryLockError};
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

/// Requests in flight, and the start of the last one.
#[derive(Debug, Default)]
pub struct Activity {
    in_flight: AtomicUsize,
    last_start: AtomicU64,
    drain: Mutex<Option<Drain>>,
}

#[derive(Debug)]
struct Drain {
    file: File,
    starting: bool,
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
    /// The updater holds this file locked only while replacing the service.
    /// Keep the open file so renaming it cannot reopen admission mid-install.
    pub fn drain_for_update(&self, path: &Path, starting: bool) {
        let mut drain = self.drain.lock().unwrap_or_else(|e| e.into_inner());
        if drain.as_ref().is_some_and(|d| d.file.try_lock_shared().is_err()) {
            return;
        }
        *drain = None;
        let Ok(file) = File::open(path) else { return };
        if matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)) {
            *drain = Some(Drain { file, starting });
        }
    }

    /// The OS releases the updater's lock on exit, even after an interruption.
    pub fn draining(&self) -> bool {
        self.paused(false)
    }

    /// The replacement service can prepare its own engines while the
    /// installer finishes. It still turns new requests away.
    pub(crate) fn paused(&self, preparing_model: bool) -> bool {
        let mut drain = self.drain.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(d) = drain.as_ref() {
            if d.file.try_lock_shared().is_err() {
                return !(preparing_model && d.starting);
            }
        }
        *drain = None;
        false
    }

    /// Count a request before checking the lock. Either the updater sees
    /// this request in flight, or admission has closed and we turn it away.
    pub fn try_begin(self: &Arc<Self>) -> Option<ActivityGuard> {
        self.begin_at(now_unix())
    }

    /// A request starting at `now` (Unix seconds).
    pub fn begin_at(self: &Arc<Self>, now: u64) -> Option<ActivityGuard> {
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        let guard = ActivityGuard { activity: self.clone() };
        if self.draining() {
            return None;
        }
        self.last_start.fetch_max(now, Ordering::SeqCst);
        Some(guard)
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
    fn admission_on_service_restart_defers_requests_but_allows_engine_startup() {
        let path = std::env::temp_dir().join(format!("ai-admission-start-{}", std::process::id()));
        let owner = File::create_new(&path).unwrap();
        owner.try_lock().unwrap();
        let a = Arc::new(Activity::default());
        a.drain_for_update(&path, true);
        assert!(a.try_begin().is_none());
        assert!(!a.paused(true));
        assert_eq!((a.in_flight(), a.last_start()), (0, 0));
        drop(owner);
        assert!(a.try_begin().is_some());
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn admission_holds_the_open_file_across_a_rename() {
        let path = std::env::temp_dir().join(format!("ai-admission-move-{}", std::process::id()));
        let moved = path.with_extension("old");
        let owner = File::create_new(&path).unwrap();
        owner.try_lock().unwrap();
        let a = Arc::new(Activity::default());
        a.drain_for_update(&path, false);
        std::fs::rename(&path, &moved).unwrap();
        File::create_new(&path).unwrap();
        a.drain_for_update(&path, false);
        assert!(a.try_begin().is_none());
        assert!(a.paused(true));
        drop(owner);
        assert!(a.try_begin().is_some());
        std::fs::remove_file(moved).unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_request_counts_until_its_guard_drops() {
        let a = Arc::new(Activity::default());
        assert_eq!((a.in_flight(), a.last_start()), (0, 0));
        let one = a.begin_at(100).unwrap();
        let two = a.begin_at(90).unwrap();
        assert_eq!((a.in_flight(), a.last_start()), (2, 100), "the latest start is kept");
        drop(one);
        assert_eq!(a.in_flight(), 1);
        drop(two);
        assert_eq!(a.in_flight(), 0);
    }
}
