//! The IPFS offer as the page sees it: what Kubo keeps and shares, by
//! model, the storage limit and whether Kubo announces, taking a model out
//! of IPFS, and the pin and proof routes.
//!
//! What the page sets is kept in `ipfs.json` in the data folder, and wins
//! over `[offers.ipfs]` in the config, as `offers.json` does for the
//! offers' switches. The service reads it each time IPFS starts. A new
//! storage limit holds at once; turning announcing on or off starts Kubo
//! again with its new config.

// Handlers return a response either way; see routes.rs.
#![allow(clippy::result_large_err)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use ai_storage::{AnswerError, Challenge, PinError, PinList, PinRecord, WalkError};
use ai_types::{Offer, OfferState};
use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use serde::{Deserialize, Serialize};

use crate::offers::IpfsOffer;
use crate::replies::PinsReply;
use crate::reply::{bad_request, error, json, not_found, Body, Reply};
use crate::routes::{read_body, Ctx};

/// The page's IPFS settings, in the data folder.
pub const IPFS_FILE: &str = "ipfs.json";

/// The most a storage limit may be, in GB: far more than any disk.
const MAX_STORAGE_GB: f64 = 1_000_000.0;

/// How long a removal waits for Kubo's garbage collection.
const GC_WAIT: Duration = Duration::from_secs(600);

/// How long the page's view waits for each answer from Kubo.
const VIEW_WAIT: Duration = Duration::from_secs(3);

/// What the page set for the IPFS offer. A setting left out follows the
/// config.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IpfsChoice {
    /// The storage limit in GB, over `storage_gb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_gb: Option<f64>,
    /// Whether Kubo announces the pins, over `announce`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub announce: Option<bool>,
    /// The registry models the person took out of IPFS.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub unshared: BTreeSet<String>,
}

/// Reads `ipfs.json` in `data`: the default when there is none. A file
/// that can't be read is an error that names it.
pub fn load_choice(data: &Path) -> Result<IpfsChoice, String> {
    let path = data.join(IPFS_FILE);
    let choice: IpfsChoice = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{} can't be read: {e}", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(IpfsChoice::default()),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    if let Some(gb) = choice.storage_gb {
        check_storage_gb(gb).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(choice)
}

/// Writes `ipfs.json` whole, then renames it over the old one, so a crash
/// leaves the old file or the new one.
pub fn save_choice(data: &Path, choice: &IpfsChoice) -> Result<(), String> {
    let path = data.join(IPFS_FILE);
    let mut text = serde_json::to_string_pretty(choice).map_err(|e| e.to_string())?;
    text.push('\n');
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, &path))
        .map_err(|e| format!("cannot save the IPFS settings in {}: {e}; nothing changed", path.display()))
}

/// A storage limit in GB, as the config and the page give it.
pub fn check_storage_gb(gb: f64) -> Result<(), String> {
    if gb.is_finite() && gb > 0.0 && gb <= MAX_STORAGE_GB {
        Ok(())
    } else {
        Err(format!("the storage limit must be above 0 and at most {MAX_STORAGE_GB} GB, not {gb}"))
    }
}

/// GB as the config counts them, 10^9 bytes each, in bytes.
pub fn storage_bytes(gb: f64) -> u64 {
    (gb * 1e9) as u64
}

/// The config's IPFS settings, which the page's choice overrides. The
/// service gives them at start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IpfsDefaults {
    pub storage_gb: f64,
    pub announce: bool,
    /// The port peers connect to Kubo on.
    pub swarm_port: u16,
}

impl Default for IpfsDefaults {
    fn default() -> Self {
        IpfsDefaults { storage_gb: 10.0, announce: false, swarm_port: 4001 }
    }
}

