//! The five offers as the management API sees them: each one's state, and
//! the running pieces its routes use. The service starts, watches and stops
//! those pieces, and turns an offer on or off through [`OfferSwitch`]; this
//! module holds them and does the API's work with them, in the offer
//! crates' own types.

use std::collections::BTreeMap;
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Duration;

use std::str::FromStr;

use ai_egress::{
    ClientId, ClientPolicy, ClientRegistration, Egress, HostPattern, RecordsHead, RegisterError, RouteName,
};
use ai_guard::GuardStatus;
use ai_host::{
    AddressPool, Backend, Checkpoint, CheckpointRecord, EgressCommitment, EgressProvider, ExecOutput, ExecRequest,
    HostError, ImageSpec, Limits, ProcessSpec, RestoredFrom, Session, SessionId, SessionKind, SessionNet, SessionRange,
    SessionRecord, SessionSpec, SessionState, SessionTrust, SleepInfo, WakeInfo,
};
use ai_net::{Net, PeerId};
use ai_storage::{KuboClient, Pinner, Serving};
use ai_types::{Engine, Offer, OfferState, OfferStatus};
use cid::Cid;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::asleep::{self, AsleepSession};
use crate::checkpoints::{self, SuspendedSession};
use crate::gpus::{GpuAsk, GpuRefusal, GpuRoom, Gpus};
use crate::oci_pull::{PullSetup, Puller};
use crate::registry::Registry;
use ai_host::oci;

/// What the VM and hosting offers' API and the page say on a Mac and on
/// Windows, where no sandbox runs.
pub const SANDBOXES_LINUX_ONLY: &str = "Sandboxes run on Linux, macOS and Windows; this system runs none.";

/// The longest time limit a session takes: 30 days.
pub const MAX_TIME_LIMIT_SECS: u64 = 30 * 24 * 3600;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The data stays whole between statements, so a panic elsewhere leaves
    // nothing half-done.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn read<T: Clone>(l: &RwLock<T>) -> T {
    l.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn write<T>(l: &RwLock<T>, value: T) {
    *l.write().unwrap_or_else(|e| e.into_inner()) = value;
}

/// A future the switch returns.
pub type SwitchFuture<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

/// Turns an offer on or off while the service runs. The service implements
/// it, and `POST /ai/v1/offers/{offer}` calls it.
pub trait OfferSwitch: Send + Sync {
    /// Turns `offer` on or off and keeps the choice for the next start. It
    /// returns once the offer has stopped, or once its start has begun; the
    /// offer's state says how the start goes. An error means the choice
    /// could not be kept, and the offer was left as it was.
    fn set(&self, offer: Offer, on: bool) -> SwitchFuture<'_>;
}

/// Every offer's state and running pieces. All start off.
#[derive(Default)]
pub struct Offers {
    states: Mutex<BTreeMap<Offer, OfferState>>,
    ipfs: RwLock<Option<Arc<IpfsOffer>>>,
    egress: RwLock<Option<Arc<EgressOffer>>>,
    host: RwLock<Option<Arc<HostOffer>>>,
    guard: RwLock<Option<watch::Receiver<GuardStatus>>>,
    switch: RwLock<Option<Arc<dyn OfferSwitch>>>,
    /// The interim registry, when the config has `[registry]`. It is no
    /// offer, but the inference offer serves its models and the IPFS offer
    /// pins their files.
    registry: RwLock<Option<Arc<Registry>>>,
    /// The Linux guest sessions boot, where this computer's sessions need
    /// one: on a Mac, on Windows, and with Firecracker and no kernel of the
    /// config's own.
    guest: RwLock<Option<Arc<crate::guest::Guest>>>,
    /// The engines whose programs the config names, so the inference offer
    /// can start them. None until the service says.
    engines: RwLock<Option<Vec<Engine>>>,
    /// Why this computer's processor can run no engine, when it lacks the
    /// instructions they are built for. None until the service says.
    engines_refused: RwLock<Option<String>>,
    /// The config's IPFS settings, which the page's override.
    ipfs_defaults: RwLock<Option<crate::ipfs::IpfsDefaults>>,
    /// The served models the inference offer didn't start because they
    /// don't fit this computer's memory, by name, with why.
    not_started: Mutex<BTreeMap<String, String>>,
    /// Tasks that pin through the IPFS offer apart from its own start, such
    /// as the territory's pass. The offer's stop aborts them, as it does
    /// its own.
    ipfs_tasks: Mutex<Vec<tokio::task::AbortHandle>>,
}

impl Offers {
    pub fn new() -> Arc<Offers> {
        Arc::new(Offers::default())
    }

    pub fn set_state(&self, offer: Offer, state: OfferState) {
        lock(&self.states).insert(offer, state);
    }

    /// Sets `offer`'s state when its state now passes `when`, in one step,
    /// so a stop in between isn't undone. Returns whether it did.
    pub fn set_state_if(&self, offer: Offer, state: OfferState, when: impl Fn(&OfferState) -> bool) -> bool {
        let mut states = lock(&self.states);
        let now = states.get(&offer).cloned().unwrap_or(OfferState::Off);
        if !when(&now) {
            return false;
        }
        states.insert(offer, state);
        true
    }

    pub fn state(&self, offer: Offer) -> OfferState {
        lock(&self.states).get(&offer).cloned().unwrap_or(OfferState::Off)
    }

    /// The five, in `Offer::ALL` order.
    pub fn statuses(&self) -> Vec<OfferStatus> {
        Offer::ALL.iter().map(|&offer| OfferStatus { offer, state: self.state(offer) }).collect()
    }

    pub fn set_ipfs(&self, ipfs: Option<Arc<IpfsOffer>>) {
        write(&self.ipfs, ipfs);
    }

    pub fn ipfs(&self) -> Option<Arc<IpfsOffer>> {
        read(&self.ipfs)
    }

    /// Keeps `task`, which works through `ipfs`, for the offer's stop to
    /// abort. When `ipfs` no longer runs, the task is aborted now.
    pub fn add_ipfs_task(&self, ipfs: &Arc<IpfsOffer>, task: tokio::task::AbortHandle) {
        let mut tasks = lock(&self.ipfs_tasks);
        if !self.ipfs().is_some_and(|now| Arc::ptr_eq(&now, ipfs)) {
            task.abort();
            return;
        }
        tasks.retain(|t| !t.is_finished());
        tasks.push(task);
    }

    /// Aborts every task [`Offers::add_ipfs_task`] kept.
    pub fn abort_ipfs_tasks(&self) {
        for task in lock(&self.ipfs_tasks).drain(..) {
            task.abort();
        }
    }

    pub fn set_egress(&self, egress: Option<Arc<EgressOffer>>) {
        write(&self.egress, egress);
    }

    pub fn egress(&self) -> Option<Arc<EgressOffer>> {
        read(&self.egress)
    }

    pub fn set_host(&self, host: Option<Arc<HostOffer>>) {
        write(&self.host, host);
    }

    pub fn host(&self) -> Option<Arc<HostOffer>> {
        read(&self.host)
    }

    /// Finish the backend operation even if the caller disconnects. The
    /// updater must see the reservation until the guest is tracked or the
    /// backend has cleaned up. Keep the time limit with the operation too.
    pub(crate) async fn finish_setup(
        self: &Arc<Self>,
        setup: impl Future<Output = Result<SessionView, HostFail>> + Send + 'static,
    ) -> Result<SessionView, HostFail> {
        let offers = self.clone();
        tokio::spawn(async move {
            let view = setup.await?;
            if let (Some(ends), Some(secs)) = (view.ends_ms, view.time_limit_secs) {
                crate::offer_routes::watch_time_limit(offers, view.id.clone(), ends, secs);
            }
            Ok(view)
        })
        .await
        .map_err(|_| HostFail::Unavailable("Session setup stopped. Check the session list.".into()))?
    }

    /// Start a local session and track it independently of the connection.
    pub async fn start_local(
        self: &Arc<Self>,
        host: &Arc<HostOffer>,
        create: CreateSession,
        net: Option<Arc<Net>>,
        key: Option<i64>,
    ) -> Result<SessionView, HostFail> {
        let (host, egress, ipfs) = (host.clone(), self.egress(), self.ipfs());
        self.finish_setup(async move { host.create_local(create, egress.as_deref(), ipfs.as_deref(), net, key).await })
            .await
    }

    /// Wake a local session and keep tracking it if the caller disconnects.
    pub async fn wake_local(
        self: &Arc<Self>,
        host: &Arc<HostOffer>,
        id: &SessionId,
        generation: Option<u32>,
        net: Option<Arc<Net>>,
    ) -> Result<SessionView, HostFail> {
        let (host, id, egress) = (host.clone(), id.clone(), self.egress());
        self.finish_setup(async move { host.wake(&id, generation, egress.as_deref(), net).await }).await
    }

    pub fn set_guard(&self, guard: watch::Receiver<GuardStatus>) {
        write(&self.guard, Some(guard));
    }

    pub fn guard(&self) -> Option<GuardStatus> {
        read(&self.guard).map(|rx| rx.borrow().clone())
    }

    /// The service sets this once its offers can be turned on and off, and
    /// takes it away at shutdown.
    pub fn set_switch(&self, switch: Option<Arc<dyn OfferSwitch>>) {
        write(&self.switch, switch);
    }

    pub fn switch(&self) -> Option<Arc<dyn OfferSwitch>> {
        read(&self.switch)
    }

    pub fn set_registry(&self, registry: Option<Arc<Registry>>) {
        write(&self.registry, registry);
    }

    pub fn registry(&self) -> Option<Arc<Registry>> {
        read(&self.registry)
    }

    pub fn set_guest(&self, guest: Option<Arc<crate::guest::Guest>>) {
        write(&self.guest, guest);
    }

    pub fn guest(&self) -> Option<Arc<crate::guest::Guest>> {
        read(&self.guest)
    }

    /// The guest's state for the page, with `[registry]`'s gateways.
    pub fn guest_view(&self) -> Option<crate::guest::GuestView> {
        let gateways = self.registry().map(|r| r.settings().gateways.clone()).unwrap_or_default();
        self.guest().map(|g| g.view(&gateways))
    }

    /// The service sets this at start: the engines it can start, each one
    /// because the config names its program.
    pub fn set_engines(&self, engines: Vec<Engine>) {
        write(&self.engines, Some(engines));
    }

    /// The engines the service can start, or None when it hasn't said.
    pub fn engines(&self) -> Option<Vec<Engine>> {
        read(&self.engines)
    }

    /// The service sets this at start when the processor lacks the
    /// instructions the engines are built for: why, from
    /// `ai_probe::engines_cant_run`. No registry model can then be served.
    pub fn set_engines_refused(&self, why: Option<String>) {
        write(&self.engines_refused, why);
    }

    /// Why the service starts no engine on this processor, or None.
    pub fn engines_refused(&self) -> Option<String> {
        read(&self.engines_refused)
    }

    /// The service sets this at start: the config's IPFS settings.
    pub fn set_ipfs_defaults(&self, defaults: crate::ipfs::IpfsDefaults) {
        write(&self.ipfs_defaults, Some(defaults));
    }

    /// The config's IPFS settings, or the service's defaults when it
    /// hasn't said.
    pub fn ipfs_defaults(&self) -> crate::ipfs::IpfsDefaults {
        read(&self.ipfs_defaults).unwrap_or_default()
    }

    /// The inference offer sets why it didn't start a served model, such
    /// as "it needs about 6.6 GB, and this Mac gives models about 2.7 GB",
    /// and clears it once the model starts or is no longer served.
    pub fn set_not_started(&self, name: &str, why: Option<String>) {
        let mut all = lock(&self.not_started);
        match why {
            Some(why) => all.insert(name.to_string(), why),
            None => all.remove(name),
        };
    }

    /// Why the inference offer didn't start `name`, while it stays served.
    pub fn not_started(&self, name: &str) -> Option<String> {
        lock(&self.not_started).get(name).cloned()
    }

    /// Forgets every reason, when the inference offer stops.
    pub fn clear_not_started(&self) {
        lock(&self.not_started).clear();
    }
}

/// The IPFS offer while Kubo runs.
pub struct IpfsOffer {
    pub client: KuboClient,
    pub pinner: Pinner,
    pub serving: Serving,
    /// Whether the node announces what it pins to the IPFS network.
    pub announce: bool,
    /// Kubo's peer ID and where it takes connections, which this
    /// computer's provider document gives while it offers IPFS on the
    /// network. `None` gives no address.
    pub peer: Option<ai_net::IpfsPeer>,
    /// Kubo's filestore is on: a registry file from a gateway goes into
    /// Kubo by reference, not as a copy.
    pub filestore: bool,
}

/// The internet access offer while its proxy listens.
pub struct EgressOffer {
    pub egress: Egress,
    /// Where the proxy listens for everyone, and the address issued
    /// credentials name.
    pub listen: SocketAddr,
    /// A second address, where this machine's sessions reach the proxy,
    /// while their network is up and the config names no `listen`.
    pub sessions_listen: Option<SocketAddr>,
}

/// Proxy credentials for one session, shown once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProxyCredentials {
    pub id: ClientId,
    /// The proxy's address, `host:port`.
    pub proxy: String,
    pub username: String,
    pub password: String,
    /// The credential routes the session may call, each at
    /// `http://<proxy>/<name>/<path>`.
    pub routes: Vec<RouteName>,
    /// With `record_tls` in the policy: the certificate, PEM, of the
    /// authority the proxy made for these credentials. The session's tools
    /// must trust it for HTTPS through the proxy. Shown once, as the
    /// password is; credentials issued again come with a new one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub tls_ca: Option<String>,
}

impl EgressOffer {
    /// Whether the proxy listens at `addr`.
    pub fn serves(&self, addr: SocketAddr) -> bool {
        self.listen == addr || self.sessions_listen == Some(addr)
    }

    /// Lets a session use the proxy with a new password, and call the
    /// credential routes named that exist. The proxy keeps only the
    /// password's hash. With `record_tls`, the answer carries the
    /// certificate of the authority the proxy made for the session.
    pub fn issue(
        &self,
        id: ClientId,
        policy: ClientPolicy,
        routes: Vec<RouteName>,
    ) -> Result<ProxyCredentials, RegisterError> {
        let password = hex(&ai_store::random_bytes(24));
        let reg = ClientRegistration::with_token(id.clone(), &password, policy).with_routes(routes);
        self.egress.register(reg)?;
        // As the proxy holds them: a route removed meanwhile isn't given.
        let routes = self.egress.client_routes(&id).unwrap_or_default();
        let tls_ca = self.egress.tls_trust(&id).map(|t| t.ca_pem);
        Ok(ProxyCredentials { username: id.to_string(), id, proxy: self.listen.to_string(), password, routes, tls_ca })
    }

    /// The records' head: from the proxy while the session is registered,
    /// else from its file, checked line by line.
    pub fn head(&self, id: &ClientId) -> Result<(bool, RecordsHead), String> {
        if let Some(head) = self.egress.records_head(id) {
            return Ok((true, head));
        }
        ai_egress::verify_log(&self.egress.records_path(id)).map(|h| (false, h)).map_err(|e| e.to_string())
    }

