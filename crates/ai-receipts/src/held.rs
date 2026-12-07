//! A requester's held receipts: each signed receipt this computer accepted
//! from a provider, and what checking it against the provider's hourly leaf
//! found.
//!
//! After a receipt's hour ends, the requester asks the provider for the
//! receipt's path to the leaf its key signed for that hour, and checks it
//! ([`crate::hours::Inclusion::check`]). Without the chain, the signed leaf
//! is the provider's own commitment, and nothing anchors it. What the
//! requester records:
//! - `included`: the path checks;
//! - `missing`: the provider signed a leaf for the hour and says the
//!   receipt isn't under it. The receipt and the leaf, both signed by the
//!   key, are kept as evidence;
//! - `conflict`: the key signed two different leaves for one hour, which is
//!   equivocation. Both leaves are kept;
//! - `refused`: the provider gave a path that doesn't check;
//! - `expired`: no answer by [`GIVE_UP_MS`] after the hour's end;
//! - `held`: not checked yet.
//!
//! A receipt that came with the serving key's ML-DSA-65 signature
//! ([`crate::pq`]) keeps it, and the store keeps the binding of each
//! serving key's ML-DSA key the first time it checks one. A later binding
//! of another ML-DSA key to the same serving key is refused: one serving
//! key has one ML-DSA key. Bindings stay when their receipts go, up to
//! [`MAX_BINDINGS`]: the one a receipt used longest ago goes first, and
//! one whose serving key has receipts held here goes last.
//!
//! The file is `held.jsonl`: one line per receipt taken, one per check and
//! one per binding, replayed when the store opens. Receipts older than the store's keep are
//! dropped then, and at most [`MAX_HELD`] are kept.

use std::collections::{BTreeMap, HashMap};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use ai_keys::B32;
use serde::{Deserialize, Serialize};

use crate::hours::Inclusion;
use crate::pq::{Binding, BindingWire};
use crate::typed::{SignedLeaf, SignedReceipt, Wire, HOUR_MS};

/// A receipt's path is asked for this long after its hour ends: the
/// provider signs its leaf within the first minutes of the next hour.
pub const CHECK_AFTER_MS: u64 = 10 * 60_000;
/// After an answer that didn't come, the next try waits this long. The
/// time of a try that got no answer is kept in memory only, so after a
/// restart each held receipt is tried again at once.
pub const RETRY_MS: u64 = 15 * 60_000;
/// No path by this long after the hour's end: `expired`.
pub const GIVE_UP_MS: u64 = 48 * HOUR_MS;
/// The most receipts held; the oldest go first.
pub const MAX_HELD: usize = 100_000;
/// The most serving keys whose ML-DSA key's binding the store keeps; the
/// one a receipt used longest ago goes first, those of serving keys with
/// receipts held here last.
pub const MAX_BINDINGS: usize = 4_096;

/// What checking a receipt found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Held,
    Included,
    Missing,
    Conflict,
    Refused,
    Expired,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Held => "held",
            Status::Included => "included",
            Status::Missing => "missing",
            Status::Conflict => "conflict",
            Status::Refused => "refused",
            Status::Expired => "expired",
        }
    }
}

/// A receipt this computer holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldReceipt {
    pub digest: B32,
    pub receipt: SignedReceipt,
    /// The serving key that signed it.
    pub key: [u8; 32],
    /// The provider's peer ID.
    pub peer: String,
    pub received_ms: u64,
    pub status: Status,
    /// Why, in words, for any status but `held` and `included`.
    pub note: String,
    /// When it was last checked, or 0.
    pub checked_ms: u64,
    /// The leaf the provider answered with, signed by `key`: for
    /// `conflict`, the second leaf, beside the first in another receipt's
    /// record.
    pub leaf: Option<SignedLeaf>,
    /// The serving key's ML-DSA-65 signature over the receipt, when it came
    /// with one; None for a receipt signed with Ed25519 alone.
    pub pq: Option<HeldPq>,
}

/// A receipt's ML-DSA-65 signature, and the ID of the key that made it,
/// whose binding the store keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldPq {
    pub key_id: B32,
    pub sig: Vec<u8>,
}

/// A held receipt's ML-DSA signature in the file.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PqLine {
    key: String,
    sig: String,
}

impl PqLine {
    fn of(p: &HeldPq) -> PqLine {
        PqLine { key: hex(&p.key_id), sig: crate::pq::b64(&p.sig) }
    }

    fn read(&self) -> Option<HeldPq> {
        Some(HeldPq {
            key_id: ai_keys::hex::decode_fixed::<32>(&self.key).ok()?,
            sig: crate::pq::unb64(&self.sig, crate::pq::SIGNATURE_BYTES).ok()?,
        })
    }
}

