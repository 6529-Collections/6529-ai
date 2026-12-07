//! The libp2p host: its transports, its behaviours, the task that runs the
//! swarm, and the state the protocols share.
//!
//! Transports are those [`crate::transport`] names: TCP with Noise and
//! yamux and QUIC, Tor with Noise and yamux over the Tor stream, or both.
//! The behaviours are connection limits, identify, ping and raw streams
//! for the request protocols. A peer whose identify names another network
//! is disconnected, and the request protocols serve only peers whose
//! identify named this one. The swarm dials only the addresses the
//! providers list gives (`crate::listed`).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ai_keys::serving::ServingKey;
use ai_keys::B32;
use futures::StreamExt;
use libp2p::connection_limits::{self, ConnectionLimits};
use libp2p::core::transport::timeout::TransportTimeout;
use libp2p::core::Transport as _;
use libp2p::identity::Keypair;
use libp2p::multiaddr::Protocol;
use libp2p::swarm::dial_opts::{DialOpts, PeerCondition};
use libp2p::swarm::{ConnectionId, NetworkBehaviour, SwarmEvent};
use libp2p::{identify, ping, tcp, Multiaddr, PeerId, Swarm};
use tokio::sync::{mpsc, watch, Notify};
use tokio::task::JoinHandle;

use crate::book::Book;
use crate::frames::DocsAnswer;
use crate::grant::GrantProof;
use crate::listed::Plan;
use crate::network::{
    NetworkId, DOCS_PROTOCOL, INFER2_PROTOCOL, INFER3_PROTOCOL, INFER_PROTOCOL, QUOTE_PROTOCOL, RECEIPT_PROTOCOL,
};
use crate::policy::{Limiter, Policy};
use crate::pq_noise::{Security, SecurityTable};
use crate::tor::{OnionListen, OnionService, Tor, TorTransport, INBOUND_UPGRADE_TIMEOUT, TOR_UPGRADE_TIMEOUT};
use crate::transport::Dialing;
use crate::Engine;

/// Unix milliseconds now.
pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every value here stays whole between statements, so a panic elsewhere
    // leaves nothing half-written.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The time limits of routing and serving. The defaults are the
/// specification's section 4.4; tests shorten them.
#[derive(Clone, Debug)]
pub struct Timing {
    /// A provider must answer `open` with `accepted` or `refused` within
    /// this while another provider is left to try; with none,
    /// `last_first_token`.
    pub accept: Duration,
    /// The first token may take twice the offer's `ttftP95Ms`, and at least
    /// this.
    pub first_token_floor: Duration,
    /// A stream that sends no tokens for this long is cancelled and the
    /// request goes on with the next provider.
    pub stall: Duration,
    /// No provider is tried once this has passed since the request began.
    pub budget: Duration,
    /// At most this many providers are tried for one request.
    pub max_providers: usize,
    /// How often a provider signs its document and offers again.
    pub publish_every: Duration,
    /// How often a requester asks each listed provider for its document
    /// again. One that served none is asked again after this or 30 s,
    /// whichever is sooner.
    pub refresh: Duration,
    /// How long dialing a provider and opening a stream may take.
    pub connect: Duration,
    /// With no other provider left to try, `accepted` and then the first
    /// token may each take this long, and the gap between tokens
    /// `last_stall`: moving on would only end the request, so a slow
    /// provider that still works gets to finish.
    pub last_first_token: Duration,
    pub last_stall: Duration,
    /// A whole reply, such as an image, may take twice the offer's
    /// `ttftP95Ms` to start, and at least this; with no other provider left
    /// to try, `last_body`.
    pub body_floor: Duration,
    pub last_body: Duration,
    /// How often identify asks each connected peer again, and so how soon
    /// it asks again after a request that got no answer. Both sides hold
    /// back the docs, quote and inference protocols until identify has
    /// answered on the connection. Over Tor the first request on a new
    /// connection can miss libp2p's 10 s limit for opening a stream, and
    /// libp2p's own interval would then leave the connection unused for 5
    /// minutes.
    pub identify: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            accept: Duration::from_secs(3),
            first_token_floor: Duration::from_secs(8),
            stall: Duration::from_secs(5),
            budget: Duration::from_secs(30),
            max_providers: 3,
            publish_every: Duration::from_secs(5 * 60 + 5),
            refresh: Duration::from_secs(5 * 60),
            connect: Duration::from_secs(5),
            last_first_token: Duration::from_secs(120),
            last_stall: Duration::from_secs(60),
            body_floor: Duration::from_secs(60),
            last_body: Duration::from_secs(600),
            identify: Duration::from_secs(30),
        }
    }
}

impl Timing {
    /// The limits for `transport`. Over Tor a new onion connection took 5
    /// to 22 s in the live test's runs, and finding a provider's
    /// descriptor can take a minute, so dialing a provider has 60 s.
    pub fn for_transport(transport: crate::Transport) -> Timing {
        match transport {
            crate::Transport::Direct => Timing::default(),
            crate::Transport::Tor | crate::Transport::Both => {
                Timing { connect: Duration::from_secs(60), ..Timing::default() }
            }
        }
    }
}

