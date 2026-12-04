//! Proof of holding: a verifier asks a host for a few blocks of a pinned
//! DAG, chosen by a seed the host could not know in advance, and checks
//! them.
//!
//! The service answers a challenge on demand, at `POST /ai/v1/ipfs/prove`
//! with the owner token. Nothing in it sends challenges on a schedule or
//! calls [`verify`]; whoever sends a challenge checks the answer.
//!
//! # The exchange
//!
//! 1. The verifier sends a [`Challenge`]: the root CID, a 32-byte seed, how
//!    many blocks it wants, and how long the host has to answer.
//! 2. Both sides list the DAG's blocks in one fixed walk order (see
//!    [`DagIndex::walk`]) and turn the seed into indexes into that list
//!    ([`choose_indexes`]).
//! 3. The host returns an [`Answer`]: those blocks' CIDs and bytes, in the
//!    order the seed chose them ([`answer`]).
//! 4. The verifier checks that each block is the one the seed chose, that
//!    its bytes hash to its CID, and that the answer came in time
//!    ([`verify`]). Because the verifier built its list by following links
//!    from the root, a block on the list is reachable from the root, and a
//!    block that hashes to a listed CID is part of the pinned content.
//!
//! # What a passing answer proves
//!
//! At the moment of the challenge the host could produce, within the
//! deadline, the exact bytes of blocks spread across the whole DAG at places
//! it could not predict. Most blocks of a UnixFS file are leaves, so the
//! picks land mostly on the data itself, not on the small index nodes. A
//! host that kept only a fraction `f` of the blocks passes one challenge of
//! `k` blocks with probability about `f^k`: keeping half of a file passes
//! a challenge of 8 picks about once in 256.
//!
//! # What it does not prove
//!
//! - **That the host keeps its own copy.** It proves access, not storage.
//!   A host could hold nothing and fetch the chosen blocks from another
//!   holder when the challenge arrives. The deadline makes that costly: the
//!   host must find a holder (a DHT lookup takes seconds, a cold one longer),
//!   connect, and move `k` blocks of up to 1 MiB each, all inside the time
//!   an honest host needs to read them from its disk and send them. Content
//!   kept only in slow storage (an archive, a sealed Filecoin sector, a
//!   rate-limited public gateway) misses a tight deadline. But a cheat that
//!   keeps a warm connection to a fast, nearby holder can still pass, and
//!   so can several identities run by one operator on one copy. That is why
//!   the specification counts seats as identities that prove access, and
//!   leans on identity cost and approved pinners for distinct copies.
//! - **That the host serves the content to anyone else.** Nothing here
//!   checks retrieval by others.
//! - **Anything about the time between challenges.** Each challenge is one
//!   sample.
//! - **That the seed was fair.** It must come from a source the host
//!   cannot predict or influence, and reach the host only with the
//!   challenge. Whoever sends the challenge picks it; nothing here does.
//! - **Which host answered.** Nothing signs the answer: the API returns it
//!   unsigned.

use std::collections::HashSet;
use std::fmt;
use std::future::Future;
use std::time::Duration;

use cid::Cid;
use multihash::Multihash;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::dagpb;
use crate::text::{base64, cid_text, hex32};

/// The multicodec of a raw block: plain bytes with no links, the leaves of
/// UnixFS files added with raw leaves.
pub const RAW: u64 = 0x55;
/// The multicodec of a dag-pb block: UnixFS files' inner nodes and
/// directories.
pub const DAG_PB: u64 = 0x70;
/// The multihash code of SHA2-256, the hash UnixFS uses.
pub const SHA2_256: u64 = 0x12;
/// The multihash code for inline data: the "hash" is the bytes themselves.
pub const IDENTITY: u64 = 0x00;