    /// The last `n` records, oldest first.
    pub fn last_records(&self, id: &ClientId, n: usize) -> Vec<ai_egress::Record> {
        let Ok(text) = std::fs::read_to_string(self.egress.records_path(id)) else { return Vec::new() };
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        let from = lines.len().saturating_sub(n);
        lines[from..].iter().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The sandbox the VM or hosting offer runs sessions in, and its bounds.
#[derive(Clone)]
pub struct HostBackend {
    pub backend: Arc<dyn Backend>,
    /// The most one session may ask for.
    pub max: Limits,
    /// Images sessions may boot: root filesystem folders for gVisor, ext4
    /// files for Firecracker. Nothing outside it can be booted.
    pub images: PathBuf,
    pub max_sessions: usize,
    /// The sandbox helper that runs this offer's sessions, when the service
    /// doesn't run them itself. It lists the images.
    pub helper: Option<ai_host::helper::HelperClient>,
}

/// A request to start a session.
#[derive(Clone, Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateSession {
    /// Left out, one is made. The ID of a suspended session resumes it,
    /// and then `restoreFrom` must name its checkpoint.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub id: Option<SessionId>,
    /// `work` or `decision` for the VM offer, `service` for hosting.
    #[serde(default = "work")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub kind: SessionKind,
    /// The image's digest, and its path inside the images folder.
    pub image: ImageSpec,
    pub process: ProcessSpec,
    /// Left out, the most the offer allows.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub limits: Option<Limits>,
    /// The requester's internet policy, applied by this machine's proxy.
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub policy: ClientPolicy,
    /// A checkpoint to start the workspace from.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub restore_from: Option<RestoreFrom>,
    /// The credential routes the session may call through this machine's
    /// proxy. Only this computer's owner gives them: an app key or another
    /// computer can't.
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub routes: Vec<RouteName>,
    /// How long the session runs before the service suspends it, in
    /// seconds, from 60 to 30 days. Left out, it runs until it is stopped.
    /// With `sleep`, the service puts it to sleep then instead, where its
    /// backend can.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub time_limit_secs: Option<u64>,
    /// When the service may put the session to sleep of its own accord.
    /// Left out, only a sleep call does.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub sleep: Option<SleepPolicy>,
    /// A whole NVIDIA GPU for the session, which it holds until it ends.
    /// Left out, none. The offer's `gpu` table must give GPUs to the
    /// caller, and a session with one can't sleep.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub gpu: Option<GpuAsk>,
}

/// When the service puts a session to sleep of its own accord, and wakes
/// it. A session whose start carries one may sleep at its time limit, in
/// place of a suspend.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SleepPolicy {
    /// Seconds with no call on the session, no open port stream, no
    /// connection through the proxy and next to no CPU time, after which
    /// the service puts it to sleep. Left out, idleness doesn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub idle_secs: Option<u64>,
    /// Whether a call on the session or a connection to one of its ports
    /// wakes it. Left out, they do. A wake call always does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub wake_on_call: Option<bool>,
    /// Unix milliseconds at which the service wakes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub wake_at_ms: Option<u64>,
    /// Days the service keeps it asleep before it ends the session. Left
    /// out, or past this computer's most, the most.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub keep_days: Option<u32>,
}

impl SleepPolicy {
    pub fn wakes_on_call(&self) -> bool {
        self.wake_on_call.unwrap_or(true)
    }
}

/// A sleeping session's sleep, as the API shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AsleepView {
    #[serde(flatten)]
    pub info: SleepInfo,
    /// Why it sleeps, when the service put it to sleep of its own accord.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub reason: Option<String>,
}

/// The checkpoint a new session's workspace starts from. The tar must
/// match `sha256` before anything is unpacked, wherever it comes from. A
/// tar that isn't in this host's checkpoints folder is fetched through
/// IPFS by `cid`, and opened with the checkpoint's key.
#[derive(Clone, Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoreFrom {
    /// The tar's SHA-256, 64 hex digits.
    pub sha256: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub cid: Option<String>,
    /// The checkpoint's key, 64 hex digits. Left out, the key of this
    /// computer's own checkpoint with that SHA-256, or of the session's
    /// own for a resume on the network. A requester's service adds it from
    /// its data folder.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub key: Option<String>,
}

fn work() -> SessionKind {
    SessionKind::Work
}

/// A session as the API shows it.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub id: SessionId,
    pub offer: Offer,
    pub state: SessionState,
    pub net: SessionNet,
    /// The proxy the session's traffic must take.
    pub proxy: String,
    /// Whether this machine's internet access proxy records its traffic.
    pub egress_recorded: bool,
    /// Who it runs for, when another computer started it over the network:
    /// an account that computer proved, or its peer.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub requester: Option<String>,
    pub record: SessionRecord,
    /// The internet policy it runs under now. `allow` lists the hosts it
    /// reaches; an empty list, none.
    pub policy: ClientPolicy,
    /// The credential routes it may call, as given at its start or last
    /// change. A route removed since is gone from the proxy at once.
    pub routes: Vec<RouteName>,
    /// Its time limit in seconds, and when the service suspends it for
    /// that, in Unix milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub time_limit_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub ends_ms: Option<u64>,
    /// The app key that started it, when one did. That key reaches this
    /// session and no other.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub app_key: Option<i64>,
    /// When the service may put it to sleep, as its start asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub sleep: Option<SleepPolicy>,
    /// Set while it sleeps.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub asleep: Option<AsleepView>,
    /// Its latest wake, since this run of the service.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub last_wake: Option<WakeInfo>,
}

/// `POST /ai/v1/vm/sessions/{id}/internet`: a session's lists and routes,
/// changed while it runs. Each field left out stays as it is.
#[derive(Clone, Debug, Default, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InternetChange {
    /// The hosts the session reaches. An empty list reaches none, and
    /// `["*"]` every host the provider's policy allows.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub allow: Option<Vec<HostPattern>>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub deny: Option<Vec<HostPattern>>,
    /// The credential routes it may call. Only the owner changes them.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub routes: Option<Vec<RouteName>>,
}

/// Why a host call failed, with what the API answers.
#[derive(Debug)]
pub enum HostFail {
    /// The request can't be run as given.
    Invalid(String),
    /// No room for another session.
    Full(String),
    /// The offer for this kind of session isn't running.
    Unavailable(String),
    /// The ID belongs to a suspended session.
    Suspended(String),
    /// Kubo refused or failed a fetch.
    Ipfs(String),
    /// Keeping it would pass a limit on disk use.
    OverLimit(String),
    /// The session sleeps, and the call needs it awake.
    Asleep(String),
    /// A wake of a generation that woke already, or of a session that
    /// runs.
    Woken(String),
    /// A container image's pull or import failed.
    Pull(String),
    Host(HostError),
}

/// A session another computer started over the network: who it runs for,
/// and what this provider lets that computer's sessions keep.
#[derive(Clone, Debug)]
pub struct Remote {
    /// The requester as the provider's page and the session's record name
    /// it: an account it proved, or its peer.
    pub requester: String,
    /// The session's checkpoint key, `checkpointKey` in its start. Each
    /// checkpoint's own key comes from it.
    pub checkpoint_key: [u8; 32],
    /// The most bytes of checkpoints that count against one requester here.
    pub checkpoint_bytes_each: u64,
}

impl From<HostError> for HostFail {
    fn from(e: HostError) -> Self {
        HostFail::Host(e)
    }
}

impl From<GpuRefusal> for HostFail {
    fn from(r: GpuRefusal) -> Self {
        match r {
            GpuRefusal::Invalid(why) => HostFail::Invalid(why),
            GpuRefusal::Full(why) => HostFail::Full(why),
        }
    }
}

/// A session, locked for reading while it execs and for writing while it
/// checkpoints or stops.
type Shared = Arc<tokio::sync::RwLock<Live>>;

struct Live {
    session: Session,
    offer: Offer,
    /// Set when this machine's proxy knows the session by its address.
    egress: Option<ClientId>,
    /// The requester's internet policy, kept for a suspend's record.
    policy: ClientPolicy,
    /// Who it runs for, when another computer started it.
    remote: Option<Remote>,
    /// The key each checkpoint's own key comes from: the remote's, or this
    /// computer's owner's.
    checkpoint_key: [u8; 32],
    /// The tunnel to the internet access provider the policy names, closed
    /// when the session ends.
    exit: Option<ExitLink>,
    /// The credential routes it was given.
    routes: Vec<RouteName>,
    /// The app key that started it.
    app_key: Option<i64>,
    /// Its time limit, and when it runs out, in Unix milliseconds.
    time_limit_secs: Option<u64>,
    ends_ms: Option<u64>,
    /// When the service may put it to sleep.
    sleep: Option<SleepPolicy>,
    /// Its latest wake in this run of the service.
    last_wake: Option<WakeInfo>,
    /// Unix milliseconds of the last call on it: its start or wake, an
    /// exec or a checkpoint. Set under the read lock an exec holds.
    last_call_ms: std::sync::atomic::AtomicU64,
    /// What the idle check saw of it.
    idle: Mutex<IdleWatch>,
}

/// The idle check's view of one session.
#[derive(Default)]
struct IdleWatch {
    /// The last look: when, and the sandbox's CPU time then.
    look: Option<(u64, u64)>,
    /// When the stretch began in which nothing kept it busy.
    since_ms: u64,
}

impl Live {
    fn touch(&self) {
        self.last_call_ms.store(now_ms(), std::sync::atomic::Ordering::Relaxed);
    }

    fn last_call(&self) -> u64 {
        self.last_call_ms.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn requester(&self) -> Option<String> {
        self.remote.as_ref().map(|r| r.requester.clone())
    }
}

/// A session's egress tunnel, as the session keeps it.
struct ExitLink {
    net: std::sync::Weak<Net>,
    peer: PeerId,
}

/// A tunnel opened for a session that is still starting.
struct OpenedExit {
    net: Arc<Net>,
    peer: PeerId,
    client: String,
    policy: serde_json::Value,
}

/// The policy the internet access provider's proxy applies to a session's
/// tunnel: its lists and its limits. Recording bodies and TLS stay with this
/// machine's proxy, which reads the requests; the far proxy sees each
/// connection's bytes only.
pub fn far_policy(p: &ClientPolicy) -> serde_json::Value {
    let far = ClientPolicy {
        allow: p.allow.clone(),
        deny: p.deny.clone(),
        requests_per_minute: p.requests_per_minute,
        bytes_per_day: p.bytes_per_day,
        ..ClientPolicy::default()
    };
    serde_json::to_value(far).unwrap_or_default()
}

/// The VM and hosting offers: one address pool and firewall for both, and a
/// sandbox for each offer that runs. An offer's sandbox comes and goes as
/// the offer is turned on and off; the network stays while either runs.
pub struct HostOffer {
    backends: RwLock<BTreeMap<Offer, HostBackend>>,
    checkpoints: PathBuf,
    /// Where sessions write their checkpoints and fetches land, before the
    /// host decides to keep them: `checkpoints-new/` beside `checkpoints`.
    staging: PathBuf,
    /// Which checkpoints belong to requesters on the network:
    /// `checkpoints.json` beside `checkpoints`.
    owners: Mutex<checkpoints::Owners>,
    /// The key this computer's owner's checkpoints are encrypted under.
    owner_key: [u8; 32],
    /// Suspended sessions' records, `suspended/` beside `checkpoints`.
    suspended: PathBuf,
    /// Sleeping sessions' records, `asleep/` beside `checkpoints`. A
    /// sleeping session is in no backend's process, so it is here and not
    /// in `sessions`, and its slot in the pool stays taken.
    asleep: PathBuf,
    pool: Mutex<AddressPool>,
    sessions: Mutex<BTreeMap<SessionId, (Offer, Shared)>>,
    /// IDs being set up, so two requests can't take one ID.
    reserved: Mutex<BTreeMap<SessionId, Offer>>,
    activity: Option<Arc<ai_engines::Activity>>,
    proxy: std::net::SocketAddrV4,
    /// The GPUs the offers give sessions, and who holds each.
    gpus: Gpus,
    /// Container image pulls, with their cache in `oci/` beside
    /// `checkpoints`.
    pulls: Puller,
}

/// Dropping a create or wake request also frees its reserved ID.
struct SessionReservation<'a> {
    host: &'a HostOffer,
    id: &'a SessionId,
}

impl Drop for SessionReservation<'_> {
    fn drop(&mut self) {
        lock(&self.host.reserved).remove(self.id);
    }
}

/// Why a Mac or Windows makes no image from a container image, and how
/// one made on Linux reaches it.
#[cfg(not(target_os = "linux"))]
fn made_on_linux(backend: &HostBackend) -> String {
    format!(
        "this computer makes no image from a container image: that takes Linux, whose mkfs.ext4 makes a VM's \
         image and whose file systems keep apart names that differ only in case. Pull it on Linux for this \
         processor, then copy its oci-<digest>.ext4 and the .oci-<digest>.ext4.oci.json beside it into {}",
        backend.images.display()
    )
}

/// The longest one exec may run.
const MAX_EXEC: Duration = Duration::from_secs(3600);
const DEFAULT_EXEC: Duration = Duration::from_secs(600);

impl HostOffer {
    /// `checkpoints` is the host's folder of checkpoints by hash, shared by
    /// both offers so a session can resume on either. Suspended sessions'
    /// records go in the folder `suspended` beside it. Sessions take their
    /// addresses from `range`; `proxy` is the address they reach the
    /// internet access proxy at.
    ///
    /// This computer's owner's checkpoints are encrypted on IPFS under a
    /// random key that lasts as long as this value, unless
    /// [`HostOffer::with_owner_key`] gives the one in the data folder.
    pub fn new(
        backends: BTreeMap<Offer, HostBackend>,
        checkpoints: PathBuf,
        range: SessionRange,
        proxy: std::net::SocketAddrV4,
    ) -> HostOffer {
        let staging = checkpoints.with_file_name("checkpoints-new");
        // Nothing runs yet, so whatever is there was left by a stop
        // partway through a checkpoint or a fetch.
        let _ = std::fs::remove_dir_all(&staging);
        let owner_key: [u8; 32] = ai_store::random_bytes(32).try_into().unwrap_or([0; 32]);
        let asleep_dir = checkpoints.with_file_name("asleep");
        // Each sleeping session's guest holds its addresses, so its slot
        // stays its own; one from another range can't wake here.
        let mut pool = AddressPool::new(range, proxy);
        for s in asleep::list(&asleep_dir) {
            if s.net != SessionNet::for_index(range, s.net.index, proxy) {
                log::warn!(
                    "session {} sleeps with the addresses {} and {}, outside the sessions' range {range}; it can't \
                     wake here until that range is back",
                    s.id,
                    s.net.guest_ip,
                    s.net.proxy
                );
            } else if pool.claim(s.net.index).is_none() {
                log::warn!("session {} sleeps in slot {}, which another sleeping session holds", s.id, s.net.index);
            }
        }
        let oci_dir = checkpoints.with_file_name("oci");
        HostOffer {
            backends: RwLock::new(backends),
            suspended: checkpoints.with_file_name("suspended"),
            asleep: asleep_dir,
            owners: Mutex::new(checkpoints::Owners::load(
                checkpoints.with_file_name("checkpoints.json"),
                checkpoints.clone(),
            )),
            staging,
            owner_key,
            checkpoints,
            pool: Mutex::new(pool),
            sessions: Mutex::new(BTreeMap::new()),
            reserved: Mutex::new(BTreeMap::new()),
            activity: None,
            proxy,
            gpus: Gpus::default(),
            pulls: Puller::new(oci_dir, PullSetup::default()),
        }
    }

