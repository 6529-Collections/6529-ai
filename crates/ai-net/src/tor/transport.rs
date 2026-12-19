//! A libp2p [`Transport`] over Arti: dials `/onion3` addresses by Tor
//! stream, and listens on an onion service.
//!
//! Each onion service this computer dials gets an Arti isolation group of
//! its own, so two providers never share a circuit and can't match a
//! requester by one. A dial that fails gives that service a new group:
//! Arti keeps one connection attempt per service and isolation group and
//! makes every request in the group wait for it, through up to six
//! introduction and rendezvous attempts, so a first attempt that stalled
//! would hold every redial to that provider for minutes. A libp2p
//! connection is one Tor stream for its whole life.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use arti_client::config::onion_service::{OnionServiceConfig, OnionServiceConfigBuilder};
use arti_client::isolation::Isolation;
use arti_client::{DataStream, IntoTorAddr, IsolationToken, StreamPrefs};
use futures::future::BoxFuture;
use libp2p::core::transport::{DialOpts, ListenerId, TransportError, TransportEvent};
use libp2p::core::Transport;
use libp2p::multiaddr::Protocol;
use libp2p::Multiaddr;
use tor_cell::relaycell::msg::{Connected, End, EndReason};
use tor_hsservice::config::TokenBucketConfig;
use tor_proto::stream::IncomingStreamRequest;

use super::{OnionListen, OnionService, Tor, TorError};
use crate::onion::onion3_host;

/// How long an onion connect may take before it is the service's failure:
/// below the dial's own time, [`TOR_UPGRADE_TIMEOUT`] with Noise and yamux,
/// so the dial ends with these words and not a bare timeout.
pub const ONION_CONNECT_WAIT: Duration = Duration::from_secs(100);
/// A dial through Tor, with Noise, yamux and multistream-select, must
/// finish within this. Arti looks an onion service's descriptor up on one
/// directory after another, each with its own circuit to build.
pub const TOR_UPGRADE_TIMEOUT: Duration = Duration::from_secs(120);
/// Noise, yamux and multistream-select must finish within this on a new
/// inbound connection over Tor: a peer that opens connections and never
/// finishes the handshake holds a pending slot this long at most.
pub const INBOUND_UPGRADE_TIMEOUT: Duration = Duration::from_secs(15);
const _: () = assert!(ONION_CONNECT_WAIT.as_secs() + 15 <= TOR_UPGRADE_TIMEOUT.as_secs());

/// Streams one rendezvous circuit may open at once (Arti's default is
/// 65,535). A libp2p connection over Tor is one stream.
const ONION_MAX_STREAMS_PER_CIRCUIT: u32 = 4;
/// Introduction requests a second the introduction points pass on (Arti's
/// default leaves it to the consensus), and the burst. Each costs the
/// service a rendezvous circuit before any of libp2p's limits runs.
const ONION_INTRO_RATE: u32 = 4;
const ONION_INTRO_BURST: u32 = 32;
/// The onion services this computer remembers an isolation group for. Past
/// it the groups start over, which costs only a new circuit each.
const MAX_GROUPS: usize = 4_096;

/// An onion connect, within `within`. Arti names a failing onion service in
/// its own words when it gives up, but may still be trying when the dial's
/// time runs out; the bare timeout would then read as this computer's Tor
/// failing. A connect not done in time is the service's.
async fn onion_within<T>(
    within: Duration,
    connect: impl std::future::Future<Output = Result<T, arti_client::Error>>,
) -> Result<T, TorError> {
    match tokio::time::timeout(within, connect).await {
        Ok(r) => Ok(r?),
        Err(_) => {
            Err(TorError::OnionService(format!("no answer from the onion service within {} s", within.as_secs())))
        }
    }
}

/// The onion service `addr` names, `<56 chars>.onion` and its port. Only
/// an optional trailing `/p2p/<id>` may follow; every other address is the
/// direct transports'.
pub(crate) fn onion_target(addr: &Multiaddr) -> Option<(String, u16)> {
    let mut it = addr.iter();
    let target = match it.next()? {
        Protocol::Onion3(o) => (onion3_host(&o), o.port()),
        _ => return None,
    };
    match (it.next(), it.next()) {
        (None, _) | (Some(Protocol::P2p(_)), None) => Some(target),
        _ => None,
    }
}

/// Each onion service's isolation group, by its host.
#[derive(Clone, Default)]
pub(crate) struct Groups(Arc<Mutex<HashMap<String, IsolationToken>>>);

impl Groups {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, IsolationToken>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The group dials to `host` use now.
    pub(crate) fn of(&self, host: &str) -> IsolationToken {
        let mut g = self.lock();
        if g.len() >= MAX_GROUPS && !g.contains_key(host) {
            g.clear();
        }
        *g.entry(host.to_string()).or_insert_with(IsolationToken::new)
    }

