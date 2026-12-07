//! What the page shows of the network: `GET /ai/v1/network`'s answer.

use std::sync::atomic::Ordering;

use serde::Serialize;

use crate::host::{lock, now_ms, Inner, Serving};
use crate::signed::short_key;

/// The network as this computer sees it.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct NetStatus {
    /// The network's name, and the first 8 hex digits of its ID.
    pub network: String,
    pub tag: String,
    /// This computer's peer ID.
    pub peer_id: String,
    /// The addresses it listens on, and those its document gives.
    pub listening: Vec<String>,
    pub announce: Vec<String>,
    pub peers: Vec<PeerView>,
    /// The providers this computer uses, from every source in turn, and
    /// what it got from each.
    pub listed: Vec<ListedView>,
    /// Where the list comes from: the config, the page and the chain, each
    /// with its count and any problem. Empty while nothing follows the
    /// sources, and the config's list is the whole list.
    pub sources: Vec<crate::sources::SourceView>,
    /// The provider documents this computer holds: its own, and those of
    /// the listed providers.
    pub providers: Vec<ProviderView>,
    pub models: Vec<NetModelView>,
    pub serving: ServingView,
    pub counts: CountsView,
    /// What this computer serves for others beside inference.
    pub services: ServicesView,
    /// How it connects, and what peers can see of it.
    pub transport: TransportView,
    /// Typed receipts and vouchers, as requester and as provider.
    pub receipts: ReceiptsView,
}

/// Typed receipts and vouchers ([`crate::receipts`], [`crate::tabs`]).
/// Every voucher authorizes 0: no money moves, and nothing is redeemed.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ReceiptsView {
    /// The Ed25519 pay key that signs this computer's vouchers, `0x` hex.
    pub pay_key: String,
    /// As requester: the typed receipts kept, by what checking each one's
    /// path to its hourly leaf found ([`ai_receipts::held`]).
    pub held: u64,
    pub included: u64,
    pub missing: u64,
    pub conflict: u64,
    pub refused: u64,
    pub expired: u64,
    /// As requester: of the typed receipts kept, those that came with the
    /// serving key's ML-DSA-65 signature beside the Ed25519 one. The rest
    /// are signed with Ed25519 alone.
    pub post_quantum: u64,
    /// As requester, since the service started: requests a provider served
    /// with no typed receipt, as 0.1.0-rc.9.1 does, and with one that
    /// didn't check.
    pub without: u64,
    pub unchecked: u64,
    /// Paths this computer asked providers for.
    pub paths_asked: u64,
    /// As provider, since the service started: typed receipts signed,
    /// vouchers taken and refused, acks taken, and paths answered.
    pub signed: u64,
    /// As provider, since the service started: typed receipts also signed
    /// with the serving key's ML-DSA-65 key, on `/6529/ai/3/infer`.
    pub pq_signed: u64,
    pub vouchers_taken: u64,
    pub vouchers_refused: u64,
    pub acks: u64,
    pub paths_answered: u64,
    /// As provider: the tabs it keeps now.
    pub tabs: u64,
}

/// The transport in use: direct, Tor or both, and Tor's state.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TransportView {
    /// `direct`, `tor` or `both`.
    #[cfg_attr(feature = "ts", ts(type = "\"direct\" | \"tor\" | \"both\""))]
    pub mode: String,
    /// On `tor`: whether it dials a provider's direct addresses when the
    /// provider gives no onion address.
    pub allow_direct: bool,
    /// Whether peers can learn this computer's IP address from the
    /// network: from its document or from its connections to them.
    pub shows_ip: bool,
    /// Its onion service's address, `/onion3/<address>:<port>`, while it
    /// runs one, and the service's state as Arti reports it: `running`,
    /// `bootstrapping`, `recovering` and the like.
    pub onion: Option<String>,
    pub onion_state: Option<String>,
    /// Arti's words for the onion service's most severe problem.
    pub onion_problem: Option<String>,
    /// The Tor client, on `tor` or `both`.
    pub tor: Option<TorView>,
}

