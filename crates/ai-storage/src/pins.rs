//! The pin list: each CID this node holds, its size, who asked for it and
//! since when, kept within the storage limit.
//!
//! Kubo knows what is pinned but not for whom, and its `StorageMax` only
//! starts garbage collection; it never refuses a pin. The list adds who
//! asked for each pin, and the limit.

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cid::Cid;
use serde::{Deserialize, Serialize};

use crate::dagpb;
use crate::proof::{bytes_match, DAG_PB, RAW, SHA2_256};
use crate::rpc::{KuboClient, RpcError};
use crate::text::cid_text;

/// One requester's pin of one CID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PinRecord {
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    #[serde(with = "cid_text")]
    pub cid: Cid,
    /// The DAG's size as Kubo measured it once pinned, each block once.
    pub bytes: u64,
    /// Whoever asked, as the caller names them; the API takes any name of 1
    /// to 256 characters.
    pub requested_by: String,
    /// When the pin was taken, in seconds since 1970.
    pub since_unix: u64,
}

/// Every pin, one record per CID and requester. Two requesters of one CID
/// share its blocks, so it counts once against the limit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinList {
    pins: Vec<PinRecord>,
}

impl PinList {
    pub fn records(&self) -> &[PinRecord] {
        &self.pins
    }

    pub fn get(&self, cid: &Cid, requested_by: &str) -> Option<&PinRecord> {
        self.pins.iter().find(|p| p.cid == *cid && p.requested_by == requested_by)
    }

    /// Whether anyone still wants `cid`.
    pub fn holds(&self, cid: &Cid) -> bool {
        self.pins.iter().any(|p| p.cid == *cid)
    }

    fn bytes_of(&self, cid: &Cid) -> Option<u64> {
        self.pins.iter().find(|p| p.cid == *cid).map(|p| p.bytes)
    }

    /// The distinct CIDs on the list.
    pub fn cids(&self) -> Vec<Cid> {
        let mut seen = HashSet::new();
        self.pins.iter().map(|p| p.cid).filter(|c| seen.insert(*c)).collect()
    }

    /// Bytes held for the list, each CID once. Blocks shared between two
    /// different CIDs count twice, so this errs high, the safe side for a
    /// limit.
    pub fn stored_bytes(&self) -> u64 {
        let mut seen = HashSet::new();
        self.pins.iter().filter(|p| seen.insert(p.cid)).map(|p| p.bytes).sum()
    }

    /// Reads a list saved by [`PinList::save`]; no file is an empty list.
    pub fn load(path: &Path) -> std::io::Result<PinList> {
        match Self::read_existing(path) {
            Ok(list) => Ok(list),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PinList::default()),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn read_existing(path: &Path) -> std::io::Result<Self> {
        serde_json::from_slice(&std::fs::read(path)?).map_err(std::io::Error::other)
    }

    /// Writes the list as JSON, replacing the old file in one rename so a
    /// crash leaves either the old list or the new one.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinError {
    /// The pin would take the node past its storage limit.
    OverLimit {
        needed: u64,
        free: u64,
    },
    /// A pin or unpin of this CID is already under way.
    Busy(Cid),
    /// Not a UnixFS DAG of raw and dag-pb blocks hashed with SHA2-256,
    /// which the proof of holding could not walk.
    Unsupported(String),
    Rpc(RpcError),
    Save(String),
    /// A new limit below the bytes the pins hold now.
    BelowStored {
        limit: u64,
        held: u64,
    },
}

impl fmt::Display for PinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PinError::OverLimit { needed, free } => {
                write!(f, "the pin needs {}, and only {} is free under the storage limit", size(*needed), size(*free))
            }
            PinError::Busy(cid) => write!(f, "{cid} is being pinned or unpinned already"),
            PinError::Unsupported(what) => write!(f, "cannot pin: {what}"),
            PinError::Rpc(e) => e.fmt(f),
            PinError::Save(e) => write!(f, "saving the pin list: {e}"),
            PinError::BelowStored { limit, held } => write!(
                f,
                "the pins take {}, more than a limit of {}; remove pins first, or choose a limit of at least {}",
                gb_up(*held),
                gb_up(*limit),
                gb_up(*held)
            ),
        }
    }
}

impl std::error::Error for PinError {}

