//! The inference offer: fetches the models in `[[serve]]` and
//! `served.json` that are missing, starts their engines, and stops them
//! all when the offer is turned off. It starts the same way at every start
//! of the service and every time the page turns it on.
//!
//! A catalog model's files come from the catalog's URLs. A registry
//! model's manifest says what to fetch and how to run it, so its engine is
//! listed only once the manifest is read.
//!
//! Before it fetches a model or starts its engine, the offer checks that
//! the model fits this computer's memory beside the models started before
//! it (fit.rs). One that doesn't stays served and isn't started, and its
//! reason shows in the page, until the person stops another model or
//! starts it anyway.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ai_api::registry::{Lookup, Registry};
use ai_api::Offers;
use ai_engines::launch::{draft_files, Draft};
use ai_engines::speed::{self, Device, SLOT_STEPS};
use ai_engines::{default_threads, launch_for, EngineBins, EngineState, Engines, Launch, Secret, ServeOptions, Slot};
use ai_models::{gb, gguf, Catalog, CatalogEntry, Fetcher, Progress, Shape};
use ai_types::{Engine, Modality};
use tokio::sync::{oneshot, watch, Semaphore};
use tokio::task::JoinHandle;

use crate::config::{Serve, SpeedConfig};
use crate::fit::{Fit, Need, TooBig};
use crate::guard;
use crate::served::Served;

/// How long a registry model whose index or manifest can't be read waits
/// before the next try.
const RETRY: Duration = Duration::from_secs(60);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // The data stays whole between statements.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What starting the engines needs, kept for each start.
pub struct Inference {
    pub engines: Engines,
    /// The catalog's models, smallest first, so the small models serve
    /// while the large ones fetch.
    serves: Vec<(Serve, CatalogEntry)>,
    /// `[[serve]]` entries the catalog lacks, which the registry has.
    registry_serves: Vec<Serve>,
    /// The registry models chosen in the page, from `served.json`.
    served: Mutex<Served>,
    /// Every model `[[serve]]` names, and every catalog ID.
    config_names: HashSet<String>,
    catalog_ids: HashSet<String>,
    registry: Option<Arc<Registry>>,
    offers: Arc<Offers>,
    fetcher: Arc<Fetcher>,
    downloads: Arc<Semaphore>,
    bins: EngineBins,
    run_dir: PathBuf,
    halving: Option<guard::Halving>,
    memory_bytes: u64,
    gpu_bytes: u64,
    nvidia_gpus: Vec<u64>,
    engines_refused: Option<String>,
    fit: Arc<Fit>,
    /// Where draft models come from.
    drafts: Arc<Drafts>,
    /// The lock on each catalog model's files.
    fetch_gates: FetchGates,
    /// The config's switches for llama.cpp's speed, and the device whose
    /// defaults apply.
    speed: SpeedConfig,
    device: Device,
    /// Whether the engines run as on a Mac, where the service gives a chat
    /// model its context: this program's own system, but in a test.
    mac: bool,
    pytorch: PyTorchSettings,
}

/// The tasks one start made: each model's preparation, by model, and the
/// restarts that follow the guard.
pub struct Running {
    tasks: HashMap<String, JoinHandle<()>>,
    others: Vec<JoinHandle<()>>,
    /// The models whose engines run on the CPU, which the guard restarts.
    cpu: Arc<Mutex<Vec<String>>>,
    /// The served models not started because they don't fit, in the order
    /// they were checked.
    held: Arc<Mutex<Vec<String>>>,
}

/// How the service serves pytorch models: `[engines] pytorch_image`, the
/// image their sessions boot, `pytorch_timeout_secs`, how long one request
/// may run, and the VM offer's memory for one session, which each model's
/// session takes and the fit check counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PyTorchSettings {
    pub image: String,
    pub request_timeout: Duration,
    pub session_bytes: u64,
}

impl Default for PyTorchSettings {
    fn default() -> Self {
        PyTorchSettings {
            image: "pytorch".into(),
            request_timeout: Duration::from_secs(600),
            session_bytes: ai_engines::launch::PYTORCH_SESSION_BYTES,
        }
    }
}

/// What [`Inference::new`] needs beside the config's `[[serve]]`.
pub struct Setup {
    pub engines: Engines,
    pub catalog: Catalog,
    pub registry: Option<Arc<Registry>>,
    pub offers: Arc<Offers>,
    pub served: Served,
    pub fetcher: Arc<Fetcher>,
    pub downloads: Arc<Semaphore>,
    pub bins: EngineBins,
    pub run_dir: PathBuf,
    pub halving: Option<guard::Halving>,
    /// The computer's memory in bytes, from the probe; 0 when unknown.
    pub memory_bytes: u64,
    /// The memory a Mac's GPU may use, from the probe; 0 when unknown or
    /// on any other computer.
    pub gpu_bytes: u64,
    /// Each NVIDIA GPU's memory, by its CUDA index, from the probe; empty
    /// without one. vLLM runs only beside one, on Linux.
    pub nvidia_gpus: Vec<u64>,
    /// Why this computer's processor can run no engine, from
    /// `ai_probe::engines_cant_run`: every model with a local engine then
    /// fails with it, before anything is fetched, and nothing restarts.
    pub engines_refused: Option<String>,
    /// The fit check, with this computer's budget for models.
    pub fit: Fit,
    pub pytorch: PyTorchSettings,
    /// The config's `[speed]`.
    pub speed: SpeedConfig,
    /// Where llama.cpp computes on this computer, as the benchmark's
    /// defaults tell computers apart.
    pub device: Device,
}

impl Inference {
    pub fn new(serve: &[Serve], s: Setup) -> Inference {
        let mut serves = Vec::new();
        let mut registry_serves = Vec::new();
        for item in serve {
            match s.catalog.get(&item.model) {
                Some(e) => serves.push((item.clone(), e.clone())),
                None if s.registry.is_some() => registry_serves.push(item.clone()),
                None => {}
            }
        }
        serves.sort_by_key(|(_, e)| e.total_bytes());
        let fetch_gates = FetchGates::default();
        let drafts = Drafts {
            catalog: s.catalog.models.iter().map(|m| (m.model.id.clone(), m.clone())).collect(),
            registry: s.registry.clone(),
            fetcher: s.fetcher.clone(),
            offers: s.offers.clone(),
            downloads: s.downloads.clone(),
            gates: fetch_gates.clone(),
        };
        Inference {
            engines: s.engines,
            serves,
            registry_serves,
            served: Mutex::new(s.served),
            config_names: serve.iter().map(|x| x.model.clone()).collect(),
            catalog_ids: s.catalog.models.iter().map(|m| m.model.id.clone()).collect(),
            registry: s.registry,
            offers: s.offers,
            fetcher: s.fetcher,
            downloads: s.downloads,
            bins: s.bins,
            run_dir: s.run_dir,
            halving: s.halving,
            memory_bytes: s.memory_bytes,
            gpu_bytes: s.gpu_bytes,
            nvidia_gpus: s.nvidia_gpus,
            engines_refused: s.engines_refused,
            fit: Arc::new(s.fit),
            drafts: Arc::new(drafts),
            fetch_gates,
            speed: s.speed,
            device: s.device,
            mac: cfg!(target_os = "macos"),
            pytorch: s.pytorch,
        }
    }

    /// Gives the offer engine programs of a test's own, and the fit check
    /// and engine flags of `machine`, which the test replays.
    #[cfg(test)]
    pub fn set_for_test(&mut self, bins: EngineBins, machine: &ai_types::MachineProfile) {
        self.bins = bins;
        self.fit = Arc::new(Fit::new(machine));
        self.mac = machine.os == ai_types::Os::Macos && machine.unified_memory;
        self.memory_bytes = machine.memory_bytes;
        self.gpu_bytes =
            machine.gpus.iter().find(|g| g.vendor == ai_types::GpuVendor::Apple).map_or(0, |g| g.memory_bytes);
        self.nvidia_gpus = nvidia_gpus(machine);
    }

