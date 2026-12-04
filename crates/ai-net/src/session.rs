//! `/6529/ai/1/session`: a requester starts, watches, runs commands in,
//! checkpoints, suspends, resumes and stops a VM or hosting session on a
//! provider, with the calls of the local API's `/ai/v1/vm/sessions`.
//!
//! One stream carries one call: a [`Request`] whose `call` is a
//! [`SessionCall`], answered with one [`Answer`]. A `port` call is answered
//! with `open`, and the stream then carries a TCP connection to that port
//! of the session, so a hosted app is reachable from the requester.
//!
//! Each session has its own secret, which the requester draws and keeps in
//! its data folder ([`crate::session_secrets`]). The secret is the session
//! key's Ed25519 secret. The provider never sees it: a start carries the
//! key's public half, and the provider names the session after a hash of
//! it ([`session_id`]). Every call carries the key's signature over the
//! call, its nonce and both peer IDs ([`call_digest`]), so the provider
//! needs only the ID to check it, and a signature holds for that one call
//! from that one peer. A requester that starts again under a new peer ID
//! reaches its sessions with the secrets in its data folder.
//!
//! A session's checkpoints belong to the requester too. A start carries
//! the session's checkpoint key ([`checkpoint_key`]), which the provider
//! holds in memory while the session runs. Each checkpoint's own key
//! ([`checkpoint_file_key`]) encrypts it before it goes to IPFS, and opens
//! it again on a restore. The requester keeps each checkpoint's key in its
//! data folder, and a start that restores a checkpoint carries it.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use ai_keys::abi::Abi;
use ai_keys::serving::ServingKey;
use ai_keys::{keccak256, Address, B32};
use libp2p::{PeerId, Stream, StreamProtocol};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::frames::RefuseCode;
use crate::host::{inbound_slot, lock, now_ms, Counters, Inner, Waiting};
use crate::network::NetworkId;
use crate::services::{
    admit, answer, check, pipe, read_request, request, requires_account, send, until_revoked, Answer, BoxFuture, BoxIo,
    Compat, Cut, RemoteError, Request, Requester, Served, HOSTING, MAX_REQUEST_FRAME, VM,
};
use crate::signed::{body_hash, hex32, parse32, random32};
use crate::Net;

/// `/6529/ai/1/session`.
pub const SESSION_PROTOCOL: StreamProtocol = StreamProtocol::new("/6529/ai/1/session");

/// Streams to sessions' ports that one requester may have open at once on
/// one provider.
pub const MAX_PORT_STREAMS: u32 = 32;

/// The most sessions one `list` names.
pub const MAX_LIST_IDS: usize = 256;

/// How long a requester keeps a session's secret after the start when a
/// provider's list leaves the session out. A start can take 15 minutes,
/// and its session is in no list until it runs.
pub const KEEP_UNLISTED: Duration = Duration::from_secs(20 * 60);

/// One call on a session, as the local API's routes take them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum SessionCall {
    /// `POST /ai/v1/vm/sessions`: `request` is that route's body, without
    /// `id`. With `id`, which the request's proof must open, it resumes the
    /// session suspended under that ID, or starts one by that ID.
    Start {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        request: Value,
    },
    /// Those of the sessions `ids` names that run or are suspended here,
    /// at most [`MAX_LIST_IDS`].
    List {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ids: Vec<String>,
    },
    /// `GET /ai/v1/vm/sessions/{id}`: the session's state and record.
    Get {
        id: String,
    },
    /// `POST /ai/v1/vm/sessions/{id}/exec`: `request` is that route's body.
    Exec {
        id: String,
        request: Value,
    },
    Checkpoint {
        id: String,
    },
    Suspend {
        id: String,
    },
    Stop {
        id: String,
    },
    /// `DELETE /ai/v1/vm/suspended/{id}`: drops a suspended session's
    /// record. Its checkpoint stays.
    Forget {
        id: String,
    },
    /// A TCP connection to `port` on the session, carried by the stream.
    Port {
        id: String,
        port: u16,
    },
}

impl SessionCall {
    /// The session the call names, other than in a `list`.
    pub fn id(&self) -> Option<&str> {
        match self {
            SessionCall::Start { id, .. } => id.as_deref(),
            SessionCall::List { .. } => None,
            SessionCall::Get { id }
            | SessionCall::Exec { id, .. }
            | SessionCall::Checkpoint { id }
            | SessionCall::Suspend { id }
            | SessionCall::Stop { id }
            | SessionCall::Forget { id }
            | SessionCall::Port { id, .. } => Some(id),
        }
    }

