//! Starts, watches and stops what each offer needs: the engines through
//! inference.rs, Kubo through ai-storage, the sessions' network and
//! sandboxes through ai-host, and the recording proxy through ai-egress.
//!
//! Each offer starts and stops on its own: at the service's start, when the
//! page turns it on or off, and at shutdown. A start runs the same steps
//! every time, with the config's settings for that offer. One that fails
//! shows as failed, with the reason, in `GET /ai/v1/offers`, and the others
//! carry on. One lock covers every start and stop, so they run one at a
//! time.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ai_api::gpus::{GpuOffer, GpuRoom};
use ai_api::offers::{EgressOffer, HostBackend, HostOffer, IpfsOffer, OfferSwitch, SwitchFuture};
use ai_api::registry::{ServeAsk, ServeFuture, ServeRefused, ServeSwitch};
use ai_api::Offers;
use ai_egress::{Egress, EgressConfig};
use ai_host::helper::{Duplex, Hello, HelperClient};
use ai_host::{
    hostnet, privileged, Backend, EgressSink, FirecrackerBackend, FirecrackerConfig, GpuDevice, GvisorBackend,
    GvisorConfig, NvidiaHost, OpenVmmBackend, OpenVmmConfig, ProcessRunner, SessionNet, SessionRange, VzBackend,
    VzConfig,
};
use ai_storage::{Kubo, KuboSettings, KuboStatus, Pinner, Reachability};
use ai_types::{Offer, OfferState};
use tokio::net::TcpListener;
use tokio::sync::{watch, Mutex};
use tokio::task::{AbortHandle, JoinHandle};

use crate::choices::Choices;
use crate::fit::Fit;
use crate::inference::{self, Inference};
use crate::offer_config::{self, this_os, HostOffer as HostConfig, Isolation};
use ai_types::Os;

/// How long a stop waits for Kubo, and shutdown for a start still running.
const STOP_WAIT: Duration = Duration::from_secs(30);

/// The offers' runtime: what runs for each, and the person's choices.
pub struct OfferRuntime {
    inner: Arc<Inner>,
    boot: JoinHandle<()>,
}

struct Inner {
    /// Itself, for a task that starts an offer once the Linux guest is on
    /// disk.
    me: std::sync::Weak<Inner>,
    offers: Arc<Offers>,
    data: PathBuf,
    inference: Inference,
    parts: Mutex<Parts>,
    /// Which session holds each GPU, shared by the VM and hosting offers'
    /// gVisor backends.
    gpu_holds: ai_host::gvisor::GpuHolds,
}

/// What runs now. Held under one lock.
struct Parts {
    /// The config's offers, each on or off as it is now.
    cfg: offer_config::Offers,
    choices: Choices,
    inference: Option<inference::Running>,
    ipfs: Option<IpfsRun>,
    /// The sessions' network, while the VM or hosting offer runs.
    net: Option<Net>,
    egress: Option<EgressRun>,
    /// The tasks that start a session offer once the Linux guest has
    /// downloaded; stopped at shutdown.
    waiting: Vec<AbortHandle>,
}

struct IpfsRun {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

struct Net {
    /// What put it up, to take it down: the sandbox helper, or this
    /// process's own runner.
    by: NetBy,
    range: SessionRange,
    /// The task that watches the sandbox helper for a start of its own
    /// ([`watch_helper`]), while it runs the sessions.
    watch: Option<AbortHandle>,
}

enum NetBy {
    Runner(ProcessRunner),
    /// The helper, and what it said it runs.
    Helper(HelperClient, Hello),
    /// Nothing: on a Mac the VMs have no network device, so there is no
    /// network to put up, and each VM's connections to the proxy come
    /// over its vsock.
    Vsock,
}

struct EgressRun {
    egress: Egress,
    listen: SocketAddr,
    main: Listening,
    /// Where this machine's sessions reach the proxy, while their network
    /// is up, and the listener there. On a Mac there is none: the address
    /// is the one each VM's guest sends to, and the VM's vsock carries
    /// the connection.
    sessions: Option<(SocketAddr, Option<Listening>)>,
}

/// One listener of the proxy, and the task that watches it.
struct Listening {
    abort: AbortHandle,
    watcher: JoinHandle<()>,
}

impl Listening {
    /// Serves `listener` until stopped. Ending any other way is a failure.
    fn start(egress: &Egress, listener: TcpListener, offers: Arc<Offers>) -> Listening {
        let serving = egress.clone();
        let task = tokio::spawn(async move { serving.serve(listener).await });
        let abort = task.abort_handle();
        let watcher = tokio::spawn(async move {
            match task.await {
                Err(e) if e.is_cancelled() => {}
                other => failed(&offers, Offer::InternetAccess, format!("the proxy stopped: {other:?}")),
            }
        });
        Listening { abort, watcher }
    }

    /// Stops it, and returns once its port is free.
    async fn stop(self) {
        self.abort.abort();
        let _ = self.watcher.await;
    }
}

fn failed(offers: &Offers, offer: Offer, reason: impl Into<String>) {
    let reason = reason.into();
    log::error!("the {} offer failed: {reason}", ai_api::offers::config_name(offer));
    offers.set_state(offer, OfferState::Failed { reason });
}

impl OfferRuntime {
    /// Starts every offer that is on, by the person's choices in
    /// `offers.json` or else by the config, and returns at once; the
    /// offers' states follow in `offers`. From then on the API's switch
    /// turns each on and off.
    pub fn start(cfg: &offer_config::Offers, inference: Inference, data: &Path, offers: Arc<Offers>) -> OfferRuntime {
        let choices = Choices::load(data);
        offers.set_ipfs_defaults(ai_api::ipfs::IpfsDefaults {
            storage_gb: cfg.ipfs.storage_gb,
            announce: cfg.ipfs.announce,
            swarm_port: kubo_settings(&cfg.ipfs, data).swarm_port,
        });
        let mut cfg = cfg.clone();
        for offer in Offer::ALL {
            let on = choices.get(offer).unwrap_or_else(|| cfg.enabled(offer, inference.models()));
            cfg.set_enabled(offer, on);
            offers.set_state(offer, if on { OfferState::Starting { detail: None } } else { OfferState::Off });
        }
        if !cfg.enabled(Offer::Inference, 0) && inference.models() > 0 {
            log::info!("the inference offer is off; the {} models in [[serve]] are not started", inference.models());
        }
        let parts = Parts { cfg, choices, inference: None, ipfs: None, net: None, egress: None, waiting: Vec::new() };
        let inner = Arc::new_cyclic(|me| Inner {
            me: me.clone(),
            offers,
            data: data.to_path_buf(),
            inference,
            parts: Mutex::new(parts),
            gpu_holds: ai_host::gvisor::GpuHolds::default(),
        });
        let booting = inner.clone();
        let boot = tokio::spawn(async move {
            let mut parts = booting.parts.lock().await;
            // The sessions' network before the proxy, so the proxy listens
            // where sessions reach it from the start.
            for offer in [Offer::Inference, Offer::Ipfs, Offer::Vm, Offer::Hosting, Offer::InternetAccess] {
                if parts.cfg.enabled(offer, 0) {
                    booting.start_offer(&mut parts, offer).await;
                }
            }
            booting.offers.set_switch(Some(booting.clone()));
            if let Some(registry) = booting.offers.registry() {
                registry.set_serve_switch(Some(booting.clone()));
            }
        });
        OfferRuntime { inner, boot }
    }

    /// Stops every offer: ends the sessions, takes down their network,
    /// stops the proxy, Kubo and the engines. The choices stay as they are.
    pub async fn stop(self) {
        let abort = self.boot.abort_handle();
        if tokio::time::timeout(STOP_WAIT, self.boot).await.is_err() {
            // A setup still running when the service stops is cut short.
            abort.abort();
        }
        // After the start, which puts the switch in place when it ends. A
        // switch already under way finishes before the lock below is free.
        self.inner.offers.set_switch(None);
        if let Some(registry) = self.inner.offers.registry() {
            registry.set_serve_switch(None);
        }
        let inner = &self.inner;
        let mut parts = inner.parts.lock().await;
        for waiting in parts.waiting.drain(..) {
            waiting.abort();
        }
        for offer in [Offer::Vm, Offer::Hosting, Offer::InternetAccess, Offer::Ipfs, Offer::Inference] {
            inner.stop_offer(&mut parts, offer).await;
        }
    }
}

impl OfferSwitch for Inner {
    fn set(&self, offer: Offer, on: bool) -> SwitchFuture<'_> {
        Box::pin(self.switch(offer, on))
    }
}

impl ServeSwitch for Inner {
    fn serve(&self, name: &str, ask: ServeAsk) -> ServeFuture<'_> {
        let name = name.to_string();
        Box::pin(async move { self.serve_model(&name, ask).await })
    }
}

impl Inner {
    async fn switch(&self, offer: Offer, on: bool) -> Result<(), String> {
        let mut parts = self.parts.lock().await;
        // Kept first: a choice that can't be kept changes nothing.
        parts.choices.set(offer, on)?;
        parts.cfg.set_enabled(offer, on);
        log::info!("the {} offer was turned {}", ai_api::offers::config_name(offer), if on { "on" } else { "off" });
        if on {
            self.start_offer(&mut parts, offer).await;
        } else {
            self.stop_offer(&mut parts, offer).await;
        }
        Ok(())
    }

    /// Serves a registry model, or stops, and keeps the choice in
    /// `served.json`. With inference off or failed, serving one turns
    /// inference on, as its switch in the page would.
    ///
    /// A model that doesn't fit this computer's memory beside the models
    /// started is refused, and nothing changes, unless the ask forces it;
    /// then `start-anyway.json` keeps that too. Stopping a model starts the
    /// models held for want of memory that fit now.
    async fn serve_model(&self, name: &str, ask: ServeAsk) -> Result<(), ServeRefused> {
        let mut parts = self.parts.lock().await;
        if let Some(why) = self.inference.refuse_change(name) {
            // The config serves it; starting one the fit check held is
            // all the page may do.
            let held = self.offers.not_started(name).is_some();
            if !(ask.on && held) || self.inference.in_catalog(name) {
                return Err(ServeRefused::Other(why));
            }
        }
        let config = self.inference.refuse_change(name).is_some();
        if !ask.on {
            self.inference.choose(name, false)?;
            log::info!("{name}: no longer served, as the owner asked; kept in served.json");
            if let Some(running) = parts.inference.as_mut() {
                self.inference.stop_one(running, name).await;
                self.inference.start_held(running);
            }
            return Ok(());
        }
        if !ask.force {
            if let Err(too_big) = self.inference.fits(name, ask.bytes).await {
                let why = too_big.words();
                log::info!("{name}: not served: {why}; serving it with force starts it anyway");
                return Err(ServeRefused::DoesNotFit(why));
            }
        }
        // Starting the whole offer registers catalog models before a
        // registry job can wait for the updater. Leave the choices alone.
        if parts.inference.is_none() && self.inference.engines.activity().draining() {
            return Err(ServeRefused::Other("6529 AI is updating. Try again in a moment.".into()));
        }
        if ask.force {
            self.inference.choose_anyway(name)?;
        }
        if !config {
            self.inference.choose(name, true)?;
        }
        log::info!(
            "{name}: served{}, as the owner asked; kept in {}",
            if ask.force { " even if it doesn't fit" } else { "" },
            match (config, ask.force) {
                (true, _) => "start-anyway.json",
                (false, true) => "served.json and start-anyway.json",
                (false, false) => "served.json",
            }
        );
        match parts.inference.as_mut() {
            Some(running) => self.inference.start_one(running, name),
            None => {
                parts.choices.set(Offer::Inference, true)?;
                parts.cfg.set_enabled(Offer::Inference, true);
                self.start_offer(&mut parts, Offer::Inference).await;
                if let OfferState::Failed { reason } = self.offers.state(Offer::Inference) {
                    return Err(ServeRefused::Other(reason));
                }
            }
        }
        Ok(())
    }

    /// Starts `offer`, unless it runs or starts already. One that failed
    /// is cleared away first and started again.
    async fn start_offer(&self, parts: &mut Parts, offer: Offer) {
        match self.offers.state(offer) {
            OfferState::Running { .. } => return,
            OfferState::Starting { .. } if self.started(parts, offer) => return,
            OfferState::Failed { .. } => self.stop_parts(parts, offer).await,
            _ => {}
        }
        self.offers.set_state(offer, OfferState::Starting { detail: None });
        match offer {
            Offer::Inference => match self.inference.start() {
                Ok(running) => {
                    parts.inference = Some(running);
                    self.offers.set_state(offer, OfferState::Running { detail: None });
                }
                Err(why) => failed(&self.offers, offer, why),
            },
            Offer::Ipfs => self.start_ipfs(parts),
            Offer::Vm | Offer::Hosting => self.start_host(parts, offer).await,
            Offer::InternetAccess => self.start_egress(parts).await,
        }
    }

    /// Whether `offer`'s start has begun, so a second start would repeat it.
    fn started(&self, parts: &Parts, offer: Offer) -> bool {
        match offer {
            Offer::Inference => parts.inference.is_some(),
            Offer::Ipfs => parts.ipfs.is_some(),
            Offer::Vm | Offer::Hosting => self.offers.host().is_some_and(|h| h.offers().contains(&offer)),
            Offer::InternetAccess => parts.egress.is_some(),
        }
    }

    /// Stops `offer` and shows it off.
    async fn stop_offer(&self, parts: &mut Parts, offer: Offer) {
        if self.offers.state(offer) == OfferState::Off && !self.started(parts, offer) {
            return;
        }
        self.offers.set_state(offer, OfferState::Stopping { detail: None });
        self.stop_parts(parts, offer).await;
        self.offers.set_state(offer, OfferState::Off);
        log::info!("the {} offer stopped", ai_api::offers::config_name(offer));
    }

    async fn stop_parts(&self, parts: &mut Parts, offer: Offer) {
        match offer {
            Offer::Inference => {
                if let Some(running) = parts.inference.take() {
                    self.inference.stop(running).await;
                }
            }
            Offer::Ipfs => self.stop_ipfs(parts).await,
            Offer::Vm | Offer::Hosting => self.stop_host(parts, offer).await,
            Offer::InternetAccess => self.stop_egress(parts).await,
        }
    }

    // IPFS.