/// Blocks per challenge when the verifier has no reason to pick another
/// number. With 8, a host holding half the blocks passes about one
/// challenge in 256.
pub const DEFAULT_CHALLENGE_BLOCKS: u32 = 8;
/// The most blocks a challenge may ask for, which bounds an answer to about
/// 128 MiB.
pub const MAX_CHALLENGE_BLOCKS: u32 = 64;
/// Bitswap refuses to move blocks larger than 2 MiB, so no honest DAG has
/// one, and refusing them bounds what a walk can be made to read.
pub const MAX_BLOCK_BYTES: usize = 2 * 1024 * 1024;

const SEED_DOMAIN: &[u8] = b"6529.AI.HoldingProof.v1";

/// A challenge for one pinned CID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Challenge {
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    #[serde(with = "cid_text")]
    pub root: Cid,
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    #[serde(with = "hex32")]
    pub seed: [u8; 32],
    /// How many blocks to return. More than [`MAX_CHALLENGE_BLOCKS`] counts
    /// as that many, and a DAG with fewer blocks returns all of them.
    pub blocks: u32,
    /// The time the host has, from the verifier sending the challenge to
    /// receiving the answer. It should cover reading the blocks from a
    /// local disk and sending them over the host's uplink, with a margin,
    /// and little more: the slack is what a host without a copy would use
    /// to fetch the blocks from elsewhere.
    pub answer_within_ms: u64,
}

impl Challenge {
    /// A challenge with the default size and deadline. Thirty seconds lets
    /// a home host send 8 blocks of 1 MiB over an uplink of about 3 Mbit/s;
    /// a verifier that knows the host's uplink should set it tighter.
    pub fn new(root: Cid, seed: [u8; 32]) -> Self {
        Challenge { root, seed, blocks: DEFAULT_CHALLENGE_BLOCKS, answer_within_ms: 30_000 }
    }
}

/// One block of an answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ProvenBlock {
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    #[serde(with = "cid_text")]
    pub cid: Cid,
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    #[serde(with = "base64")]
    pub data: Vec<u8>,
}

/// The host's answer: the chosen blocks, in the order the seed chose them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Answer {
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    #[serde(with = "cid_text")]
    pub root: Cid,
    pub blocks: Vec<ProvenBlock>,
}

/// Where a walk gets blocks: the host's own Kubo, offline, or for a
/// verifier any IPFS source at all, since every block is checked against
/// its CID before it is used.
pub trait BlockSource {
    /// Returns the block's bytes, or `None` when the source does not have
    /// it. An error means the source itself failed, which says nothing about
    /// whether the block exists.
    fn block(&self, cid: &Cid) -> impl Future<Output = Result<Option<Vec<u8>>, SourceError>> + Send;
}

/// A block source failed, for example its HTTP API did not answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceError(pub String);

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "block source failed: {}", self.0)
    }
}

impl std::error::Error for SourceError {}

/// Limits on a walk, so a DAG built to be huge or deep cannot exhaust the
/// walker's memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalkLimits {
    /// Distinct blocks. A million 1 MiB blocks is a terabyte.
    pub max_blocks: usize,
    /// Links followed, counting repeats. A file of zeros repeats one leaf
    /// many times, so this is larger than `max_blocks`.
    pub max_links: usize,
}

impl Default for WalkLimits {
    fn default() -> Self {
        WalkLimits { max_blocks: 1 << 20, max_links: 1 << 22 }
    }
}

/// Why a walk could not list a DAG. None of these is the host's fault on
/// the verifier's side: the verifier could not check, so it must not count
/// the challenge as failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WalkError {
    /// The source does not have this block.
    Missing(Cid),
    /// The source returned bytes that do not hash to the CID.
    WrongBytes(Cid),
    Source(SourceError),
    /// The DAG uses a codec or hash a UnixFS DAG would not.
    Unsupported {
        cid: Cid,
        what: String,
    },
    Malformed {
        cid: Cid,
        error: dagpb::DagPbError,
    },
    TooLarge,
}

impl fmt::Display for WalkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WalkError::Missing(cid) => write!(f, "block {cid} is not available"),
            WalkError::WrongBytes(cid) => write!(f, "the source returned bytes that do not hash to {cid}"),
            WalkError::Source(e) => e.fmt(f),
            WalkError::Unsupported { cid, what } => write!(f, "block {cid}: unsupported {what}"),
            WalkError::Malformed { cid, error } => write!(f, "block {cid}: {error}"),
            WalkError::TooLarge => write!(f, "the DAG passes the walk's limits"),
        }
    }
}

