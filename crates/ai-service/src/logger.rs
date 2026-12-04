//! Log lines on stderr with a UTC timestamp, so systemd's journal, a
//! terminal or a file all read the same.

use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

use log::{LevelFilter, Log, Metadata, Record};

struct StderrLogger;

static LOGGER: StderrLogger = StderrLogger;

impl Log for StderrLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!("{} {:<5} {}\n", timestamp(SystemTime::now()), record.level(), record.args());
        // One write per line keeps lines whole when several threads log.
        let _ = std::io::stderr().lock().write_all(line.as_bytes());
    }

    fn flush(&self) {}
}

/// Starts logging at the level in `AI_6529_LOG` (error, warn, info, debug,
/// trace), info by default.
pub fn init() {
    let level =
        std::env::var("AI_6529_LOG").ok().and_then(|v| v.parse::<LevelFilter>().ok()).unwrap_or(LevelFilter::Info);
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(level);
    }
}

/// "2026-11-12T23:14:05.123Z".
pub fn timestamp(t: SystemTime) -> String {
    let d = t.duration_since(UNIX_EPOCH).unwrap_or_default();
    let text = ai_store::utc_text(d.as_secs() as i64);
    format!("{}.{:03}Z", text.replacen(' ', "T", 1), d.subsec_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn timestamps_are_iso_8601_utc_with_milliseconds() {
        let t = UNIX_EPOCH + Duration::from_millis(1_800_000_000_042);
        assert_eq!(timestamp(t), "2027-01-15T08:00:00.042Z");
    }
}
