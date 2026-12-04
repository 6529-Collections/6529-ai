//! What the three protocols for the offers beside inference share: VM and
//! hosting sessions (`/6529/ai/1/session`), proofs of holding
//! (`/6529/ai/1/hold`) and the egress tunnel (`/6529/ai/1/egress`).
//!
//! - The service sets [`NetServices`]: which of the four offers this
//!   computer makes on the network, and what runs each one here. The
//!   provider document names those offers beside inference.
//! - A request is one JSON frame, [`Request`]: the protocol's version, a
//!   nonce, the call, the requester's proof of its account when the
//!   provider's document asks for one, and on `/session` a proof for each
//!   session the call names ([`crate::session`]). The account proof signs
//!   the nonce as an inference proof signs the request ID, so it holds for
//!   one request between two peers.
//! - The provider checks the requester as it checks one for inference: the
//!   denylists, the allowlists, `require_account`, and the limits on
//!   requests at once and a minute, counted apart from inference's.
//! - The answer is one JSON frame, [`Answer`], except on `/hold`, whose
//!   frames carry blocks. After [`Answer::Open`], the stream carries bytes:
//!   a session's port, or one connection through the egress tunnel.

use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use ai_keys::{keccak256, Address};
use futures::io::{AsyncRead as FutRead, AsyncWrite as FutWrite, AsyncWriteExt as _};
use futures::StreamExt;
use libp2p::{PeerId, Stream, StreamProtocol};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::ReadBuf;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;

use crate::egress::{EgressHost, EGRESS_PROTOCOL};
use crate::frames::{RefuseCode, RequesterProof, VERSION};
use crate::hold::{HoldBlocks, IndexCache, HOLD_PROTOCOL};
use crate::host::{inbound_slot, lock, unadmitted, Inner, Serving};
use crate::policy::{Limiter, Permit};
use crate::session::{SessionHost, SessionProof, SESSION_PROTOCOL};
use crate::signed::{hex32, parse32, random32};
use crate::wire::{read_frame, write_frame, WireError};

/// The VM offer, as a provider document names it.
pub const VM: &str = "vm";
/// The hosting offer.
pub const HOSTING: &str = "hosting";
/// The IPFS offer.
pub const IPFS: &str = "ipfs";
/// The internet access offer.
pub const INTERNET_ACCESS: &str = "internet-access";
/// The offers beside inference that a computer can make on the network.
pub const SERVICE_OFFERS: [&str; 4] = [VM, HOSTING, IPFS, INTERNET_ACCESS];

/// A future that a trait object returns.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A byte stream both ways, as tokio reads and writes it.
pub trait Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}

impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Io for T {}

/// A boxed [`Io`]: a session's port, or a connection through the egress
/// tunnel.
pub type BoxIo = Box<dyn Io>;

/// What this computer serves on the network beside inference. The service
/// sets it, and sets it again when an offer starts or stops.
#[derive(Clone, Default)]
pub struct NetServices {
    /// The offers the provider document names beside inference: any of
    /// [`SERVICE_OFFERS`]. A request for an offer not listed is refused.
    pub offers: Vec<String>,
    /// Runs VM and hosting sessions for others.
    pub sessions: Option<Arc<dyn SessionHost>>,
    /// Reads the blocks of this computer's IPFS pins, for proofs of holding.
    pub hold: Option<Arc<dyn HoldBlocks>>,
    /// This computer's internet access proxy, for others' egress tunnels.
    pub egress: Option<Arc<dyn EgressHost>>,
    /// This computer's Kubo, whose addresses the document gives while it
    /// names the IPFS offer, so other computers' Kubo can fetch from it.
    pub ipfs: Option<IpfsPeer>,
    /// The isolation each of `vm` and `hosting` runs its sessions in, as
    /// the document's `isolation` gives it while it names the offer.
    pub isolation: std::collections::BTreeMap<String, u8>,
}