/// `GET /ai/v1/ipfs`: the IPFS offer as the page shows it.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct IpfsView {
    /// The IPFS offer's state.
    #[serde(flatten)]
    pub state: OfferState,
    /// The storage limit in GB, and whether Kubo announces the pins: the
    /// page's settings, else the config's.
    pub storage_gb: f64,
    pub announce: bool,
    /// The page saved settings, which win over the config's.
    pub from_page: bool,
    pub limit_bytes: u64,
    /// What the pins hold, each CID once, and what is left under the limit.
    pub stored_bytes: u64,
    pub free_bytes: u64,
    /// The port Kubo takes connections on, TCP and UDP, on every address.
    pub port: u16,
    /// Kubo as it answers now; null while IPFS is off, or Kubo doesn't
    /// answer within 3 seconds.
    pub kubo: Option<KuboView>,
    /// The registry models in IPFS, taken out of it, or kept out with a
    /// reason.
    pub models: Vec<IpfsModel>,
    /// Every other pin: CIDs pinned by hand, and checkpoints.
    pub other: Vec<PinRecord>,
}

/// Kubo while it runs.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct KuboView {
    pub version: String,
    pub peer_id: String,
    /// Peers connected now.
    pub peers: usize,
    /// The addresses Kubo gives other peers, each ending in its peer ID.
    pub addresses: Vec<String>,
    /// Blocks handed to peers that asked, and their bytes, since Kubo
    /// started.
    pub blocks_sent: u64,
    pub bytes_sent: u64,
    /// Bytes of blocks that came from peers since Kubo started.
    pub bytes_received: u64,
    /// Every byte out and in over libp2p since Kubo started, the DHT's
    /// included.
    pub total_out: u64,
    pub total_in: u64,
}

/// One registry model's place in IPFS.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct IpfsModel {
    pub name: String,
    /// Its files pinned now, and their bytes.
    pub files: usize,
    pub bytes: u64,
    /// When its first pin was taken, in seconds since 1970; 0 with none.
    pub since_unix: u64,
    /// False once the person took it out of IPFS.
    pub shared: bool,
    /// Its files are being added to Kubo now.
    pub adding: bool,
    /// Why it isn't in IPFS, or isn't wholly.
    pub note: Option<String>,
}

/// `POST /ai/v1/ipfs/settings`.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct IpfsSettingsBody {
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    storage_gb: Option<f64>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    announce: Option<bool>,
}

/// `POST /ai/v1/ipfs/models/{name}`.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub(crate) struct ShareBody {
    shared: bool,
}

/// `POST /ai/v1/ipfs/pins`.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PinBody {
    cid: String,
    /// Whoever the pin is for, in the caller's own words; "owner" when left
    /// out.
    #[serde(default = "owner")]
    #[cfg_attr(test, ts(optional = nullable))]
    requested_by: String,
}

/// `POST /ai/v1/ipfs/unpin`.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UnpinBody {
    cid: String,
    requested_by: String,
}

fn owner() -> String {
    "owner".into()
}

/// Every path under `/ai/v1/ipfs`; `rest` is what follows it.
pub(crate) async fn route(req: Request<Incoming>, ctx: &Ctx, rest: &str) -> Reply {
    let method = req.method().clone();
    match (&method, rest) {
        (&Method::GET, "") => Ok(json(StatusCode::OK, &view(ctx).await)),
        (&Method::POST, "/settings") => settings(req, ctx).await,
        (&Method::GET, "/pins") => pins(ctx),
        (&Method::POST, "/pins") => pin(req, ctx).await,
        (&Method::POST, "/unpin") => unpin(req, ctx).await,
        (&Method::POST, "/prove") => prove(req, ctx).await,
        (&Method::POST, p) if p.starts_with("/models/") => {
            let name = p["/models/".len()..].to_string();
            share(req, ctx, &name).await
        }
        _ => Err(not_found()),
    }
}

async fn body<T: serde::de::DeserializeOwned>(req: Request<Incoming>, what: &str) -> Result<T, Response<Body>> {
    let bytes = read_body(req, 1 << 20).await?;
    let bytes = if bytes.iter().all(u8::is_ascii_whitespace) { &b"{}"[..] } else { &bytes[..] };
    serde_json::from_slice(bytes).map_err(|e| bad_request(format!("bad {what}: {e}")))
}

fn data_dir(ctx: &Ctx) -> Result<&Path, Response<Body>> {
    ctx.state
        .data_dir
        .as_deref()
        .ok_or_else(|| error(StatusCode::SERVICE_UNAVAILABLE, "no_data_folder", "this service keeps no data folder"))
}