    /// Every session the call names, in order. The request carries one
    /// proof for each.
    pub fn ids(&self) -> Vec<&str> {
        match self {
            SessionCall::List { ids } => ids.iter().map(String::as_str).collect(),
            other => other.id().into_iter().collect(),
        }
    }

    fn name(&self) -> &'static str {
        match self {
            SessionCall::Start { .. } => "start",
            SessionCall::List { .. } => "list",
            SessionCall::Get { .. } => "get",
            SessionCall::Exec { .. } => "exec",
            SessionCall::Checkpoint { .. } => "checkpoint",
            SessionCall::Suspend { .. } => "suspend",
            SessionCall::Stop { .. } => "stop",
            SessionCall::Forget { .. } => "forget",
            SessionCall::Port { .. } => "port",
        }
    }

    /// How long the requester waits for the answer. A command runs for its
    /// own time limit, 10 minutes unless it sets one and an hour at most, as
    /// the local API runs it. A start may fetch a checkpoint through IPFS,
    /// and a checkpoint or a suspend may add a large one.
    pub fn time_limit(&self) -> Duration {
        match self {
            SessionCall::Exec { request, .. } => {
                let ms = request.get("timeoutMs").and_then(Value::as_u64).unwrap_or(600_000).min(3_600_000);
                Duration::from_millis(ms) + Duration::from_secs(60)
            }
            SessionCall::Start { .. } | SessionCall::Checkpoint { .. } | SessionCall::Suspend { .. } => {
                Duration::from_secs(900)
            }
            SessionCall::Stop { .. } => Duration::from_secs(300),
            _ => Duration::from_secs(60),
        }
    }

    /// The offer the call needs: hosting for a `service` session, else the
    /// VM offer.
    fn offer(&self) -> &'static str {
        match self {
            SessionCall::Start { request, .. } if request.get("kind").and_then(Value::as_str) == Some("service") => {
                HOSTING
            }
            _ => VM,
        }
    }
}

/// A proof that the requester holds a session's secret: the session key's
/// signature over [`call_digest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionProof {
    /// The session key's 32-byte Ed25519 public key, `0x` hex.
    pub key: String,
    /// The key's signature, `0x` hex.
    pub sig: String,
}

impl SessionProof {
    /// `key`'s proof for the call whose digest is `digest`.
    pub fn sign(key: &ServingKey, digest: &B32) -> SessionProof {
        SessionProof { key: hex32(&key.public()), sig: ai_keys::hex::encode0x(&key.sign(digest)) }
    }

    /// The session key, when its signature over `digest` checks.
    pub fn verify(&self, digest: &B32) -> Option<[u8; 32]> {
        let key = parse32(&self.key).ok()?;
        let sig = ai_keys::hex::decode_fixed::<64>(&self.sig).ok()?;
        ai_keys::serving::verify(&key, digest, &sig).then_some(key)
    }
}

/// The ID a provider gives the session whose key is `key`: `n-` and the
/// first 32 hex digits of `H("6529.AI.Session.v1", key, account)`, where
/// `account` is the one the start proved, or the zero address when it
/// proved none. Only the holder of the key's secret can sign for the ID,
/// and with an account in it, only while proving that account.
pub fn session_id(key: &[u8; 32], account: Option<&Address>) -> String {
    let h = Abi::tagged("6529.AI.Session.v1").bytes32(key).address(account.unwrap_or(&Address([0; 20]))).hash();
    format!("n-{}", &hex32(&h)[2..34])
}

/// What a session key signs for one call:
///
/// `H("6529.AI.SessionCall.v1", NETWORK_ID, nonce, keccak256(provider peer
/// ID), keccak256(requester peer ID), keccak256(JCS(call)))`
///
/// Libp2p's Noise handshake proves both peer IDs on every connection, so
/// a signature checks only on a stream from the requester's own peer to
/// that provider, and only for that call.
///
/// # Errors
///
/// The call holds a number that isn't an integer within 2^53 - 1, which
/// its canonical JSON can't hold.
pub fn call_digest(
    net: &NetworkId,
    nonce: &B32,
    provider: &PeerId,
    requester: &PeerId,
    call: &SessionCall,
) -> Result<B32, String> {
    Ok(Abi::tagged("6529.AI.SessionCall.v1")
        .bytes32(net.id())
        .bytes32(nonce)
        .bytes32(&keccak256(&provider.to_bytes()))
        .bytes32(&keccak256(&requester.to_bytes()))
        .bytes32(&body_hash(call)?)
        .hash())
}