    /// The fit check, which sessions' GPU grants hold memory in too, and
    /// which `GET /metrics` reads.
    pub fn fit(&self) -> Arc<Fit> {
        self.fit.clone()
    }

    /// The GPUs `[[serve]]` places models on with `gpus`, as its entries
    /// name them.
    pub fn placed_gpus(&self) -> Vec<String> {
        let entries = self.serves.iter().map(|(s, _)| s).chain(&self.registry_serves);
        let mut out: Vec<String> = entries
            .filter_map(|s| s.gpus.as_deref())
            .flat_map(|g| g.split(',').map(|d| d.trim().to_string()))
            .filter(|d| !d.is_empty())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// How many models `[[serve]]` and `served.json` list.
    pub fn models(&self) -> usize {
        self.serves.len() + self.page_serves().len() + self.registry_serves.len()
    }

    /// The registry models chosen in the page that the config doesn't name.
    fn page_serves(&self) -> Vec<Serve> {
        if self.registry.is_none() {
            return Vec::new();
        }
        let served = lock(&self.served);
        served.names().iter().filter(|n| !self.config_names.contains(*n)).map(|n| Serve::named(n)).collect()
    }

    /// Starts preparing every model; each engine starts once its files are
    /// checked.
    pub fn start(&self) -> Result<Running, String> {
        if self.models() == 0 {
            return Err(match self.registry {
                None => "no model to serve: [[serve]] in the config lists none".into(),
                Some(_) => "no model to serve: [[serve]] in the config lists none; serve one from the registry".into(),
            });
        }
        let mut running = Running {
            tasks: HashMap::new(),
            others: Vec::new(),
            cpu: Arc::new(Mutex::new(Vec::new())),
            held: Arc::new(Mutex::new(Vec::new())),
        };
        for (serve, entry) in &self.serves {
            if let Err(e) = self.start_catalog(&mut running, serve, entry) {
                for (_, t) in running.tasks {
                    t.abort();
                }
                return Err(e);
            }
        }
        let registry: Vec<Serve> = self.registry_serves.iter().cloned().chain(self.page_serves()).collect();
        let turns = Turn::chain(registry.len());
        for (serve, turn) in registry.into_iter().zip(turns) {
            self.start_registry(&mut running, serve, turn);
        }
        if let Some(h) = &self.halving {
            let restarts = restart_on_pressure(self.engines.clone(), h.backing_off.clone(), running.cpu.clone());
            running.others.push(tokio::spawn(restarts));
        }
        Ok(running)
    }

    /// Starts preparing one catalog model, once it fits beside the models
    /// started before it. One that doesn't is held, with its reason.
    fn start_catalog(&self, running: &mut Running, serve: &Serve, entry: &CatalogEntry) -> Result<(), String> {
        let m = &entry.model;
        // A model served elsewhere, or by an engine that can't start here,
        // takes no memory here.
        let here = serve.url.is_none() && m.engine != Engine::Upstream && self.launcher().missing(m.engine).is_none();
        let force = serve.gpus.is_some() || serve.start_anyway || self.anyway(&m.id);
        if here {
            let shape = ai_models::model_shape(m, &self.fetcher.model_dir(&m.id));
            let need = self.launcher().need(entry, serve, shape.as_ref());
            if let Err(too_big) = self.fit.admit(&m.id, need, force, |n| failed(&self.engines, n)) {
                let how = "add start_anyway = true to its [[serve]] entry to start it anyway";
                hold(&self.offers, &running.held, &m.id, &too_big, how);
                return Ok(());
            }
        }
        self.offers.set_not_started(&m.id, None);
        let slot = match self.engines.add(&m.id, m.modality, m.engine, entry.capabilities.clone()) {
            Ok(slot) => slot,
            Err(e) => {
                self.fit.release(&m.id);
                return Err(e);
            }
        };
        // Engines on GPUs barely use the CPU, and restarting one reloads
        // a large model from disk, the opposite of backing off. vLLM runs
        // on GPUs alone.
        if serve.gpus.is_none()
            && serve.url.is_none()
            && !matches!(m.engine, Engine::Upstream | Engine::Vllm | Engine::Mlx)
        {
            lock(&running.cpu).push(m.id.clone());
        }
        let job = Job {
            slot,
            entry: entry.clone(),
            serve: serve.clone(),
            fetcher: self.fetcher.clone(),
            downloads: self.downloads.clone(),
            launcher: self.launcher(),
            force,
            gates: self.fetch_gates.clone(),
            held: running.held.clone(),
        };
        running.tasks.insert(m.id.clone(), tokio::spawn(job.run()));
        Ok(())
    }

    /// Whether the person chose to start `name` even though it doesn't fit.
    fn anyway(&self, name: &str) -> bool {
        lock(&self.served).anyway(name)
    }

    fn launcher(&self) -> Launcher {
        Launcher {
            bins: self.bins.clone(),
            run_dir: self.run_dir.clone(),
            halving: self.halving.clone(),
            memory_bytes: self.memory_bytes,
            gpu_bytes: self.gpu_bytes,
            nvidia_gpus: self.nvidia_gpus.clone(),
            engines_refused: self.engines_refused.clone(),
            mac: self.mac,
            offers: self.offers.clone(),
            pytorch: self.pytorch.clone(),
            drafts: self.drafts.clone(),
            speed: self.speed,
            device: self.device,
            fit: self.fit.clone(),
            engines: self.engines.clone(),
        }
    }

    fn start_registry(&self, running: &mut Running, serve: Serve, turn: Turn) {
        let Some(registry) = self.registry.clone() else { return };
        if serve.gpus.is_none() && !lock(&running.cpu).contains(&serve.model) {
            lock(&running.cpu).push(serve.model.clone());
        }
        let name = serve.model.clone();
        let config = self.config_names.contains(&name);
        let job = RegistryJob {
            engines: self.engines.clone(),
            registry,
            offers: self.offers.clone(),
            force: serve.start_anyway || self.anyway(&name),
            serve,
            launcher: self.launcher(),
            fit: self.fit.clone(),
            turn,
            held: running.held.clone(),
            config,
        };
        running.tasks.insert(name, tokio::spawn(job.run()));
    }

    /// Why the page may not serve `name`, or stop serving it: the config
    /// decides for a model `[[serve]]` names or the catalog has.
    pub fn refuse_change(&self, name: &str) -> Option<String> {
        if self.config_names.contains(name) {
            Some(format!("{name} is listed under [[serve]] in the config; change it there"))
        } else if self.catalog_ids.contains(name) {
            Some(format!("the catalog has a model named {name}; serve it through [[serve]] in the config"))
        } else {
            None
        }
    }

    /// Whether `name` is a catalog model's ID, which the registry's
    /// routes never start.
    pub fn in_catalog(&self, name: &str) -> bool {
        self.catalog_ids.contains(name)
    }

    /// Keeps the page's choice to serve `name` or not in `served.json`.
    pub fn choose(&self, name: &str, on: bool) -> Result<(), String> {
        lock(&self.served).set(name, on)
    }

    /// Keeps the choice to start `name` even though it doesn't fit, in
    /// `start-anyway.json`.
    pub fn choose_anyway(&self, name: &str) -> Result<(), String> {
        lock(&self.served).set_anyway(name, true)
    }

    /// Whether a registry model of `bytes` fits beside the models started
    /// now, but itself, with the working memory its engine would hold: from
    /// its header when its files are here, else estimated. A model whose
    /// manifest can't be read now counts its files alone.
    pub async fn fits(&self, name: &str, bytes: u64) -> Result<(), TooBig> {
        let need = match &self.registry {
            Some(registry) => match registry.entry(name, self.offers.ipfs().as_deref()).await {
                Ok(entry) => {
                    let shape = read_shape(&entry, registry.model_dir(name)).await;
                    let serve = self.registry_serves.iter().find(|s| s.model == name).cloned();
                    self.launcher().need(&entry, &serve.unwrap_or_else(|| Serve::named(name)), shape.as_ref())
                }
                Err(_) => Need::files(bytes),
            },
            None => Need::files(bytes),
        };
        self.fit.check(name, need, |n| failed(&self.engines, n))
    }

    /// Serves one more registry model while the offer runs, or starts
    /// again one that wasn't started. The fit check runs again first.
    pub fn start_one(&self, running: &mut Running, name: &str) {
        let busy = running.tasks.get(name).is_some_and(|t| !t.is_finished());
        if !busy && self.engines.find(name).is_none() {
            lock(&running.held).retain(|n| n != name);
            let serve = self.registry_serves.iter().find(|s| s.model == name).cloned();
            self.start_registry(running, serve.unwrap_or_else(|| Serve::named(name)), Turn::alone());
        }
    }

    /// Checks again the models not started for want of memory, in the
    /// order they were checked, and starts each that fits now.
    pub fn start_held(&self, running: &mut Running) {
        let names = std::mem::take(&mut *lock(&running.held));
        let mut registry = Vec::new();
        for name in names {
            if let Some((serve, entry)) = self.serves.iter().find(|(s, _)| s.model == name) {
                if let Err(e) = self.start_catalog(running, serve, entry) {
                    log::error!("{name}: {e}");
                }
            } else if let Some(serve) = self.registry_serves.iter().find(|s| s.model == name) {
                registry.push(serve.clone());
            } else if self.page_serves().iter().any(|s| s.model == name) {
                registry.push(Serve::named(&name));
            } else {
                self.offers.set_not_started(&name, None);
            }
        }
        let turns = Turn::chain(registry.len());
        for (serve, turn) in registry.into_iter().zip(turns) {
            self.start_registry(running, serve, turn);
        }
    }

    /// Stops one registry model while the offer runs: its fetch, then its
    /// engine. A fetch stopped here resumes from where it got.
    pub async fn stop_one(&self, running: &mut Running, name: &str) {
        if let Some(t) = running.tasks.remove(name) {
            t.abort();
            let _ = t.await;
        }
        lock(&running.cpu).retain(|n| n != name);
        lock(&running.held).retain(|n| n != name);
        self.engines.remove(name).await;
        self.fit.release(name);
        self.offers.set_not_started(name, None);
    }

    /// Stops preparing, stops every engine and forgets the models, so the
    /// API serves none until the next start. A download stopped here
    /// resumes from where it got.
    pub async fn stop(&self, running: Running) {
        for t in running.tasks.into_values().chain(running.others) {
            t.abort();
            let _ = t.await;
        }
        self.engines.stop_all().await;
        self.fit.clear();
        self.offers.clear_not_started();
    }
}

/// Whether `name`'s engine failed, so it holds no memory.
fn failed(engines: &Engines, name: &str) -> bool {
    engines.find(name).is_some_and(|h| h.state() == EngineState::Failed)
}

/// Keeps `name` served and not started, and says why in the log and in
/// the page.
fn hold(offers: &Offers, held: &Mutex<Vec<String>>, name: &str, too_big: &TooBig, how: &str) {
    let words = too_big.words();
    log::warn!("{name}: not started: {words}; {how}");
    offers.set_not_started(name, Some(words));
    let mut held = lock(held);
    if !held.iter().any(|n| n == name) {
        held.push(name.to_string());
    }
}

/// A registry model's turn at the fit check: after the model listed before
/// it, so the models are counted in the order they are listed, whichever
/// manifest comes first. A model whose manifest can't be read gives its
/// turn up while it waits to try again, so it holds up no other.
struct Turn {
    /// Ends when the model before has had its turn.
    before: Option<oneshot::Receiver<()>>,
    /// Dropped when this model has had its turn.
    done: Option<oneshot::Sender<()>>,
}

impl Turn {
    /// One turn for each of `n` models, in order.
    fn chain(n: usize) -> Vec<Turn> {
        let mut turns = Vec::with_capacity(n);
        let mut before = None;
        for _ in 0..n {
            let (done, next) = oneshot::channel();
            turns.push(Turn { before: before.take(), done: Some(done) });
            before = Some(next);
        }
        turns
    }