impl std::error::Error for WalkError {}

/// The blocks of a DAG in walk order. A CID's DAG never changes, so both
/// sides can keep an index and reuse it for every challenge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DagIndex {
    root: Cid,
    blocks: Vec<Cid>,
}

impl DagIndex {
    /// Lists the DAG under `root` in depth-first pre-order: a block, then
    /// each of its links' subtrees in link order. A block reached twice
    /// keeps its first place. Blocks with an identity hash are skipped,
    /// because their bytes are in the CID and holding them proves nothing.
    ///
    /// Raw blocks are listed from their parent's link without being
    /// fetched, since a raw block has no links. Only dag-pb nodes are
    /// fetched, so a verifier reads the small index part of a file, not the
    /// file.
    pub async fn walk<S: BlockSource>(root: &Cid, source: &S, limits: WalkLimits) -> Result<DagIndex, WalkError> {
        let mut stack = vec![*root];
        let mut seen = HashSet::new();
        let mut blocks = Vec::new();
        let mut links = 0usize;
        while let Some(cid) = stack.pop() {
            if !seen.insert(cid) {
                continue;
            }
            if seen.len() > limits.max_blocks {
                return Err(WalkError::TooLarge);
            }
            let inline = cid.hash().code() == IDENTITY;
            if !inline {
                check_hash_supported(&cid)?;
                blocks.push(cid);
            }
            match cid.codec() {
                RAW => {}
                DAG_PB => {
                    let bytes = if inline { cid.hash().digest().to_vec() } else { fetch_checked(source, &cid).await? };
                    let node = dagpb::decode(&bytes).map_err(|error| WalkError::Malformed { cid, error })?;
                    links += node.links.len();
                    if links > limits.max_links {
                        return Err(WalkError::TooLarge);
                    }
                    // Pushed in reverse so the first link is walked first.
                    stack.extend(node.links.iter().rev().map(|l| l.cid));
                }
                other => {
                    return Err(WalkError::Unsupported { cid, what: format!("codec 0x{other:x}") });
                }
            }
        }
        Ok(DagIndex { root: *root, blocks })
    }

    pub fn root(&self) -> &Cid {
        &self.root
    }