/// The Tor client's state.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TorView {
    /// Whether it can build circuits.
    pub ready: bool,
    /// Its bootstrap, 0 to 100.
    pub percent: u8,
    /// Arti's words for its bootstrap.
    pub progress: String,
    /// What holds it up, in Arti's words, or the last bootstrap error.
    pub blocked: Option<String>,
    /// How long it took to connect at start, in milliseconds, once it has.
    pub connected_ms: Option<u64>,
}

/// A peer this computer is connected to.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PeerView {
    pub peer_id: String,
    pub address: Option<String>,
    /// Whether identify named this network.
    pub network: PeerNetwork,
    /// The program it says it runs, from identify.
    pub agent: String,
    /// Unix milliseconds when the connection came up.
    pub since: u64,
    /// The last round trip to it that libp2p's ping measured, in
    /// milliseconds: a peer reached through Tor takes the circuit's.
    pub rtt_ms: Option<u64>,
    /// Each connection up with it, oldest first.
    pub connections: Vec<ConnectionView>,
}

/// One connection to a peer, and what secures it.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ConnectionView {
    /// Whether the peer dialed this computer.
    pub inbound: bool,
    /// Unix milliseconds when it came up.
    pub since: u64,
    /// `hybrid`: X25519 and ML-KEM-768. `classical`: X25519 alone, with a
    /// peer that offered no hybrid handshake. `quic`: QUIC's TLS, classical.
    /// Null when the handshake wasn't recorded.
    pub security: Option<crate::pq_noise::Security>,
    /// Whether the session keys depend on a post-quantum secret.
    pub post_quantum: bool,
    /// The key exchange in words, such as `X25519 and ML-KEM-768 (Noise)`.
    pub key_exchange: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum PeerNetwork {
    This,
    Other,
    Unknown,
}

/// A provider on the providers list.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ListedView {
    /// What the page names it by to remove it: [`crate::sources::entry_key`].
    pub key: String,
    /// Where it came from.
    pub source: crate::sources::Source,
    /// Its contact addresses: the only ones this computer dials it at.
    pub contact: Vec<String>,
    /// Its peer ID: the contact's, or the one that answered at the contact.
    pub peer_id: Option<String>,
    /// The account its document carries while one is held, else the one
    /// the entry names.
    pub account: Option<String>,
    pub state: ListedState,
    /// Why its document isn't held, or why the last dial or fetch failed.
    pub problem: Option<String>,
    /// Unix milliseconds when its document last came.
    pub fetched: Option<u64>,
    /// The last round trip to it that libp2p's ping measured, in
    /// milliseconds, while a connection is up: through Tor, the circuit's.
    pub rtt_ms: Option<u64>,
    /// The models and offers its document names, while one is held.
    pub models: Vec<String>,
    pub offers: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum ListedState {
    /// The list names this computer, which never dials itself.
    This,
    /// A connection is up, and its document is held.
    Reached,
    /// A connection is up, and no document of it is held.
    Connected,
    /// No connection is up. A document held from before still counts
    /// until it expires.
    Unreached,
}

/// A provider document this computer holds.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProviderView {
    pub account: String,
    /// The serving key's code: its last 8 hex digits.
    pub key: String,
    pub peer_id: String,
    pub addresses: Vec<String>,
    /// The offers its document names: `inference`, `vm`, `hosting`, `ipfs`
    /// and `internet-access`.
    pub offers: Vec<String>,
    /// The sandbox its `vm` and `hosting` offers run sessions in, by offer
    /// name, numbered as an offer's `isolation` (specification, section
    /// 3.4). Empty when its document gives none.
    pub isolation: std::collections::BTreeMap<String, u8>,
    pub models: Vec<String>,
    pub auth_version: u64,
    /// Unix milliseconds when it was signed, and when it expires.
    pub signed: u64,
    pub expires: u64,
    pub this_computer: bool,
    pub connected: bool,
}