/// What a computer needs to start.
pub struct NetConfig {
    pub network: NetworkId,
    /// Where to listen, such as `/ip4/0.0.0.0/tcp/4040` and
    /// `/ip4/0.0.0.0/udp/4040/quic-v1`.
    pub listen: Vec<Multiaddr>,
    /// The addresses a provider's document gives. Empty: the addresses it
    /// listens on, as libp2p reports them.
    pub announce: Vec<Multiaddr>,
    /// The providers to use: this computer dials each one at its contact
    /// addresses only, and fetches its document from it. Empty for a
    /// computer that only serves.
    pub providers: Vec<crate::ProviderEntry>,
    /// The peer key: a provider's stable one, or a fresh one for a computer
    /// that only requests.
    pub peer_key: Keypair,
    pub policy: Policy,
    /// Whether to prove this computer's account to a provider that serves
    /// only requesters that do.
    pub prove_account: bool,
    pub timing: Timing,
    /// The program and its version, for identify and the documents.
    pub software: String,
    /// The data folder, where this computer keeps the secrets of its
    /// sessions on other providers, in `keys/sessions.json`, and Arti its
    /// state, in `tor/`. None keeps the secrets in memory, and they end
    /// with the host; Tor needs one.
    pub data_dir: Option<PathBuf>,
    /// Direct, Tor or both, and whether a computer on Tor may dial direct
    /// addresses.
    pub dialing: Dialing,
    /// On Tor or both: run an onion service, with full vanguards, and give
    /// its address in the document, as a provider does. A computer that
    /// only requests runs none.
    pub onion_service: bool,
    /// Whether to give this computer's Kubo the private and loopback
    /// addresses that providers' documents give for theirs, as
    /// [`crate::doc::public_addr`] tells them apart. The providers' contact
    /// addresses are dialed as listed either way, and a document's own
    /// addresses never.
    pub dial_private_addrs: bool,
    /// Whether to offer the post-quantum parts: the hybrid handshake,
    /// X25519 and ML-KEM-768, on TCP and Tor connections
    /// ([`crate::pq_noise`]), and `/6529/ai/3/infer`, whose typed receipts
    /// carry the serving key's ML-DSA-65 signature. The service turns it
    /// on. Off, a computer speaks as 0.1.0-rc.10 does: tests of mixed
    /// versions use that.
    pub post_quantum: bool,
}

/// The virtual port of a provider's onion service.
pub const ONION_PORT: u16 = 4529;
/// Arti's nickname for the onion service, which names its key in the state
/// folder.
const ONION_NICKNAME: &str = "ai-net";

/// A model this computer offers on the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferedModel {
    /// Its name in this computer's catalog or in the registry, which
    /// requests carry.
    pub name: String,
    /// [`crate::doc::model_id`] for a catalog model, and
    /// [`crate::doc::registry_model_id`] for a registry model.
    pub model_id: B32,
    /// `float` or `upstream`.
    pub class: String,
    /// One of [`crate::call::MODALITIES`].
    pub modality: String,
    /// The longest request it takes, in tokens, or 0 when unknown.
    pub max_context: u32,
}

/// What this computer serves on the network, set by the service once the
/// account's authorization lists its serving key.
#[derive(Clone)]
pub struct ProviderSetup {
    pub key: Arc<ServingKey>,
    /// The authorization signed on this computer. A later one from the
    /// network that also lists the key replaces it.
    pub grant: GrantProof,
    pub models: Vec<OfferedModel>,
    /// The hosts of the upstreams among the models.
    pub upstreams: Vec<String>,
    pub engine: Arc<dyn Engine>,
}

impl ProviderSetup {
    /// Whether two setups publish the same document.
    pub fn same_as(&self, other: &ProviderSetup) -> bool {
        self.key.public() == other.key.public()
            && self.grant == other.grant
            && self.models == other.models
            && self.upstreams == other.upstreams
    }
}

/// What a computer knows of one peer.
#[derive(Clone, Debug, Default)]
pub(crate) struct PeerState {
    pub addr: Option<Multiaddr>,
    /// Some(true) once identify named this network, Some(false) another.
    pub identified: Option<bool>,
    pub since_ms: u64,
    pub agent: String,
    pub connections: u32,
    /// When this computer last asked it for its document, on this
    /// connection.
    pub synced: Option<Instant>,
    pub inbound: u32,
    /// When this computer last answered the peer on `/6529/ai/1/docs`.
    pub docs_answered: Option<Instant>,
    /// The last round trip libp2p's ping measured to it, every 15 s.
    pub rtt: Option<Duration>,
    /// Whether its identify lists `/6529/ai/2/infer`: a requester opens that
    /// to it, with vouchers and the typed receipt, and `/6529/ai/1/infer`
    /// otherwise.
    pub infer2: bool,
    /// Whether its identify lists `/6529/ai/3/infer`: a requester opens
    /// that to it, and its typed receipts carry an ML-DSA signature.
    pub infer3: bool,
    /// Whether its identify lists the hybrid handshake's protocol: then a
    /// connection to it on `/noise` alone is closed.
    pub hybrid: bool,
    /// Each connection up, and what secures it: None for one the transport
    /// recorded nothing for.
    pub links: BTreeMap<ConnectionId, Link>,
}

/// One connection to a peer.
#[derive(Clone, Debug)]
pub(crate) struct Link {
    pub security: Option<Security>,
    pub inbound: bool,
    pub since_ms: u64,
}

/// A provider's record, as this computer measures it when it requests.
#[derive(Clone, Debug, Default)]
pub(crate) struct ProviderStats {
    pub ttft_ms: Option<u64>,
    pub failures: u32,
    pub last_failure: Option<Instant>,
    pub served: u32,
}

/// Counts since the host started.
#[derive(Debug, Default)]
pub(crate) struct Counters {
    pub served: AtomicU64,
    pub refused: AtomicU64,
    pub failed: AtomicU64,
    pub sent: AtomicU64,
    pub failovers: AtomicU64,
    pub send_failed: AtomicU64,
}

impl Counters {
    pub fn add(c: &AtomicU64) {
        c.fetch_add(1, Ordering::Relaxed);
    }
}

pub(crate) enum Command {
    /// Dial the listed provider of this ID at its contact addresses.
    Dial(u64),
}

