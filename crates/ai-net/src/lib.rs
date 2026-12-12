//! The 6529 AI network without the chain: a person's 6529 AI uses models
//! that other providers serve on their machines.
//!
//! A computer runs its own libp2p host on a named network. Providers sign a
//! provider document with their serving key, carrying the account's
//! authorization of that key, and a standing offer for each model, and
//! answer `/6529/ai/1/docs` with them. A requester has a list of providers,
//! which stands in for the chain's provider records: it dials each one at
//! its contact addresses and fetches its document and offers from it. It
//! routes an OpenAI request for a model it doesn't serve to the listed
//! providers that offer it, over `/6529/ai/1/infer`, and fails over between
//! them: chat and completions with their tool calls, embeddings, images and
//! speech to text. Nothing is gossiped, and no computer passes on another's
//! document.
//!
//! A provider's document also names the other offers it makes on the
//! network: VM and hosting sessions on `/6529/ai/1/session`, proofs of
//! holding its IPFS pins on `/6529/ai/1/hold`, and its internet access
//! proxy at the far end of `/6529/ai/1/egress`, the tunnel a VM host sends
//! a session's connections through. With the IPFS offer it also gives its
//! Kubo's addresses, which other computers' Kubo dials to fetch registry
//! files from it.
//!
//! | Module | Does |
//! | --- | --- |
//! | [`network`] | The network's name, its NETWORK_ID and tag, the protocol names |
//! | [`call`] | The routes, a transcription's upload, whole replies and tool calls |
//! | [`signed`] | Signed JSON objects and their RFC 8785 canonical form |
//! | [`grant`] | The account's authorization as a document carries it, and its check |
//! | [`doc`] | Provider documents, standing offers, model IDs |
//! | [`book`] | The documents and offers a computer holds, and the rules for taking new ones |
//! | `listed` | The providers list, dialing it, and fetching each provider's document |
//! | [`sources`] | Where the list comes from: the config, the page and later the chain, put together and followed while the host runs |
//! | [`frames`] | The inference stream's frames, quotes, receipts and account proofs |
//! | [`receipts`] | Typed receipts: signed by a provider, checked and kept by a requester, and their paths on `/6529/ai/1/receipt` |
//! | [`tabs`] | Vouchers for 0 on tabs in place of the chain's channels |
//! | [`policy`] | A provider's allowlist, denylist and rate limits |
//! | [`wire`] | Length-prefixed JSON frames on a stream |
//! | `host` | The swarm and the state the protocols share |
//! | `serve` | The provider's side of the protocols, and signing its document and offers |
//! | [`route`] | The requester's side: routing, failover, warm connections |
//! | [`services`] | What the session, hold and egress protocols share: the requester's check, calls and answers |
//! | [`session`] | `/6529/ai/1/session`: VM and hosting sessions for others, their ports, and the proofs that a requester holds a session's secret |
//! | [`session_secrets`] | The secrets of this computer's sessions on other providers, in `keys/sessions.json` |
//! | [`hold`] | `/6529/ai/1/hold`: proofs of holding, answered and checked |
//! | [`egress`] | `/6529/ai/1/egress`: the tunnel to another provider's internet access proxy |
//! | [`status`] | What the page shows |
//! | [`transport`] | Direct, Tor or both, and which of a peer's addresses to dial |
//! | [`tor`] | The Tor client, the libp2p transport over it, and the onion service, from the 6529 validator's p2p crate |
//! | [`onion`] | Onion addresses in multiaddrs, from the 6529 validator's p2p crate |
//!
//! On Tor, a provider publishes an onion service and gives its address in
//! its document, and a requester dials it through Tor, in an isolation
//! group for each provider. Not built: payment, and the first-contact
//! proofs that need balances. The chain's provider records plug in as a
//! [`ProviderSource`], which the chain's reader implements.

pub mod book;
pub mod call;
pub mod doc;
pub mod egress;
pub mod frames;
pub mod grant;
pub mod hold;
mod host;
mod listed;
pub mod network;
pub mod onion;
pub mod peer_key;
pub mod policy;
pub mod pq_noise;
pub mod receipts;
pub mod route;
mod serve;
pub mod services;
pub mod session;
pub mod session_secrets;
pub mod signed;
pub mod sources;
pub mod status;
pub mod tabs;
pub mod tor;
pub mod transport;
pub mod wire;