/// The key a session's checkpoints are encrypted under, which a start
/// carries as `checkpointKey`:
///
/// `H("6529.AI.CheckpointKey.v1", secret)`
///
/// where `secret` is the session's secret. The provider holds it in memory
/// while the session runs, and derives each checkpoint's key from it. It
/// can't sign for the session, whose key is the secret itself.
pub fn checkpoint_key(secret: &B32) -> B32 {
    Abi::tagged("6529.AI.CheckpointKey.v1").bytes32(secret).hash()
}

/// The key one checkpoint is encrypted with on IPFS:
///
/// `H("6529.AI.CheckpointFile.v1", owner, sha256)`
///
/// where `owner` is the session's [`checkpoint_key`], or the key in the
/// data folder of a provider's owner for a session of its own, and
/// `sha256` is the tar's. It opens that checkpoint and no other, so a
/// restore on another provider gives that provider nothing more.
pub fn checkpoint_file_key(owner: &B32, sha256: &B32) -> B32 {
    Abi::tagged("6529.AI.CheckpointFile.v1").bytes32(owner).bytes32(sha256).hash()
}

/// Whether the session `key` signs for, for a requester that proved
/// `account`, is `id`: the one a start made with that account, or with
/// none. A session started with an account proof answers only calls that
/// prove the same account.
fn opens(key: &[u8; 32], account: Option<&Address>, id: &str) -> bool {
    id == session_id(key, account) || (account.is_some() && id == session_id(key, None))
}

/// Why a session call failed on the provider, in the local API's words: a
/// `code` such as `invalid_request`, `host_full`, `offer_unavailable`,
/// `not_found` or `wrong_state`, and a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionError {
    pub code: String,
    pub message: String,
}

impl SessionError {
    pub fn new(code: &str, message: impl Into<String>) -> SessionError {
        SessionError { code: code.into(), message: message.into() }
    }
}

/// What runs sessions for others: the service passes each call to its VM
/// and hosting offers.
pub trait SessionHost: Send + Sync {
    /// Runs `call` for `requester`. The requester proved that it holds the
    /// secret of every session the call names: the protocol named a new
    /// start after its key, and checked the proofs for the others. A
    /// `list` returns those of its sessions that run or are suspended here,
    /// as `{"sessions", "suspended"}`.
    fn call<'a>(&'a self, call: SessionCall, requester: &'a Requester) -> BoxFuture<'a, Result<Value, SessionError>>;

    /// Where this computer reaches `port` on the session `id`: the session's
    /// own address on its link to the host.
    fn port<'a>(&'a self, id: &'a str, port: u16) -> BoxFuture<'a, Result<SocketAddr, SessionError>>;
}

fn failed(code: &str, message: impl Into<String>) -> Answer {
    Answer::Failed { code: code.into(), message: message.into(), status: None }
}

/// Checks the request's proofs, one for each session the call names, and
/// returns the call as the session host runs it: a new start under the ID
/// its key makes, and a list cut to the sessions proved. A call on a
/// session the requester proved no secret for gets `not_found`, as one on
/// a session that doesn't exist does, so no one learns of another's
/// sessions.
fn authorize(inner: &Inner, peer: &PeerId, who: &Requester, req: Request<SessionCall>) -> Result<SessionCall, Answer> {
    let nonce = parse32(&req.nonce).map_err(|e| failed("invalid_request", format!("the nonce: {e}")))?;
    let digest = call_digest(&inner.net, &nonce, &inner.local_peer, peer, &req.call)
        .map_err(|e| failed("invalid_request", format!("the call: {e}")))?;
    let keys: Vec<Option<[u8; 32]>> = req.sessions.iter().map(|p| p.verify(&digest)).collect();
    let account = who.account.as_ref();
    match req.call {
        SessionCall::Start { id: None, request } => match keys.as_slice() {
            [Some(key)] => Ok(SessionCall::Start { id: Some(session_id(key, account)), request }),
            _ => Err(failed(
                "invalid_request",
                "a start carries one proof: the new session's key and its signature over the call",
            )),
        },
        SessionCall::List { ids } => {
            if ids.len() > MAX_LIST_IDS || ids.len() != keys.len() {
                return Err(failed(
                    "invalid_request",
                    format!("a list names at most {MAX_LIST_IDS} sessions, with one proof for each"),
                ));
            }
            let ids = ids.into_iter().zip(keys).filter(|(id, k)| k.is_some_and(|k| opens(&k, account, id)));
            Ok(SessionCall::List { ids: ids.map(|(id, _)| id).collect() })
        }
        call => {
            let id = call.id().unwrap_or_default();
            match keys.as_slice() {
                [Some(key)] if opens(key, account, id) => Ok(call),
                _ => Err(failed("not_found", format!("no session {id} of yours here"))),
            }
        }
    }
}