/// The answer when Kubo isn't running: why, in the offer's state's words.
fn unavailable(ctx: &Ctx) -> Response<Body> {
    let msg = match ctx.state.offers.state(Offer::Ipfs) {
        OfferState::Off => {
            "IPFS is off; turn it on in the page's Provider screen, or with POST /ai/v1/offers/ipfs".to_string()
        }
        OfferState::Starting { .. } => "IPFS is still starting".to_string(),
        OfferState::Stopping { .. } => "IPFS is stopping".to_string(),
        OfferState::Failed { reason } => format!("IPFS failed: {reason}"),
        OfferState::Running { .. } => "IPFS is not ready".to_string(),
    };
    error(StatusCode::SERVICE_UNAVAILABLE, "offer_unavailable", msg)
}

fn running(ctx: &Ctx) -> Result<Arc<IpfsOffer>, Response<Body>> {
    ctx.state.offers.ipfs().ok_or_else(|| unavailable(ctx))
}

/// What `GET /ai/v1/ipfs` answers. While IPFS is off the pins come from
/// the list on disk, which the next start reads.
pub(crate) async fn view(ctx: &Ctx) -> IpfsView {
    let defaults = ctx.state.offers.ipfs_defaults();
    let choice = ctx.state.data_dir.as_deref().and_then(|d| load_choice(d).ok()).unwrap_or_default();
    let storage_gb = choice.storage_gb.unwrap_or(defaults.storage_gb);
    let ipfs = ctx.state.offers.ipfs();
    let announce = match &ipfs {
        Some(i) => i.announce,
        None => choice.announce.unwrap_or(defaults.announce),
    };
    let from_page = choice.storage_gb.is_some() || choice.announce.is_some();
    let (list, limit) = match &ipfs {
        Some(i) => (i.pinner.list(), i.pinner.limit()),
        None => {
            let path = ctx.state.data_dir.as_deref().map(|d| d.join("db").join("pins.json"));
            (path.and_then(|p| PinList::load(&p).ok()).unwrap_or_default(), storage_bytes(storage_gb))
        }
    };
    let stored = list.stored_bytes();
    let free = match &ipfs {
        Some(i) => i.pinner.free_bytes(),
        None => limit.saturating_sub(stored),
    };
    let port = ipfs.as_ref().and_then(|i| i.peer.as_ref()).map_or(defaults.swarm_port, |p| p.port);
    let kubo = match &ipfs {
        Some(i) => kubo_view(i).await,
        None => None,
    };
    let registry = ctx.state.offers.registry();
    let unshared = registry.as_ref().map(|r| r.unshared()).unwrap_or_else(|| choice.unshared.clone());
    let notes = registry.as_ref().map(|r| r.sharing_notes()).unwrap_or_default();
    let adding = registry.as_ref().map(|r| r.adding()).unwrap_or_default();
    let mut models: BTreeMap<String, IpfsModel> = BTreeMap::new();
    let mut other = Vec::new();
    let mut seen = BTreeSet::new();
    for p in list.records() {
        let Some(name) = p.requested_by.strip_prefix("model ") else {
            other.push(p.clone());
            continue;
        };
        let m = models.entry(name.to_string()).or_insert_with(|| empty_model(name));
        if seen.insert((name.to_string(), p.cid)) {
            m.files += 1;
            m.bytes += p.bytes;
        }
        m.since_unix = if m.since_unix == 0 { p.since_unix } else { m.since_unix.min(p.since_unix) };
    }
    for name in unshared.iter().chain(notes.keys()).chain(adding.iter()) {
        models.entry(name.clone()).or_insert_with(|| empty_model(name));
    }
    for (name, m) in models.iter_mut() {
        m.shared = !unshared.contains(name);
        m.adding = registry.as_ref().is_some_and(|r| r.is_adding(name));
        m.note = if m.shared { notes.get(name).cloned() } else { None };
    }
    IpfsView {
        state: ctx.state.offers.state(Offer::Ipfs),
        storage_gb,
        announce,
        from_page,
        limit_bytes: limit,
        stored_bytes: stored,
        free_bytes: free,
        port,
        kubo,
        models: models.into_values().collect(),
        other,
    }
}