use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::io::AsyncWriteExt as _;
use futures::Stream;
use serde_json::Value;
use tokio::sync::{mpsc, watch, Notify};
use tokio::task::JoinHandle;

pub use book::ModelGroup;
pub use call::{Call, Route, Upload};
pub use egress::{EgressError, EgressHost, Pipe};
pub use frames::Usage;
pub use hold::{HoldBlocks, HoldReport, HoldVerdict};
pub use host::{
    now_ms, peer_of, NetConfig, OfferedModel, ProviderSetup, Timing, MAX_UNADMITTED, MAX_UNADMITTED_EACH, ONION_PORT,
    UNADMITTED_BYTES, UNADMITTED_BYTES_EACH,
};
pub use libp2p::identity::Keypair;
pub use libp2p::{Multiaddr, PeerId};
pub use listed::{ProviderEntry, MAX_CONTACT, MAX_CONTACT_BYTES};
pub use network::{NetworkId, DEFAULT_NETWORK};
pub use policy::Policy;
pub use route::{ChatEvent, ChatOptions, RouteError, Typed};
pub use services::{BoxIo, Compat, Io, IpfsPeer, NetServices, RemoteError, Requester};
pub use session::{SessionCall, SessionError, SessionHost};
pub use sources::{ProviderSource, Providers, Source};
pub use status::NetStatus;
pub use transport::{Dialing, Transport};

use crate::frames::{DocsAnswer, QuoteAnswer, QuoteRequest, MAX_QUOTE_BYTES, VERSION};
use crate::host::{lock, Inner, Serving};
use crate::network::QUOTE_PROTOCOL;
use crate::signed::{hex32, random32};
use crate::wire::{read_frame, write_frame};

/// The largest provider document on the network, in bytes.
pub const MAX_DOC_BYTES: usize = 16_384;
/// The largest standing offer, in bytes.
pub const MAX_OFFER_BYTES: usize = 2_048;
pub use egress::EGRESS_PROTOCOL;
pub use hold::HOLD_PROTOCOL;
pub use session::SESSION_PROTOCOL;

/// One piece of an engine's reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    /// Text the engine streamed: the reply's, and its reasoning's.
    Text { text: String, reasoning: String },
    /// Tool-call deltas the engine streamed, each as it came in
    /// `delta.tool_calls`.
    Tools(Vec<Value>),
    /// A whole reply, in place of any text: the reply of a route that
    /// doesn't stream, or an engine's reply other than HTTP 2xx.
    Reply { status: u16, content_type: String, body: Vec<u8> },
    /// The end, with the engine's usage when it gave one.
    Done { usage: Option<Usage>, finish: String },
}

/// An engine's reply, piece by piece. An `Err` ends it.
pub type Pieces = Pin<Box<dyn Stream<Item = Result<Piece, String>> + Send>>;

/// Pieces from a channel that an engine's task fills. Dropping them closes
/// the channel, so the task's next send fails and it can stop.
pub fn pieces_from(mut rx: mpsc::Receiver<Result<Piece, String>>) -> Pieces {
    Box::pin(futures::stream::poll_fn(move |cx| rx.poll_recv(cx)))
}

/// What runs a provider's requests: the service passes them to the engine
/// that serves the model on this computer.
pub trait Engine: Send + Sync {
    /// Runs `call`, whose request names `model`, the provider's own name. A
    /// streamed route's request has `stream` set. Dropping the pieces stops
    /// the request.
    fn run(&self, model: &str, call: Call) -> Pieces;
}

/// A running host.
pub struct Net {
    inner: Arc<Inner>,
    stop: watch::Sender<bool>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    swarm: Mutex<Option<JoinHandle<()>>>,
}

