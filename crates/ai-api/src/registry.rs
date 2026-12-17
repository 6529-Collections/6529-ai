//! The interim model registry as the service uses it: the index named by
//! `[registry]` in the config, each model's manifest, and fetching a
//! model's files by CID.
//!
//! The index and each manifest are one raw IPFS block each, so their bytes
//! are checked against their CIDs wherever they came from. Files come
//! through the local Kubo while the IPFS offer runs, and are then pinned
//! within its storage limit; otherwise, or when Kubo fails, through the
//! configured HTTP gateways. Either way a file is kept only when its size
//! and SHA-256 match the manifest.
//!
//! Before it reads through Kubo, Kubo dials the configured peers and the
//! Kubo of each provider on the network whose document names the IPFS
//! offer. A file that came from a gateway, or was on disk already, is then
//! added to Kubo and pinned, in the background, once Kubo gives it the CID
//! the manifest names, so the next provider can fetch it from this one.
//! It goes in by reference when `filestore` is on, and as a copy
//! otherwise.
//!
//! A manifest's license can exclude territories from pinning, serving or
//! both. Where it excludes one of the countries `territory` in the config
//! names from pinning, the model's files never go through Kubo: they come
//! from the gateways, and pins an earlier run took for the model are
//! dropped. Where it excludes one from serving, the network doesn't offer
//! the model (`ai-service`'s network.rs asks [`Registry::network_license`]).
//! With no territory in the config, both go ahead with a warning.
//!
//! The person can take a model out of IPFS on the page (ipfs.rs). Its pins
//! go, and its files stay out of Kubo, as for a territory excluded from
//! pinning, until the person shares it again. When the IPFS offer starts,
//! [`Registry::share_on_disk`] adds the files of every model already on
//! disk, so the models fetched while IPFS was off are shared too.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::str::FromStr;
use std::sync::{Arc, Mutex, MutexGuard, RwLock, Weak};
use std::time::{Duration, Instant};

use ai_models::registry::{
    file_max_links, raw_cid, Index, IndexEntry, Manifest, Territories, MAX_DOC_BYTES, TERRITORIES_BIT,
};
use ai_models::territory::Use;
use ai_models::{gb, ByteStream, CatalogEntry, FetchError, Fetcher, Progress, StreamSource};
use ai_net::Net;
use ai_storage::{AddMode, Cat, KuboClient, PinError};
use ai_types::ModelFile;
use cid::Cid;
use serde::Serialize;
use tokio::sync::Semaphore;

use crate::offers::IpfsOffer;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Each map stays whole between statements.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// How long one gateway or Kubo may take to send the index or a manifest.
const DOC_WAIT: Duration = Duration::from_secs(60);
/// How long a dial to a configured peer may take.
const DIAL_WAIT: Duration = Duration::from_secs(15);
/// How long after a dial that reached a peer the peers are dialed again.
const REDIAL: Duration = Duration::from_secs(300);
/// How long after a dial that reached none of them.
const REDIAL_FAILED: Duration = Duration::from_secs(30);
/// How long a read waits for a Kubo whose API doesn't answer yet: the IPFS
/// offer hands out its client while Kubo starts, which takes up to the
/// two minutes `ai_storage` gives it.
pub(crate) const KUBO_START_WAIT: Duration = Duration::from_secs(120);
/// With gateways to fall back on: how long Kubo may take to find a file's
/// first block, and to send the index or a manifest. Kubo can be connected
/// to a peer that holds the blocks and still get no answer from it.
pub(crate) const KUBO_FIND_WAIT: Duration = Duration::from_secs(30);
const KUBO_DOC_WAIT: Duration = Duration::from_secs(15);

/// Through a gateway, each file of this size or more comes in range
/// requests at once. 6529's IPFS origin sent 1 to 2 MB/s on each request,
/// so a projector of 0.7 GB in one stream took about 4 minutes.
pub const GATEWAY_SEGMENT_MIN_BYTES: u64 = 64 << 20;

/// The most Kubo addresses of other providers dialed for one fetch: each
/// dial runs at once, and a provider gives up to 16.
const MAX_NETWORK_PEERS: usize = 64;

/// A fetched model's `detail` while its files are added to Kubo.
pub const ADDING_TO_KUBO: &str = "adding its files to Kubo";

/// Who the registry index's pin is for.
pub const INDEX_REQUESTER: &str = "registry index";

/// Pins each of `docs`, one raw block each, for whom it names. A failure
/// is logged and leaves the model's files as they are: a peer with a
/// gateway reads the documents there.
async fn pin_docs(ipfs: &IpfsOffer, docs: &[(Cid, String)]) {
    for (cid, requester) in docs {
        if let Err(e) = ipfs.pinner.pin(*cid, requester).await {
            log::warn!("{cid}, for {requester}, is not pinned: {e}");
        }
    }
}

/// What `manifest`'s license's territories say about `what` in
/// `territory`. The words say why, without the model's name.
fn license_in(manifest: &Manifest, territory: &[String], what: Use) -> LicenseHere {
    let Some(t) = &manifest.license.conditions.territories else { return LicenseHere::Clear };
    if !t.covers_use(what) {
        return LicenseHere::Clear;
    }
    let doing = match what {
        Use::Pin => "pinning",
        Use::Serve => "serving",
    };
    let excluded = and_list(&t.excluded);
    if territory.is_empty() {
        return LicenseHere::Unstated(format!(
            "its license excludes {excluded} from {doing}, and the config states no territory"
        ));
    }
    match territory_hits(t, territory) {
        None => LicenseHere::Clear,
        Some(hits) => LicenseHere::Excluded(format!(
            "its license excludes {excluded} from {doing}, and this computer's territory includes {hits}"
        )),
    }
}

/// The countries of `territory` that `t` excludes, in words: "DE (in the
/// EU), PR (in the US), JE (counted with GB) and GB". None when it excludes
/// none of them. Gibraltar and the Crown Dependencies aren't in the United
/// Kingdom, so their words don't say "in".
fn territory_hits(t: &Territories, territory: &[String]) -> Option<String> {
    let hits: Vec<String> = t
        .excluded_here(territory)
        .into_iter()
        .map(|(here, by)| match by.as_str() {
            _ if here == by => here,
            "GB" => format!("{here} (counted with GB)"),
            _ => format!("{here} (in the {by})"),
        })
        .collect();
    (!hits.is_empty()).then(|| and_list(&hits))
}

/// How many of a model's pins an unpin dropped, of how many it had.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Withdrawn {
    /// The pins that went.
    pub dropped: usize,
    /// The pins the model had.
    pub of: usize,
}

impl Withdrawn {
    /// Whether none is left.
    pub fn all(&self) -> bool {
        self.dropped == self.of
    }
}

/// Unpins every file pinned for `name`. Kubo keeps the blocks until its
/// garbage collection. A pin that stays is tried again at the next fetch,
/// Kubo start or territory change.
async fn unpin_model(name: &str, ipfs: &IpfsOffer) -> Withdrawn {
    let requester = format!("model {name}");
    let pinned: Vec<Cid> =
        ipfs.pinner.list().records().iter().filter(|p| p.requested_by == requester).map(|p| p.cid).collect();
    let of = pinned.len();
    if of == 0 {
        return Withdrawn::default();
    }
    if !kubo_answers(&ipfs.client, KUBO_START_WAIT).await {
        log::warn!(
            "{name}: {of} of its files stay pinned: Kubo's API did not answer within {} s; the next fetch, Kubo start or territory change unpins them",
            KUBO_START_WAIT.as_secs()
        );
        return Withdrawn { dropped: 0, of };
    }
    let mut failed = Vec::new();
    for cid in &pinned {
        if let Err(e) = ipfs.pinner.unpin(cid, &requester).await {
            failed.push((*cid, e));
        }
    }
    // An unpin of the same pin under way elsewhere answers Busy, and that
    // pin goes all the same: the list says which stay.
    let list = ipfs.pinner.list();
    for (cid, e) in &failed {
        if list.get(cid, &requester).is_some() {
            log::warn!("{name}: {cid} stays pinned: {e}");
        }
    }
    let dropped = of - pinned.iter().filter(|cid| list.get(cid, &requester).is_some()).count();
    log::info!(
        "{name}: unpinned {dropped} of the {of} files pinned for it; Kubo frees their blocks at its next garbage collection"
    );
    Withdrawn { dropped, of }
}

/// Logs what an unpin did after a change of territory reached files on
/// their way into Kubo.
fn log_withdrawn(name: &str, why: &str, gone: Withdrawn) {
    if gone.all() {
        log::warn!("{name}: {why}; the territory changed while its files went in, so its {} pins went", gone.dropped);
    } else {
        log::warn!(
            "{name}: {why}; the territory changed while its files went in, and {} of its {} pins stay until the next fetch, Kubo start or territory change",
            gone.of - gone.dropped,
            gone.of
        );
    }
}

/// Where the index comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IndexRef {
    /// Its CID, fetched like any manifest and checked against it.
    Cid(String),
    /// A file on this machine, for tests and offline use. The file is
    /// taken as it is; the manifests and files it names are still checked.
    File(PathBuf),
}

