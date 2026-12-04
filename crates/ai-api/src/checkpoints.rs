//! Checkpoints beyond a session's own sandbox: a checkpoint encrypted and
//! added to IPFS when the IPFS offer runs here, a checkpoint fetched by its
//! CID, opened with its key and checked against the SHA-256 the caller
//! names, the record of which checkpoints here belong to requesters on the
//! network, and the records of suspended sessions.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ai_egress::ClientPolicy;
use ai_host::{Checkpoint, CheckpointRecord, HostError, SessionId, SessionRecord, SessionSpec};
use ai_storage::RpcError;
use ai_types::Offer;
use cid::Cid;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::checkpoint_cipher::{self, Opener};
use crate::offers::{HostFail, IpfsOffer};

/// How long adding one checkpoint to Kubo may take. Kubo reads the
/// encrypted file from this host's disk into its own repository, also on
/// this host, and answers once every block is stored.
const ADD_TIMEOUT: Duration = Duration::from_secs(3600);

/// How long a fetch waits for Kubo to find a CID's root, and then for each
/// next piece. The same wait as a pin's fetch of a root block.
const FETCH_WAIT: Duration = Duration::from_secs(120);

/// Where a checkpoint went beyond this host's checkpoints folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    /// Encrypted, and pinned in this host's Kubo under this CID.
    Ipfs(String),
    /// On this host only, for this reason.
    Local(String),
}

impl Kept {
    pub fn cid(&self) -> Option<String> {
        match self {
            Kept::Ipfs(cid) => Some(cid.clone()),
            Kept::Local(_) => None,
        }
    }

    pub fn reason(&self) -> Option<String> {
        match self {
            Kept::Ipfs(_) => None,
            Kept::Local(why) => Some(why.clone()),
        }
    }
}