/// Whether this computer serves, and why not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Serving {
    Off,
    Waiting(String),
    On,
}

/// A serving key, its ML-DSA key and their binding.
pub(crate) type PqKeyOf = ([u8; 32], Arc<ai_receipts::pq::PqKey>, ai_receipts::pq::Binding);

/// What the tasks share.
pub(crate) struct Inner {
    pub net: NetworkId,
    pub local_peer: PeerId,
    pub policy: Policy,
    pub prove_account: bool,
    pub timing: Timing,
    pub software: String,
    pub announce: Vec<Multiaddr>,
    pub book: Mutex<Book>,
    pub peers: Mutex<BTreeMap<PeerId, PeerState>>,
    /// Woken at every change in `peers`.
    pub changed: Notify,
    pub cmd: mpsc::UnboundedSender<Command>,
    pub control: Mutex<libp2p_stream::Control>,
    pub listen: Mutex<Vec<Multiaddr>>,
    pub counters: Counters,
    pub provider: Mutex<Option<ProviderSetup>>,
    /// The serving key and authorization a requester proves its account
    /// with, when a provider asks.
    pub identity: Mutex<Option<(Arc<ServingKey>, GrantProof)>>,
    pub serving: Mutex<Serving>,
    /// Woken when the provider's setup changes.
    pub republish: Notify,
    /// In place of this computer's own document and offers, what
    /// `/6529/ai/1/docs` answers: for tests only.
    pub docs_answer: Mutex<Option<DocsAnswer>>,
    /// How long this computer holds back each `accepted` it sends, as a
    /// slow circuit would: for tests only.
    pub accept_delay: Mutex<Duration>,
    /// What this computer charges for its models.
    pub prices: Mutex<ai_pay::tab::Prices>,
    /// The chain's channels, while the chain is read here.
    pub channels: std::sync::RwLock<Option<Arc<dyn crate::tabs::Channels>>>,
    pub stats: Mutex<HashMap<PeerId, ProviderStats>>,
    /// Models requested recently, for the warm connections.
    pub used: Mutex<HashMap<B32, Instant>>,
    pub limiter: Limiter,
    /// The provider's last 100 times to the first token and output rates.
    pub ttfts: Mutex<VecDeque<u32>>,
    pub rates: Mutex<VecDeque<u32>>,
    /// The providers this computer uses, and the only addresses it dials.
    pub listed: crate::listed::ProviderList,
    /// What the page shows of where the list came from.
    pub sources: Mutex<Vec<crate::sources::SourceView>>,
    /// What the session, hold and egress protocols keep.
    pub ext: crate::services::ServiceState,
    /// The secrets of this computer's sessions on other providers.
    pub secrets: crate::session_secrets::Secrets,
    pub dialing: Dialing,
    /// The Tor client, on Tor or both.
    pub tor: Option<Tor>,
    /// This computer's onion service, when it runs one.
    pub onion: Option<OnionService>,
    /// How long Tor took to connect at start, once it has.
    pub tor_connected: Mutex<Option<Duration>>,
    /// The last error of Tor's bootstrap, while it hasn't connected.
    pub tor_error: Mutex<Option<String>>,
    /// Whether this computer's Kubo gets a document's private addresses.
    pub dial_private_addrs: bool,
    /// The inbound streams whose requester isn't admitted yet.
    pub unadmitted: Mutex<Unadmitted>,
    /// Set only by tests: sign receipts over the wrong output.
    pub wrong_receipts: std::sync::atomic::AtomicBool,
    /// Set only by tests: sign typed receipts over the wrong output.
    pub wrong_typed: std::sync::atomic::AtomicBool,
    /// Set only by tests: open `/6529/ai/1/infer` to every provider, as
    /// 0.1.0-rc.9.1 does.
    pub v1_only: std::sync::atomic::AtomicBool,
    /// [`NetConfig::post_quantum`].
    pub post_quantum: bool,
    /// What the transport's handshakes chose, until the swarm reports
    /// each connection.
    pub security: Arc<SecurityTable>,
    /// Whether new TCP and Tor connections offer the hybrid handshake:
    /// [`NetConfig::post_quantum`], which only tests change.
    pub offer_hybrid: Arc<std::sync::atomic::AtomicBool>,
    /// Set only by tests: sign typed receipts' ML-DSA signatures wrong.
    pub wrong_pq: std::sync::atomic::AtomicBool,
    /// Set only by tests: send typed receipts without the ML-DSA signature.
    pub omit_pq: std::sync::atomic::AtomicBool,
    /// Set only by tests: open `/6529/ai/2/infer` at most.
    pub v2_only: std::sync::atomic::AtomicBool,
    /// The serving key's ML-DSA key and its binding, made once for each
    /// serving key the provider signs with.
    pub pq_key: Mutex<Option<PqKeyOf>>,
    /// Typed receipts and vouchers, on both sides.
    pub receipts: crate::receipts::Receipts,
}

impl Inner {
    pub fn control(&self) -> libp2p_stream::Control {
        lock(&self.control).clone()
    }

    pub fn send(&self, c: Command) {
        let _ = self.cmd.send(c);
    }