/// `[registry]` in the config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistrySettings {
    pub index: IndexRef,
    /// Base URLs of IPFS HTTP gateways, such as `https://ipfs.io`, with no
    /// trailing slash. A file's URL is `<base>/ipfs/<cid>`.
    pub gateways: Vec<String>,
    /// Multiaddrs Kubo dials before it fetches, such as 6529's origin.
    pub peers: Vec<String>,
    /// The countries this computer pins and serves from, as ISO 3166-1
    /// alpha-2 codes in capitals: `territory` in the config. Empty when the
    /// config states none.
    pub territory: Vec<String>,
}

/// What a license's territories mean for one use of a model on this
/// computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LicenseHere {
    /// They exclude nothing this computer does.
    Clear,
    /// They exclude territories from this use, and the config states none:
    /// why, for a warning. The use goes ahead.
    Unstated(String),
    /// They exclude this computer's territory from this use: why. The use
    /// doesn't happen.
    Excluded(String),
}

/// What a model's license's territories mean on this computer, as the page
/// shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TerritoryNote {
    /// True when they exclude this computer's territory: its files stay out
    /// of Kubo, it isn't offered on the network, or both. False for a
    /// warning: they exclude territories, and the config states none.
    pub refused: bool,
    /// What they exclude and what this computer does about it.
    pub detail: String,
}

/// "a", "a and b", "a, b and c".
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The uses `t` covers: "pinning and serving", "pinning" or "serving".
fn uses_words(t: &Territories) -> &'static str {
    match (t.covers_use(Use::Pin), t.covers_use(Use::Serve)) {
        (true, true) => "pinning and serving",
        (true, false) => "pinning",
        _ => "serving",
    }
}

/// Serves a registry model, or stops serving it, while the service runs.
/// The service implements it, and `POST /ai/v1/registry/{name}/serve`
/// calls it.
pub trait ServeSwitch: Send + Sync {
    /// Keeps the choice for the next start and acts on it now. An error
    /// says why nothing changed.
    fn serve(&self, name: &str, ask: ServeAsk) -> ServeFuture<'_>;
}

/// What a serve asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServeAsk {
    /// Serve it, or stop.
    pub on: bool,
    /// Start it even when it doesn't fit this computer's memory, and keep
    /// that choice for the next start.
    pub force: bool,
    /// Its files' size, from the index.
    pub bytes: u64,
}

impl ServeAsk {
    /// Serves a model of `bytes`, or stops, with the fit check.
    pub fn new(on: bool, bytes: u64) -> ServeAsk {
        ServeAsk { on, force: false, bytes }
    }
}

/// Why a serve changed nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServeRefused {
    /// The model doesn't fit this computer's memory beside the models it
    /// runs, and the ask didn't force it: why, such as "it needs about
    /// 6.6 GB, and this Mac gives models about 2.7 GB".
    DoesNotFit(String),
    /// Any other reason, such as a model the config serves.
    Other(String),
}

impl std::fmt::Display for ServeRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServeRefused::DoesNotFit(why) | ServeRefused::Other(why) => f.write_str(why),
        }
    }
}

impl From<String> for ServeRefused {
    fn from(why: String) -> ServeRefused {
        ServeRefused::Other(why)
    }
}

/// A future the serve switch returns.
pub type ServeFuture<'a> = Pin<Box<dyn Future<Output = Result<(), ServeRefused>> + Send + 'a>>;

/// How a fetch stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum FetchState {
    Fetching,
    Fetched,
    Failed,
}

/// Where a fetch gets its files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum FetchVia {
    /// The local Kubo, which pins each file within the IPFS offer's limit.
    Kubo,
    /// The configured HTTP gateways.
    Gateway,
}

/// The last fetch of one model since the service started.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FetchStatus {
    pub state: FetchState,
    /// The file under way.
    pub file: Option<String>,
    /// Bytes on disk of the model's files, checked or under way.
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub via: Option<FetchVia>,
    /// Why it failed, or a step it took, such as why nothing was pinned.
    /// After a fetch through the gateways, "adding its files to Kubo"
    /// while they are added, then why a file stayed out, if one did.
    pub detail: Option<String>,
    /// After a fetch through Kubo, the files that came through it are
    /// pinned; after one through the gateways, or of files on disk
    /// already, every file was added to Kubo and pinned.
    pub pinned: bool,
}

impl FetchStatus {
    fn starting(total: u64) -> FetchStatus {
        FetchStatus {
            state: FetchState::Fetching,
            file: None,
            done_bytes: 0,
            total_bytes: total,
            via: None,
            detail: None,
            pinned: false,
        }
    }
}

/// The registry while the service runs.
pub struct Registry {
    settings: RegistrySettings,
    /// Keeps registry models under `registry/<name>/` in the data folder,
    /// apart from the catalog's models.
    fetcher: Arc<Fetcher>,
    downloads: Arc<Semaphore>,
    http: reqwest::Client,
    /// The index, once read by its CID; a CID's content never changes.
    index: tokio::sync::Mutex<Option<Arc<Index>>>,
    /// Manifests read so far, by CID.
    manifests: Mutex<HashMap<String, Arc<Manifest>>>,
    /// Shared with the tasks that add fetched files to Kubo.
    status: Arc<Mutex<HashMap<String, FetchStatus>>>,
    /// The models whose files are being added to Kubo now.
    adding: Arc<Mutex<HashSet<String>>>,
    /// Kubo's garbage collection, put off while Kubo takes in blocks no pin
    /// holds yet.
    collector: Arc<Collector>,
    /// One fetch of a model at a time.
    fetching: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    serve: RwLock<Option<Arc<dyn ServeSwitch>>>,
    /// When Kubo last dialed the peers, and whether it reached one.
    dialed: Mutex<Option<(Instant, bool)>>,
    /// The network, whose providers that offer IPFS give their Kubo's
    /// addresses.
    network: RwLock<Option<Weak<Net>>>,
    /// The countries this computer runs in: the config's `territory` at
    /// start, or what the page set since. Shared with the tasks that add
    /// files, which check it again as the files go in.
    territory: Arc<RwLock<Vec<String>>>,
    /// The models the person took out of IPFS: their files stay out of
    /// Kubo until the person shares them again.
    unshared: RwLock<BTreeSet<String>>,
    /// Why a model on disk is not in IPFS: the last reason an add of its
    /// files gave, until one succeeds. Shared with the tasks that add files.
    notes: Arc<Mutex<HashMap<String, String>>>,
    /// The notes [`Registry::withdraw_excluded`] wrote, by model: a
    /// territory that no longer excludes the model ends them.
    held_out: Mutex<HashMap<String, String>>,
}

impl IpfsOffer {
    /// A stop between changing a pin in Kubo and saving the list can
    /// leave a pin nobody holds. Only this service pins in this repo.
    /// Each start also finishes any collection lost at the last stop.
    pub async fn start_sharing(self: Arc<Self>, registry: Option<&Registry>) {
        if let Err(e) = self.pinner.check_saved_list() {
            log::warn!("Kubo startup cleanup needs a saved pin list: {e}");
            return;
        }
        match self.pinner.drift().await {
            Ok(drift) => {
                for cid in drift.unlisted {
                    if let Err(e) = self.pinner.unpin_unlisted(&cid).await {
                        log::warn!("Kubo could not drop the unlisted pin {cid}: {e}");
                    }
                }
            }
            Err(e) => log::warn!("the service could not check Kubo for unlisted pins: {e}"),
        }
        if let Some(registry) = registry {
            registry.share_models(self, true).await;
        } else if let Err(e) = self.client.repo_gc(Duration::from_secs(600)).await {
            log::warn!("Kubo's garbage collection failed: {e}");
        }
    }
}