impl Net {
    /// Starts the host: listens, serves the protocols, and dials the listed
    /// providers. It returns once it listens, or after 2 seconds.
    ///
    /// # Errors
    ///
    /// A listen address it can't use, or a provider whose contact
    /// [`ProviderEntry::check`] refuses.
    pub async fn start(cfg: NetConfig) -> Result<Net, String> {
        let listed = listed::ProviderList::new(cfg.providers.iter().map(|e| (e.clone(), Source::Config)).collect())?;
        let secrets = session_secrets::Secrets::open(cfg.data_dir.as_deref())?;
        let tor = match (cfg.dialing.transport.uses_tor(), &cfg.data_dir) {
            (false, _) => None,
            (true, None) => {
                return Err(format!("transport {} needs a data folder for Tor's state", cfg.dialing.transport))
            }
            (true, Some(data)) => {
                let settings = tor::TorSettings {
                    full_vanguards: cfg.onion_service,
                    ..tor::TorSettings::in_dir(data.join("tor"))
                }
                .checked_from(data);
                Some(tor::Tor::new(&settings).map_err(|e| format!("Tor: {e}"))?)
            }
        };
        let security = Arc::new(pq_noise::SecurityTable::default());
        let host::Built { swarm, onion, offer } = host::build_swarm(&cfg, tor.as_ref(), &security)?;
        let control = swarm.behaviour().stream.new_control();
        let local_peer = *swarm.local_peer_id();
        let receipts = receipts::Receipts::open(cfg.data_dir.as_deref(), *cfg.network.id(), &local_peer)?;
        let (cmd, commands) = mpsc::unbounded_channel();
        let (stop, stop_rx) = watch::channel(false);
        let inner = Arc::new(Inner {
            net: cfg.network.clone(),
            local_peer,
            policy: cfg.policy.clone(),
            prove_account: cfg.prove_account,
            timing: cfg.timing.clone(),
            software: cfg.software.clone(),
            announce: cfg.announce.clone(),
            book: Mutex::new(book::Book::new(cfg.network.clone())),
            peers: Mutex::default(),
            changed: Notify::new(),
            cmd,
            control: Mutex::new(control),
            listen: Mutex::default(),
            counters: host::Counters::default(),
            provider: Mutex::new(None),
            identity: Mutex::new(None),
            serving: Mutex::new(Serving::Off),
            republish: Notify::new(),
            docs_answer: Mutex::default(),
            accept_delay: Mutex::default(),
            prices: Mutex::default(),
            channels: Default::default(),
            stats: Mutex::default(),
            used: Mutex::default(),
            limiter: policy::Limiter::default(),
            ttfts: Mutex::default(),
            rates: Mutex::default(),
            listed,
            sources: Mutex::default(),
            ext: services::ServiceState::default(),
            secrets,
            dialing: cfg.dialing,
            tor,
            onion,
            tor_connected: Mutex::default(),
            tor_error: Mutex::default(),
            dial_private_addrs: cfg.dial_private_addrs,
            unadmitted: Mutex::default(),
            wrong_receipts: std::sync::atomic::AtomicBool::new(false),
            wrong_typed: std::sync::atomic::AtomicBool::new(false),
            v1_only: std::sync::atomic::AtomicBool::new(false),
            post_quantum: cfg.post_quantum,
            security,
            offer_hybrid: offer,
            wrong_pq: std::sync::atomic::AtomicBool::new(false),
            omit_pq: std::sync::atomic::AtomicBool::new(false),
            v2_only: std::sync::atomic::AtomicBool::new(false),
            pq_key: Mutex::default(),
            receipts,
        });
        let mut tasks = host::accept_streams(&inner)?;
        tasks.extend(services::accept_streams(&inner)?);
        if inner.tor.is_some() {
            tasks.push(tokio::spawn(host::run_tor(inner.clone(), stop_rx.clone())));
        }
        let task = host::SwarmTask { swarm, inner: inner.clone(), commands, stop: stop_rx.clone() };
        let swarm = tokio::spawn(task.run());
        tasks.push(tokio::spawn(serve::publisher(inner.clone(), stop_rx.clone())));
        tasks.push(tokio::spawn(listed::keep(inner.clone(), stop_rx.clone())));
        tasks.push(tokio::spawn(receipts::keep_leaves(inner.clone(), stop_rx.clone())));
        tasks.push(tokio::spawn(receipts::keep_paths(inner.clone(), stop_rx.clone())));
        tasks.push(tokio::spawn(route::keep_warm(inner.clone(), stop_rx)));
        let want = if cfg.dialing.listens_direct() { cfg.listen.len() } else { 0 } + usize::from(inner.onion.is_some());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while lock(&inner.listen).len() < want && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        log::info!(
            "network: {} ({}) as peer {local_peer}, on {}{}",
            inner.net.name(),
            inner.net.tag(),
            cfg.dialing.transport,
            match &inner.onion {
                Some(o) => format!(", onion service {}", o.address()),
                None => String::new(),
            }
        );
        Ok(Net { inner, stop, tasks: Mutex::new(tasks), swarm: Mutex::new(Some(swarm)) })
    }