    /// A turn that waits for no other model.
    fn alone() -> Turn {
        Turn { before: None, done: None }
    }

    async fn wait(&mut self) {
        if let Some(before) = self.before.take() {
            // An error means the model before ended or gave its turn up.
            let _ = before.await;
        }
    }

    /// Ends this model's turn, after the model before had its own.
    async fn pass(&mut self) {
        self.wait().await;
        self.done.take();
    }
}

/// What starting an engine needs once its files are checked.
#[derive(Clone)]
struct Launcher {
    bins: EngineBins,
    run_dir: PathBuf,
    halving: Option<guard::Halving>,
    memory_bytes: u64,
    gpu_bytes: u64,
    nvidia_gpus: Vec<u64>,
    engines_refused: Option<String>,
    mac: bool,
    /// For a pytorch model, whose session the VM offer runs.
    offers: Arc<Offers>,
    pytorch: PyTorchSettings,
    drafts: Arc<Drafts>,
    speed: SpeedConfig,
    device: Device,
    /// The fit check, which counts a model again with its draft and its
    /// slots before its engine starts.
    fit: Arc<Fit>,
    engines: Engines,
}

/// One lock for each catalog model's files, which a served model's fetch
/// and a draft's fetch both take, so two fetches of one model never write
/// its files at once. The registry has its own lock for each model.
#[derive(Clone, Default)]
struct FetchGates(Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>);

impl FetchGates {
    async fn enter(&self, id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = lock(&self.0).entry(id.to_string()).or_default().clone();
        gate.lock_owned().await
    }
}

/// Where a draft model's files come from: the catalog, else the registry.
struct Drafts {
    catalog: HashMap<String, CatalogEntry>,
    registry: Option<Arc<Registry>>,
    fetcher: Arc<Fetcher>,
    offers: Arc<Offers>,
    downloads: Arc<Semaphore>,
    gates: FetchGates,
}

impl Drafts {
    /// The draft model `name`'s files, fetched when missing and checked as
    /// a served model's are. `sha256` is the SHA-256 its `model` file must
    /// have, for a draft the benchmark kept: a registry index of the
    /// config's own can give the name to another model.
    async fn get(
        &self,
        name: &str,
        sha256: Option<&str>,
        report: &(dyn Fn(&Progress) + Send + Sync),
    ) -> Result<Draft, String> {
        let (entry, dir) = match (self.catalog.get(name), &self.registry) {
            (Some(e), _) => {
                // The gate first: a fetch never holds a permit while it waits.
                let _gate = self.gates.enter(name).await;
                let _permit = self.downloads.acquire().await.map_err(|e| e.to_string())?;
                let dir = self.fetcher.ensure(&e.model, report).await.map_err(|e| e.to_string())?;
                (e.clone(), dir)
            }
            (None, Some(registry)) => registry.fetch(name, self.offers.ipfs(), report).await?,
            (None, None) => return Err(format!("{name} is not in the catalog, and the config names no registry")),
        };
        if entry.model.engine != Engine::LlamaCpp {
            return Err(format!("{name} isn't a llama.cpp model"));
        }
        let file = entry.file("model").ok_or_else(|| format!("{name} has no \"model\" file"))?;
        if let Some(want) = sha256 {
            if !file.sha256.eq_ignore_ascii_case(want) {
                return Err(format!("{name}'s model file is not the one the benchmark ran: SHA-256 {}", file.sha256));
            }
        }
        check_gguf(&entry, &dir).await?;
        let shape = read_shape(&entry, dir.clone()).await.and_then(|s| s.gguf().copied());
        Ok(Draft { name: name.to_string(), model: dir.join(&file.name), bytes: entry.total_bytes(), shape })
    }
}

/// What the service passes llama-server for speed, settled once the
/// model's files are here ([`Launcher::tune`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Tuning {
    draft: Option<Draft>,
    kv_cache: Option<String>,
    cache_reuse: Option<u32>,
    slots: Option<u32>,
}