    /// Starts Kubo with the config's settings and, over them, what the page
    /// set in `ipfs.json`, read again at each start.
    fn start_ipfs(&self, parts: &mut Parts) {
        let choice = match ai_api::ipfs::load_choice(&self.data) {
            Ok(c) => c,
            Err(e) => {
                log::error!("{e}; IPFS starts with the config's settings until the page sets them again");
                ai_api::ipfs::IpfsChoice::default()
            }
        };
        let cfg = with_choice(&parts.cfg.ipfs, &choice);
        if let Err(why) = cfg.check_on() {
            return failed(&self.offers, Offer::Ipfs, why);
        }
        if let Some(registry) = self.offers.registry() {
            registry.set_unshared(choice.unshared);
        }
        let (stop, stop_rx) = watch::channel(false);
        let task = tokio::spawn(run_ipfs(cfg, self.data.clone(), self.offers.clone(), stop_rx));
        parts.ipfs = Some(IpfsRun { stop, task });
    }

    /// Stops Kubo. Its repository and the pin list stay on disk for the
    /// next start.
    async fn stop_ipfs(&self, parts: &mut Parts) {
        if let Some(run) = parts.ipfs.take() {
            run.stop.send_replace(true);
            let abort = run.task.abort_handle();
            if tokio::time::timeout(STOP_WAIT, run.task).await.is_err() {
                log::warn!("Kubo did not stop in {} s", STOP_WAIT.as_secs());
                abort.abort();
            }
        }
        self.offers.set_ipfs(None);
        self.offers.abort_ipfs_tasks();
    }

    // The VM and hosting offers.

    async fn start_host(&self, parts: &mut Parts, offer: Offer) {
        let name = ai_api::offers::config_name(offer);
        let c = host_config(&parts.cfg, offer).clone();
        if let Err(why) = c.check_on(name, this_os()) {
            return failed(&self.offers, offer, why);
        }
        // The Linux guest first, where sessions boot 6529's: the offer waits
        // while it downloads, and a task starts it after.
        let guest = if needs_guest(&c) {
            match self.guest_now(parts, offer) {
                GuestNow::Ready(files) => Some(files),
                GuestNow::Waiting => return,
                GuestNow::Refused(why) => return failed(&self.offers, offer, why),
            }
        } else {
            None
        };
        let kernel = c.kernel.clone().or_else(|| guest.as_ref().map(|g| g.kernel.clone()));
        if let Some(why) = missing(&c, kernel.as_deref()) {
            return failed(&self.offers, offer, why);
        }
        if let Some(files) = &guest {
            if let Err(why) = guest_image(files, &c.images_dir(&self.data)) {
                return failed(&self.offers, offer, why);
            }
        }
        if parts.net.is_none() {
            if let Err(why) = self.net_up(parts, &c).await {
                return failed(&self.offers, offer, why);
            }
        }
        let (Some(net), Some(host)) = (&parts.net, self.offers.host()) else {
            return failed(&self.offers, offer, "the sessions' network is down");
        };
        let gpu: Option<GpuOffer>;
        let notes: Vec<String>;
        let hosted = match &net.by {
            NetBy::Helper(client, hello) => {
                // The helper runs its own config's offers, with its own
                // images and bounds.
                let Some(bounds) = hello.offers.iter().find(|b| b.offer == offer) else {
                    return failed(
                        &self.offers,
                        offer,
                        format!(
                            "the sandbox helper's config runs no {name} offer; give [offers.{name}] a backend in the \
                             config it reads, and restart it: sudo systemctl restart 6529-ai-sandbox"
                        ),
                    );
                };
                gpu = match (c.gpu.on(), &bounds.gpu) {
                    (false, _) => None,
                    (true, Some(b)) => Some(GpuOffer {
                        local: c.gpu.local,
                        network: c.gpu.network,
                        driver: b.driver.clone(),
                        devices: b.devices.clone(),
                    }),
                    (true, None) => {
                        let why = bounds.gpu_error.as_deref().map(|e| format!(": {e}")).unwrap_or_default();
                        return failed(
                            &self.offers,
                            offer,
                            format!(
                                "offers.{name}.gpu: the sandbox helper gives sessions no GPU{why}. It reads the gpu \
                                 table from its own config at its start: sudo systemctl restart 6529-ai-sandbox"
                            ),
                        );
                    }
                };
                if let Some(why) = &bounds.refused {
                    return failed(&self.offers, offer, format!("the sandbox helper runs no session: {why}"));
                }
                notes = bounds.notes.clone();
                HostBackend {
                    backend: Arc::new(
                        client.backend(offer, &bounds.backend).refusing_network(bounds.network_refused.clone()),
                    ),
                    max: min_limits(&c.session.limits(), &bounds.max),
                    images: bounds.images.clone(),
                    max_sessions: c.max_sessions.min(bounds.max_sessions),
                    helper: Some(client.clone()),
                }
            }
            NetBy::Runner(_) | NetBy::Vsock => {
                let dirs = [c.images_dir(&self.data), c.workspaces_dir(&self.data)];
                if let Some(e) =
                    dirs.iter().find_map(|d| std::fs::create_dir_all(d).err().map(|e| format!("{}: {e}", d.display())))
                {
                    return failed(&self.offers, offer, format!("cannot make a folder: {e}"));
                }
                let runner = ProcessRunner { privileged_prefix: c.privileged_prefix.clone() };
                let nvidia = match gpu_host(&c, name, &runner, &self.inference.placed_gpus()).await {
                    Ok(found) => found,
                    Err(why) => return failed(&self.offers, offer, why),
                };
                gpu = nvidia.as_ref().map(|(host, devices)| GpuOffer {
                    local: c.gpu.local,
                    network: c.gpu.network,
                    driver: host.driver.clone(),
                    devices: devices.clone(),
                });
                let backend = backend(
                    &c,
                    kernel,
                    &self.data,
                    runner,
                    self.offers.clone(),
                    nvidia.map(|(h, _)| h),
                    self.gpu_holds.clone(),
                );
                notes = match backend.readiness() {
                    Ok(notes) => notes,
                    Err(why) => return failed(&self.offers, offer, why),
                };
                HostBackend {
                    backend,
                    max: c.session.limits(),
                    images: c.images_dir(&self.data),
                    max_sessions: c.max_sessions,
                    helper: None,
                }
            }
        };
        host.add_backend(offer, hosted);
        host.gpus().set_offer(offer, gpu.clone());
        let mut detail = running_detail(&c, net.range, host.proxy());
        for note in notes {
            detail.push_str(". ");
            detail.push_str(&note);
        }
        if let Some(g) = &gpu {
            detail.push_str(&format!("; sessions may have {}", gpu_words(g)));
        }
        self.offers.set_state(offer, OfferState::Running { detail: Some(detail) });
    }

    /// Where the Linux guest stands for `offer`'s start: on disk, or
    /// downloading now, with a task that starts the offer once it is, or
    /// refused, with the reason. The download needs the person's agreement
    /// first, given once on the page or with `POST /ai/v1/guest`.
    fn guest_now(&self, parts: &mut Parts, offer: Offer) -> GuestNow {
        let Some(guest) = self.offers.guest() else {
            return GuestNow::Refused(
                "this build of 6529 AI has no Linux guest pinned for this processor, so its sessions can't start"
                    .into(),
            );
        };
        if let Some(files) = guest.ready() {
            return GuestNow::Ready(files);
        }
        if !guest.accepted() {
            return GuestNow::Refused(guest.not_accepted_words());
        }
        let Some(me) = self.me.upgrade() else { return GuestNow::Refused("the service is stopping".into()) };
        guest.begin();
        self.offers.set_state(offer, OfferState::Starting { detail: Some(guest.progress_words()) });
        parts.waiting.retain(|w| !w.is_finished());
        let ipfs_on = parts.cfg.enabled(Offer::Ipfs, 0);
        parts.waiting.push(tokio::spawn(start_after_guest(me, guest, offer, ipfs_on)).abort_handle());
        GuestNow::Waiting
    }

    /// Puts up the sessions' network, the proxy's address on the machine
    /// and the firewall, for both offers.
    async fn net_up(&self, parts: &mut Parts, c: &HostConfig) -> Result<(), String> {
        let range = session_range(&parts.cfg).await?;
        let runner = ProcessRunner { privileged_prefix: c.privileged_prefix.clone() };
        let host_dir = self.data.join("host");
        let checkpoints = host_dir.join("checkpoints");
        for d in [&host_dir, &checkpoints] {
            std::fs::create_dir_all(d).map_err(|e| format!("cannot make a folder: {}: {e}", d.display()))?;
        }
        let key_file = ai_api::checkpoint_cipher::owner_key_path(&self.data);
        let owner_key = ai_api::checkpoint_cipher::owner_key(&key_file).map_err(|e| {
            format!("the key this computer's own checkpoints are encrypted under, {}: {e}", key_file.display())
        })?;
        // Settled now for as long as the network is up: the firewall lets
        // sessions reach this one address. A Mac's and Windows' VMs send to
        // the range's own, which only their vsock carries.
        let proxy = if vsock_vms(this_os()) { range.proxy() } else { parts.cfg.session_proxy_in(range) };
        let by = match c.helper_socket() {
            _ if vsock_vms(this_os()) => {
                log::info!(
                    "sessions run in VMs with no network device; each VM's only way out is its vsock to the proxy, \
                     which knows its sessions by their addresses in {range}"
                );
                NetBy::Vsock
            }
            Some(socket) => {
                let client = HelperClient::socket(socket);
                let hello = client.hello().await.map_err(|e| format!("the sandbox helper doesn't answer: {e}"))?;
                client
                    .net_up(range, proxy)
                    .await
                    .map_err(|e| format!("the sandbox helper can't set up the sessions' network: {e}"))?;
                log::info!(
                    "the sandbox helper {} runs the sessions; their network is up in {range}, and their only way \
                     out is {proxy}",
                    hello.version
                );
                NetBy::Helper(client, hello)
            }
            None => {
                let ruleset = host_dir.join("ai6529.nft").to_string_lossy().into_owned();
                if let Err(e) = ai_host::runner::execute(&runner, &privileged::host_up(proxy, &ruleset)).await {
                    // Whatever part was made comes down again.
                    let _ = ai_host::runner::execute(&runner, &privileged::host_down()).await;
                    return Err(format!("cannot set up the sessions' network: {e}"));
                }
                log::info!("sessions' network up in {range}: their only way out is {proxy}");
                NetBy::Runner(runner)
            }
        };
        let host = HostOffer::new(BTreeMap::new(), checkpoints, range, proxy)
            .with_activity(self.inference.engines.activity())
            .with_owner_key(owner_key)
            .with_gpu_room(Arc::new(FitHolds(self.inference.fit())));
        self.offers.set_host(Some(Arc::new(host)));
        let watch = match &by {
            NetBy::Helper(client, hello) => Some(
                tokio::spawn(watch_helper(self.me.clone(), client.clone(), range, proxy, hello.instance.clone()))
                    .abort_handle(),
            ),
            _ => None,
        };
        parts.net = Some(Net { by, range, watch });
        self.listen_for_sessions(parts).await;
        Ok(())
    }

    /// Ends `offer`'s sessions and stops it taking more. With neither host
    /// offer left, takes the sessions' network down.
    async fn stop_host(&self, parts: &mut Parts, offer: Offer) {
        let Some(host) = self.offers.host() else { return };
        let egress = self.offers.egress();
        let ended = host.remove_backend(offer, egress.as_deref()).await;
        if ended > 0 {
            log::info!("the {} offer ended {ended} sessions", ai_api::offers::config_name(offer));
        }
        if host.offers().is_empty() {
            self.net_down(parts).await;
        }
    }

    async fn net_down(&self, parts: &mut Parts) {
        self.stop_listening_for_sessions(parts).await;
        if let Some(host) = self.offers.host() {
            let egress = self.offers.egress();
            host.stop_all(egress.as_deref()).await;
        }
        self.offers.set_host(None);
        if let Some(net) = parts.net.take() {
            if let Some(watch) = &net.watch {
                watch.abort();
            }
            let down = match &net.by {
                NetBy::Runner(runner) => {
                    ai_host::runner::execute(runner, &privileged::host_down()).await.map_err(|e| e.to_string())
                }
                NetBy::Helper(client, _) => client.net_down().await.map_err(|e| format!("the sandbox helper: {e}")),
                NetBy::Vsock => Ok(()),
            };
            match down {
                Ok(_) => log::info!("sessions' network in {} down", net.range),
                Err(e) => log::warn!("taking down the sessions' network: {e}"),
            }
        }
    }

    // Internet access.

    async fn start_egress(&self, parts: &mut Parts) {
        let fail = |why: String| failed(&self.offers, Offer::InternetAccess, why);
        // VMs whose vsock carries their traffic needn't reach the proxy's
        // address.
        let range = parts.net.as_ref().filter(|n| !matches!(n.by, NetBy::Vsock)).map(|n| n.range);
        if let Err(why) = parts.cfg.internet_access.check_listen(range) {
            return fail(why);
        }
        let listen = parts.cfg.proxy_listen();
        let mut config = EgressConfig::new(self.data.join("host").join("egress"));
        config.provider = parts.cfg.internet_access.policy.clone();
        // Away from the records, so a copy of them for an audit holds no
        // secret.
        config.routes_file = Some(routes_file(&self.data));
        let egress = match Egress::new(config) {
            Ok(e) => e,
            Err(e) => return fail(format!("the proxy cannot start: {e}")),
        };
        let listener = match TcpListener::bind(listen).await {
            Ok(l) => l,
            Err(e) => return fail(format!("cannot listen on {listen}: {e}")),
        };
        let main = Listening::start(&egress, listener, self.offers.clone());
        parts.egress = Some(EgressRun { egress, listen, main, sessions: None });
        self.listen_for_sessions(parts).await;
        // Sessions that started while internet access was off get it now,
        // under the lists they have.
        if let (Some(host), Some(e)) = (self.offers.host(), self.offers.egress()) {
            host.register_all(&e).await;
        }
        log::info!("internet access: the recording proxy listens on {listen}");
    }