/// A size for a person: "1.25 GB", "25.3 MB" or "300 bytes".
fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1_000_000_000 => format!("{:.2} GB", b as f64 / 1e9),
        b if b >= 1_000_000 => format!("{:.1} MB", b as f64 / 1e6),
        b => format!("{b} bytes"),
    }
}

/// Bytes in GB of 10^9 bytes, rounded up to two decimals, so a limit of
/// what it says is never below what it names: "0.67 GB".
fn gb_up(bytes: u64) -> String {
    format!("{:.2} GB", (bytes as f64 / 1e7).ceil() / 100.0)
}

impl From<RpcError> for PinError {
    fn from(e: RpcError) -> Self {
        PinError::Rpc(e)
    }
}

/// How the list and Kubo's pins differ.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PinDrift {
    /// On the list but not pinned in Kubo: lost, to pin again or report.
    pub missing: Vec<Cid>,
    /// Pinned in Kubo but on nobody's list: the operator's own pins, or
    /// pins whose removal failed.
    pub unlisted: Vec<Cid>,
}

/// Pins and unpins through Kubo, keeping the list and the limit.
#[derive(Debug)]
pub struct Pinner {
    client: KuboClient,
    /// The storage limit, which the person may change while Kubo runs.
    limit: AtomicU64,
    path: Option<PathBuf>,
    fetch_timeout: Duration,
    pin_timeout: Duration,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    list: PinList,
    /// Bytes promised to pins still being fetched, so two pins at once
    /// cannot both fit in the same free space.
    reserved: u64,
    busy: HashSet<Cid>,
}

/// A CID being worked on and the bytes reserved for it, given back when
/// the work ends, however it ends.
struct Claim<'a> {
    pinner: &'a Pinner,
    cid: Cid,
    reserved: u64,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        let mut s = self.pinner.lock();
        s.busy.remove(&self.cid);
        s.reserved -= self.reserved;
    }
}

impl Pinner {
    /// A pinner for the node behind `client`, keeping at most `limit`
    /// bytes, with its list saved at `path` if given.
    pub fn open(client: KuboClient, limit: u64, path: Option<PathBuf>) -> std::io::Result<Pinner> {
        let list = match &path {
            Some(p) => PinList::load(p)?,
            None => PinList::default(),
        };
        Ok(Pinner {
            client,
            limit: AtomicU64::new(limit),
            path,
            fetch_timeout: Duration::from_secs(120),
            pin_timeout: Duration::from_secs(24 * 3600),
            state: Mutex::new(State { list, ..State::default() }),
        })
    }

    /// How long fetching a root may take, and how long a whole pin may.
    pub fn with_timeouts(mut self, fetch: Duration, pin: Duration) -> Self {
        self.fetch_timeout = fetch;
        self.pin_timeout = pin;
        self
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // The state stays consistent between statements, so a panic in
        // another thread leaves nothing half-done to guard against.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn list(&self) -> PinList {
        self.lock().list.clone()
    }

    pub fn limit(&self) -> u64 {
        self.limit.load(Ordering::Relaxed)
    }

    /// Sets a new storage limit for the pins from now on. A limit below
    /// what the pins hold, with the pins under way, is refused with
    /// [`PinError::BelowStored`]: nothing is unpinned to make room.
    pub fn set_limit(&self, limit: u64) -> Result<(), PinError> {
        let s = self.lock();
        let held = s.list.stored_bytes() + s.reserved;
        if limit < held {
            return Err(PinError::BelowStored { limit, held });
        }
        self.limit.store(limit, Ordering::Relaxed);
        Ok(())
    }

    /// Bytes still free under the limit, counting pins under way.
    pub fn free_bytes(&self) -> u64 {
        let s = self.lock();
        self.limit().saturating_sub(s.list.stored_bytes() + s.reserved)
    }

    fn save(&self, list: &PinList) -> Result<(), PinError> {
        match &self.path {
            Some(p) => list.save(p).map_err(|e| PinError::Save(e.to_string())),
            None => Ok(()),
        }
    }

