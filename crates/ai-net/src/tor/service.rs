//! An onion service the host listens on, as a handle the transport and the
//! host share: the transport takes its stream requests, and the host reads
//! its state and rebuilds it.
//!
//! Arti's onion service can degrade while the process runs: on the 6529
//! validator's servers it once logged failed preemptive circuits for hours,
//! then a failed descriptor upload, after which clients got "Onion Service
//! not found" until the service was launched again with the same keys.
//! [`OnionService::rebuild`] launches it again on the same Tor client and
//! keys, in place: the address stays, the listener stays open, and
//! connections already up keep their circuits.

use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use futures::stream::BoxStream;
use futures::StreamExt;
use libp2p::Multiaddr;
use safelog::DisplayRedacted;
use tor_hsservice::status::{Problem, State};
use tor_hsservice::{RunningOnionService, StreamRequest};

use super::{transport, OnionListen, Tor, TorError};
use crate::onion::onion3_multiaddr;

/// How long a rebuild waits for Arti to let go of the old service's state
/// before it gives up.
const REBUILD_WAIT: Duration = Duration::from_secs(30);

/// The state of an onion service, as Arti reports it, or `Rebuilding`
/// between two launches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnionState {
    /// Not running: shut down, or a rebuild that has not launched yet.
    Shutdown,
    /// Being rebuilt by [`OnionService::rebuild`].
    Rebuilding,
    /// Building introduction points and publishing its descriptor.
    Bootstrapping,
    /// Reachable: its introduction points are up and its descriptor
    /// published.
    Running,
    /// Reachable, with fewer good introduction points than it wants.
    DegradedReachable,
    /// Its descriptor did not reach every directory: unlikely to be found.
    DegradedUnreachable,
    /// Recovering from a lost introduction point or a failed upload:
    /// unlikely to be reachable.
    Recovering,
    /// Not working, and Arti has stopped expecting it to recover.
    Broken,
    /// A state this build does not know.
    Unknown,
}

impl OnionState {
    /// The state's name on the page: `running`, `recovering` ...
    pub fn as_str(self) -> &'static str {
        match self {
            OnionState::Shutdown => "shutdown",
            OnionState::Rebuilding => "rebuilding",
            OnionState::Bootstrapping => "bootstrapping",
            OnionState::Running => "running",
            OnionState::DegradedReachable => "degraded-reachable",
            OnionState::DegradedUnreachable => "degraded-unreachable",
            OnionState::Recovering => "recovering",
            OnionState::Broken => "broken",
            OnionState::Unknown => "unknown",
        }
    }

    /// Whether Arti believes peers can reach the service.
    pub fn reachable(self) -> bool {
        matches!(self, OnionState::Running | OnionState::DegradedReachable)
    }
}

impl From<State> for OnionState {
    fn from(s: State) -> Self {
        match s {
            State::Shutdown => OnionState::Shutdown,
            State::Bootstrapping => OnionState::Bootstrapping,
            State::Running => OnionState::Running,
            State::DegradedReachable => OnionState::DegradedReachable,
            State::DegradedUnreachable => OnionState::DegradedUnreachable,
            State::Recovering => OnionState::Recovering,
            State::Broken => OnionState::Broken,
            _ => OnionState::Unknown,
        }
    }
}

/// What Arti says about an onion service now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnionStatus {
    /// Its state.
    pub state: OnionState,
    /// Its most severe current problem, in words.
    pub problem: Option<String>,
}

fn problem_words(p: &Problem) -> String {
    match p {
        Problem::Runtime(e) => format!("the service failed: {e}"),
        Problem::DescriptorUpload(errs) => match errs.first() {
            Some(e) => format!("{} descriptor upload(s) failed: {}", errs.len(), chain(e)),
            None => "a descriptor upload failed".into(),
        },
        Problem::Ipt(errs) => match errs.first() {
            Some(e) => format!("{} introduction point(s) failed: {}", errs.len(), chain(e)),
            None => "an introduction point failed".into(),
        },
        _ => "a problem Arti does not name".into(),
    }
}

/// An error and its sources, as one line.
fn chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut src = e.source();
    while let Some(s) = src {
        out.push_str(": ");
        out.push_str(&s.to_string());
        src = s.source();
    }
    out
}

/// The running service and its stream of requests.
struct Launched {
    running: Arc<RunningOnionService>,
    requests: BoxStream<'static, StreamRequest>,
}

struct Slot {
    /// None while a rebuild is between the old service and the new one.
    launched: Option<Launched>,
    /// The transport's waker, woken when a rebuild hands it a new stream.
    waker: Option<Waker>,
    rebuilds: u32,
    rebuilding: bool,
    closed: bool,
}

struct Inner {
    tor: Tor,
    listen: OnionListen,
    addr: Multiaddr,
    host: String,
    slot: Mutex<Slot>,
    /// One rebuild at a time.
    rebuild: tokio::sync::Mutex<()>,
}

/// An onion service of this host: its address, its state and a rebuild in
/// place. Cheap to clone.
#[derive(Clone)]
pub struct OnionService {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for OnionService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OnionService").field("nickname", &self.inner.listen.nickname).finish_non_exhaustive()
    }
}