impl Tuning {
    fn apply(&self, opts: &mut ServeOptions) {
        opts.draft = self.draft.clone();
        opts.kv_cache = self.kv_cache.clone();
        opts.cache_reuse = self.cache_reuse;
        opts.slots = self.slots;
    }

    /// The settings in the words of the log, such as "the draft model
    /// qwen3-0.6b, a q8_0 KV cache, 8 slots".
    fn words(&self) -> String {
        let mut parts = Vec::new();
        if let Some(d) = &self.draft {
            parts.push(format!("the draft model {}", d.name));
        }
        if let Some(t) = &self.kv_cache {
            parts.push(format!("a {t} KV cache"));
        }
        if let Some(n) = self.cache_reuse {
            parts.push(format!("prompt reuse from {n} tokens"));
        }
        if let Some(n) = self.slots {
            parts.push(format!("{n} slots"));
        }
        parts.join(", ")
    }
}

/// Each NVIDIA GPU's memory in `machine`, in the probe's order, which is
/// the CUDA index's.
pub fn nvidia_gpus(machine: &ai_types::MachineProfile) -> Vec<u64> {
    machine.gpus.iter().filter(|g| g.vendor == ai_types::GpuVendor::Nvidia).map(|g| g.memory_bytes).collect()
}

/// A llama.cpp model's shape from its GGUF headers in `dir`, or a vLLM
/// model's from its config.json, read off the async threads; None until
/// its files are here.
async fn read_shape(entry: &CatalogEntry, dir: PathBuf) -> Option<Shape> {
    if !has_shape(entry.model.engine) {
        return None;
    }
    let model = entry.model.clone();
    tokio::task::spawn_blocking(move || ai_models::model_shape(&model, &dir)).await.ok().flatten()
}

/// Whether a model's files tell its engine's working memory: a llama.cpp
/// model's GGUF headers, a vLLM or MLX model's config.json.
fn has_shape(engine: Engine) -> bool {
    matches!(engine, Engine::LlamaCpp | Engine::Vllm | Engine::Mlx)
}

impl Launcher {
    /// The flags the service passes the engine of `serve`, for the model `id`.
    fn options(&self, serve: &Serve, id: &str) -> ServeOptions {
        ServeOptions {
            gpus: serve.gpus.clone(),
            context: serve.context,
            parallel: serve.parallel,
            args: serve.args.clone(),
            work_dir: Some(self.run_dir.join(id)),
            memory_bytes: (self.memory_bytes > 0).then_some(self.memory_bytes),
            gpu_bytes: (self.gpu_bytes > 0).then_some(self.gpu_bytes),
            nvidia_gpus: self.nvidia_gpus.clone(),
            session_bytes: Some(self.pytorch.session_bytes),
            ..ServeOptions::default()
        }
    }

    /// What `entry` takes when `serve` serves it: its files, and what its
    /// engine holds beside them with those flags (`ai_engines::launch::working`).
    /// `shape` is from a llama.cpp model's headers or a vLLM model's
    /// config.json, once they are here. It counts the KV cache's type from
    /// the start; before its engine starts, the service counts it again
    /// with its draft and its slots ([`Launcher::tune`]).
    fn need(&self, entry: &CatalogEntry, serve: &Serve, shape: Option<&Shape>) -> Need {
        let t = Tuning { kv_cache: self.wanted(entry, serve).and_then(|w| w.kv_cache), ..Tuning::default() };
        self.need_tuned(entry, serve, shape, &t)
    }

    /// The speed settings the config and the defaults choose for a
    /// llama.cpp chat model (`ai_engines::speed`); None for any other.
    fn wanted(&self, entry: &CatalogEntry, serve: &Serve) -> Option<speed::Speed> {
        let m = &entry.model;
        if m.engine != Engine::LlamaCpp || m.modality != Modality::Chat {
            return None;
        }
        let sha = entry.file("model").map(|f| f.sha256.as_str());
        Some(speed::resolve(sha, self.device, &serve.switches(&self.speed)))
    }

    /// What `entry` takes with the speed settings `t`: a draft model's files
    /// with its own, and the draft's cache, the cache's type and the slots
    /// in its working memory.
    fn need_tuned(&self, entry: &CatalogEntry, serve: &Serve, shape: Option<&Shape>, t: &Tuning) -> Need {
        let mut opts = self.options(serve, &entry.model.id);
        t.apply(&mut opts);
        let working = ai_engines::launch::working_on(entry, &opts, shape, self.mac);
        Need { files: entry.total_bytes() + draft_files(&opts), working: working.bytes }
    }

    /// Settles what the service passes llama-server for speed for a chat
    /// model whose files are in `dir` (`ai_engines::speed`), and counts the
    /// model again with it, by its headers. A draft model that is missing,
    /// can't be fetched or doesn't fit is left out, and the model starts
    /// without it. Slots are sized from the room unless the model starts
    /// anyway (`force`), which the check doesn't hold to the room. Err when
    /// the model doesn't fit even without them, and doesn't start anyway.
    async fn tune(
        &self,
        slot: &Slot,
        entry: &CatalogEntry,
        serve: &Serve,
        dir: &Path,
        force: bool,
    ) -> Result<Tuning, TooBig> {
        let Some(want) = self.wanted(entry, serve) else { return Ok(Tuning::default()) };
        let id = &entry.model.id;
        let mut t = Tuning { kv_cache: want.kv_cache, cache_reuse: want.cache_reuse, ..Tuning::default() };
        let shape = read_shape(entry, dir.to_path_buf()).await;
        let failed = |n: &str| failed(&self.engines, n);
        if let Some(name) = &want.draft {
            slot.preparing(format!("checking its draft model, {name}"));
            match self.drafts.get(name, want.draft_sha256.as_deref(), &reporter(slot, id)).await {
                Ok(d) => t.draft = Some(d),
                Err(e) => log::warn!("{id}: starting without the draft model {name}: {e}"),
            }
        }
        if let Some(d) = &t.draft {
            let need = self.need_tuned(entry, serve, shape.as_ref(), &t);
            if let Err(too_big) = self.fit.admit(id, need, force, failed) {
                log::warn!("{id}: starting without the draft model {}: {}", d.name, too_big.words());
                t.draft = None;
            }
        }
        let sized = want.size_slots && !force && serve.gpus.is_none();
        let needs: Vec<(u32, Need)> = if sized {
            SLOT_STEPS
                .iter()
                .map(|&n| (n, self.need_tuned(entry, serve, shape.as_ref(), &Tuning { slots: Some(n), ..t.clone() })))
                .collect()
        } else {
            Vec::new()
        };
        if sized {
            let n = self.fit.admit_largest(id, &needs, failed)?;
            t.slots = (n > 4).then_some(n);
        } else {
            let need = self.need_tuned(entry, serve, shape.as_ref(), &t);
            self.fit.admit(id, need, force, failed)?;
        }
        let words = t.words();
        if !words.is_empty() {
            log::info!("{id}: llama-server with {words}");
        }
        Ok(t)
    }