    /// This computer's peer ID.
    pub fn peer_id(&self) -> PeerId {
        self.inner.local_peer
    }

    /// The network it is on.
    pub fn network(&self) -> &NetworkId {
        &self.inner.net
    }

    /// The addresses it listens on, as libp2p reports them.
    pub fn listening(&self) -> Vec<Multiaddr> {
        lock(&self.inner.listen).clone()
    }

    /// Sets what this computer serves, or None to serve nothing. A change
    /// signs a new document at once, or as soon as the book takes one from
    /// its key, which `/6529/ai/1/docs` then answers with.
    pub fn set_provider(&self, setup: Option<ProviderSetup>) {
        let mut p = lock(&self.inner.provider);
        let same = match (&*p, &setup) {
            (Some(a), Some(b)) => a.same_as(b),
            (None, None) => true,
            _ => false,
        };
        let off = setup.is_none();
        *p = setup;
        drop(p);
        if off {
            *lock(&self.inner.serving) = Serving::Off;
        }
        if !same {
            self.inner.republish.notify_one();
        }
    }

    /// Sets what this computer charges for each model it offers, in base
    /// units of the chain's currency per million tokens. Its offers name
    /// the prices from their next signing.
    pub fn set_prices(&self, prices: ai_pay::tab::Prices) {
        *lock(&self.inner.prices) = prices;
    }

    /// What this computer charges.
    pub fn prices(&self) -> ai_pay::tab::Prices {
        *lock(&self.inner.prices)
    }

    /// The pay key that signs this computer's vouchers: the voucher key of
    /// the channels it opens.
    pub fn pay_key(&self) -> ai_pay::messages::PayKey {
        self.inner.receipts.payer.pay_key()
    }

    /// Sets where the chain's channels come from, for both sides: the
    /// channels this computer pays on and those that pay it.
    pub fn set_channels(&self, channels: Option<Arc<dyn tabs::Channels>>) {
        self.inner.receipts.payer.set_channels(channels.clone());
        *self.inner.channels.write().unwrap_or_else(|p| p.into_inner()) = channels;
    }

    /// Sets what this computer serves on the network beside inference. A
    /// change in the offers its document names signs a new document.
    pub fn set_services(&self, services: NetServices) {
        let mut held = lock(&self.inner.ext.services);
        let changed = held.offers != services.offers || held.ipfs != services.ipfs;
        *held = services;
        drop(held);
        if changed {
            self.inner.republish.notify_one();
        }
    }

    /// The offers beside inference this computer makes on the network now.
    pub fn service_offers(&self) -> Vec<String> {
        lock(&self.inner.ext.services).offers.clone()
    }

    /// The listed providers whose documents name `offer`, such as `vm` or
    /// `ipfs`, leaving this computer out.
    pub fn providers_offering(&self, offer: &str) -> Vec<status::ProviderView> {
        self.status()
            .providers
            .into_iter()
            .filter(|p| !p.this_computer && p.offers.iter().any(|o| o == offer))
            .collect()
    }

    /// The Kubo addresses of the listed providers whose documents name the
    /// IPFS offer now, leaving this computer out: multiaddrs ending in
    /// `/p2p/<Kubo's peer ID>`, for this computer's Kubo to dial. None on
    /// Tor without `allow_direct`: Kubo dials directly, which would show
    /// each provider this computer's IP address. Private and loopback
    /// addresses, and names, are left out unless the config allows them
    /// (`dial_private_addrs`).
    pub fn ipfs_peers(&self) -> Vec<String> {
        if !self.inner.dialing.direct_transports() {
            return Vec::new();
        }
        let now = now_ms();
        let docs = lock(&self.inner.book).docs();
        let addrs = docs
            .into_iter()
            .filter(|(d, c)| {
                c.peer != self.inner.local_peer
                    && d.body.expires > now
                    && d.body.offers.iter().any(|o| o == services::IPFS)
            })
            .flat_map(|(d, _)| d.body.ipfs_addrs);
        doc::dialable(addrs, self.inner.dial_private_addrs)
    }

