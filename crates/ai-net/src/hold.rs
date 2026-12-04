//! `/6529/ai/1/hold`: the proof of holding of the specification's section
//! 1.4, between two computers on the network.
//!
//! The requester sends a [`Request`](crate::services::Request) whose call is a [`HoldCall`]: the
//! challenge (a root CID, a 32-byte seed it drew at random, a block count
//! and a deadline), and whether it needs the DAG's nodes. The provider
//! lists the DAG from its own store, never the network, and answers with
//! one `block` frame per block the seed chose, in order, then `answered`.
//! The requester's clock runs from sending the challenge to `answered`.
//!
//! To check that each block is the one the seed chose, the requester needs
//! the DAG's walk order, which its dag-pb nodes give. A requester that has
//! not checked this root before asks for them: after `answered`, the
//! provider sends every dag-pb node it read in `nodes` frames, then `end`.
//! Each node is checked against its CID as the requester walks the DAG, so
//! a provider can't change the order: the root's CID fixes every node. The
//! nodes come after the answer, so the time they take is not counted, and
//! the provider learns the seed no sooner than with a requester that kept
//! the order from before. The requester keeps the order of up to 16 DAGs.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ai_storage::proof::{bytes_match, MAX_BLOCK_BYTES};
use ai_storage::{
    answer_with_index, verify_with_index, Answer as HoldAnswer, BlockSource, Challenge, DagIndex, MemoryBlocks,
    ProvenBlock, SourceError, Verdict, WalkError, WalkLimits,
};
use cid::Cid;
use libp2p::{PeerId, Stream, StreamProtocol};
use serde::{Deserialize, Serialize};

use crate::frames::RefuseCode;
use crate::host::{lock, Counters, Inner, Waiting};
use crate::services::{
    admit, check, open_stream, read_request, request, requires_account, Answer, BoxFuture, RemoteError, IPFS,
};
use crate::signed::random32;
use crate::wire::{read_frame, write_frame, WireError};
use crate::Net;

/// `/6529/ai/1/hold`.
pub const HOLD_PROTOCOL: StreamProtocol = StreamProtocol::new("/6529/ai/1/hold");

/// The longest deadline a challenge may set: 5 minutes.
pub const MAX_HOLD_WITHIN_MS: u64 = 300_000;
/// The most bytes of dag-pb nodes a provider sends after an answer. A DAG
/// with more can't be checked without the order from an earlier check.
pub const MAX_NODES_BYTES: usize = 64 << 20;
/// The largest frame: one block of up to 2 MiB in base64, or 2 MiB of
/// nodes with their CIDs.
const MAX_HOLD_FRAME: usize = 4 << 20;
/// Nodes' bytes in one `nodes` frame.
const NODES_PER_FRAME: usize = 2 << 20;
/// The largest request: a challenge and a proof.
pub(crate) const MAX_HOLD_REQUEST: usize = 64 << 10;
/// DAGs with more blocks than this aren't kept for a later check.
const MAX_KEPT_INDEX: usize = 100_000;

/// The call on `/hold`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HoldCall {
    pub challenge: Challenge,
    /// Send the DAG's dag-pb nodes after the answer.
    #[serde(default)]
    pub nodes: bool,
}

/// A frame from the provider on `/hold`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "frame", rename_all = "camelCase")]
pub enum HoldFrame {
    /// Its lists or limits refused the requester, or it doesn't make the
    /// IPFS offer on the network now.
    Refused { code: RefuseCode, reason: String },
    /// It can't answer: the root isn't pinned here, or a block of it is
    /// missing or corrupt in its store.
    Failed { reason: String },
    /// One block the seed chose, in the order chosen.
    Block(ProvenBlock),
    /// The answer is complete.
    Answered { blocks: u32 },
    /// dag-pb nodes of the DAG, in the order the provider read them.
    Nodes { blocks: Vec<ProvenBlock> },
    /// No more nodes. `complete` is false when the DAG's nodes passed
    /// [`MAX_NODES_BYTES`] and some were left out.
    End { complete: bool },
}