/// Who a checkpoint's pin is for, in the pin list.
pub fn requester(id: &SessionId) -> String {
    format!("checkpoint of session {id}")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Encrypts a checkpoint's tar with `file_key` into a file in `scratch`,
/// adds that file to this host's Kubo with the CID settings of every add,
/// pins it for `requested_by` under the IPFS offer's storage limit, and
/// removes the encrypted file, of which Kubo keeps its own copy. Any
/// failure leaves the checkpoint on this host only, and says why.
pub async fn add_to_ipfs(
    ipfs: Option<&IpfsOffer>,
    cp: &Checkpoint,
    requested_by: &str,
    file_key: &[u8; 32],
    scratch: &Path,
) -> Kept {
    let Some(ipfs) = ipfs else { return Kept::Local("the IPFS offer is off".into()) };
    // Kubo would store the blocks before the pin found them too big.
    let size = checkpoint_cipher::sealed_len(cp.bytes);
    let free = ipfs.pinner.free_bytes();
    if size > free {
        return Kept::Local(format!(
            "the checkpoint is {size} bytes encrypted, and the IPFS offer's storage limit leaves {free} free"
        ));
    }
    if let Err(e) = tokio::fs::create_dir_all(scratch).await {
        return Kept::Local(format!("cannot make {}: {e}", scratch.display()));
    }
    let sealed = scratch.join(format!(".seal-{}", hex(&ai_store::random_bytes(8))));
    let (plain, out, key) = (cp.path.clone(), sealed.clone(), *file_key);
    let kept = match tokio::task::spawn_blocking(move || checkpoint_cipher::seal_file(&plain, &out, &key)).await {
        Ok(Ok(len)) => add_sealed(ipfs, &sealed, len, requested_by).await,
        Ok(Err(e)) => Kept::Local(format!("encrypting it failed: {e}")),
        Err(e) => Kept::Local(format!("encrypting it failed: {e}")),
    };
    let _ = tokio::fs::remove_file(&sealed).await;
    kept
}

async fn add_sealed(ipfs: &IpfsOffer, sealed: &Path, len: u64, requested_by: &str) -> Kept {
    let file = match tokio::fs::File::open(sealed).await {
        Ok(f) => f,
        Err(e) => return Kept::Local(format!("cannot read {}: {e}", sealed.display())),
    };
    // Added unpinned, so the pin below is the only one, and a pin it
    // refuses leaves nothing pinned. Kubo keeps no file name in the DAG of
    // a file added alone; the tar's SHA-256 isn't given in any case.
    let added = match ipfs.client.add_file("checkpoint", file, len, false, ADD_TIMEOUT).await {
        Ok(a) => a,
        Err(e) => return Kept::Local(format!("adding it to Kubo failed: {e}")),
    };
    match ipfs.pinner.pin(added.cid, requested_by).await {
        Ok(record) => Kept::Ipfs(record.cid.to_string()),
        Err(e) => Kept::Local(format!("pinning it failed: {e}")),
    }
}

fn ipfs_fail(cid: &Cid, e: RpcError) -> HostFail {
    match e {
        RpcError::Timeout => HostFail::Host(HostError::Timeout(format!(
            "fetching {cid} through IPFS: nothing arrived for {} s",
            FETCH_WAIT.as_secs()
        ))),
        other => HostFail::Ipfs(format!("fetching {cid} through IPFS: {other}")),
    }
}

fn io_fail(what: &Path, e: io::Error) -> HostFail {
    HostFail::Host(HostError::Io(io::Error::new(e.kind(), format!("{}: {e}", what.display()))))
}

/// Fetches the encrypted checkpoint at `cid` through this host's Kubo,
/// opens it with `file_key` as it arrives, and writes the tar into a new
/// file in `dir`, kept only if the tar's SHA-256 is `sha256`. The caller
/// moves the file into place. A tar that passes `max_bytes`, that doesn't
/// open, or whose hash differs, is deleted, and nothing is unpacked from
/// it.
pub async fn fetch(
    ipfs: &IpfsOffer,
    cid: &Cid,
    sha256: &str,
    file_key: &[u8; 32],
    max_bytes: u64,
    dir: &Path,
) -> Result<Checkpoint, HostFail> {
    tokio::fs::create_dir_all(dir).await.map_err(|e| io_fail(dir, e))?;
    let tmp = dir.join(format!(".fetch-{}.tar", hex(&ai_store::random_bytes(8))));
    match fetch_into(ipfs, cid, sha256, file_key, max_bytes, &tmp).await {
        Ok(bytes) => Ok(Checkpoint { sha256: sha256.to_string(), bytes, path: tmp }),
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            Err(e)
        }
    }
}

/// The tar as it is written, counted and hashed.
struct Unpacked {
    file: tokio::fs::File,
    hasher: Sha256,
    bytes: u64,
    max_bytes: u64,
}

impl Unpacked {
    async fn write(&mut self, plain: &[u8], tmp: &Path) -> Result<(), String> {
        self.bytes += plain.len() as u64;
        if self.bytes > self.max_bytes {
            return Err(format!("holds a tar of more than {} bytes, the most this restore takes", self.max_bytes));
        }
        self.hasher.update(plain);
        self.file.write_all(plain).await.map_err(|e| format!("can't be written to {}: {e}", tmp.display()))
    }
}