/// Serves one call from `peer`, which holds `waiting` until the provider
/// admits it.
pub(crate) async fn serve(inner: Arc<Inner>, peer: PeerId, mut stream: Stream, waiting: Waiting) {
    let req = match read_request::<SessionCall>(&mut stream, MAX_REQUEST_FRAME).await {
        Ok(r) => r,
        Err(e) => {
            log::debug!("network: {peer}'s session call: {e}");
            return;
        }
    };
    let offer = {
        let wanted = req.call.offer();
        let s = lock(&inner.ext.services);
        // A call on a running session needs either offer.
        if !matches!(req.call, SessionCall::Start { .. }) && !s.makes(VM) && s.makes(HOSTING) {
            HOSTING
        } else {
            wanted
        }
    };
    let who = match check(&inner, &peer, &req, offer) {
        Ok(w) => w,
        Err(a) => {
            answer(&mut stream, &peer, &inner, &a).await;
            return;
        }
    };
    let call = match authorize(&inner, &peer, &who, req) {
        Ok(c) => c,
        Err(a) => {
            answer(&mut stream, &peer, &inner, &a).await;
            return;
        }
    };
    if let SessionCall::Port { id, port } = call {
        return port_stream(inner, peer, stream, who, id, port, waiting).await;
    }
    let Some(slot) = inbound_slot(&inner, &peer) else { return };
    let permit = match admit(&inner, &who) {
        Ok(p) => p,
        Err(a) => {
            answer(&mut stream, &peer, &inner, &a).await;
            return;
        }
    };
    drop(waiting);
    let Some(host) = lock(&inner.ext.services).sessions.clone() else { return };
    Counters::add(&inner.ext.counts.session_calls);
    let name = call.name();
    let id = call.id().map(str::to_string);
    let result = host.call(call, &who).await;
    let a = match result {
        Ok(result) => {
            if let Some(id) = &id {
                note(&inner, name, id, &who);
            }
            if name != "get" && name != "list" {
                log::info!(
                    "network: session {name} for {}{}",
                    who.describe(),
                    id.map(|i| format!(": {i}")).unwrap_or_default()
                );
            }
            Answer::Done { result }
        }
        Err(e) => {
            log::info!("network: session {name} for {} failed: {}", who.describe(), e.message);
            Answer::Failed { code: e.code, message: e.message, status: None }
        }
    };
    answer(&mut stream, &peer, &inner, &a).await;
    let _ = futures::io::AsyncWriteExt::close(&mut stream).await;
    drop(permit);
    drop(slot);
}

/// Keeps the list of sessions served for others, for the page.
fn note(inner: &Inner, call: &str, id: &str, who: &Requester) {
    let mut served = lock(&inner.ext.served);
    match call {
        "start" => {
            served.insert(id.to_string(), Served { requester: who.describe(), started_ms: now_ms(), suspended: false });
        }
        "suspend" => {
            if let Some(s) = served.get_mut(id) {
                s.suspended = true;
            }
        }
        "stop" | "forget" => {
            served.remove(id);
        }
        _ => {}
    }
}

/// Takes one of the requester's places for a port stream, or None when it
/// has [`MAX_PORT_STREAMS`] open.
fn port_place(inner: &Arc<Inner>, tag: &str) -> Option<PortPlace> {
    let mut ports = lock(&inner.ext.ports);
    let n = ports.entry(tag.to_string()).or_default();
    if *n >= MAX_PORT_STREAMS {
        return None;
    }
    *n += 1;
    Some(PortPlace { inner: inner.clone(), tag: tag.to_string() })
}

struct PortPlace {
    inner: Arc<Inner>,
    tag: String,
}

impl Drop for PortPlace {
    fn drop(&mut self) {
        let mut ports = lock(&self.inner.ext.ports);
        if let Some(n) = ports.get_mut(&self.tag) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                ports.remove(&self.tag);
            }
        }
    }
}