    /// A dial to `host` in group `failed` failed: the next one gets a new
    /// group, unless another dial already gave it one.
    pub(crate) fn renew(&self, host: &str, failed: IsolationToken) {
        let mut g = self.lock();
        if g.get(host) == Some(&failed) {
            g.insert(host.to_string(), IsolationToken::new());
        }
    }
}

/// Arti's configuration of the onion service `listen` describes.
pub(crate) fn service_config(listen: &OnionListen) -> Result<OnionServiceConfig, TorError> {
    let mut b = OnionServiceConfigBuilder::default();
    b.nickname(listen.nickname.parse().map_err(|e| TorError::Config(format!("onion nickname: {e}")))?)
        .max_concurrent_streams_per_circuit(ONION_MAX_STREAMS_PER_CIRCUIT)
        .rate_limit_at_intro(Some(TokenBucketConfig::new(ONION_INTRO_RATE, ONION_INTRO_BURST)));
    b.build().map_err(|e| TorError::Config(e.to_string()))
}

struct Listener {
    id: ListenerId,
    addr: Multiaddr,
    announced: bool,
    service: OnionService,
}

/// Whether an incoming stream to an onion service asks for its port: a
/// peer, handed to libp2p. A stream to any other port is refused.
fn for_peer(request: &IncomingStreamRequest, port: u16) -> bool {
    matches!(request, IncomingStreamRequest::Begin(b) if b.port().get() == port)
}

/// libp2p transport over the embedded Tor client.
///
/// Output is Arti's [`DataStream`]; upgrade it with Noise and yamux as any
/// TCP stream.
pub struct TorTransport {
    tor: Tor,
    groups: Groups,
    pending: HashMap<Multiaddr, OnionService>,
    listeners: Vec<Listener>,
    waker: Option<Waker>,
}

impl TorTransport {
    /// A transport dialing through `tor`, each onion service in an
    /// isolation group of its own.
    pub fn new(tor: &Tor) -> Self {
        Self {
            tor: tor.clone(),
            groups: Groups::default(),
            pending: HashMap::new(),
            listeners: Vec::new(),
            waker: None,
        }
    }

    /// Launches an onion service and returns its `/onion3/...:<port>`
    /// address, which [`Transport::listen_on`] then accepts, and its
    /// handle. The service's key is kept in Arti's keystore under
    /// `listen.nickname`. It takes Tor a minute or more to publish the
    /// descriptor, after which peers can dial it.
    ///
    /// # Errors
    ///
    /// Arti couldn't launch it.
    pub fn add_onion_service(&mut self, listen: &OnionListen) -> Result<(Multiaddr, OnionService), TorError> {
        let service = OnionService::launch(&self.tor, listen)?;
        let addr = service.address().clone();
        self.pending.insert(addr.clone(), service.clone());
        Ok((addr, service))
    }
}

impl Transport for TorTransport {
    type Output = DataStream;
    type Error = TorError;
    type ListenerUpgrade = BoxFuture<'static, Result<DataStream, TorError>>;
    type Dial = BoxFuture<'static, Result<DataStream, TorError>>;

    fn listen_on(&mut self, id: ListenerId, addr: Multiaddr) -> Result<(), TransportError<TorError>> {
        let Some(service) = self.pending.remove(&addr) else {
            return Err(TransportError::MultiaddrNotSupported(addr));
        };
        self.listeners.push(Listener { id, addr, announced: false, service });
        if let Some(w) = self.waker.take() {
            w.wake();
        }
        Ok(())
    }

    fn remove_listener(&mut self, id: ListenerId) -> bool {
        let before = self.listeners.len();
        self.listeners.retain(|l| {
            if l.id == id {
                l.service.close();
            }
            l.id != id
        });
        before != self.listeners.len()
    }

