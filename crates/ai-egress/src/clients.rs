//! Who is asking: a session or a service, known by proxy credentials or by
//! the source address its network gives it.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::future::Future;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{watch, Notify};

use crate::ca::SessionCa;
use crate::exit::{ClientExit, Exit};
use crate::lock;
use crate::meter::{utc_day, Meter};
use crate::policy::{ClientPolicy, Refusal};
use crate::records::SessionLog;
use crate::routes::RouteName;

/// A session or service ID. It names the session's records file, so it is
/// limited to characters that are safe in a file name on every OS.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(type = "string"))]
#[serde(try_from = "String", into = "String")]
pub struct ClientId(String);

impl ClientId {
    pub fn new(id: &str) -> Result<ClientId, BadClientId> {
        let ok = !id.is_empty()
            && id.len() <= 128
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
            && id.as_bytes()[0].is_ascii_alphanumeric();
        if ok {
            Ok(ClientId(id.to_string()))
        } else {
            Err(BadClientId(id.to_string()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ClientId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for ClientId {
    type Error = BadClientId;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        ClientId::new(&s)
    }
}

impl From<ClientId> for String {
    fn from(c: ClientId) -> String {
        c.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadClientId(pub String);

impl fmt::Display for BadClientId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "bad session ID {:?}: use 1 to 128 letters, digits, '-', '_' or '.', starting with a letter or digit",
            self.0
        )
    }
}

impl std::error::Error for BadClientId {}

/// How a client is known, and its policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientRegistration {
    pub id: ClientId,
    /// SHA-256 of the proxy password. The proxy keeps only the hash, so its
    /// memory and files never hold a session's secret.
    pub token_sha256: Option<[u8; 32]>,
    /// Source addresses that identify this client without credentials: the
    /// guest side of its veth pair or tap device. The host's firewall must
    /// stop other sessions from sending with them.
    pub source_addrs: Vec<IpAddr>,
    pub policy: ClientPolicy,
    /// The credential routes this client may call. A route removed later
    /// leaves this list too, so adding one by the same name again gives it
    /// to no one.
    pub routes: BTreeSet<RouteName>,
    /// Another provider's proxy that the client's connections leave
    /// through, when its policy names one.
    pub exit: Option<ClientExit>,
}

impl ClientRegistration {
    pub fn with_token(id: ClientId, token: &str, policy: ClientPolicy) -> Self {
        ClientRegistration {
            id,
            token_sha256: Some(Sha256::digest(token.as_bytes()).into()),
            source_addrs: Vec::new(),
            policy,
            routes: BTreeSet::new(),
            exit: None,
        }
    }

    pub fn with_source(id: ClientId, addr: IpAddr, policy: ClientPolicy) -> Self {
        ClientRegistration {
            id,
            token_sha256: None,
            source_addrs: vec![addr],
            policy,
            routes: BTreeSet::new(),
            exit: None,
        }
    }

    pub fn with_routes(mut self, routes: impl IntoIterator<Item = RouteName>) -> Self {
        self.routes = routes.into_iter().collect();
        self
    }

    /// Sends the client's connections through `exit`.
    pub fn with_exit(mut self, exit: std::sync::Arc<dyn Exit>) -> Self {
        self.exit = Some(ClientExit(exit));
        self
    }
}

/// A registered client while the proxy runs. Each registration is a
/// client of its own: registering an ID again makes a new one and ends the
/// access of the one it replaces.
#[derive(Debug)]
pub(crate) struct Client {
    pub(crate) id: ClientId,
    token_sha256: Option<[u8; 32]>,
    source_addrs: Vec<IpAddr>,
    exit: Option<ClientExit>,
    state: Mutex<ClientState>,
    pub(crate) log: Arc<SessionLog>,
    /// The proxy's count of the bytes it carried for all its clients,
    /// which every grant here adds to.
    carried: Arc<AtomicU64>,
    /// True once this registration's access has ended. Every connection
    /// the client opened watches it and closes, and a credential route's
    /// secret is checked against it just before it goes out.
    ended: watch::Sender<bool>,
    /// The client's exchanges whose records aren't written yet.
    open_exchanges: AtomicUsize,
    /// Woken when the last of them is written.
    settled: Notify,
}

#[derive(Debug)]
struct ClientState {
    policy: ClientPolicy,
    meter: Meter,
    routes: BTreeSet<RouteName>,
    /// The certificate authority, while the client has TLS recording on
    /// and may use the proxy.
    ca: Option<Arc<SessionCa>>,
    /// Hosts the proxy found it can't read under TLS recording, and why.
    unrecordable: HashMap<String, String>,
}

/// Past this many hosts found unrecordable, the proxy forgets them and
/// learns each again.
const MAX_UNRECORDABLE: usize = 1024;

impl Client {
    pub(crate) fn new(reg: ClientRegistration, log: Arc<SessionLog>, ca: Option<SessionCa>) -> Client {
        Client {
            id: reg.id,
            token_sha256: reg.token_sha256,
            source_addrs: reg.source_addrs,
            exit: reg.exit,
            state: Mutex::new(ClientState {
                policy: reg.policy,
                meter: Meter::default(),
                routes: reg.routes,
                ca: ca.map(Arc::new),
                unrecordable: HashMap::new(),
            }),
            log,
            carried: Arc::new(AtomicU64::new(0)),
            ended: watch::Sender::new(false),
            open_exchanges: AtomicUsize::new(0),
            settled: Notify::new(),
        }
    }

    /// Adds what this client is granted to `total`, the proxy's count.
    pub(crate) fn counting_into(mut self, total: Arc<AtomicU64>) -> Client {
        self.carried = total;
        self
    }

    pub(crate) fn policy(&self) -> ClientPolicy {
        lock(&self.state).policy.clone()
    }

    /// The other provider's proxy its connections leave through, if any.
    pub(crate) fn exit(&self) -> Option<Arc<dyn Exit>> {
        self.exit.as_ref().map(|e| e.0.clone())
    }

    pub(crate) fn set_policy(&self, policy: ClientPolicy) {
        lock(&self.state).policy = policy;
    }

    pub(crate) fn tls_ca(&self) -> Option<Arc<SessionCa>> {
        lock(&self.state).ca.clone()
    }

    /// Ends this registration's access: its credential routes and its
    /// certificate authority go, and its open connections close, each as
    /// it next looks. A handshake that already started keeps the authority
    /// until it has its host's certificate.
    pub(crate) fn end_access(&self) {
        {
            let mut st = lock(&self.state);
            st.ca = None;
            st.routes.clear();
        }
        self.ended.send_replace(true);
    }

    /// Whether this registration may still use the proxy.
    pub(crate) fn live(&self) -> bool {
        !*self.ended.borrow()
    }

    /// Resolves once this registration's access has ended, at once if it
    /// has already.
    pub(crate) fn access_ended(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut ended = self.ended.subscribe();
        async move {
            // An error means the client is gone, which ends its access too.
            let _ = ended.wait_for(|ended| *ended).await;
        }
    }

    /// Whether `route`'s secret may go out for this client now: its access
    /// hasn't ended, and it still holds the route.
    pub(crate) fn may_send_credential(&self, route: &RouteName) -> bool {
        self.live() && self.may_use(route)
    }

    /// Counts an exchange whose record is still to be written.
    pub(crate) fn exchange_opened(&self) {
        self.open_exchanges.fetch_add(1, Ordering::AcqRel);
    }

    /// Counts an exchange's record as written.
    pub(crate) fn exchange_written(&self) {
        if self.open_exchanges.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.settled.notify_waiters();
        }
    }

    /// Resolves once every exchange of this client has written its record.
    pub(crate) async fn settled(&self) {
        loop {
            let notified = self.settled.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.open_exchanges.load(Ordering::Acquire) == 0 {
                return;
            }
            notified.await;
        }
    }

    pub(crate) fn unrecordable(&self, host: &str) -> Option<String> {
        lock(&self.state).unrecordable.get(host).cloned()
    }

    pub(crate) fn mark_unrecordable(&self, host: &str, why: &str) {
        let mut st = lock(&self.state);
        if st.unrecordable.len() >= MAX_UNRECORDABLE {
            st.unrecordable.clear();
        }
        st.unrecordable.insert(host.to_string(), why.to_string());
    }

    pub(crate) fn may_use(&self, route: &RouteName) -> bool {
        lock(&self.state).routes.contains(route)
    }

    pub(crate) fn routes(&self) -> Vec<RouteName> {
        lock(&self.state).routes.iter().cloned().collect()
    }

    pub(crate) fn set_routes(&self, routes: BTreeSet<RouteName>) {
        lock(&self.state).routes = routes;
    }

    /// The per-request checks: host policy, then the rate, then whether
    /// any bytes are left today. The provider's checks come before this.
    pub(crate) fn admit(&self, host: &str, now: Instant, now_ms: u64) -> Result<(), Refusal> {
        let mut st = lock(&self.state);
        st.policy.check_host(host)?;
        let (rpm, cap) = (st.policy.requests_per_minute, st.policy.bytes_per_day);
        if st.meter.bytes_left(cap, utc_day(now_ms)) == Some(0) {
            return Err(Refusal::ByteCap);
        }
        if !st.meter.admit_request(rpm, now) {
            return Err(Refusal::RateLimited);
        }
        Ok(())
    }

    /// Grants up to `want` bytes against today's cap.
    pub(crate) fn take_bytes(&self, want: u64, now_ms: u64) -> u64 {
        let mut st = lock(&self.state);
        let cap = st.policy.bytes_per_day;
        let granted = st.meter.take_bytes(want, cap, utc_day(now_ms));
        self.carried.fetch_add(granted, Ordering::Relaxed);
        granted
    }

    pub(crate) fn used_today(&self, now_ms: u64) -> u64 {
        lock(&self.state).meter.used_today(utc_day(now_ms))
    }
}

#[derive(Debug, Default)]
pub(crate) struct Registry {
    by_id: HashMap<ClientId, Arc<Client>>,
    by_addr: HashMap<IpAddr, ClientId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unidentified {
    NoCredentials,
    BadCredentials,
}

impl Registry {
    pub(crate) fn insert(&mut self, client: Client) -> Option<Arc<Client>> {
        let old = self.remove(&client.id.clone());
        for addr in &client.source_addrs {
            self.by_addr.insert(*addr, client.id.clone());
        }
        self.by_id.insert(client.id.clone(), Arc::new(client));
        old
    }