    /// While both the proxy and the sessions' network run, the proxy also
    /// listens where sessions reach it, unless the config names `listen`.
    /// Then shows the offer as it stands.
    async fn listen_for_sessions(&self, parts: &mut Parts) {
        let vsock = parts.net.as_ref().is_some_and(|n| matches!(n.by, NetBy::Vsock));
        let wanted = match &parts.net {
            Some(n) if vsock => Some(n.range.proxy()),
            Some(n) => parts.cfg.sessions_listen(n.range),
            None => None,
        };
        let Some(run) = parts.egress.as_mut() else { return };
        if let (Some(addr), None, true) = (wanted, &run.sessions, vsock) {
            run.sessions = Some((SocketAddr::V4(addr), None));
        }
        if let (Some(addr), None) = (wanted, &run.sessions) {
            let addr = SocketAddr::V4(addr);
            match TcpListener::bind(addr).await {
                Ok(l) => run.sessions = Some((addr, Some(Listening::start(&run.egress, l, self.offers.clone())))),
                Err(e) => {
                    self.publish_egress(run);
                    return failed(
                        &self.offers,
                        Offer::InternetAccess,
                        format!(
                            "the proxy listens on {}, but cannot listen on {addr}, where sessions reach it: {e}",
                            run.listen
                        ),
                    );
                }
            }
        }
        self.publish_egress(run);
    }

    async fn stop_listening_for_sessions(&self, parts: &mut Parts) {
        let Some(run) = parts.egress.as_mut() else { return };
        if let Some((_, listening)) = run.sessions.take() {
            if let Some(l) = listening {
                l.stop().await;
            }
            self.publish_egress(run);
        }
    }

    fn publish_egress(&self, run: &EgressRun) {
        let sessions_listen = run.sessions.as_ref().map(|(a, _)| *a);
        let detail = match &run.sessions {
            Some((s, Some(_))) => format!("the recording proxy listens on {}, and on {s} for sessions", run.listen),
            Some((s, None)) => {
                format!(
                    "the recording proxy listens on {}, and takes sessions' traffic for {s} over each VM's vsock",
                    run.listen
                )
            }
            None => format!("the recording proxy listens on {}", run.listen),
        };
        self.offers.set_egress(Some(Arc::new(EgressOffer {
            egress: run.egress.clone(),
            listen: run.listen,
            sessions_listen,
        })));
        self.offers.set_state(Offer::InternetAccess, OfferState::Running { detail: Some(detail) });
    }

    /// Stops the proxy and ends every session's access to it. Their
    /// records stay on disk.
    async fn stop_egress(&self, parts: &mut Parts) {
        let Some(run) = parts.egress.take() else { return };
        self.offers.set_egress(None);
        if let Some((_, Some(listening))) = run.sessions {
            listening.stop().await;
        }
        run.main.stop().await;
        let ended = run.egress.unregister_all();
        if ended > 0 {
            log::info!("internet access ended for {ended} sessions");
        }
    }
}

/// The credential routes and their secrets, in the data folder.
fn routes_file(data: &Path) -> PathBuf {
    data.join("secrets").join("egress-routes.json")
}

// IPFS.

/// The config's IPFS settings with the page's over them. Announcing
/// turned off on the page drops the addresses the config names to
/// announce.
fn with_choice(cfg: &offer_config::IpfsOffer, choice: &ai_api::ipfs::IpfsChoice) -> offer_config::IpfsOffer {
    let mut cfg = cfg.clone();
    if let Some(gb) = choice.storage_gb {
        cfg.storage_gb = gb;
    }
    if let Some(on) = choice.announce {
        cfg.announce = on;
        if !on {
            cfg.announce_addrs.clear();
        }
    }
    cfg
}

fn kubo_settings(cfg: &offer_config::IpfsOffer, data: &Path) -> KuboSettings {
    let mut s = KuboSettings::new(data, storage_bytes(cfg));
    s.binary = cfg.kubo.clone();
    if let Some(p) = cfg.api_port {
        s.api_port = p;
    }
    if let Some(p) = cfg.gateway_port {
        s.gateway_port = p;
    }
    if let Some(p) = cfg.swarm_port {
        s.swarm_port = p;
    }
    s.filestore = cfg.filestore;
    s.reachability = if cfg.announce {
        Reachability::Public { announce: cfg.announce_addrs.clone() }
    } else {
        Reachability::BehindRouter
    };
    s
}

fn storage_bytes(cfg: &offer_config::IpfsOffer) -> u64 {
    (cfg.storage_gb * 1e9) as u64
}

async fn run_ipfs(cfg: offer_config::IpfsOffer, data: PathBuf, offers: Arc<Offers>, stop: watch::Receiver<bool>) {
    let settings = kubo_settings(&cfg, &data);
    let gateway = settings.gateway_addr();
    let swarm_port = settings.swarm_port;
    let kubo = match Kubo::prepare_managed(settings, &data).await {
        Ok(k) => k,
        Err(e) => return failed(&offers, Offer::Ipfs, e.to_string()),
    };
    // What the provider document gives, so other providers' Kubo can dial
    // this one: the addresses Kubo announces, or else the network's hosts.
    let peer = ai_net::IpfsPeer {
        peer: kubo.peer_id().to_string(),
        port: swarm_port,
        announce: if cfg.announce { cfg.announce_addrs.clone() } else { Vec::new() },
    };
    let version = kubo.version();
    let client = kubo.client().clone().with_offer_stop(stop.clone());
    let serving = kubo.serving();
    let list = data.join("db").join("pins.json");
    let pinner = match std::fs::create_dir_all(data.join("db"))
        .and_then(|()| Pinner::open(client.clone(), storage_bytes(&cfg), Some(list.clone())))
    {
        Ok(p) => p,
        Err(e) => return failed(&offers, Offer::Ipfs, format!("cannot read the pin list {}: {e}", list.display())),
    };
    let ipfs = Arc::new(IpfsOffer {
        client,
        pinner,
        serving,
        announce: cfg.announce,
        peer: Some(peer),
        filestore: cfg.filestore,
    });
    offers.set_ipfs(Some(ipfs.clone()));
    let (status_tx, mut status) = watch::channel(KuboStatus::Stopped);
    let mut stopping = stop.clone();
    let inventory = ipfs.clone();
    let supervisor = tokio::spawn(kubo.supervise_checked(stop, status_tx, move || {
        inventory.pinner.check_saved_list().map_err(|e| ai_storage::KuboError::Config(e.to_string()))
    }));
    let announcing = if cfg.announce { "announcing pins" } else { "announcing nothing" };
    // Each time Kubo starts, clean up interrupted work and share the
    // registry models on disk. The task ends with this run of Kubo.
    let mut sharing: Option<JoinHandle<()>> = None;
    // The offer's state follows the node's until the supervisor ends.
    loop {
        let stop_now = *stopping.borrow_and_update();
        let state = match status.borrow_and_update().clone() {
            _ if stop_now => OfferState::Stopping { detail: Some("Kubo is stopping".into()) },
            KuboStatus::Stopped | KuboStatus::Starting => {
                OfferState::Starting { detail: Some("Kubo is starting".into()) }
            }
            KuboStatus::Running { peer_id } => {
                log::info!(
                    "Kubo {version} runs as {peer_id}; gateway on {gateway}, peers on port {swarm_port}, {announcing}"
                );
                if sharing.is_none() {
                    let registry = offers.registry();
                    let ipfs = ipfs.clone();
                    sharing = Some(tokio::spawn(async move { ipfs.start_sharing(registry.as_deref()).await }));
                }
                OfferState::Running {
                    detail: Some(format!(
                        "Kubo {version}, peer {peer_id}, gateway {gateway}, peers on port {swarm_port}, {announcing}"
                    )),
                }
            }
            KuboStatus::Restarting { attempt, after_ms, reason } => {
                // Run startup cleanup again once the new Kubo answers.
                if let Some(task) = sharing.take() {
                    task.abort();
                }
                offers.abort_ipfs_tasks();
                log::warn!("Kubo: {reason}; restarting in {} s", after_ms / 1000);
                OfferState::Failed {
                    reason: format!("{reason}; restarting in {} s (attempt {attempt})", after_ms.div_ceil(1000)),
                }
            }
        };
        if stop_now {
            if let Some(task) = sharing.take() {
                task.abort();
            }
            offers.abort_ipfs_tasks();
        }
        offers.set_state(Offer::Ipfs, state);
        // A stop wakes the loop too, so the adding task ends before Kubo.
        let stop_asked = async {
            if stopping.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            changed = status.changed() => if changed.is_err() { break },
            _ = stop_asked => {}
        }
    }
    if let Some(task) = sharing {
        task.abort();
    }
    match supervisor.await {
        Ok(Ok(())) => log::info!("Kubo stopped; this computer serves nothing over IPFS"),
        Ok(Err(e)) => log::warn!("Kubo stopped: {e}"),
        Err(e) => log::warn!("Kubo's supervisor ended: {e}"),
    }
    offers.set_ipfs(None);
    // A task kept while the offer stopped goes too.
    offers.abort_ipfs_tasks();
}

// The sessions' sandboxes.

/// Where the Linux guest stands for a session offer's start.
enum GuestNow {
    Ready(ai_api::guest::GuestFiles),
    /// It downloads; a task starts the offer after.
    Waiting,
    Refused(String),
}