    /// Check the same update lock as inference before reserving a session.
    pub fn with_activity(mut self, activity: Arc<ai_engines::Activity>) -> Self {
        self.activity = Some(activity);
        self
    }

    fn check_admission(&self) -> Result<(), HostFail> {
        if self.activity.as_ref().is_some_and(|a| a.draining()) {
            return Err(HostFail::Full(crate::routes::UPDATING.into()));
        }
        Ok(())
    }

    /// Pulls container images as `setup` says: tests let a stand-in
    /// registry answer on loopback.
    pub fn with_pulls(mut self, setup: PullSetup) -> HostOffer {
        self.pulls = Puller::new(self.checkpoints.with_file_name("oci"), setup);
        self
    }

    /// The image `backend` boots that was made from the container image
    /// `digest` names, if there is one.
    async fn oci_image(
        &self,
        offer: Offer,
        backend: &HostBackend,
        digest: &oci::Digest,
    ) -> Result<Option<String>, HostFail> {
        match &backend.helper {
            Some(helper) => Ok(helper.oci_image(offer, digest).await?),
            None => {
                let kind = ai_host::helper::image_kind(backend.backend.name());
                Ok(oci::find(&backend.images, digest, kind).map(|(name, _)| name))
            }
        }
    }

    /// Pulls the container image `reference` names and makes the image each
    /// running session offer boots from it, where that offer has none yet:
    /// a root folder for gVisor, an ext4 file for the VM backends. The
    /// sandbox helper makes its offers' images itself, from what the pull
    /// sends it, and checks every digest again. Returns the images.
    pub async fn pull(&self, reference: &str) -> Result<Vec<ai_host::helper::ImageInfo>, HostFail> {
        let reference = oci::Reference::parse(reference).map_err(HostFail::Invalid)?;
        self.pull_for(&reference, None).await
    }