    /// Pins `cid` for `requested_by`.
    ///
    /// The size is checked twice: first from the root block, whose links
    /// declare the sizes below them, so an oversized pin is refused before
    /// anything is fetched; then as Kubo measured it once pinned, because
    /// the declared sizes are whatever the DAG's creator wrote. A pin that
    /// passes the limit on either count is refused and, if this call pinned
    /// it, unpinned.
    pub async fn pin(&self, cid: Cid, requested_by: &str) -> Result<PinRecord, PinError> {
        let mut claim = {
            let mut s = self.lock();
            if let Some(r) = s.list.get(&cid, requested_by) {
                return Ok(r.clone());
            }
            if s.busy.contains(&cid) {
                return Err(PinError::Busy(cid));
            }
            if let Some(bytes) = s.list.bytes_of(&cid) {
                // Already held for someone else: no new bytes.
                let record = PinRecord { cid, bytes, requested_by: requested_by.into(), since_unix: now_unix() };
                s.list.pins.push(record.clone());
                self.save(&s.list)?;
                return Ok(record);
            }
            s.busy.insert(cid);
            Claim { pinner: self, cid, reserved: 0 }
        };

        let declared = self.declared_size(&cid).await?;
        {
            let mut s = self.lock();
            let free = self.limit().saturating_sub(s.list.stored_bytes() + s.reserved);
            if declared > free {
                return Err(PinError::OverLimit { needed: declared, free });
            }
            s.reserved += declared;
            claim.reserved = declared;
        }

        let pinned_before = self.client.is_pinned(&cid).await?;
        self.client.pin_add(&cid, self.pin_timeout).await?;
        let actual = match self.client.dag_size(&cid, true).await {
            Ok(size) => size.bytes,
            Err(e) => {
                self.undo(&cid, pinned_before).await;
                return Err(e.into());
            }
        };

        let free = {
            let mut s = self.lock();
            let others = s.list.stored_bytes() + s.reserved - claim.reserved;
            let free = self.limit().saturating_sub(others);
            if actual <= free {
                let record =
                    PinRecord { cid, bytes: actual, requested_by: requested_by.into(), since_unix: now_unix() };
                s.list.pins.push(record.clone());
                self.save(&s.list)?;
                return Ok(record);
            }
            free
        };
        self.undo(&cid, pinned_before).await;
        Err(PinError::OverLimit { needed: actual, free })
    }

    /// Leaves Kubo as it was before a refused pin. A failure here leaves
    /// the CID pinned but off the list, where [`Pinner::drift`] finds it.
    async fn undo(&self, cid: &Cid, pinned_before: bool) {
        if !pinned_before {
            let _ = self.client.pin_rm(cid).await;
        }
    }

    /// The size the root block declares: its own bytes and its links'
    /// sizes. Fetching only the root keeps a refusal cheap.
    async fn declared_size(&self, cid: &Cid) -> Result<u64, PinError> {
        if cid.hash().code() != SHA2_256 {
            return Err(PinError::Unsupported(format!("{cid} is not hashed with SHA2-256")));
        }
        if cid.codec() != RAW && cid.codec() != DAG_PB {
            return Err(PinError::Unsupported(format!("{cid} is not a raw or dag-pb block")));
        }
        let fetcher = self.client.clone().with_timeout(self.fetch_timeout);
        let root = fetcher.block_get(cid, false).await?;
        if !bytes_match(cid, &root) {
            return Err(PinError::Rpc(RpcError::Decode(format!("Kubo returned bytes that are not {cid}"))));
        }
        if cid.codec() == RAW {
            return Ok(root.len() as u64);
        }
        let node = dagpb::decode(&root).map_err(|e| PinError::Unsupported(e.to_string()))?;
        Ok(node.links.iter().fold(root.len() as u64, |sum, l| sum.saturating_add(l.tsize.unwrap_or(0))))
    }

    /// Drops `requested_by`'s pin of `cid`. Kubo unpins the CID when nobody
    /// else wants it; garbage collection then frees the space. Returns the
    /// record removed, or `None` if there was none. When Kubo's unpin
    /// fails, the record goes back on the list, since Kubo can still pin
    /// the CID, and the next unpin tries again.
    pub async fn unpin(&self, cid: &Cid, requested_by: &str) -> Result<Option<PinRecord>, PinError> {
        let (removed, _claim) = {
            let mut s = self.lock();
            if s.busy.contains(cid) {
                return Err(PinError::Busy(*cid));
            }
            let Some(pos) = s.list.pins.iter().position(|p| p.cid == *cid && p.requested_by == requested_by) else {
                return Ok(None);
            };
            let removed = s.list.pins.remove(pos);
            self.save(&s.list)?;
            if s.list.holds(cid) {
                return Ok(Some(removed));
            }
            s.busy.insert(*cid);
            (removed, Claim { pinner: self, cid: *cid, reserved: 0 })
        };
        match self.client.pin_rm(cid).await {
            Ok(()) => Ok(Some(removed)),
            Err(e) if e.is_not_pinned() => Ok(Some(removed)),
            Err(e) => {
                let mut s = self.lock();
                s.list.pins.push(removed);
                // The list in memory names it either way, and the next
                // save writes it; Kubo's error says more than a failed save.
                let _ = self.save(&s.list);
                Err(e.into())
            }
        }
    }

