//! `/6529/ai/1/egress`: the tunnel from a VM host to another provider's
//! internet access proxy, for a session whose policy names that provider.
//!
//! The VM host's own proxy stays the session's first hop: it checks the
//! session's policy and records each request as it does without a tunnel.
//! Where it would connect to a site, it sends a `connect` call instead, and
//! the stream then carries that connection. The other provider's proxy
//! checks its own policy and the session's, connects from its own address,
//! and records the connection as it records a `CONNECT`: the host, port,
//! time, duration and bytes each way. libp2p's Noise or QUIC encrypts the
//! stream between the two computers.
//!
//! Three calls, each on its own stream, in a [`Request`](crate::services::Request):
//! 1. `open`: the session's ID and policy. The provider lets the client
//!    `net-<tag>-<session>` use its proxy under that policy, where the tag
//!    names the VM host's peer ([`Requester::tag`]).
//! 2. `connect`: a host and port. The answer is `open`, and the stream
//!    carries the connection, or `failed` with the proxy's HTTP status.
//! 3. `close`: the provider ends the client's access and answers with the
//!    head of its records for the session.

use std::sync::Arc;
use std::time::Duration;

use libp2p::{PeerId, Stream, StreamProtocol};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::frames::RefuseCode;
use crate::host::{lock, now_ms, Counters, Inner, Waiting};
use crate::services::{
    admit, answer, check, read_request, requires_account, until_revoked, Answer, BoxFuture, BoxIo, Compat, Cut,
    RemoteError, Requester, Tunnel, INTERNET_ACCESS, MAX_REQUEST_FRAME,
};
use crate::Net;

/// `/6529/ai/1/egress`.
pub const EGRESS_PROTOCOL: StreamProtocol = StreamProtocol::new("/6529/ai/1/egress");

/// Sessions of one VM host that may have a tunnel open here at once.
pub const MAX_TUNNELS_EACH: usize = 64;
/// Tunnels open here at once for every VM host together. Each one holds a
/// records file open in the proxy, and a new peer ID costs nothing, so
/// without this bound peers could open tunnels until the service had no
/// file descriptors left. At the bound, a new tunnel takes the place of the
/// one idle longest; its VM host opens it again at its next connection.
pub const MAX_TUNNELS: usize = 1024;
/// Connections through one VM host's tunnels that may be open here at
/// once.
pub const MAX_CONNECTIONS_EACH: u32 = 256;
/// The status an internet access provider gives a connection for a client
/// its proxy no longer knows, as after the offer restarted: the VM host
/// opens the tunnel again.
pub const STATUS_NOT_OPEN: u16 = 410;

/// One call on the egress tunnel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum EgressCall {
    /// Lets the session use the proxy under `policy`, the session's own
    /// policy as the VM host holds it, without its `egress_provider`.
    Open { session: String, policy: Value },
    /// One connection to `host:port`, from the proxy's address.
    Connect { session: String, host: String, port: u16 },
    /// Ends the session's access, and returns its records' head.
    Close { session: String },
}

impl EgressCall {
    fn session(&self) -> &str {
        match self {
            EgressCall::Open { session, .. } | EgressCall::Connect { session, .. } | EgressCall::Close { session } => {
                session
            }
        }
    }
}

/// Why the proxy refused or couldn't make a connection: the HTTP status it
/// gives a client, such as 403 for its policy or 502 for a site that
/// doesn't answer, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EgressError {
    pub status: u16,
    pub message: String,
}

/// One connection the proxy made, ready to carry a stream's bytes.
pub trait Pipe: Send {
    /// Copies bytes both ways between `io` and the site until both close,
    /// then writes the connection's record.
    fn run(self: Box<Self>, io: BoxIo) -> BoxFuture<'static, ()>;
}

/// This computer's internet access proxy, as the far end of others'
/// tunnels.
pub trait EgressHost: Send + Sync {
    /// Lets `client` use the proxy under `policy`. Opening it again keeps
    /// its records and replaces its policy.
    ///
    /// # Errors
    ///
    /// A policy the proxy refuses.
    fn open(&self, client: &str, policy: Value) -> Result<(), EgressError>;