fn empty_model(name: &str) -> IpfsModel {
    IpfsModel { name: name.to_string(), files: 0, bytes: 0, since_unix: 0, shared: true, adding: false, note: None }
}

/// Kubo's own answers, each within [`VIEW_WAIT`]; None when it doesn't
/// answer.
async fn kubo_view(ipfs: &IpfsOffer) -> Option<KuboView> {
    let c = ipfs.client.clone().with_timeout(VIEW_WAIT);
    let (version, peer_id, peers, addresses, traffic) =
        tokio::join!(c.version(), c.peer_id(), c.peer_count(), c.addresses(), c.traffic());
    let traffic = traffic.unwrap_or_default();
    Some(KuboView {
        version: version.ok()?,
        peer_id: peer_id.ok()?,
        peers: peers.unwrap_or(0),
        addresses: addresses.unwrap_or_default(),
        blocks_sent: traffic.blocks_sent,
        bytes_sent: traffic.block_bytes_sent,
        bytes_received: traffic.block_bytes_received,
        total_out: traffic.total_out,
        total_in: traffic.total_in,
    })
}

/// Has Kubo drop the blocks no pin holds, so it no longer hands them out.
async fn collect_garbage(ctx: &Ctx, ipfs: &IpfsOffer) -> Result<(), Response<Body>> {
    let done = match ctx.state.offers.registry() {
        // The registry puts it off while a fetch or an add runs.
        Some(r) => r.collect_garbage(ipfs).await.map(|_| ()),
        None => match ipfs.client.repo_gc(GC_WAIT).await {
            Ok(n) => {
                log::info!("Kubo removed {n} blocks that no pin holds");
                Ok(())
            }
            Err(e) => Err(format!("Kubo's garbage collection failed: {e}; Kubo still holds those blocks")),
        },
    };
    done.map_err(|e| {
        error(StatusCode::BAD_GATEWAY, "ipfs_error", format!("the pins are gone, but {e}; press Remove again"))
    })
}

/// `POST /ai/v1/ipfs/settings`: keeps the storage limit and announcing in
/// ipfs.json. The limit holds at once. A change to announcing starts Kubo
/// again, when it runs.
async fn settings(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let b: IpfsSettingsBody = body(req, "IPFS settings").await?;
    let data = data_dir(ctx)?;
    if let Some(gb) = b.storage_gb {
        check_storage_gb(gb).map_err(bad_request)?;
    }
    let mut choice = load_choice(data).map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", e))?;
    let ipfs = ctx.state.offers.ipfs();
    if let Some(gb) = b.storage_gb {
        let bytes = storage_bytes(gb);
        match &ipfs {
            Some(i) => {
                i.pinner.set_limit(bytes).map_err(|e| error(StatusCode::CONFLICT, "below_stored", e.to_string()))?
            }
            None => {
                let held = PinList::load(&data.join("db").join("pins.json")).map(|l| l.stored_bytes()).unwrap_or(0);
                if bytes < held {
                    let e = PinError::BelowStored { limit: bytes, held };
                    return Err(error(StatusCode::CONFLICT, "below_stored", e.to_string()));
                }
            }
        }
        choice.storage_gb = Some(gb);
    }
    if let Some(on) = b.announce {
        choice.announce = Some(on);
    }
    save_choice(data, &choice).map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, "not_saved", e))?;
    log::info!(
        "the IPFS settings are a storage limit of {} GB, and {}, as the owner set them; kept in {IPFS_FILE}",
        choice.storage_gb.map_or_else(|| "the config's".into(), |g| g.to_string()),
        match choice.announce {
            Some(true) => "announcing the pins",
            Some(false) => "announcing nothing",
            None => "announcing as the config says",
        }
    );
    let announcing = choice.announce.unwrap_or(ctx.state.offers.ipfs_defaults().announce);
    if ipfs.as_ref().is_some_and(|i| i.announce != announcing) {
        // Kubo reads whether it announces from its config at start.
        if let Some(switch) = ctx.state.offers.switch() {
            switch
                .set(Offer::Ipfs, false)
                .await
                .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", e))?;
            switch
                .set(Offer::Ipfs, true)
                .await
                .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", e))?;
        }
    }
    Ok(json(StatusCode::OK, &view(ctx).await))
}