    /// The blocks in walk order.
    pub fn blocks(&self) -> &[Cid] {
        &self.blocks
    }

    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

fn check_hash_supported(cid: &Cid) -> Result<(), WalkError> {
    let mh = cid.hash();
    if mh.code() == SHA2_256 && mh.size() == 32 {
        Ok(())
    } else {
        Err(WalkError::Unsupported { cid: *cid, what: format!("hash 0x{:x}", mh.code()) })
    }
}

/// True when `data` is the block `cid` names.
pub fn bytes_match(cid: &Cid, data: &[u8]) -> bool {
    let mh = cid.hash();
    match mh.code() {
        SHA2_256 => mh.size() == 32 && Sha256::digest(data).as_slice() == mh.digest(),
        IDENTITY => mh.digest() == data,
        _ => false,
    }
}

/// The CIDv1 of `data` under `codec`, hashed with SHA2-256.
pub fn cid_for(codec: u64, data: &[u8]) -> Cid {
    let digest = Sha256::digest(data);
    let mh = Multihash::<64>::wrap(SHA2_256, &digest).expect("a 32-byte digest fits in 64 bytes");
    Cid::new_v1(codec, mh)
}

async fn fetch_checked<S: BlockSource>(source: &S, cid: &Cid) -> Result<Vec<u8>, WalkError> {
    let data = source.block(cid).await.map_err(WalkError::Source)?.ok_or(WalkError::Missing(*cid))?;
    if data.len() > MAX_BLOCK_BYTES || !bytes_match(cid, &data) {
        return Err(WalkError::WrongBytes(*cid));
    }
    Ok(data)
}

/// Turns a seed into distinct indexes into a DAG of `len` blocks, in the
/// order they are drawn. Each draw hashes the seed with the root and a
/// counter, so the same challenge gives the same picks on both sides and a
/// new seed gives new ones. The root is in the hash so one seed picks
/// different places in each pinned DAG.
pub fn choose_indexes(root: &Cid, seed: &[u8; 32], len: usize, blocks: u32) -> Vec<usize> {
    let want = (blocks.min(MAX_CHALLENGE_BLOCKS) as usize).min(len);
    if want == len {
        return (0..len).collect();
    }
    let root_bytes = root.to_bytes();
    let mut picked = Vec::with_capacity(want);
    let mut taken = HashSet::with_capacity(want);
    let mut counter: u64 = 0;
    while picked.len() < want {
        let mut h = Sha256::new();
        h.update(SEED_DOMAIN);
        h.update(seed);
        h.update(&root_bytes);
        h.update(counter.to_be_bytes());
        let digest = h.finalize();
        counter += 1;
        let x = u64::from_be_bytes(digest[..8].try_into().expect("a SHA-256 digest has 8 bytes to spare"));
        // Multiply and shift instead of `x % len`: the bias is at most
        // len / 2^64 either way, and this needs no division.
        let index = ((u128::from(x) * len as u128) >> 64) as usize;
        if taken.insert(index) {
            picked.push(index);
        }
    }
    picked
}

/// Why a host could not answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnswerError {
    /// Listing the DAG failed. `Missing` here means the host lost part of
    /// the pin.
    Walk(WalkError),
    /// A chosen block is not in the host's store.
    Missing(Cid),
    /// The host's copy of a block no longer hashes to its CID: the disk
    /// corrupted it. Sending it would fail the check anyway.
    Corrupt(Cid),
    Source(SourceError),
}

impl fmt::Display for AnswerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AnswerError::Walk(e) => write!(f, "cannot list the DAG: {e}"),
            AnswerError::Missing(cid) => write!(f, "block {cid} is not held"),
            AnswerError::Corrupt(cid) => write!(f, "the held copy of {cid} is corrupt"),
            AnswerError::Source(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for AnswerError {}

/// The host's side: lists the DAG from its own store and returns the blocks
/// the seed chose. `local` must not fetch from the network (for Kubo, use
/// [`crate::KuboBlocks::offline`]), so a lost block shows up here as an
/// error for the operator instead of a quiet fetch.
pub async fn answer<S: BlockSource>(challenge: &Challenge, local: &S) -> Result<Answer, AnswerError> {
    let index = DagIndex::walk(&challenge.root, local, WalkLimits::default()).await.map_err(AnswerError::Walk)?;
    answer_with_index(challenge, &index, local).await
}

/// [`answer`] with an index the host kept from an earlier challenge.
pub async fn answer_with_index<S: BlockSource>(
    challenge: &Challenge,
    index: &DagIndex,
    local: &S,
) -> Result<Answer, AnswerError> {
    let mut blocks = Vec::new();
    for i in choose_indexes(&challenge.root, &challenge.seed, index.len(), challenge.blocks) {
        let cid = index.blocks[i];
        let data = local.block(&cid).await.map_err(AnswerError::Source)?.ok_or(AnswerError::Missing(cid))?;
        if !bytes_match(&cid, &data) {
            return Err(AnswerError::Corrupt(cid));
        }
        blocks.push(ProvenBlock { cid, data });
    }
    Ok(Answer { root: challenge.root, blocks })
}

/// The verifier's finding about one answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Held,
    Failed(Fault),
}