/// Fetches the Linux guest, showing its progress in `offer`'s state, then
/// starts `offer`, unless it was turned off or started meanwhile. A fetch
/// that fails fails the offer, with the reason and what to do. With the
/// IPFS offer on (`ipfs_on`), it waits up to 30 seconds for Kubo's client,
/// which the IPFS offer's own start hands out, so that at the service's
/// start the guest comes through Kubo as it would later.
async fn start_after_guest(inner: Arc<Inner>, guest: Arc<ai_api::guest::Guest>, offer: Offer, ipfs_on: bool) {
    let registry = inner.offers.registry();
    let mut ipfs = inner.offers.ipfs();
    for _ in 0..30 {
        if ipfs.is_some() || !ipfs_on {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        ipfs = inner.offers.ipfs();
    }
    let fetch = guest.ensure(registry.as_deref(), ipfs);
    tokio::pin!(fetch);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let result = loop {
        tokio::select! {
            done = &mut fetch => break done,
            _ = tick.tick() => {
                inner.offers.set_state_if(
                    offer,
                    OfferState::Starting { detail: Some(guest.progress_words()) },
                    |s| matches!(s, OfferState::Starting { .. }),
                );
            }
        }
    };
    let mut parts = inner.parts.lock().await;
    if !parts.cfg.enabled(offer, 0) || !matches!(inner.offers.state(offer), OfferState::Starting { .. }) {
        return;
    }
    match result {
        Ok(_) => inner.start_offer(&mut parts, offer).await,
        Err(why) => failed(&inner.offers, offer, why),
    }
}

/// Whether `cfg`'s sessions boot the Linux guest 6529 publishes: on a Mac
/// and on Windows, and with Firecracker on x86_64 Linux, each when the
/// config names no kernel of its own. With the sandbox helper, the
/// helper's own config names Firecracker's kernel.
fn needs_guest(cfg: &HostConfig) -> bool {
    cfg.kernel.is_none()
        && match cfg.backend_on(this_os()) {
            Some(Isolation::Vz | Isolation::Openvmm) => true,
            Some(Isolation::Firecracker) => cfg!(target_arch = "x86_64") && cfg.helper_socket().is_none(),
            _ => false,
        }
}

/// Whether either session offer in `cfg` may boot the Linux guest, so the
/// service keeps track of it and the page shows it.
pub fn guest_wanted(cfg: &offer_config::Offers) -> bool {
    vsock_vms(this_os()) || needs_guest(&cfg.vm) || needs_guest(&cfg.hosting)
}

/// Whether `os` runs sessions in VMs with no network device, whose only
/// way out is their vsock to the proxy: a Mac and Windows.
fn vsock_vms(os: Os) -> bool {
    matches!(os, Os::Macos | Os::Windows)
}

/// Why this host offer can't start here, if it can't. `kernel` is the
/// one its VMs boot: the config's, or the Linux guest's.
fn missing(cfg: &HostConfig, kernel: Option<&Path>) -> Option<String> {
    if cfg!(windows) {
        return missing_on_windows(&program_dir(), kernel, hypervisor_platform());
    }
    if cfg!(target_os = "macos") {
        let file = |p: &Path, what: &str| (!p.is_file()).then(|| format!("{what} is not at {}", p.display()));
        return file(&vm_runner(), "the VM runner, 6529-ai-vm,").or_else(|| guest_kernel(kernel));
    }
    if !cfg!(target_os = "linux") {
        return Some(offer_config::NOT_HERE.into());
    }
    if let Some(socket) = cfg.helper_socket() {
        // The helper checks its own runsc, kernel and KVM.
        return (!socket.exists()).then(|| helper_off(&socket));
    }
    let file = |p: &Path, what: &str| (!p.is_file()).then(|| format!("{what} not found at {}", p.display()));
    match cfg.backend {
        Some(Isolation::Gvisor) => file(&cfg.runsc(), "runsc"),
        Some(Isolation::Firecracker) => file(&cfg.firecracker(), "firecracker")
            .or_else(|| kernel.and_then(|k| file(k, "the kernel")))
            // A device, not a file, so it is only checked for being there.
            .or_else(|| {
                (!Path::new("/dev/kvm").exists()).then(|| "Firecracker needs KVM, and /dev/kvm is missing".into())
            }),
        Some(Isolation::Vz) => Some("Apple's Virtualization framework runs on a Mac only".into()),
        Some(Isolation::Openvmm) => Some("OpenVMM sessions run on Windows only".into()),
        None => Some("no backend chosen".into()),
    }
}

/// Why OpenVMM sessions can't start on this Windows, if they can't:
/// OpenVMM missing from the install whose `bin` is `program_dir`, the
/// guest kernel `kernel` missing, or Windows Hypervisor Platform off.
/// `whp` is whether the feature is on, `None` when Windows didn't say;
/// OpenVMM's own error then says what is wrong.
fn missing_on_windows(program_dir: &Path, kernel: Option<&Path>, whp: Option<bool>) -> Option<String> {
    let file = |p: &Path, what: &str| (!p.is_file()).then(|| format!("{what} is not at {}", p.display()));
    file(&program_dir.join("openvmm.exe"), "OpenVMM, openvmm.exe,")
        .or_else(|| guest_kernel(kernel))
        .or_else(|| (whp == Some(false)).then(|| WHP_OFF.to_string()))
}

/// Why a Mac's or Windows' VMs have no kernel to boot, if they haven't.
fn guest_kernel(kernel: Option<&Path>) -> Option<String> {
    match kernel {
        Some(k) if k.is_file() => None,
        Some(k) => Some(format!("the guest kernel is not at {}", k.display())),
        None => Some("no guest kernel: the config names none, and the Linux guest isn't on this computer".into()),
    }
}

/// What the offers say while Windows Hypervisor Platform is off.
pub const WHP_OFF: &str = "Sessions need Windows Hypervisor Platform, which is off. Run the 6529 AI installer again \
     and choose Turn on Windows Hypervisor Platform, or turn it on in Windows Features; Windows restarts to finish.";

/// Whether Windows Hypervisor Platform is on, as Windows reports it to a
/// user who isn't an administrator; `None` off Windows, in this crate's
/// own tests, or when Windows doesn't answer.
fn hypervisor_platform() -> Option<bool> {
    if cfg!(test) {
        return None;
    }
    ai_probe::hypervisor_platform(std::time::Instant::now() + Duration::from_secs(10))
}

/// Why a host offer that runs through the sandbox helper can't start: the
/// helper is off, which is how the packages install it.
pub fn helper_off(socket: &Path) -> String {
    format!(
        "sessions need the sandbox helper, which runs as root, and it isn't running ({} is missing); turn it on \
         with: sudo systemctl enable --now 6529-ai-sandbox",
        socket.display()
    )
}

/// How often the service asks the sandbox helper whether it started again.
const HELPER_WATCH: Duration = Duration::from_secs(10);

/// Watches the sandbox helper while it runs the sessions, for a start of
/// its own: `systemctl restart 6529-ai-sandbox`, or systemd's restart after
/// it failed. `known` is the [`Hello::instance`] that the network went up
/// with. A helper that starts again has ended every session but the
/// sleeping ones and taken their network down, so when another instance
/// answers, the service puts the network up again and drops the sessions
/// it had ([`after_helper_restart`]). A helper that doesn't answer is
/// asked again later. The task ends with the network.
async fn watch_helper(
    me: std::sync::Weak<Inner>,
    client: HelperClient,
    range: SessionRange,
    proxy: std::net::SocketAddrV4,
    mut known: String,
) {
    loop {
        tokio::time::sleep(HELPER_WATCH).await;
        let Some(inner) = me.upgrade() else { return };
        let Ok(hello) = client.hello().await else { continue };
        if hello.instance.is_empty() || hello.instance == known {
            continue;
        }
        // One start or stop at a time: turning an offer off now takes the
        // network down, and this task with it.
        let _parts = inner.parts.lock().await;
        let Some(host) = inner.offers.host() else { return };
        log::warn!(
            "the sandbox helper started again ({} before, {} now); it ended the sessions it ran",
            if known.is_empty() { "unknown" } else { &known },
            hello.instance
        );
        match after_helper_restart(&host, inner.offers.egress().as_deref(), &client, range, proxy).await {
            Ok(dropped) => {
                log::info!(
                    "the sessions' network is up again in {range}; sessions dropped, which the helper ended: {dropped}"
                );
                known = hello.instance;
            }
            Err(e) => log::warn!("{e}; trying again in {} seconds", HELPER_WATCH.as_secs()),
        }
    }
}

/// After the sandbox helper started again: puts the sessions' network up
/// in it again, then drops the sessions this service recorded before, with
/// their addresses, egress records and GPUs. The helper ended them, and
/// none could start since, while its network was down; one that starts
/// once it is up isn't among them. Sleeping sessions stay: the helper
/// takes them up again with the network. Returns how many were dropped.
async fn after_helper_restart(
    host: &HostOffer,
    egress: Option<&EgressOffer>,
    client: &HelperClient,
    range: SessionRange,
    proxy: std::net::SocketAddrV4,
) -> Result<usize, String> {
    let asleep: Vec<_> = host.asleep_sessions().into_iter().map(|s| s.id).collect();
    let before: Vec<_> = host.list().await.into_iter().map(|v| v.id).filter(|id| !asleep.contains(id)).collect();
    client
        .net_up(range, proxy)
        .await
        .map_err(|e| format!("the sandbox helper started again and can't set up the sessions' network: {e}"))?;
    let mut dropped = 0;
    for id in before {
        match host.stop(&id, egress).await {
            Ok(_) => dropped += 1,
            Err(e) => log::warn!("session {id}: {}", ai_api::offers::describe(&e)),
        }
    }
    Ok(dropped)
}

/// The smaller of each of two limits.
fn min_limits(a: &ai_host::Limits, b: &ai_host::Limits) -> ai_host::Limits {
    ai_host::Limits {
        cpu_millis: a.cpu_millis.min(b.cpu_millis),
        memory_bytes: a.memory_bytes.min(b.memory_bytes),
        disk_bytes: a.disk_bytes.min(b.disk_bytes),
        pids: a.pids.min(b.pids),
    }
}

/// What the Provider screen shows of a running host offer: how many
/// sessions, the isolation they run in, and their way out.
fn running_detail(cfg: &HostConfig, range: SessionRange, proxy: impl std::fmt::Display) -> String {
    let isolation = match cfg.backend_on(this_os()) {
        Some(Isolation::Firecracker) => "Firecracker microVMs, on KVM".to_string(),
        Some(Isolation::Vz) => {
            return format!(
                "up to {} sessions in Linux VMs on Apple's Virtualization framework, with no network device; their \
                 traffic goes over each VM's vsock to the proxy, as {proxy}",
                cfg.max_sessions
            )
        }
        Some(Isolation::Openvmm) => {
            return format!(
                "up to {} sessions in Linux VMs through OpenVMM on Windows Hypervisor Platform, with no network \
                 device; their traffic goes over each VM's vsock to the proxy, as {proxy}",
                cfg.max_sessions
            )
        }
        _ => format!("gVisor, on its {} platform", cfg.platform()),
    };
    format!("up to {} sessions in {isolation}, in {range}; their traffic goes to {proxy}", cfg.max_sessions)
}

/// The folder of the service's own program: on a Mac the app's
/// `Contents/Resources/6529-ai/bin`, beside the VM runner, and on Windows
/// the install's `bin`, beside `openvmm.exe`.
fn program_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default()
}

/// The VM runner, `6529-ai-vm`, beside the service's program.
fn vm_runner() -> PathBuf {
    program_dir().join("6529-ai-vm")
}

/// The name of the Linux guest's image in the images folder.
#[cfg(target_arch = "aarch64")]
pub const GUEST_IMAGE: &str = "debian-13-arm64.ext4";
/// The name of the Linux guest's image in the images folder.
#[cfg(not(target_arch = "aarch64"))]
pub const GUEST_IMAGE: &str = "debian-13-x86_64.ext4";

/// Puts the Linux guest's image in `images` as [`GUEST_IMAGE`], unless
/// the folder holds this guest's already, by the note beside it. It is a
/// hard link to the guest's own file where the file system allows one,
/// which takes no time or space, and a copy where it doesn't. Sessions
/// boot it read-only, so neither changes.
fn guest_image(files: &ai_api::guest::GuestFiles, images: &Path) -> Result<(), String> {
    std::fs::create_dir_all(images).map_err(|e| format!("cannot make {}: {e}", images.display()))?;
    let to = images.join(GUEST_IMAGE);
    let note = images.join(format!(".{GUEST_IMAGE}.guest"));
    let have = std::fs::metadata(&to).map(|m| m.len()).ok();
    if have == Some(files.rootfs_bytes) && std::fs::read_to_string(&note).is_ok_and(|n| n.trim() == files.id) {
        return Ok(());
    }
    let tmp = images.join(format!(".{GUEST_IMAGE}.part"));
    let _ = std::fs::remove_file(&tmp);
    std::fs::hard_link(&files.rootfs, &tmp)
        .or_else(|_| std::fs::copy(&files.rootfs, &tmp).map(|_| ()))
        .and_then(|()| std::fs::rename(&tmp, &to))
        .and_then(|()| std::fs::write(&note, format!("{}\n", files.id)))
        .map_err(|e| format!("cannot put the guest image {} in {}: {e}", files.rootfs.display(), images.display()))?;
    log::info!("the Linux guest's image is in the images folder as {}", to.display());
    Ok(())
}

/// Hands a VM's connections to the internet access proxy, while it
/// runs, as connections from the session's own address. While it is off
/// they close, as a connection to a proxy that isn't listening would.
struct ProxySink(Arc<Offers>);

impl EgressSink for ProxySink {
    fn connection(&self, net: &SessionNet, stream: Box<dyn Duplex>) {
        if let Some(e) = self.0.egress() {
            let peer = SocketAddr::from((net.guest_ip, 0));
            e.egress.serve_connection(stream, peer, SocketAddr::V4(net.proxy));
        }
    }
}

fn backend(
    cfg: &HostConfig,
    kernel: Option<PathBuf>,
    data: &Path,
    runner: ProcessRunner,
    offers: Arc<Offers>,
    nvidia: Option<NvidiaHost>,
    gpu_holds: ai_host::gvisor::GpuHolds,
) -> Arc<dyn Backend> {
    let sessions = cfg.workspaces_dir(data).to_string_lossy().into_owned();
    let kernel = kernel.unwrap_or_default().to_string_lossy().into_owned();
    match cfg.backend_on(this_os()) {
        Some(Isolation::Openvmm) => Arc::new(OpenVmmBackend::new(
            OpenVmmConfig {
                openvmm: program_dir().join("openvmm.exe").to_string_lossy().into_owned(),
                kernel,
                sessions_dir: sessions,
                // Short, for Windows' 107-byte limit on socket paths.
                sockets_dir: data.join("host").join("v").to_string_lossy().into_owned(),
                ..OpenVmmConfig::default()
            },
            Arc::new(ProxySink(offers)),
        )),
        Some(Isolation::Vz) => Arc::new(VzBackend::new(
            VzConfig {
                runner: vm_runner().to_string_lossy().into_owned(),
                kernel,
                sessions_dir: sessions,
                ..VzConfig::default()
            },
            Arc::new(ProxySink(offers)),
        )),
        Some(Isolation::Firecracker) => Arc::new(
            FirecrackerBackend::new(
                FirecrackerConfig {
                    firecracker: cfg.firecracker().to_string_lossy().into_owned(),
                    kernel,
                    sessions_dir: sessions,
                    vsock_egress: cfg.firecracker_vsock,
                    jailer: cfg.jailer_config(),
                    snapshots: cfg.snapshot_config(),
                    ..FirecrackerConfig::default()
                },
                runner,
            )
            .with_egress(Arc::new(ProxySink(offers))),
        ),
        _ => {
            let host_image = match ai_host::helper::make_host_image(&cfg.images_dir(data)) {
                Ok(made) => made.map(|p| p.to_string_lossy().into_owned()),
                Err(e) => {
                    log::warn!("the image of this computer's programs can't be made: {e}");
                    None
                }
            };
            Arc::new(
                GvisorBackend::new(
                    GvisorConfig {
                        runsc: cfg.runsc().to_string_lossy().into_owned(),
                        sessions_dir: sessions,
                        platform: cfg.platform(),
                        host_image,
                        nvidia,
                        ..GvisorConfig::default()
                    },
                    runner,
                )
                .with_gpu_holds(gpu_holds),
            )
        }
    }
}

/// The fit check, as the host offer holds each session's GPU in it.
struct FitHolds(Arc<Fit>);

impl GpuRoom for FitHolds {
    fn hold(&self, session: &str, bytes: u64) -> Result<(), String> {
        self.0.hold(session, bytes)
    }

    fn release(&self, session: &str) {
        self.0.unhold(session)
    }
}

/// This computer's NVIDIA driver and GPUs, and those of them sessions may
/// have, when `cfg` gives sessions GPUs: read, and the driver checked
/// against the runsc that runs them. `placed` names the GPUs `[[serve]]`
/// places models on.
pub async fn gpu_host(
    cfg: &HostConfig,
    name: &str,
    runner: &dyn ai_host::Runner,
    placed: &[String],
) -> Result<Option<(NvidiaHost, Vec<GpuDevice>)>, String> {
    if !cfg.gpu.on() {
        return Ok(None);
    }
    let host = ai_host::gpu::probe(runner, &cfg.runsc().to_string_lossy())
        .await
        .map_err(|e| format!("offers.{name}.gpu: {e}"))?;
    let devices = cfg.gpu.grantable(&host.devices, placed);
    if devices.is_empty() {
        let all: Vec<String> = host
            .devices
            .iter()
            .map(|d| format!("{} ({}{})", d.index, d.name, if d.mig { ", in MIG mode" } else { "" }))
            .collect();
        return Err(format!(
            "offers.{name}.gpu: none of this computer's GPUs, {}, is left for sessions. A GPU in MIG mode never is, \
             nor one [[serve]] places a model on when devices is left out; devices names the ones sessions get",
            all.join(", ")
        ));
    }
    Ok(Some((host, devices)))
}

/// The GPUs an offer gives sessions, in the words the Provider screen
/// shows: "GPU 0 (NVIDIA L4, 24.2 GB), for this computer's own sessions".
fn gpu_words(g: &GpuOffer) -> String {
    let gpus: Vec<String> =
        g.devices.iter().map(|d| format!("GPU {} ({}, {})", d.index, d.name, ai_models::gb(d.memory_bytes))).collect();
    let whose = match (g.local, g.network) {
        (true, true) => "this computer's own sessions and sessions from the network",
        (true, false) => "this computer's own sessions",
        _ => "sessions from the network",
    };
    format!("{}, for {whose}", gpus.join(" or "))
}

fn host_config(cfg: &offer_config::Offers, offer: Offer) -> &HostConfig {
    match offer {
        Offer::Vm => &cfg.vm,
        _ => &cfg.hosting,
    }
}