    /// Startup must see the same complete list in memory and on disk.
    pub fn check_saved_list(&self) -> Result<(), PinError> {
        if let Some(path) = &self.path {
            let s = self.lock();
            let saved = PinList::read_existing(path).map_err(|e| PinError::Save(e.to_string()))?;
            if saved != s.list {
                return Err(PinError::Save(
                    "the saved IPFS pin list changed. Check db/pins.json before restarting 6529 AI to reload it."
                        .into(),
                ));
            }
        }
        Ok(())
    }

    /// Drops a pin missing from the list in a Kubo repo this service owns.
    /// A pin or unpin may have started since the call to [`Pinner::drift`].
    pub async fn unpin_unlisted(&self, cid: &Cid) -> Result<(), PinError> {
        if cid.to_string() == crate::rpc::INITIAL_DIR {
            return Ok(());
        }
        let _claim = {
            let mut s = self.lock();
            if s.list.holds(cid) || !s.busy.insert(*cid) {
                return Ok(());
            }
            Claim { pinner: self, cid: *cid, reserved: 0 }
        };
        match self.client.pin_rm(cid).await {
            Ok(()) => Ok(()),
            Err(e) if e.is_not_pinned() => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Compares the list with what Kubo pins.
    pub async fn drift(&self) -> Result<PinDrift, PinError> {
        let pinned: HashSet<Cid> = self.client.pin_ls().await?.into_iter().collect();
        let listed: HashSet<Cid> = self.lock().list.cids().into_iter().collect();
        let mut missing: Vec<Cid> = listed.difference(&pinned).copied().collect();
        let initial = crate::rpc::INITIAL_DIR.parse::<Cid>().expect("Kubo's empty directory CID");
        let mut unlisted: Vec<Cid> = pinned.difference(&listed).copied().filter(|cid| *cid != initial).collect();
        missing.sort();
        unlisted.sort();
        Ok(PinDrift { missing, unlisted })
    }
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dagpb::{PbLink, PbNode};
    use crate::fake_kubo::{FakeKubo, TempDir};
    use crate::proof::cid_for;

    /// A file whose root declares `declared` bytes per leaf, whatever the
    /// leaves really hold.
    fn file(fake: &FakeKubo, chunks: &[&[u8]], declared: u64) -> (Cid, u64) {
        let leaves: Vec<Cid> = chunks.iter().map(|c| fake.put_raw(c)).collect();
        let links = leaves.iter().map(|cid| PbLink { cid: *cid, name: None, tsize: Some(declared) }).collect();
        let node = PbNode { links, data: Some(vec![8, 2]) };
        let root_len = dagpb::encode(&node).len() as u64;
        let actual = root_len + chunks.iter().map(|c| c.len() as u64).sum::<u64>();
        (fake.put_node(&node), actual)
    }

    #[tokio::test]
    async fn a_pin_records_size_requester_and_time_and_is_shared() {
        let fake = FakeKubo::start().await;
        let (cid, actual) = file(&fake, &[b"aaaa", b"bbbb"], 4);
        let pinner = Pinner::open(fake.client(), 10_000, None).unwrap();

        let rec = pinner.pin(cid, "agent-1").await.unwrap();
        assert_eq!((rec.cid, rec.bytes, rec.requested_by.as_str()), (cid, actual, "agent-1"));
        assert!(rec.since_unix > 1_700_000_000);
        assert!(fake.is_pinned(&cid));
        assert_eq!(pinner.pin(cid, "agent-1").await.unwrap(), rec);

        let second = pinner.pin(cid, "agent-2").await.unwrap();
        assert_eq!(second.bytes, actual);
        assert_eq!(pinner.list().records().len(), 2);
        assert_eq!(pinner.list().stored_bytes(), actual);
        assert_eq!(pinner.free_bytes(), 10_000 - actual);
    }

    #[tokio::test]
    async fn a_pin_declaring_too_much_is_refused_before_fetching() {
        let fake = FakeKubo::start().await;
        let (cid, _) = file(&fake, &[b"aaaa", b"bbbb"], 5_000);
        let pinner = Pinner::open(fake.client(), 8_000, None).unwrap();
        let e = pinner.pin(cid, "agent-1").await.unwrap_err();
        assert!(matches!(e, PinError::OverLimit { free: 8_000, .. }), "{e}");
        assert!(!fake.requests().iter().any(|r| r.path == "/api/v0/pin/add"));
        assert!(!fake.is_pinned(&cid));
        assert_eq!(pinner.free_bytes(), 8_000);
    }

    #[tokio::test]
    async fn a_pin_that_understates_its_size_is_undone() {
        let fake = FakeKubo::start().await;
        let big = vec![7u8; 600];
        let (cid, actual) = file(&fake, &[&big, b"x"], 0);
        let pinner = Pinner::open(fake.client(), 500, None).unwrap();
        let e = pinner.pin(cid, "agent-1").await.unwrap_err();
        assert_eq!(e, PinError::OverLimit { needed: actual, free: 500 });
        assert!(!fake.is_pinned(&cid), "the refused pin stays pinned");
        assert!(pinner.list().records().is_empty());
        assert_eq!(pinner.free_bytes(), 500);
    }

    #[tokio::test]
    async fn the_operators_own_pin_survives_a_refusal() {
        let fake = FakeKubo::start().await;
        let (cid, _) = file(&fake, &[&[1u8; 600]], 0);
        fake.client().pin_add(&cid, Duration::from_secs(5)).await.unwrap();
        let pinner = Pinner::open(fake.client(), 500, None).unwrap();
        assert!(matches!(pinner.pin(cid, "agent-1").await, Err(PinError::OverLimit { .. })));
        assert!(fake.is_pinned(&cid));
    }

    #[tokio::test]
    async fn the_last_requester_to_leave_unpins() {
        let fake = FakeKubo::start().await;
        let (cid, _) = file(&fake, &[b"aaaa"], 4);
        let pinner = Pinner::open(fake.client(), 10_000, None).unwrap();
        pinner.pin(cid, "agent-1").await.unwrap();
        pinner.pin(cid, "agent-2").await.unwrap();

        assert!(pinner.unpin(&cid, "agent-1").await.unwrap().is_some());
        assert!(fake.is_pinned(&cid));
        assert!(pinner.unpin(&cid, "agent-1").await.unwrap().is_none());
        assert!(pinner.unpin(&cid, "agent-2").await.unwrap().is_some());
        assert!(!fake.is_pinned(&cid));
        assert_eq!(pinner.free_bytes(), 10_000);
    }

    #[tokio::test]
    async fn an_unpin_kubo_fails_stays_on_the_list_for_the_next_one() {
        let fake = FakeKubo::start().await;
        let (cid, _) = file(&fake, &[b"aaaa"], 4);
        let pinner = Pinner::open(fake.client().with_timeout(Duration::from_secs(1)), 10_000, None).unwrap();
        pinner.pin(cid, "model a").await.unwrap();

        // Kubo doesn't answer: its pin stays, and so does the record.
        fake.set_hang(true);
        assert!(pinner.unpin(&cid, "model a").await.is_err());
        assert!(fake.is_pinned(&cid));
        assert_eq!(pinner.list().records().len(), 1);

        // Once Kubo answers, the next unpin drops both.
        fake.set_hang(false);
        assert!(pinner.unpin(&cid, "model a").await.unwrap().is_some());
        assert!(!fake.is_pinned(&cid));
        assert!(pinner.list().records().is_empty());
    }

    #[tokio::test]
    async fn the_limit_changes_but_never_below_what_the_pins_hold() {
        let fake = FakeKubo::start().await;
        let (cid, actual) = file(&fake, &[b"aaaa", b"bbbb"], 4);
        let pinner = Pinner::open(fake.client(), 10_000, None).unwrap();
        pinner.pin(cid, "model a").await.unwrap();
        let e = pinner.set_limit(actual - 1).unwrap_err();
        assert_eq!(e, PinError::BelowStored { limit: actual - 1, held: actual });
        assert!(e.to_string().contains("remove pins first"), "{e}");
        assert_eq!(
            PinError::OverLimit { needed: 25_294_133, free: 10_381_734 }.to_string(),
            "the pin needs 25.3 MB, and only 10.4 MB is free under the storage limit"
        );
        assert_eq!(
            PinError::BelowStored { limit: 500_000_000, held: 664_916_337 }.to_string(),
            "the pins take 0.67 GB, more than a limit of 0.50 GB; remove pins first, or choose a limit of at least \
             0.67 GB"
        );
        assert_eq!(pinner.limit(), 10_000, "a refused limit changes nothing");
        pinner.set_limit(actual).unwrap();
        assert_eq!((pinner.limit(), pinner.free_bytes()), (actual, 0));
        // The next pin meets the new limit.
        let (other, _) = file(&fake, &[b"cccc"], 4);
        assert!(matches!(pinner.pin(other, "model b").await, Err(PinError::OverLimit { free: 0, .. })));
        pinner.set_limit(1_000_000).unwrap();
        pinner.pin(other, "model b").await.unwrap();
    }

    #[tokio::test]
    async fn the_list_survives_a_restart() {
        let fake = FakeKubo::start().await;
        let dir = TempDir::new("pins");
        let path = dir.path().join("pins.json");
        let (cid, _) = file(&fake, &[b"aaaa"], 4);
        let first = Pinner::open(fake.client(), 10_000, Some(path.clone())).unwrap();
        let rec = first.pin(cid, "agent-1").await.unwrap();
        drop(first);
        let second = Pinner::open(fake.client(), 10_000, Some(path.clone())).unwrap();
        assert_eq!(second.list().records(), &[rec]);
        second.check_saved_list().unwrap();
        PinList::default().save(&path).unwrap();
        assert!(second.check_saved_list().is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(second.check_saved_list().is_err());
        assert_eq!(PinList::load(&dir.path().join("none.json")).unwrap(), PinList::default());
    }

    #[tokio::test]
    async fn only_unixfs_dags_are_pinned() {
        let fake = FakeKubo::start().await;
        let pinner = Pinner::open(fake.client(), 10_000, None).unwrap();
        let cbor = cid_for(0x71, b"\xa0");
        assert!(matches!(pinner.pin(cbor, "agent-1").await, Err(PinError::Unsupported(_))));
    }

    #[tokio::test]
    async fn a_cid_under_way_is_busy() {
        let fake = FakeKubo::start().await;
        let pinner = Pinner::open(fake.client(), 10_000, None).unwrap();
        let cid = fake.put_raw(b"aaaa");
        pinner.lock().busy.insert(cid);
        assert_eq!(pinner.pin(cid, "agent-1").await, Err(PinError::Busy(cid)));
    }

    #[tokio::test]
    async fn cleanup_skips_a_cid_claimed_or_listed_since_the_check() {
        let fake = FakeKubo::start().await;
        let cid = fake.put_raw(b"claimed");
        let pinner = Pinner::open(fake.client(), 10_000, None).unwrap();
        fake.client().pin_add(&cid, Duration::from_secs(5)).await.unwrap();
        assert_eq!(pinner.drift().await.unwrap().unlisted, [cid]);

        pinner.lock().busy.insert(cid);
        pinner.unpin_unlisted(&cid).await.unwrap();
        assert!(fake.client().is_pinned(&cid).await.unwrap());
        assert!(pinner.lock().busy.remove(&cid));

        pinner.pin(cid, "model chat").await.unwrap();
        pinner.unpin_unlisted(&cid).await.unwrap();
        assert!(fake.client().is_pinned(&cid).await.unwrap());
    }

    #[tokio::test]
    async fn drift_finds_lost_and_unlisted_pins() {
        let fake = FakeKubo::start().await;
        let (listed, _) = file(&fake, &[b"aaaa"], 4);
        let own = fake.put_raw(b"the operator's");
        let pinner = Pinner::open(fake.client(), 10_000, None).unwrap();
        pinner.pin(listed, "agent-1").await.unwrap();
        fake.client().pin_add(&own, Duration::from_secs(5)).await.unwrap();
        assert_eq!(pinner.drift().await.unwrap(), PinDrift { missing: vec![], unlisted: vec![own] });

        fake.client().pin_rm(&listed).await.unwrap();
        assert_eq!(pinner.drift().await.unwrap(), PinDrift { missing: vec![listed], unlisted: vec![own] });
    }
}