    /// [`HostOffer::pull`] for `only` that offer, or for every running one.
    async fn pull_for(
        &self,
        reference: &oci::Reference,
        only: Option<Offer>,
    ) -> Result<Vec<ai_host::helper::ImageInfo>, HostFail> {
        let backends: Vec<(Offer, HostBackend)> = self
            .backends
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(o, _)| only.is_none_or(|w| w == **o))
            .map(|(o, b)| (*o, b.clone()))
            .collect();
        if backends.is_empty() {
            return Err(HostFail::Unavailable(
                "images are made for the VM and hosting offers, and neither is running".into(),
            ));
        }
        let _one = self.pulls.lock().await;
        let mut made = Vec::new();
        let mut missing = Vec::new();
        for (offer, b) in &backends {
            match self.oci_image(*offer, b, &reference.digest).await? {
                Some(name) => made.push((*offer, b.clone(), name)),
                None => missing.push((*offer, b.clone())),
            }
        }
        #[cfg(not(target_os = "linux"))]
        if let Some((_, b)) = missing.iter().find(|(_, b)| b.helper.is_none()) {
            return Err(HostFail::Unavailable(made_on_linux(b)));
        }
        // This process makes an image only as root, so it refuses before
        // fetching anything.
        #[cfg(target_os = "linux")]
        if self.pulls.owners() == oci::Owners::Required
            && !oci::keeps_owners()
            && missing.iter().any(|(_, b)| b.helper.is_none())
        {
            return Err(HostFail::Unavailable(
                "an image from a container image is made as root, so its files keep their owners and none belongs \
                 to the session's user: run the sessions through the sandbox helper, or the service as root"
                    .into(),
            ));
        }
        if !missing.is_empty() {
            let most = missing.iter().map(|(_, b)| b.max.disk_bytes).max().unwrap_or(0);
            let fetched = match self.pulls.fetch(reference, &oci::ImportLimits::from_disk(most)).await {
                Ok(f) => f,
                Err(e) => {
                    // The layers that came before the failure are kept, so
                    // the cache's bound holds after a failed pull too.
                    self.pulls.prune(&[]);
                    return Err(HostFail::Pull(format!("the pull of {reference} failed: {e}")));
                }
            };
            let mut failed = None;
            for (offer, b) in missing {
                match self.import(offer, &b, reference, &fetched).await {
                    Ok(name) => made.push((offer, b, name)),
                    Err(e) => {
                        failed = Some(e);
                        break;
                    }
                }
            }
            self.pulls.prune(&fetched.layers);
            if let Some(e) = failed {
                return Err(e);
            }
        }
        let mut out: Vec<ai_host::helper::ImageInfo> = Vec::new();
        for (_, b, name) in made {
            let kind = ai_host::helper::image_kind(b.backend.name());
            if out.iter().any(|i| i.name == name) {
                continue;
            }
            let bytes = oci::read_record(&b.images, &name).map(|r| r.bytes).unwrap_or(0);
            out.push(ai_host::helper::ImageInfo {
                name,
                kind: kind.to_string(),
                digest: reference.digest.to_string(),
                bytes,
                host: false,
                oci: Some(reference.to_string()),
            });
        }
        Ok(out)
    }

    /// Makes `backend`'s image from a fetched container image, through the
    /// sandbox helper or in this process.
    async fn import(
        &self,
        offer: Offer,
        backend: &HostBackend,
        reference: &oci::Reference,
        fetched: &crate::oci_pull::Fetched,
    ) -> Result<String, HostFail> {
        let fail = |e: String| HostFail::Pull(format!("the image from {reference} wasn't made: {e}"));
        if let Some(helper) = &backend.helper {
            return helper
                .import_oci(offer, reference, fetched.named.clone(), fetched.manifest.clone(), &fetched.layers)
                .await
                .map_err(|e| fail(e.to_string()));
        }
        let limits = oci::ImportLimits::from_disk(backend.max.disk_bytes);
        let verified = oci::verify(reference, &fetched.named, fetched.manifest.as_deref(), &limits).map_err(fail)?;
        let files: Vec<oci::LayerFile> = fetched
            .layers
            .iter()
            .zip(&verified.compressions)
            .map(|(path, c)| oci::LayerFile { path: path.clone(), compression: *c })
            .collect();
        let mut record = verified.record(reference);
        let images = backend.images.clone();
        let kind = ai_host::helper::image_kind(backend.backend.name());
        #[cfg(target_os = "linux")]
        {
            let owners = self.pulls.owners();
            let gate = self.pulls.import_gate();
            let name = tokio::task::spawn_blocking(move || {
                // Held to the end, even when the request that started it is
                // cancelled; the next pull waits for it.
                let _running = gate.lock().unwrap_or_else(|e| e.into_inner());
                oci::import(&images, kind, &mut record, &files, &limits, owners)
            })
            .await
            .map_err(|e| fail(e.to_string()))?
            .map_err(|e| fail(e.to_string()))?;
            log::info!("made the image {name} from {reference}");
            Ok(name)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (images, kind, &mut record, files);
            Err(fail(made_on_linux(backend)))
        }
    }

    /// Counts each session's GPU against the memory models may take, in
    /// the service's fit check.
    pub fn with_gpu_room(self, room: Arc<dyn GpuRoom>) -> HostOffer {
        self.gpus.set_room(room);
        self
    }

    /// The GPUs the offers give sessions.
    pub fn gpus(&self) -> &Gpus {
        &self.gpus
    }

    /// Encrypts this computer's owner's checkpoints on IPFS under `key`,
    /// the one in the data folder's `keys/checkpoint.key`, so a restore
    /// after a restart, or on another computer with the same file, opens
    /// them.
    pub fn with_owner_key(mut self, key: [u8; 32]) -> HostOffer {
        self.owner_key = key;
        self
    }

    /// The VM and hosting offers that take sessions here now.
    pub fn offers(&self) -> Vec<Offer> {
        self.backends.read().unwrap_or_else(|e| e.into_inner()).keys().copied().collect()
    }

    /// The isolation `offer`'s sessions run in, numbered as an offer's
    /// `isolation` is ([`ai_host::isolation`]), while it takes sessions.
    pub fn isolation(&self, offer: Offer) -> Option<u8> {
        let backends = self.backends.read().unwrap_or_else(|e| e.into_inner());
        backends.get(&offer).map(|b| ai_host::isolation(b.backend.name()))
    }

    /// Lets `offer` take sessions, on `backend`.
    pub fn add_backend(&self, offer: Offer, backend: HostBackend) {
        self.backends.write().unwrap_or_else(|e| e.into_inner()).insert(offer, backend);
    }

    /// Stops `offer` taking sessions and ends every session it runs.
    /// Returns how many ended.
    pub async fn remove_backend(&self, offer: Offer, egress: Option<&EgressOffer>) -> usize {
        self.backends.write().unwrap_or_else(|e| e.into_inner()).remove(&offer);
        self.gpus.set_offer(offer, None);
        // A session being set up now finds its backend gone when it is
        // done, and ends itself (see `start`).
        let ids: Vec<SessionId> =
            lock(&self.sessions).iter().filter(|(_, (o, _))| *o == offer).map(|(id, _)| id.clone()).collect();
        let mut ended = 0;
        for id in ids {
            match self.stop(&id, egress).await {
                Ok(_) => ended += 1,
                Err(e) => log::warn!("session {id}: could not end it cleanly: {}", describe(&e)),
            }
        }
        ended
    }

    /// The most one session of `offer` may ask for here, while the offer
    /// takes sessions.
    pub fn max_limits(&self, offer: Offer) -> Option<Limits> {
        self.backend(offer).map(|b| b.max)
    }

    /// Whether this host keeps a checkpoint with this SHA-256.
    pub fn has_checkpoint(&self, sha256: &str) -> bool {
        is_sha256_hex(sha256) && self.checkpoints.join(format!("{sha256}.tar")).is_file()
    }

    /// Writes `files` as one of this computer's own checkpoints, for a
    /// session to start from, and returns its SHA-256. Each is a path
    /// inside the workspace and the host file it copies. Every entry is
    /// owned by user and group 1000, the sessions' user, with mode 0644 for
    /// a file and 0755 for a folder, and time 0, so the same files give the
    /// same tar and the same hash.
    pub async fn checkpoint_of_files(&self, files: Vec<(String, PathBuf)>) -> Result<String, HostFail> {
        let staging = self.staging.clone();
        let staged = tokio::task::spawn_blocking(move || write_files_tar(&files, &staging))
            .await
            .map_err(|e| HostFail::Host(HostError::Io(std::io::Error::other(e))))?
            .map_err(|e| HostFail::Host(HostError::Io(e)))?;
        Ok(self.keep(staged, &self.owner_key, None, None)?.sha256)
    }

    /// Deletes one of this computer's own checkpoints that no requester on
    /// the network holds here: one [`HostOffer::checkpoint_of_files`] wrote
    /// that nothing starts from any more.
    pub fn remove_own_checkpoint(&self, sha256: &str) -> Result<(), HostFail> {
        if !is_sha256_hex(sha256) {
            return Err(HostFail::Invalid(format!("{sha256:?} is not a SHA-256 in hex")));
        }
        if lock(&self.owners).held_by_anyone(sha256) {
            return Err(HostFail::Invalid(format!("checkpoint {sha256} is a requester's; it stays")));
        }
        match std::fs::remove_file(self.checkpoints.join(format!("{sha256}.tar"))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(HostFail::Host(HostError::Io(e))),
            _ => Ok(()),
        }
    }

    /// How many sessions `offer` runs here.
    pub fn sessions_of(&self, offer: Offer) -> usize {
        lock(&self.sessions).values().filter(|(o, _)| *o == offer).count()
    }

    /// A service restart would interrupt a running session, a new one
    /// starting, or one waking from a checkpoint.
    pub fn has_active_sessions(&self) -> bool {
        // Keep the same lock order as create and wake. A reservation
        // stays in place until the new session appears in sessions.
        let sessions = lock(&self.sessions);
        let reserved = lock(&self.reserved);
        !sessions.is_empty() || !reserved.is_empty()
    }

    fn backend(&self, offer: Offer) -> Option<HostBackend> {
        self.backends.read().unwrap_or_else(|e| e.into_inner()).get(&offer).cloned()
    }

    pub fn proxy(&self) -> std::net::SocketAddrV4 {
        self.proxy
    }

    /// The range sessions take their addresses from.
    pub fn range(&self) -> SessionRange {
        lock(&self.pool).range()
    }

    fn live(&self, id: &SessionId) -> Result<Shared, HostFail> {
        if let Some(live) = lock(&self.sessions).get(id).map(|(_, live)| live.clone()) {
            return Ok(live);
        }
        if asleep::exists(&self.asleep, id) {
            return Err(HostFail::Asleep(format!(
                "session {id} is asleep; wake it with POST /ai/v1/vm/sessions/{id}/wake"
            )));
        }
        Err(HostFail::Host(HostError::UnknownSession(id.to_string())))
    }

    /// Whether a session here, running, being set up, asleep or suspended,
    /// has this ID, or this is the name of a run of one: the ID, a dot and
    /// a tag. The proxy keeps the session's records under such a name, so
    /// no one else may use it.
    pub fn has(&self, id: &str) -> bool {
        let id = id.split_once('.').map_or(id, |(session, _)| session);
        SessionId::new(id).is_ok_and(|id| {
            lock(&self.sessions).contains_key(&id)
                || lock(&self.reserved).contains_key(&id)
                || checkpoints::exists(&self.suspended, &id)
                || asleep::exists(&self.asleep, &id)
        })
    }

    /// A session here, running, being set up, asleep or suspended, whose ID
    /// differs from `id` only in case. Each backend keeps a session's files
    /// in a folder named by its ID, and on a Mac's or Windows' volume the
    /// two would share it.
    fn twin_of(&self, id: &SessionId) -> Option<SessionId> {
        let twin = |k: &SessionId| k != id && k.same_folder(id);
        let found = lock(&self.sessions).keys().find(|k| twin(k)).cloned();
        let found = found.or_else(|| lock(&self.reserved).keys().find(|k| twin(k)).cloned());
        found
            .or_else(|| asleep::list(&self.asleep).into_iter().map(|s| s.id).find(|k| twin(k)))
            .or_else(|| checkpoints::list(&self.suspended).into_iter().map(|s| s.id).find(|k| twin(k)))
    }

    /// The image's path, which must be inside the offer's images folder.
    fn image_path(images: &Path, given: &str) -> Result<String, HostFail> {
        let root = std::fs::canonicalize(images)
            .map_err(|e| HostFail::Invalid(format!("the images folder {} can't be read: {e}", images.display())))?;
        let given = Path::new(given);
        let full = if given.is_absolute() { given.to_path_buf() } else { root.join(given) };
        let full = std::fs::canonicalize(&full)
            .map_err(|e| HostFail::Invalid(format!("no image at {}: {e}", full.display())))?;
        if !full.starts_with(&root) || full == root {
            return Err(HostFail::Invalid(format!("images must be inside {}", root.display())));
        }
        Ok(full.to_string_lossy().into_owned())
    }

    fn limits(&self, asked: Option<Limits>, max: &Limits) -> Result<Limits, HostFail> {
        let Some(l) = asked else { return Ok(*max) };
        let over = |what: &str, got: u64, most: u64| {
            Err(HostFail::Invalid(format!("limits: {what} {got} is over this host's most, {most}")))
        };
        if l.cpu_millis > max.cpu_millis {
            return over("cpu_millis", l.cpu_millis.into(), max.cpu_millis.into());
        }
        if l.memory_bytes > max.memory_bytes {
            return over("memory_bytes", l.memory_bytes, max.memory_bytes);
        }
        if l.disk_bytes > max.disk_bytes {
            return over("disk_bytes", l.disk_bytes, max.disk_bytes);
        }
        if l.pids > max.pids {
            return over("pids", l.pids.into(), max.pids.into());
        }
        l.validate()?;
        Ok(l)
    }

    /// Finds the checkpoint `from` names, and checks it before any sandbox
    /// is made: its SHA-256, its size against the session's disk limit, and
    /// every entry's type and path. The restore checks each entry again as
    /// it unpacks. Returns the checkpoint and the CID it was fetched
    /// through, if it was.
    ///
    /// A checkpoint in this host's checkpoints folder serves this
    /// computer's owner, an app key whose sessions wrote or fetched it,
    /// and a requester on the network whose key opens it there
    /// ([`checkpoints::Owners`]). Anything else comes through IPFS by its
    /// CID, opened with the checkpoint's key: `from.key`, or else the one
    /// derived from `owner_key`, the session's own. For an app key that
    /// key is this computer's owner's, so a checkpoint the app key doesn't
    /// hold comes only with `from.key`. `resumes_own` is set when the start
    /// resumes a session that the caller suspended here.
    #[allow(clippy::too_many_arguments)]
    async fn restore_checkpoint(
        &self,
        from: &RestoreFrom,
        disk_bytes: u64,
        ipfs: Option<&IpfsOffer>,
        owner_key: &[u8; 32],
        remote: Option<&Remote>,
        app_key: Option<i64>,
        resumes_own: bool,
    ) -> Result<(Checkpoint, Option<String>), HostFail> {
        let sha256 = from.sha256.trim().to_ascii_lowercase();
        let sha_bytes = match ai_keys::hex::decode_fixed::<32>(&sha256) {
            Ok(b) if sha256.len() == 64 => b,
            _ => return Err(HostFail::Invalid("restoreFrom.sha256 is the checkpoint's SHA-256, 64 hex digits".into())),
        };
        let cid = match from.cid.as_deref().map(str::trim) {
            Some(text) => Some(
                Cid::from_str(text)
                    .map_err(|e| HostFail::Invalid(format!("restoreFrom.cid {text} is not a CID: {e}")))?,
            ),
            None => None,
        };
        let derived = ai_net::session::checkpoint_file_key(owner_key, &sha_bytes);
        let file_key = match from.key.as_deref().map(str::trim) {
            Some(text) => ai_keys::hex::decode_fixed::<32>(text).map_err(|e| {
                HostFail::Invalid(format!("restoreFrom.key is the checkpoint's key, 64 hex digits: {e}"))
            })?,
            None => derived,
        };
        let local = self.checkpoints.join(format!("{sha256}.tar"));
        let on_host = std::fs::metadata(&local).ok().filter(|m| m.is_file());
        let yours = if remote.is_some() || app_key.is_some() { " of yours" } else { "" };
        // An app key learns nothing of other keys' checkpoints or the
        // owner's: one it doesn't hold is answered as one that isn't here,
        // and isn't fetched with the owner's key.
        let app_holds = app_key.is_none_or(|k| resumes_own || lock(&self.owners).held_by_app_key(&sha256, k));
        if !app_holds && from.key.is_none() {
            return Err(HostFail::Invalid(format!(
                "no checkpoint {sha256}{yours} on this host; a checkpoint that a session of this app key didn't \
                 write starts a session only with its key in restoreFrom.key"
            )));
        }
        // A requester learns nothing of others' checkpoints here: one it
        // can't open is answered as one that isn't here. The session's own
        // key opens what the session wrote, whatever key the start carries.
        let opens = (remote.is_none() && app_holds) || {
            let owners = lock(&self.owners);
            owners.opens(&sha256, &file_key) || (remote.is_some() && owners.opens(&sha256, &derived))
        };
        let (cp, fetched) = match on_host {
            // Named by its hash when this host wrote or fetched it.
            Some(m) if opens => (Checkpoint { sha256: sha256.clone(), bytes: m.len(), path: local }, None),
            _ => {
                let Some(cid) = cid else {
                    return Err(HostFail::Invalid(format!(
                        "no checkpoint {sha256}{yours} on this host; give its CID in restoreFrom.cid to fetch it \
                         through IPFS"
                    )));
                };
                let Some(ipfs) = ipfs else {
                    return Err(HostFail::Unavailable(format!(
                        "checkpoint {sha256}{yours} is not on this host, and fetching {cid} needs the ipfs offer, \
                         which is not running"
                    )));
                };
                let room = match remote {
                    Some(r) => r.checkpoint_bytes_each.saturating_sub(lock(&self.owners).used_by(&r.requester)),
                    None => u64::MAX,
                };
                if room == 0 {
                    return Err(over_limit(remote, 0));
                }
                let staged =
                    checkpoints::fetch(ipfs, &cid, &sha256, &file_key, disk_bytes.min(room), &self.staging).await?;
                let cp = self.keep(staged, &file_key, remote, app_key)?;
                log::info!("fetched checkpoint {sha256} ({} bytes) through IPFS from {cid}", cp.bytes);
                (cp, Some(cid.to_string()))
            }
        };
        if cp.bytes > disk_bytes {
            return Err(HostFail::Invalid(format!(
                "checkpoint {sha256} is {} bytes, more than the session's disk limit, {disk_bytes}",
                cp.bytes
            )));
        }
        let path = cp.path.clone();
        tokio::task::spawn_blocking(move || ai_host::workspace::check(&path))
            .await
            .map_err(|e| HostFail::Host(HostError::Io(std::io::Error::other(e))))?
            .map_err(|e| HostFail::Invalid(format!("checkpoint {sha256} is refused: {e}")))?;
        Ok((cp, fetched))
    }

    /// Moves a checkpoint from the staging folder into the checkpoints
    /// folder, unless one with its hash is there already. For a session of
    /// a requester on the network, it first checks the requester's limit,
    /// then records the checkpoint as the requester's, opened by
    /// `file_key`. Past the limit the staged tar is deleted, and nothing
    /// already kept changes. For a session of an app key, it records the
    /// checkpoint as that key's.
    fn keep(
        &self,
        staged: Checkpoint,
        file_key: &[u8; 32],
        remote: Option<&Remote>,
        app_key: Option<i64>,
    ) -> Result<Checkpoint, HostFail> {
        let dest = self.checkpoints.join(format!("{}.tar", staged.sha256));
        let mut owners = lock(&self.owners);
        if let Some(r) = remote {
            let used = owners.used_by(&r.requester);
            let adds = if owners.counts_for(&staged.sha256, &r.requester) { 0 } else { staged.bytes };
            if used.saturating_add(adds) > r.checkpoint_bytes_each {
                let _ = std::fs::remove_file(&staged.path);
                return Err(over_limit(remote, staged.bytes));
            }
        }
        if staged.path != dest {
            let placed = std::fs::create_dir_all(&self.checkpoints).and_then(|_| {
                if dest.is_file() {
                    std::fs::remove_file(&staged.path)
                } else {
                    std::fs::rename(&staged.path, &dest)
                }
            });
            if let Err(e) = placed {
                let _ = std::fs::remove_file(&staged.path);
                return Err(HostFail::Host(HostError::Io(std::io::Error::new(
                    e.kind(),
                    format!("checkpoint {} can't be moved into {}: {e}", staged.sha256, self.checkpoints.display()),
                ))));
            }
        }
        if let Some(r) = remote {
            if let Err(e) = owners.claim(&staged.sha256, staged.bytes, file_key, &r.requester) {
                log::warn!("checkpoint {}: its owner is recorded in memory only: {e}", staged.sha256);
            }
        }
        if let Some(k) = app_key {
            if let Err(e) = owners.claim_for_app_key(&staged.sha256, staged.bytes, k) {
                log::warn!("checkpoint {}: its app key is recorded in memory only: {e}", staged.sha256);
            }
        }
        Ok(Checkpoint { path: dest, ..staged })
    }

    /// Takes a checkpoint of the session into the staging folder and keeps
    /// it, or drops it from the session's record when the limit refuses it.
    async fn take_checkpoint(&self, live: &mut Live) -> Result<(Checkpoint, [u8; 32]), HostFail> {
        let staged = live.session.checkpoint().await?;
        let sha = ai_keys::hex::decode_fixed::<32>(&staged.sha256)
            .map_err(|e| HostFail::Host(HostError::Invalid(format!("checkpoint {}: {e}", staged.sha256))))?;
        let file_key = ai_net::session::checkpoint_file_key(&live.checkpoint_key, &sha);
        match self.keep(staged.clone(), &file_key, live.remote.as_ref(), live.app_key) {
            Ok(cp) => Ok((cp, file_key)),
            Err(e) => {
                live.session.forget_checkpoint(&staged.sha256);
                Err(e)
            }
        }
    }

    /// Creates and starts a session, as [`HostOffer::create_local`] does for a
    /// session of this computer's owner with the network off.
    pub async fn create(
        &self,
        req: CreateSession,
        egress: Option<&EgressOffer>,
        ipfs: Option<&IpfsOffer>,
    ) -> Result<SessionView, HostFail> {
        self.create_local(req, egress, ipfs, None, None).await
    }

    /// Creates and starts a session through this computer's own API: for
    /// its owner, or for the app key `key`. Its internet access is off
    /// unless its policy's `allow` lists hosts. Only the owner gives it
    /// credential routes, and an app key resumes only a session it
    /// suspended.
    pub async fn create_local(
        &self,
        mut req: CreateSession,
        egress: Option<&EgressOffer>,
        ipfs: Option<&IpfsOffer>,
        net: Option<Arc<Net>>,
        key: Option<i64>,
    ) -> Result<SessionView, HostFail> {
        if req.policy.allow.is_none() {
            req.policy.allow = Some(Vec::new());
        }
        if key.is_some() && !req.routes.is_empty() {
            return Err(HostFail::Invalid(
                "only this computer's owner gives a session credential routes; an app key can't".into(),
            ));
        }
        if key.is_some() {
            refuse_reserved(&req)?;
        }
        if let (Some(k), Some(id)) = (key, &req.id) {
            if checkpoints::load(&self.suspended, id).is_some_and(|s| s.app_key != Some(k)) {
                return Err(HostFail::Invalid(format!("the ID {id} is taken; leave id out and the service makes one")));
            }
        }
        self.create_inner(req, egress, ipfs, net, None, key).await
    }

    /// Creates and starts a session. With `egress`, this machine's proxy
    /// records its traffic under a name of the run's own, knowing it by its
    /// address. With `restoreFrom`, the workspace starts from a checkpoint,
    /// fetched through `ipfs` when it isn't on this host. Under the ID of a
    /// session suspended here, it resumes that session, and the new record
    /// names the suspended one and the head of its egress records.
    ///
    /// When the policy names `egress_provider`, the session's connections
    /// leave through that provider's proxy, over `net`. `remote` names who
    /// the session runs for, when another computer started it: its
    /// checkpoints are then that computer's, under its key and its limit.
    pub async fn create_for(
        &self,
        req: CreateSession,
        egress: Option<&EgressOffer>,
        ipfs: Option<&IpfsOffer>,
        net: Option<Arc<Net>>,
        remote: Option<Remote>,
    ) -> Result<SessionView, HostFail> {
        if remote.is_some() && !req.routes.is_empty() {
            return Err(HostFail::Invalid(
                "credential routes are this computer's owner's to give; a session from the network gets none".into(),
            ));
        }
        if remote.is_some() {
            refuse_reserved(&req)?;
        }
        self.create_inner(req, egress, ipfs, net, remote, None).await
    }

    async fn create_inner(
        &self,
        req: CreateSession,
        egress: Option<&EgressOffer>,
        ipfs: Option<&IpfsOffer>,
        net: Option<Arc<Net>>,
        remote: Option<Remote>,
        app_key: Option<i64>,
    ) -> Result<SessionView, HostFail> {
        if let Some(secs) = req.time_limit_secs {
            if !(60..=MAX_TIME_LIMIT_SECS).contains(&secs) {
                return Err(HostFail::Invalid(format!(
                    "timeLimitSecs is from 60 to {MAX_TIME_LIMIT_SECS} seconds (30 days), not {secs}"
                )));
            }
        }
        if let Some(p) = &req.sleep {
            if let Some(secs) = p.idle_secs {
                if !(60..=MAX_TIME_LIMIT_SECS).contains(&secs) {
                    return Err(HostFail::Invalid(format!(
                        "sleep.idleSecs is from 60 to {MAX_TIME_LIMIT_SECS} seconds (30 days), not {secs}"
                    )));
                }
            }
            if let Some(days) = p.keep_days {
                if !(1..=MAX_KEEP_DAYS).contains(&days) {
                    return Err(HostFail::Invalid(format!(
                        "sleep.keepDays is from 1 to {MAX_KEEP_DAYS} days here, not {days}"
                    )));
                }
            }
            if remote.is_some() {
                return Err(HostFail::Invalid(
                    "a session from the network can't sleep yet, so its start takes no sleep policy".into(),
                ));
            }
            if req.gpu.is_some() {
                return Err(HostFail::Invalid(
                    "a session with a GPU can't sleep, so its start takes no sleep policy".into(),
                ));
            }
        }
        let offer = match req.kind {
            SessionKind::Service => Offer::Hosting,
            SessionKind::Work | SessionKind::Decision => Offer::Vm,
        };
        let backend = self.backend(offer).ok_or_else(|| {
            HostFail::Unavailable(format!(
                "{} sessions need the {} offer, which is not running",
                kind(req.kind),
                name(offer)
            ))
        })?;
        if remote.is_some() {
            if let Some(why) = backend.backend.network_refusal() {
                return Err(HostFail::Unavailable(format!(
                    "this computer runs no {} session for another computer: {why}",
                    kind(req.kind)
                )));
            }
        }
        let limits = self.limits(req.limits, &backend.max)?;
        let mut req = req;
        if let Some(text) = req.image.oci.clone() {
            let reference = oci::Reference::parse(&text).map_err(HostFail::Invalid)?;
            if !req.image.digest.is_empty() && req.image.digest != reference.digest.to_string() {
                return Err(HostFail::Invalid(format!(
                    "image.digest {} differs from the digest image.oci names, {}",
                    req.image.digest, reference.digest
                )));
            }
            let name = match self.oci_image(offer, &backend, &reference.digest).await? {
                Some(name) => name,
                None if remote.is_some() => {
                    return Err(HostFail::Invalid(format!(
                        "this computer has no image from {reference}, and a session from the network can't start a \
                         pull; its owner can pull it with POST /ai/v1/vm/images"
                    )))
                }
                None => {
                    // Only this session's offer: another offer's import that
                    // fails doesn't stop this start.
                    self.pull_for(&reference, Some(offer)).await?;
                    self.oci_image(offer, &backend, &reference.digest).await?.ok_or_else(|| {
                        HostFail::Pull(format!("the pull of {reference} made no image for this offer"))
                    })?
                }
            };
            req.image.digest = reference.digest.to_string();
            req.image.path = name;
        }
        let path = HostOffer::image_path(&backend.images, &req.image.path)?;
        let id = match req.id.clone() {
            Some(id) => id,
            None => SessionId::new(&format!("s-{}", hex(&ai_store::random_bytes(6))))?,
        };
        if let Some(twin) = self.twin_of(&id) {
            return Err(twin_taken(&id, &twin));
        }
        if asleep::exists(&self.asleep, &id) {
            return Err(HostFail::Asleep(format!(
                "session {id} is asleep; wake it with POST /ai/v1/vm/sessions/{id}/wake, or end it with POST \
                 /ai/v1/vm/sessions/{id}/stop"
            )));
        }
        let resumes = match checkpoints::load(&self.suspended, &id) {
            Some(s) => {
                let named = req.restore_from.as_ref().map(|r| r.sha256.trim().to_ascii_lowercase());
                if named.as_deref() != Some(s.checkpoint.sha256.as_str()) {
                    return Err(HostFail::Suspended(format!(
                        "session {id} is suspended; resume it with restoreFrom.sha256 {}, or forget it with \
                         DELETE /ai/v1/vm/suspended/{id}",
                        s.checkpoint.sha256
                    )));
                }
                Some(s)
            }
            None => None,
        };
        {
            let sessions = lock(&self.sessions);
            let mut reserved = lock(&self.reserved);
            self.check_admission()?;
            if let Some(k) = sessions.keys().chain(reserved.keys()).find(|k| k.same_folder(&id)) {
                return Err(if *k == id {
                    HostFail::Invalid(format!("a session {id} already runs"))
                } else {
                    twin_taken(&id, k)
                });
            }
            let running = sessions.values().map(|(o, _)| o).chain(reserved.values()).filter(|&&o| o == offer).count();
            if running >= backend.max_sessions {
                return Err(HostFail::Full(format!(
                    "the {} offer runs at most {} sessions here",
                    name(offer),
                    backend.max_sessions
                )));
            }
            reserved.insert(id.clone(), offer);
        }
        let _reservation = SessionReservation { host: self, id: &id };
        let checkpoint_key = remote.as_ref().map(|r| r.checkpoint_key).unwrap_or(self.owner_key);
        let result = async {
            let gpu = match &req.gpu {
                Some(ask) => Some(self.gpus.grant(&id, ask, offer, remote.is_some())?),
                None => None,
            };
            let restore = match &req.restore_from {
                Some(from) => {
                    // `create_local` refused an app key another key's
                    // suspended session, so a resume is the caller's own.
                    let resumes_own = resumes.as_ref().is_some_and(|s| s.app_key == app_key);
                    let (cp, cid) = self
                        .restore_checkpoint(
                            from,
                            limits.disk_bytes,
                            ipfs,
                            &checkpoint_key,
                            remote.as_ref(),
                            app_key,
                            resumes_own,
                        )
                        .await?;
                    let from = RestoredFrom {
                        sha256: cp.sha256.clone(),
                        cid,
                        suspended: resumes.as_ref().map(|s| s.id.to_string()),
                        egress: resumes.as_ref().and_then(|s| s.record.egress.clone()),
                    };
                    Some((cp, from))
                }
                None => None,
            };
            // A resume by whoever suspended the session goes on with its
            // records; any other start of this ID begins records of its own.
            let records = resumes
                .as_ref()
                .filter(|s| s.app_key == app_key && s.requester.as_ref() == remote.as_ref().map(|r| &r.requester))
                .map(|s| run_client(&s.record, &s.id))
                .transpose()?;
            let who = Who { remote: remote.clone(), checkpoint_key, net: net.clone(), app_key, gpu, records };
            self.start(id.clone(), offer, backend, limits, path, req, restore, egress, who).await
        }
        .await;
        if result.is_err() {
            self.gpus.release(&id);
        }
        if result.is_ok() && resumes.is_some() {
            if let Err(e) = checkpoints::remove(&self.suspended, &id) {
                log::warn!("session {id} resumed, but its suspended record stays: {e}");
            }
        }
        result
    }

    /// Opens the session's tunnel to the internet access provider its
    /// policy names, when it names one.
    async fn open_exit(
        &self,
        id: &SessionId,
        policy: &ClientPolicy,
        recorder: Option<&EgressOffer>,
        net: Option<Arc<Net>>,
    ) -> Result<Option<OpenedExit>, HostFail> {
        let Some(text) = policy.egress_provider.as_deref() else { return Ok(None) };
        let peer: PeerId = text
            .trim()
            .parse()
            .map_err(|_| HostFail::Invalid(format!("policy.egress_provider {text:?} is not a peer ID")))?;
        if recorder.is_none() {
            return Err(HostFail::Unavailable(
                "a session whose policy names egress_provider needs this computer's internet access offer: its \
                 proxy is the session's first hop"
                    .into(),
            ));
        }
        let Some(net) = net else {
            return Err(HostFail::Unavailable(
                "a session whose policy names egress_provider needs the network, which is off on this computer".into(),
            ));
        };
        let far = far_policy(policy);
        let client = net
            .egress_open(peer, id.as_str(), far.clone())
            .await
            .map_err(|e| HostFail::Unavailable(format!("the internet access provider {peer}: {e}")))?;
        log::info!("session {id}: its connections leave through {peer}, which knows it as {client}");
        Ok(Some(OpenedExit { net, peer, client, policy: far }))
    }

    #[allow(clippy::too_many_arguments)]
    async fn start(
        &self,
        id: SessionId,
        offer: Offer,
        backend: HostBackend,
        limits: Limits,
        path: String,
        req: CreateSession,
        restore: Option<(Checkpoint, RestoredFrom)>,
        egress: Option<&EgressOffer>,
        who: Who,
    ) -> Result<SessionView, HostFail> {
        let recorder = egress.filter(|e| e.serves(SocketAddr::V4(self.proxy)));
        let exit = self.open_exit(&id, &req.policy, recorder, who.net.clone()).await?;
        let result =
            self.start_with(id.clone(), offer, backend, limits, path, req, restore, recorder, exit.as_ref(), who).await;
        match (result, exit) {
            (Ok(view), _) => Ok(view),
            (Err(e), Some(x)) => {
                // The far proxy forgets the session it was opened for.
                if let Err(err) = x.net.egress_close(x.peer, id.as_str()).await {
                    log::warn!("session {id} failed to start, and its tunnel at {} didn't close: {err}", x.peer);
                }
                Err(e)
            }
            (Err(e), None) => Err(e),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_with(
        &self,
        id: SessionId,
        offer: Offer,
        backend: HostBackend,
        limits: Limits,
        path: String,
        req: CreateSession,
        restore: Option<(Checkpoint, RestoredFrom)>,
        recorder: Option<&EgressOffer>,
        exit: Option<&OpenedExit>,
        who: Who,
    ) -> Result<SessionView, HostFail> {
        let mut spec = SessionSpec {
            id: id.clone(),
            kind: req.kind,
            image: ImageSpec { digest: req.image.digest, path, oci: req.image.oci },
            process: req.process,
            limits,
            egress: Default::default(),
            trust: None,
            sleepable: req.sleep.is_some(),
            gpu: who.gpu.clone(),
        };
        spec.validate()?;
        // The run's own name in the proxy, so a later session under this ID
        // starts records of its own and never reads these.
        let run = match who.records.clone() {
            Some(resumed) => resumed,
            None => ClientId::new(&format!("{id}.{}", hex(&ai_store::random_bytes(6))))
                .map_err(|e| HostFail::Invalid(e.to_string()))?,
        };
        let net = lock(&self.pool).allocate().ok_or_else(|| HostFail::Full("no session addresses left".into()))?;
        let index = net.index;
        // This machine's proxy records the session only when it is the
        // proxy the session's network leads to: `recorder`, which the caller
        // chose by the proxy's address, the same for every session.
        let client = match recorder {
            Some(e) => {
                // The session must trust the proxy's authority, and only
                // the gVisor backend and a Mac's and Windows' VMs install it.
                if req.policy.record_tls && !matches!(backend.backend.name(), "gvisor" | "vz" | "openvmm") {
                    lock(&self.pool).release(index);
                    return Err(HostFail::Invalid(format!(
                        "record_tls needs the gvisor, vz or openvmm backend; the {} backend can't install the \
                         session's certificate authority",
                        backend.backend.name()
                    )));
                }
                if let Some(missing) = req.routes.iter().find(|r| e.egress.route(r).is_none()) {
                    lock(&self.pool).release(index);
                    return Err(HostFail::Invalid(format!(
                        "no credential route named {missing}; add it with POST /ai/v1/egress/routes"
                    )));
                }
                let client = run.clone();
                let mut reg = ClientRegistration::with_source(client.clone(), net.guest_ip.into(), req.policy.clone())
                    .with_routes(req.routes.clone());
                if let Some(x) = exit {
                    let to = crate::network_offers::NetExit::new(&x.net, x.peer, id.as_str(), x.policy.clone());
                    reg = reg.with_exit(Arc::new(to));
                }
                if let Err(err) = e.egress.register(reg) {
                    lock(&self.pool).release(index);
                    return Err(HostFail::Invalid(err.to_string()));
                }
                spec.trust =
                    e.egress.tls_trust(&client).map(|t| SessionTrust { ca_pem: t.ca_pem, bundle_pem: t.bundle_pem });
                Some(client)
            }
            None if !req.routes.is_empty() => {
                lock(&self.pool).release(index);
                return Err(HostFail::Unavailable(
                    "credential routes need the internet access offer, which is not running".into(),
                ));
            }
            None => None,
        };
        let mut session = match Session::new(spec, net.clone(), backend.backend, self.staging.clone()) {
            Ok(s) => s,
            Err(e) => {
                if let (Some(e), Some(c)) = (recorder, &client) {
                    e.egress.unregister(c);
                }
                lock(&self.pool).release(index);
                return Err(e.into());
            }
        };
        // Named even while the proxy doesn't record the session, for when
        // internet access starts.
        session.set_egress_log(run.to_string());
        if let Some(x) = exit {
            session.set_egress_provider(EgressProvider {
                peer: x.peer.to_string(),
                client: x.client.clone(),
                records: None,
                error: None,
            });
        }
        let started = match session.create(restore.as_ref().map(|(cp, _)| cp)).await {
            Ok(()) => session.start().await,
            Err(e) => Err(e),
        };
        if let Some((_, from)) = restore {
            session.set_restored_from(from);
        }
        if let Err(e) = started {
            let _ = session.destroy().await;
            if let (Some(e), Some(c)) = (recorder, &client) {
                e.egress.unregister(c);
            }
            lock(&self.pool).release(index);
            return Err(e.into());
        }
        let exit = exit.map(|x| ExitLink { net: Arc::downgrade(&x.net), peer: x.peer });
        let routes = match (recorder, &client) {
            (Some(e), Some(c)) => e.egress.client_routes(c).unwrap_or_default(),
            _ => Vec::new(),
        };
        let live = Live {
            session,
            offer,
            egress: client,
            policy: req.policy,
            remote: who.remote,
            checkpoint_key: who.checkpoint_key,
            exit,
            routes,
            app_key: who.app_key,
            time_limit_secs: req.time_limit_secs,
            ends_ms: req.time_limit_secs.map(|secs| now_ms() + secs * 1000),
            sleep: req.sleep,
            last_wake: None,
            last_call_ms: now_ms().into(),
            idle: Mutex::default(),
        };
        let view = view(&live);
        let mut left = Some(live);
        {
            // Checked under the sessions' lock, which `remove_backend` takes
            // after it removes the backend: either this session is listed
            // in time to be ended, or it finds its offer gone.
            let mut sessions = lock(&self.sessions);
            if self.backend(offer).is_some() {
                if let Some(live) = left.take() {
                    sessions.insert(id, (offer, Arc::new(tokio::sync::RwLock::new(live))));
                }
            }
        }
        if let Some(mut live) = left {
            let _ = live.session.destroy().await;
            if let (Some(e), Some(c)) = (recorder, live.egress.take()) {
                e.egress.unregister(&c);
            }
            lock(&self.pool).release(index);
            return Err(HostFail::Unavailable(format!("the {} offer was turned off", name(offer))));
        }
        Ok(view)
    }

    pub async fn get(&self, id: &SessionId) -> Result<SessionView, HostFail> {
        match self.live(id) {
            Ok(live) => Ok(view(&*live.read().await)),
            Err(HostFail::Asleep(why)) => {
                asleep::load(&self.asleep, id).map(|s| asleep_view(&s)).ok_or(HostFail::Asleep(why))
            }
            Err(e) => Err(e),
        }
    }

    pub async fn list(&self) -> Vec<SessionView> {
        self.list_for(None).await
    }

    /// The sessions here, asleep ones included, or with `key` those that
    /// app key started.
    pub async fn list_for(&self, key: Option<i64>) -> Vec<SessionView> {
        let all: Vec<_> = lock(&self.sessions).values().map(|(_, live)| live.clone()).collect();
        let mut out = Vec::with_capacity(all.len());
        for live in all {
            let live = live.read().await;
            if key.is_none() || live.app_key == key {
                out.push(view(&live));
            }
        }
        for s in self.asleep_sessions() {
            if (key.is_none() || s.app_key == key) && !out.iter().any(|v| v.id == s.id) {
                out.push(asleep_view(&s));
            }
        }
        out
    }

    /// The sessions asleep here, longest asleep first.
    pub fn asleep_sessions(&self) -> Vec<AsleepSession> {
        asleep::list(&self.asleep)
    }

    /// Whether the caller reaches the session: the owner, `None`, every
    /// one; an app key only those it started. Another key's session is
    /// answered as one that isn't here.
    pub async fn check_key(&self, id: &SessionId, key: Option<i64>) -> Result<(), HostFail> {
        let Some(k) = key else { return Ok(()) };
        let started_by = match self.live(id) {
            Ok(live) => live.read().await.app_key,
            Err(HostFail::Asleep(_)) => asleep::load(&self.asleep, id).and_then(|s| s.app_key),
            Err(e) => return Err(e),
        };
        if started_by == Some(k) {
            Ok(())
        } else {
            Err(HostFail::Host(HostError::UnknownSession(id.to_string())))
        }
    }

    /// The name this machine's proxy keeps the records of the session's
    /// run under, while it runs or sleeps here.
    pub async fn records_client(&self, id: &SessionId) -> Option<ClientId> {
        match self.live(id) {
            Ok(live) => {
                let live = live.read().await;
                run_client(live.session.record(), id).ok()
            }
            Err(HostFail::Asleep(_)) => run_client(&asleep::load(&self.asleep, id)?.record, id).ok(),
            Err(_) => None,
        }
    }

    /// When the session's time limit runs out, if it has one.
    pub async fn ends_ms(&self, id: &SessionId) -> Option<u64> {
        let live = self.live(id).ok()?;
        let ends = live.read().await.ends_ms;
        ends
    }

    /// The images sessions can boot, from the sandbox helper or this
    /// host's images folder, each once.
    pub async fn images(&self) -> Result<Vec<ai_host::helper::ImageInfo>, HostFail> {
        let backends: Vec<HostBackend> =
            self.backends.read().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        let mut all: Vec<ai_host::helper::ImageInfo> = Vec::new();
        for b in backends {
            let found = match &b.helper {
                Some(helper) => helper.images().await?,
                None => ai_host::helper::list_images(&b.images, ai_host::helper::image_kind(b.backend.name())).await?,
            };
            for image in found {
                if !all.iter().any(|i| i.name == image.name) {
                    all.push(image);
                }
            }
        }
        Ok(all)
    }

    /// Changes a running session's lists and credential routes. With
    /// `key`, an app key's change, which can't touch routes. A session
    /// started while internet access was off gets it now, with the policy
    /// as changed; TLS recording can't start partway, so it gets none.
    pub async fn set_internet(
        &self,
        id: &SessionId,
        change: InternetChange,
        egress: Option<&EgressOffer>,
        key: Option<i64>,
    ) -> Result<SessionView, HostFail> {
        self.check_key(id, key).await?;
        if key.is_some() && change.routes.is_some() {
            return Err(HostFail::Invalid(
                "only this computer's owner gives a session credential routes; an app key can't".into(),
            ));
        }
        let live = self.live(id)?;
        let mut live = live.write().await;
        let recorder = egress.filter(|e| e.serves(SocketAddr::V4(self.proxy)));
        // Checked before anything changes, so a refused change changes nothing.
        if let Some(routes) = &change.routes {
            let Some(e) = recorder else {
                return Err(HostFail::Unavailable(
                    "credential routes need the internet access offer, which is not running".into(),
                ));
            };
            if let Some(missing) = routes.iter().find(|r| e.egress.route(r).is_none()) {
                return Err(HostFail::Invalid(format!(
                    "no credential route named {missing}; add it with POST /ai/v1/egress/routes"
                )));
            }
            live.routes = routes.clone();
        }
        if let Some(allow) = change.allow {
            live.policy.allow = Some(allow);
        }
        if let Some(deny) = change.deny {
            live.policy.deny = deny;
        }
        if let Some(e) = recorder {
            let known = live.egress.as_ref().is_some_and(|c| e.egress.set_policy(c, live.policy.clone()));
            if known {
                if let (Some(c), Some(routes)) = (&live.egress, &change.routes) {
                    e.egress.set_routes(c, routes.iter().cloned());
                }
            } else {
                self.register(&mut live, e)?;
            }
            if let Some(c) = &live.egress {
                live.routes = e.egress.client_routes(c).unwrap_or_default();
            }
        }
        Ok(view(&live))
    }

    /// Lets the proxy know a session that runs without its access: one
    /// started while internet access was off, or whose access ended when
    /// the offer stopped. Its policy is the one it has now, without TLS
    /// recording, since its sandbox can't take the authority partway.
    fn register(&self, live: &mut Live, e: &EgressOffer) -> Result<(), HostFail> {
        if live.exit.is_some() {
            return Ok(());
        }
        let client = run_client(live.session.record(), live.session.id())?;
        // The session's view says so too.
        live.policy.record_tls = false;
        let reg =
            ClientRegistration::with_source(client.clone(), live.session.net().guest_ip.into(), live.policy.clone())
                .with_routes(live.routes.clone());
        e.egress.register(reg).map_err(|err| HostFail::Invalid(err.to_string()))?;
        live.egress = Some(client);
        Ok(())
    }

    /// Lets the proxy know every session that runs here without its access,
    /// once the internet access offer starts.
    pub async fn register_all(&self, egress: &EgressOffer) {
        if !egress.serves(SocketAddr::V4(self.proxy)) {
            return;
        }
        let all: Vec<_> = lock(&self.sessions).values().map(|(_, live)| live.clone()).collect();
        for live in all {
            let mut live = live.write().await;
            let known = live.egress.as_ref().is_some_and(|c| egress.egress.records_head(c).is_some());
            if !known {
                live.egress = None;
                if let Err(e) = self.register(&mut live, egress) {
                    log::warn!("session {}: internet access can't start: {}", live.session.id(), describe(&e));
                }
            }
        }
    }

    /// Those of the sessions `ids` names that run here or are suspended
    /// here: the ones a requester on the network proved it holds the
    /// secrets of.
    pub async fn list_named(&self, ids: &[String]) -> (Vec<SessionView>, Vec<SuspendedSession>) {
        let named = |id: &SessionId| ids.iter().any(|i| i == id.as_str());
        let all: Vec<_> =
            lock(&self.sessions).iter().filter(|(id, _)| named(id)).map(|(_, (_, live))| live.clone()).collect();
        let mut running = Vec::with_capacity(all.len());
        for live in all {
            running.push(view(&*live.read().await));
        }
        let suspended = self.suspended_sessions().into_iter().filter(|s| named(&s.id)).collect();
        (running, suspended)
    }

    /// The session's own address on its link to this host, where this host
    /// reaches the session's ports.
    pub async fn guest_addr(&self, id: &SessionId) -> Result<std::net::Ipv4Addr, HostFail> {
        let live = self.live(id)?;
        let ip = live.read().await.session.net().guest_ip;
        Ok(ip)
    }

    pub async fn exec(&self, id: &SessionId, mut req: ExecRequest) -> Result<ExecOutput, HostFail> {
        req.timeout = Some(req.timeout.unwrap_or(DEFAULT_EXEC).min(MAX_EXEC));
        let live = self.live(id)?;
        let live = live.read().await;
        live.touch();
        let out = live.session.exec(&req).await;
        // A long command is a call for as long as it runs.
        live.touch();
        Ok(out?)
    }

    /// Checkpoints a session's workspace, and adds the tar to IPFS,
    /// encrypted with its key, when `ipfs` runs here. Returns the
    /// checkpoint's record, which says where it went. A checkpoint that
    /// would pass its requester's limit here is not kept.
    pub async fn checkpoint(&self, id: &SessionId, ipfs: Option<&IpfsOffer>) -> Result<CheckpointRecord, HostFail> {
        let live = self.live(id)?;
        let (cp, file_key) = {
            let mut l = live.write().await;
            l.touch();
            self.take_checkpoint(&mut l).await?
        };
        // Kubo reads the tar without the session's lock, so execs carry on.
        let kept = checkpoints::add_to_ipfs(ipfs, &cp, &checkpoints::requester(id), &file_key, &self.staging).await;
        let mut live = live.write().await;
        live.session.set_checkpoint_store(&cp.sha256, kept.cid(), kept.reason());
        Ok(latest_checkpoint(live.session.record(), &cp.sha256))
    }

    /// Ends a session: stops it, removes its sandbox and workspace, and
    /// closes its records, whose head goes into the record returned.
    /// Checkpoints stay.
    pub async fn stop(&self, id: &SessionId, egress: Option<&EgressOffer>) -> Result<SessionRecord, HostFail> {
        let live = match self.live(id) {
            Ok(live) => live,
            Err(HostFail::Asleep(_)) => return self.end_asleep(id).await,
            Err(e) => return Err(e),
        };
        let mut live = live.write().await;
        self.end(id, &mut live, egress).await?;
        Ok(live.session.record().clone())
    }

    /// Ends a sleeping session: its files go, and its slot and ID are free.
    /// Its record's egress head is the one its sleep took.
    async fn end_asleep(&self, id: &SessionId) -> Result<SessionRecord, HostFail> {
        let s =
            asleep::load(&self.asleep, id).ok_or_else(|| HostFail::Host(HostError::UnknownSession(id.to_string())))?;
        let backend = self.backend(s.offer).ok_or_else(|| {
            HostFail::Unavailable(format!(
                "session {id} sleeps in the {} offer, which is not running; turn it on to wake or end the session",
                name(s.offer)
            ))
        })?;
        let mut session =
            Session::asleep(s.spec.clone(), s.net.clone(), backend.backend, self.staging.clone(), s.record.clone())?;
        session.destroy().await?;
        let mut record = session.record().clone();
        if record.egress.is_none() {
            record.egress = s.egress.clone();
        }
        asleep::remove(&self.asleep, id).map_err(|e| HostFail::Host(HostError::Io(e)))?;
        if s.net == SessionNet::for_index(self.range(), s.net.index, self.proxy) {
            lock(&self.pool).release(s.net.index);
        }
        Ok(record)
    }

    /// Whether the session sleeps and a call on it wakes it: unless its
    /// policy says otherwise, one does.
    pub fn wakes_on_call(&self, id: &SessionId) -> bool {
        asleep::load(&self.asleep, id).is_some_and(|s| s.sleep.as_ref().is_none_or(SleepPolicy::wakes_on_call))
    }

    /// Waits until a wake that another call began has put the session back
    /// in `sessions`, for at most two minutes.
    pub async fn wait_awake(&self, id: &SessionId) -> Result<(), HostFail> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        loop {
            if lock(&self.sessions).contains_key(id) {
                return Ok(());
            }
            if !lock(&self.reserved).contains_key(id) || tokio::time::Instant::now() > deadline {
                return Err(HostFail::Asleep(format!("session {id} didn't wake")));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// Whether the service puts the session to sleep at its time limit:
    /// it does when the session's start carried a sleep policy.
    pub async fn sleeps_at_time_limit(&self, id: &SessionId) -> bool {
        match self.live(id) {
            Ok(live) => live.read().await.sleep.is_some(),
            Err(_) => false,
        }
    }

    /// Puts a running session to sleep, and with `reason` records why the
    /// service did it of its own accord. Its access through the proxy ends
    /// as at a stop, and the record keeps the head of its egress records.
    /// Its slot in the session range stays its own. A session that another
    /// computer started over the network doesn't sleep: the key of its
    /// checkpoints lives in this service's memory only, and the session
    /// protocol has no wake.
    pub async fn sleep(
        &self,
        id: &SessionId,
        egress: Option<&EgressOffer>,
        reason: Option<String>,
    ) -> Result<SessionView, HostFail> {
        let live = self.live(id)?;
        let mut live = live.write().await;
        if live.remote.is_some() {
            return Err(HostFail::Host(HostError::NotSupported(format!(
                "session {id} runs for another computer on the network, and only this computer's own sessions sleep"
            ))));
        }
        if live.session.spec().gpu.is_some() {
            return Err(HostFail::Host(HostError::NotSupported(format!(
                "session {id} holds a GPU, and a session with a GPU can't sleep; suspend it instead, which keeps its \
                 workspace and frees the GPU"
            ))));
        }
        let info = live.session.sleep().await?;
        let head = match (egress, live.egress.take()) {
            (Some(e), Some(c)) => {
                e.egress.unregister(&c).map(|h| EgressCommitment { records: h.records, sha256: h.sha256 })
            }
            _ => None,
        };
        if let Some(link) = live.exit.take() {
            self.close_exit(id, &mut live, link).await;
        }
        let mut spec = live.session.spec().clone();
        spec.egress = Default::default();
        spec.trust = None;
        let s = AsleepSession {
            id: id.clone(),
            offer: live.offer,
            spec,
            net: live.session.net().clone(),
            policy: live.policy.clone(),
            routes: live.routes.clone(),
            app_key: live.app_key,
            time_limit_secs: live.time_limit_secs,
            sleep: live.sleep.clone(),
            record: live.session.record().clone(),
            info,
            egress: head,
            reason,
        };
        asleep::save(&self.asleep, &s).map_err(|e| {
            HostFail::Host(HostError::Io(std::io::Error::new(
                e.kind(),
                format!(
                    "session {id} sleeps, but its record can't be written in {}, so this service can't wake it: {e}",
                    self.asleep.display()
                ),
            )))
        })?;
        lock(&self.sessions).remove(id);
        Ok(asleep_view(&s))
    }

    /// Wakes a sleeping session. `generation` names the sleep, and left out
    /// it is the one the session sleeps as; each wakes once. Its access
    /// through the proxy opens again under its run's name, so its egress
    /// records go on from the head its sleep took, and its time limit starts
    /// again.
    pub async fn wake(
        &self,
        id: &SessionId,
        generation: Option<u32>,
        egress: Option<&EgressOffer>,
        net: Option<Arc<Net>>,
    ) -> Result<SessionView, HostFail> {
        let running = lock(&self.sessions).get(id).map(|(_, live)| live.clone());
        if let Some(live) = running {
            let sleeps = live.read().await.session.record().sleeps;
            return Err(HostFail::Woken(match generation {
                Some(g) if g >= 1 && g <= sleeps => {
                    format!(
                        "generation {g} of session {id} woke already, and the session runs; a generation wakes once"
                    )
                }
                _ => format!("session {id} runs; it isn't asleep"),
            }));
        }
        let s =
            asleep::load(&self.asleep, id).ok_or_else(|| HostFail::Host(HostError::UnknownSession(id.to_string())))?;
        let generation = generation.unwrap_or(s.info.generation);
        if generation < s.info.generation {
            return Err(HostFail::Woken(format!(
                "generation {generation} of session {id} woke already, and it sleeps as generation {} now; a \
                 generation wakes once",
                s.info.generation
            )));
        }
        if generation > s.info.generation {
            return Err(HostFail::Invalid(format!(
                "session {id} sleeps as generation {}, not {generation}",
                s.info.generation
            )));
        }
        let backend = self.backend(s.offer).ok_or_else(|| {
            HostFail::Unavailable(format!(
                "session {id} sleeps in the {} offer, which is not running; turn it on to wake the session",
                name(s.offer)
            ))
        })?;
        if s.net != SessionNet::for_index(self.range(), s.net.index, self.proxy) {
            return Err(HostFail::Invalid(format!(
                "session {id} slept with the address {}, outside the sessions' range {} now; its guest keeps its \
                 addresses, so it can't wake until that range is back",
                s.net.guest_ip,
                self.range()
            )));
        }
        {
            let sessions = lock(&self.sessions);
            let mut reserved = lock(&self.reserved);
            self.check_admission()?;
            if sessions.contains_key(id) || reserved.contains_key(id) {
                return Err(HostFail::Woken(format!("session {id} is waking already")));
            }
            let running = sessions.values().map(|(o, _)| o).chain(reserved.values()).filter(|&&o| o == s.offer).count();
            if running >= backend.max_sessions {
                return Err(HostFail::Full(format!(
                    "the {} offer runs at most {} sessions here; end one or put one to sleep, then wake {id}",
                    name(s.offer),
                    backend.max_sessions
                )));
            }
            reserved.insert(id.clone(), s.offer);
        }
        let _reservation = SessionReservation { host: self, id };
        self.wake_reserved(&s, generation, backend, egress, net).await
    }

    async fn wake_reserved(
        &self,
        s: &AsleepSession,
        generation: u32,
        backend: HostBackend,
        egress: Option<&EgressOffer>,
        net: Option<Arc<Net>>,
    ) -> Result<SessionView, HostFail> {
        let id = &s.id;
        let offer = s.offer;
        let recorder = egress.filter(|e| e.serves(SocketAddr::V4(self.proxy)));
        let exit = self.open_exit(id, &s.policy, recorder, net).await?;
        let client = match recorder {
            Some(e) => {
                // The records of the run that slept go on.
                let client = run_client(&s.record, id)?;
                let mut reg = ClientRegistration::with_source(client.clone(), s.net.guest_ip.into(), s.policy.clone())
                    .with_routes(s.routes.clone());
                if let Some(x) = &exit {
                    let to = crate::network_offers::NetExit::new(&x.net, x.peer, id.as_str(), x.policy.clone());
                    reg = reg.with_exit(Arc::new(to));
                }
                if let Err(err) = e.egress.register(reg) {
                    if let Some(x) = &exit {
                        let _ = x.net.egress_close(x.peer, id.as_str()).await;
                    }
                    return Err(HostFail::Invalid(err.to_string()));
                }
                Some(client)
            }
            None => None,
        };
        let mut session =
            Session::asleep(s.spec.clone(), s.net.clone(), backend.backend, self.staging.clone(), s.record.clone())?;
        if let Some(x) = &exit {
            session.set_egress_provider(EgressProvider {
                peer: x.peer.to_string(),
                client: x.client.clone(),
                records: None,
                error: None,
            });
        }
        let info = match session.wake(generation).await {
            Ok(info) => info,
            Err(e) => {
                if let (Some(rec), Some(c)) = (recorder, &client) {
                    rec.egress.unregister(c);
                }
                if let Some(x) = &exit {
                    let _ = x.net.egress_close(x.peer, id.as_str()).await;
                }
                if session.state() == SessionState::Failed {
                    // The guest ran, or may have, so the generation is spent
                    // and its saved memory no longer matches its workspace.
                    // The session ends; its checkpoints stay.
                    let _ = session.destroy().await;
                    let _ = asleep::remove(&self.asleep, id);
                    lock(&self.pool).release(s.net.index);
                    return Err(HostFail::Host(HostError::Io(std::io::Error::other(format!(
                        "session {id} didn't wake from generation {generation}, which is spent, so the session \
                         ended: {e}"
                    )))));
                }
                return Err(e.into());
            }
        };
        let routes = match (recorder, &client) {
            (Some(e), Some(c)) => e.egress.client_routes(c).unwrap_or_default(),
            _ => Vec::new(),
        };
        let live = Live {
            session,
            offer,
            egress: client,
            policy: s.policy.clone(),
            remote: None,
            checkpoint_key: self.owner_key,
            exit: exit.map(|x| ExitLink { net: Arc::downgrade(&x.net), peer: x.peer }),
            routes,
            app_key: s.app_key,
            time_limit_secs: s.time_limit_secs,
            ends_ms: s.time_limit_secs.map(|secs| now_ms() + secs * 1000),
            sleep: s.sleep.clone(),
            last_wake: Some(info),
            last_call_ms: now_ms().into(),
            idle: Mutex::default(),
        };
        let view = view(&live);
        let mut left = Some(live);
        {
            let mut sessions = lock(&self.sessions);
            if self.backend(offer).is_some() {
                if let Some(live) = left.take() {
                    sessions.insert(id.clone(), (offer, Arc::new(tokio::sync::RwLock::new(live))));
                }
            }
        }
        if let Err(e) = asleep::remove(&self.asleep, id) {
            log::warn!("session {id} woke, but its sleeping record stays in {}: {e}", self.asleep.display());
        }
        if let Some(mut live) = left {
            // The offer went off while it woke: it ends, as the offer's
            // other sessions did.
            let _ = self.end(id, &mut live, egress).await;
            return Err(HostFail::Unavailable(format!("the {} offer was turned off", name(offer))));
        }
        Ok(view)
    }

    /// Closes a session's tunnel to its internet access provider, and keeps
    /// the head of that provider's records in the session's record.
    async fn close_exit(&self, id: &SessionId, live: &mut Live, link: ExitLink) {
        let mut ep = live.session.record().egress_provider.clone().unwrap_or(EgressProvider {
            peer: link.peer.to_string(),
            client: String::new(),
            records: None,
            error: None,
        });
        match link.net.upgrade() {
            Some(net) => match net.egress_close(link.peer, id.as_str()).await {
                Ok(head) => ep.records = serde_json::from_value::<EgressCommitment>(head).ok(),
                Err(e) => ep.error = Some(format!("closing the tunnel: {e}")),
            },
            None => ep.error = Some("the network stopped before the session ended".into()),
        }
        live.session.set_egress_provider(ep);
    }

    /// Removes the sandbox, closes the egress records and frees the
    /// session's address and ID.
    async fn end(&self, id: &SessionId, live: &mut Live, egress: Option<&EgressOffer>) -> Result<(), HostFail> {
        let result = live.session.destroy().await;
        // The network is down once the sandbox is gone, so no request can
        // add a line after the head.
        if let (Some(e), Some(c)) = (egress, live.egress.take()) {
            if let Some(head) = e.egress.unregister(&c) {
                live.session.set_egress(head.records, head.sha256);
            }
        }
        if let Some(link) = live.exit.take() {
            self.close_exit(id, live, link).await;
        }
        if result.is_ok() || live.session.state() == SessionState::Destroyed {
            lock(&self.pool).release(live.session.net().index);
            lock(&self.sessions).remove(id);
            self.gpus.release(id);
        }
        Ok(result?)
    }

    /// Suspends a session so that it holds no sandbox while it waits. It
    /// stops the session first, so nothing writes to the workspace after
    /// the checkpoint. Then it checkpoints the workspace, adds the tar to
    /// IPFS, encrypted, when `ipfs` runs here, ends the session as `stop`
    /// does, and keeps a record to resume it from. A checkpoint that fails
    /// leaves the session stopped, with its workspace, so a second suspend
    /// can try again. One that its requester's limit refuses starts the
    /// session again, as it was.
    pub async fn suspend(
        &self,
        id: &SessionId,
        ipfs: Option<&IpfsOffer>,
        egress: Option<&EgressOffer>,
    ) -> Result<SuspendedSession, HostFail> {
        self.suspend_because(id, ipfs, egress, None).await
    }

    /// Suspends a session as [`HostOffer::suspend`] does, and records why
    /// when the service did it of its own accord.
    pub async fn suspend_because(
        &self,
        id: &SessionId,
        ipfs: Option<&IpfsOffer>,
        egress: Option<&EgressOffer>,
        reason: Option<String>,
    ) -> Result<SuspendedSession, HostFail> {
        let live = self.live(id)?;
        let mut live = live.write().await;
        if let Some(r) = &live.remote {
            // Refused before the stop when there's no room left at all.
            if lock(&self.owners).used_by(&r.requester) >= r.checkpoint_bytes_each {
                return Err(over_limit(Some(r), 0));
            }
        }
        let was_running = live.session.state() == SessionState::Running;
        if was_running {
            live.session.stop().await?;
        }
        let (cp, file_key) = match self.take_checkpoint(&mut live).await {
            Ok(x) => x,
            Err(e @ HostFail::OverLimit(_)) => {
                // Nothing ended yet, so the session runs on as it was.
                if was_running {
                    if let Err(err) = live.session.start().await {
                        log::warn!("session {id}: its suspend was refused, and it didn't start again: {err}");
                    }
                }
                return Err(e);
            }
            Err(e) => return Err(e),
        };
        let kept = checkpoints::add_to_ipfs(ipfs, &cp, &checkpoints::requester(id), &file_key, &self.staging).await;
        live.session.set_checkpoint_store(&cp.sha256, kept.cid(), kept.reason());
        self.end(id, &mut live, egress).await?;
        let record = live.session.record().clone();
        let mut spec = live.session.spec().clone();
        // Proxy credentials, if a caller ever set them, stay out of the file,
        // and so does the authority, which the resumed session gets anew.
        spec.egress = Default::default();
        spec.trust = None;
        // As a create request names it, so a resume works on any host that
        // has the image at the same place in its images folder.
        if let Some(rel) = self.backend(live.offer).and_then(|b| relative_image(&b.images, &spec.image.path)) {
            spec.image.path = rel;
        }
        let suspended = SuspendedSession {
            id: id.clone(),
            offer: live.offer,
            spec,
            policy: live.policy.clone(),
            requester: live.requester(),
            checkpoint: latest_checkpoint(&record, &cp.sha256),
            suspended_ms: now_ms(),
            record,
            app_key: live.app_key,
            routes: live.routes.clone(),
            time_limit_secs: live.time_limit_secs,
            reason,
        };
        checkpoints::save(&self.suspended, &suspended).map_err(|e| {
            HostFail::Host(HostError::Io(std::io::Error::new(
                e.kind(),
                format!(
                    "session {id} ended and its checkpoint {} is kept{}, but its record can't be written in {}: {e}",
                    cp.sha256,
                    kept.cid().map(|c| format!(" on IPFS as {c}")).unwrap_or_default(),
                    self.suspended.display()
                ),
            )))
        })?;
        Ok(suspended)
    }

    /// The sessions suspended here, oldest first.
    pub fn suspended_sessions(&self) -> Vec<SuspendedSession> {
        checkpoints::list(&self.suspended)
    }

    /// The sessions suspended here, or with `key` those that app key
    /// suspended.
    pub fn suspended_for(&self, key: Option<i64>) -> Vec<SuspendedSession> {
        self.suspended_sessions().into_iter().filter(|s| key.is_none() || s.app_key == key).collect()
    }

    /// Drops a suspended session's record, and returns it, or `None` when
    /// no session of that ID is suspended here. Its checkpoint stays on
    /// this host, and on IPFS if it went there.
    pub fn forget(&self, id: &SessionId) -> Result<Option<SuspendedSession>, HostFail> {
        self.forget_for(id, None)
    }

    /// Forgets a suspended session as [`HostOffer::forget`] does; with
    /// `key`, only one that app key suspended.
    pub fn forget_for(&self, id: &SessionId, key: Option<i64>) -> Result<Option<SuspendedSession>, HostFail> {
        let Some(s) = checkpoints::load(&self.suspended, id) else { return Ok(None) };
        if key.is_some() && s.app_key != key {
            return Ok(None);
        }
        checkpoints::remove(&self.suspended, id).map_err(|e| HostFail::Host(HostError::Io(e)))?;
        Ok(Some(s))
    }

    /// Ends every session, for the service's shutdown.
    pub async fn stop_all(&self, egress: Option<&EgressOffer>) {
        let ids: Vec<SessionId> = lock(&self.sessions).keys().cloned().collect();
        for id in ids {
            if let Err(e) = self.stop(&id, egress).await {
                log::warn!("session {id}: could not end it cleanly: {}", describe(&e));
            }
        }
    }
}

/// What the service does when a session's time limit runs out: it
/// suspends the session, so its workspace waits as a checkpoint, and says
/// why in the suspended record. Returns whether it did. A session that
/// ended already, or another that took its ID since, is left alone: its
/// deadline isn't `ends_ms`.
pub async fn suspend_at_time_limit(offers: &Offers, id: &SessionId, ends_ms: u64, limit_secs: u64) -> bool {
    let Some(host) = offers.host() else { return false };
    if host.ends_ms(id).await != Some(ends_ms) {
        return false;
    }
    let why = format!("its time limit of {} ran out", time_words(limit_secs));
    let (ipfs, egress) = (offers.ipfs(), offers.egress());
    if host.sleeps_at_time_limit(id).await {
        match host.sleep(id, egress.as_deref(), Some(why.clone())).await {
            Ok(v) => {
                let g = v.asleep.map(|a| a.info.generation).unwrap_or(0);
                log::info!("session {id} sleeps as generation {g}: {why}");
                return true;
            }
            Err(e) => log::warn!("session {id}: {why}, and its sleep failed, so it is suspended: {}", describe(&e)),
        }
    }
    match host.suspend_because(id, ipfs.as_deref(), egress.as_deref(), Some(why.clone())).await {
        Ok(s) => {
            log::info!("session {id} suspended: {why}; checkpoint {}", s.checkpoint.sha256);
            true
        }
        Err(e) => {
            log::warn!("session {id}: {why}, and its suspend failed: {}", describe(&e));
            false
        }
    }
}

/// How often the sleep watcher looks at the sessions.
pub const SLEEP_WATCH_EVERY: Duration = Duration::from_secs(30);

/// The share of its CPU limit, in hundredths, below which a session's use
/// counts as idle: 2.
pub const IDLE_CPU_PERCENT: u64 = 2;

/// Days a sleeping session is kept when its policy names none, and the
/// most it may name.
pub const KEEP_DAYS: u32 = 7;
pub const MAX_KEEP_DAYS: u32 = 30;

/// What the sleep watcher does to one session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SleepAction {
    Sleep(SessionId, String),
    Wake(SessionId, String),
    End(SessionId, String),
}

impl HostOffer {
    /// What the sleep watcher should do now: put to sleep the sessions
    /// whose policy's idle time has passed with no call on them, no
    /// connection through the proxy and next to no CPU time; one more,
    /// least recently called first, when `pressure` says this computer is
    /// short of memory; wake those whose policy's time has come; and end
    /// those asleep past their keep time. Only sessions whose start carried
    /// a sleep policy are put to sleep. A backend that can't tell a
    /// session's CPU time leaves it to its time limit and to calls.
    pub async fn sleep_actions(
        &self,
        egress: Option<&EgressOffer>,
        pressure: Option<&str>,
        now: u64,
    ) -> Vec<SleepAction> {
        let mut out = Vec::new();
        let all: Vec<_> = lock(&self.sessions).values().map(|(_, live)| live.clone()).collect();
        let mut candidates = Vec::new();
        for live in all {
            // An exec holds the read lock, a checkpoint or a suspend the
            // write lock: either way a call is in flight.
            let busy_call = live.try_write().is_err();
            let live = live.read().await;
            let Some(policy) = live.sleep.as_ref() else { continue };
            if live.session.state() != SessionState::Running {
                continue;
            }
            let id = live.session.id().clone();
            candidates.push((live.last_call(), id.clone()));
            let Some(idle_secs) = policy.idle_secs else { continue };
            let Some(cpu) = live.session.cpu_usage_us() else { continue };
            let activity = egress.map(|e| e.egress.connection_activity(live.session.net().guest_ip.into()));
            let mut w = lock(&live.idle);
            let quiet = match w.look {
                Some((then, cpu_then)) => {
                    let elapsed = now.saturating_sub(then);
                    let budget = u64::from(live.session.spec().limits.cpu_millis) * elapsed * IDLE_CPU_PERCENT / 100;
                    let connected = activity.is_some_and(|a| {
                        a.open > 0 || a.last.is_some_and(|t| t.elapsed().as_millis() as u64 <= elapsed)
                    });
                    !busy_call && live.last_call() <= then && !connected && cpu.saturating_sub(cpu_then) <= budget
                }
                None => false,
            };
            if !quiet {
                w.since_ms = now;
            }
            w.look = Some((now, cpu));
            let idle_for = now.saturating_sub(w.since_ms);
            if w.since_ms > 0 && idle_for >= idle_secs * 1000 {
                out.push(SleepAction::Sleep(id, format!("it was idle for {}", time_words(idle_secs))));
            }
        }
        if let Some(why) = pressure {
            candidates.sort();
            let chosen = |id: &SessionId| out.iter().any(|a| matches!(a, SleepAction::Sleep(i, _) if i == id));
            if let Some((_, id)) = candidates.into_iter().find(|(_, id)| !chosen(id)) {
                out.push(SleepAction::Sleep(id, format!("this computer ran short of memory: {why}")));
            }
        }
        for s in self.asleep_sessions() {
            let policy = s.sleep.clone().unwrap_or_default();
            let keep = u64::from(policy.keep_days.unwrap_or(KEEP_DAYS).min(MAX_KEEP_DAYS));
            if now.saturating_sub(s.info.slept_ms) >= keep * 24 * 3600 * 1000 {
                out.push(SleepAction::End(s.id, format!("it slept for {keep} days, as long as it is kept")));
            } else if policy.wake_at_ms.is_some_and(|at| at <= now && at > s.info.slept_ms) {
                out.push(SleepAction::Wake(s.id, "its policy's time to wake came".into()));
            }
        }
        out
    }
}

/// Why this computer is short of memory for its sessions, if it is: the
/// guard reports a validator under pressure, or Linux reports less than a
/// tenth of its memory available.
pub fn memory_pressure(offers: &Offers) -> Option<String> {
    if let Some(g) = offers.guard().filter(|g| g.backing_off) {
        return Some(g.reason.unwrap_or_else(|| "the validator on this computer is under pressure".into()));
    }
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let field = |name: &str| -> Option<u64> {
        info.lines().find_map(|l| l.strip_prefix(name)?.trim().trim_end_matches("kB").trim().parse().ok())
    };
    let (total, available) = (field("MemTotal:")?, field("MemAvailable:")?);
    (available * 10 < total)
        .then(|| format!("{} MiB of its {} MiB of memory are available", available / 1024, total / 1024))
}

/// Puts sessions to sleep, wakes them and ends them as their policies say,
/// every [`SLEEP_WATCH_EVERY`], for as long as the service runs.
pub fn watch_sleep(offers: Arc<Offers>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(SLEEP_WATCH_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let Some(host) = offers.host() else { continue };
            let egress = offers.egress();
            let pressure = memory_pressure(&offers);
            for action in host.sleep_actions(egress.as_deref(), pressure.as_deref(), now_ms()).await {
                match action {
                    SleepAction::Sleep(id, why) => match host.sleep(&id, egress.as_deref(), Some(why.clone())).await {
                        Ok(v) => {
                            let g = v.asleep.map(|a| a.info.generation).unwrap_or(0);
                            log::info!("session {id} sleeps as generation {g}: {why}");
                        }
                        Err(e) => log::warn!("session {id}: {why}, and its sleep failed: {}", describe(&e)),
                    },
                    SleepAction::Wake(id, why) => match host.wake(&id, None, egress.as_deref(), None).await {
                        Ok(view) => {
                            log::info!("session {id} woke: {why}");
                            if let (Some(ends), Some(secs)) = (view.ends_ms, view.time_limit_secs) {
                                crate::offer_routes::watch_time_limit(offers.clone(), id.clone(), ends, secs);
                            }
                        }
                        Err(e) => log::warn!("session {id}: {why}, and its wake failed: {}", describe(&e)),
                    },
                    SleepAction::End(id, why) => match host.stop(&id, egress.as_deref()).await {
                        Ok(_) => log::info!("session {id} ended asleep: {why}"),
                        Err(e) => log::warn!("session {id}: {why}, and it didn't end: {}", describe(&e)),
                    },
                }
            }
        }
    })
}

