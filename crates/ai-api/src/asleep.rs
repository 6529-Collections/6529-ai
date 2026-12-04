//! Sessions asleep on this host, as the service keeps them: what each ran,
//! its internet policy and keys, and its record up to the sleep. The
//! backend keeps the memory, VM state and workspace beside a record of its
//! own; this one holds what the API needs to show the session and to wake
//! it, across restarts of the service.

use std::io;
use std::path::{Path, PathBuf};

use ai_egress::{ClientPolicy, RouteName};
use ai_host::{EgressCommitment, SessionId, SessionNet, SessionRecord, SessionSpec, SleepInfo};
use ai_types::Offer;
use serde::{Deserialize, Serialize};

use crate::offers::SleepPolicy;

/// A session asleep here, kept as `asleep/<id>.json` beside the
/// checkpoints folder until it wakes or ends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsleepSession {
    pub id: SessionId,
    pub offer: Offer,
    /// What it runs.
    pub spec: SessionSpec,
    /// Its addresses, which its guest holds in memory: its slot in the
    /// session range stays taken while it sleeps.
    pub net: SessionNet,
    pub policy: ClientPolicy,
    #[serde(default)]
    pub routes: Vec<RouteName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_key: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_limit_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sleep: Option<SleepPolicy>,
    /// Its record up to the sleep.
    pub record: SessionRecord,
    /// What the sleep wrote.
    pub info: SleepInfo,
    /// The head of its egress records when its access ended at the sleep.
    /// A wake opens access again under the same ID, and the records go on
    /// from this head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress: Option<EgressCommitment>,
    /// Why it sleeps, when the service put it to sleep of its own accord.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

fn record_path(dir: &Path, id: &SessionId) -> PathBuf {
    dir.join(format!("{id}.json"))
}

/// Writes the record through a new file renamed over the old, so a crash
/// leaves the old record or the new one.
pub fn save(dir: &Path, s: &AsleepSession) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = record_path(dir, &s.id);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(s).map_err(io::Error::other)?)?;
    std::fs::rename(&tmp, &path)
}

pub fn load(dir: &Path, id: &SessionId) -> Option<AsleepSession> {
    let path = record_path(dir, id);
    let bytes = std::fs::read(&path).ok()?;
    match serde_json::from_slice::<AsleepSession>(&bytes) {
        Ok(s) if s.id == *id => Some(s),
        // A volume that ignores case found the record of an ID that differs
        // from this one in case: that session's, not this one's.
        Ok(_) => None,
        Err(e) => {
            log::warn!("{} can't be read as a sleeping session's record: {e}", path.display());
            None
        }
    }
}

pub fn exists(dir: &Path, id: &SessionId) -> bool {
    record_path(dir, id).is_file()
}

/// Every sleeping session's record, longest asleep first.
pub fn list(dir: &Path) -> Vec<AsleepSession> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<AsleepSession> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = SessionId::new(name.strip_suffix(".json")?).ok()?;
            load(dir, &id)
        })
        .collect();
    out.sort_by(|a, b| (a.info.slept_ms, a.id.as_str()).cmp(&(b.info.slept_ms, b.id.as_str())));
    out
}

pub fn remove(dir: &Path, id: &SessionId) -> io::Result<()> {
    match std::fs::remove_file(record_path(dir, id)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