/// Connects the stream to `port` on the session, and copies bytes both
/// ways until either side closes. The stream holds `waiting` until it has
/// its place among the requester's port streams.
async fn port_stream(
    inner: Arc<Inner>,
    peer: PeerId,
    mut stream: Stream,
    who: Requester,
    id: String,
    port: u16,
    waiting: Waiting,
) {
    // The rate a minute counts a port stream; a place among the requests at
    // once doesn't, since the stream lasts as long as its connection.
    match admit(&inner, &who) {
        Ok(permit) => drop(permit),
        Err(a) => {
            answer(&mut stream, &peer, &inner, &a).await;
            return;
        }
    }
    let Some(place) = port_place(&inner, &who.tag()) else {
        let a = Answer::Refused {
            code: RefuseCode::Capacity,
            reason: format!("you have {MAX_PORT_STREAMS} connections to sessions' ports open here, the most it takes"),
        };
        answer(&mut stream, &peer, &inner, &a).await;
        return;
    };
    drop(waiting);
    let Some(host) = lock(&inner.ext.services).sessions.clone() else { return };
    let addr = match host.port(&id, port).await {
        Ok(a) => a,
        Err(e) => {
            answer(&mut stream, &peer, &inner, &Answer::Failed { code: e.code, message: e.message, status: None })
                .await;
            return;
        }
    };
    let tcp = match tokio::time::timeout(Duration::from_secs(10), tokio::net::TcpStream::connect(addr)).await {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => {
            let a = failed("port_closed", format!("nothing answers on port {port} of session {id}: {e}"));
            answer(&mut stream, &peer, &inner, &a).await;
            return;
        }
        Err(_) => {
            let a = failed("port_closed", format!("port {port} of session {id} didn't answer within 10 s"));
            answer(&mut stream, &peer, &inner, &a).await;
            return;
        }
    };
    let _ = tcp.set_nodelay(true);
    if !answer(&mut stream, &peer, &inner, &Answer::Open).await {
        return;
    }
    log::debug!("network: {} connected to port {port} of session {id}", who.describe());
    // A port stream the requester's proof opened ends once a newer
    // authorization leaves its key out.
    let mut s = Cut::new(Compat(stream), until_revoked(inner.clone(), who.proved));
    let mut t = tcp;
    let (up, down) = pipe(&mut s, &mut t).await;
    log::debug!("network: port {port} of session {id} closed after {up} bytes in and {down} out");
    drop(place);
}

// The requester's side.

/// The SHA-256 of each checkpoint an answer names: a checkpoint's own
/// record, the `checkpoint` of a suspended session, and the `checkpoints`
/// of a session's record, at the top or under `record`.
fn checkpoints_named(v: &Value) -> Vec<B32> {
    let mut out: Vec<B32> = Vec::new();
    let mut take = |c: &Value| {
        if let Some(sha) = c.get("sha256").and_then(Value::as_str).and_then(|s| parse32(s).ok()) {
            if !out.contains(&sha) {
                out.push(sha);
            }
        }
    };
    take(v);
    if let Some(c) = v.get("checkpoint") {
        take(c);
    }
    for list in [v.get("checkpoints"), v.pointer("/record/checkpoints")].into_iter().flatten() {
        for c in list.as_array().into_iter().flatten() {
            take(c);
        }
    }
    out
}

impl Net {
    /// Sends one session call to `provider` and returns what it answered:
    /// a session view, a record, a checkpoint or a list, as the local API
    /// returns them. A `port` call goes through [`Net::session_port`].
    ///
    /// A new start draws the session's secret and keeps it in the data
    /// folder before the call goes out. Every other call carries a proof
    /// for each session it names whose secret this computer holds; a
    /// session it holds none for gets `not_found` from the provider.
    ///
    /// # Errors
    ///
    /// The provider is out of reach, refused, or the call failed there. A
    /// new start also fails when its secret can't be written.
    pub async fn session(&self, provider: PeerId, call: SessionCall) -> Result<Value, RemoteError> {
        let limit = call.time_limit();
        match call {
            SessionCall::Port { .. } => Err(RemoteError::Broken("a port call opens a stream: use session_port".into())),
            SessionCall::Start { id: None, request: body } => self.start_session(provider, body, limit).await,
            mut call => {
                if let SessionCall::Start { id: Some(id), request } = &mut call {
                    // A resume under the session's own ID: the same secret,
                    // so the same checkpoint key.
                    if let Some(secret) = self.inner.secrets.secret(&provider, id) {
                        self.prepare_start(request, &secret);
                    }
                }
                let req = self.session_request(provider, call)?;
                let ends = matches!(req.call, SessionCall::Stop { .. } | SessionCall::Forget { .. });
                let (v, _) = send(&self.inner, &provider, SESSION_PROTOCOL, &req, limit).await?;
                self.note_checkpoint_keys(&provider, &req.call, &v);
                if let (true, Some(id)) = (ends, req.call.id()) {
                    self.inner.secrets.remove(&provider, |held, _| held == id);
                }
                Ok(v)
            }
        }
    }

