//! A provider's hour book: the receipts one serving key signs, kept by hour,
//! the hourly leaf it signs over each hour once the hour ends, and the path
//! of any receipt to its leaf.
//!
//! What the book holds to, from part B's "What a provider's software does":
//! - each receipt's `index` is written to disk, with the whole signed
//!   receipt, before the receipt leaves the book, so no index goes out for
//!   two receipts. A line half written when the computer stopped was never
//!   sent, and is dropped when the book opens;
//! - an hour whose record can't be read is lost: the book signs nothing
//!   more for it, and no leaf;
//! - once an hour has its leaf, no receipt is signed for it. A receipt that
//!   would fall in an hour at or before the last leaf takes the hour after;
//! - one leaf per hour, signed once the hour has ended;
//! - every hour is kept for [`KEEP_MS`] after its end, then deleted.
//!
//! Files, in the book's folder: `<hour>.receipts`, one signed receipt a
//! line as [`Wire`] JSON, in index order; `<hour>.tree`, the tree's leaves,
//! 32 bytes each, in the same order; and `<hour>.leaf`, the signed leaf.
//!
//! The book keeps a key's own receipts and no tokens, prompts or replies.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use ai_keys::serving::ServingKey;
use ai_keys::B32;
use serde::{Deserialize, Serialize};

use crate::tree::{self, HOUR_RECEIPTS};
use crate::typed::{hour_of, AiHourLeaf, AiReceipt, SignedLeaf, SignedReceipt, Wire, HOUR_MS, MAX_HOUR_RECEIPTS};

/// How long a provider keeps an hour after its end: part B's
/// `CHALLENGE_LATEST_MS` of 30 days and `INCLUSION_WINDOW_MAX_MS` of 7.
pub const KEEP_MS: u64 = 37 * 24 * HOUR_MS;

/// The folder of one key's book under `root`: by network, provider and key,
/// so a change of any of them starts another book.
pub fn book_dir(root: &Path, network_id: &B32, provider: &B32, key_index: u16, key: &[u8; 32]) -> PathBuf {
    let hex = |b: &[u8]| ai_keys::hex::encode(b);
    root.join(hex(&network_id[..4])).join(hex(&provider[12..])).join(format!("{key_index}-{}", hex(&key[..8])))
}

/// The path from a receipt to its key's signed leaf.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inclusion {
    pub leaf: SignedLeaf,
    pub index: u32,
    pub siblings: Vec<B32>,
}

/// [`Inclusion`] on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InclusionWire {
    pub leaf: Wire,
    pub index: u32,
    pub siblings: Vec<String>,
}

impl Inclusion {
    pub fn wire(&self) -> InclusionWire {
        InclusionWire {
            leaf: self.leaf.wire(),
            index: self.index,
            siblings: self.siblings.iter().map(ai_keys::hex32).collect(),
        }
    }