impl Registry {
    /// `downloads` limits how many models fetch at once, shared with the
    /// catalog's models.
    pub fn new(
        settings: RegistrySettings,
        fetcher: Arc<Fetcher>,
        downloads: Arc<Semaphore>,
    ) -> Result<Registry, String> {
        let policy = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.url().scheme() != "https" {
                attempt.error("a redirect left HTTPS")
            } else if attempt.previous().len() >= 10 {
                attempt.error("more than 10 redirects")
            } else {
                attempt.follow()
            }
        });
        let http = ai_models::tls::internet_client()?
            .redirect(policy)
            .connect_timeout(Duration::from_secs(30))
            .timeout(DOC_WAIT)
            .user_agent(concat!("6529-ai/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Registry {
            territory: Arc::new(RwLock::new(settings.territory.clone())),
            settings,
            fetcher,
            downloads,
            http,
            index: tokio::sync::Mutex::new(None),
            manifests: Mutex::new(HashMap::new()),
            status: Arc::new(Mutex::new(HashMap::new())),
            adding: Arc::new(Mutex::new(HashSet::new())),
            collector: Arc::new(Collector::default()),
            fetching: Mutex::new(HashMap::new()),
            serve: RwLock::new(None),
            dialed: Mutex::new(None),
            network: RwLock::new(None),
            unshared: RwLock::new(BTreeSet::new()),
            notes: Arc::new(Mutex::new(HashMap::new())),
            held_out: Mutex::new(HashMap::new()),
        })
    }

    /// Sets the network whose IPFS providers Kubo dials, or None.
    pub fn set_network(&self, net: Option<&Arc<Net>>) {
        *self.network.write().unwrap_or_else(|e| e.into_inner()) = net.map(Arc::downgrade);
    }

    /// What Kubo dials before it reads: the configured peers, then the
    /// Kubo addresses of the network's providers that offer IPFS, at most
    /// [`MAX_NETWORK_PEERS`] of those.
    pub(crate) fn kubo_peers(&self) -> Peers {
        let net = self.network.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(Weak::upgrade);
        let mut network: Vec<String> = net.map(|n| n.ipfs_peers()).unwrap_or_default();
        let mut seen = HashSet::new();
        network.retain(|a| !self.settings.peers.contains(a) && seen.insert(a.clone()));
        network.truncate(MAX_NETWORK_PEERS);
        Peers { configured: self.settings.peers.clone(), network }
    }

    pub fn settings(&self) -> &RegistrySettings {
        &self.settings
    }

    /// The countries this computer runs in, as ISO 3166-1 alpha-2 codes in
    /// capitals. Empty when none is stated.
    pub fn territory(&self) -> Vec<String> {
        self.territory.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Takes `codes` as this computer's territory from now on, for the
    /// next pin and the network's next check. Each must be checked first,
    /// with `ai_models::territory::check_country`.
    pub fn set_territory(&self, codes: Vec<String>) {
        *self.territory.write().unwrap_or_else(|e| e.into_inner()) = codes;
    }

    /// Takes `names` as the models the person took out of IPFS, from now
    /// on.
    pub fn set_unshared(&self, names: BTreeSet<String>) {
        *self.unshared.write().unwrap_or_else(|e| e.into_inner()) = names;
    }

    /// The models the person took out of IPFS.
    pub fn unshared(&self) -> BTreeSet<String> {
        self.unshared.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn is_unshared(&self, name: &str) -> bool {
        self.unshared.read().unwrap_or_else(|e| e.into_inner()).contains(name)
    }

    /// Whether the files of `name` are being added to Kubo now.
    pub fn is_adding(&self, name: &str) -> bool {
        lock(&self.adding).contains(name)
    }

    /// The models whose files are being added to Kubo now.
    pub fn adding(&self) -> Vec<String> {
        lock(&self.adding).iter().cloned().collect()
    }

    /// Why each model on disk is not in IPFS, by name.
    pub fn sharing_notes(&self) -> HashMap<String, String> {
        lock(&self.notes).clone()
    }

    /// The index's CID, or the file's path.
    pub fn index_name(&self) -> String {
        match &self.settings.index {
            IndexRef::Cid(cid) => cid.clone(),
            IndexRef::File(path) => path.display().to_string(),
        }
    }

    /// The folder that holds a registry model's files.
    pub fn model_dir(&self, name: &str) -> PathBuf {
        self.fetcher.model_dir(name)
    }

    pub fn set_serve_switch(&self, switch: Option<Arc<dyn ServeSwitch>>) {
        *self.serve.write().unwrap_or_else(|e| e.into_inner()) = switch;
    }

    pub fn serve_switch(&self) -> Option<Arc<dyn ServeSwitch>> {
        self.serve.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The last fetch of `name` since the service started.
    pub fn status(&self, name: &str) -> Option<FetchStatus> {
        lock(&self.status).get(name).cloned()
    }

    /// Shows `name` as fetching, before its fetch task runs. Returns false,
    /// and changes nothing, while a fetch of it is under way.
    pub fn begin_fetch(&self, name: &str) -> bool {
        let mut all = lock(&self.status);
        if all.get(name).is_some_and(|s| s.state == FetchState::Fetching) {
            return false;
        }
        let waiting = FetchStatus { detail: Some("waiting to start".into()), ..FetchStatus::starting(0) };
        all.insert(name.to_string(), waiting);
        true
    }

    fn set_status(&self, name: &str, change: impl FnOnce(&mut FetchStatus)) {
        let mut all = lock(&self.status);
        let s = all.entry(name.to_string()).or_insert_with(|| FetchStatus::starting(0));
        change(s);
    }

    /// The index: read again from its file each time, or once by its CID.
    pub async fn index(&self, ipfs: Option<&IpfsOffer>) -> Result<Arc<Index>, String> {
        match &self.settings.index {
            IndexRef::File(path) => {
                let bytes =
                    std::fs::read(path).map_err(|e| format!("cannot read the index {}: {e}", path.display()))?;
                Index::parse(&bytes, None).map(Arc::new).map_err(|e| format!("{}: {e}", path.display()))
            }
            IndexRef::Cid(cid) => {
                let mut cached = self.index.lock().await;
                if let Some(index) = cached.as_ref() {
                    return Ok(index.clone());
                }
                let bytes = self.read_doc(cid, ipfs).await?;
                let index = Arc::new(Index::parse(&bytes, Some(cid))?);
                *cached = Some(index.clone());
                Ok(index)
            }
        }
    }

    /// `name`'s entry and manifest, the manifest checked against the entry.
    pub async fn manifest(&self, name: &str, ipfs: Option<&IpfsOffer>) -> Result<(IndexEntry, Arc<Manifest>), Lookup> {
        let index = self.index(ipfs).await.map_err(Lookup::Unreadable)?;
        let entry = index.get(name).cloned().ok_or_else(|| Lookup::NotFound(name.to_string()))?;
        let cached = lock(&self.manifests).get(&entry.manifest_cid).cloned();
        if let Some(m) = cached {
            // Read for another entry, of this index or an earlier one: it
            // must agree with this one too.
            m.agrees_with(&entry).map_err(|e| Lookup::Unreadable(format!("{name}: {e}")))?;
            return Ok((entry, m));
        }
        let bytes = self.read_doc(&entry.manifest_cid, ipfs).await.map_err(Lookup::Unreadable)?;
        let manifest = Arc::new(Manifest::parse(&bytes, &entry).map_err(Lookup::Unreadable)?);
        lock(&self.manifests).insert(entry.manifest_cid.clone(), manifest.clone());
        Ok((entry, manifest))
    }

    /// The manifest of `name`, if it was read already and agrees with
    /// `entry`: no network.
    pub fn cached_manifest(&self, entry: &IndexEntry) -> Option<Arc<Manifest>> {
        lock(&self.manifests).get(&entry.manifest_cid).filter(|m| m.agrees_with(entry).is_ok()).cloned()
    }

    /// The catalog entry the service serves `name` from.
    pub async fn entry(&self, name: &str, ipfs: Option<&IpfsOffer>) -> Result<CatalogEntry, Lookup> {
        let (_, manifest) = self.manifest(name, ipfs).await?;
        manifest.to_catalog_entry(name, |cid| self.urls(cid)).map_err(Lookup::Unreadable)
    }

    /// Whether every file of `manifest` is on disk and was checked, by the
    /// markers the checks left.
    pub fn on_disk(&self, name: &str, manifest: &Manifest) -> bool {
        match manifest.to_catalog_entry(name, |cid| self.urls(cid)) {
            Ok(entry) => self.fetcher.is_on_disk(&entry.model),
            Err(_) => false,
        }
    }

    /// Each gateway's URL for `cid`, in the config's order.
    pub(crate) fn urls(&self, cid: &str) -> Vec<String> {
        self.settings.gateways.iter().map(|g| format!("{g}/ipfs/{cid}")).collect()
    }

    /// What `manifest`'s license's territories say about `what` here,
    /// against this computer's territory. The words say why, without the
    /// model's name.
    pub fn license_here(&self, manifest: &Manifest, what: Use) -> LicenseHere {
        license_in(manifest, &self.territory(), what)
    }

    /// What `manifest`'s license's territories mean here, for the page:
    /// None when they exclude nothing this computer does.
    pub fn territory_note(&self, manifest: &Manifest) -> Option<TerritoryNote> {
        let t = manifest.license.conditions.territories.as_ref()?;
        let (pin, serve) = (t.covers_use(Use::Pin), t.covers_use(Use::Serve));
        if !pin && !serve {
            return None;
        }
        let (excluded, doing) = (and_list(&t.excluded), uses_words(t));
        if self.territory().is_empty() {
            let still = match (pin, serve) {
                (true, true) => "pins its files and offers it on the network",
                (true, false) => "pins its files",
                _ => "offers it on the network",
            };
            return Some(TerritoryNote {
                refused: false,
                detail: format!(
                    "Its license excludes {excluded} from {doing}. This computer states no territory, so it {still}. \
                     Set the countries it runs in under Provider, Machine, or as territory in the config."
                ),
            });
        }
        let hits = territory_hits(t, &self.territory())?;
        let done = match (pin, serve) {
            (true, true) => "Its files stay out of Kubo, and it isn't offered on the network",
            (true, false) => "Its files stay out of Kubo",
            _ => "It isn't offered on the network",
        };
        Some(TerritoryNote {
            refused: true,
            detail: format!(
                "Its license excludes {excluded} from {doing}, and this computer's territory includes {hits}. {done}."
            ),
        })
    }

    /// What `entry`'s license's territories say about offering it on the
    /// network here. The manifest is read only for an entry whose
    /// conditions set the territories bit, and one read already comes
    /// from memory. An error says why the manifest can't be read yet.
    pub async fn network_license(&self, entry: &IndexEntry, ipfs: Option<&IpfsOffer>) -> Result<LicenseHere, String> {
        let manifest = match self.cached_manifest(entry) {
            Some(m) => m,
            None if entry.conditions & TERRITORIES_BIT == 0 => return Ok(LicenseHere::Clear),
            None => self.manifest(&entry.name, ipfs).await.map_err(|e| e.to_string())?.1,
        };
        Ok(self.license_here(&manifest, Use::Serve))
    }

    /// Unpins every file pinned for `name`: pins an earlier run took,
    /// before the config stated a territory its license excludes from
    /// pinning, or before the person took the model out of IPFS. Kubo
    /// keeps the blocks until its garbage collection.
    pub async fn withdraw_pins(&self, name: &str, ipfs: &IpfsOffer) -> Withdrawn {
        unpin_model(name, ipfs).await
    }

    /// Unpins every model whose license excludes this computer's territory
    /// from pinning, then has Kubo collect garbage, so it no longer hands
    /// out their blocks. A fetch does this for its own model. This runs
    /// for every model with pins, on disk or not, when Kubo starts and
    /// when `POST /ai/v1/territory` sets the territory. Returns the models
    /// whose pins all went.
    pub async fn withdraw_excluded(&self, ipfs: &IpfsOffer) -> Vec<String> {
        let (withdrawn, dropped) = self.withdraw_excluded_pins(ipfs).await;
        if dropped > 0 {
            if let Err(e) = self.collect_garbage(ipfs).await {
                log::warn!("{e}");
            }
        }
        withdrawn
    }

    /// [`Registry::withdraw_excluded`] without the garbage collection; it
    /// also gives how many pins went.
    ///
    /// It fails closed. With no territory stated nothing is excluded, and
    /// nothing is read. Otherwise the manifest is read only for a model
    /// whose index entry sets the territories bit. The pins go when that
    /// manifest can't be read, or when the index no longer names the
    /// model, since its license can't be checked. They stay only while
    /// the index itself can't be read. A note this wrote goes when the
    /// territory no longer excludes the model.
    async fn withdraw_excluded_pins(&self, ipfs: &IpfsOffer) -> (Vec<String>, usize) {
        let mut names: BTreeSet<String> = ipfs
            .pinner
            .list()
            .records()
            .iter()
            .filter_map(|p| p.requested_by.strip_prefix("model ").map(str::to_string))
            .collect();
        names.extend(lock(&self.held_out).keys().cloned());
        if names.is_empty() {
            return (Vec::new(), 0);
        }
        let territory = self.territory();
        if territory.is_empty() {
            for name in &names {
                self.release(name);
            }
            return (Vec::new(), 0);
        }
        let index = match self.index(Some(ipfs)).await {
            Ok(index) => index,
            Err(e) => {
                log::warn!(
                    "the pins of {} models stay, unchecked against this computer's territory: the registry's index can't be read: {e}",
                    names.len()
                );
                return (Vec::new(), 0);
            }
        };
        let (mut withdrawn, mut dropped) = (Vec::new(), 0);
        for name in names {
            let why = match index.get(&name) {
                None => Some(
                    "the registry's index no longer names it, so its license can't be checked against this computer's territory"
                        .to_string(),
                ),
                Some(entry) if entry.conditions & TERRITORIES_BIT == 0 => None,
                Some(_) => match self.manifest(&name, Some(ipfs)).await {
                    Ok((_, manifest)) => match license_in(&manifest, &territory, Use::Pin) {
                        LicenseHere::Excluded(why) => Some(why),
                        _ => None,
                    },
                    Err(e) => Some(format!("its license can't be checked against this computer's territory: {e}")),
                },
            };
            let Some(why) = why else {
                self.release(&name);
                continue;
            };
            let why = format!("{why}, so its files stay out of Kubo");
            let gone = unpin_model(&name, ipfs).await;
            dropped += gone.dropped;
            if !gone.all() {
                log::warn!(
                    "{name}: {why}, but {} of its {} pins stay until the next fetch, Kubo start or territory change",
                    gone.of - gone.dropped,
                    gone.of
                );
                continue;
            }
            if gone.dropped > 0 {
                log::warn!("{name}: {why}; its {} pins went", gone.dropped);
                withdrawn.push(name.clone());
            }
            lock(&self.notes).insert(name.clone(), why.clone());
            lock(&self.held_out).insert(name, why);
        }
        (withdrawn, dropped)
    }

    /// Drops the note [`Registry::withdraw_excluded`] wrote for `name`, if
    /// nothing has written another since.
    fn release(&self, name: &str) {
        let held = lock(&self.held_out).remove(name);
        if let Some(why) = held {
            let mut notes = lock(&self.notes);
            if notes.get(name) == Some(&why) {
                notes.remove(name);
            }
        }
    }

    /// Fetches every file of `name` that is missing, through Kubo when
    /// `ipfs` runs and else through the gateways, and keeps each one only
    /// when its size and SHA-256 match the manifest. Returns the catalog
    /// entry and the model's folder. Two fetches of one model wait for each
    /// other; the second finds the files checked.
    ///
    /// While `ipfs` runs, files that came from the gateways or were on
    /// disk already are then added to Kubo and pinned, in a task of their
    /// own: the fetch returns first, and the status says when that ends.
    pub async fn fetch(
        &self,
        name: &str,
        ipfs: Option<Arc<IpfsOffer>>,
        progress: &(dyn Fn(&Progress) + Send + Sync),
    ) -> Result<(CatalogEntry, PathBuf), String> {
        let gate = lock(&self.fetching).entry(name.to_string()).or_default().clone();
        let _one = gate.lock().await;
        let client = ipfs.as_ref().map(|i| i.client.clone());
        self.set_status(name, |s| {
            *s = FetchStatus { detail: Some("reading the manifest".into()), ..FetchStatus::starting(0) }
        });
        let result = self.fetch_files(name, ipfs.clone(), progress).await;
        match &result {
            Ok(_) => {
                let came = self.status(name).and_then(|s| s.via);
                let job = match ipfs {
                    Some(ipfs) if came != Some(FetchVia::Kubo) => self.plan_adding(name, ipfs).await,
                    _ => None,
                };
                match &job {
                    Some(Adding::Never(why)) => {
                        lock(&self.notes).insert(name.to_string(), why.clone());
                    }
                    Some(Adding::Done) => {
                        lock(&self.notes).remove(name);
                    }
                    _ => {}
                }
                self.set_status(name, |s| {
                    s.state = FetchState::Fetched;
                    s.file = None;
                    s.done_bytes = s.total_bytes;
                    let via = match s.via {
                        Some(FetchVia::Kubo) if s.pinned => ", through Kubo, and pinned",
                        Some(FetchVia::Kubo) => ", through Kubo",
                        Some(FetchVia::Gateway) => ", through the gateways",
                        None => ", already on disk",
                    };
                    log::info!("{name}: every file matches its manifest{via}");
                    match &job {
                        Some(Adding::Done) => s.pinned = true,
                        Some(Adding::Job(_)) => s.detail = Some(ADDING_TO_KUBO.into()),
                        Some(Adding::Never(why)) => s.detail = Some(why.clone()),
                        None => {}
                    }
                });
                if let Some(Adding::Job(job)) = job {
                    if lock(&self.adding).insert(name.to_string()) {
                        tokio::spawn(job.run());
                    }
                }
            }
            Err(e) => {
                log::error!("{name}: {e}");
                self.set_status(name, |s| {
                    s.state = FetchState::Failed;
                    s.detail = Some(e.clone());
                });
            }
        }
        if let Some(client) = &client {
            self.collector.collect_pending(client, &self.adding, &self.status).await;
        }
        result
    }

    async fn fetch_files(
        &self,
        name: &str,
        ipfs: Option<Arc<IpfsOffer>>,
        progress: &(dyn Fn(&Progress) + Send + Sync),
    ) -> Result<(CatalogEntry, PathBuf), String> {
        let (_, manifest) = self.manifest(name, ipfs.as_deref()).await.map_err(|e| e.to_string())?;
        let entry = manifest.to_catalog_entry(name, |cid| self.urls(cid))?;
        // Kubo hands every block it holds, pinned or not, to any IPFS peer
        // that asks, so a license that excludes this computer's territory
        // from pinning keeps the files out of Kubo altogether.
        let kept_out = match ipfs.as_deref().map(|on| (on, self.license_here(&manifest, Use::Pin))) {
            Some((on, LicenseHere::Excluded(why))) => {
                log::warn!("{name}: {why}, so its files stay out of Kubo");
                self.withdraw_pins(name, on).await;
                Some(why)
            }
            Some((on, _)) if self.is_unshared(name) => {
                let why = "you took it out of IPFS".to_string();
                log::info!("{name}: {why}, so its files stay out of Kubo");
                self.withdraw_pins(name, on).await;
                Some(why)
            }
            Some((_, LicenseHere::Unstated(why))) => {
                log::warn!(
                    "{name}: {why}; its files go into Kubo all the same. Set the countries this computer runs in on the page's Provider screen, or as territory in the config, in ISO 3166-1 codes"
                );
                None
            }
            _ => None,
        };
        let ipfs = if kept_out.is_some() { None } else { ipfs };
        let total: u64 = entry.model.files.iter().map(|f| f.bytes).sum();
        self.set_status(name, |s| {
            s.total_bytes = total;
            s.detail = Some("waiting to check its files".into());
        });
        let _permit = self.downloads.acquire().await.map_err(|_| "the service is stopping".to_string())?;
        self.set_status(name, |s| s.detail = Some("checking its files".into()));
        let missing: Vec<ModelFile> =
            self.fetcher.missing(&entry.model).await.map_err(|e| e.to_string())?.into_iter().cloned().collect();
        let need: u64 = missing.iter().map(|f| f.bytes).sum();
        let counter = Counter::new(total - need);
        let report = |p: &Progress| {
            let done = counter.add(p);
            self.set_status(name, |s| {
                s.file = Some(p.file.clone());
                s.done_bytes = done;
            });
            progress(p);
        };
        self.set_status(name, |s| {
            s.done_bytes = total - need;
            s.detail = None;
        });
        if missing.is_empty() {
            return Ok((entry.clone(), self.fetcher.model_dir(name)));
        }

        if let Some(ipfs) = ipfs.as_deref() {
            let free = ipfs.pinner.free_bytes();
            let answers = need <= free && self.connect_peers(&ipfs.client).await;
            if need <= free && !answers {
                if self.settings.gateways.is_empty() {
                    return Err(format!(
                        "Kubo's API did not answer within {} s; see the IPFS offer's state, or add gateways to [registry]",
                        KUBO_START_WAIT.as_secs()
                    ));
                }
                log::warn!(
                    "{name}: Kubo's API did not answer within {} s; fetching through the gateways, to add to Kubo afterwards",
                    KUBO_START_WAIT.as_secs()
                );
            } else if answers {
                let source = KuboSource::new(ipfs.client.clone(), self, &manifest)?;
                // Without that block a read through Kubo would stall, and
                // be tried again, before the gateways get their turn.
                if !self.settings.gateways.is_empty() && !source.finds(&missing[0]).await {
                    log::warn!(
                        "{name}: Kubo found no copy of {} within {} s; fetching through the gateways, to add to Kubo afterwards",
                        missing[0].name,
                        KUBO_FIND_WAIT.as_secs()
                    );
                    return self.fetch_from_gateways(name, entry, &report).await;
                }
                let blocks = ipfs.client.hold_blocks().await;
                self.set_status(name, |s| s.via = Some(FetchVia::Kubo));
                match self.fetcher.ensure_from(&entry.model, &source, &report).await {
                    Ok(dir) => {
                        let pinned = self.pin(name, ipfs, &source, &missing).await;
                        drop(blocks);
                        // A territory change may have missed the last pins.
                        let pinned = self.recheck(name, ipfs, &manifest).await.and(pinned);
                        self.set_status(name, |s| {
                            s.pinned = pinned.is_ok();
                            s.detail = pinned.err();
                        });
                        return Ok((entry, dir));
                    }
                    Err(FetchError::SourceRefused(why)) => {
                        drop(blocks);
                        // No file from this fetch will be pinned. Kubo can
                        // collect its blocks before a long gateway download.
                        let fallback = !self.settings.gateways.is_empty();
                        if fallback {
                            self.set_status(name, |s| s.via = Some(FetchVia::Gateway));
                        }
                        self.withdraw_after_fetch(name, ipfs, &why).await;
                        if !fallback {
                            return Err(why);
                        }
                    }
                    Err(e @ FetchError::Http(_)) if !self.settings.gateways.is_empty() => {
                        log::warn!("{name}: through Kubo: {e}; trying the gateways");
                    }
                    Err(e) => return Err(e.to_string()),
                }
            } else if self.settings.gateways.is_empty() {
                return Err(PinError::OverLimit { needed: need, free }.to_string()
                    + "; raise the IPFS storage limit on the page's Provider screen, or add gateways to [registry]");
            } else {
                log::info!(
                    "{name}: {} to fetch, and {} free under the IPFS storage limit; fetching through the gateways, and keeping it out of IPFS",
                    gb(need),
                    gb(free)
                );
            }
        }
        if self.settings.gateways.is_empty() {
            if let Some(why) = kept_out {
                return Err(format!(
                    "{why}, so its files don't come through Kubo; add gateways to [registry] to fetch it"
                ));
            }
            return Err("the IPFS offer is off and [registry] names no gateways: turn IPFS on, or add gateways".into());
        }
        self.fetch_from_gateways(name, entry, &report).await
    }

    async fn fetch_from_gateways(
        &self,
        name: &str,
        entry: CatalogEntry,
        report: &(dyn Fn(&Progress) + Send + Sync),
    ) -> Result<(CatalogEntry, PathBuf), String> {
        self.set_status(name, |s| {
            s.via = Some(FetchVia::Gateway);
            s.pinned = false;
        });
        let dir = self.fetcher.ensure(&entry.model, report).await.map_err(|e| e.to_string())?;
        Ok((entry, dir))
    }

    /// Pins each file that came through Kubo, as `model <name>`. Every file
    /// is tried; the error names the first that failed.
    async fn pin(
        &self,
        name: &str,
        ipfs: &IpfsOffer,
        source: &KuboSource<'_>,
        fetched: &[ModelFile],
    ) -> Result<(), String> {
        let requester = format!("model {name}");
        let mut first = None;
        for f in fetched {
            let Some(cid) = source.cids.get(&f.name) else { continue };
            if let Err(e) = ipfs.pinner.pin(*cid, &requester).await {
                log::warn!("{name}: {} is on disk but not pinned: {e}", f.name);
                first.get_or_insert_with(|| format!("{} is not pinned: {e}", f.name));
            }
        }
        if first.is_none() {
            if let Ok((entry, _)) = self.manifest(name, Some(ipfs)).await {
                pin_docs(ipfs, &self.docs(&entry)).await;
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// Reads `manifest`'s license again, against the territory as it is
    /// now, once `name`'s pins are taken. When it now excludes the
    /// territory, every pin of the model goes, and Kubo collects garbage
    /// once nothing it takes in keeps it waiting. The error, and the note,
    /// say why.
    async fn recheck(&self, name: &str, ipfs: &IpfsOffer, manifest: &Manifest) -> Result<(), String> {
        let LicenseHere::Excluded(why) = self.license_here(manifest, Use::Pin) else { return Ok(()) };
        let why = format!("{why}, so its files stay out of Kubo");
        self.withdraw_after_fetch(name, ipfs, &why).await;
        Err(why)
    }

    async fn withdraw_after_fetch(&self, name: &str, ipfs: &IpfsOffer, why: &str) {
        log_withdrawn(name, why, unpin_model(name, ipfs).await);
        if let Err(e) = self.collect_garbage(ipfs).await {
            log::warn!("{e}");
        }
        lock(&self.notes).insert(name.to_string(), why.to_string());
    }

    /// The documents a computer that shares `entry`'s model pins beside its
    /// files, so a peer with no gateway can read them through IPFS too: the
    /// index, when it came by CID, and the model's manifest.
    fn docs(&self, entry: &IndexEntry) -> Vec<(Cid, String)> {
        let mut docs = Vec::new();
        if let IndexRef::Cid(cid) = &self.settings.index {
            if let Ok(cid) = Cid::from_str(cid) {
                docs.push((cid, INDEX_REQUESTER.to_string()));
            }
        }
        if let Ok(cid) = Cid::from_str(&entry.manifest_cid) {
            docs.push((cid, format!("model {}", entry.name)));
        }
        docs
    }

    /// What adding `name`'s files to Kubo takes, after a fetch that didn't
    /// come through Kubo: the files not yet pinned for the model. `None`
    /// when the manifest can't be read, which the fetch just did.
    async fn plan_adding(&self, name: &str, ipfs: Arc<IpfsOffer>) -> Option<Adding> {
        let (entry, manifest) = self.manifest(name, Some(&ipfs)).await.ok()?;
        if self.is_unshared(name) {
            return Some(Adding::Never("you took it out of IPFS, so its files stay out of Kubo".into()));
        }
        if let LicenseHere::Excluded(why) = self.license_here(&manifest, Use::Pin) {
            return Some(Adding::Never(format!("{why}, so its files stay out of Kubo")));
        }
        let Some(max_links) = file_max_links(entry.cid_profile) else {
            return Some(Adding::Never(format!(
                "its files stay out of Kubo: cidProfile {} names no way to add them",
                entry.cid_profile
            )));
        };
        let requester = format!("model {name}");
        let pins = ipfs.pinner.list();
        let dir = self.fetcher.model_dir(name);
        let mut files = Vec::new();
        for f in &manifest.files {
            // The manifest's check read every CID already.
            let Ok(cid) = Cid::from_str(&f.cid) else { continue };
            if pins.get(&cid, &requester).is_none() {
                files.push(AddFile { name: f.path.clone(), path: dir.join(&f.path), bytes: f.bytes, cid });
            }
        }
        if files.is_empty() {
            return Some(Adding::Done);
        }
        // A model goes into IPFS whole or not at all: weights without the
        // license file beside them, or half a split model, serve nobody.
        let need: u64 = files.iter().map(|f| f.bytes).sum();
        let free = ipfs.pinner.free_bytes();
        if need > free {
            return Some(Adding::Never(format!(
                "its files are not in IPFS: they need {}, more than the {} left under the storage limit",
                size_words(need),
                size_words(free)
            )));
        }
        Some(Adding::Job(AddJob {
            name: name.to_string(),
            files,
            max_links,
            ipfs,
            status: self.status.clone(),
            adding: self.adding.clone(),
            collector: self.collector.clone(),
            notes: self.notes.clone(),
            docs: self.docs(&entry),
            manifest,
            territory: self.territory.clone(),
        }))
    }

    /// Restores the models on disk and cleans up interrupted work when Kubo starts.
    pub async fn share_on_disk(&self, ipfs: Arc<IpfsOffer>) {
        ipfs.start_sharing(Some(self)).await;
    }

    /// Adds the files of every registry model wholly on disk to Kubo and
    /// pins them, as a fetch while the IPFS offer runs does: the models
    /// fetched while IPFS was off, and any whose pins went. One model at a
    /// time, in the index's order. A model the person took out of IPFS, or
    /// whose license excludes this computer's territory from pinning, stays
    /// out, and pins an earlier run took for it go. One that doesn't fit
    /// under the storage limit stays out too. The page shows why. Kubo
    /// hashes each file before it goes in, so a large model takes as long
    /// as reading it from disk. This runs when Kubo starts, and when
    /// `POST /ai/v1/territory` sets the territory.
    pub(crate) async fn share_models(&self, ipfs: Arc<IpfsOffer>, starting: bool) {
        // A model taken out of IPFS while Kubo was off still has its pins.
        let pinned = ipfs.pinner.list();
        let left: Vec<String> = self
            .unshared()
            .into_iter()
            .filter(|name| pinned.records().iter().any(|p| p.requested_by == format!("model {name}")))
            .collect();
        let mut dropped = 0;
        for name in &left {
            dropped += self.withdraw_pins(name, &ipfs).await.dropped;
        }
        // So do pins of a model whose license now excludes this computer's
        // territory: the territory, or the rule, changed since they were
        // taken. One garbage collection serves both.
        dropped += self.withdraw_excluded_pins(&ipfs).await.1;
        // A guest download can hold blocks for minutes. Models on disk
        // can start sharing while collection waits for those blocks.
        let collect = async {
            if starting || dropped > 0 {
                if let Err(e) = self.collect_garbage(&ipfs).await {
                    log::warn!("{e}");
                }
            }
        };
        tokio::join!(collect, self.restore_models(ipfs.clone()));
    }

    async fn restore_models(&self, ipfs: Arc<IpfsOffer>) {
        let index = match self.index(Some(&ipfs)).await {
            Ok(index) => index,
            Err(e) => {
                log::warn!("the models on disk are not added to IPFS: the registry's index can't be read: {e}");
                return;
            }
        };
        let names: Vec<String> = index
            .models
            .iter()
            .filter(|m| self.fetcher.model_dir(&m.name).is_dir() && !self.is_unshared(&m.name))
            .map(|m| m.name.clone())
            .collect();
        for name in names {
            let manifest = match self.manifest(&name, Some(&ipfs)).await {
                Ok((_, m)) => m,
                Err(e) => {
                    log::warn!("{name}: not added to IPFS: {e}");
                    continue;
                }
            };
            if !self.on_disk(&name, &manifest) {
                continue;
            }
            match self.plan_adding(&name, ipfs.clone()).await {
                Some(Adding::Job(job)) => {
                    if lock(&self.adding).insert(name.clone()) {
                        job.run().await;
                    }
                }
                Some(Adding::Never(why)) => {
                    log::info!("{name}: {why}");
                    lock(&self.notes).insert(name, why);
                }
                Some(Adding::Done) => {
                    lock(&self.notes).remove(&name);
                    if let Ok((entry, _)) = self.manifest(&name, Some(&ipfs)).await {
                        pin_docs(&ipfs, &self.docs(&entry)).await;
                    }
                    // The territory can have changed since plan_adding read
                    // the license; the note says why when the pins go.
                    let _ = self.recheck(&name, &ipfs, &manifest).await;
                }
                None => {}
            }
        }
    }

    /// Shares `name` again after the person took it out of IPFS: from now
    /// on its files go into Kubo, and when they are on disk they are added
    /// and pinned now, in a task of their own.
    pub async fn share(&self, name: &str, ipfs: Option<Arc<IpfsOffer>>) {
        self.unshared.write().unwrap_or_else(|e| e.into_inner()).remove(name);
        lock(&self.notes).remove(name);
        let Some(ipfs) = ipfs else { return };
        let on_disk = match self.manifest(name, Some(&ipfs)).await {
            Ok((_, m)) => self.on_disk(name, &m),
            Err(_) => false,
        };
        if !on_disk {
            return;
        }
        match self.plan_adding(name, ipfs).await {
            Some(Adding::Job(job)) => {
                if lock(&self.adding).insert(name.to_string()) {
                    tokio::spawn(job.run());
                }
            }
            Some(Adding::Never(why)) => {
                lock(&self.notes).insert(name.to_string(), why);
            }
            _ => {}
        }
    }

    /// Has Kubo drop every block no pin holds, so it no longer hands them
    /// out: at once, or, while a fetch through Kubo or an add runs, once
    /// the last of them ends. Ok(false) when it waits.
    pub async fn collect_garbage(&self, ipfs: &IpfsOffer) -> Result<bool, String> {
        self.collector.collect(&ipfs.client, &self.adding, &self.status).await
    }

    /// Takes `name` out of IPFS: from now on its files stay out of Kubo,
    /// and every pin taken for it goes. The caller then has Kubo collect
    /// garbage, so it no longer holds the blocks to hand out.
    pub async fn unshare(&self, name: &str, ipfs: Option<&IpfsOffer>) {
        self.unshared.write().unwrap_or_else(|e| e.into_inner()).insert(name.to_string());
        lock(&self.notes).remove(name);
        if let Some(ipfs) = ipfs {
            self.withdraw_pins(name, ipfs).await;
        }
    }

    /// Waits until Kubo's API answers, then dials the peers: at most once
    /// every 5 minutes after a dial that reached one, since Kubo keeps a
    /// connection open, and after 30 seconds when none answered, since a
    /// peer that doesn't answer holds up each read for `DIAL_WAIT`.
    /// Returns false when Kubo's API never answered.
    pub(crate) async fn connect_peers(&self, client: &KuboClient) -> bool {
        if !kubo_answers(client, KUBO_START_WAIT).await {
            return false;
        }
        let peers = self.kubo_peers();
        {
            let mut last = lock(&self.dialed);
            let wait = |reached| if reached { REDIAL } else { REDIAL_FAILED };
            if peers.is_empty() || last.is_some_and(|(t, reached)| t.elapsed() < wait(reached)) {
                return true;
            }
            // A fetch that starts meanwhile doesn't dial as well.
            *last = Some((Instant::now(), false));
        }
        if dial_peers(client, &peers).await {
            *lock(&self.dialed) = Some((Instant::now(), true));
        }
        true
    }

    /// The bytes of a document of at most one block, from Kubo and then
    /// each gateway, the first whose bytes hash to `cid`.
    async fn read_doc(&self, cid: &str, ipfs: Option<&IpfsOffer>) -> Result<Vec<u8>, String> {
        let mut errors = Vec::new();
        if let Some(ipfs) = ipfs {
            if !self.connect_peers(&ipfs.client).await {
                errors.push(format!("Kubo's API did not answer within {} s", KUBO_START_WAIT.as_secs()));
            } else {
                let wait = if self.settings.gateways.is_empty() { DOC_WAIT } else { KUBO_DOC_WAIT };
                match read_from_kubo(&ipfs.client, cid, wait).await {
                    Ok(bytes) if raw_cid(&bytes) == cid => return Ok(bytes),
                    Ok(_) => errors.push(format!("Kubo sent bytes that do not hash to {cid}")),
                    Err(e) => errors.push(format!("Kubo: {e}")),
                }
            }
        }
        for gateway in &self.settings.gateways {
            match self.read_from_gateway(gateway, cid).await {
                Ok(bytes) if raw_cid(&bytes) == cid => return Ok(bytes),
                Ok(_) => errors.push(format!("{gateway} sent bytes that do not hash to {cid}")),
                Err(e) => errors.push(format!("{gateway}: {e}")),
            }
        }
        if errors.is_empty() {
            return Err(format!(
                "cannot read {cid}: the IPFS offer is off and [registry] names no gateways; turn IPFS on, or add gateways"
            ));
        }
        Err(format!("cannot read {cid}: {}", errors.join("; ")))
    }

    async fn read_from_gateway(&self, gateway: &str, cid: &str) -> Result<Vec<u8>, String> {
        let mut r = self.http.get(format!("{gateway}/ipfs/{cid}")).send().await.map_err(|e| e.to_string())?;
        if !r.status().is_success() {
            return Err(format!("HTTP {}", r.status().as_u16()));
        }
        let mut out = Vec::new();
        while let Some(chunk) = r.chunk().await.map_err(|e| e.to_string())? {
            out.extend_from_slice(&chunk);
            if out.len() > MAX_DOC_BYTES {
                return Err(format!("more than the {MAX_DOC_BYTES} bytes one block holds"));
            }
        }
        Ok(out)
    }
}

/// Kubo's garbage collection drops every block no pin holds, so it would
/// drop the blocks of a fetch through Kubo, or of an add, that are not
/// pinned yet. While either runs it waits, and the last of them to end
/// runs it.
#[derive(Debug, Default)]
struct Collector {
    pending: std::sync::atomic::AtomicBool,
}

impl Collector {
    fn busy(adding: &Mutex<HashSet<String>>, status: &Mutex<HashMap<String, FetchStatus>>) -> bool {
        !lock(adding).is_empty()
            || lock(status).values().any(|s| s.state == FetchState::Fetching && s.via != Some(FetchVia::Gateway))
    }

    /// Runs the collection now, or once Kubo is no longer busy: Ok(false)
    /// when it waits.
    async fn collect(
        &self,
        client: &KuboClient,
        adding: &Mutex<HashSet<String>>,
        status: &Mutex<HashMap<String, FetchStatus>>,
    ) -> Result<bool, String> {
        use std::sync::atomic::Ordering;
        if Collector::busy(adding, status) {
            self.pending.store(true, Ordering::SeqCst);
            log::info!("Kubo collects garbage once the models it is taking in are pinned");
            return Ok(false);
        }
        self.pending.store(false, Ordering::SeqCst);
        match client.repo_gc(Duration::from_secs(600)).await {
            Ok(n) => {
                log::info!("Kubo removed {n} blocks that no pin holds");
                Ok(true)
            }
            Err(e) => Err(format!(
                "Kubo's garbage collection failed: {e}; until one succeeds, Kubo still holds the blocks of what \
                 was unpinned, and hands them to peers that ask"
            )),
        }
    }

    /// Runs a collection that waited, once nothing keeps it waiting.
    async fn collect_pending(
        &self,
        client: &KuboClient,
        adding: &Mutex<HashSet<String>>,
        status: &Mutex<HashMap<String, FetchStatus>>,
    ) {
        if self.pending.load(std::sync::atomic::Ordering::SeqCst) {
            if let Err(e) = self.collect(client, adding, status).await {
                log::warn!("{e}");
            }
        }
    }
}

/// A size for a person: "12.3 GB", "512 MB" or "300024 bytes".
fn size_words(bytes: u64) -> String {
    match bytes {
        b if b >= 1_000_000_000 => gb(b),
        b if b >= 1_000_000 => format!("{} MB", b / 1_000_000),
        b => format!("{b} bytes"),
    }
}

/// Whether Kubo's API answers within `wait`, asked once a second.
pub(crate) async fn kubo_answers(client: &KuboClient, wait: Duration) -> bool {
    let quick = client.clone().with_timeout(Duration::from_secs(5));
    let deadline = Instant::now() + wait;
    loop {
        if quick.peer_id().await.is_ok() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// The multiaddrs Kubo dials before it reads.
#[derive(Clone, Debug, Default)]
pub(crate) struct Peers {
    /// `[registry] peers`.
    configured: Vec<String>,
    /// Kubo's addresses from the documents of the network's providers
    /// that offer IPFS.
    network: Vec<String>,
}

impl Peers {
    fn is_empty(&self) -> bool {
        self.configured.is_empty() && self.network.is_empty()
    }
}

/// Dials each peer, all at once; returns whether Kubo reached at least
/// one. A provider's document lists every address it has, and some fail
/// from here as a rule, such as another region's private ones, so those
/// failures go to the log at a lower level than a configured peer's.
async fn dial_peers(client: &KuboClient, peers: &Peers) -> bool {
    let mut dials = tokio::task::JoinSet::new();
    for (addr, configured) in peers.configured.iter().map(|a| (a, true)).chain(peers.network.iter().map(|a| (a, false)))
    {
        let (dialer, addr) = (client.clone().with_timeout(DIAL_WAIT), addr.clone());
        dials.spawn(async move { (dialer.swarm_connect(&addr).await, addr, configured) });
    }
    let mut reached = false;
    while let Some(done) = dials.join_next().await {
        match done {
            Ok((Ok(()), _, _)) => reached = true,
            Ok((Err(e), addr, true)) => log::warn!("Kubo cannot reach the registry peer {addr}: {e}"),
            Ok((Err(e), addr, false)) => log::info!("Kubo cannot reach the network provider's Kubo at {addr}: {e}"),
            Err(e) => log::warn!("a dial of Kubo's peers ended: {e}"),
        }
    }
    reached
}

async fn read_from_kubo(client: &KuboClient, cid: &str, wait: Duration) -> Result<Vec<u8>, String> {
    let cid = Cid::from_str(cid).map_err(|e| e.to_string())?;
    let reading = async {
        let mut cat = client.cat(&cid).await.map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while let Some(chunk) = cat.chunk().await.map_err(|e| e.to_string())? {
            out.extend_from_slice(&chunk);
            if out.len() > MAX_DOC_BYTES {
                return Err(format!("more than the {MAX_DOC_BYTES} bytes one block holds"));
            }
        }
        Ok(out)
    };
    tokio::time::timeout(wait, reading).await.map_err(|_| format!("nothing within {} s", wait.as_secs()))?
}

/// Why a registry model could not be looked up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// The index has no model of that name.
    NotFound(String),
    /// The index or the manifest could not be read or checked.
    Unreadable(String),
}

impl std::fmt::Display for Lookup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Lookup::NotFound(name) => write!(f, "the registry has no model named {name}"),
            Lookup::Unreadable(e) => f.write_str(e),
        }
    }
}

/// Bytes on disk across a model's files, from per-file progress: the files
/// done so far, and the one under way.
struct Counter {
    state: Mutex<(u64, HashSet<String>)>,
}

impl Counter {
    fn new(already: u64) -> Counter {
        Counter { state: Mutex::new((already, HashSet::new())) }
    }

    fn add(&self, p: &Progress) -> u64 {
        let mut s = lock(&self.state);
        if p.done == p.total {
            if s.1.insert(p.file.clone()) {
                s.0 += p.total;
            }
            s.0
        } else {
            s.0 + p.done
        }
    }
}

/// The local Kubo as a source of a model's files, by each file's CID.
pub(crate) struct KuboSource<'a> {
    client: KuboClient,
    /// The guest archive has no registry license.
    model: Option<(&'a Registry, &'a Manifest)>,
    cids: HashMap<String, Cid>,
    /// The configured peers and the network's IPFS providers, dialed
    /// again before each file and each retry: a transfer that broke off
    /// with its peer may resume only once Kubo is connected to it again.
    peers: Peers,
}

impl<'a> KuboSource<'a> {
    fn new(client: KuboClient, registry: &'a Registry, manifest: &'a Manifest) -> Result<Self, String> {
        let mut cids = HashMap::new();
        for f in &manifest.files {
            cids.insert(f.path.clone(), Cid::from_str(&f.cid).map_err(|e| format!("{}: {e}", f.path))?);
        }
        Ok(Self { client, cids, peers: registry.kubo_peers(), model: Some((registry, manifest)) })
    }

    fn check_license(&self) -> Result<(), FetchError> {
        if let Some((registry, manifest)) = self.model {
            if let LicenseHere::Excluded(why) = registry.license_here(manifest, Use::Pin) {
                return Err(FetchError::SourceRefused(format!("{why}, so its files stay out of Kubo")));
            }
        }
        Ok(())
    }

    /// A source for files that aren't a registry model's, each named with
    /// its CID: the Linux guest's archive.
    pub(crate) fn of(client: KuboClient, cids: HashMap<String, Cid>, peers: Peers) -> Self {
        Self { client, cids, peers, model: None }
    }

    /// Whether Kubo gets `file`'s first block within `KUBO_FIND_WAIT`.
    pub(crate) async fn finds(&self, file: &ModelFile) -> bool {
        let Some(cid) = self.cids.get(&file.name) else { return false };
        dial_peers(&self.client, &self.peers).await;
        self.check_license().is_ok()
            && self.client.clone().with_timeout(KUBO_FIND_WAIT).block_stat(cid, false).await.is_ok()
    }
}

impl StreamSource for KuboSource<'_> {
    fn open<'a>(
        &'a self,
        file: &'a ModelFile,
        offset: u64,
    ) -> ai_models::BoxFuture<'a, Result<Box<dyn ByteStream>, FetchError>> {
        Box::pin(async move {
            self.check_license()?;
            let cid =
                self.cids.get(&file.name).ok_or_else(|| FetchError::Http(format!("Kubo: {} has no CID", file.name)))?;
            dial_peers(&self.client, &self.peers).await;
            self.check_license()?;
            let cat = self.client.cat_from(cid, offset).await.map_err(|e| FetchError::Http(format!("Kubo: {e}")))?;
            Ok(Box::new(KuboStream(cat)) as Box<dyn ByteStream>)
        })
    }

    fn name(&self) -> &str {
        "Kubo"
    }
}