/// This computer's Kubo as a provider document names it: its peer ID,
/// which differs from this computer's peer ID on the network, and where it
/// takes connections from other IPFS peers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IpfsPeer {
    /// Kubo's own peer ID.
    pub peer: String,
    /// Kubo's swarm port, for TCP and QUIC.
    pub port: u16,
    /// The addresses Kubo announces, such as `/ip4/203.0.113.7/tcp/4001`.
    /// Empty when it announces none; the document's own addresses then
    /// give the hosts.
    pub announce: Vec<String>,
}

impl IpfsPeer {
    /// The multiaddrs a provider document gives for this Kubo, each ending
    /// in `/p2p/<Kubo's peer ID>`, at most [`crate::doc::MAX_ADDRS`]:
    /// the announced addresses, or else each of `doc_addrs`, the
    /// document's addresses for the network, with Kubo's port in place of
    /// the network's. Kubo runs on the same computer and listens on every
    /// address, so the hosts that reach the network reach it too, where
    /// nothing in between blocks its port. Empty when the peer ID doesn't
    /// read.
    pub fn addrs(&self, doc_addrs: &[String]) -> Vec<String> {
        use libp2p::multiaddr::Protocol;
        use libp2p::Multiaddr;
        let Ok(peer) = self.peer.parse::<PeerId>() else { return Vec::new() };
        let hosts: Vec<Multiaddr> = if self.announce.is_empty() {
            doc_addrs
                .iter()
                .filter_map(|a| a.parse::<Multiaddr>().ok())
                .map(|a| {
                    a.iter()
                        .map(|p| match p {
                            Protocol::Tcp(_) => Protocol::Tcp(self.port),
                            Protocol::Udp(_) => Protocol::Udp(self.port),
                            p => p,
                        })
                        .collect()
                })
                .collect()
        } else {
            self.announce.iter().filter_map(|a| a.parse().ok()).collect()
        };
        let mut out: Vec<String> = Vec::new();
        for host in hosts {
            let mut a: Multiaddr = host.iter().filter(|p| !matches!(p, Protocol::P2p(_))).collect();
            a.push(Protocol::P2p(peer));
            let a = a.to_string();
            if !out.contains(&a) {
                out.push(a);
            }
            if out.len() == crate::doc::MAX_ADDRS {
                break;
            }
        }
        out
    }
}

impl NetServices {
    /// Whether the offer is listed and something here runs it.
    pub fn makes(&self, offer: &str) -> bool {
        let runs = match offer {
            VM | HOSTING => self.sessions.is_some(),
            IPFS => self.hold.is_some(),
            INTERNET_ACCESS => self.egress.is_some(),
            _ => false,
        };
        runs && self.offers.iter().any(|o| o == offer)
    }
}

/// Who sent a request: its peer, and its account when it proved one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Requester {
    pub peer: PeerId,
    pub account: Option<Address>,
    /// The key it proved the account with.
    pub(crate) proved: Option<ProvedKey>,
}

/// The key a requester proved its account with, under which authorization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProvedKey {
    pub account: Address,
    pub key: [u8; 32],
    pub auth_version: u64,
}

/// Checks `proof` for the request or nonce `id` from `peer`: it checks, and
/// no newer authorization known here leaves its key out. A newer
/// authorization than any known here counts from now on.
///
/// # Errors
///
/// Why the proof doesn't count, in words the requester sees.
pub(crate) fn prove(inner: &Inner, proof: &RequesterProof, id: &[u8; 32], peer: &PeerId) -> Result<ProvedKey, String> {
    let p = proof.verify(&inner.net, id, &inner.local_peer, peer)?;
    lock(&inner.book).check_proof(&proof.grant, &p.grant, &p.key, crate::host::now_ms())?;
    Ok(ProvedKey { account: p.grant.account, key: p.key, auth_version: p.grant.auth_version })
}

/// Resolves, with the reason, once a newer authorization known here leaves
/// out the key a requester proved its account with; never for one that
/// proved none. A stream that the proof opened ends then.
pub(crate) fn until_revoked(inner: Arc<Inner>, proved: Option<ProvedKey>) -> BoxFuture<'static, String> {
    Box::pin(async move {
        let Some(k) = proved else { return std::future::pending().await };
        let mut newer = lock(&inner.book).newer_grants();
        loop {
            if let Some(why) = lock(&inner.book).revoked(&k.account, &k.key, k.auth_version) {
                return why;
            }
            if newer.changed().await.is_err() {
                return std::future::pending().await;
            }
        }
    })
}