    fn dial(&mut self, addr: Multiaddr, _opts: DialOpts) -> Result<Self::Dial, TransportError<TorError>> {
        // Hole punching, dialing as listener, means nothing over Tor; the
        // stream is dialed either way.
        let Some((host, port)) = onion_target(&addr) else {
            return Err(TransportError::MultiaddrNotSupported(addr));
        };
        let client = self.tor.client();
        let groups = self.groups.clone();
        Ok(Box::pin(async move {
            let started = Instant::now();
            let group = groups.of(&host);
            let mut prefs = StreamPrefs::new();
            prefs.set_isolation(Box::new(group) as Box<dyn Isolation>);
            let target = (host.as_str(), port).into_tor_addr().map_err(|e| TorError::Address(e.to_string()))?;
            let result = onion_within(ONION_CONNECT_WAIT, client.connect_with_prefs(target, &prefs)).await;
            match &result {
                Ok(_) => log::debug!("network: an onion service answered in {} ms", started.elapsed().as_millis()),
                Err(e) => {
                    log::debug!(
                        "network: dialing an onion service failed after {} s: {e}",
                        started.elapsed().as_secs()
                    );
                    groups.renew(&host, group);
                }
            }
            result
        }))
    }

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<TransportEvent<Self::ListenerUpgrade, TorError>> {
        let this = self.get_mut();
        this.waker = Some(cx.waker().clone());
        let mut closed = None;
        for (i, l) in this.listeners.iter_mut().enumerate() {
            if !l.announced {
                l.announced = true;
                return Poll::Ready(TransportEvent::NewAddress { listener_id: l.id, listen_addr: l.addr.clone() });
            }
            match l.service.poll_request(cx) {
                Poll::Ready(Some(req)) => {
                    let upgrade: Self::ListenerUpgrade = if for_peer(req.request(), l.service.port()) {
                        Box::pin(async move {
                            req.accept(Connected::new_empty()).await.map_err(|e| TorError::OnionService(e.to_string()))
                        })
                    } else {
                        // Answer as other onion services do (END, DONE),
                        // then report the refused stream as a failed upgrade.
                        Box::pin(async move {
                            let _ = req.reject(End::new_with_reason(EndReason::DONE)).await;
                            Err(TorError::OnionService("stream to an unserved port refused".into()))
                        })
                    };
                    return Poll::Ready(TransportEvent::Incoming {
                        listener_id: l.id,
                        upgrade,
                        local_addr: l.addr.clone(),
                        // An onion client has no address; the service's own
                        // stands in.
                        send_back_addr: l.addr.clone(),
                    });
                }
                Poll::Ready(None) => {
                    closed = Some(i);
                    break;
                }
                Poll::Pending => {}
            }
        }
        if let Some(i) = closed {
            let l = this.listeners.remove(i);
            return Poll::Ready(TransportEvent::ListenerClosed { listener_id: l.id, reason: Ok(()) });
        }
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An onion connect Arti is still on when its time runs out ends with
    /// words that name the onion service, never a bare timeout.
    #[tokio::test]
    async fn an_onion_connect_still_trying_at_its_time_is_the_services() {
        let still = std::future::pending::<Result<(), arti_client::Error>>();
        let words = onion_within(Duration::from_millis(50), still).await.unwrap_err().to_string();
        assert!(words.starts_with("onion service: no answer"), "{words}");
    }

    // The Tor Project's own onion service, 2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid.onion
    const ONION: &str = "/onion3/2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid:4529";

    fn p(s: &str) -> Multiaddr {
        s.parse().unwrap()
    }

    #[test]
    fn only_onion_addresses_go_through_tor() {
        let host = "2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid.onion".to_string();
        assert_eq!(onion_target(&p(ONION)), Some((host.clone(), 4529)));
        let pid = libp2p::PeerId::random();
        assert_eq!(onion_target(&p(&format!("{ONION}/p2p/{pid}"))), Some((host, 4529)));
        for a in [
            "/ip4/192.0.2.1/tcp/4529".to_string(),
            "/ip6/2001:db8::1/tcp/4529".to_string(),
            "/dns/provider.example/tcp/4529".to_string(),
            "/ip4/192.0.2.1/udp/4529/quic-v1".to_string(),
            format!("{ONION}/p2p/{pid}/p2p-circuit"),
            "/memory/7".to_string(),
        ] {
            assert_eq!(onion_target(&p(&a)), None, "{a}");
        }
    }

    /// A stream to the service's port is a peer's; any other is refused.
    #[test]
    fn incoming_streams_by_port() {
        use std::num::NonZeroU16;
        use tor_cell::relaycell::msg::{Begin, BeginAddr};
        let begin = |port| {
            let port = NonZeroU16::new(port).unwrap();
            IncomingStreamRequest::Begin(Begin::new(BeginAddr::empty().encode(), port, 0))
        };
        assert!(for_peer(&begin(4529), 4529));
        assert!(!for_peer(&begin(80), 4529));
    }

    /// Each onion service has a group of its own, kept between dials; a
    /// failed dial gives it a new one, and a stale failure changes nothing.
    #[test]
    fn each_onion_service_has_its_own_isolation_group() {
        let g = Groups::default();
        let a = g.of("a.onion");
        let b = g.of("b.onion");
        assert_ne!(a, b, "two providers never share a group");
        assert_eq!(g.of("a.onion"), a, "redials to one provider share its group");
        g.renew("a.onion", a);
        let a2 = g.of("a.onion");
        assert_ne!(a2, a, "a failed dial gives the provider a new group");
        g.renew("a.onion", a);
        assert_eq!(g.of("a.onion"), a2, "a failure in an old group changes nothing");
        assert_eq!(g.of("b.onion"), b);
    }

    /// The service's limits go to Arti; a nickname Arti can't read is
    /// refused, never ignored.
    #[test]
    fn the_onion_service_config() {
        let c = service_config(&OnionListen::open("ai-net", 4529)).unwrap();
        assert_eq!(c.nickname().to_string(), "ai-net");
        assert!(matches!(service_config(&OnionListen::open("ai net", 4529)), Err(TorError::Config(_))));
    }
}
