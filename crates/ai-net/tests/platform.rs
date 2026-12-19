//! Platform regressions in the Tor dependency tree.

use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use saturating_time::SaturatingTime;

/// Arti subtracts a delay from each consensus time. A previous release
/// of saturating-time never finished the search for the earliest
/// SystemTime on Windows, where the clock has 100 ns resolution.
#[test]
fn system_time_limits_are_found() {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let floor = SystemTime::UNIX_EPOCH.saturating_sub(Duration::from_secs(u64::MAX));
        let ceiling = SystemTime::UNIX_EPOCH.saturating_add(Duration::from_secs(u64::MAX));
        let valid_after = SystemTime::UNIX_EPOCH + Duration::from_secs(1_791_676_800);
        let start = valid_after.saturating_sub(Duration::from_secs(300));
        let _ = tx.send((floor, ceiling, valid_after, start));
    });
    let (floor, ceiling, valid_after, start) =
        rx.recv_timeout(Duration::from_secs(20)).expect("the SystemTime limit search did not finish");
    assert!(floor < SystemTime::UNIX_EPOCH);
    assert!(ceiling > valid_after);
    assert_eq!(valid_after.duration_since(start).unwrap(), Duration::from_secs(300));
    // The floor is the earliest representable time.
    assert!(floor.checked_sub(Duration::from_secs(1)).is_none());
}

/// Keep the regression test and Arti on the same upstream release.
#[test]
fn the_lockfile_has_one_fixed_saturating_time() {
    let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock")).unwrap();
    let mut matches = lock.split("[[package]]").filter(|p| p.contains("name = \"saturating-time\""));
    let entry = matches.next().expect("saturating-time in Cargo.lock");
    assert!(matches.next().is_none(), "multiple copies of saturating-time");
    assert!(entry.contains("version = \"0.6.0\""), "unexpected saturating-time version {entry}");
    assert!(entry.contains("source = \"registry+"), "expected a registry release {entry}");
}