/// `POST /ai/v1/ipfs/models/{name}` `{shared}`: takes a registry model out
/// of IPFS, or shares it again. Out, its pins go and Kubo collects
/// garbage, so this computer no longer holds its blocks to hand out; its
/// files stay on disk and the model is still served here. Shared again,
/// its files go back into Kubo when they are on disk.
async fn share(req: Request<Incoming>, ctx: &Ctx, name: &str) -> Reply {
    let b: ShareBody = body(req, "share request").await?;
    let data = data_dir(ctx)?;
    let registry = ctx
        .state
        .offers
        .registry()
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "not_found", "this service has no model registry"))?;
    let ipfs = ctx.state.offers.ipfs();
    let index =
        registry.index(ipfs.as_deref()).await.map_err(|e| error(StatusCode::BAD_GATEWAY, "registry_unavailable", e))?;
    if index.get(name).is_none() {
        return Err(error(StatusCode::NOT_FOUND, "not_found", format!("the registry has no model named {name}")));
    }
    if registry.is_adding(name) {
        return Err(error(
            StatusCode::CONFLICT,
            "busy",
            format!("the files of {name} are being added to Kubo now; try again once that ends"),
        ));
    }
    let mut choice = load_choice(data).map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", e))?;
    if b.shared {
        choice.unshared.remove(name);
    } else {
        choice.unshared.insert(name.to_string());
    }
    save_choice(data, &choice).map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, "not_saved", e))?;
    if b.shared {
        log::info!("{name}: shared over IPFS again, as the owner asked; kept in {IPFS_FILE}");
        registry.share(name, ipfs).await;
    } else {
        log::info!("{name}: taken out of IPFS, as the owner asked; kept in {IPFS_FILE}");
        registry.unshare(name, ipfs.as_deref()).await;
        if let Some(ipfs) = &ipfs {
            collect_garbage(ctx, ipfs).await?;
        }
    }
    Ok(json(StatusCode::OK, &view(ctx).await))
}