/// How a provider answers wrong in a test, so the test can show the
/// requester's check catching it.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldTamper {
    /// In the first chosen block's place, another block of the DAG, which
    /// the seed didn't choose.
    WrongBlock,
    /// Waits this long before the answer.
    Late(Duration),
}

/// What reads the blocks of this computer's IPFS pins: Kubo, offline.
pub trait HoldBlocks: Send + Sync {
    /// Whether this computer pins `root`.
    fn pinned(&self, root: &Cid) -> bool;

    /// A block from this computer's own store, never from the network:
    /// `None` when the store doesn't have it.
    fn block<'a>(&'a self, cid: &'a Cid) -> BoxFuture<'a, Result<Option<Vec<u8>>, String>>;
}

/// The provider's store as a block source, keeping the blocks it returns
/// when asked to: during the walk, those are the DAG's dag-pb nodes.
struct Local<'a> {
    blocks: &'a dyn HoldBlocks,
    kept: Option<Mutex<Kept>>,
}

#[derive(Default)]
struct Kept {
    blocks: Vec<ProvenBlock>,
    bytes: usize,
    over: bool,
}

impl BlockSource for Local<'_> {
    async fn block(&self, cid: &Cid) -> Result<Option<Vec<u8>>, SourceError> {
        let got = self.blocks.block(cid).await.map_err(SourceError)?;
        if let (Some(kept), Some(data)) = (&self.kept, &got) {
            let mut k = kept.lock().unwrap_or_else(|e| e.into_inner());
            if k.bytes + data.len() > MAX_NODES_BYTES {
                k.over = true;
            } else if !k.over {
                k.bytes += data.len();
                k.blocks.push(ProvenBlock { cid: *cid, data: data.clone() });
            }
        }
        Ok(got)
    }
}

/// The DAGs a requester checked, by root, oldest first out.
#[derive(Default)]
pub(crate) struct IndexCache {
    map: HashMap<Cid, Arc<DagIndex>>,
    order: VecDeque<Cid>,
}

impl IndexCache {
    const MAX: usize = 16;

    fn get(&self, root: &Cid) -> Option<Arc<DagIndex>> {
        self.map.get(root).cloned()
    }