    /// Checks `host:port` against the provider's policy and the client's,
    /// resolves it, and connects from this computer's address. A client the
    /// proxy doesn't know fails with [`STATUS_NOT_OPEN`].
    fn connect<'a>(
        &'a self,
        client: &'a str,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Box<dyn Pipe>, EgressError>>;

    /// Ends `client`'s access, and returns the head of its records, or None
    /// when the proxy didn't know it.
    fn close(&self, client: &str) -> Option<Value>;
}

/// The proxy's client ID for a session of `vm_host`: `net-<tag>-<session>`.
pub fn client_id(vm_host: &PeerId, session: &str) -> String {
    format!("net-{}-{session}", Requester { peer: *vm_host, account: None, proved: None }.tag())
}

fn valid_session(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && id.as_bytes()[0].is_ascii_alphanumeric()
}

/// A host a connection can name: a DNS name of at most 253 characters, an
/// IPv4 address, or an IPv6 address with or without brackets. The proxy
/// records the host of every connection, refused ones included, so a host
/// of a megabyte would cost a megabyte of the provider's disk each time.
fn valid_host(host: &str) -> bool {
    !host.is_empty() && host.len() <= 253 && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._:[]".contains(&b))
}

fn failed(code: &str, message: impl Into<String>, status: Option<u16>) -> Answer {
    Answer::Failed { code: code.into(), message: message.into(), status }
}

/// A connection counted against its VM host's limit while it is open.
struct Open {
    inner: Arc<Inner>,
    client: String,
}

impl Drop for Open {
    fn drop(&mut self) {
        if let Some(t) = lock(&self.inner.ext.tunnels).get_mut(&self.client) {
            t.open_now = t.open_now.saturating_sub(1);
            t.used_ms = now_ms();
        }
    }
}

/// Makes room for the tunnel `client` among all VM hosts' tunnels: at
/// [`MAX_TUNNELS`], the tunnel with no connection open that was used
/// longest ago is closed. Called under the tunnel lock.
///
/// # Errors
///
/// Why there is no room: every tunnel carries a connection now.
fn make_room(inner: &Inner, host: &dyn EgressHost, client: &str) -> Result<(), String> {
    let limit = match inner.ext.tunnel_limit.load(std::sync::atomic::Ordering::Relaxed) {
        0 => MAX_TUNNELS,
        n => n,
    };
    let idle = {
        let t = lock(&inner.ext.tunnels);
        if t.contains_key(client) || t.len() < limit {
            return Ok(());
        }
        t.iter().filter(|(_, t)| t.open_now == 0).min_by_key(|(_, t)| t.used_ms).map(|(id, _)| id.clone())
    };
    let Some(idle) = idle else {
        return Err(format!("{limit} tunnels are open here, each carrying a connection; try again later"));
    };
    host.close(&idle);
    lock(&inner.ext.tunnels).remove(&idle);
    log::info!("network: closed the idle egress tunnel {idle} to make room for {client}");
    Ok(())
}