fn pin_error(e: PinError) -> Response<Body> {
    match e {
        PinError::OverLimit { .. } => error(StatusCode::INSUFFICIENT_STORAGE, "over_storage_limit", e.to_string()),
        PinError::Busy(_) => error(StatusCode::CONFLICT, "busy", e.to_string()),
        PinError::Unsupported(_) => bad_request(e.to_string()),
        PinError::Rpc(_) => error(StatusCode::BAD_GATEWAY, "ipfs_error", e.to_string()),
        PinError::Save(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", e.to_string()),
        PinError::BelowStored { .. } => error(StatusCode::CONFLICT, "below_stored", e.to_string()),
    }
}

/// `POST /ai/v1/ipfs/pins`.
async fn pin(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let ipfs = running(ctx)?;
    let b: PinBody = body(req, "pin request").await?;
    let cid = cid::Cid::from_str(b.cid.trim()).map_err(|e| bad_request(format!("{} is not a CID: {e}", b.cid)))?;
    if b.requested_by.is_empty() || b.requested_by.len() > 256 {
        return Err(bad_request("requestedBy must be 1 to 256 characters"));
    }
    let record = ipfs.pinner.pin(cid, &b.requested_by).await.map_err(pin_error)?;
    log::info!("pinned {} for {} ({} bytes)", record.cid, record.requested_by, record.bytes);
    Ok(json(StatusCode::CREATED, &record))
}

/// `GET /ai/v1/ipfs/pins`.
fn pins(ctx: &Ctx) -> Reply {
    let ipfs = running(ctx)?;
    let list = ipfs.pinner.list();
    Ok(json(
        StatusCode::OK,
        &PinsReply {
            object: "list",
            data: list.records().to_vec(),
            stored_bytes: list.stored_bytes(),
            limit_bytes: ipfs.pinner.limit(),
            free_bytes: ipfs.pinner.free_bytes(),
        },
    ))
}

/// `POST /ai/v1/ipfs/unpin` `{cid, requestedBy}`: drops one pin, then has
/// Kubo collect garbage. A registry model's pins go through
/// `/ai/v1/ipfs/models/{name}`, which keeps them from coming back.
async fn unpin(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let ipfs = running(ctx)?;
    let b: UnpinBody = body(req, "unpin request").await?;
    let cid = cid::Cid::from_str(b.cid.trim()).map_err(|e| bad_request(format!("{} is not a CID: {e}", b.cid)))?;
    if let Some(name) = b.requested_by.strip_prefix("model ") {
        return Err(bad_request(format!(
            "{cid} is pinned for the registry model {name}; take the model out of IPFS with POST \
             /ai/v1/ipfs/models/{name} {{\"shared\": false}}, so its files don't come back"
        )));
    }
    match ipfs.pinner.unpin(&cid, &b.requested_by).await.map_err(pin_error)? {
        Some(_) => log::info!("unpinned {cid} for {}, as the owner asked", b.requested_by),
        None => {
            return Err(error(
                StatusCode::NOT_FOUND,
                "not_pinned",
                format!("{cid} is not pinned for {}", b.requested_by),
            ))
        }
    }
    collect_garbage(ctx, &ipfs).await?;
    Ok(json(StatusCode::OK, &view(ctx).await))
}

/// `POST /ai/v1/ipfs/prove`: answers a verifier's challenge from this
/// node's own store, never the network, so a lost block shows as an error.
async fn prove(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let ipfs = running(ctx)?;
    let challenge: Challenge = body(req, "challenge").await?;
    if !ipfs.pinner.list().holds(&challenge.root) {
        return Err(error(StatusCode::NOT_FOUND, "not_pinned", format!("{} is not pinned here", challenge.root)));
    }
    let local = ai_storage::KuboBlocks::offline(ipfs.client.clone());
    let answer = ai_storage::answer(&challenge, &local).await.map_err(|e| match e {
        AnswerError::Missing(_) | AnswerError::Walk(WalkError::Missing(_)) => {
            error(StatusCode::CONFLICT, "not_held", e.to_string())
        }
        AnswerError::Corrupt(_) => error(StatusCode::CONFLICT, "corrupt", e.to_string()),
        _ => error(StatusCode::BAD_GATEWAY, "ipfs_error", e.to_string()),
    })?;
    Ok(json(StatusCode::OK, &answer))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("ai-api-ipfs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_choice_is_kept_and_read_back() {
        let data = temp_dir("choice");
        assert_eq!(load_choice(&data).unwrap(), IpfsChoice::default(), "no file is no choice");
        let choice = IpfsChoice {
            storage_gb: Some(25.0),
            announce: Some(true),
            unshared: ["gemma-4-26b".to_string()].into_iter().collect(),
        };
        save_choice(&data, &choice).unwrap();
        let text = std::fs::read_to_string(data.join(IPFS_FILE)).unwrap();
        assert_eq!(
            text,
            "{\n  \"storageGb\": 25.0,\n  \"announce\": true,\n  \"unshared\": [\n    \"gemma-4-26b\"\n  ]\n}\n"
        );
        assert_eq!(load_choice(&data).unwrap(), choice);
        // Left out, a setting follows the config.
        save_choice(&data, &IpfsChoice { announce: Some(false), ..IpfsChoice::default() }).unwrap();
        assert_eq!(std::fs::read_to_string(data.join(IPFS_FILE)).unwrap(), "{\n  \"announce\": false\n}\n");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn a_bad_file_or_limit_is_named() {
        let data = temp_dir("bad");
        std::fs::write(data.join(IPFS_FILE), "{\"storageGb\": -1}").unwrap();
        let e = load_choice(&data).unwrap_err();
        assert!(e.contains(IPFS_FILE) && e.contains("above 0"), "{e}");
        std::fs::write(data.join(IPFS_FILE), "{\"share\": true}").unwrap();
        assert!(load_choice(&data).unwrap_err().contains("unknown field"));
        for bad in [0.0, -2.0, f64::NAN, f64::INFINITY, 2e6] {
            assert!(check_storage_gb(bad).is_err(), "{bad}");
        }
        check_storage_gb(0.5).unwrap();
        assert_eq!(storage_bytes(10.0), 10_000_000_000);
        assert!(save_choice(&data.join("missing"), &IpfsChoice::default()).unwrap_err().contains("nothing changed"));
        let _ = std::fs::remove_dir_all(&data);
    }
}