async fn fetch_into(
    ipfs: &IpfsOffer,
    cid: &Cid,
    sha256: &str,
    file_key: &[u8; 32],
    max_bytes: u64,
    tmp: &Path,
) -> Result<u64, HostFail> {
    let refused = |why: String| HostFail::Invalid(format!("the file at {cid} {why}; nothing was unpacked"));
    let client = ipfs.client.clone().with_timeout(FETCH_WAIT);
    let mut cat = client.cat(cid).await.map_err(|e| ipfs_fail(cid, e))?;
    let file = tokio::fs::File::create(tmp).await.map_err(|e| io_fail(tmp, e))?;
    let mut out = Unpacked { file, hasher: Sha256::new(), bytes: 0, max_bytes };
    let mut opener = Opener::new(file_key);
    let max_sealed = checkpoint_cipher::sealed_len(max_bytes);
    let mut sealed = 0u64;
    while let Some(chunk) = cat.chunk().await.map_err(|e| ipfs_fail(cid, e))? {
        sealed += chunk.len() as u64;
        if sealed > max_sealed {
            return Err(refused(format!("is more than {max_sealed} bytes, too large for a tar of {max_bytes}")));
        }
        let plain = opener.push(&chunk).map_err(|e| refused(format!("is refused: {e}")))?;
        out.write(&plain, tmp).await.map_err(refused)?;
    }
    let last = opener.finish().map_err(|e| refused(format!("is refused: {e}")))?;
    out.write(&last, tmp).await.map_err(refused)?;
    out.file.flush().await.map_err(|e| io_fail(tmp, e))?;
    out.file.sync_all().await.map_err(|e| io_fail(tmp, e))?;
    let got = hex(&out.hasher.finalize());
    if got != sha256 {
        return Err(refused(format!("opens to a tar with SHA-256 {got}, not {sha256}")));
    }
    Ok(out.bytes)
}

/// The checkpoints on this host that belong to requesters on the network
/// or to app keys: for each, the keys that open it, the requesters whose
/// limit it counts against, and the app keys whose sessions wrote or
/// fetched it. Kept as `checkpoints.json` beside the checkpoints folder,
/// and written whole through a new file at each change.
///
/// This computer's owner restores any checkpoint here, and one this file
/// doesn't name is the owner's alone. A requester restores a checkpoint
/// already on this host only when the key its start carries is one of the
/// checkpoint's keys. Otherwise the restore fetches it through IPFS and
/// opens it with that key, which then joins the checkpoint's keys. An app
/// key restores one that its own sessions wrote or fetched here.
#[derive(Debug, Default)]
pub struct Owners {
    path: Option<PathBuf>,
    /// The checkpoints folder. A checkpoint whose tar is gone from it, as
    /// when the provider deletes one by hand, counts against no one.
    dir: PathBuf,
    by_sha: BTreeMap<String, Owned>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Owned {
    bytes: u64,
    /// [`checkpoint_cipher::key_check`] of each key that opens it, `0x` hex.
    keys: Vec<String>,
    /// Each requester it counts against, as its sessions' records name it.
    requesters: Vec<String>,
    /// The ID of each app key whose session wrote or fetched it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    app_keys: Vec<i64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnersFile {
    format: u32,
    checkpoints: BTreeMap<String, Owned>,
}

impl Owners {
    /// The record in `path` of the checkpoints in `dir`, or an empty one
    /// when there is none. A file that can't be read leaves every
    /// checkpoint here its owner's alone, with a warning in the log:
    /// requesters then restore theirs through IPFS, and their limits start
    /// again from nothing.
    pub fn load(path: PathBuf, dir: PathBuf) -> Owners {
        let by_sha = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<OwnersFile>(&bytes) {
                Ok(f) if f.format == 1 => f.checkpoints,
                Ok(f) => {
                    log::warn!("{} has format {}, not this program's; it is set aside", path.display(), f.format);
                    BTreeMap::new()
                }
                Err(e) => {
                    log::warn!("{} can't be read, so it starts again: {e}", path.display());
                    BTreeMap::new()
                }
            },
            Err(_) => BTreeMap::new(),
        };
        Owners { path: Some(path), dir, by_sha }
    }

    /// Whether `file_key` opens the checkpoint `sha256` here.
    pub fn opens(&self, sha256: &str, file_key: &[u8; 32]) -> bool {
        let check = ai_keys::hex::encode0x(&checkpoint_cipher::key_check(file_key));
        self.by_sha.get(sha256).is_some_and(|o| o.keys.contains(&check))
    }

    /// The bytes of checkpoints here that count against `requester`.
    pub fn used_by(&self, requester: &str) -> u64 {
        self.by_sha
            .iter()
            .filter(|(sha, o)| o.requesters.iter().any(|r| r == requester) && self.on_disk(sha))
            .map(|(_, o)| o.bytes)
            .sum()
    }