    /// Waits until identify says which network `peer` is on, at most
    /// `limit`. True when it is on this one.
    pub async fn wait_identified(&self, peer: &PeerId, limit: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(v) = lock(&self.peers).get(peer).and_then(|p| p.identified) {
                return v;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return false;
            }
        }
    }

    /// Waits until a connection to `peer` is up and identified, at most
    /// `limit`.
    pub async fn wait_connected(&self, peer: &PeerId, limit: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if lock(&self.peers).get(peer).is_some_and(|p| p.connections > 0 && p.identified == Some(true)) {
                return true;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return false;
            }
        }
    }

    pub fn connected(&self, peer: &PeerId) -> bool {
        lock(&self.peers).get(peer).is_some_and(|p| p.connections > 0)
    }

    /// Whether to open `/6529/ai/2/infer` to `peer`: its identify lists it.
    pub fn speaks_v2(&self, peer: &PeerId) -> bool {
        !self.v1_only.load(Ordering::Relaxed) && lock(&self.peers).get(peer).is_some_and(|p| p.infer2)
    }

    /// Whether to open `/6529/ai/3/infer` to `peer`: this computer offers
    /// it, and the peer's identify lists it.
    pub fn speaks_v3(&self, peer: &PeerId) -> bool {
        self.post_quantum && self.speaks_v2(peer) && lock(&self.peers).get(peer).is_some_and(|p| p.infer3)
    }

    /// The ML-DSA-65 key of the serving key `key`, and its binding.
    ///
    /// # Errors
    ///
    /// When AWS-LC can't make or sign with the key.
    pub fn pq_key_of(
        &self,
        key: &ServingKey,
    ) -> Result<(Arc<ai_receipts::pq::PqKey>, ai_receipts::pq::Binding), String> {
        let mut c = lock(&self.pq_key);
        if let Some((k, p, b)) = c.as_ref() {
            if *k == key.public() {
                return Ok((p.clone(), b.clone()));
            }
        }
        let p = ai_receipts::pq::PqKey::of(key)?;
        let b = p.binding(key)?;
        let p = Arc::new(p);
        *c = Some((key.public(), p.clone(), b.clone()));
        Ok((p, b))
    }

    /// Whether a dial to `peer` goes through Tor, at its contact addresses.
    pub fn over_tor(&self, peer: &PeerId) -> bool {
        self.listed.contact_of(peer).is_some_and(|a| self.dialing.over_tor(&a))
    }

    /// Dials `peer` at its contact addresses, when the list has it.
    pub fn dial_peer(&self, peer: &PeerId) {
        match self.listed.id_of(peer) {
            Some(id) => self.send(Command::Dial(id)),
            None => log::debug!("network: {peer} is not on the providers list, so this computer doesn't dial it"),
        }
    }
}

#[derive(NetworkBehaviour)]
pub(crate) struct Behaviour {
    limits: connection_limits::Behaviour,
    identify: identify::Behaviour,
    ping: ping::Behaviour,
    pub(crate) stream: libp2p_stream::Behaviour,
}

/// Connections at once, in all and to one peer.
const MAX_CONNECTIONS: u32 = 256;
const MAX_CONNECTIONS_PER_PEER: u32 = 2;
const MAX_PENDING_INCOMING: u32 = 64;
type BehaviourResult = Result<Behaviour, Box<dyn std::error::Error + Send + Sync>>;

fn behaviour(key: &Keypair, identify_version: String, agent: String, identify_every: Duration) -> BehaviourResult {
    Ok(Behaviour {
        limits: connection_limits::Behaviour::new(
            ConnectionLimits::default()
                .with_max_established(Some(MAX_CONNECTIONS))
                .with_max_established_per_peer(Some(MAX_CONNECTIONS_PER_PEER))
                .with_max_pending_incoming(Some(MAX_PENDING_INCOMING)),
        ),
        identify: identify::Behaviour::new(
            identify::Config::new(identify_version, key.public())
                .with_agent_version(agent)
                .with_interval(identify_every),
        ),
        ping: ping::Behaviour::new(ping::Config::new()),
        stream: libp2p_stream::Behaviour::new(),
    })
}

/// A TCP connection's setup, Noise and yamux included, beside Tor: libp2p's
/// builder's own limit for every connection.
const DIRECT_UPGRADE_TIMEOUT: Duration = Duration::from_secs(10);

/// The swarm's limit on any connection's setup, the dial included: Tor's
/// when Tor runs, since an onion dial alone may take 100 s.
fn connection_timeout(dialing: &Dialing) -> Duration {
    if dialing.transport.uses_tor() {
        TOR_UPGRADE_TIMEOUT
    } else {
        DIRECT_UPGRADE_TIMEOUT
    }
}

/// A connection with nothing to do closes after this. Longer over Tor,
/// where a new connection takes 10 s or more.
fn idle_timeout(dialing: &Dialing) -> Duration {
    Duration::from_secs(if dialing.transport.uses_tor() { 600 } else { 300 })
}

/// The swarm, the onion service it listens on when it runs one, and
/// whether its TCP and Tor connections offer the hybrid handshake.
pub(crate) struct Built {
    pub swarm: Swarm<Behaviour>,
    pub onion: Option<OnionService>,
    pub offer: Arc<std::sync::atomic::AtomicBool>,
}

/// QUIC's TLS stays classical, so a computer that offers the hybrid
/// handshake dials a provider's TCP or onion addresses when its contact
/// gives any, and QUIC only when it gives nothing else.
pub(crate) fn prefer_noise(addrs: Vec<Multiaddr>) -> Vec<Multiaddr> {
    if addrs.iter().any(|a| !crate::pq_noise::is_quic(a)) {
        addrs.into_iter().filter(|a| !crate::pq_noise::is_quic(a)).collect()
    } else {
        addrs
    }
}