struct KuboStream(Cat);

impl ByteStream for KuboStream {
    fn next(&mut self) -> ai_models::BoxFuture<'_, Result<Option<Vec<u8>>, String>> {
        Box::pin(async move { self.0.chunk().await.map(|c| c.map(|b| b.to_vec())).map_err(|e| e.to_string()) })
    }
}

/// What adding a fetched model's files to Kubo takes.
enum Adding {
    /// Every file is pinned for the model already.
    Done,
    /// The files to add, in a task of their own.
    Job(AddJob),
    /// They can't be added; the reason.
    Never(String),
}

/// One file to add: its name in the manifest, its path in the model's
/// folder, its size and the CID the manifest gives it.
struct AddFile {
    name: String,
    path: PathBuf,
    bytes: u64,
    cid: Cid,
}

/// Adds a model's checked files to Kubo and pins them, so other
/// providers' Kubo can fetch them from this computer: by reference with
/// the filestore on, else as a copy. It owns what it needs, since it
/// outlives the fetch that started it.
struct AddJob {
    name: String,
    files: Vec<AddFile>,
    /// The links a node holds under the index's `cidProfile`.
    max_links: u32,
    ipfs: Arc<IpfsOffer>,
    status: Arc<Mutex<HashMap<String, FetchStatus>>>,
    adding: Arc<Mutex<HashSet<String>>>,
    notes: Arc<Mutex<HashMap<String, String>>>,
    collector: Arc<Collector>,
    /// The index and the manifest, pinned once every file is in.
    docs: Vec<(Cid, String)>,
    /// Its license is read again, against `territory`, before each file
    /// and once every file is in: the page can set the territory during
    /// an add.
    manifest: Arc<Manifest>,
    territory: Arc<RwLock<Vec<String>>>,
}