/// A model on the network.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct NetModelView {
    /// What a request names: `<name>@<8 hex>`.
    pub id: String,
    pub name: String,
    pub class: String,
    /// `chat`, `embeddings`, `image` or `speech-to-text`.
    pub modality: String,
    pub providers: u32,
    /// The lowest prices a provider of it asks, per million input and
    /// output tokens in base units of the chain's currency, as decimals;
    /// null when one serves it free.
    pub price_in_per_m: Option<String>,
    pub price_out_per_m: Option<String>,
}

/// Whether this computer serves on the network.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ServingView {
    pub state: ServingState,
    /// Why it waits.
    pub detail: Option<String>,
    pub account: Option<String>,
    pub models: Vec<String>,
    pub running: u32,
    pub max_concurrent: u32,
    pub require_account: bool,
    /// The offers its document names beside inference.
    pub offers: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum ServingState {
    /// The config offers no model.
    Off,
    /// It offers models, but can't serve yet; `detail` says why.
    Waiting,
    On,
}

/// What this computer serves for others on the session, hold and egress
/// protocols.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ServicesView {
    /// The offers its document names beside inference.
    pub offers: Vec<String>,
    /// Sessions started here for others since the service started.
    pub sessions: Vec<ServedSessionView>,
    /// Egress tunnels open here for sessions on other computers.
    pub tunnels: Vec<TunnelView>,
    /// Calls on sessions answered, challenges answered and failed here,
    /// challenges this computer sent to others, connections made for
    /// others' tunnels, and requests refused on these protocols.
    pub session_calls: u64,
    pub holds_answered: u64,
    pub holds_failed: u64,
    pub holds_checked: u64,
    pub egress_connections: u64,
    pub refused: u64,
}

/// A session started here for another computer.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ServedSessionView {
    pub id: String,
    /// Its requester: an account it proved, or its peer.
    pub requester: String,
    /// Unix milliseconds when it started.
    pub started: u64,
    pub suspended: bool,
}

/// An egress tunnel open here for a session on another computer.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TunnelView {
    /// The proxy's client ID, which names its records file.
    pub client: String,
    /// The VM host's peer, and its account when it proved one.
    pub peer_id: String,
    pub requester: String,
    /// The session's ID on the VM host.
    pub session: String,
    /// Unix milliseconds when it opened.
    pub opened: u64,
    /// Connections open now, and made since it opened.
    pub open_now: u32,
    pub connections: u64,
}

/// Counts since the service started.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct CountsView {
    /// Requests this computer served to the end, refused, and failed.
    pub served: u64,
    pub refused: u64,
    pub failed: u64,
    /// Requests this computer sent to the network, how many times one moved
    /// to another provider, and how many no provider served.
    pub sent: u64,
    pub failovers: u64,
    pub send_failed: u64,
    /// Connections closed because they settled on X25519 alone with a peer
    /// whose identify lists the hybrid handshake: someone between may have
    /// taken the offer out.
    pub downgraded: u64,
}