    /// Adds to a start's request what its checkpoints need: the session's
    /// checkpoint key, and the key of the checkpoint it restores when the
    /// caller gave none and this computer holds it.
    fn prepare_start(&self, body: &mut Value, secret: &B32) {
        let Some(obj) = body.as_object_mut() else { return };
        obj.insert("checkpointKey".into(), Value::String(hex32(&checkpoint_key(secret))));
        let Some(from) = obj.get_mut("restoreFrom").and_then(Value::as_object_mut) else { return };
        if from.contains_key("key") {
            return;
        }
        let sha = from.get("sha256").and_then(Value::as_str).and_then(|s| parse32(s.trim()).ok());
        if let Some(key) = sha.and_then(|s| self.inner.secrets.checkpoint_key(&s)) {
            from.insert("key".into(), Value::String(hex32(&key)));
        }
    }

    /// Keeps the key of every checkpoint an answer names, for each session
    /// whose secret this computer holds: a checkpoint's record, a suspended
    /// session, a session's view or record, or a list of them. A checkpoint
    /// that the provider's owner took, which no call of this computer's
    /// asked for, is learned here too.
    fn note_checkpoint_keys(&self, provider: &PeerId, call: &SessionCall, v: &Value) {
        let mut keys = Vec::new();
        let mut add = |id: &str, answer: &Value| {
            if let Some(secret) = self.inner.secrets.secret(provider, id) {
                let owner = checkpoint_key(&secret);
                keys.extend(checkpoints_named(answer).iter().map(|sha| (*sha, checkpoint_file_key(&owner, sha))));
            }
        };
        match call {
            SessionCall::List { .. } => {
                let all = v["sessions"].as_array().into_iter().chain(v["suspended"].as_array()).flatten();
                for s in all {
                    if let Some(id) = s.get("id").and_then(Value::as_str) {
                        add(id, s);
                    }
                }
            }
            SessionCall::Port { .. } | SessionCall::Exec { .. } | SessionCall::Forget { .. } => {}
            other => {
                if let Some(id) = other.id() {
                    add(id, v);
                }
            }
        }
        self.inner.secrets.add_checkpoint_keys(&keys);
    }

    async fn start_session(&self, provider: PeerId, mut body: Value, limit: Duration) -> Result<Value, RemoteError> {
        let secret = random32().map_err(RemoteError::Broken)?;
        let key = ServingKey::from_secret(secret);
        self.prepare_start(&mut body, &secret);
        let call = SessionCall::Start { id: None, request: body };
        let mut req = request(&self.inner, &provider, call, requires_account(&self.inner, &provider))?;
        let account = req.requester.as_ref().and_then(|p| Address::parse(&p.grant.account).ok());
        let id = session_id(&key.public(), account.as_ref());
        let nonce = parse32(&req.nonce).map_err(RemoteError::Broken)?;
        let digest = call_digest(&self.inner.net, &nonce, &provider, &self.inner.local_peer, &req.call)
            .map_err(|e| RemoteError::Failed { code: "invalid_request".into(), message: e, status: None })?;
        req.sessions = vec![SessionProof::sign(&key, &digest)];
        // Kept before the call goes out: a session that starts without its
        // secret on disk would be out of reach.
        self.inner.secrets.add(provider, &id, secret, now_ms()).map_err(|e| RemoteError::Failed {
            code: "server_error".into(),
            message: format!("the session's secret can't be kept, so no session was started: {e}"),
            status: None,
        })?;
        match send(&self.inner, &provider, SESSION_PROTOCOL, &req, limit).await {
            Ok((v, _)) => {
                if v.get("id").and_then(Value::as_str) != Some(id.as_str()) {
                    log::warn!("network: {provider} started session {} where its key makes {id}", v["id"]);
                }
                Ok(v)
            }
            // The stream broke after the call went out, so the session can
            // be running there: its secret stays.
            Err(e @ RemoteError::Broken(_)) => Err(e),
            Err(e) => {
                self.inner.secrets.remove(&provider, |held, _| held == id);
                Err(e)
            }
        }
    }

    /// The request this computer sends `provider` for `call`: with a proof
    /// of its account when the provider's document asks for one, and a
    /// session proof for each session the call names whose secret it
    /// holds. A `list` names only those. Not for a new start, whose key
    /// [`Net::session`] draws.
    #[doc(hidden)]
    pub fn session_request(
        &self,
        provider: PeerId,
        mut call: SessionCall,
    ) -> Result<Request<SessionCall>, RemoteError> {
        if let SessionCall::List { ids } = &mut call {
            ids.retain(|id| self.inner.secrets.key(&provider, id).is_some());
        }
        let keys: Vec<ServingKey> =
            call.ids().into_iter().filter_map(|id| self.inner.secrets.key(&provider, id)).collect();
        let mut req = request(&self.inner, &provider, call, requires_account(&self.inner, &provider))?;
        if !keys.is_empty() {
            let nonce = parse32(&req.nonce).map_err(RemoteError::Broken)?;
            let digest = call_digest(&self.inner.net, &nonce, &provider, &self.inner.local_peer, &req.call)
                .map_err(|e| RemoteError::Failed { code: "invalid_request".into(), message: e, status: None })?;
            req.sessions = keys.iter().map(|k| SessionProof::sign(k, &digest)).collect();
        }
        Ok(req)
    }