/// What was wrong with an answer. `position` is the place in the answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    WrongRoot {
        expected: Cid,
        got: Cid,
    },
    Late {
        allowed_ms: u64,
        took_ms: u64,
    },
    /// More blocks than the seed chose.
    TooMany {
        expected: usize,
        got: usize,
    },
    /// Fewer blocks than the seed chose; `cid` is the first one left out.
    Missing {
        position: usize,
        cid: Cid,
    },
    /// A CID that is not in the DAG at all.
    NotInDag {
        position: usize,
        cid: Cid,
    },
    /// A block of the DAG, but not the one the seed chose for this place.
    NotChosen {
        position: usize,
        expected: Cid,
        got: Cid,
    },
    /// Bytes that do not hash to the CID they came with.
    WrongBytes {
        position: usize,
        cid: Cid,
    },
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fault::WrongRoot { expected, got } => write!(f, "answered for {got}, challenged for {expected}"),
            Fault::Late { allowed_ms, took_ms } => write!(f, "answered in {took_ms} ms, allowed {allowed_ms} ms"),
            Fault::TooMany { expected, got } => write!(f, "{got} blocks, the seed chose {expected}"),
            Fault::Missing { position, cid } => write!(f, "block {position} ({cid}) is missing"),
            Fault::NotInDag { position, cid } => write!(f, "block {position} ({cid}) is not in the DAG"),
            Fault::NotChosen { position, expected, got } => {
                write!(f, "block {position} is {got}, the seed chose {expected}")
            }
            Fault::WrongBytes { position, cid } => write!(f, "block {position} does not hash to {cid}"),
        }
    }
}

/// The verifier's side: lists the DAG through `source` and checks the
/// answer. `answered_in` is the time from sending the challenge to having
/// the whole answer, as the verifier measured it.
///
/// An `Err` means the verifier could not check, for example because no
/// source had the DAG's inner nodes; that is not a failure by the host.
pub async fn verify<S: BlockSource>(
    challenge: &Challenge,
    answer: &Answer,
    answered_in: Duration,
    source: &S,
) -> Result<Verdict, WalkError> {
    let index = DagIndex::walk(&challenge.root, source, WalkLimits::default()).await?;
    Ok(verify_with_index(challenge, answer, answered_in, &index))
}

/// [`verify`] with an index the verifier kept from an earlier challenge.
pub fn verify_with_index(challenge: &Challenge, answer: &Answer, answered_in: Duration, index: &DagIndex) -> Verdict {
    use Verdict::Failed;
    if answer.root != challenge.root || index.root != challenge.root {
        return Failed(Fault::WrongRoot { expected: challenge.root, got: answer.root });
    }
    let took_ms = u64::try_from(answered_in.as_millis()).unwrap_or(u64::MAX);
    if took_ms > challenge.answer_within_ms {
        return Failed(Fault::Late { allowed_ms: challenge.answer_within_ms, took_ms });
    }
    let chosen = choose_indexes(&challenge.root, &challenge.seed, index.len(), challenge.blocks);
    if answer.blocks.len() > chosen.len() {
        return Failed(Fault::TooMany { expected: chosen.len(), got: answer.blocks.len() });
    }
    for (position, &i) in chosen.iter().enumerate() {
        let expected = index.blocks[i];
        let Some(block) = answer.blocks.get(position) else {
            return Failed(Fault::Missing { position, cid: expected });
        };
        if block.cid != expected {
            // Only reached on a failure, so the scan costs an honest host
            // nothing.
            if !index.blocks.contains(&block.cid) {
                return Failed(Fault::NotInDag { position, cid: block.cid });
            }
            return Failed(Fault::NotChosen { position, expected, got: block.cid });
        }
        if block.data.len() > MAX_BLOCK_BYTES || !bytes_match(&block.cid, &block.data) {
            return Failed(Fault::WrongBytes { position, cid: block.cid });
        }
    }
    Verdict::Held
}

/// Blocks held in memory: for tests, and for a verifier that already has
/// some of a DAG.
#[derive(Clone, Debug, Default)]
pub struct MemoryBlocks {
    blocks: std::collections::HashMap<Cid, Vec<u8>>,
}

impl MemoryBlocks {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores `data` as a raw block and returns its CID.
    pub fn put_raw(&mut self, data: &[u8]) -> Cid {
        let cid = cid_for(RAW, data);
        self.blocks.insert(cid, data.to_vec());
        cid
    }

