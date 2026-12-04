//! Platform regressions in the Tor dependency tree.

use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use saturating_time::SaturatingTime;

/// Arti's tor-netdoc computes `valid_after.saturating_sub(delay)` for every
/// consensus. saturating-time 0.5.0 finds the earliest `SystemTime` by a
/// search that never ended on Windows (100 ns clock resolution), so Arti
/// could not parse a consensus there. The workspace patches it
/// (`crates/ai-net/vendor/saturating-time`); this test fails, instead of
/// hanging, if the patch is lost.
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

/// The same patch, seen from the lockfile: every build of this workspace
/// takes saturating-time from `crates/ai-net/vendor/`, so the lockfile's
/// entry for it has no registry source. A build without the patch hangs
/// Arti on Windows at 100% CPU while it parses the consensus.
#[test]
fn the_lockfile_takes_saturating_time_from_vendor() {
    let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock")).unwrap();
    let entry = lock
        .split("[[package]]")
        .find(|p| p.contains("name = \"saturating-time\""))
        .expect("saturating-time in Cargo.lock");
    assert!(!entry.contains("source = "), "saturating-time comes from a registry, not vendor/: {entry}");
}