    /// Serves nothing, and says why on the page: the config offers models,
    /// but none can be served yet.
    pub fn set_waiting(&self, why: String) {
        *lock(&self.inner.provider) = None;
        *lock(&self.inner.serving) = Serving::Waiting(why);
    }

    /// Sets the serving key and authorization this computer proves its
    /// account with, to providers that serve only requesters that do. None
    /// proves nothing.
    pub fn set_identity(&self, identity: Option<(Arc<ai_keys::serving::ServingKey>, grant::GrantProof)>) {
        *lock(&self.inner.identity) = identity;
    }

    /// The latest authorization that lists `key` in a document this
    /// computer holds. A computer added to an account on another computer
    /// learns it here, from that computer's document, once its providers
    /// list names that computer.
    pub fn grant_listing(&self, key: &[u8; 32]) -> Option<grant::GrantProof> {
        lock(&self.inner.book).grant_listing(key)
    }

    /// The current authorization for both serving and proving an identity.
    ///
    /// # Errors
    ///
    /// A signed record fails verification or names a different account.
    pub fn serving_grant(&self, dir: &std::path::Path, key: &[u8; 32]) -> Result<Option<grant::GrantProof>, String> {
        self.checked_serving_grant(dir, key).map_err(grant::ListingError::message)
    }

    /// The same lookup for callers that need to distinguish a network switch.
    ///
    /// # Errors
    ///
    /// A local authorization names another network, predates network IDs, or fails a check.
    pub fn checked_serving_grant(
        &self,
        dir: &std::path::Path,
        key: &[u8; 32],
    ) -> Result<Option<grant::GrantProof>, grant::ListingError> {
        grant::effective_listing(dir, key, self.network(), |account| {
            let book = lock(&self.inner.book);
            match account {
                Some(a) => book.latest_grant(a),
                None => book.grant_listing(key),
            }
        })
    }

    /// Answers `/6529/ai/1/docs` with `answer` as it is, in place of this
    /// computer's own document and offers, or with its own again when
    /// None: for tests of what a requester does with a bad answer.
    #[doc(hidden)]
    pub fn answer_docs_with(&self, answer: Option<DocsAnswer>) {
        *lock(&self.inner.docs_answer) = answer;
    }