/// Builds the swarm and listens: on `cfg.listen` when the transport has
/// direct connections, and on an onion service when `cfg.onion_service`
/// asks for one and `tor` is given. TCP and Tor connections offer the
/// hybrid handshake when `cfg.post_quantum` is on, and `/noise` alone
/// otherwise ([`crate::pq_noise`]); each records its security in
/// `security`.
pub(crate) fn build_swarm(cfg: &NetConfig, tor: Option<&Tor>, security: &Arc<SecurityTable>) -> Result<Built, String> {
    let identify_version = cfg.network.identify_version();
    let agent = cfg.software.clone();
    let identify_every = cfg.timing.identify;
    let make = move |key: &Keypair| behaviour(key, identify_version, agent, identify_every);
    let swarm_config = |c: libp2p::swarm::Config| c.with_idle_connection_timeout(idle_timeout(&cfg.dialing));
    let builder = libp2p::SwarmBuilder::with_existing_identity(cfg.peer_key.clone()).with_tokio();
    let behaviours = |e: libp2p::BehaviourBuilderError| format!("libp2p behaviours: {e}");
    let mut onion = None;
    let mut onion_addr = None;
    let offer = Arc::new(std::sync::atomic::AtomicBool::new(cfg.post_quantum));
    let secure = crate::pq_noise::Config::new(&cfg.peer_key, offer.clone(), security.clone())
        .map_err(|e| format!("the network's handshake: {e}"))?;
    let tor_transport = match tor {
        Some(tor) => {
            let mut t = TorTransport::new(tor);
            if cfg.onion_service {
                let (addr, service) = t
                    .add_onion_service(&OnionListen::open(ONION_NICKNAME, ONION_PORT))
                    .map_err(|e| format!("the onion service: {e}"))?;
                onion_addr = Some(addr);
                onion = Some(service);
            }
            let s = secure.clone();
            let t = t.and_then(move |conn, endpoint| crate::pq_noise::upgrade(conn, endpoint, s.clone()));
            Some(TransportTimeout::with_ingoing_timeout(
                TransportTimeout::with_outgoing_timeout(t, TOR_UPGRADE_TIMEOUT),
                INBOUND_UPGRADE_TIMEOUT,
            ))
        }
        None => None,
    };
    let tcp = TransportTimeout::new(
        tcp::tokio::Transport::new(tcp::Config::default().nodelay(true))
            .and_then(move |conn, endpoint| crate::pq_noise::upgrade(conn, endpoint, secure.clone())),
        DIRECT_UPGRADE_TIMEOUT,
    );
    let direct = cfg.dialing.direct_transports();
    // libp2p's builder ends every connection's setup after 10 s, the dial
    // included. An onion dial takes longer, so with Tor the swarm's limit
    // is Tor's, and each transport keeps a limit of its own: TCP's 10 s,
    // QUIC's handshake timeout, and Tor's 120 s out and 15 s in.
    let mut swarm = match tor_transport {
        None => builder
            .with_quic()
            .with_other_transport(|_| tcp)
            .map_err(|e| format!("TCP transport: {e}"))?
            .with_behaviour(make)
            .map_err(behaviours)?
            .with_swarm_config(swarm_config)
            .with_connection_timeout(connection_timeout(&cfg.dialing))
            .build(),
        Some(t) if direct => builder
            .with_quic()
            .with_other_transport(|_| tcp)
            .map_err(|e| format!("TCP transport: {e}"))?
            .with_other_transport(|_| t)
            .map_err(|e| format!("Tor transport: {e}"))?
            .with_behaviour(make)
            .map_err(behaviours)?
            .with_swarm_config(swarm_config)
            .with_connection_timeout(connection_timeout(&cfg.dialing))
            .build(),
        // Tor only: no TCP or QUIC transport, so nothing leaves this
        // computer outside Tor.
        Some(t) => builder
            .with_other_transport(|_| t)
            .map_err(|e| format!("Tor transport: {e}"))?
            .with_behaviour(make)
            .map_err(behaviours)?
            .with_swarm_config(swarm_config)
            .with_connection_timeout(connection_timeout(&cfg.dialing))
            .build(),
    };
    if cfg.dialing.listens_direct() {
        for addr in &cfg.listen {
            swarm.listen_on(addr.clone()).map_err(|e| format!("cannot listen on {addr}: {e}"))?;
        }
    }
    if let Some(addr) = onion_addr {
        swarm.listen_on(addr).map_err(|e| format!("cannot listen on the onion service: {e}"))?;
    }
    Ok(Built { swarm, onion, offer })
}

/// Connects Tor, trying again every 30 s until it does, then watches the
/// onion service once a minute and launches it again, with the same keys,
/// when it stopped or Arti calls it broken.
pub(crate) async fn run_tor(inner: Arc<Inner>, mut stop: watch::Receiver<bool>) {
    let Some(tor) = inner.tor.clone() else { return };
    let started = Instant::now();
    loop {
        let attempt = tokio::select! {
            _ = stop.changed() => return,
            r = tor.bootstrap() => r,
        };
        match attempt {
            Ok(()) => {
                let took = started.elapsed();
                log::info!("network: Tor connected in {:.1} s", took.as_secs_f64());
                *lock(&inner.tor_connected) = Some(took);
                *lock(&inner.tor_error) = None;
                break;
            }
            Err(e) => {
                log::warn!("network: Tor can't connect yet: {e}; trying again in 30 s");
                *lock(&inner.tor_error) = Some(e.to_string());
            }
        }
        tokio::select! {
            _ = stop.changed() => return,
            _ = tokio::time::sleep(Duration::from_secs(30)) => {}
        }
    }
    let Some(onion) = inner.onion.clone() else { return };
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    loop {
        tokio::select! {
            _ = stop.changed() => return,
            _ = tick.tick() => {}
        }
        let status = onion.status();
        if onion.stopped() || status.state == crate::tor::OnionState::Broken {
            log::warn!(
                "network: the onion service is {}{}; launching it again",
                status.state.as_str(),
                status.problem.map(|p| format!(" ({p})")).unwrap_or_default()
            );
            match onion.rebuild().await {
                Ok(()) => log::info!("network: the onion service runs again at {}", onion.address()),
                Err(e) => log::warn!("network: launching the onion service again failed: {e}; trying in a minute"),
            }
        }
    }
}