/// What asking the provider for a receipt's path gave.
#[derive(Clone, Debug)]
pub enum Answer {
    /// A path.
    Path(Inclusion),
    /// The provider's leaf for the hour, which it says doesn't hold the
    /// receipt.
    Unknown(SignedLeaf),
    /// The leaf isn't signed yet.
    NotYet,
    /// No answer, or one that can't be read; tried again later.
    NoAnswer(String),
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum Line {
    /// A receipt taken.
    #[serde(rename = "r")]
    Taken {
        digest: String,
        key: String,
        peer: String,
        at: u64,
        receipt: Wire,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pq: Option<PqLine>,
    },
    /// A check's result.
    #[serde(rename = "s")]
    Checked {
        digest: String,
        status: Status,
        at: u64,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        note: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leaf: Option<Wire>,
    },
    /// A serving key's ML-DSA key, its binding checked, and when a receipt
    /// last used it.
    #[serde(rename = "k")]
    Bound {
        key: String,
        binding: BindingWire,
        #[serde(default)]
        at: u64,
    },
}

#[derive(Default)]
struct State {
    by_digest: BTreeMap<B32, HeldReceipt>,
    /// The first leaf seen for each key, key place and hour: the one a
    /// later leaf must equal. A key at two places of its account's
    /// authorization holds two positions, as the chain's equivocation rule
    /// counts them.
    leaves: HashMap<([u8; 32], u16, u32), SignedLeaf>,
    /// The binding of each serving key's ML-DSA key, and when a receipt
    /// last used it: in memory, and in the file as of its last rewrite.
    bindings: HashMap<[u8; 32], (Binding, u64)>,
}

/// The store.
pub struct Held {
    file: Option<PathBuf>,
    network_id: B32,
    st: Mutex<State>,
    /// Lines in the file, as this store wrote or read them.
    lines: std::sync::atomic::AtomicUsize,
}

fn lock(m: &Mutex<State>) -> MutexGuard<'_, State> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn hex(b: &[u8]) -> String {
    ai_keys::hex::encode0x(b)
}

impl Held {
    /// The store in `dir/held.jsonl`, or in memory with no `dir`. Receipts
    /// received more than `keep_ms` before `now_ms` are dropped.
    ///
    /// # Errors
    ///
    /// When the file exists and can't be read or rewritten. A line that
    /// doesn't parse is skipped and logged.
    pub fn open(dir: Option<&Path>, network_id: B32, now_ms: u64, keep_ms: u64) -> Result<Held, String> {
        let held = Held {
            file: dir.map(|d| d.join("held.jsonl")),
            network_id,
            st: Mutex::new(State::default()),
            lines: std::sync::atomic::AtomicUsize::new(0),
        };
        let Some(path) = held.file.clone() else { return Ok(held) };
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(held),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let mut lines = 0usize;
        {
            let mut st = lock(&held.st);
            for (n, l) in text.lines().enumerate() {
                if l.trim().is_empty() {
                    continue;
                }
                lines += 1;
                match serde_json::from_str::<Line>(l) {
                    Ok(line) => held.replay(&mut st, line),
                    Err(e) => log::warn!("receipts: {} line {}: {e}", path.display(), n + 1),
                }
            }
            let cutoff = now_ms.saturating_sub(keep_ms);
            st.by_digest.retain(|_, r| r.received_ms >= cutoff);
            trim(&mut st);
            trim_bindings(&mut st);
        }
        // Rewrite when the replay dropped or folded lines, so the file
        // doesn't grow without end.
        let (kept, bound) = {
            let st = lock(&held.st);
            (st.by_digest.len(), st.bindings.len())
        };
        held.lines.store(lines, std::sync::atomic::Ordering::Relaxed);
        if grown(lines, kept, bound) {
            held.rewrite()?;
        }
        Ok(held)
    }

    fn replay(&self, st: &mut State, line: Line) {
        match line {
            Line::Taken { digest, key, peer, at, receipt, pq } => {
                let pq = pq.and_then(|p| p.read());
                let (Ok(digest), Ok(key), Ok(receipt)) = (
                    ai_keys::hex::decode_fixed::<32>(&digest),
                    ai_keys::hex::decode_fixed::<32>(&key),
                    SignedReceipt::from_wire(&receipt),
                ) else {
                    return;
                };
                st.by_digest.insert(
                    digest,
                    HeldReceipt {
                        digest,
                        receipt,
                        key,
                        peer,
                        received_ms: at,
                        status: Status::Held,
                        note: String::new(),
                        checked_ms: 0,
                        leaf: None,
                        pq,
                    },
                );
            }
            Line::Bound { key, binding, at } => {
                let (Ok(key), Ok(b)) = (ai_keys::hex::decode_fixed::<32>(&key), Binding::from_wire(&binding)) else {
                    return;
                };
                // Checked before it was written; checked again, since a file
                // can be edited.
                if b.check(&key).is_ok() {
                    st.bindings.entry(key).or_insert((b, at));
                }
            }
            Line::Checked { digest, status, at, note, leaf } => {
                let Ok(digest) = ai_keys::hex::decode_fixed::<32>(&digest) else { return };
                let Some(r) = st.by_digest.get_mut(&digest) else { return };
                r.status = status;
                r.note = note;
                r.checked_ms = at;
                r.leaf = leaf.and_then(|w| SignedLeaf::from_wire(&w).ok());
                let k = (r.key, r.receipt.receipt.key_index, r.receipt.receipt.hour);
                // Every leaf a check kept passed the key's signature. A
                // conflict's is the second leaf, never the one to match.
                if let Some(l) = r.leaf.clone().filter(|_| status != Status::Conflict) {
                    st.leaves.entry(k).or_insert(l);
                }
            }
        }
    }