    fn insert(&mut self, index: Arc<DagIndex>) {
        if index.len() > MAX_KEPT_INDEX || self.map.contains_key(index.root()) {
            return;
        }
        while self.order.len() >= Self::MAX {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
        self.order.push_back(*index.root());
        self.map.insert(*index.root(), index);
    }
}

async fn send(stream: &mut Stream, f: &HoldFrame) -> bool {
    write_frame(stream, f, MAX_HOLD_FRAME).await.is_ok()
}

/// Answers one challenge from `peer`.
pub(crate) async fn serve(inner: Arc<Inner>, peer: PeerId, mut stream: Stream, waiting: Waiting) {
    let req = match read_request::<HoldCall>(&mut stream, MAX_HOLD_REQUEST).await {
        Ok(r) => r,
        Err(e) => {
            log::debug!("network: {peer}'s challenge: {e}");
            return;
        }
    };
    let refused = |a: Answer| match a {
        Answer::Refused { code, reason } => {
            Counters::add(&inner.ext.counts.refused);
            log::info!("network: refused {peer}'s challenge: {}: {reason}", code.as_str());
            HoldFrame::Refused { code, reason }
        }
        _ => HoldFrame::Failed { reason: "the provider can't answer".into() },
    };
    let who = match check(&inner, &peer, &req, IPFS) {
        Ok(w) => w,
        Err(a) => {
            send(&mut stream, &refused(a)).await;
            return;
        }
    };
    let permit = match admit(&inner, &who) {
        Ok(p) => p,
        Err(a) => {
            send(&mut stream, &refused(a)).await;
            return;
        }
    };
    drop(waiting);
    let Some(blocks) = lock(&inner.ext.services).hold.clone() else { return };
    let c = &req.call.challenge;
    let fail = |reason: String| {
        Counters::add(&inner.ext.counts.holds_failed);
        log::info!("network: no proof of holding {} for {}: {reason}", c.root, who.describe());
        HoldFrame::Failed { reason }
    };
    if c.blocks == 0 || c.blocks > ai_storage::proof::MAX_CHALLENGE_BLOCKS || c.answer_within_ms > MAX_HOLD_WITHIN_MS {
        let reason = format!(
            "a challenge asks for 1 to {} blocks within at most {MAX_HOLD_WITHIN_MS} ms",
            ai_storage::proof::MAX_CHALLENGE_BLOCKS
        );
        send(&mut stream, &HoldFrame::Failed { reason }).await;
        return;
    }
    if !blocks.pinned(&c.root) {
        send(&mut stream, &fail(format!("{} is not pinned here", c.root))).await;
        return;
    }
    let walker = Local { blocks: &*blocks, kept: req.call.nodes.then(|| Mutex::new(Kept::default())) };
    let index = match DagIndex::walk(&c.root, &walker, WalkLimits::default()).await {
        Ok(i) => i,
        Err(e) => {
            send(&mut stream, &fail(format!("cannot list {} from this computer's store: {e}", c.root))).await;
            return;
        }
    };
    let reader = Local { blocks: &*blocks, kept: None };
    let HoldAnswer { blocks: mut chosen, .. } = match answer_with_index(c, &index, &reader).await {
        Ok(a) => a,
        Err(e) => {
            send(&mut stream, &fail(e.to_string())).await;
            return;
        }
    };
    let tamper = *lock(&inner.ext.hold_tamper);
    match tamper {
        Some(HoldTamper::WrongBlock) => {
            let other = index.blocks().iter().find(|cid| !chosen.iter().any(|b| b.cid == **cid)).copied();
            if let (Some(cid), Some(first)) = (other, chosen.first_mut()) {
                if let Ok(Some(data)) = blocks.block(&cid).await {
                    *first = ProvenBlock { cid, data };
                }
            }
        }
        Some(HoldTamper::Late(d)) => tokio::time::sleep(d).await,
        None => {}
    }
    let n = chosen.len() as u32;
    for b in chosen {
        if !send(&mut stream, &HoldFrame::Block(b)).await {
            return;
        }
    }
    if !send(&mut stream, &HoldFrame::Answered { blocks: n }).await {
        return;
    }
    Counters::add(&inner.ext.counts.holds_answered);
    log::info!("network: answered a challenge for {} from {} with {n} blocks", c.root, who.describe());
    if let Some(kept) = walker.kept {
        let kept = kept.into_inner().unwrap_or_else(|e| e.into_inner());
        let mut frame = Vec::new();
        let mut bytes = 0;
        for b in kept.blocks {
            if bytes + b.data.len() > NODES_PER_FRAME && !frame.is_empty() {
                if !send(&mut stream, &HoldFrame::Nodes { blocks: std::mem::take(&mut frame) }).await {
                    return;
                }
                bytes = 0;
            }
            bytes += b.data.len();
            frame.push(b);
        }
        if !frame.is_empty() && !send(&mut stream, &HoldFrame::Nodes { blocks: frame }).await {
            return;
        }
        send(&mut stream, &HoldFrame::End { complete: !kept.over }).await;
    }
    let _ = futures::io::AsyncWriteExt::close(&mut stream).await;
    drop(permit);
}

/// What the requester found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum HoldVerdict {
    /// Every block was the one the seed chose, its bytes hashed to its CID,
    /// and the answer came in time.
    Held,
    /// The provider couldn't answer, or its answer failed a check.
    Failed,
    /// This computer couldn't check: the DAG uses a format the walk doesn't
    /// take, or is too large.
    Unchecked,
}

/// Where the requester's order of the DAG's blocks came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum OrderFrom {
    /// The nodes the provider sent after this answer.
    Provider,
    /// An earlier check of the same root on this computer.
    Earlier,
}