    /// Sends `req` to `provider` as it is, and returns the answer: for
    /// tests of what a provider does with a request replayed or changed.
    #[doc(hidden)]
    pub async fn send_session_request(
        &self,
        provider: PeerId,
        req: &Request<SessionCall>,
    ) -> Result<Value, RemoteError> {
        let limit = req.call.time_limit();
        send(&self.inner, &provider, SESSION_PROTOCOL, req, limit).await.map(|(v, _)| v)
    }

    /// A TCP connection to `port` on the session `id` at `provider`.
    ///
    /// # Errors
    ///
    /// The provider is out of reach or refused, or nothing answers on the
    /// port.
    pub async fn session_port(&self, provider: PeerId, id: &str, port: u16) -> Result<BoxIo, RemoteError> {
        let req = self.session_request(provider, SessionCall::Port { id: id.to_string(), port })?;
        let (_, stream) = send(&self.inner, &provider, SESSION_PROTOCOL, &req, Duration::from_secs(30)).await?;
        let stream =
            stream.ok_or_else(|| RemoteError::Broken("the provider answered without opening the port".into()))?;
        Ok(Box::new(Compat(stream)))
    }

    /// The providers this computer holds a session's secret for.
    pub fn session_providers(&self) -> Vec<PeerId> {
        self.inner.secrets.providers()
    }