/// A time limit in words: "90 minutes", "1 minute", "2 hours".
pub fn time_words(secs: u64) -> String {
    let plural = |n: u64, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
    match secs {
        s if s % 3600 == 0 => plural(s / 3600, "hour"),
        s if s % 60 == 0 => plural(s / 60, "minute"),
        s => plural(s, "second"),
    }
}

/// An image's path inside the images folder, with '/' between its parts.
fn relative_image(images: &Path, path: &str) -> Option<String> {
    let root = std::fs::canonicalize(images).ok()?;
    let rel = Path::new(path).strip_prefix(&root).ok()?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The record of the latest checkpoint with this hash. Every caller has
/// just taken it, so it is there.
fn latest_checkpoint(record: &SessionRecord, sha256: &str) -> CheckpointRecord {
    record.checkpoints.iter().rev().find(|c| c.sha256 == sha256).cloned().unwrap_or_else(|| CheckpointRecord {
        sha256: sha256.to_string(),
        bytes: 0,
        time_ms: now_ms(),
        stored: ai_host::CheckpointStore::Local,
        cid: None,
        local_reason: None,
    })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn view(live: &Live) -> SessionView {
    let net = live.session.net().clone();
    SessionView {
        id: live.session.id().clone(),
        offer: live.offer,
        state: live.session.state(),
        proxy: net.proxy_url(None, None),
        net,
        egress_recorded: live.egress.is_some(),
        requester: live.requester(),
        record: live.session.record().clone(),
        policy: live.policy.clone(),
        routes: live.routes.clone(),
        time_limit_secs: live.time_limit_secs,
        ends_ms: live.ends_ms,
        app_key: live.app_key,
        sleep: live.sleep.clone(),
        asleep: None,
        last_wake: live.last_wake.clone(),
    }
}

/// A sleeping session as the API shows it, from its record.
fn asleep_view(s: &AsleepSession) -> SessionView {
    SessionView {
        id: s.id.clone(),
        offer: s.offer,
        state: SessionState::Asleep,
        proxy: s.net.proxy_url(None, None),
        net: s.net.clone(),
        egress_recorded: false,
        requester: None,
        record: s.record.clone(),
        policy: s.policy.clone(),
        routes: s.routes.clone(),
        time_limit_secs: s.time_limit_secs,
        ends_ms: None,
        app_key: s.app_key,
        sleep: s.sleep.clone(),
        asleep: Some(AsleepView { info: s.info.clone(), reason: s.reason.clone() }),
        last_wake: None,
    }
}

/// Who a session starts for, the key of its checkpoints, and the network
/// it may need.
struct Who {
    remote: Option<Remote>,
    checkpoint_key: [u8; 32],
    net: Option<Arc<Net>>,
    app_key: Option<i64>,
    /// The GPU granted for it.
    gpu: Option<ai_host::GpuGrant>,
    /// For a resume by whoever suspended the session, the name its records
    /// went under, so they go on after the same head.
    records: Option<ClientId>,
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Refuses a session ID that starts with `pt-`, which pytorch models'
/// engines keep for their own sessions, from an app key or another
/// computer. A suspended session can't take one either, so this refuses
/// its resume too.
/// The name this machine's proxy keeps a session's records under: the run's
/// own, from its record, or its ID for a record an earlier release wrote.
fn run_client(record: &SessionRecord, id: &SessionId) -> Result<ClientId, HostFail> {
    ClientId::new(record.egress_log.as_deref().unwrap_or(id.as_str())).map_err(|e| HostFail::Invalid(e.to_string()))
}

fn twin_taken(id: &SessionId, twin: &SessionId) -> HostFail {
    HostFail::Invalid(format!(
        "the ID {id} differs from session {twin}'s only in case, and on a Mac or Windows the two would share a \
         folder; leave id out and the service makes one"
    ))
}

fn refuse_reserved(req: &CreateSession) -> Result<(), HostFail> {
    match &req.id {
        Some(id) if id.as_str().starts_with(crate::pytorch::RESERVED_PREFIX) => Err(HostFail::Invalid(format!(
            "session IDs starting {} are kept for pytorch models' sessions; leave id out and the service makes one",
            crate::pytorch::RESERVED_PREFIX
        ))),
        _ => Ok(()),
    }
}

/// Writes the tar [`HostOffer::checkpoint_of_files`] keeps into `staging`,
/// named by its SHA-256. The folders each path needs come first, then the
/// files, all in sorted order.
fn write_files_tar(files: &[(String, PathBuf)], staging: &Path) -> std::io::Result<ai_host::Checkpoint> {
    use sha2::{Digest, Sha256};
    use std::io::Write;

    struct Hashing<W> {
        inner: W,
        hasher: Sha256,
        bytes: u64,
    }
    impl<W: Write> Write for Hashing<W> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let n = self.inner.write(buf)?;
            self.hasher.update(&buf[..n]);
            self.bytes += n as u64;
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }

    let bad = |why: String| std::io::Error::new(std::io::ErrorKind::InvalidInput, why);
    let mut paths: Vec<&(String, PathBuf)> = files.iter().collect();
    paths.sort_by(|a, b| a.0.cmp(&b.0));
    let mut folders = std::collections::BTreeSet::new();
    for (inside, _) in &paths {
        let parts: Vec<&str> = inside.split('/').collect();
        if parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
            return Err(bad(format!("{inside:?} is not a plain relative path")));
        }
        for i in 1..parts.len() {
            folders.insert(parts[..i].join("/"));
        }
    }
    std::fs::create_dir_all(staging)?;
    let tmp = staging.join(format!(".files-{}-{}.tar", std::process::id(), hex(&ai_store::random_bytes(6))));
    let result = (|| {
        let out =
            Hashing { inner: std::io::BufWriter::new(std::fs::File::create(&tmp)?), hasher: Sha256::new(), bytes: 0 };
        let mut builder = tar::Builder::new(out);
        let header = |kind: tar::EntryType, mode: u32, size: u64| {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(kind);
            h.set_mode(mode);
            h.set_size(size);
            h.set_uid(1000);
            h.set_gid(1000);
            h.set_mtime(0);
            h
        };
        for folder in &folders {
            let mut h = header(tar::EntryType::Directory, 0o755, 0);
            builder.append_data(&mut h, format!("{folder}/"), std::io::empty())?;
        }
        for (inside, host) in &paths {
            let file = std::fs::File::open(host)?;
            let size = file.metadata()?.len();
            let mut h = header(tar::EntryType::Regular, 0o644, size);
            builder.append_data(&mut h, inside, std::io::BufReader::new(file))?;
        }
        let mut out = builder.into_inner()?;
        out.flush()?;
        out.inner.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        Ok::<_, std::io::Error>((hex(&out.hasher.finalize()), out.bytes))
    })();
    let (sha256, bytes) = match result {
        Ok(x) => x,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    };
    let path = staging.join(format!("{sha256}.tar"));
    std::fs::rename(&tmp, &path)?;
    Ok(ai_host::Checkpoint { sha256, bytes, path })
}

/// A checkpoint of `adds` bytes refused by its requester's limit.
fn over_limit(remote: Option<&Remote>, adds: u64) -> HostFail {
    let (who, most) = remote.map(|r| (r.requester.as_str(), r.checkpoint_bytes_each)).unwrap_or(("you", 0));
    let this = if adds > 0 { format!("a checkpoint of {adds} bytes") } else { "another checkpoint".to_string() };
    HostFail::OverLimit(format!(
        "{this} would pass the {most} bytes of checkpoints this provider keeps for {who}; nothing was kept, and \
         the checkpoints already here stay"
    ))
}

pub fn describe(e: &HostFail) -> String {
    match e {
        HostFail::Invalid(m)
        | HostFail::Full(m)
        | HostFail::Unavailable(m)
        | HostFail::Suspended(m)
        | HostFail::Ipfs(m)
        | HostFail::OverLimit(m)
        | HostFail::Asleep(m)
        | HostFail::Woken(m)
        | HostFail::Pull(m) => m.clone(),
        HostFail::Host(e) => e.to_string(),
    }
}

fn name(offer: Offer) -> &'static str {
    match offer {
        Offer::Inference => "inference",
        Offer::Vm => "vm",
        Offer::Hosting => "hosting",
        Offer::Ipfs => "ipfs",
        Offer::InternetAccess => "internet_access",
    }
}