/// Logs what secures a new connection.
fn log_security(peer: &PeerId, endpoint: &libp2p::core::ConnectedPoint, security: Option<Security>) {
    let way = if endpoint.is_dialer() { "to" } else { "from" };
    match security {
        Some(Security::Hybrid) => {
            log::info!("network: connection {way} {peer}: post-quantum, {}", Security::Hybrid.words());
        }
        Some(s @ Security::Classical) => {
            log::info!("network: connection {way} {peer}: classical, {}: it offered no hybrid handshake", s.words());
        }
        Some(s @ Security::Quic) => log::info!("network: connection {way} {peer}: classical, {}", s.words()),
        None => log::info!("network: connection {way} {peer}: its handshake wasn't recorded"),
    }
}

/// The peer ID at the end of a multiaddr, if it has one.
pub fn peer_of(addr: &Multiaddr) -> Option<PeerId> {
    addr.iter().find_map(|p| match p {
        Protocol::P2p(id) => Some(id),
        _ => None,
    })
}

/// The connection side of a computer, run by one task.
pub(crate) struct SwarmTask {
    pub swarm: Swarm<Behaviour>,
    pub inner: Arc<Inner>,
    pub commands: mpsc::UnboundedReceiver<Command>,
    pub stop: watch::Receiver<bool>,
}

impl SwarmTask {
    pub(crate) async fn run(mut self) {
        let mut tick = tokio::time::interval(Duration::from_secs(10));
        loop {
            tokio::select! {
                _ = self.stop.changed() => break,
                Some(cmd) = self.commands.recv() => self.command(cmd),
                event = self.swarm.select_next_some() => self.event(event),
                _ = tick.tick() => lock(&self.inner.book).expire(now_ms()),
            }
        }
    }

    /// Dials listed provider `i`. Every dial passes here, and goes only to
    /// the entry's contact addresses, never to an address a document names.
    fn dial(&mut self, id: u64) {
        let Some(entry) = self.inner.listed.entry(id) else { return };
        if self.inner.listed.peer(id).is_some_and(|p| self.inner.connected(&p)) {
            return;
        }
        // On Tor, a direct address is dropped unless allow_direct lets it
        // through for a provider whose contact gives no onion address.
        let addrs = self.inner.dialing.dial_addrs(&entry.contact);
        let addrs = if self.inner.post_quantum { prefer_noise(addrs) } else { addrs };
        if addrs.is_empty() {
            let why = format!(
                "its contact gives no address this computer dials on {}{}",
                self.inner.dialing.transport,
                if self.inner.dialing.allow_direct { " with allow_direct" } else { "" }
            );
            self.inner.listed.undialable(id, why);
            return;
        }
        // A dial to it is under way: over Tor one takes up to 2 minutes,
        // and this asks every 10 s.
        let Some(plan) = self.inner.listed.plan(id, addrs, &self.inner.local_peer) else { return };
        // Each dial takes a new local port. Reusing the listening port, as
        // libp2p does by default, fails on Windows for minutes after a
        // connection to the same address closed (TIME_WAIT), as when a
        // provider comes back on the list.
        let opts = match plan {
            Plan::Peer(p, addrs) => DialOpts::peer_id(p)
                .addresses(addrs)
                .condition(PeerCondition::DisconnectedAndNotDialing)
                .allocate_new_port()
                .build(),
            Plan::Anyone(addr) => DialOpts::unknown_peer_id().address(addr).allocate_new_port().build(),
        };
        let conn = opts.connection_id();
        match self.swarm.dial(opts) {
            Ok(()) => self.inner.listed.dialing(id, conn),
            Err(libp2p::swarm::DialError::DialPeerConditionFalse(_)) => {}
            Err(e) => {
                log::debug!("network: cannot dial provider {}: {e}", entry.contact[0]);
                self.inner.listed.undialable(id, format!("dialing it failed: {e}"));
            }
        }
    }

    fn command(&mut self, cmd: Command) {
        match cmd {
            Command::Dial(id) => self.dial(id),
        }
    }

    fn changed(&self) {
        self.inner.changed.notify_waiters();
    }

    /// Closes a connection that runs on `/noise` with a peer whose
    /// identify, sent inside it, lists the hybrid handshake.
    fn close_stripped(&mut self, peer: &PeerId, id: ConnectionId) {
        log::warn!(
            "network: {peer} offers the hybrid handshake (X25519 and ML-KEM-768), and a connection to it settled on \
             X25519 alone; someone between may have taken the offer out; closing it"
        );
        self.swarm.close_connection(id);
    }