    fn on_disk(&self, sha256: &str) -> bool {
        self.dir.join(format!("{sha256}.tar")).is_file()
    }

    /// Whether a requester on the network or an app key holds the
    /// checkpoint `sha256`.
    pub fn held_by_anyone(&self, sha256: &str) -> bool {
        self.by_sha
            .get(sha256)
            .is_some_and(|o| !o.requesters.is_empty() || !o.keys.is_empty() || !o.app_keys.is_empty())
    }

    /// Whether a session of the app key `key` wrote or fetched the
    /// checkpoint `sha256` here.
    pub fn held_by_app_key(&self, sha256: &str, key: i64) -> bool {
        self.by_sha.get(sha256).is_some_and(|o| o.app_keys.contains(&key))
    }

    /// Records that a session of the app key `key` wrote or fetched the
    /// checkpoint `sha256` of `bytes`, and writes the file.
    ///
    /// # Errors
    ///
    /// The file can't be written; the record then holds it in memory until
    /// the service stops.
    pub fn claim_for_app_key(&mut self, sha256: &str, bytes: u64, key: i64) -> io::Result<()> {
        let o = self.by_sha.entry(sha256.to_string()).or_default();
        if o.app_keys.contains(&key) {
            return Ok(());
        }
        o.bytes = bytes;
        o.app_keys.push(key);
        self.save()
    }

    /// Whether the checkpoint `sha256` counts against `requester` already.
    pub fn counts_for(&self, sha256: &str, requester: &str) -> bool {
        self.on_disk(sha256) && self.by_sha.get(sha256).is_some_and(|o| o.requesters.iter().any(|r| r == requester))
    }

    /// Records that `file_key` opens the checkpoint `sha256` of `bytes`,
    /// and that it counts against `requester`, and writes the file.
    ///
    /// # Errors
    ///
    /// The file can't be written; the record then holds it in memory until
    /// the service stops.
    pub fn claim(&mut self, sha256: &str, bytes: u64, file_key: &[u8; 32], requester: &str) -> io::Result<()> {
        let check = ai_keys::hex::encode0x(&checkpoint_cipher::key_check(file_key));
        let o = self.by_sha.entry(sha256.to_string()).or_default();
        o.bytes = bytes;
        if !o.keys.contains(&check) {
            o.keys.push(check);
        }
        if !o.requesters.iter().any(|r| r == requester) {
            o.requesters.push(requester.to_string());
        }
        self.save()
    }

    fn save(&self) -> io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let body = OwnersFile { format: 1, checkpoints: self.by_sha.clone() };
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&body).map_err(io::Error::other)?)?;
        std::fs::rename(&tmp, path)
    }
}

/// A session suspended on this host: what it ran, the checkpoint that
/// holds its workspace, and its record as it ended. It is kept as
/// `suspended/<id>.json` beside the checkpoints folder until the session
/// resumes here under its ID, or the record is forgotten.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SuspendedSession {
    pub id: SessionId,
    pub offer: Offer,
    /// What the session ran, with the image's path inside the images
    /// folder. A resume sends its kind, image, process and limits back,
    /// with `restoreFrom` naming the checkpoint.
    pub spec: SessionSpec,
    /// The internet policy it ran under.
    pub policy: ClientPolicy,
    /// Who it ran for, when another computer started it over the network.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub requester: Option<String>,
    /// The checkpoint taken at the suspend: its SHA-256, and its CID when
    /// it went to IPFS.
    pub checkpoint: CheckpointRecord,
    /// Unix milliseconds of the suspend.
    pub suspended_ms: u64,
    /// The session's record as it ended, with the head of its egress
    /// records.
    pub record: SessionRecord,
    /// The app key that started it, which alone of the keys reaches it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub app_key: Option<i64>,
    /// The credential routes it had, which a resume gives it again.
    #[serde(default)]
    pub routes: Vec<ai_egress::RouteName>,
    /// Its time limit, which a resume starts again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub time_limit_secs: Option<u64>,
    /// Why the service suspended it of its own accord, such as its time
    /// limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub reason: Option<String>,
}