    /// Starts the engine for `entry` from the files in `dir`, once a
    /// llama.cpp model's GGUF headers agree with the pinned llama.cpp.
    /// `force` says the model starts whether it fits or not. Err, with the
    /// slot dropped, when the fit check holds the model back once its
    /// headers and speed settings are counted ([`Launcher::tune`]).
    async fn run(self, slot: Slot, entry: CatalogEntry, serve: Serve, dir: PathBuf, force: bool) -> Result<(), TooBig> {
        let id = entry.model.id.clone();
        if entry.model.engine == Engine::PyTorch {
            self.run_pytorch(slot, entry, dir).await;
            return Ok(());
        }
        if entry.model.engine == Engine::LlamaCpp {
            slot.preparing("checking its GGUF headers");
            if let Err(e) = check_gguf(&entry, &dir).await {
                log::error!("{id}: {e}");
                slot.fail(e);
                return Ok(());
            }
            log::info!("{id}: tensor layout matches llama.cpp {}", gguf::LLAMA_CPP_TAG);
        }
        let tuning = self.tune(&slot, &entry, &serve, &dir, force).await?;
        let mut opts = self.options(&serve, &id);
        tuning.apply(&mut opts);
        let mut dir = dir;
        if matches!(entry.model.engine, Engine::Vllm | Engine::Mlx) {
            let work = opts.work_dir.clone().unwrap_or_else(|| self.run_dir.join(&id));
            let (e, d) = (entry.clone(), dir.clone());
            let folder = tokio::task::spawn_blocking(move || ai_engines::launch::hf_folder(&e, &d, &work)).await;
            match folder.map_err(|e| e.to_string()).and_then(|r| r) {
                Ok(folder) => dir = folder,
                Err(e) => {
                    log::error!("{id}: {e}");
                    slot.fail(e);
                    return Ok(());
                }
            }
        }
        let Launcher { bins, halving, .. } = self;
        slot.run_process(move |port| {
            let mut launch = launch_for(&entry, &dir, &opts, &bins, port)?;
            if let Some(h) = &halving {
                halve_threads(&mut launch, &entry, h);
            }
            Ok(launch)
        });
        Ok(())
    }

    /// Serves a pytorch model through its engine in this process, which
    /// makes the model's session at the first request.
    async fn run_pytorch(self, slot: Slot, entry: CatalogEntry, dir: PathBuf) {
        let id = entry.model.id.clone();
        let opts = ai_api::pytorch::PyTorchOptions {
            image: self.pytorch.image.clone(),
            request_timeout: self.pytorch.request_timeout,
            work_dir: ai_api::pytorch::work_dir(&self.run_dir, &id),
        };
        match ai_api::pytorch::start(self.offers.clone(), entry, dir, opts).await {
            Ok(engine) => {
                log::info!("{id}: served through a session of the VM offer, image {}", self.pytorch.image);
                let (base, key) = (engine.base_url.clone(), Secret::new(engine.key.clone()));
                slot.run_service(base, Some(key), engine.stop());
            }
            Err(e) => {
                log::error!("{id}: {e}");
                slot.fail(e);
            }
        }
    }

    /// Why this processor can't run `engine`: one of the engines the
    /// service starts itself, on a processor without the instructions
    /// they are built for. An engine there would stop with SIGILL at its
    /// first model and restart forever.
    fn refused(&self, engine: Engine) -> Option<String> {
        let local = matches!(
            engine,
            Engine::LlamaCpp | Engine::WhisperCpp | Engine::StableDiffusionCpp | Engine::Vllm | Engine::Mlx
        );
        self.engines_refused.clone().filter(|_| local)
    }

    /// Why `engine` can't start here, before anything is fetched for it.
    fn missing(&self, engine: Engine) -> Option<String> {
        if let Some(why) = self.refused(engine) {
            return Some(why);
        }
        let (bin, name) = match engine {
            Engine::LlamaCpp => (&self.bins.llama_server, "llama_server"),
            Engine::WhisperCpp => (&self.bins.whisper_server, "whisper_server"),
            Engine::StableDiffusionCpp => (&self.bins.sd_server, "sd_server"),
            Engine::Vllm => {
                if !cfg!(target_os = "linux") || self.nvidia_gpus.is_empty() {
                    return Some(ai_engines::launch::VLLM_HERE.into());
                }
                (&self.bins.vllm, "vllm")
            }
            Engine::Mlx => {
                if let Some(why) = ai_engines::launch::mlx_missing() {
                    return Some(why);
                }
                (&self.bins.mlx, "mlx")
            }
            // Its session needs the VM offer, which its first request checks.
            Engine::Upstream | Engine::PyTorch => return None,
        };
        bin.is_none().then(|| format!("it needs [engines] {name} in the config"))
    }
}

/// Reads the headers of a llama.cpp model's GGUF files and refuses one
/// whose tensors don't fill the file by the pinned llama.cpp's type sizes.
/// llama.cpp itself checks only that a file is long enough, so a tensor
/// whose type a fork of llama.cpp sizes differently loads and reads wrong.
/// The check reads headers only, off the async threads.
async fn check_gguf(entry: &CatalogEntry, dir: &Path) -> Result<(), String> {
    let (model, dir) = (entry.model.clone(), dir.to_path_buf());
    tokio::task::spawn_blocking(move || gguf::check_model(&model, &dir))
        .await
        .map_err(|e| format!("the check of its GGUF headers stopped: {e}"))?
}

/// Reports a fetch's progress on the model's slot every 2 seconds, and in
/// the log every 30.
fn reporter<'a>(slot: &'a Slot, id: &'a str) -> impl Fn(&Progress) + Send + Sync + 'a {
    let last_report = Mutex::new(Instant::now());
    move |p: &Progress| {
        let detail = format!("downloading {}: {} of {}", p.file, gb(p.done), gb(p.total));
        let mut last = lock(&last_report);
        if last.elapsed() >= Duration::from_secs(2) || p.done == p.total {
            slot.preparing(detail.clone());
        }
        if last.elapsed() >= Duration::from_secs(30) || p.done == p.total {
            log::info!("{id}: {detail}");
            *last = Instant::now();
        }
    }
}

/// Everything one served catalog model needs before its engine runs.
struct Job {
    slot: Slot,
    entry: CatalogEntry,
    serve: Serve,
    fetcher: Arc<Fetcher>,
    downloads: Arc<Semaphore>,
    launcher: Launcher,
    /// Start it whether it fits or not.
    force: bool,
    /// The lock on its files, which a draft's fetch of the same model
    /// takes too.
    gates: FetchGates,
    /// The models held back for want of memory, where it goes when its
    /// headers and speed settings don't fit.
    held: Arc<Mutex<Vec<String>>>,
}

impl Job {
    async fn run(self) {
        let Job { slot, entry, serve, fetcher, downloads, launcher, force, gates, held } = self;
        let id = entry.model.id.clone();
        if let Some(url) = serve.url {
            log::info!("{id}: using the engine at {url}");
            slot.attach(url, None);
            return;
        }
        if entry.model.engine == Engine::Upstream {
            let Some(up) = entry.upstream else { return slot.fail("the catalog has no upstream for it") };
            match up.key.read() {
                Ok(key) => {
                    log::info!("{id}: passing through to {} as {}", up.base_url, up.model);
                    slot.run_upstream(up.base_url, up.model, Secret::new(key));
                }
                Err(e) => {
                    log::error!("{id}: {e}");
                    slot.fail(e);
                }
            }
            return;
        }
        // Before anything is fetched: a processor the engines can't run on,
        // or vLLM on a computer without Linux and an NVIDIA GPU.
        if let Some(why) = launcher.missing(entry.model.engine) {
            log::error!("{id}: {why}");
            return slot.fail(why);
        }

        slot.preparing("waiting to check its files");
        let gate = gates.enter(&id).await;
        let Ok(permit) = downloads.acquire().await else { return };
        slot.preparing("checking its files");
        let fetched = fetcher.ensure(&entry.model, &reporter(&slot, &id)).await;
        drop(permit);
        drop(gate);
        let dir = match fetched {
            Ok(dir) => dir,
            Err(e) => {
                log::error!("{id}: {e}");
                return slot.fail(e.to_string());
            }
        };
        log::info!("{id}: files checked");
        let (engines, fit, offers) = (launcher.engines.clone(), launcher.fit.clone(), launcher.offers.clone());
        if let Err(too_big) = launcher.run(slot, entry, serve, dir, force).await {
            engines.remove(&id).await;
            fit.release(&id);
            hold(&offers, &held, &id, &too_big, "add start_anyway = true to its [[serve]] entry to start it anyway");
        }
    }
}