/// Serves one call from `peer`, a VM host, which holds `waiting` until the
/// provider admits it.
pub(crate) async fn serve(inner: Arc<Inner>, peer: PeerId, mut stream: Stream, waiting: Waiting) {
    let req = match read_request::<EgressCall>(&mut stream, MAX_REQUEST_FRAME).await {
        Ok(r) => r,
        Err(e) => {
            log::debug!("network: {peer}'s egress call: {e}");
            return;
        }
    };
    let who = match check(&inner, &peer, &req, INTERNET_ACCESS) {
        Ok(w) => w,
        Err(a) => {
            answer(&mut stream, &peer, &inner, &a).await;
            return;
        }
    };
    let session = req.call.session().to_string();
    if !valid_session(&session) {
        let a =
            failed("invalid_request", format!("session ID {session:?}: use 1 to 64 letters, digits, '-' or '_'"), None);
        answer(&mut stream, &peer, &inner, &a).await;
        return;
    }
    let Some(host) = lock(&inner.ext.services).egress.clone() else { return };
    let client = client_id(&peer, &session);
    match req.call {
        EgressCall::Open { policy, .. } => {
            let permit = match admit(&inner, &who) {
                Ok(p) => p,
                Err(a) => {
                    answer(&mut stream, &peer, &inner, &a).await;
                    return;
                }
            };
            drop(waiting);
            let _one = inner.ext.tunnel_lock.lock().await;
            let full = {
                let t = lock(&inner.ext.tunnels);
                !t.contains_key(&client) && t.values().filter(|t| t.peer == peer).count() >= MAX_TUNNELS_EACH
            };
            if full {
                let a = Answer::Refused {
                    code: RefuseCode::Capacity,
                    reason: format!("{MAX_TUNNELS_EACH} of your sessions have a tunnel open here, the most it takes"),
                };
                answer(&mut stream, &peer, &inner, &a).await;
                return;
            }
            if let Err(reason) = make_room(&inner, &*host, &client) {
                answer(&mut stream, &peer, &inner, &Answer::Refused { code: RefuseCode::Capacity, reason }).await;
                return;
            }
            let a = match host.open(&client, policy) {
                Ok(()) => {
                    let mut t = lock(&inner.ext.tunnels);
                    let (open_now, connections) = t.get(&client).map_or((0, 0), |t| (t.open_now, t.connections));
                    let now = now_ms();
                    t.insert(
                        client.clone(),
                        Tunnel {
                            peer,
                            session: session.clone(),
                            requester: who.describe(),
                            opened_ms: now,
                            used_ms: now,
                            open_now,
                            connections,
                        },
                    );
                    log::info!("network: egress tunnel open for session {session} of {}, as {client}", who.describe());
                    Answer::Done { result: json!({"client": client}) }
                }
                Err(e) => failed("egress_refused", e.message, Some(e.status)),
            };
            answer(&mut stream, &peer, &inner, &a).await;
            drop(permit);
        }
        EgressCall::Connect { host: target, port, .. } => {
            if !valid_host(&target) {
                let a = failed(
                    "invalid_request",
                    "a connection names a host of 1 to 253 letters, digits and '-', '.', '_', ':', '[' or ']'",
                    Some(400),
                );
                answer(&mut stream, &peer, &inner, &a).await;
                return;
            }
            let place = {
                let mut tunnels = lock(&inner.ext.tunnels);
                let open: u32 = tunnels.values().filter(|t| t.peer == peer).map(|t| t.open_now).sum();
                match tunnels.get_mut(&client) {
                    None => None,
                    Some(_) if open >= MAX_CONNECTIONS_EACH => Some(Err(())),
                    Some(t) => {
                        t.open_now += 1;
                        t.connections += 1;
                        t.used_ms = now_ms();
                        Some(Ok(Open { inner: inner.clone(), client: client.clone() }))
                    }
                }
            };
            let place = match place {
                None => {
                    let a = failed(
                        "not_open",
                        format!("no egress tunnel is open here for session {session}; open it first"),
                        Some(STATUS_NOT_OPEN),
                    );
                    answer(&mut stream, &peer, &inner, &a).await;
                    return;
                }
                Some(Err(())) => {
                    let a = Answer::Refused {
                        code: RefuseCode::Capacity,
                        reason: format!(
                            "your sessions have {MAX_CONNECTIONS_EACH} connections open here, the most it takes"
                        ),
                    };
                    answer(&mut stream, &peer, &inner, &a).await;
                    return;
                }
                Some(Ok(p)) => p,
            };
            drop(waiting);
            match host.connect(&client, &target, port).await {
                Ok(pipe) => {
                    if !answer(&mut stream, &peer, &inner, &Answer::Open).await {
                        return;
                    }
                    Counters::add(&inner.ext.counts.egress_connections);
                    // A connection the requester's proof opened ends once a
                    // newer authorization leaves its key out.
                    let cut = until_revoked(inner.clone(), who.proved);
                    pipe.run(Box::new(Cut::new(Compat(stream), cut))).await;
                }
                Err(e) => {
                    if e.status == STATUS_NOT_OPEN {
                        lock(&inner.ext.tunnels).remove(&client);
                    }
                    let code = if e.status == STATUS_NOT_OPEN { "not_open" } else { "egress_refused" };
                    answer(&mut stream, &peer, &inner, &failed(code, e.message, Some(e.status))).await;
                }
            }
            drop(place);
        }
        EgressCall::Close { .. } => {
            let permit = match admit(&inner, &who) {
                Ok(p) => p,
                Err(a) => {
                    answer(&mut stream, &peer, &inner, &a).await;
                    return;
                }
            };
            drop(waiting);
            let _one = inner.ext.tunnel_lock.lock().await;
            let head = host.close(&client);
            lock(&inner.ext.tunnels).remove(&client);
            log::info!("network: egress tunnel closed for session {session} of {}", who.describe());
            answer(&mut stream, &peer, &inner, &Answer::Done { result: head.unwrap_or(Value::Null) }).await;
            drop(permit);
        }
    }
}