fn record_path(dir: &Path, id: &SessionId) -> PathBuf {
    dir.join(format!("{id}.json"))
}

/// Writes the record through a new file renamed over the old, so a crash
/// leaves the old record or the new one.
pub fn save(dir: &Path, s: &SuspendedSession) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = record_path(dir, &s.id);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(s).map_err(io::Error::other)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

pub fn load(dir: &Path, id: &SessionId) -> Option<SuspendedSession> {
    let path = record_path(dir, id);
    let bytes = std::fs::read(&path).ok()?;
    match serde_json::from_slice::<SuspendedSession>(&bytes) {
        Ok(s) if s.id == *id => Some(s),
        // A volume that ignores case found the record of an ID that differs
        // from this one in case: that session's, not this one's.
        Ok(_) => None,
        Err(e) => {
            log::warn!("{} can't be read as a suspended session's record: {e}", path.display());
            None
        }
    }
}

pub fn exists(dir: &Path, id: &SessionId) -> bool {
    record_path(dir, id).is_file()
}

/// Every suspended session's record, oldest suspend first. A file that
/// can't be read is left out, with a warning in the log.
pub fn list(dir: &Path) -> Vec<SuspendedSession> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<SuspendedSession> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = SessionId::new(name.strip_suffix(".json")?).ok()?;
            load(dir, &id)
        })
        .collect();
    out.sort_by(|a, b| (a.suspended_ms, a.id.as_str()).cmp(&(b.suspended_ms, b.id.as_str())));
    out
}

/// Removes the record; the checkpoint stays, here and on IPFS.
pub fn remove(dir: &Path, id: &SessionId) -> io::Result<()> {
    std::fs::remove_file(record_path(dir, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_record_keys_and_limits_and_read_back() {
        let dir = std::env::temp_dir().join(format!("ai-api-owners-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("checkpoints.json");
        let tars = dir.join("checkpoints");
        let mut o = Owners::load(path.clone(), tars.clone());
        let (a, b) = ("aa".repeat(32), "bb".repeat(32));
        std::fs::create_dir_all(&tars).unwrap();
        for sha in [&a, &b] {
            std::fs::write(tars.join(format!("{sha}.tar")), b"tar").unwrap();
        }
        assert!(!o.opens(&a, &[1; 32]));
        o.claim(&a, 100, &[1; 32], "peer one").unwrap();
        o.claim(&b, 50, &[2; 32], "peer one").unwrap();
        o.claim(&a, 100, &[3; 32], "peer two").unwrap();
        let o = Owners::load(path.clone(), tars.clone());
        assert!(o.opens(&a, &[1; 32]) && o.opens(&a, &[3; 32]) && o.opens(&b, &[2; 32]));
        assert!(!o.opens(&b, &[1; 32]), "a key opens what it opened");
        assert_eq!((o.used_by("peer one"), o.used_by("peer two"), o.used_by("peer three")), (150, 100, 0));
        assert!(o.counts_for(&a, "peer two") && !o.counts_for(&b, "peer two"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&ai_keys::hex::encode(&[1u8; 32])), "only a check of each key is kept");
        // An app key's checkpoints are its own, and stay so after a restart.
        let mut o = o;
        assert!(!o.held_by_app_key(&b, 7));
        o.claim_for_app_key(&b, 50, 7).unwrap();
        let o = Owners::load(path.clone(), tars.clone());
        assert!(o.held_by_app_key(&b, 7) && !o.held_by_app_key(&b, 8) && !o.held_by_app_key(&a, 7));
        assert_eq!(o.used_by("peer one"), 150, "an app key's claim counts against no requester");
        // A tar deleted by hand counts against no one.
        std::fs::remove_file(tars.join(format!("{a}.tar"))).unwrap();
        assert_eq!((o.used_by("peer one"), o.used_by("peer two")), (50, 0));
        assert!(!o.counts_for(&a, "peer two"));
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(Owners::load(path, tars).used_by("peer one"), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