    /// Every session `provider` runs or keeps suspended for this computer,
    /// as `{"sessions", "suspended"}`: those whose secrets it holds. A
    /// session the provider leaves out has ended there, and its secret is
    /// dropped once [`KEEP_UNLISTED`] has passed since its start.
    ///
    /// # Errors
    ///
    /// As [`Net::session`].
    pub async fn sessions_at(&self, provider: PeerId) -> Result<Value, RemoteError> {
        let held = self.inner.secrets.ids(&provider);
        // One call even when it holds none, so a provider that refuses
        // says so.
        let chunks: Vec<Vec<String>> =
            if held.is_empty() { vec![vec![]] } else { held.chunks(MAX_LIST_IDS).map(<[String]>::to_vec).collect() };
        let (mut sessions, mut suspended, mut whole) = (Vec::new(), Vec::new(), true);
        for ids in chunks {
            let v = self.session(provider, SessionCall::List { ids }).await?;
            match (v["sessions"].as_array(), v["suspended"].as_array()) {
                (Some(r), Some(s)) => {
                    sessions.extend(r.iter().cloned());
                    suspended.extend(s.iter().cloned());
                }
                _ => whole = false,
            }
        }
        // Only an answer that holds both lists says a session has ended.
        if whole {
            let listed: Vec<&str> =
                sessions.iter().chain(&suspended).filter_map(|s| s.get("id").and_then(Value::as_str)).collect();
            let before = now_ms().saturating_sub(KEEP_UNLISTED.as_millis() as u64);
            self.inner.secrets.remove(&provider, |id, started| started < before && !listed.contains(&id));
        }
        Ok(json!({"sessions": sessions, "suspended": suspended}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_have_their_names_and_limits() {
        let c = SessionCall::Exec { id: "n-x".into(), request: json!({"argv": ["true"], "timeoutMs": 5000}) };
        assert_eq!(serde_json::to_value(&c).unwrap()["op"], "exec");
        assert_eq!(c.time_limit(), Duration::from_secs(65));
        let long = SessionCall::Exec { id: "n-x".into(), request: json!({"timeoutMs": 99_999_999}) };
        assert_eq!(long.time_limit(), Duration::from_secs(3660), "an hour at most, as the local API runs it");
        let start: SessionCall = serde_json::from_str(r#"{"op":"start","request":{"kind":"service"}}"#).unwrap();
        assert_eq!(start.offer(), HOSTING);
        let list: SessionCall = serde_json::from_str(r#"{"op":"list"}"#).unwrap();
        assert_eq!(list, SessionCall::List { ids: vec![] });
        assert_eq!(list.offer(), VM);
        let named = SessionCall::List { ids: vec!["n-a".into(), "n-b".into()] };
        assert_eq!(named.ids(), ["n-a", "n-b"]);
        assert!(serde_json::from_str::<SessionCall>(r#"{"op":"get","id":"a","extra":1}"#).is_err());
    }

    #[test]
    fn a_sessions_id_is_its_key_and_account() {
        let key = ServingKey::from_secret([3; 32]).public();
        let id = session_id(&key, None);
        assert_eq!(id.len(), 34);
        assert!(id.starts_with("n-") && id[2..].bytes().all(|b| b.is_ascii_hexdigit()), "{id}");
        assert_eq!(id, session_id(&key, None), "the same key, the same ID");
        assert_ne!(id, session_id(&ServingKey::from_secret([4; 32]).public(), None));
        let a = Address([7; 20]);
        let tied = session_id(&key, Some(&a));
        assert_ne!(tied, id);
        assert!(opens(&key, None, &id) && opens(&key, Some(&a), &id), "an untied session opens with any account");
        assert!(opens(&key, Some(&a), &tied));
        assert!(!opens(&key, None, &tied), "a tied session needs its account");
        assert!(!opens(&key, Some(&Address([8; 20])), &tied), "and no other");
    }

    #[test]
    fn each_checkpoint_has_its_own_key_from_its_owners() {
        let owner = checkpoint_key(&[1; 32]);
        assert_ne!(owner, [1; 32]);
        assert_ne!(owner, checkpoint_key(&[2; 32]), "another session, another key");
        let (a, b) = (checkpoint_file_key(&owner, &[3; 32]), checkpoint_file_key(&owner, &[4; 32]));
        assert_ne!(a, b, "another checkpoint, another key");
        assert_ne!(a, checkpoint_file_key(&checkpoint_key(&[2; 32]), &[3; 32]), "another owner, another key");
        assert_eq!(a, checkpoint_file_key(&owner, &[3; 32]));
    }

    #[test]
    fn answers_name_their_checkpoints() {
        let (x, y, z) = ("aa".repeat(32), "bb".repeat(32), "cc".repeat(32));
        let b = |s: &str| parse32(s).unwrap();
        // A checkpoint's record, a suspended session, a session's view and
        // a session's record.
        assert_eq!(checkpoints_named(&json!({"sha256": x, "bytes": 1})), [b(&x)]);
        let suspended = json!({"checkpoint": {"sha256": y}, "record": {"checkpoints": [{"sha256": x}, {"sha256": y}]}});
        assert_eq!(checkpoints_named(&suspended), [b(&y), b(&x)]);
        let view = json!({"id": "n-a", "record": {"checkpoints": [{"sha256": z}], "restored_from": {"sha256": x}}});
        assert_eq!(checkpoints_named(&view), [b(&z)], "the checkpoint it came from may be another owner's");
        assert_eq!(checkpoints_named(&json!({"checkpoints": [{"sha256": z}]})), [b(&z)]);
        assert!(checkpoints_named(&json!({"code": 0, "stdout": "sha256"})).is_empty());
    }

    #[test]
    fn a_proof_holds_for_one_call_between_two_peers() {
        let net = NetworkId::new("6529-ai-test-1").unwrap();
        let peer = || libp2p::identity::Keypair::generate_ed25519().public().to_peer_id();
        // The provider, the requester and a third peer.
        let (p, r, other) = (peer(), peer(), peer());
        let nonce = [9; 32];
        let call = SessionCall::Get { id: "n-a".into() };
        let key = ServingKey::from_secret([5; 32]);
        let d = call_digest(&net, &nonce, &p, &r, &call).unwrap();
        let proof = SessionProof::sign(&key, &d);
        assert_eq!(proof.verify(&d), Some(key.public()));
        let changed = [
            call_digest(&net, &[8; 32], &p, &r, &call).unwrap(),
            call_digest(&net, &nonce, &other, &r, &call).unwrap(),
            call_digest(&net, &nonce, &p, &other, &call).unwrap(),
            call_digest(&net, &nonce, &p, &r, &SessionCall::Stop { id: "n-a".into() }).unwrap(),
            call_digest(&NetworkId::new("another").unwrap(), &nonce, &p, &r, &call).unwrap(),
        ];
        for d2 in changed {
            assert_eq!(proof.verify(&d2), None);
        }
        let float = SessionCall::Exec { id: "n-a".into(), request: json!({"timeoutMs": 1.5}) };
        assert!(call_digest(&net, &nonce, &p, &r, &float).is_err(), "canonical JSON holds integers only");
    }
}