    /// Stores a dag-pb node and returns its CID.
    pub fn put_dag_pb(&mut self, node: &dagpb::PbNode) -> Cid {
        let bytes = dagpb::encode(node);
        let cid = cid_for(DAG_PB, &bytes);
        self.blocks.insert(cid, bytes);
        cid
    }

    /// Stores bytes under any CID, checked or not, so tests can model a
    /// corrupt store.
    pub fn put_unchecked(&mut self, cid: Cid, data: Vec<u8>) {
        self.blocks.insert(cid, data);
    }

    pub fn remove(&mut self, cid: &Cid) -> Option<Vec<u8>> {
        self.blocks.remove(cid)
    }

    pub fn get(&self, cid: &Cid) -> Option<&Vec<u8>> {
        self.blocks.get(cid)
    }
}

impl BlockSource for MemoryBlocks {
    async fn block(&self, cid: &Cid) -> Result<Option<Vec<u8>>, SourceError> {
        Ok(self.blocks.get(cid).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dagpb::{PbLink, PbNode};

    fn link(cid: Cid, tsize: u64) -> PbLink {
        PbLink { cid, name: None, tsize: Some(tsize) }
    }

    /// A challenge's picks, from SHA-256 of the seed, the root and a
    /// counter. A host and a checker on other versions must pick the same
    /// blocks; the answer comes from the same steps in Python's hashlib.
    #[test]
    fn a_challenge_picks_the_known_answer() {
        let root = cid_for(RAW, b"");
        let seed: [u8; 32] = std::array::from_fn(|i| i as u8);
        assert_eq!(choose_indexes(&root, &seed, 1000, 8), [931, 922, 100, 202, 892, 597, 564, 95]);
    }

    /// A small UnixFS-shaped DAG: a dag-pb root over two dag-pb inner
    /// nodes and a raw leaf, with raw leaves below, one of them shared by
    /// both inner nodes the way a file with a repeated chunk shares it.
    struct Dag {
        store: MemoryBlocks,
        root: Cid,
        inner: [Cid; 2],
        leaves: Vec<Cid>,
    }

    fn dag() -> Dag {
        let mut store = MemoryBlocks::new();
        let leaves: Vec<Cid> = (0..7).map(|i| store.put_raw(format!("chunk {i}").as_bytes())).collect();
        let a = store.put_dag_pb(&PbNode {
            links: vec![link(leaves[0], 7), link(leaves[1], 7), link(leaves[2], 7)],
            data: Some(vec![8, 2]),
        });
        let b = store.put_dag_pb(&PbNode {
            links: vec![link(leaves[3], 7), link(leaves[1], 7), link(leaves[4], 7), link(leaves[5], 7)],
            data: Some(vec![8, 2]),
        });
        let root = store
            .put_dag_pb(&PbNode { links: vec![link(a, 21), link(b, 28), link(leaves[6], 7)], data: Some(vec![8, 2]) });
        Dag { store, root, inner: [a, b], leaves }
    }

    fn seed(n: u8) -> [u8; 32] {
        [n; 32]
    }

    #[tokio::test]
    async fn walk_lists_blocks_in_preorder_with_repeats_once() {
        let d = dag();
        let index = DagIndex::walk(&d.root, &d.store, WalkLimits::default()).await.unwrap();
        let l = &d.leaves;
        let expected = vec![d.root, d.inner[0], l[0], l[1], l[2], d.inner[1], l[3], l[4], l[5], l[6]];
        assert_eq!(index.blocks(), expected.as_slice());
    }

    #[tokio::test]
    async fn walk_reads_only_inner_nodes() {
        let mut d = dag();
        for leaf in d.leaves.clone() {
            d.store.remove(&leaf);
        }
        let index = DagIndex::walk(&d.root, &d.store, WalkLimits::default()).await.unwrap();
        assert_eq!(index.len(), 10);
    }

    #[test]
    fn seed_picks_are_distinct_repeatable_and_vary() {
        let root = cid_for(RAW, b"x");
        let a = choose_indexes(&root, &seed(1), 1000, 8);
        assert_eq!(a.len(), 8);
        assert_eq!(a.iter().collect::<HashSet<_>>().len(), 8);
        assert!(a.iter().all(|&i| i < 1000));
        assert_eq!(a, choose_indexes(&root, &seed(1), 1000, 8));
        assert_ne!(a, choose_indexes(&root, &seed(2), 1000, 8));
        assert_ne!(a, choose_indexes(&cid_for(RAW, b"y"), &seed(1), 1000, 8));
        assert_eq!(choose_indexes(&root, &seed(1), 5, 8), vec![0, 1, 2, 3, 4]);
        assert_eq!(choose_indexes(&root, &seed(1), 10_000, 1000).len(), MAX_CHALLENGE_BLOCKS as usize);
    }

    fn challenge(d: &Dag, n: u8, blocks: u32) -> Challenge {
        Challenge { root: d.root, seed: seed(n), blocks, answer_within_ms: 5_000 }
    }

    const FAST: Duration = Duration::from_millis(100);

    #[tokio::test]
    async fn an_honest_answer_passes() {
        let d = dag();
        for n in 0..20 {
            let c = challenge(&d, n, 3);
            let a = answer(&c, &d.store).await.unwrap();
            assert_eq!(a.blocks.len(), 3);
            assert_eq!(verify(&c, &a, FAST, &d.store).await.unwrap(), Verdict::Held);
        }
    }

    #[tokio::test]
    async fn the_verifier_needs_no_leaves() {
        let d = dag();
        let c = challenge(&d, 4, 4);
        let a = answer(&c, &d.store).await.unwrap();
        let mut inner_only = d.store.clone();
        for leaf in &d.leaves {
            inner_only.remove(leaf);
        }
        assert_eq!(verify(&c, &a, FAST, &inner_only).await.unwrap(), Verdict::Held);
    }

    #[tokio::test]
    async fn answers_survive_json() {
        let d = dag();
        let c = challenge(&d, 9, 3);
        let a = answer(&c, &d.store).await.unwrap();
        let c2: Challenge = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        let a2: Answer = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        assert_eq!((c2, a2), (c, a));
    }

    async fn honest(d: &Dag, n: u8, blocks: u32) -> (Challenge, Answer, DagIndex) {
        let c = challenge(d, n, blocks);
        let a = answer(&c, &d.store).await.unwrap();
        let index = DagIndex::walk(&d.root, &d.store, WalkLimits::default()).await.unwrap();
        (c, a, index)
    }

    fn failed(v: Verdict) -> Fault {
        match v {
            Verdict::Failed(f) => f,
            Verdict::Held => panic!("expected a failure"),
        }
    }

    #[tokio::test]
    async fn a_wrong_block_fails() {
        let d = dag();
        let (c, mut a, index) = honest(&d, 1, 3).await;
        a.blocks[1].data.push(0);
        let fault = failed(verify_with_index(&c, &a, FAST, &index));
        assert_eq!(fault, Fault::WrongBytes { position: 1, cid: a.blocks[1].cid });
    }

    #[tokio::test]
    async fn a_block_not_in_the_dag_fails_even_with_matching_bytes() {
        let d = dag();
        let (c, mut a, index) = honest(&d, 2, 3).await;
        let stranger = b"not part of this file".to_vec();
        a.blocks[0] = ProvenBlock { cid: cid_for(RAW, &stranger), data: stranger };
        let fault = failed(verify_with_index(&c, &a, FAST, &index));
        assert_eq!(fault, Fault::NotInDag { position: 0, cid: a.blocks[0].cid });
    }

    #[tokio::test]
    async fn a_block_of_the_dag_the_seed_did_not_choose_fails() {
        let d = dag();
        let (c, mut a, index) = honest(&d, 3, 3).await;
        let chosen: HashSet<Cid> = a.blocks.iter().map(|b| b.cid).collect();
        let other = *index.blocks().iter().find(|cid| !chosen.contains(cid)).unwrap();
        let expected = a.blocks[2].cid;
        a.blocks[2] = ProvenBlock { cid: other, data: d.store.get(&other).unwrap().clone() };
        let fault = failed(verify_with_index(&c, &a, FAST, &index));
        assert_eq!(fault, Fault::NotChosen { position: 2, expected, got: other });
    }

    #[tokio::test]
    async fn a_missing_block_fails() {
        let d = dag();
        let (c, mut a, index) = honest(&d, 5, 3).await;
        let dropped = a.blocks.pop().unwrap();
        let fault = failed(verify_with_index(&c, &a, FAST, &index));
        assert_eq!(fault, Fault::Missing { position: 2, cid: dropped.cid });
    }

    #[tokio::test]
    async fn extra_blocks_late_answers_and_wrong_roots_fail() {
        let d = dag();
        let (c, a, index) = honest(&d, 6, 3).await;

        let mut extra = a.clone();
        extra.blocks.push(a.blocks[0].clone());
        assert_eq!(failed(verify_with_index(&c, &extra, FAST, &index)), Fault::TooMany { expected: 3, got: 4 });

        let late = failed(verify_with_index(&c, &a, Duration::from_secs(6), &index));
        assert_eq!(late, Fault::Late { allowed_ms: 5_000, took_ms: 6_000 });

        let mut other_root = a.clone();
        other_root.root = d.inner[0];
        assert!(matches!(failed(verify_with_index(&c, &other_root, FAST, &index)), Fault::WrongRoot { .. }));
    }

    #[tokio::test]
    async fn a_host_that_lost_a_block_cannot_answer() {
        let d = dag();
        // Find a seed whose picks include a leaf, then drop that leaf.
        for n in 0..=255 {
            let c = challenge(&d, n, 2);
            let a = answer(&c, &d.store).await.unwrap();
            let Some(leaf) = a.blocks.iter().map(|b| b.cid).find(|cid| d.leaves.contains(cid)) else {
                continue;
            };
            let mut lossy = d.store.clone();
            lossy.remove(&leaf);
            assert_eq!(answer(&c, &lossy).await, Err(AnswerError::Missing(leaf)));

            let mut corrupt = d.store.clone();
            corrupt.put_unchecked(leaf, b"bit rot".to_vec());
            assert_eq!(answer(&c, &corrupt).await, Err(AnswerError::Corrupt(leaf)));
            return;
        }
        panic!("no seed picked a leaf");
    }

    #[tokio::test]
    async fn a_missing_or_altered_inner_node_stops_the_walk() {
        let d = dag();
        let c = challenge(&d, 7, 3);
        let a = answer(&c, &d.store).await.unwrap();

        let mut lossy = d.store.clone();
        lossy.remove(&d.inner[1]);
        assert_eq!(verify(&c, &a, FAST, &lossy).await, Err(WalkError::Missing(d.inner[1])));
        assert!(matches!(answer(&c, &lossy).await, Err(AnswerError::Walk(WalkError::Missing(_)))));

        let mut lying = d.store.clone();
        lying.put_unchecked(d.inner[0], dagpb::encode(&PbNode { links: vec![], data: Some(vec![8, 2]) }));
        assert_eq!(verify(&c, &a, FAST, &lying).await, Err(WalkError::WrongBytes(d.inner[0])));
    }

    #[tokio::test]
    async fn walk_limits_hold() {
        let d = dag();
        let tight = WalkLimits { max_blocks: 4, max_links: 100 };
        assert_eq!(DagIndex::walk(&d.root, &d.store, tight).await, Err(WalkError::TooLarge));
        let few_links = WalkLimits { max_blocks: 100, max_links: 5 };
        assert_eq!(DagIndex::walk(&d.root, &d.store, few_links).await, Err(WalkError::TooLarge));
    }

    #[tokio::test]
    async fn unsupported_codecs_are_refused() {
        let store = MemoryBlocks::new();
        let cbor = cid_for(0x71, b"{}");
        assert!(matches!(
            DagIndex::walk(&cbor, &store, WalkLimits::default()).await,
            Err(WalkError::Unsupported { .. })
        ));
    }
}