    fn event(&mut self, event: SwarmEvent<BehaviourEvent>) {
        match event {
            SwarmEvent::NewListenAddr { address, .. } => {
                log::info!("network: listening on {address}/p2p/{}", self.inner.local_peer);
                let mut l = lock(&self.inner.listen);
                if !l.contains(&address) {
                    l.push(address);
                }
                drop(l);
                self.inner.republish.notify_one();
            }
            SwarmEvent::ExpiredListenAddr { address, .. } => {
                lock(&self.inner.listen).retain(|a| a != &address);
            }
            SwarmEvent::ConnectionEstablished { peer_id, endpoint, connection_id, .. } => {
                self.inner.listed.connected(connection_id, peer_id);
                let security = self.inner.security.take(&peer_id, &endpoint);
                log_security(&peer_id, &endpoint, security);
                let mut peers = lock(&self.inner.peers);
                let p = peers.entry(peer_id).or_default();
                if p.connections == 0 {
                    p.since_ms = now_ms();
                }
                p.connections += 1;
                p.links.insert(connection_id, Link { security, inbound: endpoint.is_listener(), since_ms: now_ms() });
                let stripped = (self.inner.post_quantum && p.hybrid && security == Some(Security::Classical))
                    .then_some(connection_id);
                // An onion client has no address: the Tor transport gives
                // the service's own in its place.
                let remote = endpoint.get_remote_address();
                p.addr = (!(endpoint.is_listener() && crate::onion::is_onion(remote))).then(|| remote.clone());
                drop(peers);
                if let Some(id) = stripped {
                    self.close_stripped(&peer_id, id);
                }
                self.changed();
            }
            SwarmEvent::ConnectionClosed { peer_id, connection_id, num_established, .. } => {
                let mut peers = lock(&self.inner.peers);
                if num_established == 0 {
                    peers.remove(&peer_id);
                } else if let Some(p) = peers.get_mut(&peer_id) {
                    p.connections = num_established;
                    p.links.remove(&connection_id);
                }
                drop(peers);
                self.changed();
            }
            SwarmEvent::OutgoingConnectionError { connection_id, peer_id, error } => {
                log::debug!("network: dialing {} failed: {error}", peer_id.map(|p| p.to_string()).unwrap_or_default());
                let me = matches!(error, libp2p::swarm::DialError::LocalPeerId { .. }).then_some(self.inner.local_peer);
                self.inner.listed.dial_failed(connection_id, format!("dialing it failed: {error}"), me);
                self.changed();
            }
            SwarmEvent::Behaviour(BehaviourEvent::Identify(identify::Event::Received { peer_id, info, .. })) => {
                let ours = info.protocol_version == self.inner.net.identify_version();
                {
                    let mut peers = lock(&self.inner.peers);
                    let p = peers.entry(peer_id).or_default();
                    p.identified = Some(ours);
                    p.agent = info.agent_version.chars().take(64).collect();
                    p.infer2 = info.protocols.contains(&INFER2_PROTOCOL);
                    p.infer3 = info.protocols.contains(&INFER3_PROTOCOL);
                    p.hybrid = info.protocols.contains(&crate::network::PQ_NOISE_PROTOCOL);
                }
                // A peer that offers the hybrid handshake, on a connection
                // that settled on /noise: someone between may have taken
                // the offer out.
                let stripped: Vec<ConnectionId> = if self.inner.post_quantum {
                    lock(&self.inner.peers).get(&peer_id).map_or_else(Vec::new, |p| {
                        if !p.hybrid {
                            return Vec::new();
                        }
                        p.links
                            .iter()
                            .filter(|(_, l)| l.security == Some(Security::Classical))
                            .map(|(id, _)| *id)
                            .collect()
                    })
                } else {
                    Vec::new()
                };
                for id in stripped {
                    self.close_stripped(&peer_id, id);
                }
                self.changed();
                if !ours {
                    let theirs: String = info.protocol_version.chars().take(64).collect();
                    log::info!(
                        "network: {peer_id} is on {theirs:?}, not {}; disconnecting",
                        self.inner.net.identify_version()
                    );
                    self.inner.listed.note_peer(&peer_id, &format!("it is on another network, {theirs:?}"));
                    let _ = self.swarm.disconnect_peer_id(peer_id);
                } else if self.inner.listed.listed(&peer_id) {
                    self.inner.listed.wake.notify_one();
                }
            }
            SwarmEvent::Behaviour(BehaviourEvent::Identify(identify::Event::Error { peer_id, error, .. })) => {
                // Until identify answers, neither side serves the other's
                // requests on the connection, so the first miss is worth a line.
                let waiting = lock(&self.inner.peers).get(&peer_id).is_some_and(|p| p.identified.is_none());
                let every = self.inner.timing.identify.as_secs();
                if waiting {
                    log::info!("network: identify got no answer from {peer_id}: {error}; it asks again in {every} s");
                } else {
                    log::debug!("network: identify got no answer from {peer_id}: {error}; it asks again in {every} s");
                }
            }
            SwarmEvent::Behaviour(BehaviourEvent::Ping(ping::Event { peer, result: Ok(rtt), .. })) => {
                if let Some(p) = lock(&self.inner.peers).get_mut(&peer) {
                    p.rtt = Some(rtt);
                }
            }
            _ => {}
        }
    }
}

/// Inbound streams whose requester isn't admitted yet: at most this many in
/// all, and from one peer.
pub const MAX_UNADMITTED: u32 = 256;
pub const MAX_UNADMITTED_EACH: u32 = 16;
/// The bytes such streams can make this computer hold, in all and for one
/// peer. Each stream counts the largest first frame its protocol takes,
/// from before its task starts until its requester is admitted, when the
/// protocol's own limits take over: about 60 inference or session requests
/// of a megabyte in all, and 7 from one peer.
pub const UNADMITTED_BYTES: usize = 64 << 20;
pub const UNADMITTED_BYTES_EACH: usize = 8 << 20;

/// The places and bytes taken by inbound streams not admitted yet.
#[derive(Default)]
pub(crate) struct Unadmitted {
    streams: u32,
    bytes: usize,
    each: HashMap<PeerId, (u32, usize)>,
}

/// A place for an inbound stream from `peer` whose first frame takes at most
/// `bytes`, taken before its task starts. None when the stream would take
/// the peer, or every peer together, past a limit above.
pub(crate) fn unadmitted(inner: &Arc<Inner>, peer: &PeerId, bytes: usize) -> Option<Waiting> {
    let mut u = lock(&inner.unadmitted);
    let (n, b) = u.each.get(peer).copied().unwrap_or_default();
    if u.streams >= MAX_UNADMITTED
        || u.bytes + bytes > UNADMITTED_BYTES
        || n >= MAX_UNADMITTED_EACH
        || b + bytes > UNADMITTED_BYTES_EACH
    {
        return None;
    }
    u.streams += 1;
    u.bytes += bytes;
    u.each.insert(*peer, (n + 1, b + bytes));
    Some(Waiting { inner: inner.clone(), peer: *peer, bytes })
}