fn launch(tor: &Tor, listen: &OnionListen) -> Result<(Launched, String), TorError> {
    let config = transport::service_config(listen)?;
    let (running, rend_requests) = tor
        .client()
        .launch_onion_service(config)
        .map_err(|e| TorError::OnionService(e.to_string()))?
        .ok_or_else(|| TorError::OnionService("service disabled in configuration".into()))?;
    let hsid = running.onion_address().ok_or_else(|| TorError::OnionService("no onion address".into()))?;
    let host = hsid.display_unredacted().to_string();
    let requests = tor_hsservice::handle_rend_requests(rend_requests).boxed();
    Ok((Launched { running, requests }, host))
}

impl OnionService {
    /// Launches the service `listen` describes on `tor`. Its key is kept in
    /// Arti's keystore under `listen.nickname`, so the address survives
    /// restarts and rebuilds.
    pub(crate) fn launch(tor: &Tor, listen: &OnionListen) -> Result<Self, TorError> {
        let (launched, host) = launch(tor, listen)?;
        let addr = onion3_multiaddr(&host, listen.port)
            .ok_or_else(|| TorError::OnionService(format!("unexpected onion address form ({} chars)", host.len())))?;
        Ok(Self {
            inner: Arc::new(Inner {
                tor: tor.clone(),
                listen: listen.clone(),
                addr,
                host,
                slot: Mutex::new(Slot {
                    launched: Some(launched),
                    waker: None,
                    rebuilds: 0,
                    rebuilding: false,
                    closed: false,
                }),
                rebuild: tokio::sync::Mutex::new(()),
            }),
        })
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.inner.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The service's address, `/onion3/<address>:<port>`.
    pub fn address(&self) -> &Multiaddr {
        &self.inner.addr
    }

    /// The virtual port peers dial.
    pub fn port(&self) -> u16 {
        self.inner.listen.port
    }

    /// Times the service was rebuilt since this process started it.
    pub fn rebuilds(&self) -> u32 {
        self.slot().rebuilds
    }

    /// Whether the service is down with nothing under way to bring it back:
    /// it stopped by itself, or a rebuild could not launch it.
    pub fn stopped(&self) -> bool {
        let slot = self.slot();
        slot.launched.is_none() && !slot.rebuilding && !slot.closed
    }

    /// What Arti says about the service now.
    pub fn status(&self) -> OnionStatus {
        let slot = self.slot();
        match &slot.launched {
            Some(l) => {
                let s = l.running.status();
                OnionStatus { state: s.state().into(), problem: s.current_problem().map(problem_words) }
            }
            None if slot.rebuilding => OnionStatus { state: OnionState::Rebuilding, problem: None },
            None => OnionStatus { state: OnionState::Shutdown, problem: None },
        }
    }

    /// Launches the service again, with the same keys: the old one stops
    /// publishing and taking introductions, then the new one starts, once
    /// Arti has let go of the old one's state, as the old one's tasks end.
    /// The address and the listener stay; connections already up keep
    /// their circuits.
    ///
    /// # Errors
    ///
    /// The new service could not be launched within 30 s, or came up with
    /// another address because its key was not found. The service is then
    /// down: call again.
    pub async fn rebuild(&self) -> Result<(), TorError> {
        let _one = self.inner.rebuild.lock().await;
        let old = {
            let mut slot = self.slot();
            if slot.closed {
                return Err(TorError::OnionService("the service was shut down".into()));
            }
            slot.rebuilding = true;
            slot.launched.take()
        };
        drop(old);
        let started = Instant::now();
        let result = loop {
            match launch(&self.inner.tor, &self.inner.listen) {
                Ok((l, host)) if host == self.inner.host => break Ok(l),
                Ok(_) => break Err(TorError::OnionService("the rebuilt service has another address".into())),
                Err(_) if self.slot().closed => {
                    break Err(TorError::OnionService("the service was shut down".into()));
                }
                // Arti lets go of the old service's state folder as its
                // tasks end, in the background.
                Err(e) if started.elapsed() < REBUILD_WAIT => {
                    log::debug!("network: rebuilding the onion service: {e}; trying again");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                Err(e) => break Err(e),
            }
        };
        let mut slot = self.slot();
        slot.rebuilding = false;
        let launched = result?;
        if slot.closed {
            return Err(TorError::OnionService("the service was shut down".into()));
        }
        slot.launched = Some(launched);
        slot.rebuilds += 1;
        if let Some(w) = slot.waker.take() {
            w.wake();
        }
        Ok(())
    }

    /// The next stream request, for the transport. `Pending`, never the
    /// end, while a rebuild is under way.
    pub(crate) fn poll_request(&self, cx: &mut Context<'_>) -> Poll<Option<StreamRequest>> {
        let mut slot = self.slot();
        if slot.closed {
            return Poll::Ready(None);
        }
        slot.waker = Some(cx.waker().clone());
        let Some(l) = slot.launched.as_mut() else { return Poll::Pending };
        match l.requests.poll_next_unpin(cx) {
            Poll::Ready(Some(r)) => Poll::Ready(Some(r)),
            // The stream ended: the service stopped by itself. The host
            // rebuilds it; until then nothing comes.
            Poll::Ready(None) => {
                log::warn!("network: the onion service stopped; it is launched again within a minute");
                slot.launched = None;
                Poll::Pending
            }
            Poll::Pending => Poll::Pending,
        }
    }

    /// Stops the service for good: the listener ends. The host does this
    /// when it stops.
    pub fn close(&self) {
        let mut slot = self.slot();
        slot.closed = true;
        slot.launched = None;
        if let Some(w) = slot.waker.take() {
            w.wake();
        }
    }
}
