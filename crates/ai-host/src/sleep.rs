//! What every backend that sleeps keeps beside a sleeping session's files:
//! the record of its latest sleep, `sleep.json` in the session's folder.
//! The backend writes it, so the service, or the sandbox helper, finds the
//! session again after either starts anew.

use crate::backend::{SessionPaths, SleepRecord};

/// The sleep's record, beside its files.
pub fn record_path(paths: &SessionPaths) -> String {
    format!("{}/sleep.json", paths.dir)
}

/// The record of the session's latest sleep, if it has slept.
pub fn read_record(paths: &SessionPaths) -> Option<SleepRecord> {
    let bytes = std::fs::read(record_path(paths)).ok()?;
    match serde_json::from_slice::<SleepRecord>(&bytes) {
        Ok(r) if r.format == 1 => Some(r),
        Ok(r) => {
            log::warn!(
                "{} is a sleep record of format {}, which this build doesn't read",
                record_path(paths),
                r.format
            );
            None
        }
        Err(e) => {
            log::warn!("{} can't be read as a sleep's record: {e}", record_path(paths));
            None
        }
    }
}

/// Writes the record through a new file renamed over the old and flushed
/// to the disk, so a crash leaves one whole record, and a generation marked
/// woken stays marked.
pub fn write_record(paths: &SessionPaths, record: &SleepRecord) -> std::io::Result<()> {
    let path = record_path(paths);
    let tmp = format!("{path}.tmp");
    let body = serde_json::to_vec_pretty(record).map_err(std::io::Error::other)?;
    {
        let mut f = std::fs::File::create(&tmp)?;
        std::io::Write::write_all(&mut f, &body)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, &path)?;
    if let Ok(dir) = std::fs::File::open(&paths.dir) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// Whether the session's folder holds a sleep that hasn't woken: then
/// nothing but its own wake may touch the workspace, which the saved guest
/// holds half in memory.
pub fn sleeping(paths: &SessionPaths) -> bool {
    read_record(paths).is_some_and(|r| r.woken_ms.is_none())
}

/// Bytes of the disk a file, or a folder's files, hold: their blocks,
/// holes left out. Zero where the host can't tell.
pub fn allocated(path: &str) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
        if meta.is_dir() {
            let Ok(entries) = std::fs::read_dir(path) else { return 0 };
            return entries.flatten().map(|e| allocated(&e.path().to_string_lossy())).sum();
        }
        meta.blocks() * 512
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::SleepInfo;
    use crate::net::{SessionNet, SessionRange, DEFAULT_PROXY};

    #[test]
    fn a_record_reads_back_and_a_woken_one_isnt_sleeping() {
        let dir = std::env::temp_dir().join(format!("ai-host-sleep-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("s1")).unwrap();
        let spec = crate::fixtures::spec();
        let paths = SessionPaths::new(&dir.to_string_lossy(), &spec.id);
        std::fs::create_dir_all(&paths.dir).unwrap();
        assert!(!sleeping(&paths) && read_record(&paths).is_none());
        let mut r = SleepRecord {
            format: 1,
            backend: "firecracker".into(),
            spec,
            net: SessionNet::for_index(SessionRange::DEFAULT, 4, DEFAULT_PROXY),
            info: SleepInfo {
                generation: 1,
                slept_ms: 5,
                disk_bytes: 10,
                memory_bytes: 20,
                memory_kept_bytes: 5,
                took_ms: 1,
            },
            woken_ms: None,
            layout: 0,
        };
        write_record(&paths, &r).unwrap();
        assert!(sleeping(&paths));
        assert_eq!(read_record(&paths).unwrap(), r);
        r.woken_ms = Some(6);
        write_record(&paths, &r).unwrap();
        assert!(!sleeping(&paths));
        // A record of a format this build doesn't know is left alone.
        r.format = 2;
        write_record(&paths, &r).unwrap();
        assert!(read_record(&paths).is_none());
        std::fs::write(record_path(&paths), "not json").unwrap();
        assert!(read_record(&paths).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