    /// Signs each receipt over an output other than the reply sent, as a
    /// faulty provider would: for tests of what a requester does with a
    /// receipt that doesn't check.
    #[doc(hidden)]
    pub fn sign_wrong_receipts(&self, on: bool) {
        self.inner.wrong_receipts.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// Signs each typed receipt over an output other than the reply sent:
    /// for tests of what a requester does with a typed receipt that doesn't
    /// check.
    #[doc(hidden)]
    pub fn sign_wrong_typed_receipts(&self, on: bool) {
        self.inner.wrong_typed.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// Offers `/noise` alone on new TCP and Tor connections while identify
    /// still lists the hybrid handshake, as on a connection an attacker
    /// downgraded: for tests of the check that closes such connections.
    #[doc(hidden)]
    pub fn offer_hybrid(&self, on: bool) {
        self.inner.offer_hybrid.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// Sends each typed receipt without its ML-DSA signature, as an
    /// Ed25519 forger would: for tests of a requester that requires it.
    #[doc(hidden)]
    pub fn omit_pq_signatures(&self, on: bool) {
        self.inner.omit_pq.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// Opens `/6529/ai/2/infer` at most, as 0.1.0-rc.10 does: for tests of
    /// a requester that holds a provider's ML-DSA key.
    #[doc(hidden)]
    pub fn speak_v2_at_most(&self, on: bool) {
        self.inner.v2_only.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// Signs each typed receipt's ML-DSA signature over other bytes: for
    /// tests of what a requester does with one that doesn't check.
    #[doc(hidden)]
    pub fn sign_wrong_pq_receipts(&self, on: bool) {
        self.inner.wrong_pq.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// Opens `/6529/ai/1/infer` to every provider, with no voucher, as
    /// 0.1.0-rc.9.1 does: for tests of a provider serving such a requester.
    #[doc(hidden)]
    pub fn speak_v1_only(&self, on: bool) {
        self.inner.v1_only.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// Runs the minute's receipt work as at `now_ms`: signs the leaves of
    /// the hours ended by then, and asks for the paths of the receipts due
    /// then. For tests that can't wait for an hour to end.
    #[doc(hidden)]
    pub async fn receipt_work_at(&self, now_ms: u64) {
        receipts::once(&self.inner, now_ms).await;
    }

    /// The typed receipts this computer keeps, and the requests since it
    /// started whose provider sent none or one that didn't check, newest
    /// first: what `GET /ai/v1/network/receipts` answers.
    pub fn receipts(&self, limit: usize) -> Vec<receipts::ReceiptView> {
        let now = now_ms();
        let book = lock(&self.inner.book);
        self.inner.receipts.list(limit, |m| book.model_name(m, now))
    }

    /// The typed receipt kept with digest `digest`.
    pub fn receipt(&self, digest: &[u8; 32]) -> Option<ai_receipts::held::HeldReceipt> {
        self.inner.receipts.held.get(digest)
    }

    /// Holds back each `accepted` this computer sends by `delay`, as a slow
    /// Tor circuit does: for tests of what a requester waits for.
    #[doc(hidden)]
    pub fn delay_accepted_by(&self, delay: std::time::Duration) {
        *lock(&self.inner.accept_delay) = delay;
    }

    /// Whether this computer serves on the network now.
    pub fn serving(&self) -> bool {
        *lock(&self.inner.serving) == Serving::On
    }

    /// The providers that offer the model `asked` for `route` now: each
    /// one's account and the prices of its offer.
    pub fn offers_of(&self, asked: &str, route: Route) -> Vec<(ai_keys::Address, ai_pay::tab::Prices)> {
        let book = lock(&self.inner.book);
        let now = now_ms();
        let Some(g) = book.resolve(asked, Some(route.modality()), now, Some(&self.inner.local_peer)) else {
            return Vec::new();
        };
        book.candidates(&g.model_id, now, Some(&self.inner.local_peer))
            .into_iter()
            .map(|c| (c.account, c.offer.prices().unwrap_or_default()))
            .collect()
    }

    /// The models the listed providers offer now.
    pub fn models(&self) -> Vec<ModelGroup> {
        lock(&self.inner.book).models(now_ms(), Some(&self.inner.local_peer))
    }

    /// Routes an OpenAI chat request for the model `asked`, as
    /// [`Net::send`] does.
    ///
    /// # Errors
    ///
    /// As [`Net::send`].
    pub fn chat(
        &self,
        asked: &str,
        request: Value,
        opts: ChatOptions,
    ) -> Result<(ModelGroup, mpsc::Receiver<ChatEvent>), RouteError> {
        self.send(asked, Call::chat(request), opts)
    }

    /// Routes `call` for the model `asked` to the providers that offer it
    /// for the call's route. `asked` is `<name>@<8 hex>`, a name, or the
    /// model's whole ID in hex. The events say which provider serves it,
    /// carry the reply, and end with `Done` or `Failed`.
    ///
    /// # Errors
    ///
    /// No provider offers the model for that route, or the request is too
    /// large or malformed.
    pub fn send(
        &self,
        asked: &str,
        call: Call,
        opts: ChatOptions,
    ) -> Result<(ModelGroup, mpsc::Receiver<ChatEvent>), RouteError> {
        route::send(&self.inner, asked, call, opts)
    }

    /// The model on the network that `asked` names for `route`, if a
    /// provider offers it now.
    pub fn resolve(&self, asked: &str, route: Route) -> Option<ModelGroup> {
        lock(&self.inner.book).resolve(asked, Some(route.modality()), now_ms(), Some(&self.inner.local_peer))
    }

    /// The network models that `entries`, the models an app key names,
    /// name now: by the whole ID, or by `<name>@<8 hex>` while no other ID
    /// shares it. A bare name names none.
    pub fn models_named(&self, entries: &[String]) -> std::collections::HashSet<[u8; 32]> {
        lock(&self.inner.book).models_named(entries, now_ms(), Some(&self.inner.local_peer))
    }

    /// Opens a stream to `peer` on `protocol` and hands it over as it is:
    /// for tests of what a provider does with a stream that keeps to no
    /// protocol.
    #[doc(hidden)]
    pub async fn raw_stream(&self, peer: PeerId, protocol: &'static str) -> Result<libp2p::Stream, String> {
        let protocol = libp2p::StreamProtocol::new(protocol);
        self.inner.control().open_stream(peer, protocol).await.map_err(|e| e.to_string())
    }

    /// Asks `peer` for its offers of `model_id`, or of every model.
    ///
    /// # Errors
    ///
    /// No connection, no stream, or a broken answer.
    pub async fn quote(&self, peer: PeerId, model_id: Option<[u8; 32]>) -> Result<QuoteAnswer, String> {
        let nonce = random32()?;
        let req = QuoteRequest {
            version: VERSION,
            nonce: hex32(&nonce),
            model_id: model_id.map(|m| hex32(&m)),
            requester: None,
        };
        let work = async {
            let mut s = self.inner.control().open_stream(peer, QUOTE_PROTOCOL).await.map_err(|e| e.to_string())?;
            write_frame(&mut s, &req, MAX_QUOTE_BYTES).await.map_err(|e| e.to_string())?;
            let a = read_frame(&mut s, MAX_QUOTE_BYTES).await.map_err(|e| e.to_string())?;
            let _ = s.close().await;
            Ok(a)
        };
        tokio::time::timeout(Duration::from_secs(10), work).await.map_err(|_| "no answer in 10 s".to_string())?
    }

    /// Puts `entries` in the providers list's place while the host runs,
    /// with `sources`, what the page shows of where they came from. An entry
    /// already listed keeps its connection and its document. A provider that
    /// left the list loses its document and offers, so no new request goes
    /// to it; a request to it under way goes on to its end. Its connections
    /// stay, since it can use them to reach this computer. New entries are
    /// dialed at once, and one that comes back fetches its document at once.
    ///
    /// # Errors
    ///
    /// An entry whose contact [`ProviderEntry::check`] refuses. The list
    /// stays as it was.
    pub fn set_providers(
        &self,
        entries: Vec<(ProviderEntry, Source)>,
        sources: Vec<sources::SourceView>,
    ) -> Result<(), String> {
        let changed = self.inner.listed.replace(entries)?;
        *lock(&self.inner.sources) = sources;
        let gone: Vec<PeerId> = changed.gone.into_iter().filter(|p| *p != self.inner.local_peer).collect();
        let mut book = lock(&self.inner.book);
        for p in &gone {
            book.drop_peer(p);
        }
        drop(book);
        // A provider back on the list is asked for its document at once,
        // on the connection it may still have.
        let mut peers = lock(&self.inner.peers);
        for p in &changed.back {
            if let Some(s) = peers.get_mut(p) {
                s.synced = None;
            }
        }
        drop(peers);
        self.inner.listed.wake.notify_one();
        for p in gone {
            log::info!("network: {p} left the providers list; its document is dropped");
        }
        Ok(())
    }

    /// Changes to true when the host stops.
    pub fn stopped(&self) -> watch::Receiver<bool> {
        self.stop.subscribe()
    }

    /// What the page shows.
    pub fn status(&self) -> NetStatus {
        status::status(&self.inner)
    }

    /// Stops the host and closes every connection.
    pub async fn stop(&self) {
        let _ = self.stop.send(true);
        if let Some(o) = &self.inner.onion {
            o.close();
        }
        let swarm = lock(&self.swarm).take();
        if let Some(s) = swarm {
            let _ = s.await;
        }
        let tasks = std::mem::take(&mut *lock(&self.tasks));
        for t in tasks {
            t.abort();
            let _ = t.await;
        }
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        if let Some(o) = &self.inner.onion {
            o.close();
        }
        for t in lock(&self.tasks).iter() {
            t.abort();
        }
    }
}