pub(crate) fn status(inner: &Inner) -> NetStatus {
    let now = now_ms();
    let peers_map = lock(&inner.peers).clone();
    let peers = peers_map
        .iter()
        .filter(|(_, p)| p.connections > 0)
        .map(|(id, p)| PeerView {
            peer_id: id.to_string(),
            address: p.addr.as_ref().map(ToString::to_string),
            network: match p.identified {
                Some(true) => PeerNetwork::This,
                Some(false) => PeerNetwork::Other,
                None => PeerNetwork::Unknown,
            },
            agent: p.agent.clone(),
            since: p.since_ms,
            rtt_ms: p.rtt.map(|d| d.as_millis() as u64),
            connections: {
                let mut v: Vec<ConnectionView> = p
                    .links
                    .values()
                    .map(|l| ConnectionView {
                        inbound: l.inbound,
                        since: l.since_ms,
                        security: l.security,
                        post_quantum: l.security.is_some_and(crate::pq_noise::Security::post_quantum),
                        key_exchange: l.security.map(|s| s.words().to_string()),
                    })
                    .collect();
                v.sort_by_key(|c| c.since);
                v
            },
        })
        .collect();
    let (docs, models) = {
        let book = lock(&inner.book);
        (book.docs(), book.models(now, Some(&inner.local_peer)))
    };
    let listed = inner
        .listed
        .snapshot()
        .into_iter()
        .map(|l| {
            let (e, peer, fetched) = (&l.entry, l.peer, l.fetched);
            let doc = peer.and_then(|p| docs.iter().filter(|(_, c)| c.peer == p).max_by_key(|(d, _)| d.body.version));
            let live = peer.and_then(|p| peers_map.get(&p)).filter(|s| s.connections > 0);
            let connected = live.is_some();
            let state = match (peer == Some(inner.local_peer), connected, doc.is_some()) {
                (true, _, _) => ListedState::This,
                (_, true, true) => ListedState::Reached,
                (_, true, false) => ListedState::Connected,
                (_, false, _) => ListedState::Unreached,
            };
            ListedView {
                key: crate::sources::entry_key(e),
                source: l.source,
                contact: e.contact.iter().map(ToString::to_string).collect(),
                peer_id: peer.map(|p| p.to_string()),
                account: doc.map(|(_, c)| c.account).or(e.account).map(|a| a.to_string()),
                state,
                problem: if state == ListedState::This { None } else { fetched.problem },
                fetched: fetched.at,
                rtt_ms: live.and_then(|s| s.rtt).map(|d| d.as_millis() as u64),
                models: doc.map(|(d, _)| d.body.models.iter().map(|m| m.name.clone()).collect()).unwrap_or_default(),
                offers: doc.map(|(d, _)| d.body.offers.clone()).unwrap_or_default(),
            }
        })
        .collect();
    let providers = docs
        .into_iter()
        .map(|(signed, c)| ProviderView {
            account: c.account.to_string(),
            key: short_key(&c.key),
            peer_id: c.peer.to_string(),
            addresses: signed.body.addrs.clone(),
            offers: signed.body.offers.clone(),
            isolation: signed.body.isolation.clone(),
            models: signed.body.models.iter().map(|m| m.name.clone()).collect(),
            auth_version: c.auth_version,
            signed: signed.body.version,
            expires: signed.body.expires,
            this_computer: c.peer == inner.local_peer,
            connected: peers_map.get(&c.peer).is_some_and(|p| p.connections > 0),
        })
        .collect();
    let models = models
        .into_iter()
        .map(|g| NetModelView {
            id: g.id,
            name: g.name,
            class: g.class,
            modality: g.modality,
            providers: g.providers as u32,
            price_in_per_m: crate::doc::price_text(g.prices.in_per_m),
            price_out_per_m: crate::doc::price_text(g.prices.out_per_m),
        })
        .collect();
    let setup = lock(&inner.provider).clone();
    let (state, detail) = match lock(&inner.serving).clone() {
        Serving::Off => (ServingState::Off, None),
        Serving::Waiting(why) => (ServingState::Waiting, Some(why)),
        Serving::On => (ServingState::On, None),
    };
    let serving = ServingView {
        state,
        detail,
        account: setup.as_ref().map(|s| s.grant.account.clone()),
        models: setup.as_ref().map(|s| s.models.iter().map(|m| m.name.clone()).collect()).unwrap_or_default(),
        running: inner.limiter.running(),
        max_concurrent: inner.policy.max_concurrent,
        require_account: inner.policy.requires_account(),
        offers: {
            let s = lock(&inner.ext.services);
            crate::services::SERVICE_OFFERS.iter().filter(|o| s.makes(o)).map(|o| o.to_string()).collect()
        },
    };
    let c = &inner.counters;
    let n = |a: &std::sync::atomic::AtomicU64| a.load(Ordering::Relaxed);
    NetStatus {
        network: inner.net.name().to_string(),
        tag: inner.net.tag(),
        peer_id: inner.local_peer.to_string(),
        listening: lock(&inner.listen).iter().map(ToString::to_string).collect(),
        announce: inner.announce.iter().map(ToString::to_string).collect(),
        peers,
        listed,
        sources: lock(&inner.sources).clone(),
        providers,
        models,
        serving,
        counts: CountsView {
            served: n(&c.served),
            refused: n(&c.refused),
            failed: n(&c.failed),
            sent: n(&c.sent),
            failovers: n(&c.failovers),
            downgraded: n(&c.downgraded),
            send_failed: n(&c.send_failed),
        },
        services: services(inner),
        transport: transport(inner),
        receipts: receipts(inner),
    }
}