/// Everything one served registry model needs: its manifest first, which
/// says which engine runs it and how big it is, then its turn at the fit
/// check, then its files.
struct RegistryJob {
    engines: Engines,
    registry: Arc<Registry>,
    offers: Arc<Offers>,
    serve: Serve,
    launcher: Launcher,
    fit: Arc<Fit>,
    /// Start it whether it fits or not.
    force: bool,
    turn: Turn,
    held: Arc<Mutex<Vec<String>>>,
    /// `[[serve]]` names it, rather than the page.
    config: bool,
}

impl RegistryJob {
    async fn run(self) {
        let RegistryJob { engines, registry, offers, serve, launcher, fit, force, mut turn, held, config } = self;
        let name = serve.model.clone();
        let entry = loop {
            match registry.entry(&name, offers.ipfs().as_deref()).await {
                Ok(entry) => break entry,
                Err(e @ Lookup::NotFound(_)) => {
                    turn.pass().await;
                    log::error!("{name}: {e}; take it out of [[serve]], or stop serving it in the page");
                    return;
                }
                Err(e) => {
                    turn.pass().await;
                    log::warn!("{name}: {e}; trying again in {} s", RETRY.as_secs());
                    tokio::time::sleep(RETRY).await;
                }
            }
        };
        turn.wait().await;
        let m = &entry.model;
        let missing = launcher.missing(m.engine);
        let force = force || serve.gpus.is_some();
        let how = if config {
            "add start_anyway = true to its [[serve]] entry to start it anyway".to_string()
        } else {
            format!("Start anyway in the page, or 6529-ai-cli registry serve {name} --anyway, starts it")
        };
        // The working memory from the model's header when its files are
        // here, as when it was served before; else estimated, and counted
        // again once they are.
        let shape = read_shape(&entry, registry.model_dir(&name)).await;
        // A model whose engine can't start here takes no memory.
        if missing.is_none() {
            let need = launcher.need(&entry, &serve, shape.as_ref());
            if let Err(too_big) = fit.admit(&name, need, force, |n| failed(&engines, n)) {
                turn.pass().await;
                return hold(&offers, &held, &name, &too_big, &how);
            }
        }
        turn.pass().await;
        offers.set_not_started(&name, None);
        // The owner already chose to serve this model. Keep its place in
        // memory while the updater decides whether to stop the service.
        let slot = loop {
            match engines.try_add(&m.id, m.modality, m.engine, entry.capabilities.clone()) {
                Ok(Some(slot)) => break slot,
                Ok(None) => tokio::time::sleep(Duration::from_secs(1)).await,
                Err(e) => {
                    fit.release(&name);
                    return log::error!("{name}: {e}");
                }
            }
        };
        if let Some(why) = missing {
            log::error!("{name}: {why}");
            return slot.fail(why);
        }
        slot.preparing("waiting to check its files");
        let fetched = {
            let report = reporter(&slot, &name);
            registry.fetch(&name, offers.ipfs(), &report).await
        };
        match fetched {
            Ok((entry, dir)) => {
                log::info!("{name}: files checked");
                if shape.is_none() && has_shape(entry.model.engine) {
                    let shape = read_shape(&entry, dir.clone()).await;
                    let need = launcher.need(&entry, &serve, shape.as_ref());
                    if let Err(too_big) = fit.admit(&name, need, force, |n| failed(&engines, n)) {
                        drop(slot);
                        engines.remove(&name).await;
                        fit.release(&name);
                        return hold(&offers, &held, &name, &too_big, &how);
                    }
                }
                if let Err(too_big) = launcher.run(slot, entry, serve, dir, force).await {
                    engines.remove(&name).await;
                    fit.release(&name);
                    hold(&offers, &held, &name, &too_big, &how);
                }
            }
            Err(e) => slot.fail(e),
        }
    }
}

/// While the validator is under pressure, an engine starts on half the
/// CPU threads it would use otherwise (spec 1.7).
fn halve_threads(launch: &mut Launch, entry: &CatalogEntry, h: &guard::Halving) {
    // vLLM and MLX compute on the GPU, and take no --threads.
    if !*h.backing_off.borrow() || matches!(entry.model.engine, Engine::Vllm | Engine::Mlx) {
        return;
    }
    let full =
        launch.threads().unwrap_or_else(|| default_threads(entry.model.engine, h.physical_cores, h.logical_cores));
    let half = (full / 2).max(1);
    launch.set_threads(half);
    log::info!("{}: {half} CPU threads instead of {full} while the validator is under pressure", entry.model.id);
}