fn kind(k: SessionKind) -> &'static str {
    match k {
        SessionKind::Decision => "decision",
        SessionKind::Work => "work",
        SessionKind::Service => "service",
    }
}

/// The config table's name for an offer, as error messages say it.
pub fn config_name(offer: Offer) -> &'static str {
    name(offer)
}

/// The offer's name in the API's paths and answers.
pub fn api_name(offer: Offer) -> &'static str {
    match offer {
        Offer::InternetAccess => "internet-access",
        other => name(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_closes_before_a_session_can_reserve_a_slot() {
        let dir = std::env::temp_dir().join(format!("ai-session-admission-{}", hex(&ai_store::random_bytes(12))));
        let range = SessionRange::DEFAULT;
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("admission.lock");
        let file = std::fs::File::create(&path).unwrap();
        let activity = Arc::new(ai_engines::Activity::default());
        let host = HostOffer::new(BTreeMap::new(), dir.join("checkpoints"), range, range.proxy())
            .with_activity(activity.clone());
        assert!(host.check_admission().is_ok());
        file.try_lock().unwrap();
        activity.drain_for_update(&path, false);
        assert!(matches!(host.check_admission(), Err(HostFail::Full(_))));
        drop(file);
        assert!(host.check_admission().is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_reservation_alone_keeps_the_host_busy() {
        let dir = std::env::temp_dir().join(format!("ai-reservation-{}", hex(&ai_store::random_bytes(12))));
        let range = SessionRange::DEFAULT;
        let host = HostOffer::new(BTreeMap::new(), dir.join("checkpoints"), range, range.proxy());
        assert!(!host.has_active_sessions());
        for offer in [Offer::Vm, Offer::Hosting] {
            let id = SessionId::new("starting").unwrap();
            lock(&host.reserved).insert(id.clone(), offer);
            assert_eq!(host.sessions_of(offer), 0);
            assert!(host.has_active_sessions());
            lock(&host.reserved).remove(&id);
            assert!(!host.has_active_sessions());
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