    /// Writes the file again with two lines at most for each receipt held,
    /// and one for each binding.
    /// The store does it when it opens a file that has grown past that.
    ///
    /// # Errors
    ///
    /// When the file can't be written.
    pub fn compact(&self) -> Result<(), String> {
        self.rewrite()
    }

    fn rewrite(&self) -> Result<(), String> {
        let Some(path) = &self.file else { return Ok(()) };
        let st = lock(&self.st);
        let mut out = String::new();
        // Every binding first, whether or not its receipts stay: a binding
        // is what refuses another ML-DSA key for its serving key later.
        let mut bindings: Vec<(&[u8; 32], &(Binding, u64))> = st.bindings.iter().collect();
        bindings.sort_by_key(|(k, (_, at))| (*at, **k));
        for (k, (b, at)) in bindings {
            out.extend(serde_json::to_string(&Line::Bound { key: hex(k), binding: b.wire(), at: *at }).ok());
            out.push('\n');
        }
        for r in st.by_digest.values() {
            for l in lines_of(r) {
                out.push_str(&l);
                out.push('\n');
            }
        }
        let count = out.lines().count();
        let tmp = path.with_extension("jsonl.tmp");
        std::fs::write(&tmp, out).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.lines.store(count, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// Drops the receipts received more than `keep_ms` before `now_ms`, and
    /// writes the file again when it dropped any or the file has grown past
    /// two lines for each receipt held. Returns how many it dropped.
    ///
    /// # Errors
    ///
    /// When the file can't be written.
    pub fn prune(&self, now_ms: u64, keep_ms: u64) -> Result<usize, String> {
        let cutoff = now_ms.saturating_sub(keep_ms);
        let (dropped, kept, bound) = {
            let mut st = lock(&self.st);
            let before = st.by_digest.len();
            st.by_digest.retain(|_, r| r.received_ms >= cutoff);
            (before - st.by_digest.len(), st.by_digest.len(), st.bindings.len())
        };
        if dropped > 0 || grown(self.lines.load(std::sync::atomic::Ordering::Relaxed), kept, bound) {
            self.rewrite()?;
        }
        Ok(dropped)
    }

    fn append(&self, line: &Line) -> Result<(), String> {
        let Some(path) = &self.file else { return Ok(()) };
        let mut text = serde_json::to_string(line).map_err(|e| e.to_string())?;
        text.push('\n');
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .map_err(|e| format!("writing {}: {e}", path.display()))?;
        self.lines.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// Takes a receipt that `key`, the provider `peer`'s serving key,
    /// signed and that this computer checked against what it sent and got.
    /// The same receipt twice is kept once.
    ///
    /// # Errors
    ///
    /// When the store has a file and the receipt can't be written to it:
    /// then the receipt isn't kept.
    pub fn take(&self, receipt: SignedReceipt, key: [u8; 32], peer: &str, now_ms: u64) -> Result<(), String> {
        self.take_pq(receipt, key, peer, now_ms, None)
    }

    /// [`Held::take`], with the ML-DSA signature the receipt came with. The
    /// caller checked it with the key whose binding [`Held::bind`] keeps
    /// for `key`.
    ///
    /// # Errors
    ///
    /// As [`Held::take`].
    pub fn take_pq(
        &self,
        receipt: SignedReceipt,
        key: [u8; 32],
        peer: &str,
        now_ms: u64,
        pq: Option<HeldPq>,
    ) -> Result<(), String> {
        let digest = receipt.receipt.digest(&self.network_id);
        let line = Line::Taken {
            digest: hex(&digest),
            key: hex(&key),
            peer: peer.to_string(),
            at: now_ms,
            receipt: receipt.wire(),
            pq: pq.as_ref().map(PqLine::of),
        };
        if lock(&self.st).by_digest.contains_key(&digest) {
            return Ok(());
        }
        // On disk first: a receipt the file doesn't hold isn't kept.
        self.append(&line)?;
        {
            let mut st = lock(&self.st);
            st.by_digest.insert(
                digest,
                HeldReceipt {
                    digest,
                    receipt,
                    key,
                    peer: peer.to_string(),
                    received_ms: now_ms,
                    status: Status::Held,
                    note: String::new(),
                    checked_ms: 0,
                    leaf: None,
                    pq,
                },
            );
            trim(&mut st);
        }
        Ok(())
    }

    /// The binding kept for the serving key `key`.
    pub fn binding(&self, key: &[u8; 32]) -> Option<Binding> {
        lock(&self.st).bindings.get(key).map(|(b, _)| b.clone())
    }

    /// [`Held::binding`], for a receipt that uses it at `now_ms`: the
    /// binding counts as used then, which keeps it from going first.
    pub fn use_binding(&self, key: &[u8; 32], now_ms: u64) -> Option<Binding> {
        let mut st = lock(&self.st);
        let (b, at) = st.bindings.get_mut(key)?;
        *at = (*at).max(now_ms);
        Some(b.clone())
    }

    /// Keeps the binding of `key`'s ML-DSA key, once it checks, as first
    /// seen at `now_ms`. The same binding again is kept once.
    ///
    /// # Errors
    ///
    /// When it doesn't check, when the store holds another ML-DSA key for
    /// `key`, or when the file can't take it: then it isn't kept.
    pub fn bind(&self, key: [u8; 32], binding: &Binding, now_ms: u64) -> Result<(), String> {
        binding.check(&key)?;
        // One lock from the check to the insert, so that two bindings for
        // one key can't both pass the check.
        let mut st = lock(&self.st);
        if let Some((had, _)) = st.bindings.get(&key) {
            if had.key == binding.key {
                return Ok(());
            }
            return Err(format!(
                "this computer holds the ML-DSA key {} for the serving key {}, which now offers {}",
                hex(&had.id()),
                hex(&key),
                hex(&binding.id())
            ));
        }
        self.append(&Line::Bound { key: hex(&key), binding: binding.wire(), at: now_ms })?;
        st.bindings.insert(key, (binding.clone(), now_ms));
        trim_bindings(&mut st);
        Ok(())
    }

    /// The receipts to check at `now_ms`: held, their hour ended at least
    /// [`CHECK_AFTER_MS`] ago, and not tried in the last [`RETRY_MS`].
    /// Those whose hour ended more than [`GIVE_UP_MS`] ago become `expired`.
    pub fn due(&self, now_ms: u64) -> Vec<HeldReceipt> {
        let mut expired = Vec::new();
        let mut out = Vec::new();
        {
            let st = lock(&self.st);
            for r in st.by_digest.values().filter(|r| r.status == Status::Held) {
                let end = (u64::from(r.receipt.receipt.hour) + 1) * HOUR_MS;
                if now_ms >= end + GIVE_UP_MS {
                    expired.push(r.digest);
                } else if now_ms >= end + CHECK_AFTER_MS && now_ms >= r.checked_ms + RETRY_MS {
                    out.push(r.clone());
                }
            }
        }
        for d in expired {
            self.set(
                &d,
                Status::Expired,
                "no path from the provider within 48 hours of the hour's end".into(),
                None,
                now_ms,
            );
        }
        out
    }

    fn set(&self, digest: &B32, status: Status, note: String, leaf: Option<&SignedLeaf>, now_ms: u64) {
        {
            let mut st = lock(&self.st);
            let Some(r) = st.by_digest.get_mut(digest) else { return };
            r.status = status;
            r.note.clone_from(&note);
            r.checked_ms = now_ms;
            r.leaf = leaf.cloned();
        }
        // A status the file misses is checked again after a restart.
        let line = Line::Checked { digest: hex(digest), status, at: now_ms, note, leaf: leaf.map(SignedLeaf::wire) };
        if let Err(e) = self.append(&line) {
            log::warn!("receipts: {e}");
        }
    }

    /// Records what the provider answered for the receipt `digest`, and
    /// returns its status after.
    pub fn answered(&self, digest: &B32, answer: Answer, now_ms: u64) -> Status {
        let Some(r) = lock(&self.st).by_digest.get(digest).cloned() else { return Status::Held };
        let net = self.network_id;
        let leaf = match &answer {
            Answer::Path(inc) => Some(&inc.leaf),
            Answer::Unknown(l) => Some(l),
            _ => None,
        };
        // A leaf that the key didn't sign, or that's for another key or
        // hour, says nothing of this receipt.
        if let Some(l) = leaf {
            let rr = &r.receipt.receipt;
            if !l.verify(&r.key, &net)
                || l.leaf.provider != rr.provider
                || l.leaf.key_index != rr.key_index
                || l.leaf.hour != rr.hour
            {
                let why = "the provider answered with a leaf its key didn't sign for this receipt's hour";
                self.set(digest, Status::Refused, why.into(), None, now_ms);
                return Status::Refused;
            }
            let k = (r.key, rr.key_index, rr.hour);
            let first = lock(&self.st).leaves.get(&k).cloned();
            match first {
                Some(f) if f.leaf.digest(&net) != l.leaf.digest(&net) => {
                    let why = format!(
                        "the key signed two different leaves for hour {}: roots {} and {}",
                        rr.hour,
                        hex(&f.leaf.receipts_root),
                        hex(&l.leaf.receipts_root)
                    );
                    self.set(digest, Status::Conflict, why, Some(l), now_ms);
                    return Status::Conflict;
                }
                Some(_) => {}
                None => {
                    lock(&self.st).leaves.insert(k, l.clone());
                }
            }
        }
        match answer {
            Answer::Path(inc) => match inc.check(&r.receipt, &r.key, &net) {
                Ok(()) => {
                    self.set(digest, Status::Included, String::new(), Some(&inc.leaf), now_ms);
                    Status::Included
                }
                Err(e) => {
                    self.set(digest, Status::Refused, format!("the path doesn't check: {e}"), Some(&inc.leaf), now_ms);
                    Status::Refused
                }
            },
            Answer::Unknown(l) => {
                let why = format!(
                    "the provider's leaf for hour {} holds {} receipts and not this one, at index {}",
                    l.leaf.hour, l.leaf.count, r.receipt.receipt.index
                );
                self.set(digest, Status::Missing, why, Some(&l), now_ms);
                Status::Missing
            }
            Answer::NotYet | Answer::NoAnswer(_) => {
                let note = match answer {
                    Answer::NoAnswer(e) => e,
                    _ => "the leaf isn't signed yet".into(),
                };
                let mut st = lock(&self.st);
                if let Some(x) = st.by_digest.get_mut(digest) {
                    x.checked_ms = now_ms;
                    x.note = note;
                }
                Status::Held
            }
        }
    }

    /// The newest `limit` receipts, newest first.
    pub fn list(&self, limit: usize) -> Vec<HeldReceipt> {
        let st = lock(&self.st);
        let mut v: Vec<HeldReceipt> = st.by_digest.values().cloned().collect();
        v.sort_by(|a, b| b.received_ms.cmp(&a.received_ms).then(b.digest.cmp(&a.digest)));
        v.truncate(limit);
        v
    }

    /// How many receipts have each status.
    pub fn counts(&self) -> BTreeMap<Status, usize> {
        let mut out = BTreeMap::new();
        for r in lock(&self.st).by_digest.values() {
            *out.entry(r.status).or_insert(0) += 1;
        }
        out
    }

    /// How many receipts held came with an ML-DSA signature.
    pub fn post_quantum(&self) -> usize {
        lock(&self.st).by_digest.values().filter(|r| r.pq.is_some()).count()
    }

    /// The receipt whose digest is `digest`.
    pub fn get(&self, digest: &B32) -> Option<HeldReceipt> {
        lock(&self.st).by_digest.get(digest).cloned()
    }
}

/// Drops the bindings used longest ago past [`MAX_BINDINGS`], those of
/// serving keys with a receipt held here last. A binding dropped here
/// leaves the file at its next rewrite.
fn trim_bindings(st: &mut State) {
    if st.bindings.len() <= MAX_BINDINGS {
        return;
    }
    let held: std::collections::HashSet<[u8; 32]> =
        st.by_digest.values().filter(|r| r.pq.is_some()).map(|r| r.key).collect();
    let mut v: Vec<(bool, u64, [u8; 32])> =
        st.bindings.iter().map(|(k, (_, at))| (held.contains(k), *at, *k)).collect();
    v.sort_unstable();
    let extra = st.bindings.len() - MAX_BINDINGS;
    for (_, _, k) in v.into_iter().take(extra) {
        st.bindings.remove(&k);
    }
}

/// Whether the file has grown past two lines for each receipt and one for
/// each binding, with room for 16 more: then it is written again.
fn grown(lines: usize, receipts: usize, bindings: usize) -> bool {
    lines > receipts * 2 + bindings + 16
}

/// Drops the oldest receipts past [`MAX_HELD`].
fn trim(st: &mut State) {
    if st.by_digest.len() <= MAX_HELD {
        return;
    }
    let mut v: Vec<(u64, B32)> = st.by_digest.values().map(|r| (r.received_ms, r.digest)).collect();
    v.sort_unstable();
    let extra = st.by_digest.len() - MAX_HELD;
    for (_, d) in v.into_iter().take(extra) {
        st.by_digest.remove(&d);
    }
}

/// The lines that rebuild one receipt.
fn lines_of(r: &HeldReceipt) -> Vec<String> {
    let mut out = Vec::new();
    let taken = Line::Taken {
        digest: hex(&r.digest),
        key: hex(&r.key),
        peer: r.peer.clone(),
        at: r.received_ms,
        receipt: r.receipt.wire(),
        pq: r.pq.as_ref().map(PqLine::of),
    };
    out.extend(serde_json::to_string(&taken).ok());
    if r.status != Status::Held || r.checked_ms != 0 {
        let checked = Line::Checked {
            digest: hex(&r.digest),
            status: r.status,
            at: r.checked_ms,
            note: r.note.clone(),
            leaf: r.leaf.as_ref().map(SignedLeaf::wire),
        };
        out.extend(serde_json::to_string(&checked).ok());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hours::{HourBook, NoPath};
    use crate::typed::AiReceipt;
    use ai_keys::serving::ServingKey;

    const NET: B32 = [5; 32];

    fn setup(dir: &Path) -> (ServingKey, HourBook, Vec<SignedReceipt>) {
        let key = ServingKey::from_secret([3; 32]);
        let b = HourBook::open(&dir.join("book"), [1; 32], 0, NET).unwrap();
        let r = (0..3u8)
            .map(|i| b.sign(&key, AiReceipt { request_id: [i; 32], ..AiReceipt::default() }, 20 * HOUR_MS).unwrap())
            .collect();
        (key, b, r)
    }

    fn ask(b: &HourBook, r: &SignedReceipt) -> Answer {
        match b.path(r.receipt.hour, &r.receipt.digest(&NET)) {
            Ok(i) => Answer::Path(i),
            Err(NoPath::Unknown(l)) => Answer::Unknown(*l),
            Err(NoPath::NotYet) => Answer::NotYet,
            Err(NoPath::NoHour) => Answer::NoAnswer("no hour".into()),
        }
    }

    #[test]
    fn a_receipt_is_checked_after_its_hour_and_the_result_survives_a_restart() {
        let d = tempfile::tempdir().unwrap();
        let (key, book, rs) = setup(d.path());
        let t0 = 20 * HOUR_MS + 1;
        {
            let h = Held::open(Some(d.path()), NET, t0, 90 * 24 * HOUR_MS).unwrap();
            for r in &rs {
                h.take(r.clone(), key.public(), "peer", t0).unwrap();
            }
            h.take(rs[0].clone(), key.public(), "peer", t0).unwrap();
            assert_eq!(h.list(10).len(), 3, "a receipt taken twice is kept once");
            assert!(h.due(21 * HOUR_MS).is_empty(), "not before the hour's end and 10 minutes");
            let due = h.due(21 * HOUR_MS + CHECK_AFTER_MS);
            assert_eq!(due.len(), 3);
            assert_eq!(
                h.answered(&due[0].digest, ask(&book, &due[0].receipt), 21 * HOUR_MS + CHECK_AFTER_MS),
                Status::Held,
                "no leaf yet"
            );
            book.close_ended(&key, 21 * HOUR_MS);
            let later = 21 * HOUR_MS + CHECK_AFTER_MS + RETRY_MS;
            for r in h.due(later) {
                assert_eq!(h.answered(&r.digest, ask(&book, &r.receipt), later), Status::Included);
            }
            assert!(h.due(later + RETRY_MS).is_empty());
        }
        let h = Held::open(Some(d.path()), NET, 22 * HOUR_MS, 90 * 24 * HOUR_MS).unwrap();
        assert_eq!(h.counts().get(&Status::Included), Some(&3));
    }

    #[test]
    fn receipts_past_the_keep_go_while_the_store_runs_and_from_its_file() {
        let d = tempfile::tempdir().unwrap();
        let (key, _, rs) = setup(d.path());
        let h = Held::open(Some(d.path()), NET, 0, u64::MAX).unwrap();
        h.take(rs[0].clone(), key.public(), "peer", 1_000).unwrap();
        h.take(rs[1].clone(), key.public(), "peer", 5_000).unwrap();
        assert_eq!(h.prune(6_000, 10_000).unwrap(), 0, "both within the keep");
        assert_eq!(h.prune(12_000, 10_000).unwrap(), 1, "the first is past it");
        assert_eq!(h.list(10).len(), 1);
        let text = std::fs::read_to_string(d.path().join("held.jsonl")).unwrap();
        assert_eq!(text.lines().count(), 1, "the file holds the one left: {text}");
        let again = Held::open(Some(d.path()), NET, 12_000, u64::MAX).unwrap();
        assert_eq!(again.list(10).len(), 1);
    }

    #[test]
    fn a_receipt_the_file_doesnt_take_isnt_kept() {
        let d = tempfile::tempdir().unwrap();
        let (key, _, rs) = setup(d.path());
        let h = Held::open(Some(d.path()), NET, 0, u64::MAX).unwrap();
        // A folder where the file goes: every write fails.
        std::fs::create_dir(d.path().join("held.jsonl")).unwrap();
        assert!(h.take(rs[0].clone(), key.public(), "peer", 0).is_err());
        assert!(h.list(10).is_empty(), "nothing kept in memory either");
    }

    #[test]
    fn a_key_at_two_places_signs_two_leaves_for_an_hour_without_a_conflict() {
        let d = tempfile::tempdir().unwrap();
        let key = ServingKey::from_secret([3; 32]);
        let h = Held::open(None, NET, 0, u64::MAX).unwrap();
        // The same key at place 0, then at place 1 of a newer authorization,
        // in one hour: two books, two leaves.
        for (place, id) in [(0u16, 1u8), (1, 2)] {
            let b = HourBook::open(&d.path().join(format!("b{place}")), [1; 32], place, NET).unwrap();
            let r = b.sign(&key, AiReceipt { request_id: [id; 32], ..AiReceipt::default() }, 20 * HOUR_MS).unwrap();
            b.close_ended(&key, 21 * HOUR_MS);
            h.take(r.clone(), key.public(), "peer", 0).unwrap();
            assert_eq!(h.answered(&r.receipt.digest(&NET), ask(&b, &r), 22 * HOUR_MS), Status::Included);
        }
    }

    #[test]
    fn a_left_out_receipt_is_missing_and_a_second_leaf_is_a_conflict() {
        let d = tempfile::tempdir().unwrap();
        let (key, book, rs) = setup(d.path());
        book.close_ended(&key, 21 * HOUR_MS);
        let h = Held::open(None, NET, 0, u64::MAX).unwrap();
        // A receipt the key signed and left out of its book: index 3 of an
        // hour of 3.
        let mut out = AiReceipt { index: 3, hour: 20, provider: [1; 32], ..AiReceipt::default() };
        out.request_id = [9; 32];
        let left_out = SignedReceipt::sign(out, &key, &NET);
        h.take(left_out.clone(), key.public(), "peer", 0).unwrap();
        let d0 = left_out.receipt.digest(&NET);
        assert_eq!(h.answered(&d0, ask(&book, &left_out), 22 * HOUR_MS), Status::Missing);
        assert!(h.get(&d0).unwrap().note.contains("holds 3 receipts"));
        // The same key signs another leaf for hour 20.
        h.take(rs[1].clone(), key.public(), "peer", 0).unwrap();
        let mut inc = match ask(&book, &rs[1]) {
            Answer::Path(i) => i,
            x => panic!("{x:?}"),
        };
        let mut other = inc.leaf.leaf.clone();
        other.gross = 77;
        inc.leaf = SignedLeaf::sign(other, &key, &NET);
        let d1 = rs[1].receipt.digest(&NET);
        assert_eq!(h.answered(&d1, Answer::Path(inc), 22 * HOUR_MS), Status::Conflict);
    }

    #[test]
    fn a_conflict_and_the_leaf_to_match_survive_a_rewrite_and_a_restart() {
        let d = tempfile::tempdir().unwrap();
        let (key, book, rs) = setup(d.path());
        book.close_ended(&key, 21 * HOUR_MS);
        let first = match ask(&book, &rs[0]) {
            Answer::Path(i) => i,
            x => panic!("{x:?}"),
        };
        let mut second = match ask(&book, &rs[1]) {
            Answer::Path(i) => i,
            x => panic!("{x:?}"),
        };
        let mut other = second.leaf.leaf.clone();
        other.gross = 77;
        second.leaf = SignedLeaf::sign(other, &key, &NET);
        let digests: Vec<B32> = rs.iter().map(|r| r.receipt.digest(&NET)).collect();
        {
            let h = Held::open(Some(d.path()), NET, 0, u64::MAX).unwrap();
            for r in &rs {
                h.take(r.clone(), key.public(), "peer", 0).unwrap();
            }
            assert_eq!(h.answered(&digests[0], Answer::Path(first.clone()), 22 * HOUR_MS), Status::Included);
            assert_eq!(h.answered(&digests[1], Answer::Path(second.clone()), 22 * HOUR_MS), Status::Conflict);
            h.compact().unwrap();
        }
        let h = Held::open(Some(d.path()), NET, 0, u64::MAX).unwrap();
        let c = h.get(&digests[1]).unwrap();
        assert_eq!(c.status, Status::Conflict);
        assert_eq!(c.leaf.as_ref().unwrap().leaf.gross, 77, "the second leaf is kept as evidence");
        assert_eq!(h.get(&digests[0]).unwrap().leaf.as_ref(), Some(&first.leaf));
        // The leaf to match is still the first: the second one is a
        // conflict again for the third receipt, after the restart.
        let mut third = match ask(&book, &rs[2]) {
            Answer::Path(i) => i,
            x => panic!("{x:?}"),
        };
        third.leaf = second.leaf.clone();
        assert_eq!(h.answered(&digests[2], Answer::Path(third), 23 * HOUR_MS), Status::Conflict);
    }

    #[test]
    fn a_receipt_keeps_its_ml_dsa_signature_and_the_binding_across_a_compaction_and_a_restart() {
        let d = tempfile::tempdir().unwrap();
        let (key, _, rs) = setup(d.path());
        let pq = crate::pq::PqKey::of(&key).unwrap();
        let b = pq.binding(&key).unwrap();
        let sig = pq.sign_receipt(&rs[0].receipt, &NET).unwrap();
        {
            let h = Held::open(Some(d.path()), NET, 0, u64::MAX).unwrap();
            assert!(h.binding(&key.public()).is_none());
            h.bind(key.public(), &b, 0).unwrap();
            h.bind(key.public(), &b, 0).unwrap();
            let other = ServingKey::from_secret([4; 32]);
            let theirs = crate::pq::PqKey::of(&other).unwrap().binding(&other).unwrap();
            assert!(
                h.bind(key.public(), &theirs, 0).unwrap_err().contains("serving key's signature"),
                "not this key's"
            );
            // A second ML-DSA key the serving key signed for, with a valid
            // binding: refused, since the store holds one.
            let second = crate::pq::PqKey::from_seed(&[9; 32]).unwrap();
            let d2 = crate::pq::binding_digest(&key.public(), second.public());
            let rebind =
                Binding { key: second.public().to_vec(), ed_sig: key.sign(&d2), pq_sig: second.sign(&d2).unwrap() };
            rebind.check(&key.public()).unwrap();
            assert!(h.bind(key.public(), &rebind, 0).unwrap_err().contains("now offers"));
            h.take_pq(rs[0].clone(), key.public(), "peer", 0, Some(HeldPq { key_id: b.id(), sig: sig.clone() }))
                .unwrap();
            h.take(rs[1].clone(), key.public(), "peer", 0).unwrap();
            h.compact().unwrap();
        }
        let text = std::fs::read_to_string(d.path().join("held.jsonl")).unwrap();
        assert_eq!(text.lines().count(), 3, "one binding and two receipts");
        let h = Held::open(Some(d.path()), NET, 0, u64::MAX).unwrap();
        assert_eq!(h.binding(&key.public()), Some(b.clone()));
        let got = h.get(&rs[0].receipt.digest(&NET)).unwrap().pq.unwrap();
        assert_eq!(got, HeldPq { key_id: b.id(), sig: sig.clone() });
        assert!(crate::pq::verify_receipt(&h.binding(&key.public()).unwrap().key, &rs[0].receipt, &NET, &got.sig));
        assert!(h.get(&rs[1].receipt.digest(&NET)).unwrap().pq.is_none(), "an Ed25519-only receipt stays so");
    }

    /// A binding outlives its receipts: once they are pruned and the file is
    /// written again, the store still refuses another ML-DSA key for the
    /// serving key, after a restart too.
    #[test]
    fn a_binding_outlives_its_receipts() {
        let d = tempfile::tempdir().unwrap();
        let (key, _, rs) = setup(d.path());
        let pq = crate::pq::PqKey::of(&key).unwrap();
        let b = pq.binding(&key).unwrap();
        {
            let h = Held::open(Some(d.path()), NET, 0, u64::MAX).unwrap();
            h.bind(key.public(), &b, 1_000).unwrap();
            let sig = pq.sign_receipt(&rs[0].receipt, &NET).unwrap();
            h.take_pq(rs[0].clone(), key.public(), "peer", 1_000, Some(HeldPq { key_id: b.id(), sig })).unwrap();
            assert_eq!(h.prune(100_000, 10_000).unwrap(), 1, "the receipt goes");
            assert!(h.list(10).is_empty());
        }
        let text = std::fs::read_to_string(d.path().join("held.jsonl")).unwrap();
        assert_eq!(text.lines().count(), 1, "the binding alone: {}", &text[..60]);
        let h = Held::open(Some(d.path()), NET, 100_000, 10_000).unwrap();
        assert_eq!(h.binding(&key.public()), Some(b));
        let second = crate::pq::PqKey::from_seed(&[9; 32]).unwrap();
        let d2 = crate::pq::binding_digest(&key.public(), second.public());
        let rebind =
            Binding { key: second.public().to_vec(), ed_sig: key.sign(&d2), pq_sig: second.sign(&d2).unwrap() };
        assert!(h.bind(key.public(), &rebind, 100_000).unwrap_err().contains("now offers"));
    }

    /// The file is written again only once it has grown past what the
    /// receipts and bindings it holds need, so a store of bindings alone
    /// isn't written again at each open.
    #[test]
    fn the_file_is_written_again_only_once_it_has_grown() {
        assert!(!grown(1 + 16, 0, 1), "one binding and no receipt");
        assert!(!grown(2 * 10 + 5 + 16, 10, 5));
        assert!(grown(2 * 10 + 5 + 17, 10, 5));
        assert!(!grown(4_096 + 16, 0, 4_096), "the full set of bindings alone");
    }

    /// Past [`MAX_BINDINGS`], the binding used longest ago goes, and a
    /// binding a receipt uses counts as used then.
    #[test]
    fn the_binding_used_longest_ago_goes_first() {
        let mut st = State::default();
        let b = |s: u8| {
            let k = ServingKey::from_secret([s; 32]);
            crate::pq::PqKey::of(&k).unwrap().binding(&k).unwrap()
        };
        let (b1, b2) = (b(1), b(2));
        for i in 0..MAX_BINDINGS as u64 {
            let mut k = [0u8; 32];
            k[..8].copy_from_slice(&i.to_be_bytes());
            st.bindings.insert(k, (b1.clone(), 100 + i));
        }
        st.bindings.insert([0xff; 32], (b2.clone(), 50));
        let mut first = [0u8; 32];
        first[..8].copy_from_slice(&0u64.to_be_bytes());
        trim_bindings(&mut st);
        assert_eq!(st.bindings.len(), MAX_BINDINGS);
        assert!(!st.bindings.contains_key(&[0xff; 32]), "the one used longest ago");
        assert!(st.bindings.contains_key(&first));
        let h = Held::open(None, NET, 0, u64::MAX).unwrap();
        let k = ServingKey::from_secret([1; 32]);
        h.bind(k.public(), &b1, 10).unwrap();
        assert_eq!(h.use_binding(&k.public(), 20), Some(b1));
        assert_eq!(lock(&h.st).bindings[&k.public()].1, 20);
        assert_eq!(h.use_binding(&[9; 32], 30), None);
    }

    /// A line 0.1.0-rc.10 wrote reads as before, with no ML-DSA signature.
    #[test]
    fn a_file_from_before_reads() {
        let d = tempfile::tempdir().unwrap();
        let (key, _, rs) = setup(d.path());
        let digest = rs[0].receipt.digest(&NET);
        let w = rs[0].wire();
        let line = format!(
            "{{\"t\":\"r\",\"digest\":\"{}\",\"key\":\"{}\",\"peer\":\"peer\",\"at\":5,\"receipt\":{{\"ce\":\"{}\",\"sig\":\"{}\"}}}}\n",
            hex(&digest),
            hex(&key.public()),
            w.ce,
            w.sig
        );
        std::fs::write(d.path().join("held.jsonl"), line).unwrap();
        let h = Held::open(Some(d.path()), NET, 0, u64::MAX).unwrap();
        let r = h.get(&digest).unwrap();
        assert_eq!(r.receipt, rs[0]);
        assert!(r.pq.is_none());
    }

    #[test]
    fn a_leaf_from_another_key_is_refused_and_silence_expires() {
        let d = tempfile::tempdir().unwrap();
        let (key, book, rs) = setup(d.path());
        book.close_ended(&key, 21 * HOUR_MS);
        let h = Held::open(None, NET, 0, u64::MAX).unwrap();
        h.take(rs[0].clone(), key.public(), "peer", 0).unwrap();
        h.take(rs[1].clone(), key.public(), "peer", 0).unwrap();
        let mut inc = match ask(&book, &rs[0]) {
            Answer::Path(i) => i,
            x => panic!("{x:?}"),
        };
        inc.leaf = SignedLeaf::sign(inc.leaf.leaf.clone(), &ServingKey::from_secret([4; 32]), &NET);
        let d0 = rs[0].receipt.digest(&NET);
        assert_eq!(h.answered(&d0, Answer::Path(inc), 22 * HOUR_MS), Status::Refused);
        let end = 21 * HOUR_MS;
        assert!(h.due(end + GIVE_UP_MS).is_empty());
        assert_eq!(h.get(&rs[1].receipt.digest(&NET)).unwrap().status, Status::Expired);
    }
}