/// A stream that ends once `cut` resolves: a read then finds its end, and
/// a write fails. Whatever copies it stops as it stops at a closed
/// connection.
pub(crate) struct Cut<S> {
    io: S,
    cut: BoxFuture<'static, String>,
    done: bool,
}

impl<S> Cut<S> {
    pub(crate) fn new(io: S, cut: BoxFuture<'static, String>) -> Cut<S> {
        Cut { io, cut, done: false }
    }

    fn cut(&mut self, cx: &mut Context<'_>) -> bool {
        if !self.done {
            if let Poll::Ready(why) = self.cut.as_mut().poll(cx) {
                log::info!("network: closing a stream: {why}");
                self.done = true;
            }
        }
        self.done
    }
}

impl<S: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for Cut<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if self.cut(cx) {
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl<S: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for Cut<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        if self.cut(cx) {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

impl Requester {
    /// 20 hex digits that name the requester: of its account when it proved
    /// one, else of its peer. A provider counts a requester's streams to
    /// sessions' ports by it, and names a VM host's egress tunnels with it.
    pub fn tag(&self) -> String {
        let h = match &self.account {
            Some(a) => keccak256(format!("6529.AI.Owner.v1 account {a}").as_bytes()),
            None => {
                let mut b = b"6529.AI.Owner.v1 peer ".to_vec();
                b.extend_from_slice(&self.peer.to_bytes());
                keccak256(&b)
            }
        };
        hex32(&h)[2..22].to_string()
    }

    /// In words, for the page and the log: the account, or the peer.
    pub fn describe(&self) -> String {
        match &self.account {
            Some(a) => format!("account {a}"),
            None => format!("peer {}", self.peer),
        }
    }
}

/// A request on `/session`, `/hold` or `/egress`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request<C> {
    pub version: u32,
    /// 32 random bytes, `0x` hex, which the requester's proof signs.
    pub nonce: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requester: Option<RequesterProof>,
    /// On `/session`, one proof for each session the call names, in its
    /// order: that the requester holds the session's secret.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<SessionProof>,
    pub call: C,
}

/// A provider's answer on `/session` and `/egress`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "camelCase", deny_unknown_fields)]
pub enum Answer {
    /// The call ran; `result` is what it returned.
    Done { result: Value },
    /// The stream carries bytes from here on.
    Open,
    /// The provider's lists or limits refused the requester, or it doesn't
    /// make the offer now.
    Refused { code: RefuseCode, reason: String },
    /// The call ran and failed. `code` names the failure, as the local
    /// API's error codes do, and `status` is the HTTP status the egress
    /// proxy gave, for a connection through the tunnel.
    Failed {
        code: String,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<u16>,
    },
}

/// Why a call to another provider failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteError {
    /// No connection or no stream: the provider is unknown, down or out of
    /// reach.
    Unreachable(String),
    /// Its lists or limits refused this computer, or it doesn't make the
    /// offer now.
    Refused { code: RefuseCode, reason: String },
    /// The call ran there and failed.
    Failed { code: String, message: String, status: Option<u16> },
    /// The stream broke, or carried something other than the protocol.
    Broken(String),
}