impl AddJob {
    async fn run(self) {
        // The model leaves `adding` however the job ends, cancelled with
        // the IPFS offer's stop included.
        struct Leave<'a>(&'a Mutex<HashSet<String>>, &'a str);
        impl Drop for Leave<'_> {
            fn drop(&mut self) {
                lock(self.0).remove(self.1);
            }
        }
        let leave = Leave(&self.adding, &self.name);
        let outcome = self.add_all().await;
        match &outcome {
            Ok(()) => lock(&self.notes).remove(&self.name),
            Err(why) => lock(&self.notes).insert(self.name.clone(), why.clone()),
        };
        // A fetch of the model that started meanwhile reports for itself,
        // and finds the pins this one took.
        if let Some(s) = lock(&self.status).get_mut(&self.name).filter(|s| s.state == FetchState::Fetched) {
            s.pinned = outcome.is_ok();
            s.detail = outcome.err();
        }
        drop(leave);
        self.collector.collect_pending(&self.ipfs.client, &self.adding, &self.status).await;
    }

    /// Adds each file in turn. Every file is tried; the error names the
    /// first that stayed out.
    async fn add_all(&self) -> Result<(), String> {
        let name = &self.name;
        if !kubo_answers(&self.ipfs.client, KUBO_START_WAIT).await {
            let why = format!(
                "Kubo's API did not answer within {} s, so its files are not in Kubo",
                KUBO_START_WAIT.as_secs()
            );
            log::warn!("{name}: {why}");
            return Err(why);
        }
        let requester = format!("model {name}");
        let (mut added, mut first) = (0, None);
        for f in &self.files {
            if let Some(why) = self.excluded() {
                return self.withdraw(why).await;
            }
            match self.add_one(f, &requester).await {
                Ok(()) => added += 1,
                Err(e) => {
                    log::warn!("{name}: {e}");
                    first.get_or_insert(e);
                }
            }
        }
        if added > 0 {
            let how = if self.ipfs.filestore { "by reference" } else { "as a copy" };
            log::info!(
                "{name}: added {added} of {} files to Kubo {how} and pinned them; other providers' Kubo can fetch them from this computer",
                self.files.len()
            );
        }
        if first.is_none() {
            pin_docs(&self.ipfs, &self.docs).await;
        }
        // A change of territory starts a pass of its own, which sees only
        // the pins taken by then: these, the manifest's too, can have come
        // later.
        if let Some(why) = self.excluded() {
            return self.withdraw(why).await;
        }
        first.map_or(Ok(()), Err)
    }

    /// Why the license keeps the files out of Kubo now, if it does.
    fn excluded(&self) -> Option<String> {
        let territory = self.territory.read().unwrap_or_else(|e| e.into_inner()).clone();
        match license_in(&self.manifest, &territory, Use::Pin) {
            LicenseHere::Excluded(why) => Some(format!("{why}, so its files stay out of Kubo")),
            _ => None,
        }
    }

    /// Unpins what this add pinned, and has Kubo collect garbage once the
    /// add ends. The error is `why`, which [`AddJob::run`] keeps as the note.
    async fn withdraw(&self, why: String) -> Result<(), String> {
        log_withdrawn(&self.name, &why, unpin_model(&self.name, &self.ipfs).await);
        if let Err(e) = self.collector.collect(&self.ipfs.client, &self.adding, &self.status).await {
            log::warn!("{e}");
        }
        Err(why)
    }

    /// Has Kubo hash the file, which stores nothing, and adds it only when
    /// the CID is the manifest's. Then pins it.
    async fn add_one(&self, f: &AddFile, requester: &str) -> Result<(), String> {
        let free = self.ipfs.pinner.free_bytes();
        if f.bytes > free {
            return Err(format!(
                "{} is not added to Kubo: it takes {}, and {} is free under the storage limit",
                f.name,
                size_words(f.bytes),
                size_words(free)
            ));
        }
        let path = std::path::absolute(&f.path)
            .map_err(|e| format!("{} is not added to Kubo: no absolute path for {}: {e}", f.name, f.path.display()))?;
        let open = || async {
            tokio::fs::File::open(&path)
                .await
                .map_err(|e| format!("{} is not added to Kubo: cannot open {}: {e}", f.name, path.display()))
        };
        // The whole file passes through Kubo; 20 MB/s is slower than any
        // disk it ran on.
        let wait = Duration::from_secs(600 + f.bytes / 20_000_000);
        let client = &self.ipfs.client;
        let _blocks = client.hold_blocks().await;
        let differs = |got: &Cid| {
            format!(
                "{} stays out of Kubo: Kubo gives it the CID {got}, and the manifest says {}; the file is still served from disk",
                f.name, f.cid
            )
        };
        let hashed = client
            .add_from_disk(open().await?, f.bytes, &path, self.max_links, AddMode::HashOnly, wait)
            .await
            .map_err(|e| format!("{} is not added to Kubo: hashing it: {e}", f.name))?;
        if hashed.cid != f.cid {
            return Err(differs(&hashed.cid));
        }
        // Unpinned, a block that came in with another CID would go at
        // Kubo's next garbage collection.
        let mode = if self.ipfs.filestore { AddMode::Reference } else { AddMode::Copy };
        let added = client
            .add_from_disk(open().await?, f.bytes, &path, self.max_links, mode, wait)
            .await
            .map_err(|e| format!("{} is not added to Kubo: {e}", f.name))?;
        if added.cid != f.cid {
            return Err(differs(&added.cid));
        }
        self.ipfs
            .pinner
            .pin(f.cid, requester)
            .await
            .map_err(|e| format!("{} is in Kubo but not pinned: {e}", f.name))?;
        Ok(())
    }
}