    /// # Errors
    ///
    /// When the leaf or a sibling doesn't parse, or the path is longer
    /// than any tree of [`MAX_HOUR_RECEIPTS`] has.
    pub fn from_wire(w: &InclusionWire) -> Result<Inclusion, String> {
        if w.siblings.len() > 20 {
            return Err(format!("a path of {} siblings; at most 20", w.siblings.len()));
        }
        let siblings = w
            .siblings
            .iter()
            .map(|s| ai_keys::hex::decode_fixed::<32>(s))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("a sibling: {e}"))?;
        Ok(Inclusion { leaf: SignedLeaf::from_wire(&w.leaf)?, index: w.index, siblings })
    }

    /// Checks that `receipt`, which `key` signed, is in the tree under the
    /// leaf `key` signed for its hour, for the network `network_id`.
    ///
    /// # Errors
    ///
    /// The fault, in words.
    pub fn check(&self, receipt: &SignedReceipt, key: &[u8; 32], network_id: &B32) -> Result<(), String> {
        if !self.leaf.verify(key, network_id) {
            return Err("the hourly leaf's signature doesn't check against the receipt's key".into());
        }
        let (l, r) = (&self.leaf.leaf, &receipt.receipt);
        if l.provider != r.provider || l.key_index != r.key_index || l.hour != r.hour {
            return Err(format!(
                "the leaf is for key {} of hour {}, and the receipt for key {} of hour {}",
                l.key_index, l.hour, r.key_index, r.hour
            ));
        }
        if self.index != r.index {
            return Err(format!("the path is for index {}, and the receipt is at {}", self.index, r.index));
        }
        if r.index >= l.count {
            return Err(format!("the receipt's index {} is past the leaf's count {}", r.index, l.count));
        }
        let leaf = tree::receipt_leaf(&r.digest(network_id));
        let top = tree::verify(&leaf, u64::from(r.index), u64::from(l.count), &self.siblings)
            .ok_or("the path's length doesn't fit the index and the count")?;
        if tree::root_of(HOUR_RECEIPTS, u64::from(l.count), &top) != l.receipts_root {
            return Err("the path doesn't reach the leaf's root".into());
        }
        Ok(())
    }
}

/// Why the book has no path for a receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoPath {
    /// The hour hasn't ended, or its leaf isn't signed yet.
    NotYet,
    /// The book has no such receipt in that hour: its leaf, which the
    /// receipt's holder can keep as evidence.
    Unknown(Box<SignedLeaf>),
    /// The book holds nothing for that hour: none signed, deleted, or lost.
    NoHour,
}

/// An hour that has no leaf yet.
struct OpenHour {
    count: u32,
    gross: u128,
    file: File,
}

struct State {
    open: BTreeMap<u32, OpenHour>,
    /// The latest hour with a leaf.
    leafed_through: Option<u32>,
    /// Hours whose record couldn't be read or written.
    lost: BTreeSet<u32>,
    /// The trees of the last [`TREES_CACHED`] closed hours a path was asked
    /// for, newest last, each with every level built.
    cache: Vec<(u32, Arc<Vec<Vec<B32>>>)>,
}

/// How many hours' trees the book keeps built for paths. A full hour's tree
/// of [`MAX_HOUR_RECEIPTS`] leaves takes 64 MiB, so the network, which
/// serves paths, limits how often a peer asks.
pub const TREES_CACHED: usize = 2;

/// One serving key's hour book.
pub struct HourBook {
    dir: PathBuf,
    provider: B32,
    key_index: u16,
    network_id: B32,
    st: Mutex<State>,
}

fn lock(m: &Mutex<State>) -> MutexGuard<'_, State> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn hour_file(dir: &Path, hour: u32, ext: &str) -> PathBuf {
    dir.join(format!("{hour}.{ext}"))
}

/// The receipts of a file, in order, and whether a last line was cut off.
/// An error when a whole line doesn't parse, or one is out of order.
fn read_receipts(path: &Path) -> Result<(Vec<SignedReceipt>, Option<u64>), String> {
    let mut bytes = Vec::new();
    File::open(path).and_then(|mut f| f.read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
    let complete = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    let cut = (complete < bytes.len()).then_some(complete as u64);
    let mut out = Vec::new();
    for (i, line) in BufReader::new(&bytes[..complete]).lines().enumerate() {
        let line = line.map_err(|e| e.to_string())?;
        let w: Wire = serde_json::from_str(&line).map_err(|e| format!("line {}: {e}", i + 1))?;
        let r = SignedReceipt::from_wire(&w).map_err(|e| format!("line {}: {e}", i + 1))?;
        if r.receipt.index as usize != i {
            return Err(format!("line {} holds index {}", i + 1, r.receipt.index));
        }
        out.push(r);
    }
    Ok((out, cut))
}

fn read_leaf(path: &Path) -> Result<SignedLeaf, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let w: Wire = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    SignedLeaf::from_wire(&w)
}