/// An inbound stream's place until its requester is admitted. Dropping it
/// frees the place.
pub(crate) struct Waiting {
    inner: Arc<Inner>,
    peer: PeerId,
    bytes: usize,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let mut u = lock(&self.inner.unadmitted);
        u.streams = u.streams.saturating_sub(1);
        u.bytes = u.bytes.saturating_sub(self.bytes);
        if let Some((n, b)) = u.each.get_mut(&self.peer) {
            *n = n.saturating_sub(1);
            *b = b.saturating_sub(self.bytes);
            if *n == 0 {
                u.each.remove(&self.peer);
            }
        }
    }
}

/// The peers a computer accepts inbound streams from: on this network, and
/// with fewer than this many of the peer's streams open.
pub(crate) const MAX_INBOUND_PER_PEER: u32 = 16;

/// Takes a place for an inbound stream from `peer`, or None when the peer
/// has too many open.
pub(crate) fn inbound_slot(inner: &Arc<Inner>, peer: &PeerId) -> Option<InboundSlot> {
    let mut peers = lock(&inner.peers);
    let p = peers.get_mut(peer)?;
    if p.inbound >= MAX_INBOUND_PER_PEER {
        return None;
    }
    p.inbound += 1;
    Some(InboundSlot { inner: inner.clone(), peer: *peer })
}

pub(crate) struct InboundSlot {
    inner: Arc<Inner>,
    peer: PeerId,
}

impl Drop for InboundSlot {
    fn drop(&mut self) {
        if let Some(p) = lock(&self.inner.peers).get_mut(&self.peer) {
            p.inbound = p.inbound.saturating_sub(1);
        }
    }
}

/// The accept loops of the quote, inference and docs protocols. Those of
/// the session, hold and egress protocols are in `services`. Each stream
/// takes a place among those not admitted yet before its task starts, and
/// is closed unread when there is none.
pub(crate) fn accept_streams(inner: &Arc<Inner>) -> Result<Vec<JoinHandle<()>>, String> {
    let mut control = inner.control();
    let mut out = Vec::new();
    let mut protocols = vec![QUOTE_PROTOCOL, INFER_PROTOCOL, INFER2_PROTOCOL, DOCS_PROTOCOL, RECEIPT_PROTOCOL];
    if inner.post_quantum {
        protocols.push(INFER3_PROTOCOL);
        // Accepted only so that identify lists it: a stream on it closes at
        // once.
        let mut marker = control
            .accept(crate::network::PQ_NOISE_PROTOCOL)
            .map_err(|e| format!("{}: {e}", crate::network::PQ_NOISE_PROTOCOL))?;
        out.push(tokio::spawn(async move { while marker.next().await.is_some() {} }));
    }
    for protocol in protocols {
        let mut incoming = control.accept(protocol.clone()).map_err(|e| format!("{protocol}: {e}"))?;
        let inner = inner.clone();
        let first = if protocol == INFER_PROTOCOL || protocol == INFER2_PROTOCOL || protocol == INFER3_PROTOCOL {
            crate::frames::MAX_OPEN_BYTES
        } else if protocol == QUOTE_PROTOCOL {
            crate::frames::MAX_QUOTE_BYTES
        } else if protocol == RECEIPT_PROTOCOL {
            crate::receipts::MAX_PATH_BYTES
        } else {
            crate::serve::MAX_DOCS_REQUEST
        };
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
                    let Some(slot) = inbound_slot(&inner, &peer) else {
                        log::debug!("network: {peer} has {MAX_INBOUND_PER_PEER} streams open; dropping one");
                        return;
                    };
                    if protocol == INFER_PROTOCOL {
                        crate::serve::infer(inner, peer, stream, waiting, 1).await;
                    } else if protocol == INFER2_PROTOCOL {
                        crate::serve::infer(inner, peer, stream, waiting, 2).await;
                    } else if protocol == INFER3_PROTOCOL {
                        crate::serve::infer(inner, peer, stream, waiting, 3).await;
                    } else if protocol == RECEIPT_PROTOCOL {
                        crate::receipts::serve_path(inner, peer, stream, waiting).await;
                    } else if protocol == QUOTE_PROTOCOL {
                        crate::serve::quote(inner, peer, stream, waiting).await;
                    } else {
                        crate::serve::docs(inner, peer, stream, waiting).await;
                    }
                    drop(slot);
                });
            }
        }));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tor::ONION_CONNECT_WAIT;
    use crate::Transport;

    /// With Tor, the swarm leaves an onion dial its 100 s and the upgrade
    /// after it: libp2p's own 10 s cut every dial that took longer.
    #[test]
    fn the_swarm_waits_for_an_onion_dial() {
        for t in [Transport::Tor, Transport::Both] {
            let d = Dialing { transport: t, allow_direct: false };
            assert!(connection_timeout(&d) >= ONION_CONNECT_WAIT + Duration::from_secs(15), "{t}");
            assert_eq!(idle_timeout(&d), Duration::from_secs(600));
        }
        assert_eq!(connection_timeout(&Dialing::DIRECT), Duration::from_secs(10), "direct keeps libp2p's");
        assert_eq!(idle_timeout(&Dialing::DIRECT), Duration::from_secs(300));
        assert_eq!(Timing::for_transport(Transport::Tor).connect, Duration::from_secs(60));
        assert_eq!(Timing::for_transport(Transport::Direct).connect, Timing::default().connect);
    }
}