    pub(crate) fn remove(&mut self, id: &ClientId) -> Option<Arc<Client>> {
        let old = self.by_id.remove(id)?;
        for addr in &old.source_addrs {
            if self.by_addr.get(addr) == Some(id) {
                self.by_addr.remove(addr);
            }
        }
        Some(old)
    }

    pub(crate) fn get(&self, id: &ClientId) -> Option<Arc<Client>> {
        self.by_id.get(id).cloned()
    }

    /// Takes a removed route from every client that had it.
    pub(crate) fn drop_route(&self, route: &RouteName) {
        for client in self.by_id.values() {
            lock(&client.state).routes.remove(route);
        }
    }

    pub(crate) fn ids(&self) -> Vec<ClientId> {
        let mut ids: Vec<ClientId> = self.by_id.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Credentials win when present, so a client can't fall back to its
    /// source address after sending a wrong password.
    pub(crate) fn identify(&self, proxy_auth: Option<&[u8]>, peer: IpAddr) -> Result<Arc<Client>, Unidentified> {
        if let Some(header) = proxy_auth {
            let (user, pass) = parse_basic(header).ok_or(Unidentified::BadCredentials)?;
            let id = ClientId::new(&user).map_err(|_| Unidentified::BadCredentials)?;
            let client = self.by_id.get(&id).ok_or(Unidentified::BadCredentials)?;
            let want = client.token_sha256.as_ref().ok_or(Unidentified::BadCredentials)?;
            let got: [u8; 32] = Sha256::digest(pass.as_bytes()).into();
            if !same_bytes(want, &got) {
                return Err(Unidentified::BadCredentials);
            }
            return Ok(client.clone());
        }
        let peer = canonical(peer);
        self.by_addr.get(&peer).and_then(|id| self.by_id.get(id)).cloned().ok_or(Unidentified::NoCredentials)
    }
}

/// A dual-stack listener reports IPv4 peers as `::ffff:a.b.c.d`; registered
/// addresses are plain IPv4.
pub(crate) fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    }
}

/// Compares in time that doesn't depend on where the first difference is.
fn same_bytes(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b.iter()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn parse_basic(header: &[u8]) -> Option<(String, String)> {
    let text = std::str::from_utf8(header).ok()?.trim();
    let (scheme, rest) = text.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD.decode(rest.trim()).ok()?;
    let decoded = String::from_utf8(decoded).ok()?;
    let (user, pass) = decoded.split_once(':')?;
    Some((user.to_string(), pass.to_string()))
}

/// The `Proxy-Authorization` value for a session's credentials, for the
/// host to hand to the guest.
pub fn basic_auth(id: &ClientId, token: &str) -> String {
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{id}:{token}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records::SessionLog;

    fn log() -> Arc<SessionLog> {
        let p = std::env::temp_dir().join(format!("ai-egress-clients-{}", std::process::id())).join("x.jsonl");
        Arc::new(SessionLog::open(&p).unwrap())
    }

    /// A client's token is kept as its SHA-256, the value Python's hashlib
    /// gives.
    #[test]
    fn a_token_is_kept_as_the_known_answer() {
        let reg = ClientRegistration::with_token(ClientId::new("a").unwrap(), "egress-token", ClientPolicy::default());
        assert_eq!(
            crate::records::hex(&reg.token_sha256.unwrap()),
            "e8f10aecbc6c641458215d13c18b90ea68bb44e45f8837f61f36f1ad1ff65eab"
        );
    }

    #[test]
    fn ids_are_file_name_safe() {
        assert!(ClientId::new("sess-01_a.b").is_ok());
        for bad in ["", ".hidden", "../x", "a/b", "a\\b", "a b", &"x".repeat(129)] {
            assert!(ClientId::new(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn credentials_and_source_addresses_identify() {
        let mut reg = Registry::default();
        let a = ClientId::new("a").unwrap();
        let b = ClientId::new("b").unwrap();
        reg.insert(Client::new(
            ClientRegistration::with_token(a.clone(), "secret", ClientPolicy::default()),
            log(),
            None,
        ));
        reg.insert(Client::new(
            ClientRegistration::with_source(b.clone(), "10.65.0.2".parse().unwrap(), ClientPolicy::default()),
            log(),
            None,
        ));
        let peer: IpAddr = "10.65.0.2".parse().unwrap();
        let other: IpAddr = "10.65.0.6".parse().unwrap();

        let good = basic_auth(&a, "secret");
        assert_eq!(reg.identify(Some(good.as_bytes()), other).unwrap().id, a);
        let wrong = basic_auth(&a, "guess");
        assert_eq!(reg.identify(Some(wrong.as_bytes()), peer).unwrap_err(), Unidentified::BadCredentials);
        // b has no token, so no password logs in as b.
        let as_b = basic_auth(&b, "");
        assert_eq!(reg.identify(Some(as_b.as_bytes()), other).unwrap_err(), Unidentified::BadCredentials);

        assert_eq!(reg.identify(None, peer).unwrap().id, b);
        assert_eq!(reg.identify(None, "::ffff:10.65.0.2".parse().unwrap()).unwrap().id, b);
        assert_eq!(reg.identify(None, other).unwrap_err(), Unidentified::NoCredentials);

        reg.remove(&b);
        assert_eq!(reg.identify(None, peer).unwrap_err(), Unidentified::NoCredentials);
    }
}