/// Restarts the CPU engines each time the back-off starts or ends, so
/// their thread counts follow it.
async fn restart_on_pressure(
    engines: Engines,
    mut backing_off: watch::Receiver<bool>,
    models: Arc<Mutex<Vec<String>>>,
) {
    while backing_off.changed().await.is_ok() {
        let now = *backing_off.borrow_and_update();
        let ids = lock(&models).clone();
        for id in &ids {
            // A registry model's engine is known only once its manifest
            // is read; vLLM's and MLX's run on the GPU, and their threads
            // don't follow.
            if engines.find(id).is_some_and(|h| matches!(h.engine, Engine::Vllm | Engine::Mlx)) {
                continue;
            }
            if engines.restart(id) {
                let why = if now { "to halve its threads" } else { "with all its threads again" };
                log::info!("{id}: restarting {why}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Toggle;
    use ai_engines::{EngineState, SupervisorOptions};

    /// A GGUF file of one tensor of ggml type 43, which llama.cpp b12110
    /// stores as 1 byte a value, with its data written as a fork's type 43:
    /// 33 bytes for each 32 values.
    fn fork_gguf() -> Vec<u8> {
        let name = "per_layer_token_embd.weight";
        let mut f = b"GGUF".to_vec();
        f.extend(3u32.to_le_bytes());
        f.extend(1u64.to_le_bytes());
        f.extend(0u64.to_le_bytes());
        f.extend((name.len() as u64).to_le_bytes());
        f.extend(name.as_bytes());
        f.extend(2u32.to_le_bytes());
        f.extend(256u64.to_le_bytes());
        f.extend(4u64.to_le_bytes());
        f.extend(43u32.to_le_bytes());
        f.extend(0u64.to_le_bytes());
        f.resize(f.len().next_multiple_of(32), 0);
        f.resize(f.len() + 256 * 4 / 32 * 33, 1);
        f
    }

    #[tokio::test]
    async fn a_gguf_that_disagrees_with_the_pinned_llama_cpp_fails_before_its_engine_starts() {
        let dir = std::env::temp_dir().join(format!("ai-service-gguf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("m.gguf"), fork_gguf()).unwrap();
        let catalog = Catalog::parse(&format!(
            "[[model]]\nid = \"m\"\nengine = \"llama-cpp\"\nmodality = \"chat\"\nlicense = \"MIT\"\n\
             [[model.file]]\nname = \"m.gguf\"\nrole = \"model\"\nurl = \"https://example.com/m.gguf\"\n\
             sha256 = \"{}\"\nbytes = 1\n",
            "a".repeat(64)
        ))
        .unwrap();
        let entry = catalog.get("m").unwrap().clone();
        let engines = Engines::new(SupervisorOptions::default()).unwrap();
        let slot = engines.add("m", entry.model.modality, entry.model.engine, Vec::new()).unwrap();
        // The program doesn't exist: the check must refuse before it runs.
        let bins = EngineBins { llama_server: Some(dir.join("llama-server")), ..EngineBins::default() };
        let launcher = test_launcher(bins, dir.clone(), engines.clone());
        launcher.run(slot, entry, Serve::named("m"), dir.clone(), false).await.unwrap();

        let status = engines.find("m").unwrap().status();
        assert_eq!(status.state, EngineState::Failed);
        let detail = status.detail.unwrap_or_default();
        assert!(detail.starts_with("m.gguf: tensor per_layer_token_embd.weight has ggml type 43"), "{detail}");
        assert!(detail.contains("32 bytes follow it"), "{detail}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A GGUF file with one tensor of 4 by 8 floats, which the check of
    /// the pinned llama.cpp's layout passes.
    fn small_gguf() -> Vec<u8> {
        let name = "token_embd.weight";
        let mut f = b"GGUF".to_vec();
        f.extend(3u32.to_le_bytes());
        f.extend(1u64.to_le_bytes());
        f.extend(0u64.to_le_bytes());
        f.extend((name.len() as u64).to_le_bytes());
        f.extend(name.as_bytes());
        f.extend(2u32.to_le_bytes());
        f.extend(4u64.to_le_bytes());
        f.extend(8u64.to_le_bytes());
        f.extend(0u32.to_le_bytes());
        f.extend(0u64.to_le_bytes());
        f.resize(f.len().next_multiple_of(32), 0);
        f.resize(f.len() + 4 * 8 * 4, 0);
        f
    }

    #[tokio::test]
    async fn a_draft_from_the_catalog_is_fetched_counted_and_left_out_when_it_doesnt_fit() {
        use sha2::{Digest, Sha256};
        let dir = std::env::temp_dir().join(format!("ai-service-draft-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let gguf = small_gguf();
        let sha: String = Sha256::digest(&gguf).iter().map(|b| format!("{b:02x}")).collect();
        let entry = |id: &str| {
            format!(
                "[[model]]\nid = \"{id}\"\nengine = \"llama-cpp\"\nmodality = \"chat\"\nlicense = \"MIT\"\n\
                 [[model.file]]\nname = \"{id}.gguf\"\nrole = \"model\"\nurl = \"https://example.com/{id}.gguf\"\n\
                 sha256 = \"{sha}\"\nbytes = {}\n",
                gguf.len()
            )
        };
        let catalog = Catalog::parse(&(entry("m") + &entry("d"))).unwrap();
        let fetcher = Arc::new(Fetcher::new(dir.join("models"), 0).unwrap());
        for id in ["m", "d"] {
            let d = fetcher.model_dir(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(format!("{id}.gguf")), &gguf).unwrap();
        }
        let engines = Engines::new(SupervisorOptions::default()).unwrap();
        let mut launcher = test_launcher(EngineBins::default(), dir.join("run"), engines.clone());
        launcher.drafts = Arc::new(Drafts {
            catalog: catalog.models.iter().map(|m| (m.model.id.clone(), m.clone())).collect(),
            registry: None,
            fetcher: fetcher.clone(),
            offers: launcher.offers.clone(),
            downloads: Arc::new(Semaphore::new(1)),
            gates: FetchGates::default(),
        });
        let m = catalog.get("m").unwrap().clone();
        let slot = engines.add("m", m.model.modality, m.model.engine, Vec::new()).unwrap();
        let serve = Serve { draft: Some(Toggle::Value("d".into())), ..Serve::named("m") };
        let mdir = fetcher.model_dir("m");

        // Without a budget the draft is kept, and goes on the command line
        // with the kind of decoding that uses it.
        let t = launcher.tune(&slot, &m, &serve, &mdir, false).await.unwrap();
        let d = t.draft.clone().expect("the draft");
        assert_eq!(d.model, fetcher.model_dir("d").join("d.gguf"));
        assert_eq!(d.bytes, gguf.len() as u64);
        let mut opts = launcher.options(&serve, "m");
        t.apply(&mut opts);
        let bins = EngineBins { llama_server: Some("llama-server".into()), ..EngineBins::default() };
        let l = launch_for(&m, &mdir, &opts, &bins, 1).unwrap();
        assert!(l.args.windows(2).any(|w| w[0] == "--spec-type" && w[1] == "draft-simple"), "{:?}", l.args);
        assert_eq!(t.words(), "the draft model d");

        // On an 8 GB Mac, beside a model that leaves room for the model and
        // not for its draft, the draft is left out and the model counts
        // alone.
        let fit = Arc::new(Fit::new(&crate::fit::tests::mac(8)));
        let room = crate::fit::tests::mac(8).model_budget().unwrap().room_bytes;
        let alone = launcher.need(&m, &serve, None);
        let other = Need { files: 0, working: room - alone.files - alone.working - 1 };
        fit.admit("other", other, false, |_| false).unwrap();
        fit.admit("m", alone, false, |_| false).unwrap();
        let tight = Launcher { fit: fit.clone(), ..launcher.clone() };
        let t = tight.tune(&slot, &m, &serve, &mdir, false).await.unwrap();
        assert_eq!(t.draft, None);
        assert_eq!(fit.usage(|_| false).unwrap().all_used, room - 1);

        // draft = false, and a draft nobody has: the model starts without one.
        let off = Serve { draft: Some(Toggle::On(false)), ..Serve::named("m") };
        assert_eq!(launcher.tune(&slot, &m, &off, &mdir, false).await, Ok(Tuning::default()));
        let gone = Serve { draft: Some(Toggle::Value("nobody".into())), ..Serve::named("m") };
        assert_eq!(launcher.tune(&slot, &m, &gone, &mdir, false).await, Ok(Tuning::default()));

        // The config's cache type counts from the first check: q8_0 less
        // than 16 bits, f32 more.
        let q8 = Serve { kv_cache: Some("q8_0".into()), ..Serve::named("m") };
        let f32 = Serve { kv_cache: Some("f32".into()), ..Serve::named("m") };
        let plain = launcher.need(&m, &Serve::named("m"), None);
        assert!(launcher.need(&m, &q8, None).working < plain.working);
        assert!(launcher.need(&m, &f32, None).working > plain.working);
        // A model that fits by its first count and not once its files are
        // here is refused, unless it starts anyway.
        let fit = Arc::new(Fit::new(&crate::fit::tests::mac(8)));
        let other = Need { files: 0, working: room - plain.files - plain.working };
        fit.admit("other", other, false, |_| false).unwrap();
        fit.admit("m", plain, false, |_| false).unwrap();
        let tight = Launcher { fit: fit.clone(), ..launcher.clone() };
        let err = tight.tune(&slot, &m, &f32, &mdir, false).await.unwrap_err();
        assert!(err.working, "{}", err.words());
        assert_eq!(tight.tune(&slot, &m, &f32, &mdir, true).await.map(|t| t.kv_cache), Ok(Some("f32".into())));
        assert!(fit.usage(|_| false).unwrap().all_used > room, "a start anyway counts what it takes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn two_fetches_of_one_model_take_turns_and_other_models_dont_wait() {
        let gates = FetchGates::default();
        let first = gates.enter("d").await;
        let other = tokio::time::timeout(Duration::from_secs(1), gates.enter("m")).await;
        assert!(other.is_ok(), "another model's fetch doesn't wait");
        let second = tokio::time::timeout(Duration::from_millis(100), gates.enter("d")).await;
        assert!(second.is_err(), "the same model's second fetch waits for the first");
        drop(first);
        let second = tokio::time::timeout(Duration::from_secs(1), gates.enter("d")).await;
        assert!(second.is_ok());
    }

    /// A launcher with no GPU, no draft source but an empty catalog, and
    /// a fit check without a budget.
    fn test_launcher(bins: EngineBins, run_dir: PathBuf, engines: Engines) -> Launcher {
        let offers = ai_api::Offers::new();
        let drafts = Drafts {
            catalog: HashMap::new(),
            registry: None,
            fetcher: Arc::new(Fetcher::new(run_dir.join("models"), 0).unwrap()),
            offers: offers.clone(),
            downloads: Arc::new(Semaphore::new(1)),
            gates: FetchGates::default(),
        };
        Launcher {
            bins,
            run_dir,
            halving: None,
            memory_bytes: 0,
            gpu_bytes: 0,
            nvidia_gpus: vec![],
            engines_refused: None,
            mac: false,
            offers,
            pytorch: PyTorchSettings::default(),
            drafts: Arc::new(drafts),
            speed: SpeedConfig::default(),
            device: Device::Other,
            fit: Arc::new(Fit::new(&ai_types::MachineProfile::default())),
            engines,
        }
    }

    /// What `ai_probe::engines_cant_run` says on a Raspberry Pi 4.
    const PI_4: &str = "this processor can't run 6529 AI's engines, which need an ARM processor with dot-product \
                        instructions (ARMv8.2), such as a Raspberry Pi 5; it lacks asimddp, fphp and asimdhp";

    #[test]
    fn on_a_processor_the_engines_cant_run_on_every_local_engine_is_refused() {
        let bins = EngineBins {
            llama_server: Some(PathBuf::from("llama-server")),
            whisper_server: Some(PathBuf::from("whisper-server")),
            sd_server: Some(PathBuf::from("sd-server")),
            vllm: Some(PathBuf::from("vllm")),
            mlx: Some(PathBuf::from("mlx")),
        };
        let engines = Engines::new(SupervisorOptions::default()).unwrap();
        let launcher = Launcher {
            nvidia_gpus: vec![48 << 30],
            engines_refused: Some(PI_4.into()),
            ..test_launcher(bins, std::env::temp_dir().join("ai-service-pi4-run"), engines)
        };
        for engine in [Engine::LlamaCpp, Engine::WhisperCpp, Engine::StableDiffusionCpp, Engine::Vllm, Engine::Mlx] {
            assert_eq!(launcher.missing(engine).as_deref(), Some(PI_4), "{engine:?}");
        }
        // A closed provider's API needs no engine here.
        assert_eq!(launcher.missing(Engine::Upstream), None);
        let able = Launcher { engines_refused: None, ..launcher };
        assert_eq!(able.missing(Engine::LlamaCpp), None);
        // vLLM needs Linux and an NVIDIA GPU, then its program.
        let vllm = able.missing(Engine::Vllm);
        if cfg!(target_os = "linux") {
            assert_eq!(vllm, None);
        } else {
            assert_eq!(vllm.as_deref(), Some(ai_engines::launch::VLLM_HERE));
        }
        let no_gpu = Launcher { nvidia_gpus: vec![], ..able.clone() };
        assert_eq!(no_gpu.missing(Engine::Vllm).as_deref(), Some(ai_engines::launch::VLLM_HERE));
        // MLX needs a Mac with Apple silicon, then its folder.
        let mlx = able.missing(Engine::Mlx);
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            assert_eq!(mlx, None);
            let no_mlx = Launcher { bins: EngineBins { mlx: None, ..able.bins.clone() }, ..able.clone() };
            assert_eq!(no_mlx.missing(Engine::Mlx).as_deref(), Some("it needs [engines] mlx in the config"));
        } else {
            assert_eq!(mlx.as_deref(), Some(ai_engines::launch::MLX_HERE));
        }
        let no_program = Launcher { bins: EngineBins { vllm: None, ..able.bins.clone() }, ..able };
        if cfg!(target_os = "linux") {
            assert_eq!(no_program.missing(Engine::Vllm).as_deref(), Some("it needs [engines] vllm in the config"));
        }
    }

    #[tokio::test]
    async fn on_a_processor_the_engines_cant_run_on_a_served_model_fails_once_and_fetches_nothing() {
        let dir = std::env::temp_dir().join(format!("ai-service-cpu-refused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Nothing listens on port 9: a fetch would fail with another reason.
        let catalog = Catalog::parse(&format!(
            "[[model]]\nid = \"m\"\nengine = \"llama-cpp\"\nmodality = \"chat\"\nlicense = \"MIT\"\n\
             [[model.file]]\nname = \"m.gguf\"\nrole = \"model\"\nurl = \"https://127.0.0.1:9/m.gguf\"\n\
             sha256 = \"{}\"\nbytes = 1\n",
            "a".repeat(64)
        ))
        .unwrap();
        let opts = SupervisorOptions {
            initial_backoff: Duration::from_millis(10),
            max_backoff: Duration::from_millis(20),
            ..SupervisorOptions::default()
        };
        let engines = Engines::new(opts).unwrap();
        let inference = Inference::new(
            &[Serve::named("m")],
            Setup {
                engines: engines.clone(),
                catalog,
                registry: None,
                offers: ai_api::Offers::new(),
                served: Served::load(&dir),
                fetcher: Arc::new(Fetcher::new(dir.join("models"), 0).unwrap()),
                downloads: Arc::new(Semaphore::new(1)),
                bins: EngineBins { llama_server: Some(dir.join("llama-server")), ..EngineBins::default() },
                run_dir: dir.join("run"),
                halving: None,
                memory_bytes: 0,
                gpu_bytes: 0,
                nvidia_gpus: vec![],
                engines_refused: Some(PI_4.into()),
                fit: Fit::new(&ai_types::MachineProfile::default()),
                pytorch: PyTorchSettings::default(),
                speed: SpeedConfig::default(),
                device: Device::Other,
            },
        );
        let running = inference.start().unwrap();
        let handle = engines.find("m").unwrap();
        let status = handle.wait_for(Duration::from_secs(5), |s| s.state == EngineState::Failed).await;
        assert_eq!(status.state, EngineState::Failed);
        assert_eq!(status.detail.as_deref(), Some(PI_4));
        // Failed stays failed: no restart, and no download began.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let status = handle.status();
        assert_eq!((status.state, status.restarts, status.pid), (EngineState::Failed, 0, None));
        assert!(!dir.join("models").join("m").exists());
        inference.stop(running).await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn on_an_8_gb_mac_the_configs_models_are_checked_unless_it_places_them_or_says_to_start_anyway() {
        let dir = std::env::temp_dir().join(format!("ai-service-fit-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let model = |id: &str, bytes: u64| {
            format!(
                "[[model]]\nid = \"{id}\"\nengine = \"llama-cpp\"\nmodality = \"chat\"\nlicense = \"MIT\"\n\
                 [[model.file]]\nname = \"{id}.gguf\"\nrole = \"model\"\nurl = \"https://127.0.0.1:9/{id}.gguf\"\n\
                 sha256 = \"{}\"\nbytes = {bytes}\n",
                "a".repeat(64)
            )
        };
        let models = [("big", 6_000_000_000), ("placed", 7_000_000_000), ("anyway", 8_000_000_000), ("small", 1 << 30)];
        let catalog = Catalog::parse(&models.map(|(id, bytes)| model(id, bytes)).concat()).unwrap();
        let engines = Engines::new(SupervisorOptions::default()).unwrap();
        let offers = ai_api::Offers::new();
        let serve = [
            Serve::named("big"),
            Serve { gpus: Some("0".into()), ..Serve::named("placed") },
            Serve { start_anyway: true, ..Serve::named("anyway") },
            Serve::named("small"),
        ];
        let inference = Inference::new(
            &serve,
            Setup {
                engines: engines.clone(),
                catalog,
                registry: None,
                offers: offers.clone(),
                served: Served::load(&dir),
                fetcher: Arc::new(Fetcher::new(dir.join("models"), 0).unwrap()),
                downloads: Arc::new(Semaphore::new(0)),
                bins: EngineBins { llama_server: Some(dir.join("llama-server")), ..EngineBins::default() },
                run_dir: dir.join("run"),
                halving: None,
                memory_bytes: 0,
                gpu_bytes: 0,
                nvidia_gpus: vec![],
                engines_refused: None,
                fit: Fit::new(&crate::fit::tests::mac(8)),
                pytorch: PyTorchSettings::default(),
                speed: SpeedConfig::default(),
                device: Device::Other,
            },
        );
        let running = inference.start().unwrap();
        // Smallest first: small fits; big doesn't; the other two start
        // because the config placed one and said to start the other.
        assert!(engines.find("small").is_some());
        assert!(engines.find("big").is_none());
        assert_eq!(
            offers.not_started("big").as_deref(),
            Some("it needs about 6.0 GB, and this Mac gives models about 2.7 GB")
        );
        assert!(engines.find("placed").is_some() && engines.find("anyway").is_some());
        inference.stop(running).await;
        assert_eq!(offers.not_started("big"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