/// One proof of holding, as the requester checked it.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct HoldReport {
    /// The provider's peer ID.
    pub provider: String,
    pub root: String,
    /// The seed this computer drew, 64 hex digits.
    pub seed: String,
    /// Blocks asked for, and blocks the provider sent.
    pub asked: u32,
    pub answered: u32,
    /// From sending the challenge to the end of the answer, and the
    /// deadline.
    pub took_ms: u64,
    pub allowed_ms: u64,
    pub verdict: HoldVerdict,
    /// Why it failed or wasn't checked.
    #[cfg_attr(feature = "ts", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[cfg_attr(feature = "ts", ts(optional))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_from: Option<OrderFrom>,
    /// Blocks in the DAG, once its order is known.
    pub dag_blocks: u64,
}

fn hex(b: &[u8; 32]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Net {
    /// Makes this computer answer challenges wrong, for tests of the
    /// requester's check.
    #[doc(hidden)]
    pub fn tamper_holds(&self, how: Option<HoldTamper>) {
        *lock(&self.inner.ext.hold_tamper) = how;
    }

    /// Challenges `provider` to prove it holds `root`: `blocks` blocks
    /// chosen by a seed drawn here, within `within`, and checks the answer.
    ///
    /// # Errors
    ///
    /// The provider is out of reach, refused, or the stream broke. A
    /// provider that can't answer, or answers wrong or late, gives a report
    /// whose verdict is `failed`.
    pub async fn check_hold(
        &self,
        provider: PeerId,
        root: Cid,
        blocks: u32,
        within: Duration,
    ) -> Result<HoldReport, RemoteError> {
        let inner = &self.inner;
        let seed = random32().map_err(RemoteError::Broken)?;
        let within_ms = u64::try_from(within.as_millis()).unwrap_or(MAX_HOLD_WITHIN_MS).clamp(1, MAX_HOLD_WITHIN_MS);
        let blocks = blocks.clamp(1, ai_storage::proof::MAX_CHALLENGE_BLOCKS);
        let challenge = Challenge { root, seed, blocks, answer_within_ms: within_ms };
        let earlier = lock(&inner.ext.indexes).get(&root);
        let call = HoldCall { challenge: challenge.clone(), nodes: earlier.is_none() };
        let req = request(inner, &provider, call, requires_account(inner, &provider))?;
        let mut stream = open_stream(inner, &provider, HOLD_PROTOCOL).await?;
        Counters::add(&inner.ext.counts.holds_checked);
        let mut report = HoldReport {
            provider: provider.to_string(),
            root: root.to_string(),
            seed: hex(&seed),
            asked: blocks,
            answered: 0,
            took_ms: 0,
            allowed_ms: within_ms,
            verdict: HoldVerdict::Failed,
            detail: None,
            order_from: None,
            dag_blocks: 0,
        };
        let sent = Instant::now();
        write_frame(&mut stream, &req, MAX_HOLD_REQUEST)
            .await
            .map_err(|e| RemoteError::Broken(format!("sending the challenge: {e}")))?;
        // A late answer is still read, so the report can say how late.
        let read_until = tokio::time::Instant::now() + within + Duration::from_secs(60);
        let mut got = Vec::new();
        loop {
            match next(&mut stream, read_until).await? {
                HoldFrame::Block(b) if got.len() < blocks as usize + 1 => got.push(b),
                HoldFrame::Block(_) => return Err(RemoteError::Broken("more blocks than the seed chose".into())),
                HoldFrame::Answered { .. } => break,
                HoldFrame::Refused { code, reason } => return Err(RemoteError::Refused { code, reason }),
                HoldFrame::Failed { reason } => {
                    report.took_ms = sent.elapsed().as_millis() as u64;
                    report.detail = Some(format!("the provider couldn't answer: {reason}"));
                    return Ok(report);
                }
                _ => return Err(RemoteError::Broken("a frame out of order before the answer".into())),
            }
        }
        let took = sent.elapsed();
        report.took_ms = took.as_millis() as u64;
        report.answered = got.len() as u32;
        let index = match earlier {
            Some(index) => {
                report.order_from = Some(OrderFrom::Earlier);
                index
            }
            None => {
                let (nodes, complete) = read_nodes(&mut stream).await?;
                report.order_from = Some(OrderFrom::Provider);
                match DagIndex::walk(&root, &nodes, WalkLimits::default()).await {
                    Ok(index) => {
                        let index = Arc::new(index);
                        lock(&inner.ext.indexes).insert(index.clone());
                        index
                    }
                    Err(e @ (WalkError::Missing(_) | WalkError::WrongBytes(_))) if complete => {
                        report.detail = Some(format!("the provider didn't send the DAG's own nodes whole: {e}"));
                        return Ok(report);
                    }
                    Err(e) => {
                        report.verdict = HoldVerdict::Unchecked;
                        report.detail = Some(if complete {
                            format!("this computer can't list the DAG: {e}")
                        } else {
                            format!(
                                "the DAG's nodes are over {} MiB, so the provider sent part: {e}",
                                MAX_NODES_BYTES >> 20
                            )
                        });
                        return Ok(report);
                    }
                }
            }
        };
        let _ = futures::io::AsyncWriteExt::close(&mut stream).await;
        report.dag_blocks = index.len() as u64;
        let answer = HoldAnswer { root, blocks: got };
        match verify_with_index(&challenge, &answer, took, &index) {
            Verdict::Held => report.verdict = HoldVerdict::Held,
            Verdict::Failed(fault) => report.detail = Some(fault.to_string()),
        }
        Ok(report)
    }
}

async fn next(stream: &mut Stream, until: tokio::time::Instant) -> Result<HoldFrame, RemoteError> {
    match tokio::time::timeout_at(until, read_frame::<_, HoldFrame>(stream, MAX_HOLD_FRAME)).await {
        Ok(Ok(f)) => Ok(f),
        Ok(Err(WireError::Closed)) => Err(RemoteError::Broken("the provider closed the stream".into())),
        Ok(Err(e)) => Err(RemoteError::Broken(format!("the provider's answer: {e}"))),
        Err(_) => Err(RemoteError::Broken("the provider sent nothing more in time".into())),
    }
}

/// The nodes after an answer, each kept only when it hashes to its CID.
async fn read_nodes(stream: &mut Stream) -> Result<(MemoryBlocks, bool), RemoteError> {
    let until = tokio::time::Instant::now() + Duration::from_secs(120);
    let mut nodes = MemoryBlocks::new();
    let mut bytes = 0usize;
    loop {
        match next(stream, until).await? {
            HoldFrame::Nodes { blocks } => {
                for b in blocks {
                    bytes += b.data.len();
                    if bytes > MAX_NODES_BYTES + MAX_BLOCK_BYTES {
                        return Err(RemoteError::Broken(format!("over {} MiB of nodes", MAX_NODES_BYTES >> 20)));
                    }
                    if bytes_match(&b.cid, &b.data) {
                        nodes.put_unchecked(b.cid, b.data);
                    }
                }
            }
            HoldFrame::End { complete } => return Ok((nodes, complete)),
            _ => return Err(RemoteError::Broken("a frame out of order among the nodes".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_have_their_names() {
        let b = ProvenBlock { cid: ai_storage::proof::cid_for(ai_storage::proof::RAW, b"x"), data: b"x".to_vec() };
        let t = serde_json::to_value(HoldFrame::Block(b.clone())).unwrap();
        assert_eq!(t["frame"], "block");
        assert_eq!(t["data"], "eA==");
        let back: HoldFrame = serde_json::from_value(t).unwrap();
        assert_eq!(back, HoldFrame::Block(b));
        let end: HoldFrame = serde_json::from_str(r#"{"frame":"end","complete":true}"#).unwrap();
        assert_eq!(end, HoldFrame::End { complete: true });
    }

    #[test]
    fn the_cache_keeps_the_newest_16() {
        let mut c = IndexCache::default();
        let mut store = MemoryBlocks::new();
        let roots: Vec<Cid> = (0..20).map(|i| store.put_raw(format!("block {i}").as_bytes())).collect();
        futures::executor::block_on(async {
            for r in &roots {
                c.insert(Arc::new(DagIndex::walk(r, &store, WalkLimits::default()).await.unwrap()));
            }
        });
        assert!(c.get(&roots[0]).is_none() && c.get(&roots[3]).is_none());
        assert!(c.get(&roots[4]).is_some() && c.get(&roots[19]).is_some());
    }
}