fn append(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

/// Writes `bytes` to `path` through a temporary file, so a reader sees the
/// whole file or none.
fn write_whole(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut f = File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.write_all(bytes).and_then(|()| f.sync_all()).map_err(|e| format!("{}: {e}", tmp.display()))?;
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

impl HourBook {
    /// The book in `dir`, made when missing. Hours with receipts and no leaf
    /// are opened again, to go on counting from where they stopped.
    ///
    /// # Errors
    ///
    /// When the folder can't be made or listed.
    pub fn open(dir: &Path, provider: B32, key_index: u16, network_id: B32) -> std::io::Result<HourBook> {
        std::fs::create_dir_all(dir)?;
        let mut st = State { open: BTreeMap::new(), leafed_through: None, lost: BTreeSet::new(), cache: Vec::new() };
        let mut receipts = BTreeSet::new();
        for e in std::fs::read_dir(dir)? {
            let name = e?.file_name().to_string_lossy().into_owned();
            let Some((h, ext)) = name.split_once('.') else { continue };
            let Ok(h) = h.parse::<u32>() else { continue };
            match ext {
                "leaf" => st.leafed_through = st.leafed_through.max(Some(h)),
                "receipts" => {
                    receipts.insert(h);
                }
                _ => {}
            }
        }
        for h in receipts {
            if hour_file(dir, h, "leaf").exists() {
                continue;
            }
            let path = hour_file(dir, h, "receipts");
            match read_receipts(&path) {
                Ok((rs, _)) if rs.len() > MAX_HOUR_RECEIPTS as usize => {
                    log::error!("receipts: hour {h}'s record holds {} receipts, so it is lost", rs.len());
                    st.lost.insert(h);
                }
                Ok((rs, cut)) => {
                    let mut file = match OpenOptions::new().read(true).write(true).open(&path) {
                        Ok(f) => f,
                        Err(e) => {
                            log::error!("receipts: hour {h}'s record can't be opened, so it is lost: {e}");
                            st.lost.insert(h);
                            continue;
                        }
                    };
                    if let Some(at) = cut {
                        // A line cut off by a stop: that receipt never left.
                        if let Err(e) = file.set_len(at).and_then(|()| file.sync_all()) {
                            log::error!("receipts: hour {h}'s record can't be mended, so it is lost: {e}");
                            st.lost.insert(h);
                            continue;
                        }
                    }
                    let _ = file.seek(SeekFrom::End(0));
                    let gross = rs.iter().map(|r| r.receipt.charge).fold(0u128, u128::saturating_add);
                    // At most MAX_HOUR_RECEIPTS, checked above.
                    let count = u32::try_from(rs.len()).unwrap_or(MAX_HOUR_RECEIPTS);
                    st.open.insert(h, OpenHour { count, gross, file });
                }
                Err(e) => {
                    log::error!("receipts: hour {h}'s record doesn't read, so it is lost: {e}");
                    st.lost.insert(h);
                }
            }
        }
        Ok(HourBook { dir: dir.to_path_buf(), provider, key_index, network_id, st: Mutex::new(st) })
    }

    /// The hour a receipt signed at `now_ms` takes.
    fn hour_for(st: &State, now_ms: u64) -> u32 {
        let h = hour_of(now_ms);
        match st.leafed_through {
            Some(l) if h <= l => l.saturating_add(1),
            _ => h,
        }
    }

    /// Signs `receipt` with `key` as the next receipt of the hour of
    /// `now_ms`. The book fills in `v`, `provider`, `keyIndex`, `hour` and
    /// `index`, and writes the signed receipt to disk before it returns it.
    ///
    /// # Errors
    ///
    /// When the hour is lost or full, or the write fails. Then nothing is
    /// signed that anyone sees.
    pub fn sign(&self, key: &ServingKey, mut receipt: AiReceipt, now_ms: u64) -> Result<SignedReceipt, String> {
        let mut st = lock(&self.st);
        let hour = Self::hour_for(&st, now_ms);
        if st.lost.contains(&hour) {
            return Err(format!("hour {hour}'s record is lost; no receipt is signed for it"));
        }
        if !st.open.contains_key(&hour) {
            let path = hour_file(&self.dir, hour, "receipts");
            if path.exists() {
                // The hour's file exists, but the book didn't open it:
                // another book wrote it, or it appeared since. Sign nothing
                // that could take an index it already holds.
                st.lost.insert(hour);
                return Err(format!("hour {hour} has a record this book didn't open"));
            }
            // The folder again, in case a prune of folders no book held took
            // it as this book opened.
            std::fs::create_dir_all(&self.dir).map_err(|e| format!("opening hour {hour}'s folder: {e}"))?;
            let file = append(&path).map_err(|e| format!("opening hour {hour}'s record: {e}"))?;
            st.open.insert(hour, OpenHour { count: 0, gross: 0, file });
        }
        let Some(oh) = st.open.get_mut(&hour) else { return Err("no open hour".into()) };
        if oh.count >= MAX_HOUR_RECEIPTS {
            return Err(format!("hour {hour} has {MAX_HOUR_RECEIPTS} receipts, the most a key signs"));
        }
        receipt.v = 1;
        receipt.provider = self.provider;
        receipt.key_index = self.key_index;
        receipt.hour = hour;
        receipt.index = oh.count;
        let signed = SignedReceipt::sign(receipt, key, &self.network_id);
        let mut line = serde_json::to_string(&signed.wire()).map_err(|e| e.to_string())?;
        line.push('\n');
        if let Err(e) = oh.file.write_all(line.as_bytes()).and_then(|()| oh.file.sync_data()) {
            st.lost.insert(hour);
            st.open.remove(&hour);
            return Err(format!("writing hour {hour}'s record: {e}; the hour is lost"));
        }
        oh.count += 1;
        oh.gross = oh.gross.saturating_add(signed.receipt.charge);
        Ok(signed)
    }

    /// Signs the leaf of every hour that has ended by `now_ms` and has none,
    /// writes it, and returns the leaves signed.
    ///
    /// # Errors
    ///
    /// None: an hour whose leaf can't be built or written is logged and
    /// marked lost.
    pub fn close_ended(&self, key: &ServingKey, now_ms: u64) -> Vec<SignedLeaf> {
        let mut st = lock(&self.st);
        let current = hour_of(now_ms);
        let ended: Vec<u32> = st.open.keys().copied().filter(|h| *h < current).collect();
        let mut out = Vec::new();
        for h in ended {
            let Some(oh) = st.open.remove(&h) else { continue };
            drop(oh.file);
            match self.build_leaf(key, h) {
                Ok(leaf) => {
                    st.leafed_through = st.leafed_through.max(Some(h));
                    out.push(leaf);
                }
                Err(e) => {
                    log::error!("receipts: hour {h}'s leaf: {e}; the hour is lost");
                    st.lost.insert(h);
                }
            }
        }
        out
    }

    fn build_leaf(&self, key: &ServingKey, hour: u32) -> Result<SignedLeaf, String> {
        let (rs, cut) = read_receipts(&hour_file(&self.dir, hour, "receipts"))?;
        if cut.is_some() {
            return Err("its record ends in a cut line".into());
        }
        let count = u32::try_from(rs.len())
            .ok()
            .filter(|c| *c <= MAX_HOUR_RECEIPTS)
            .ok_or_else(|| format!("its record holds {} receipts, over {MAX_HOUR_RECEIPTS}", rs.len()))?;
        let leaves: Vec<B32> = rs.iter().map(|r| tree::receipt_leaf(&r.receipt.digest(&self.network_id))).collect();
        let leaf = AiHourLeaf {
            provider: self.provider,
            key_index: self.key_index,
            hour,
            count,
            receipts_root: tree::root(HOUR_RECEIPTS, &leaves),
            gross: rs.iter().map(|r| r.receipt.charge).fold(0u128, u128::saturating_add),
        };
        let signed = SignedLeaf::sign(leaf, key, &self.network_id);
        // The tree's leaves, 32 bytes each, so a path needs no receipt parsed
        // again. Written before the leaf: a leaf on disk always has its tree.
        write_whole(&hour_file(&self.dir, hour, "tree"), &leaves.concat())?;
        let text = serde_json::to_string(&signed.wire()).map_err(|e| e.to_string())?;
        write_whole(&hour_file(&self.dir, hour, "leaf"), text.as_bytes())?;
        Ok(signed)
    }

    /// The levels of a closed hour's tree, from the cache or built from its
    /// tree file, or from its receipts when the tree file is missing.
    fn tree_of(&self, st: &mut State, hour: u32, count: u32) -> Option<Arc<Vec<Vec<B32>>>> {
        if let Some((_, t)) = st.cache.iter().find(|(h, _)| *h == hour) {
            return Some(t.clone());
        }
        let leaves: Vec<B32> = match std::fs::read(hour_file(&self.dir, hour, "tree")) {
            Ok(b) if b.len() == count as usize * 32 => {
                b.chunks_exact(32).map(|c| <B32>::try_from(c).unwrap_or_default()).collect()
            }
            _ => {
                let (rs, _) = read_receipts(&hour_file(&self.dir, hour, "receipts")).ok()?;
                rs.iter().map(|r| tree::receipt_leaf(&r.receipt.digest(&self.network_id))).collect()
            }
        };
        let t = Arc::new(tree::levels(&leaves));
        st.cache.push((hour, t.clone()));
        if st.cache.len() > TREES_CACHED {
            st.cache.remove(0);
        }
        Some(t)
    }

    /// The path of the receipt whose digest is `digest`, signed in `hour`.
    ///
    /// # Errors
    ///
    /// [`NoPath`] says why there is none.
    pub fn path(&self, hour: u32, digest: &B32) -> Result<Inclusion, NoPath> {
        let mut st = lock(&self.st);
        if st.open.contains_key(&hour) {
            return Err(NoPath::NotYet);
        }
        let leaf_path = hour_file(&self.dir, hour, "leaf");
        let Ok(leaf) = read_leaf(&leaf_path) else {
            return Err(NoPath::NoHour);
        };
        let Some(levels) = self.tree_of(&mut st, hour, leaf.leaf.count) else {
            return Err(NoPath::NoHour);
        };
        let want = tree::receipt_leaf(digest);
        let leaves = levels.first().map(Vec::as_slice).unwrap_or_default();
        match leaves.iter().position(|l| *l == want) {
            // An index below the count, which is at most MAX_HOUR_RECEIPTS.
            Some(i) => Ok(Inclusion { leaf, index: i as u32, siblings: tree::path_in(&levels, i) }),
            None => Err(NoPath::Unknown(Box::new(leaf))),
        }
    }

    /// Deletes the hours that ended more than `keep_ms` before `now_ms`.
    /// Returns how many hours it deleted.
    pub fn prune(&self, now_ms: u64, keep_ms: u64) -> usize {
        let st = lock(&self.st);
        let oldest = hour_of(now_ms.saturating_sub(keep_ms));
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return 0 };
        let mut gone = BTreeSet::new();
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some((h, _)) = name.split_once('.') else { continue };
            let Ok(h) = h.parse::<u32>() else { continue };
            // An hour still open is never deleted.
            if h.saturating_add(1) <= oldest && !st.open.contains_key(&h) && std::fs::remove_file(e.path()).is_ok() {
                gone.insert(h);
            }
        }
        gone.len()
    }

    /// Receipts signed in each hour that has no leaf yet.
    pub fn open_hours(&self) -> Vec<(u32, u32)> {
        lock(&self.st).open.iter().map(|(h, o)| (*h, o.count)).collect()
    }

    /// The latest hour with a leaf.
    pub fn leafed_through(&self) -> Option<u32> {
        lock(&self.st).leafed_through
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NET: B32 = [5; 32];

    fn book(dir: &Path) -> HourBook {
        HourBook::open(dir, [1; 32], 0, NET).unwrap()
    }

    fn receipt(n: u8) -> AiReceipt {
        AiReceipt { request_id: [n; 32], charge: u128::from(n), ..AiReceipt::default() }
    }

    #[test]
    fn receipts_get_indexes_and_an_hour_gets_one_leaf() {
        let d = tempfile::tempdir().unwrap();
        let key = ServingKey::from_secret([3; 32]);
        let b = book(d.path());
        let t = 100 * HOUR_MS + 5;
        let r: Vec<SignedReceipt> = (0..5).map(|i| b.sign(&key, receipt(i), t).unwrap()).collect();
        assert_eq!(r.iter().map(|x| x.receipt.index).collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
        assert!(r.iter().all(|x| x.receipt.hour == 100 && x.verify(&key.public(), &NET)));
        assert_eq!(b.path(100, &r[0].receipt.digest(&NET)), Err(NoPath::NotYet), "no leaf before the hour ends");
        assert!(b.close_ended(&key, t).is_empty(), "the hour hasn't ended");
        let leaves = b.close_ended(&key, 101 * HOUR_MS);
        assert_eq!(leaves.len(), 1);
        assert_eq!(leaves[0].leaf.count, 5);
        assert_eq!(leaves[0].leaf.gross, 10);
        for x in &r {
            let inc = b.path(100, &x.receipt.digest(&NET)).unwrap();
            inc.check(x, &key.public(), &NET).unwrap();
            let back = Inclusion::from_wire(&inc.wire()).unwrap();
            assert_eq!(back, inc);
        }
        // A receipt the book never signed: its leaf comes back as evidence.
        let mut other = r[0].clone();
        other.receipt.charge = 99;
        match b.path(100, &other.receipt.digest(&NET)) {
            Err(NoPath::Unknown(l)) => assert_eq!(*l, leaves[0]),
            x => panic!("{x:?}"),
        }
        // A late signing for hour 100 goes into hour 101.
        let late = b.sign(&key, receipt(9), 100 * HOUR_MS + 10).unwrap();
        assert_eq!((late.receipt.hour, late.receipt.index), (101, 0));
        assert_eq!(b.path(7, &[0; 32]), Err(NoPath::NoHour));
    }

    #[test]
    fn paths_come_from_the_tree_file_or_from_the_receipts_without_one() {
        let d = tempfile::tempdir().unwrap();
        let key = ServingKey::from_secret([3; 32]);
        let b = book(d.path());
        let r: Vec<SignedReceipt> = (0..7).map(|i| b.sign(&key, receipt(i), 30 * HOUR_MS).unwrap()).collect();
        b.close_ended(&key, 31 * HOUR_MS);
        assert_eq!(std::fs::metadata(d.path().join("30.tree")).unwrap().len(), 7 * 32);
        let with_tree: Vec<Inclusion> = r.iter().map(|x| b.path(30, &x.receipt.digest(&NET)).unwrap()).collect();
        std::fs::remove_file(d.path().join("30.tree")).unwrap();
        // A fresh book has nothing cached, and builds the tree from the
        // receipts.
        let again = book(d.path());
        for (x, inc) in r.iter().zip(&with_tree) {
            let p = again.path(30, &x.receipt.digest(&NET)).unwrap();
            assert_eq!(&p, inc);
            p.check(x, &key.public(), &NET).unwrap();
        }
        // Hours past the cache's size are built again when asked for.
        for h in 32..36u32 {
            again.sign(&key, receipt(0), u64::from(h) * HOUR_MS).unwrap();
        }
        again.close_ended(&key, 36 * HOUR_MS);
        for h in [32, 33, 34, 35, 30, 32] {
            assert!(again.path(h, &[0; 32]).is_err_and(|e| matches!(e, NoPath::Unknown(_))));
        }
        assert!(again.path(30, &r[6].receipt.digest(&NET)).is_ok());
    }

    #[test]
    fn a_path_fails_against_another_key_or_a_changed_receipt() {
        let d = tempfile::tempdir().unwrap();
        let key = ServingKey::from_secret([3; 32]);
        let b = book(d.path());
        let r: Vec<SignedReceipt> = (0..3).map(|i| b.sign(&key, receipt(i), 10 * HOUR_MS).unwrap()).collect();
        b.close_ended(&key, 11 * HOUR_MS);
        let inc = b.path(10, &r[1].receipt.digest(&NET)).unwrap();
        assert!(inc.check(&r[1], &ServingKey::from_secret([4; 32]).public(), &NET).is_err(), "another key");
        assert!(inc.check(&r[2], &key.public(), &NET).is_err(), "another receipt");
        assert!(inc.check(&r[1], &key.public(), &[6; 32]).is_err(), "another network");
        let mut short = inc.clone();
        short.siblings.pop();
        assert!(short.check(&r[1], &key.public(), &NET).is_err(), "a sibling short");
    }

    #[test]
    fn the_book_goes_on_counting_after_a_stop_and_drops_a_cut_line() {
        let d = tempfile::tempdir().unwrap();
        let key = ServingKey::from_secret([3; 32]);
        let t = 50 * HOUR_MS;
        {
            let b = book(d.path());
            b.sign(&key, receipt(0), t).unwrap();
            b.sign(&key, receipt(1), t).unwrap();
        }
        // A third line, cut off as a stop mid-write would leave it.
        let path = d.path().join("50.receipts");
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"{\"ce\":\"0x00").unwrap();
        drop(f);
        let b = book(d.path());
        assert_eq!(b.open_hours(), [(50, 2)]);
        let next = b.sign(&key, receipt(2), t).unwrap();
        assert_eq!(next.receipt.index, 2, "the cut line took no index");
        let leaves = b.close_ended(&key, 51 * HOUR_MS);
        assert_eq!(leaves[0].leaf.count, 3);
    }

    #[test]
    fn an_hour_whose_record_doesnt_read_is_lost() {
        let d = tempfile::tempdir().unwrap();
        let key = ServingKey::from_secret([3; 32]);
        let t = 60 * HOUR_MS;
        {
            let b = book(d.path());
            b.sign(&key, receipt(0), t).unwrap();
        }
        std::fs::write(d.path().join("60.receipts"), b"not json\n").unwrap();
        let b = book(d.path());
        assert!(b.sign(&key, receipt(1), t).unwrap_err().contains("lost"));
        assert!(b.close_ended(&key, 61 * HOUR_MS).is_empty(), "no leaf for a lost hour");
        // The next hour signs as usual.
        assert_eq!(b.sign(&key, receipt(2), 61 * HOUR_MS).unwrap().receipt.index, 0);
    }

    #[test]
    fn old_hours_are_deleted_and_open_ones_kept() {
        let d = tempfile::tempdir().unwrap();
        let key = ServingKey::from_secret([3; 32]);
        let b = book(d.path());
        b.sign(&key, receipt(0), 10 * HOUR_MS).unwrap();
        b.close_ended(&key, 11 * HOUR_MS);
        b.sign(&key, receipt(1), 11 * HOUR_MS).unwrap();
        assert_eq!(b.prune(11 * HOUR_MS + KEEP_MS + HOUR_MS, KEEP_MS), 1, "hour 10, its receipts and its leaf");
        assert!(!d.path().join("10.receipts").exists() && !d.path().join("10.leaf").exists());
        assert_eq!(b.open_hours(), [(11, 1)], "the open hour stays");
    }
}