impl Net {
    /// Sets the most tunnels this computer keeps open for all VM hosts
    /// together, for tests; 0 sets [`MAX_TUNNELS`] again.
    #[doc(hidden)]
    pub fn set_tunnel_limit(&self, n: usize) {
        self.inner.ext.tunnel_limit.store(n, std::sync::atomic::Ordering::Relaxed);
    }

    /// Opens an egress tunnel at `provider` for `session`, under the
    /// session's `policy`. Returns the provider's client ID for it.
    ///
    /// # Errors
    ///
    /// The provider is out of reach, refused, or its proxy refused the
    /// policy.
    pub async fn egress_open(&self, provider: PeerId, session: &str, policy: Value) -> Result<String, RemoteError> {
        let call = EgressCall::Open { session: session.to_string(), policy };
        let prove = requires_account(&self.inner, &provider);
        let (v, _) =
            crate::services::call(&self.inner, &provider, EGRESS_PROTOCOL, call, prove, Duration::from_secs(30))
                .await?;
        Ok(v.get("client").and_then(Value::as_str).unwrap_or_default().to_string())
    }

    /// One connection to `host:port` through `provider`'s proxy, for a
    /// session whose tunnel is open there.
    ///
    /// # Errors
    ///
    /// As [`Net::egress_open`]; a failure carries the proxy's HTTP status,
    /// and [`STATUS_NOT_OPEN`] when the tunnel must be opened again.
    pub async fn egress_connect(
        &self,
        provider: PeerId,
        session: &str,
        host: &str,
        port: u16,
    ) -> Result<BoxIo, RemoteError> {
        let call = EgressCall::Connect { session: session.to_string(), host: host.to_string(), port };
        let prove = requires_account(&self.inner, &provider);
        // The provider resolves the name and dials, which its proxy gives
        // 10 seconds by default.
        let (_, stream) =
            crate::services::call(&self.inner, &provider, EGRESS_PROTOCOL, call, prove, Duration::from_secs(40))
                .await?;
        let stream =
            stream.ok_or_else(|| RemoteError::Broken("the provider answered without opening a connection".into()))?;
        Ok(Box::new(Compat(stream)))
    }

    /// Closes `session`'s egress tunnel at `provider`, and returns the head
    /// of that provider's records for it, or null when it had none.
    ///
    /// # Errors
    ///
    /// As [`Net::egress_open`].
    pub async fn egress_close(&self, provider: PeerId, session: &str) -> Result<Value, RemoteError> {
        let call = EgressCall::Close { session: session.to_string() };
        let prove = requires_account(&self.inner, &provider);
        let (v, _) =
            crate::services::call(&self.inner, &provider, EGRESS_PROTOCOL, call, prove, Duration::from_secs(30))
                .await?;
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libp2p::identity::Keypair;

    #[test]
    fn a_tunnel_client_is_named_by_its_vm_host_and_session() {
        let (a, b) =
            (Keypair::generate_ed25519().public().to_peer_id(), Keypair::generate_ed25519().public().to_peer_id());
        let id = client_id(&a, "n-0123-s1");
        assert!(id.starts_with("net-") && id.ends_with("-n-0123-s1"), "{id}");
        assert_ne!(id, client_id(&b, "n-0123-s1"), "two VM hosts never share a client");
        assert!(id.len() <= 128, "the proxy takes client IDs of up to 128 characters");
        let c: EgressCall =
            serde_json::from_str(r#"{"op":"connect","session":"s","host":"example.com","port":443}"#).unwrap();
        assert_eq!(c.session(), "s");
        assert!(valid_session("n-1_a") && !valid_session("a.b") && !valid_session(&"x".repeat(65)));
    }
}