fn receipts(inner: &Inner) -> ReceiptsView {
    use ai_receipts::held::Status;
    let r = &inner.receipts;
    let held = r.held.counts();
    let h = |s: Status| held.get(&s).copied().unwrap_or(0) as u64;
    let n = |a: &std::sync::atomic::AtomicU64| a.load(Ordering::Relaxed);
    let word = match r.payer.pay_key() {
        ai_pay::messages::PayKey::Ed25519(k) | ai_pay::messages::PayKey::Secp256k1(k) => k,
    };
    ReceiptsView {
        pay_key: crate::signed::hex32(&word),
        held: h(Status::Held),
        included: h(Status::Included),
        missing: h(Status::Missing),
        conflict: h(Status::Conflict),
        refused: h(Status::Refused),
        expired: h(Status::Expired),
        post_quantum: r.held.post_quantum() as u64,
        without: n(&r.counts.without),
        unchecked: n(&r.counts.unchecked),
        paths_asked: n(&r.counts.paths_asked),
        signed: n(&r.counts.signed),
        pq_signed: n(&r.counts.pq_signed),
        vouchers_taken: n(&r.counts.vouchers),
        vouchers_refused: n(&r.counts.vouchers_refused),
        acks: n(&r.counts.acks),
        paths_answered: n(&r.counts.paths_answered),
        tabs: r.tabs.len() as u64,
    }
}

fn transport(inner: &Inner) -> TransportView {
    let onion = inner.onion.as_ref().map(|o| (o.address().to_string(), o.status()));
    let tor = inner.tor.as_ref().map(|t| {
        let error = lock(&inner.tor_error).clone();
        TorView {
            ready: t.is_ready(),
            percent: t.percent(),
            progress: t.progress(),
            blocked: t.blocked().or(error),
            connected_ms: lock(&inner.tor_connected).map(|d| d.as_millis() as u64),
        }
    });
    TransportView {
        mode: inner.dialing.transport.as_str().to_string(),
        allow_direct: inner.dialing.allow_direct,
        shows_ip: inner.dialing.shows_ip(),
        onion_state: onion.as_ref().map(|(_, s)| s.state.as_str().to_string()),
        onion_problem: onion.as_ref().and_then(|(_, s)| s.problem.clone()),
        onion: onion.map(|(a, _)| a),
        tor,
    }
}

fn services(inner: &Inner) -> ServicesView {
    let e = &inner.ext;
    let n = |a: &std::sync::atomic::AtomicU64| a.load(Ordering::Relaxed);
    let offers = {
        let s = lock(&e.services);
        crate::services::SERVICE_OFFERS.iter().filter(|o| s.makes(o)).map(|o| o.to_string()).collect()
    };
    let sessions = lock(&e.served)
        .iter()
        .map(|(id, s)| ServedSessionView {
            id: id.clone(),
            requester: s.requester.clone(),
            started: s.started_ms,
            suspended: s.suspended,
        })
        .collect();
    let tunnels = lock(&e.tunnels)
        .iter()
        .map(|(client, t)| TunnelView {
            client: client.clone(),
            peer_id: t.peer.to_string(),
            requester: t.requester.clone(),
            session: t.session.clone(),
            opened: t.opened_ms,
            open_now: t.open_now,
            connections: t.connections,
        })
        .collect();
    ServicesView {
        offers,
        sessions,
        tunnels,
        session_calls: n(&e.counts.session_calls),
        holds_answered: n(&e.counts.holds_answered),
        holds_failed: n(&e.counts.holds_failed),
        holds_checked: n(&e.counts.holds_checked),
        egress_connections: n(&e.counts.egress_connections),
        refused: n(&e.counts.refused),
    }
}
