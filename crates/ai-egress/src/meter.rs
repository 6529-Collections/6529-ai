//! Requests a minute and bytes a day, per client.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

const MINUTE: Duration = Duration::from_secs(60);
const DAY_MS: u64 = 86_400_000;

/// The UTC day number of a Unix time in milliseconds. Byte caps reset when
/// it changes, so every provider's day starts at the same moment.
pub fn utc_day(unix_ms: u64) -> u64 {
    unix_ms / DAY_MS
}

#[derive(Debug, Default)]
pub struct Meter {
    /// When each request in the last minute started. A sliding window,
    /// not a bucket, so a client can't burst twice its limit across a
    /// minute boundary.
    recent: VecDeque<Instant>,
    day: u64,
    used_today: u64,
}

impl Meter {
    /// Counts the request if it fits the limit; a refused request isn't
    /// counted, so a client that backs off recovers on schedule.
    pub fn admit_request(&mut self, per_minute: Option<u32>, now: Instant) -> bool {
        while let Some(&first) = self.recent.front() {
            if now.saturating_duration_since(first) >= MINUTE {
                self.recent.pop_front();
            } else {
                break;
            }
        }
        if let Some(limit) = per_minute {
            if self.recent.len() >= limit as usize {
                return false;
            }
        }
        self.recent.push_back(now);
        // Without a limit nothing reads the window; don't let it grow.
        if per_minute.is_none() {
            self.recent.clear();
        }
        true
    }

    /// Bytes still allowed today; `None` when there is no cap.
    pub fn bytes_left(&mut self, cap: Option<u64>, day: u64) -> Option<u64> {
        self.roll(day);
        cap.map(|c| c.saturating_sub(self.used_today))
    }

    /// Grants up to `want` bytes and counts what it grants.
    pub fn take_bytes(&mut self, want: u64, cap: Option<u64>, day: u64) -> u64 {
        self.roll(day);
        let granted = match cap {
            Some(c) => want.min(c.saturating_sub(self.used_today)),
            None => want,
        };
        self.used_today = self.used_today.saturating_add(granted);
        granted
    }

    pub fn used_today(&mut self, day: u64) -> u64 {
        self.roll(day);
        self.used_today
    }

    fn roll(&mut self, day: u64) {
        if day != self.day {
            self.day = day;
            self.used_today = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_slides() {
        let mut m = Meter::default();
        let t0 = Instant::now();
        assert!(m.admit_request(Some(2), t0));
        assert!(m.admit_request(Some(2), t0 + Duration::from_secs(30)));
        assert!(!m.admit_request(Some(2), t0 + Duration::from_secs(59)));
        // The first request leaves the window at 60 s, the second at 90 s.
        assert!(m.admit_request(Some(2), t0 + Duration::from_secs(60)));
        assert!(!m.admit_request(Some(2), t0 + Duration::from_secs(89)));
        assert!(m.admit_request(Some(2), t0 + Duration::from_secs(90)));
    }

    #[test]
    fn no_limit_admits_everything() {
        let mut m = Meter::default();
        let t0 = Instant::now();
        for _ in 0..10_000 {
            assert!(m.admit_request(None, t0));
        }
        assert!(m.recent.is_empty());
    }

    #[test]
    fn bytes_are_granted_up_to_the_cap_and_reset_each_day() {
        let mut m = Meter::default();
        assert_eq!(m.take_bytes(60, Some(100), 7), 60);
        assert_eq!(m.take_bytes(60, Some(100), 7), 40);
        assert_eq!(m.take_bytes(1, Some(100), 7), 0);
        assert_eq!(m.bytes_left(Some(100), 7), Some(0));
        assert_eq!(m.bytes_left(Some(100), 8), Some(100));
        assert_eq!(m.take_bytes(u64::MAX, None, 8), u64::MAX);
    }

    #[test]
    fn utc_days_split_at_midnight() {
        assert_eq!(utc_day(DAY_MS - 1), 0);
        assert_eq!(utc_day(DAY_MS), 1);
    }
}