/// Checks a `[registry]` gateway's base URL: HTTPS, or plain HTTP to this
/// machine's loopback, with no user, query or fragment, which a log line
/// could leak. Returns it without a trailing slash.
pub fn check_gateway(url: &str) -> Result<String, String> {
    let base = url.trim_end_matches('/');
    if !ai_models::url_allowed(&format!("{base}/")) {
        return Err(format!("the gateway {url} is neither HTTPS nor plain HTTP to this machine's loopback"));
    }
    let rest = base.split_once("://").map_or("", |(_, r)| r);
    if rest.is_empty() || rest.contains(['@', '?', '#']) {
        return Err(format!("the gateway {url} must be a plain base URL, with no user, query or fragment"));
    }
    Ok(base.to_string())
}

/// Checks a `[registry]` peer: a multiaddr that names the peer's ID, so
/// Kubo knows whom it dials.
pub fn check_peer(addr: &str) -> Result<(), String> {
    if !addr.starts_with('/') || !addr.contains("/p2p/") || addr.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("the peer {addr:?} is not a multiaddr ending in /p2p/<peer ID>"));
    }
    Ok(())
}

/// The folder in the data folder that holds registry models' files, one
/// folder per model, apart from the catalog's `models/`.
pub fn files_dir(data: &Path) -> PathBuf {
    data.join("registry")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateways_and_peers_are_checked() {
        assert_eq!(check_gateway("https://ipfs.io/").unwrap(), "https://ipfs.io");
        assert_eq!(check_gateway("http://127.0.0.1:8080").unwrap(), "http://127.0.0.1:8080");
        // A user and password in the URL would reach the logs.
        let with_user = "https://user:pw@ipfs.io"; // scrub-check: allow(email): a URL with credentials, which the check refuses
        for bad in ["http://ipfs.io", with_user, "https://ipfs.io/?token=x", "ftp://x", "https://"] {
            assert!(check_gateway(bad).is_err(), "{bad}");
        }
        assert!(check_peer("/ip4/203.0.113.7/tcp/4001/p2p/12D3KooWFake").is_ok());
        assert!(check_peer("/ip4/203.0.113.7/tcp/4001").is_err());
        assert!(check_peer("203.0.113.7:4001").is_err());
    }

    #[test]
    fn the_counter_adds_finished_files_once() {
        let c = Counter::new(10);
        let p = |file: &str, done, total| Progress { file: file.into(), done, total };
        assert_eq!(c.add(&p("a", 5, 20)), 15);
        assert_eq!(c.add(&p("a", 20, 20)), 30);
        assert_eq!(c.add(&p("a", 20, 20)), 30);
        assert_eq!(c.add(&p("b", 1, 4)), 31);
    }
}