impl std::fmt::Display for RemoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RemoteError::Unreachable(m) | RemoteError::Broken(m) => f.write_str(m),
            RemoteError::Refused { code, reason } => write!(f, "the provider refused ({}): {reason}", code.as_str()),
            RemoteError::Failed { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for RemoteError {}

/// The largest request frame on `/session` and `/egress`: a session's
/// request or a command with its input, as the local API takes them.
pub const MAX_REQUEST_FRAME: usize = (1 << 20) + (16 << 10);
/// The largest answer frame: a command's output can be long.
pub const MAX_ANSWER_FRAME: usize = 32 << 20;

/// What the three protocols keep while the host runs.
#[derive(Default)]
pub(crate) struct ServiceState {
    pub services: std::sync::Mutex<NetServices>,
    /// Requests at once and a minute, by requester, apart from inference's.
    pub limiter: Limiter,
    /// Sessions started here for others, by ID.
    pub served: std::sync::Mutex<BTreeMap<String, Served>>,
    /// Egress tunnels open here for others' sessions, by the proxy's
    /// client ID.
    pub tunnels: std::sync::Mutex<BTreeMap<String, Tunnel>>,
    /// The most tunnels open here for all VM hosts together, when a test
    /// sets fewer than [`crate::egress::MAX_TUNNELS`].
    pub tunnel_limit: std::sync::atomic::AtomicUsize,
    /// Streams to sessions' ports open here, by requester tag.
    pub ports: std::sync::Mutex<BTreeMap<String, u32>>,
    /// The DAGs this computer checked before, by root, so a later check
    /// needs none of the DAG's nodes.
    pub indexes: std::sync::Mutex<IndexCache>,
    pub counts: ServiceCounts,
    /// Held while an egress tunnel opens or closes, so an open and a close
    /// for one session don't cross.
    pub tunnel_lock: AsyncMutex<()>,
    /// Set only by tests: how this computer answers challenges wrong.
    pub hold_tamper: std::sync::Mutex<Option<crate::hold::HoldTamper>>,
}

/// A session started here for another computer.
#[derive(Clone, Debug)]
pub(crate) struct Served {
    pub requester: String,
    pub started_ms: u64,
    pub suspended: bool,
}

/// An egress tunnel open here for a session on another computer.
#[derive(Clone, Debug)]
pub(crate) struct Tunnel {
    pub peer: PeerId,
    pub session: String,
    pub requester: String,
    pub opened_ms: u64,
    /// When it last opened or carried a connection.
    pub used_ms: u64,
    pub open_now: u32,
    pub connections: u64,
}

/// Counts since the host started.
#[derive(Debug, Default)]
pub(crate) struct ServiceCounts {
    pub session_calls: AtomicU64,
    pub holds_answered: AtomicU64,
    pub holds_failed: AtomicU64,
    pub holds_checked: AtomicU64,
    pub egress_connections: AtomicU64,
    pub refused: AtomicU64,
}

/// Wraps a libp2p stream, which futures' traits read and write, for
/// tokio's.
pub struct Compat<S>(pub S);

impl<S: FutRead + Unpin> tokio::io::AsyncRead for Compat<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let slice = buf.initialize_unfilled();
        match Pin::new(&mut self.0).poll_read(cx, slice) {
            Poll::Ready(Ok(n)) => {
                buf.advance(n);
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<S: FutWrite + Unpin> tokio::io::AsyncWrite for Compat<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_close(cx)
    }
}

/// The accept loops of the three protocols. Each stream takes a place among
/// those not admitted yet before its task starts, and is closed unread
/// when there is none; it gives the place up once its requester is
/// admitted. A call on `/session` or `/hold` takes one of the peer's places
/// for inbound streams, as an inference request does. A session's port and
/// a connection through the egress tunnel hold their stream for as long as
/// the connection lasts, so they count against limits of their own.
pub(crate) fn accept_streams(inner: &Arc<Inner>) -> Result<Vec<JoinHandle<()>>, String> {
    let mut control = inner.control();
    let mut out = Vec::new();
    for protocol in [SESSION_PROTOCOL, HOLD_PROTOCOL, EGRESS_PROTOCOL] {
        let mut incoming = control.accept(protocol.clone()).map_err(|e| format!("{protocol}: {e}"))?;
        let inner = inner.clone();
        let first = if protocol == HOLD_PROTOCOL { crate::hold::MAX_HOLD_REQUEST } else { MAX_REQUEST_FRAME };
        out.push(tokio::spawn(async move {
            while let Some((peer, stream)) = incoming.next().await {
                let Some(waiting) = unadmitted(&inner, &peer, first) else {
                    log::debug!("network: too many streams wait for admission; closing one of {peer}'s unread");
                    continue;
                };
                let inner = inner.clone();
                let protocol = protocol.clone();
                tokio::spawn(async move {
                    // A stream can arrive before identify's answer.
                    if !inner.wait_identified(&peer, Duration::from_secs(5)).await {
                        return;
                    }
                    if protocol == SESSION_PROTOCOL {
                        crate::session::serve(inner, peer, stream, waiting).await;
                    } else if protocol == HOLD_PROTOCOL {
                        // A peer with its places for inbound streams taken
                        // gets its stream closed unanswered, as on /infer.
                        let Some(slot) = inbound_slot(&inner, &peer) else { return };
                        crate::hold::serve(inner, peer, stream, waiting).await;
                        drop(slot);
                    } else {
                        crate::egress::serve(inner, peer, stream, waiting).await;
                    }
                });
            }
        }));
    }
    Ok(out)
}

/// Reads a request of at most `max` bytes, within 30 seconds.
pub(crate) async fn read_request<C: DeserializeOwned>(
    stream: &mut Stream,
    max: usize,
) -> Result<Request<C>, WireError> {
    match tokio::time::timeout(Duration::from_secs(30), read_frame::<_, Request<C>>(stream, max)).await {
        Ok(r) => r,
        Err(_) => Err(WireError::Io(io::ErrorKind::TimedOut.into())),
    }
}

/// Checks the requester of `req` on `offer`: its version, its proof, the
/// provider's lists, and that this computer makes the offer now. Returns
/// the requester, or the refusal to send.
pub(crate) fn check<C>(inner: &Inner, peer: &PeerId, req: &Request<C>, offer: &str) -> Result<Requester, Answer> {
    let refused = |code: RefuseCode, reason: String| Answer::Refused { code, reason };
    if req.version != VERSION {
        return Err(refused(
            RefuseCode::Policy,
            format!("version {} of the protocol; this provider speaks {VERSION}", req.version),
        ));
    }
    let nonce = parse32(&req.nonce).map_err(|e| refused(RefuseCode::Policy, format!("the nonce: {e}")))?;
    let proved = match &req.requester {
        Some(p) => Some(
            prove(inner, p, &nonce, peer)
                .map_err(|e| refused(RefuseCode::Policy, format!("the account proof: {e}")))?,
        ),
        None => None,
    };
    let account = proved.map(|k| k.account);
    inner.policy.check(peer, account.as_ref()).map_err(|e| refused(RefuseCode::Policy, e))?;
    let serving = *lock(&inner.serving) == Serving::On;
    if !serving || !lock(&inner.ext.services).makes(offer) {
        return Err(refused(
            RefuseCode::Offer,
            format!("this computer doesn't make the {offer} offer on the network now"),
        ));
    }
    Ok(Requester { peer: *peer, account, proved })
}

/// Admits one call from `who` under the provider's limits on requests at
/// once and a minute.
pub(crate) fn admit(inner: &Inner, who: &Requester) -> Result<Permit, Answer> {
    inner
        .ext
        .limiter
        .admit(&inner.policy, &who.peer, who.account.as_ref())
        .map_err(|(code, reason)| Answer::Refused { code, reason })
}

/// Writes `answer`, and logs a refusal.
pub(crate) async fn answer(stream: &mut Stream, peer: &PeerId, inner: &Inner, a: &Answer) -> bool {
    if let Answer::Refused { code, reason } = a {
        crate::host::Counters::add(&inner.ext.counts.refused);
        log::info!("network: refused {peer}: {}: {reason}", code.as_str());
    }
    write_frame(stream, a, MAX_ANSWER_FRAME).await.is_ok()
}

/// Copies bytes both ways between a stream and a connection until both
/// sides close. Returns the bytes each way.
pub(crate) async fn pipe<A, B>(a: &mut A, b: &mut B) -> (u64, u64)
where
    A: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + ?Sized,
    B: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + ?Sized,
{
    tokio::io::copy_bidirectional(a, b).await.unwrap_or((0, 0))
}

// The requester's side.

/// Whether `peer`'s provider document says it serves only requesters that
/// prove their account.
pub(crate) fn requires_account(inner: &Inner, peer: &PeerId) -> bool {
    lock(&inner.book).docs().iter().any(|(d, c)| c.peer == *peer && d.body.require_account)
}

/// A connection to `peer`, dialed at the addresses the providers list
/// gives it when none is up.
pub(crate) async fn connect(inner: &Arc<Inner>, peer: &PeerId) -> Result<(), RemoteError> {
    if *peer == inner.local_peer {
        return Err(RemoteError::Unreachable("that peer is this computer".into()));
    }
    if !inner.connected(peer) {
        if !inner.listed.listed(peer) {
            return Err(RemoteError::Unreachable(format!(
                "{peer} is not on this computer's providers list, so it has no address to dial: add it to providers in [network]"
            )));
        }
        inner.dial_peer(peer);
    }
    let limit = inner.timing.connect;
    if inner.wait_connected(peer, limit).await {
        Ok(())
    } else {
        Err(RemoteError::Unreachable(format!("no connection to {peer} within {} s", limit.as_secs())))
    }
}

/// Opens a stream to `peer` on `protocol`.
pub(crate) async fn open_stream(
    inner: &Arc<Inner>,
    peer: &PeerId,
    protocol: StreamProtocol,
) -> Result<Stream, RemoteError> {
    connect(inner, peer).await?;
    match tokio::time::timeout(inner.timing.connect, inner.control().open_stream(*peer, protocol.clone())).await {
        Ok(Ok(s)) => Ok(s),
        Ok(Err(e)) => Err(RemoteError::Unreachable(format!("no {protocol} stream to {peer}: {e}"))),
        Err(_) => Err(RemoteError::Unreachable(format!("no {protocol} stream to {peer} in time"))),
    }
}

/// A new request for `call` to `peer`. With `prove`, it carries this
/// computer's proof of its account, when it has one and `prove_account` is
/// on. Callers pass whether the provider's document asks for one.
pub(crate) fn request<C>(inner: &Inner, peer: &PeerId, call: C, prove: bool) -> Result<Request<C>, RemoteError> {
    let nonce = random32().map_err(RemoteError::Broken)?;
    let requester = if prove && inner.prove_account {
        lock(&inner.identity)
            .clone()
            .map(|(key, grant)| RequesterProof::sign(&inner.net, &key, &grant, &nonce, peer, &inner.local_peer))
    } else {
        None
    };
    Ok(Request { version: VERSION, nonce: hex32(&nonce), requester, sessions: Vec::new(), call })
}

/// Sends `call` to `peer` on `protocol` and reads the answer, within
/// `limit`. On [`Answer::Open`] the stream comes back too, carrying bytes.
pub(crate) async fn call<C: Serialize>(
    inner: &Arc<Inner>,
    peer: &PeerId,
    protocol: StreamProtocol,
    call: C,
    prove: bool,
    limit: Duration,
) -> Result<(Value, Option<Stream>), RemoteError> {
    let req = request(inner, peer, call, prove)?;
    send(inner, peer, protocol, &req, limit).await
}

/// Sends `req` to `peer` on `protocol` and reads the answer, as [`call`]
/// does.
pub(crate) async fn send<C: Serialize>(
    inner: &Arc<Inner>,
    peer: &PeerId,
    protocol: StreamProtocol,
    req: &Request<C>,
    limit: Duration,
) -> Result<(Value, Option<Stream>), RemoteError> {
    let mut stream = open_stream(inner, peer, protocol).await?;
    write_frame(&mut stream, req, MAX_REQUEST_FRAME).await.map_err(|e| RemoteError::Broken(format!("sending: {e}")))?;
    let answer = match tokio::time::timeout(limit, read_frame::<_, Answer>(&mut stream, MAX_ANSWER_FRAME)).await {
        Ok(Ok(a)) => a,
        Ok(Err(WireError::Closed)) => return Err(RemoteError::Broken("the provider closed the stream".into())),
        Ok(Err(e)) => return Err(RemoteError::Broken(format!("the answer: {e}"))),
        Err(_) => return Err(RemoteError::Broken(format!("no answer within {} s", limit.as_secs()))),
    };
    match answer {
        Answer::Done { result } => {
            let _ = stream.close().await;
            Ok((result, None))
        }
        Answer::Open => Ok((Value::Null, Some(stream))),
        Answer::Refused { code, reason } => Err(RemoteError::Refused { code, reason }),
        Answer::Failed { code, message, status } => Err(RemoteError::Failed { code, message, status }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libp2p::identity::Keypair;

    #[test]
    fn a_requester_is_its_account_when_it_proves_one() {
        let peer = Keypair::generate_ed25519().public().to_peer_id();
        let other = Keypair::generate_ed25519().public().to_peer_id();
        let a = Address([7; 20]);
        let by_account = Requester { peer, account: Some(a), proved: None };
        let same_account = Requester { peer: other, account: Some(a), proved: None };
        let by_peer = Requester { peer, account: None, proved: None };
        assert_eq!(by_account.tag(), same_account.tag(), "the account, whatever the peer");
        assert_ne!(by_account.tag(), by_peer.tag());
        assert_eq!(by_peer.tag().len(), 20);
        assert!(by_account.describe().starts_with("account 0x"));
    }

    #[test]
    fn kubos_addresses_take_the_documents_hosts_or_its_own() {
        let kubo = Keypair::generate_ed25519().public().to_peer_id();
        let other = Keypair::generate_ed25519().public().to_peer_id();
        let doc = vec![
            "/ip4/203.0.113.7/tcp/4529".to_string(),
            "/ip4/203.0.113.7/udp/4529/quic-v1".to_string(),
            "/dns4/provider.example/tcp/4529".to_string(),
            "not a multiaddr".to_string(),
            "/ip4/203.0.113.7/tcp/4530".to_string(),
        ];
        let node = IpfsPeer { peer: kubo.to_string(), port: 4001, announce: vec![] };
        assert_eq!(
            node.addrs(&doc),
            [
                format!("/ip4/203.0.113.7/tcp/4001/p2p/{kubo}"),
                format!("/ip4/203.0.113.7/udp/4001/quic-v1/p2p/{kubo}"),
                format!("/dns4/provider.example/tcp/4001/p2p/{kubo}"),
            ],
            "each host once, at Kubo's port"
        );
        // Announced addresses win, and lose a peer ID they carried.
        let announced = IpfsPeer {
            announce: vec!["/ip4/198.51.100.9/tcp/4101".into(), format!("/ip4/198.51.100.9/tcp/4102/p2p/{other}")],
            ..node.clone()
        };
        assert_eq!(
            announced.addrs(&doc),
            [format!("/ip4/198.51.100.9/tcp/4101/p2p/{kubo}"), format!("/ip4/198.51.100.9/tcp/4102/p2p/{kubo}")]
        );
        let many: Vec<String> = (0..40).map(|i| format!("/ip4/203.0.113.{i}/tcp/4529")).collect();
        assert_eq!(node.addrs(&many).len(), crate::doc::MAX_ADDRS);
        assert!(IpfsPeer { peer: "not a peer".into(), ..node }.addrs(&doc).is_empty());
    }

    #[test]
    fn a_request_without_session_proofs_leaves_them_out() {
        let req = Request { version: 1, nonce: "0x00".into(), requester: None, sessions: vec![], call: 1 };
        assert_eq!(serde_json::to_string(&req).unwrap(), r#"{"version":1,"nonce":"0x00","call":1}"#);
    }

    #[test]
    fn answers_have_their_names() {
        let a = Answer::Failed { code: "not_found".into(), message: "no".into(), status: None };
        assert_eq!(serde_json::to_string(&a).unwrap(), r#"{"answer":"failed","code":"not_found","message":"no"}"#);
        let open: Answer = serde_json::from_str(r#"{"answer":"open"}"#).unwrap();
        assert_eq!(open, Answer::Open);
    }
}