/// The range sessions take their addresses from: the configured one, or
/// the first free one, so a session's link never takes an address this
/// machine's own network uses.
async fn session_range(cfg: &offer_config::Offers) -> Result<SessionRange, String> {
    if vsock_vms(this_os()) {
        // The VMs have no network device, so their addresses touch no
        // network of this computer's: they only tell sessions apart to the
        // proxy.
        return Ok(cfg.session_range());
    }
    let host = hostnet::read(&ProcessRunner::default())
        .await
        .map_err(|e| format!("cannot check the sessions' addresses against this machine's network: {e}"))?;
    let chosen = hostnet::choose(cfg.session_network(), &host)?;
    let range = chosen.range;
    if cfg.session_network().is_some() {
        log::info!("sessions take their addresses from {range}, as configured");
    } else if chosen.passed_over.is_empty() {
        log::info!("sessions take their addresses from {range}, which this machine's network leaves free");
    } else {
        log::info!("sessions take their addresses from {range}, since {}", chosen.passed_over.join("; "));
    }
    Ok(range)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::Serve;
    use crate::offer_config::{InternetAccessOffer, IpfsOffer as IpfsConfig};
    use ai_engines::{EngineBins, Engines, SupervisorOptions};
    use ai_models::{Catalog, Fetcher};

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ai-service-offers-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    /// A sandbox that does whatever it is asked.
    struct Obliging;

    impl Backend for Obliging {
        fn name(&self) -> &'static str {
            "gvisor"
        }
        fn create<'a>(
            &'a self,
            _: &'a ai_host::SessionSpec,
            _: &'a SessionNet,
            _: Option<&'a Path>,
        ) -> ai_host::BoxFuture<'a, Result<(), ai_host::HostError>> {
            Box::pin(async { Ok(()) })
        }
        fn start<'a>(&'a self, _: &'a ai_host::SessionId) -> ai_host::BoxFuture<'a, Result<(), ai_host::HostError>> {
            Box::pin(async { Ok(()) })
        }
        fn exec<'a>(
            &'a self,
            _: &'a ai_host::SessionId,
            _: &'a ai_host::ExecRequest,
        ) -> ai_host::BoxFuture<'a, Result<ai_host::ExecOutput, ai_host::HostError>> {
            Box::pin(async { Ok(ai_host::ExecOutput { code: Some(0), stdout: Vec::new(), stderr: Vec::new() }) })
        }
        fn checkpoint<'a>(
            &'a self,
            _: &'a ai_host::SessionId,
            _: &'a Path,
        ) -> ai_host::BoxFuture<'a, Result<ai_host::Checkpoint, ai_host::HostError>> {
            Box::pin(async { Err(ai_host::HostError::NotSupported("no checkpoints here".into())) })
        }
        fn status<'a>(
            &'a self,
            _: &'a ai_host::SessionId,
        ) -> ai_host::BoxFuture<'a, Result<ai_host::GuestStatus, ai_host::HostError>> {
            Box::pin(async { Ok(ai_host::GuestStatus::Running) })
        }
        fn stop<'a>(&'a self, _: &'a ai_host::SessionId) -> ai_host::BoxFuture<'a, Result<(), ai_host::HostError>> {
            Box::pin(async { Ok(()) })
        }
        fn destroy<'a>(&'a self, _: &'a ai_host::SessionId) -> ai_host::BoxFuture<'a, Result<(), ai_host::HostError>> {
            Box::pin(async { Ok(()) })
        }
    }

    /// Runs no command, and says each succeeded.
    struct Succeeds;

    impl ai_host::Runner for Succeeds {
        fn run<'a>(
            &'a self,
            _: &'a ai_host::HostCommand,
            _: &'a [u8],
            _: Option<Duration>,
        ) -> ai_host::BoxFuture<'a, std::io::Result<ai_host::runner::CommandOutput>> {
            Box::pin(async {
                Ok(ai_host::runner::CommandOutput { code: Some(0), stdout: Vec::new(), stderr: Vec::new() })
            })
        }
    }

    /// The sandbox helper the service reaches, swapped for a new one as a
    /// restart of the helper would.
    struct Swappable(std::sync::Mutex<Arc<ai_host::helper::Helper>>);

    impl ai_host::helper::Connector for Swappable {
        fn connect(&self) -> ai_host::BoxFuture<'_, std::io::Result<Box<dyn Duplex>>> {
            let (client, server) = tokio::io::duplex(1 << 16);
            let helper = self.0.lock().unwrap().clone();
            tokio::spawn(async move { helper.handle(server).await });
            Box::pin(async move { Ok(Box::new(client) as Box<dyn Duplex>) })
        }
    }

    fn sandbox_helper(dir: &Path) -> Arc<ai_host::helper::Helper> {
        use ai_host::helper::{Helper, HelperConfig, HelperOffer};
        let max = ai_host::Limits { cpu_millis: 2000, memory_bytes: 2 << 30, disk_bytes: 4 << 30, pids: 512 };
        let offer = HelperOffer {
            sessions: dir.join("sessions"),
            backend: Arc::new(Obliging),
            max,
            max_sessions: 4,
            images: dir.join("images"),
            gpu: None,
            gpu_error: None,
        };
        let cfg = HelperConfig {
            offers: BTreeMap::from([(Offer::Vm, offer)]),
            session_network: Some(SessionRange::DEFAULT),
            proxy_listen: None,
            runner: Arc::new(Succeeds),
            work: dir.join("work"),
        };
        Arc::new(Helper::new(cfg, "test"))
    }

    /// The helper started again on its own: it ended the session it ran
    /// and its network is down. The service puts the network up again and
    /// drops the session, which held a slot and, with a GPU, that GPU; a
    /// stop of it had answered "no session" before. A session started
    /// after that stays.
    #[tokio::test]
    async fn after_the_sandbox_helper_starts_again_its_ended_sessions_are_dropped() {
        let dir = temp_dir("helper-restart");
        std::fs::create_dir_all(dir.join("images/rootfs/bin")).unwrap();
        std::fs::write(dir.join("images/rootfs/bin/sh"), "#!").unwrap();
        let first = sandbox_helper(&dir);
        let swap = Arc::new(Swappable(std::sync::Mutex::new(first.clone())));
        let client = HelperClient::new(swap.clone());
        let range = SessionRange::DEFAULT;
        let proxy = range.proxy();
        let before = client.hello().await.unwrap().instance;
        client.net_up(range, proxy).await.unwrap();
        let max = ai_host::Limits { cpu_millis: 2000, memory_bytes: 2 << 30, disk_bytes: 4 << 30, pids: 512 };
        let vm = HostBackend {
            backend: Arc::new(client.backend(Offer::Vm, "gvisor")),
            max,
            images: dir.join("images"),
            max_sessions: 4,
            helper: Some(client.clone()),
        };
        let host = Arc::new(HostOffer::new(BTreeMap::from([(Offer::Vm, vm)]), dir.join("checkpoints"), range, proxy));
        let offers = Offers::new();
        offers.set_host(Some(host.clone()));
        let updates = crate::update::Updates::new(
            dir.clone(),
            Default::default(),
            Default::default(),
            crate::update::http::Route::LocalPlain,
            Engines::new(SupervisorOptions::default()).unwrap(),
            offers,
        )
        .unwrap();
        use ai_releases::records::GapKind;
        assert_eq!(updates.gap_now().gap, GapKind::Safe);
        let create = |id: &str| -> ai_api::offers::CreateSession {
            serde_json::from_value(serde_json::json!({
                "id": id,
                "kind": "work",
                "image": {"digest": format!("sha256:{}", "0".repeat(64)), "path": "rootfs"},
                "process": {"argv": ["sleep", "3600"]},
            }))
            .unwrap()
        };
        host.create(create("before"), None, None).await.unwrap();
        assert_eq!(updates.gap_now().gap, GapKind::Busy);

        *swap.0.lock().unwrap() = sandbox_helper(&dir);
        let after = client.hello().await.unwrap().instance;
        assert_ne!(after, before, "a new start of the helper says so");
        // Until the service puts the network up again, no session starts.
        assert!(host.create(create("refused"), None, None).await.is_err());
        assert_eq!(after_helper_restart(&host, None, &client, range, proxy).await, Ok(1));
        let ids: Vec<String> = host.list().await.into_iter().map(|v| v.id.to_string()).collect();
        assert!(ids.is_empty(), "{ids:?}");
        assert!(!host.has("before"), "its ID is free");
        assert_eq!(updates.gap_now().gap, GapKind::Safe);

        // The network is up in the new helper, and a session starts.
        host.create(create("later"), None, None).await.unwrap();
        let ids: Vec<String> = host.list().await.into_iter().map(|v| v.id.to_string()).collect();
        assert_eq!(ids, ["later"]);
        drop(first);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Inference with the models `serve` lists, from a catalog of one model
    /// whose engine already runs at a loopback address, so nothing is
    /// fetched or started.
    fn inference(data: &Path, serve: &[Serve]) -> Inference {
        inference_with(data, serve, None, Offers::new())
    }

    fn inference_with(
        data: &Path,
        serve: &[Serve],
        registry: Option<Arc<ai_api::registry::Registry>>,
        offers: Arc<Offers>,
    ) -> Inference {
        let catalog = Catalog::parse(&format!(
            "[[model]]\nid = \"tiny\"\nengine = \"llama-cpp\"\nmodality = \"chat\"\nlicense = \"MIT\"\n\
             [[model.file]]\nname = \"t.gguf\"\nrole = \"model\"\nurl = \"https://x/t.gguf\"\nsha256 = \"{}\"\nbytes = 1\n",
            "a".repeat(64)
        ))
        .unwrap();
        let engines = Engines::new(SupervisorOptions::default()).unwrap();
        let fetcher = Arc::new(Fetcher::new(data.join("models"), 0).unwrap());
        let setup = crate::inference::Setup {
            engines,
            catalog,
            registry,
            offers,
            served: crate::served::Served::load(data),
            fetcher,
            downloads: Arc::new(tokio::sync::Semaphore::new(1)),
            bins: EngineBins::default(),
            run_dir: data.join("run"),
            halving: None,
            memory_bytes: 0,
            gpu_bytes: 0,
            nvidia_gpus: vec![],
            engines_refused: None,
            fit: crate::fit::Fit::new(&ai_types::MachineProfile::default()),
            pytorch: Default::default(),
            speed: Default::default(),
            device: ai_engines::speed::Device::Other,
        };
        Inference::new(serve, setup)
    }

    /// A gateway on loopback that answers `GET /ipfs/<cid>` from `blocks`.
    async fn gateway(blocks: std::collections::HashMap<String, Vec<u8>>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let blocks = Arc::new(blocks);
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let blocks = blocks.clone();
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if sock.read(&mut byte).await.unwrap_or(0) == 0 {
                            return;
                        }
                        head.push(byte[0]);
                    }
                    let text = String::from_utf8_lossy(&head).into_owned();
                    let path = text.split_whitespace().nth(1).unwrap_or("");
                    let reply = match path.strip_prefix("/ipfs/").and_then(|c| blocks.get(c)) {
                        Some(b) => {
                            let head =
                                format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len());
                            [head.into_bytes(), b.clone()].concat()
                        }
                        None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                    };
                    let _ = sock.write_all(&reply).await;
                });
            }
        });
        url
    }

    /// The registry under pins/registry, its manifests served by a gateway
    /// on loopback, set on `offers`.
    async fn pinned_registry(data: &Path, offers: &Offers) -> Arc<ai_api::registry::Registry> {
        pinned_registry_in(data, offers, &[]).await
    }

    /// [`pinned_registry`] for a computer whose config states `territory`.
    pub(crate) async fn pinned_registry_in(
        data: &Path,
        offers: &Offers,
        territory: &[&str],
    ) -> Arc<ai_api::registry::Registry> {
        pinned_registry_with(data, offers, territory, 1).await
    }

    /// [`pinned_registry_in`], with `downloads` fetches at once: none keeps
    /// every model started at "waiting to check its files".
    async fn pinned_registry_with(
        data: &Path,
        offers: &Offers,
        territory: &[&str],
        downloads: usize,
    ) -> Arc<ai_api::registry::Registry> {
        use ai_api::registry::{IndexRef, Registry, RegistrySettings};
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pins/registry");
        let index = ai_models::registry::Index::parse(&std::fs::read(root.join("index.json")).unwrap(), None).unwrap();
        let mut blocks = std::collections::HashMap::new();
        for m in &index.models {
            let bytes = std::fs::read(root.join("manifests").join(format!("{}.json", m.name))).unwrap();
            blocks.insert(m.manifest_cid.clone(), bytes);
        }
        let settings = RegistrySettings {
            index: IndexRef::File(root.join("index.json")),
            gateways: vec![gateway(blocks).await],
            peers: vec![],
            territory: territory.iter().map(|s| s.to_string()).collect(),
        };
        let fetcher = Arc::new(Fetcher::new(data.join("registry"), 0).unwrap());
        let downloads = Arc::new(tokio::sync::Semaphore::new(downloads));
        let registry = Arc::new(Registry::new(settings, fetcher, downloads).unwrap());
        offers.set_registry(Some(registry.clone()));
        registry
    }

    async fn find(engines: &Engines, id: &str) -> ai_engines::EngineHandle {
        for _ in 0..400 {
            if let Some(h) = engines.find(id) {
                return h;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{id} never came");
    }

    fn served_file(data: &Path) -> Vec<String> {
        serde_json::from_str(&std::fs::read_to_string(data.join("served.json")).unwrap()).unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_page_serves_a_registry_model_and_stops_it() {
        let data = temp_dir("registry-serve");
        let offers = Offers::new();
        let registry = pinned_registry(&data, &offers).await;
        let inference = inference_with(&data, &attached_model(), Some(registry.clone()), offers.clone());
        let engines = inference.engines.clone();
        let rt = OfferRuntime::start(&Default::default(), inference, &data, offers.clone());
        switch(&offers).await;
        let serve = registry.serve_switch().expect("the start puts the serve switch in place");
        // The config decides for the models [[serve]] names.
        assert!(serve.serve("tiny", ServeAsk::new(false, 1)).await.unwrap_err().to_string().contains("[[serve]]"));
        serve.serve("qwen3-4b-gguf", ServeAsk::new(true, 2_497_291_800)).await.unwrap();
        assert_eq!(served_file(&data), ["qwen3-4b-gguf"]);
        // Its manifest says llama.cpp, and the config names no llama-server,
        // so it fails with the reason before anything is fetched.
        let h = find(&engines, "qwen3-4b-gguf").await;
        let s = h.wait_for(Duration::from_secs(10), |s| s.state == ai_engines::EngineState::Failed).await;
        assert!(s.detail.as_deref().unwrap_or("").contains("[engines] llama_server"), "{s:?}");
        assert!(!data.join("registry/qwen3-4b-gguf/Qwen3-4B-Q4_K_M.gguf.part").exists());
        serve.serve("qwen3-4b-gguf", ServeAsk::new(false, 2_497_291_800)).await.unwrap();
        assert!(engines.find("qwen3-4b-gguf").is_none());
        assert!(engines.find("tiny").is_some(), "the config's model carries on");
        assert!(served_file(&data).is_empty());
        rt.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn serving_a_registry_model_turns_inference_on() {
        let data = temp_dir("registry-on");
        let offers = Offers::new();
        let registry = pinned_registry(&data, &offers).await;
        let inference = inference_with(&data, &[], Some(registry.clone()), offers.clone());
        let engines = inference.engines.clone();
        let rt = OfferRuntime::start(&Default::default(), inference, &data, offers.clone());
        switch(&offers).await;
        assert_eq!(offers.state(Offer::Inference), OfferState::Off);
        registry.serve_switch().unwrap().serve("whisper-ggml", ServeAsk::new(true, 1)).await.unwrap();
        assert!(matches!(offers.state(Offer::Inference), OfferState::Running { .. }));
        let h = find(&engines, "whisper-ggml").await;
        assert_eq!(h.modality, ai_types::Modality::SpeechToText);
        let choices = std::fs::read_to_string(data.join("offers.json")).unwrap();
        assert!(choices.contains("\"inference\": true"), "{choices}");
        rt.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    // A tester's 8 GB MacBook Air froze at every start once a reinstall
    // kept a model too big for it in served.json. These replay Macs of 8,
    // 16 and 24 GB with the pinned registry's models and sizes. Nothing
    // downloads: the registry fetches none at once, so each model started
    // waits at "waiting to check its files" with its engine listed.

    /// The service on a Mac of `gib` GiB, which serves `served` from
    /// served.json, as a reinstall finds it.
    async fn mac_service(tag: &str, gib: u64, served: &[&str]) -> (PathBuf, Arc<Offers>, Engines, OfferRuntime) {
        let data = temp_dir(tag);
        if !served.is_empty() {
            std::fs::write(data.join("served.json"), serde_json::to_string(served).unwrap()).unwrap();
        }
        let (offers, engines, rt) = mac_start(&data, gib).await;
        (data, offers, engines, rt)
    }

    /// Starts the service again on the data folder `data`.
    async fn mac_start(data: &Path, gib: u64) -> (Arc<Offers>, Engines, OfferRuntime) {
        let offers = Offers::new();
        let registry = pinned_registry_with(data, &offers, &[], 0).await;
        let mut inference = inference_with(data, &[], Some(registry), offers.clone());
        // The program never runs: no model gets past waiting for its files.
        inference.set_for_test(
            EngineBins {
                llama_server: Some(data.join("llama-server")),
                sd_server: Some(data.join("sd-server")),
                ..EngineBins::default()
            },
            &crate::fit::tests::mac(gib),
        );
        let engines = inference.engines.clone();
        let rt = OfferRuntime::start(&Default::default(), inference, data, offers.clone());
        switch(&offers).await;
        (offers, engines, rt)
    }

    /// Why `name` wasn't started, once the service has said.
    async fn not_started(offers: &Offers, name: &str) -> String {
        for _ in 0..400 {
            if let Some(why) = offers.not_started(name) {
                return why;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{name} was never held");
    }

    fn serve_switch(offers: &Offers) -> Arc<dyn ServeSwitch> {
        offers.registry().unwrap().serve_switch().unwrap()
    }

    fn does_not_fit(why: &str) -> Result<(), ServeRefused> {
        Err(ServeRefused::DoesNotFit(why.into()))
    }

    const QWEN35_9B: u64 = 6_602_239_032;
    const QWEN3_4B: u64 = 2_497_291_800;
    const GEMMA_E2B: u64 = 5_954_364_529;
    const GEMMA_E4B: u64 = 9_020_000_000;
    const CODER_30B: u64 = 17_988_430_895;

    #[tokio::test]
    async fn serving_during_an_update_leaves_a_stopped_offer_and_its_models_unchanged() {
        let data = temp_dir("serve-off-during-update");
        let offers = Offers::new();
        let registry = pinned_registry(&data, &offers).await;
        let inference = inference_with(&data, &attached_model(), Some(registry), offers.clone());
        let engines = inference.engines.clone();
        let mut cfg = offer_config::Offers::default();
        cfg.set_enabled(Offer::Inference, false);
        let rt = OfferRuntime::start(&cfg, inference, &data, offers.clone());
        switch(&offers).await;
        let path = data.join("admission.lock");
        let owner = std::fs::File::create_new(&path).unwrap();
        owner.try_lock().unwrap();
        engines.activity().drain_for_update(&path, false);
        let serve = serve_switch(&offers);
        for force in [false, true] {
            let ask = ServeAsk { on: true, bytes: QWEN3_4B, force };
            let result = serve.serve("qwen3-4b-gguf", ask).await;
            assert!(matches!(result, Err(ServeRefused::Other(why)) if why.contains("updating")));
        }
        assert_eq!(offers.state(Offer::Inference), OfferState::Off);
        assert!(engines.handles().is_empty());
        for file in ["served.json", "start-anyway.json", "offers.json"] {
            assert!(!data.join(file).exists(), "{file}");
        }
        drop(owner);
        serve.serve("qwen3-4b-gguf", ServeAsk::new(true, QWEN3_4B)).await.unwrap();
        find(&engines, "tiny").await;
        find(&engines, "qwen3-4b-gguf").await;
        rt.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test]
    async fn a_model_chosen_during_an_update_starts_when_the_updater_releases_the_lock() {
        let (data, offers, engines, rt) = mac_service("serve-during-update", 24, &["qwen3-0.6b"]).await;
        find(&engines, "qwen3-0.6b").await;
        let path = data.join("admission.lock");
        let owner = std::fs::File::create_new(&path).unwrap();
        owner.try_lock().unwrap();
        engines.activity().drain_for_update(&path, false);
        let name = "qwen3-4b-gguf";
        serve_switch(&offers).serve(name, ServeAsk::new(true, QWEN3_4B)).await.unwrap();
        assert_eq!(served_file(&data), ["qwen3-0.6b", name]);
        let fit = rt.inner.inference.fit();
        tokio::time::timeout(Duration::from_secs(10), async {
            while fit.usage(|_| false).unwrap().models.len() < 2 {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("the accepted model keeps its memory reservation");
        assert!(engines.find(name).is_none());
        drop(owner);
        assert_eq!(find(&engines, name).await.state(), ai_engines::EngineState::Preparing);
        rt.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn on_an_8_gb_mac_a_served_big_model_isnt_started_at_start_and_a_small_one_is() {
        let (data, offers, engines, rt) = mac_service("fit-8", 8, &["qwen3.5-9b", "qwen3-4b-gguf"]).await;
        let why = "it needs about 6.6 GB, and this Mac gives models about 2.7 GB";
        assert_eq!(not_started(&offers, "qwen3.5-9b").await, why);
        let small = find(&engines, "qwen3-4b-gguf").await;
        assert_eq!(small.state(), ai_engines::EngineState::Preparing);
        assert!(engines.find("qwen3.5-9b").is_none(), "no engine, and no fetch, for the big one");
        assert_eq!(offers.not_started("qwen3-4b-gguf"), None);
        // Nothing is lost: both stay served.
        assert_eq!(served_file(&data), ["qwen3.5-9b", "qwen3-4b-gguf"]);
        // Starting it again without force is refused, and changes nothing.
        let again = serve_switch(&offers).serve("qwen3.5-9b", ServeAsk::new(true, QWEN35_9B)).await;
        assert_eq!(again, does_not_fit(why));
        assert!(engines.find("qwen3.5-9b").is_none());
        assert_eq!(offers.not_started("qwen3.5-9b").as_deref(), Some(why));
        rt.stop().await;
        assert_eq!(offers.not_started("qwen3.5-9b"), None, "the reason goes when the offer stops");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn on_a_16_gb_mac_two_models_that_each_fit_dont_both_start() {
        let (data, offers, engines, rt) = mac_service("fit-16", 16, &["gemma-4-e2b", "qwen3.5-4b"]).await;
        assert_eq!(
            not_started(&offers, "qwen3.5-4b").await,
            "it and gemma-4-e2b need about 11.1 GB together, and this Mac gives models about 9.7 GB"
        );
        find(&engines, "gemma-4-e2b").await;
        assert!(engines.find("qwen3.5-4b").is_none());
        // A small one fits beside the first by its files, and not with the
        // two 16K-token contexts; one that doesn't fit by its files says so.
        // Each is refused before anything changes.
        let serve = serve_switch(&offers);
        let small = serve.serve("qwen3-4b-gguf", ServeAsk::new(true, QWEN3_4B)).await;
        assert_eq!(
            small,
            does_not_fit(
                "with their working memory it and gemma-4-e2b need about 13.6 GB together, and this Mac has about 11.5 GB for models"
            )
        );
        let fourth = serve.serve("gemma-4-e4b", ServeAsk::new(true, GEMMA_E4B)).await;
        assert_eq!(
            fourth,
            does_not_fit("it and gemma-4-e2b need about 15.0 GB together, and this Mac gives models about 9.7 GB")
        );
        assert_eq!(served_file(&data), ["gemma-4-e2b", "qwen3.5-4b"]);
        // Stopping the first makes room, and the held one starts.
        serve.serve("gemma-4-e2b", ServeAsk::new(false, GEMMA_E2B)).await.unwrap();
        find(&engines, "qwen3.5-4b").await;
        assert_eq!(offers.not_started("qwen3.5-4b"), None);
        assert!(engines.find("gemma-4-e2b").is_none());
        rt.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    /// A GGUF file that holds a header alone, listing `tensors` (name and
    /// dimensions, 32-bit floats), as far as the fit check reads it.
    fn gguf_header(path: &Path, tensors: &[(String, Vec<u64>)]) {
        let mut out = b"GGUF".to_vec();
        out.extend(3u32.to_le_bytes());
        out.extend((tensors.len() as u64).to_le_bytes());
        out.extend(0u64.to_le_bytes());
        for (name, dims) in tensors {
            out.extend((name.len() as u64).to_le_bytes());
            out.extend(name.as_bytes());
            out.extend((dims.len() as u32).to_le_bytes());
            for d in dims {
                out.extend(d.to_le_bytes());
            }
            out.extend(0u32.to_le_bytes());
            out.extend(0u64.to_le_bytes());
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, out).unwrap();
    }

    const SDXL: u64 = 6_938_092_443;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn on_a_16_gb_mac_an_image_model_doesnt_start_beside_a_chat_model_with_their_working_memory() {
        // An M1 with 16 GB served both, 7.6 GB of files under the 9.7 GB,
        // and the image model's next image ran out of GPU memory.
        let (data, offers, engines, rt) = mac_service("fit-pair", 16, &["qwen3-0.6b", "sdxl-base-1.0"]).await;
        // Before its download, qwen3-0.6b's context counts by the estimate.
        assert_eq!(
            not_started(&offers, "sdxl-base-1.0").await,
            "with their working memory it and qwen3-0.6b need about 12.3 GB together, and this Mac has about 11.5 GB for models"
        );
        find(&engines, "qwen3-0.6b").await;
        assert!(engines.find("sdxl-base-1.0").is_none(), "no engine, and no fetch");
        let serve = serve_switch(&offers);
        let again = serve.serve("sdxl-base-1.0", ServeAsk::new(true, SDXL)).await;
        assert!(matches!(again, Err(ServeRefused::DoesNotFit(_))), "{again:?}");
        rt.stop().await;
        // With qwen3-0.6b's file here, its header gives the count: 1792 MiB
        // for 16,384 tokens, as llama-server logged it on that Mac.
        let mut tensors = vec![("token_embd.weight".to_string(), vec![1024, 151_936])];
        for i in 0..28 {
            tensors.push((format!("blk.{i}.attn_k.weight"), vec![1024, 1024]));
            tensors.push((format!("blk.{i}.attn_v.weight"), vec![1024, 1024]));
        }
        gguf_header(&data.join("registry").join("qwen3-0.6b").join("Qwen3-0.6B-Q8_0.gguf"), &tensors);
        let (offers, engines, rt) = mac_start(&data, 16).await;
        assert_eq!(
            not_started(&offers, "sdxl-base-1.0").await,
            "with their working memory it and qwen3-0.6b need about 12.0 GB together, and this Mac has about 11.5 GB for models"
        );
        // Stopping the chat model starts the image model, which fits alone.
        let serve = serve_switch(&offers);
        serve.serve("qwen3-0.6b", ServeAsk::new(false, 639_458_232)).await.unwrap();
        find(&engines, "sdxl-base-1.0").await;
        assert_eq!(offers.not_started("sdxl-base-1.0"), None);
        rt.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn on_a_24_gb_mac_force_starts_a_model_that_doesnt_fit_and_every_start_after_remembers() {
        let (data, offers, engines, rt) = mac_service("fit-24", 24, &[]).await;
        let serve = serve_switch(&offers);
        let refused = serve.serve("qwen3-coder-30b-a3b", ServeAsk::new(true, CODER_30B)).await;
        assert_eq!(refused, does_not_fit("it needs about 18.0 GB, and this Mac gives models about 14.6 GB"));
        assert!(!data.join("served.json").exists(), "a refusal keeps nothing");
        assert_eq!(offers.state(Offer::Inference), OfferState::Off, "nor turns inference on");
        let forced = ServeAsk { force: true, ..ServeAsk::new(true, CODER_30B) };
        serve.serve("qwen3-coder-30b-a3b", forced).await.unwrap();
        find(&engines, "qwen3-coder-30b-a3b").await;
        assert_eq!(served_file(&data), ["qwen3-coder-30b-a3b"]);
        let anyway = std::fs::read_to_string(data.join(crate::served::ANYWAY_FILE)).unwrap();
        assert_eq!(serde_json::from_str::<Vec<String>>(&anyway).unwrap(), ["qwen3-coder-30b-a3b"]);
        rt.stop().await;
        // The next start lets it start.
        let (offers, engines, rt) = mac_start(&data, 24).await;
        find(&engines, "qwen3-coder-30b-a3b").await;
        assert_eq!(offers.not_started("qwen3-coder-30b-a3b"), None);
        // Stopping it forgets the choice: served again, it is checked again.
        let serve = serve_switch(&offers);
        serve.serve("qwen3-coder-30b-a3b", ServeAsk::new(false, CODER_30B)).await.unwrap();
        let again = serve.serve("qwen3-coder-30b-a3b", ServeAsk::new(true, CODER_30B)).await;
        assert!(matches!(again, Err(ServeRefused::DoesNotFit(_))), "{again:?}");
        rt.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    fn attached_model() -> Vec<Serve> {
        vec![Serve { url: Some("http://127.0.0.1:9".into()), ..Serve::named("tiny") }]
    }

    async fn wait_for(offers: &Offers, offer: Offer, pred: impl Fn(&OfferState) -> bool) -> OfferState {
        for _ in 0..400 {
            let s = offers.state(offer);
            if pred(&s) {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{offer:?} stayed {:?}", offers.state(offer));
    }

    fn failed_state(s: &OfferState) -> bool {
        matches!(s, OfferState::Failed { .. })
    }

    fn running(s: &OfferState) -> bool {
        matches!(s, OfferState::Running { .. })
    }

    /// The switch, once the start at boot is done.
    async fn switch(offers: &Offers) -> Arc<dyn OfferSwitch> {
        for _ in 0..400 {
            if let Some(s) = offers.switch() {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the switch never came");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failing_offer_leaves_the_others_running_and_all_stop() {
        let data = temp_dir("mixed");
        let port = free_port();
        let cfg = offer_config::Offers {
            ipfs: IpfsConfig { enabled: true, kubo: Some(data.join("no-ipfs-here")), ..Default::default() },
            vm: HostConfig {
                enabled: true,
                backend: Some(Isolation::Gvisor),
                runsc: Some(data.join("no-runsc-here")),
                ..Default::default()
            },
            internet_access: InternetAccessOffer {
                enabled: true,
                listen: Some(SocketAddr::from(([127, 0, 0, 1], port))),
                ..Default::default()
            },
            ..Default::default()
        };
        let offers = Offers::new();
        let rt = OfferRuntime::start(&cfg, inference(&data, &[]), &data, offers.clone());
        assert_eq!(offers.state(Offer::Inference), OfferState::Off);
        assert_eq!(offers.state(Offer::Hosting), OfferState::Off);

        let ipfs = wait_for(&offers, Offer::Ipfs, failed_state).await;
        assert!(ipfs.detail().unwrap().contains("Kubo not found"), "{ipfs:?}");
        let vm = wait_for(&offers, Offer::Vm, failed_state).await;
        let why = vm.detail().unwrap();
        // A Mac refuses gVisor, and Windows every backend.
        assert!(
            why.contains("runsc not found") || why.contains("runs on Linux only") || why == offer_config::NOT_HERE,
            "{why}"
        );
        let egress = wait_for(&offers, Offer::InternetAccess, running).await;
        assert!(egress.detail().unwrap().contains(&port.to_string()));
        assert!(offers.egress().is_some() && offers.host().is_none() && offers.ipfs().is_none());
        tokio::net::TcpStream::connect(("127.0.0.1", port)).await.expect("the proxy listens");

        rt.stop().await;
        assert!(offers.egress().is_none() && offers.switch().is_none());
        assert!(Offer::ALL.iter().all(|&o| offers.state(o) == OfferState::Off));
        // The proxy's port is free again.
        std::net::TcpListener::bind(("127.0.0.1", port)).expect("the proxy let go of its port");
        assert!(!data.join(crate::choices::FILE).exists(), "shutdown is no one's choice");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn internet_access_stops_and_starts_again_and_ends_its_credentials() {
        let data = temp_dir("egress");
        let port = free_port();
        let listen = SocketAddr::from(([127, 0, 0, 1], port));
        let cfg = offer_config::Offers {
            internet_access: InternetAccessOffer { enabled: true, listen: Some(listen), ..Default::default() },
            ..Default::default()
        };
        let offers = Offers::new();
        let rt = OfferRuntime::start(&cfg, inference(&data, &[]), &data, offers.clone());
        let switch = switch(&offers).await;
        wait_for(&offers, Offer::InternetAccess, running).await;
        let egress = offers.egress().unwrap();
        let route = egress
            .egress
            .add_route(ai_egress::NewRoute {
                name: "code-host".into(),
                base: "https://api.example.com".into(),
                inject: ai_egress::Inject::Bearer,
                secret: ai_egress::Secret::new("test-secret"),
            })
            .unwrap();
        let id = ai_egress::ClientId::new("s-1").unwrap();
        egress.issue(id.clone(), Default::default(), vec![route.name.clone()]).unwrap();
        assert_eq!(egress.egress.clients().len(), 1);
        assert!(routes_file(&data).is_file(), "the route is in the data folder");

        switch.set(Offer::InternetAccess, false).await.unwrap();
        assert_eq!(offers.state(Offer::InternetAccess), OfferState::Off);
        assert!(offers.egress().is_none());
        assert!(egress.egress.clients().is_empty(), "the credentials ended");
        assert!(egress.egress.records_path(&id).is_file(), "the records stay");
        std::net::TcpListener::bind(listen).expect("the proxy let go of its port");
        // Off twice is still off.
        switch.set(Offer::InternetAccess, false).await.unwrap();
        assert_eq!(offers.state(Offer::InternetAccess), OfferState::Off);

        switch.set(Offer::InternetAccess, true).await.unwrap();
        let on = offers.state(Offer::InternetAccess);
        assert_eq!(on.detail(), Some(format!("the recording proxy listens on {listen}").as_str()), "{on:?}");
        tokio::net::TcpStream::connect(listen).await.expect("the proxy listens again");
        assert!(offers.egress().unwrap().egress.clients().is_empty(), "old credentials don't come back");
        assert_eq!(offers.egress().unwrap().egress.routes(), [route], "the route outlasts the switch");
        // On twice keeps the one proxy.
        switch.set(Offer::InternetAccess, true).await.unwrap();
        assert!(running(&offers.state(Offer::InternetAccess)));
        rt.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_choices_outlast_a_restart_and_win_over_the_config() {
        let data = temp_dir("choices");
        let port = free_port();
        // The config turns internet access on and says nothing of IPFS.
        let cfg = offer_config::Offers {
            internet_access: InternetAccessOffer {
                enabled: true,
                listen: Some(SocketAddr::from(([127, 0, 0, 1], port))),
                ..Default::default()
            },
            ipfs: IpfsConfig { kubo: Some(data.join("no-ipfs-here")), ..Default::default() },
            ..Default::default()
        };
        let offers = Offers::new();
        let rt = OfferRuntime::start(&cfg, inference(&data, &[]), &data, offers.clone());
        let switch = switch(&offers).await;
        switch.set(Offer::InternetAccess, false).await.unwrap();
        switch.set(Offer::Ipfs, true).await.unwrap();
        wait_for(&offers, Offer::Ipfs, failed_state).await;
        rt.stop().await;

        let saved = std::fs::read_to_string(data.join(crate::choices::FILE)).unwrap();
        assert_eq!(saved, "{\n  \"ipfs\": true,\n  \"internet-access\": false\n}\n");
        let offers = Offers::new();
        let rt = OfferRuntime::start(&cfg, inference(&data, &[]), &data, offers.clone());
        switch_ready(&offers).await;
        assert_eq!(offers.state(Offer::InternetAccess), OfferState::Off, "the page's choice wins");
        let ipfs = wait_for(&offers, Offer::Ipfs, failed_state).await;
        assert!(ipfs.detail().unwrap().contains("Kubo not found"), "IPFS starts with the defaults: {ipfs:?}");
        rt.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    async fn switch_ready(offers: &Offers) {
        switch(offers).await;
    }

    /// A Mac's VM offer: refused with the reason while the runner is
    /// missing, then running on Apple's Virtualization framework, stating
    /// isolation 3, with the proxy taking its sessions' traffic over vsock.
    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_mac_runs_vms_on_the_virtualization_framework() {
        let data = temp_dir("mac-vm");
        let kernel = data.join("Image");
        std::fs::write(&kernel, "kernel").unwrap();
        let port = free_port();
        let cfg = offer_config::Offers {
            vm: HostConfig { kernel: Some(kernel), ..Default::default() },
            internet_access: InternetAccessOffer {
                enabled: true,
                listen: Some(SocketAddr::from(([127, 0, 0, 1], port))),
                ..Default::default()
            },
            ..Default::default()
        };
        let offers = Offers::new();
        let rt = OfferRuntime::start(&cfg, inference(&data, &[]), &data, offers.clone());
        let switch = switch(&offers).await;
        let runner = vm_runner();
        let made_here = !runner.exists();
        if made_here {
            switch.set(Offer::Vm, true).await.unwrap();
            let vm = offers.state(Offer::Vm);
            assert!(vm.detail().unwrap().contains("the VM runner, 6529-ai-vm, is not at"), "{vm:?}");
            switch.set(Offer::Vm, false).await.unwrap();
            // A stand-in: the offer checks only that the file is there.
            std::fs::write(&runner, "#!/bin/sh\nexit 1\n").unwrap();
        }
        switch.set(Offer::Vm, true).await.unwrap();
        let vm = wait_for(&offers, Offer::Vm, running).await;
        assert!(vm.detail().unwrap().contains("Linux VMs on Apple's Virtualization framework"), "{vm:?}");
        let host = offers.host().unwrap();
        assert_eq!(host.isolation(Offer::Vm), Some(3));
        let e = offers.egress().unwrap();
        assert_eq!(e.sessions_listen, Some(SocketAddr::V4(SessionRange::DEFAULT.proxy())));
        let ia = offers.state(Offer::InternetAccess);
        assert!(ia.detail().unwrap().contains("over each VM's vsock"), "{ia:?}");
        rt.stop().await;
        if made_here {
            let _ = std::fs::remove_file(&runner);
        }
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_vm_and_hosting_offers_are_refused_where_no_backend_runs() {
        if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
            return;
        }
        let data = temp_dir("refused");
        let offers = Offers::new();
        let rt = OfferRuntime::start(&Default::default(), inference(&data, &[]), &data, offers.clone());
        let switch = switch(&offers).await;
        switch.set(Offer::Vm, true).await.unwrap();
        let vm = offers.state(Offer::Vm);
        // A system with no backend says so, whatever the config's settings.
        assert_eq!(vm.detail().unwrap(), offer_config::NOT_HERE);
        assert!(failed_state(&vm) && offers.host().is_none());
        // Turned off, it is off, and the choice says so.
        switch.set(Offer::Vm, false).await.unwrap();
        assert_eq!(offers.state(Offer::Vm), OfferState::Off);
        assert_eq!(crate::choices::Choices::load(&data).get(Offer::Vm), Some(false));
        rt.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    /// Windows' VM offer: refused with the reason while openvmm.exe or the
    /// guest kernel is missing, then running through OpenVMM, stating
    /// isolation 5, with the proxy taking its sessions' traffic over vsock.
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn windows_runs_vms_through_openvmm() {
        let data = temp_dir("win-vm");
        let kernel = data.join("vmlinux");
        let port = free_port();
        let cfg = offer_config::Offers {
            vm: HostConfig { kernel: Some(kernel.clone()), ..Default::default() },
            internet_access: InternetAccessOffer {
                enabled: true,
                listen: Some(SocketAddr::from(([127, 0, 0, 1], port))),
                ..Default::default()
            },
            ..Default::default()
        };
        let offers = Offers::new();
        let rt = OfferRuntime::start(&cfg, inference(&data, &[]), &data, offers.clone());
        let switch = switch(&offers).await;
        let openvmm = program_dir().join("openvmm.exe");
        let made_here = !openvmm.exists();
        if made_here {
            switch.set(Offer::Vm, true).await.unwrap();
            let vm = offers.state(Offer::Vm);
            assert!(vm.detail().unwrap().contains("OpenVMM, openvmm.exe, is not at"), "{vm:?}");
            switch.set(Offer::Vm, false).await.unwrap();
            // A stand-in: the offer checks only that the file is there.
            std::fs::write(&openvmm, "not a program").unwrap();
        }
        switch.set(Offer::Vm, true).await.unwrap();
        let vm = offers.state(Offer::Vm);
        assert!(vm.detail().unwrap().contains("the guest kernel is not at"), "{vm:?}");
        switch.set(Offer::Vm, false).await.unwrap();
        std::fs::write(&kernel, "kernel").unwrap();
        switch.set(Offer::Vm, true).await.unwrap();
        let vm = wait_for(&offers, Offer::Vm, running).await;
        assert!(vm.detail().unwrap().contains("Linux VMs through OpenVMM on Windows Hypervisor Platform"), "{vm:?}");
        let host = offers.host().unwrap();
        assert_eq!(host.isolation(Offer::Vm), Some(5));
        let e = offers.egress().unwrap();
        assert_eq!(e.sessions_listen, Some(SocketAddr::V4(SessionRange::DEFAULT.proxy())));
        let ia = offers.state(Offer::InternetAccess);
        assert!(ia.detail().unwrap().contains("over each VM's vsock"), "{ia:?}");
        rt.stop().await;
        if made_here {
            let _ = std::fs::remove_file(&openvmm);
        }
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn windows_says_what_its_sessions_lack() {
        let dir = temp_dir("win-missing");
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let kernel = dir.join("guest").join("0123456789abcdef").join("vmlinux");
        let why = missing_on_windows(&bin, Some(&kernel), Some(true)).unwrap();
        assert!(why.starts_with("OpenVMM, openvmm.exe, is not at"), "{why}");
        std::fs::write(bin.join("openvmm.exe"), "").unwrap();
        let why = missing_on_windows(&bin, Some(&kernel), Some(true)).unwrap();
        assert!(why.starts_with("the guest kernel is not at") && why.contains("vmlinux"), "{why}");
        let why = missing_on_windows(&bin, None, Some(true)).unwrap();
        assert!(why.contains("the Linux guest isn't on this computer"), "{why}");
        std::fs::create_dir_all(kernel.parent().unwrap()).unwrap();
        std::fs::write(&kernel, "").unwrap();
        assert_eq!(missing_on_windows(&bin, Some(&kernel), Some(true)), None);
        assert_eq!(missing_on_windows(&bin, Some(&kernel), None), None, "OpenVMM's own error says the rest");
        assert_eq!(missing_on_windows(&bin, Some(&kernel), Some(false)).as_deref(), Some(WHP_OFF));
        assert!(vsock_vms(Os::Windows) && vsock_vms(Os::Macos) && !vsock_vms(Os::Linux));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_guest_image_is_linked_into_the_images_folder_once_per_guest() {
        let dir = temp_dir("guest-image");
        let home = dir.join("guest").join("0123456789abcdef");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("rootfs.ext4"), "image one").unwrap();
        let files = |id: &str, home: &Path, bytes: u64| ai_api::guest::GuestFiles {
            id: id.into(),
            kernel: home.join("vmlinux"),
            rootfs: home.join("rootfs.ext4"),
            rootfs_bytes: bytes,
        };
        let images = dir.join("images");
        guest_image(&files("0123456789abcdef", &home, 9), &images).unwrap();
        assert_eq!(std::fs::read_to_string(images.join(GUEST_IMAGE)).unwrap(), "image one");
        // The same guest again: nothing to do, even with its file gone.
        std::fs::remove_dir_all(&home).unwrap();
        guest_image(&files("0123456789abcdef", &home, 9), &images).unwrap();
        assert_eq!(std::fs::read_to_string(images.join(GUEST_IMAGE)).unwrap(), "image one");
        // Another guest takes its place.
        let other = dir.join("guest").join("fedcba9876543210");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("rootfs.ext4"), "image two!").unwrap();
        guest_image(&files("fedcba9876543210", &other, 10), &images).unwrap();
        assert_eq!(std::fs::read_to_string(images.join(GUEST_IMAGE)).unwrap(), "image two!");
        assert!(!images.join(format!(".{GUEST_IMAGE}.part")).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Mac's or Windows' VM offer, turned on before the person agreed to
    /// the guest's download, fails with what to do. Once they agree, the
    /// offer waits while the guest downloads, says how far it got, and
    /// fails with the reason when the download does.
    #[cfg(any(windows, target_os = "macos"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_vm_offer_waits_for_the_linux_guest_and_says_why_it_failed() {
        let data = temp_dir("guest-wait");
        let offers = Offers::new();
        let pin = ai_api::guest::GuestPin::this_build().unwrap();
        let fetcher =
            ai_models::Fetcher::new(ai_api::guest::download_dir(&data), 0).unwrap().with_retry(1, Duration::ZERO);
        let guest = Arc::new(ai_api::guest::Guest::new(pin, &data, fetcher));
        offers.set_guest(Some(guest.clone()));
        let rt = OfferRuntime::start(&Default::default(), inference(&data, &[]), &data, offers.clone());
        let switch = switch(&offers).await;
        switch.set(Offer::Vm, true).await.unwrap();
        let vm = offers.state(Offer::Vm);
        assert!(failed_state(&vm), "{vm:?}");
        assert!(vm.detail().unwrap().contains("POST /ai/v1/guest"), "{vm:?}");

        // Agreed, with no registry and IPFS off: nowhere to download from.
        guest.accept().unwrap();
        switch.set(Offer::Vm, true).await.unwrap();
        let vm = wait_for(&offers, Offer::Vm, failed_state).await;
        let why = vm.detail().unwrap();
        assert!(why.contains("the IPFS offer is off, and [registry] in the config names no gateways"), "{why}");
        assert_eq!(offers.guest_view().unwrap().state, ai_api::guest::GuestState::Failed);
        rt.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn inference_stops_its_engines_and_starts_them_again() {
        let data = temp_dir("inference");
        let inference = inference(&data, &attached_model());
        let engines = inference.engines.clone();
        let offers = Offers::new();
        let rt = OfferRuntime::start(&Default::default(), inference, &data, offers.clone());
        let switch = switch(&offers).await;
        assert!(running(&offers.state(Offer::Inference)), "[[serve]] turns it on");
        let model = || engines.find("tiny").map(|h| h.state());
        for _ in 0..200 {
            if model() == Some(ai_engines::EngineState::Ready) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(model(), Some(ai_engines::EngineState::Ready));

        switch.set(Offer::Inference, false).await.unwrap();
        assert_eq!(offers.state(Offer::Inference), OfferState::Off);
        assert!(engines.handles().is_empty(), "no model is served");
        switch.set(Offer::Inference, true).await.unwrap();
        assert!(running(&offers.state(Offer::Inference)));
        for _ in 0..200 {
            if model() == Some(ai_engines::EngineState::Ready) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(model(), Some(ai_engines::EngineState::Ready));
        rt.stop().await;
        assert!(engines.handles().is_empty());
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn inference_with_no_model_fails_with_the_reason() {
        let data = temp_dir("nomodel");
        let offers = Offers::new();
        let rt = OfferRuntime::start(&Default::default(), inference(&data, &[]), &data, offers.clone());
        let switch = switch(&offers).await;
        assert_eq!(offers.state(Offer::Inference), OfferState::Off, "no [[serve]], no inference");
        switch.set(Offer::Inference, true).await.unwrap();
        assert_eq!(
            offers.state(Offer::Inference),
            OfferState::Failed { reason: "no model to serve: [[serve]] in the config lists none".into() }
        );
        rt.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    /// The stand-in `ipfs` from `examples/service_ipfs.rs`, which `cargo test`
    /// builds next to the test binary's folder.
    fn fake_ipfs() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let target = exe.parent().and_then(Path::parent).unwrap();
        let path = target.join("examples").join(if cfg!(windows) { "service_ipfs.exe" } else { "service_ipfs" });
        assert!(path.is_file(), "{} is missing; `cargo test` builds it", path.display());
        path
    }

    #[test]
    fn a_busy_port_does_not_count_as_a_daemon_start() {
        let repo = temp_dir("busy-port");
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = busy.local_addr().unwrap().port();
        let config = serde_json::json!({"Addresses": {"API": format!("/ip4/127.0.0.1/tcp/{port}")}});
        std::fs::write(repo.join("config"), config.to_string()).unwrap();
        let mut child = std::process::Command::new(fake_ipfs()).arg("daemon").env("IPFS_PATH", &repo).spawn().unwrap();
        let start = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(10) {
                let _ = child.kill();
                child.wait().unwrap();
                panic!("the daemon did not exit on a busy port");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let status = child.wait().unwrap();
        drop(busy);
        assert_eq!(status.code(), Some(2), "the API address is in use");
        assert!(!repo.join("starts").try_exists().unwrap());
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn kubo_is_started_stopped_and_started_again_with_its_repository() {
        async fn wait_for_collections(data: &Path, count: usize) {
            let path = data.join("ipfs").join("collections");
            tokio::time::timeout(Duration::from_secs(30), async {
                while std::fs::read_to_string(&path).unwrap_or_default().lines().count() < count {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("Kubo collects at each start");
        }

        let data = temp_dir("kubo");
        let ipfs = IpfsConfig {
            enabled: true,
            kubo: Some(fake_ipfs()),
            storage_gb: 1.0,
            api_port: Some(free_port()),
            gateway_port: Some(free_port()),
            swarm_port: Some(free_port()),
            ..Default::default()
        };
        let cfg = offer_config::Offers { ipfs, ..Default::default() };
        let offers = Offers::new();
        let rt = OfferRuntime::start(&cfg, inference(&data, &attached_model()), &data, offers.clone());
        let switch = switch(&offers).await;
        let up = wait_for(&offers, Offer::Ipfs, running).await;
        let detail = up.detail().unwrap();
        assert!(detail.contains("announcing nothing") && detail.contains("Kubo 0.38.1"), "{detail}");
        let ipfs = offers.ipfs().expect("the IPFS offer's pieces are there");
        assert_eq!(ipfs.pinner.limit(), 1_000_000_000);
        assert!(ipfs.client.version().await.is_ok());
        assert!(ipfs.filestore, "on unless the config turns it off");
        wait_for_collections(&data, 1).await;
        // Kubo exits while the offer stays on. Its supervisor starts it again.
        ipfs.client.shutdown().await.unwrap();
        wait_for_collections(&data, 2).await;
        // Kubo's API takes the secret the service keeps in the data folder,
        // and a call without it is refused.
        let secret = std::fs::read_to_string(data.join("keys").join("kubo-api.secret")).unwrap();
        let stranger = ai_storage::KuboClient::new(SocketAddr::from(([127, 0, 0, 1], cfg.ipfs.api_port.unwrap())));
        assert!(stranger.version().await.unwrap_err().is_unauthorized());
        assert_eq!(stranger.with_secret(secret.trim()).version().await.unwrap(), "0.38.1");
        assert!(running(&offers.state(Offer::Inference)));

        switch.set(Offer::Ipfs, false).await.unwrap();
        assert_eq!(offers.state(Offer::Ipfs), OfferState::Off);
        assert!(offers.ipfs().is_none());
        assert!(ipfs.client.version().await.is_err(), "Kubo stopped");
        assert!(data.join("ipfs").join("config").is_file(), "the repository stays");
        assert!(running(&offers.state(Offer::Inference)), "the other offers carry on");

        switch.set(Offer::Ipfs, true).await.unwrap();
        wait_for(&offers, Offer::Ipfs, running).await;
        assert!(offers.ipfs().unwrap().client.version().await.is_ok());
        wait_for_collections(&data, 3).await;
        rt.stop().await;
        assert!(offers.ipfs().is_none());
        let starts = std::fs::read_to_string(data.join("ipfs").join("starts")).unwrap();
        assert_eq!(starts.lines().count(), 3, "one repository, started three times");
        let collections = std::fs::read_to_string(data.join("ipfs").join("collections")).unwrap();
        assert_eq!(collections.lines().count(), 3, "one collection per start");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_pages_ipfs_settings_win_over_the_config_at_each_start() {
        let data = temp_dir("kubo-page");
        let ipfs = IpfsConfig {
            enabled: true,
            kubo: Some(fake_ipfs()),
            storage_gb: 1.0,
            api_port: Some(free_port()),
            gateway_port: Some(free_port()),
            swarm_port: Some(free_port()),
            ..Default::default()
        };
        let swarm_port = ipfs.swarm_port.unwrap();
        let cfg = offer_config::Offers { ipfs, ..Default::default() };
        let page = ai_api::ipfs::IpfsChoice { storage_gb: Some(2.5), announce: Some(true), ..Default::default() };
        ai_api::ipfs::save_choice(&data, &page).unwrap();
        let offers = Offers::new();
        let rt = OfferRuntime::start(&cfg, inference(&data, &[]), &data, offers.clone());
        let switch = switch(&offers).await;
        let up = wait_for(&offers, Offer::Ipfs, running).await;
        assert!(up.detail().unwrap().contains("announcing pins"), "{up:?}");
        assert!(up.detail().unwrap().contains(&format!("peers on port {swarm_port}")), "{up:?}");
        let running_ipfs = offers.ipfs().unwrap();
        assert_eq!((running_ipfs.pinner.limit(), running_ipfs.announce), (2_500_000_000, true));
        let config = || -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(data.join("ipfs").join("config")).unwrap()).unwrap()
        };
        let c = config();
        assert_eq!(c["Provide"]["Enabled"], true);
        assert_eq!(c["Swarm"]["RelayClient"]["Enabled"], true, "a computer behind a router can be reached");
        assert_eq!(c["Datastore"]["StorageMax"], "2500000000B");
        // The config's settings, unchanged, are what the page shows without
        // its own.
        let d = offers.ipfs_defaults();
        assert_eq!((d.storage_gb, d.announce, d.swarm_port), (1.0, false, swarm_port));

        // The page turns announcing off; the next start reads it.
        ai_api::ipfs::save_choice(&data, &ai_api::ipfs::IpfsChoice { announce: Some(false), ..Default::default() })
            .unwrap();
        switch.set(Offer::Ipfs, false).await.unwrap();
        switch.set(Offer::Ipfs, true).await.unwrap();
        let up = wait_for(&offers, Offer::Ipfs, running).await;
        assert!(up.detail().unwrap().contains("announcing nothing"), "{up:?}");
        assert_eq!(offers.ipfs().unwrap().pinner.limit(), 1_000_000_000, "the config's limit again");
        let c = config();
        assert_eq!(
            (c["Provide"]["Enabled"].clone(), c["Swarm"]["RelayClient"]["Enabled"].clone()),
            (serde_json::json!(false), serde_json::json!(false))
        );

        // A file that can't be read leaves the config's settings.
        std::fs::write(data.join(ai_api::ipfs::IPFS_FILE), "{\"storageGb\": 0}").unwrap();
        switch.set(Offer::Ipfs, false).await.unwrap();
        switch.set(Offer::Ipfs, true).await.unwrap();
        wait_for(&offers, Offer::Ipfs, running).await;
        assert_eq!(offers.ipfs().unwrap().pinner.limit(), 1_000_000_000);
        rt.stop().await;
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn turning_announcing_off_on_the_page_drops_the_configs_addresses() {
        let cfg = IpfsConfig {
            announce: true,
            announce_addrs: vec!["/ip4/198.51.100.9/tcp/4001".into()],
            ..Default::default()
        };
        let off = with_choice(&cfg, &ai_api::ipfs::IpfsChoice { announce: Some(false), ..Default::default() });
        assert!(!off.announce && off.announce_addrs.is_empty());
        off.check_on().unwrap();
        let kept = with_choice(&cfg, &ai_api::ipfs::IpfsChoice { storage_gb: Some(3.0), ..Default::default() });
        assert_eq!((kept.storage_gb, kept.announce, kept.announce_addrs.len()), (3.0, true, 1));
    }

    #[test]
    fn the_running_offer_names_its_isolation() {
        let range = SessionRange::DEFAULT;
        let proxy = range.proxy();
        let fc = HostConfig { backend: Some(Isolation::Firecracker), max_sessions: 3, ..Default::default() };
        assert_eq!(
            running_detail(&fc, range, proxy),
            "up to 3 sessions in Firecracker microVMs, on KVM, in 10.65.0.0/16; their traffic goes to 10.65.255.254:3128"
        );
        let ov = HostConfig { backend: Some(Isolation::Openvmm), max_sessions: 2, ..Default::default() };
        assert_eq!(
            running_detail(&ov, range, proxy),
            "up to 2 sessions in Linux VMs through OpenVMM on Windows Hypervisor Platform, with no network device; \
             their traffic goes over each VM's vsock to the proxy, as 10.65.255.254:3128"
        );
        let vz = HostConfig { backend: Some(Isolation::Vz), max_sessions: 2, ..Default::default() };
        assert_eq!(
            running_detail(&vz, range, proxy),
            "up to 2 sessions in Linux VMs on Apple's Virtualization framework, with no network device; their \
             traffic goes over each VM's vsock to the proxy, as 10.65.255.254:3128"
        );
        let gvisor = HostConfig { backend: Some(Isolation::Gvisor), ..Default::default() };
        assert!(
            running_detail(&gvisor, range, proxy).starts_with("up to 4 sessions in gVisor, on its systrap platform, ")
        );
    }
}
