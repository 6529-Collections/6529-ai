//! What the page sets beside the offers: the countries this computer runs
//! in, and how it takes part in the 6529 AI network: whether it uses the
//! network and serves on it, the transport, the models it offers, whom it
//! serves, and the providers it uses. Each choice is kept in a file in the
//! data folder, `territory.json` and `network.json`, which wins over the
//! config at the next start, as `offers.json` does for the offers. The
//! service never writes the config.

// Handlers return a response either way; see routes.rs.
#![allow(clippy::result_large_err)]

use std::path::Path;

use hyper::body::Incoming;
use hyper::{Request, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::offers::SwitchFuture;
use crate::replies::{NetworkReply, TerritoryReply};
use crate::reply::{bad_request, error, json, Reply};
use crate::routes::{read_body, Ctx};

/// The page's territory, such as `["DE"]`, in the data folder.
pub const TERRITORY_FILE: &str = "territory.json";
/// The page's network choice, such as `{"use": true, "serve": false}`, and
/// what it changed of the config's `[network]`.
pub const NETWORK_FILE: &str = "network.json";
/// The most providers the page adds, and the most accounts or models a
/// setting lists.
pub const MAX_PAGE_PROVIDERS: usize = 64;
pub const MAX_LISTED: usize = 64;

/// How this computer takes part in the 6529 AI network.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct NetworkChoice {
    /// Send requests for models this computer doesn't serve to providers
    /// on the network.
    #[serde(rename = "use")]
    pub use_network: bool,
    /// Offer the models served here, and the offers beside inference that
    /// run here, to others on the network. Serving uses the network too.
    pub serve: bool,
}

impl NetworkChoice {
    /// Serving needs the network, so a choice to serve uses it too.
    pub fn normalized(self) -> NetworkChoice {
        NetworkChoice { use_network: self.use_network || self.serve, serve: self.serve }
    }
}

/// Whom this computer serves on the network.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Whom {
    /// Serve only requesters that prove their account.
    pub require_account: bool,
    /// Serve only these accounts, wallet addresses. A list sets
    /// `requireAccount` too.
    #[serde(default)]
    pub allow_accounts: Vec<String>,
}

/// A provider to use, as the page adds one: `POST /ai/v1/network/providers`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderBody {
    /// 1 to 3 multiaddrs: an onion address, or direct ones, each of which
    /// may end in `/p2p/<peer ID>`.
    pub contact: Vec<String>,
    /// The wallet address its documents must carry, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub account: Option<String>,
}

/// What the page set for the network, as `network.json` keeps it: how this
/// computer takes part, and what the page changed of the config's
/// `[network]`. A field left out leaves the config's value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NetworkFile {
    #[serde(rename = "use")]
    pub use_network: bool,
    pub serve: bool,
    /// `tor`, `direct` or `both`, over `transport` in `[network]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    /// The models to offer while serving, over `offer` in `[network]`;
    /// `["*"]` offers every model served here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<Vec<String>>,
    /// Whom to serve, over `require_account` and `allow_accounts`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whom: Option<Whom>,
    /// The providers the page added.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<ProviderBody>,
    /// The keys of the providers from the config or the chain that the
    /// page removed on this computer, as `ai_net::sources::entry_key`
    /// makes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
}

impl NetworkFile {
    /// Whether it uses the network and serves on it.
    pub fn choice(&self) -> NetworkChoice {
        NetworkChoice { use_network: self.use_network, serve: self.serve }.normalized()
    }

    /// The same file with `choice` in place of its own.
    pub fn with_choice(&self, choice: NetworkChoice) -> NetworkFile {
        let c = choice.normalized();
        NetworkFile { use_network: c.use_network, serve: c.serve, ..self.clone() }
    }
}

/// `POST /ai/v1/network/settings`: each field given replaces the one in
/// force, and a field left out keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NetworkSettings {
    /// `tor`, `direct` or `both`.
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub transport: Option<String>,
    /// The models to offer while serving, each by its name here; `["*"]`
    /// offers every model served here.
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub offer: Option<Vec<String>>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub whom: Option<Whom>,
}

/// `POST /ai/v1/network/providers/remove`.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub(crate) struct RemoveProviderBody {
    /// The provider's `key`, as `GET /ai/v1/network` lists it.
    key: String,
}

/// A provider from one of the sources, as the page lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SourcedProvider {
    /// What the page names it by to remove it, or to put it back.
    pub key: String,
    pub source: ai_net::Source,
    pub contact: Vec<String>,
    pub account: Option<String>,
}

/// The network choice in force, as `GET /ai/v1/network` shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct NetworkChoiceView {
    #[serde(rename = "use")]
    pub use_network: bool,
    pub serve: bool,
    /// True when the page made the choice, kept in network.json; false
    /// when the config's `[network]` decides.
    pub from_page: bool,
    /// The network's name, `name` in `[network]`.
    pub name: String,
    /// How many providers `providers` in `[network]` lists.
    pub providers: usize,
    /// How many providers the page added.
    pub added: usize,
    /// How the network connects: `tor`, `direct` or `both`, as the page,
    /// else `transport` in `[network]`, sets it, or the mode's default.
    pub transport: String,
    pub transport_from_page: bool,
    /// On `tor`: whether it dials a provider's direct addresses when the
    /// provider gives no onion address, `allow_direct` in `[network]`.
    pub allow_direct: bool,
    /// The models it offers while serving, by name; null offers every
    /// model served here.
    pub offer: Option<Vec<String>>,
    pub offer_from_page: bool,
    /// The models served here now, which it can offer.
    pub models: Vec<String>,
    /// Whom it serves while serving.
    pub whom: Whom,
    pub whom_from_page: bool,
    /// The providers list, from every source, while the network runs or
    /// not: GET /ai/v1/network's `status.listed` adds each one's state.
    pub list: Vec<SourcedProvider>,
    /// The providers from the config or the chain that the page removed.
    pub removed: Vec<SourcedProvider>,
    /// Why the network last failed to start from the page, until it
    /// starts again.
    pub failed: Option<String>,
}

/// Starts, stops or changes the network while the service runs. The
/// service implements it, and `POST /ai/v1/network` and the routes under
/// it call it.
pub trait NetworkSwitch: Send + Sync {
    /// The choice in force.
    fn choice(&self) -> NetworkChoiceView;
    /// Keeps `choice` for the next start and acts on it now: the network
    /// stops, and starts again as chosen. An error says why, and leaves the
    /// network as it was.
    fn set(&self, choice: NetworkChoice) -> SwitchFuture<'_>;
    /// Keeps the settings given and acts on them as `set` does, with a
    /// restart while the network runs.
    fn settings(&self, settings: NetworkSettings) -> SwitchFuture<'_>;
    /// Adds a provider to use, or puts back one the page removed, at once
    /// and with no restart.
    ///
    /// # Errors
    ///
    /// A contact or account that can't be used, said in words the page
    /// shows. Nothing changes.
    fn add_provider(&self, provider: ProviderBody) -> Result<(), String>;
    /// Removes the provider of `key`, at once and with no restart: one the
    /// page added goes, and one from the config or the chain is left out
    /// on this computer.
    ///
    /// # Errors
    ///
    /// No provider has that key.
    fn remove_provider(&self, key: &str) -> Result<(), String>;
}

/// Reads one choice file: None when there is none. A file that can't be
/// read or parsed is an error, which names the file.
fn load<T: DeserializeOwned>(data: &Path, file: &str) -> Result<Option<T>, String> {
    let path = data.join(file);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).map(Some).map_err(|e| format!("{} can't be read: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// Writes one choice file whole, then renames it over the old one, so a
/// crash leaves the old file or the new one.
fn save<T: Serialize>(data: &Path, file: &str, value: &T) -> Result<(), String> {
    let path = data.join(file);
    let mut text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    text.push('\n');
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, &path))
        .map_err(|e| format!("cannot save the choice in {}: {e}; nothing changed", path.display()))
}

/// The territory the page set, each code checked and in capitals, or None
/// when the page set none.
pub fn load_territory(data: &Path) -> Result<Option<Vec<String>>, String> {
    let Some(codes) = load::<Vec<String>>(data, TERRITORY_FILE)? else { return Ok(None) };
    check_territory(&codes).map(Some).map_err(|e| format!("{TERRITORY_FILE}: {e}"))
}

/// Each code checked, in capitals, sorted, each once.
pub fn check_territory(codes: &[String]) -> Result<Vec<String>, String> {
    let mut out = codes.iter().map(|c| ai_models::territory::check_country(c)).collect::<Result<Vec<_>, _>>()?;
    out.sort();
    out.dedup();
    Ok(out)
}

/// What the page set for the network, or None when the config decides.
pub fn load_network(data: &Path) -> Result<Option<NetworkFile>, String> {
    Ok(load::<NetworkFile>(data, NETWORK_FILE)?.map(|f| f.with_choice(f.choice())))
}

/// Keeps what the page set for the network for the next start.
pub fn save_network(data: &Path, file: &NetworkFile) -> Result<(), String> {
    save(data, NETWORK_FILE, &file.with_choice(file.choice()))
}

/// `POST /ai/v1/territory`.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub(crate) struct TerritoryBody {
    /// ISO 3166-1 alpha-2 codes, such as `["DE"]`. Empty states none.
    territory: Vec<String>,
}

async fn body<T: DeserializeOwned>(
    req: Request<Incoming>,
    what: &str,
) -> Result<T, hyper::Response<crate::reply::Body>> {
    let bytes = read_body(req, 1 << 16).await?;
    serde_json::from_slice(&bytes).map_err(|e| bad_request(format!("bad {what}: {e}")))
}

/// `POST /ai/v1/territory`: checks the codes, keeps them in territory.json
/// and gives them to the registry, whose next pin and the network's next
/// check read them. While the IPFS offer runs, a task of its own then does
/// what a Kubo start does: the pins of every model whose license now
/// excludes the territory from pinning go, and a model on disk that it no
/// longer excludes goes back into Kubo.
pub(crate) async fn set_territory(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let b: TerritoryBody = body(req, "territory").await?;
    if b.territory.len() > 64 {
        return Err(bad_request("a territory lists at most 64 countries"));
    }
    let codes = check_territory(&b.territory).map_err(bad_request)?;
    let data =
        ctx.state.data_dir.as_deref().ok_or_else(|| {
            error(StatusCode::SERVICE_UNAVAILABLE, "no_data_folder", "this service keeps no data folder")
        })?;
    save(data, TERRITORY_FILE, &codes).map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, "not_saved", e))?;
    let registry = ctx.state.offers.registry();
    if let Some(r) = &registry {
        r.set_territory(codes.clone());
    }
    log::info!(
        "the territory is {} from now on, as the owner set it; kept in {TERRITORY_FILE}",
        if codes.is_empty() { "unstated".to_string() } else { codes.join(", ") }
    );
    // In a task of its own: an unpin waits for Kubo's API, up to two
    // minutes when it doesn't answer, and the page shouldn't. The IPFS
    // offer's stop aborts it, as it does the pass of its own start, so it
    // never pins through a Kubo that came after it.
    if let (Some(r), Some(ipfs)) = (registry.clone(), ctx.state.offers.ipfs()) {
        let task = tokio::spawn({
            let ipfs = ipfs.clone();
            async move { r.share_models(ipfs, false).await }
        });
        ctx.state.offers.add_ipfs_task(&ipfs, task.abort_handle());
    }
    Ok(json(StatusCode::OK, &TerritoryReply { territory: codes, registry: registry.is_some() }))
}

fn switch(ctx: &Ctx) -> Result<std::sync::Arc<dyn NetworkSwitch>, hyper::Response<crate::reply::Body>> {
    ctx.state.network_switch().ok_or_else(|| {
        error(StatusCode::SERVICE_UNAVAILABLE, "offer_unavailable", "the service is still starting the network")
    })
}

/// `POST /ai/v1/network`: keeps the choice and starts, stops or changes
/// the network to match, then answers as `GET /ai/v1/network` does.
pub(crate) async fn set_network(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let choice: NetworkChoice = body(req, "network choice").await?;
    switch(ctx)?.set(choice.normalized()).await.map_err(|e| error(StatusCode::CONFLICT, "network_failed", e))?;
    Ok(json(StatusCode::OK, &network_reply(ctx)))
}

/// `POST /ai/v1/network/settings`: keeps the transport, the models offered
/// and whom it serves, and starts the network again with them while it
/// runs, then answers as `GET /ai/v1/network` does.
pub(crate) async fn set_network_settings(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let s: NetworkSettings = body(req, "network settings").await?;
    if s.offer.as_ref().is_some_and(|o| o.len() > MAX_LISTED)
        || s.whom.as_ref().is_some_and(|w| w.allow_accounts.len() > MAX_LISTED)
    {
        return Err(bad_request(format!("a setting lists at most {MAX_LISTED} models or accounts")));
    }
    switch(ctx)?.settings(s).await.map_err(|e| error(StatusCode::CONFLICT, "network_failed", e))?;
    Ok(json(StatusCode::OK, &network_reply(ctx)))
}

/// `POST /ai/v1/network/providers`: adds a provider to use, or puts back
/// one the page removed, with no restart.
pub(crate) async fn add_provider(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let p: ProviderBody = body(req, "provider").await?;
    switch(ctx)?.add_provider(p).map_err(bad_request)?;
    Ok(json(StatusCode::OK, &network_reply(ctx)))
}

/// `POST /ai/v1/network/providers/remove`: stops using a provider, with no
/// restart.
pub(crate) async fn remove_provider(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let b: RemoveProviderBody = body(req, "provider").await?;
    switch(ctx)?.remove_provider(&b.key).map_err(|e| error(StatusCode::NOT_FOUND, "not_found", e))?;
    Ok(json(StatusCode::OK, &network_reply(ctx)))
}

/// What `GET /ai/v1/network` answers.
pub(crate) fn network_reply(ctx: &Ctx) -> NetworkReply {
    let status = ctx.state.network().map(|n| n.status());
    NetworkReply { enabled: status.is_some(), status, choice: ctx.state.network_switch().map(|s| s.choice()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("ai-api-setup-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn choices_are_kept_and_read_back() {
        let d = temp_dir("kept");
        assert_eq!(load_territory(&d).unwrap(), None, "no file sets none");
        assert_eq!(load_network(&d).unwrap(), None);
        save(&d, TERRITORY_FILE, &check_territory(&["us".into(), "DE".into(), "de".into()]).unwrap()).unwrap();
        assert_eq!(load_territory(&d).unwrap(), Some(vec!["DE".to_string(), "US".to_string()]));
        save(&d, TERRITORY_FILE, &Vec::<String>::new()).unwrap();
        assert_eq!(load_territory(&d).unwrap(), Some(vec![]), "an empty list states none, over the config");
        save_network(&d, &NetworkFile { serve: true, ..NetworkFile::default() }).unwrap();
        let text = std::fs::read_to_string(d.join(NETWORK_FILE)).unwrap();
        assert_eq!(text, "{\n  \"use\": true,\n  \"serve\": true\n}\n", "serving uses the network too");
        let both = NetworkChoice { use_network: true, serve: true };
        assert_eq!(load_network(&d).unwrap().map(|f| f.choice()), Some(both));
        // What the page changed of the config is kept beside the choice.
        let set = NetworkFile {
            use_network: true,
            transport: Some("direct".into()),
            offer: Some(vec!["qwen3-4b".into()]),
            whom: Some(Whom { require_account: true, allow_accounts: vec![] }),
            providers: vec![ProviderBody { contact: vec!["/ip4/198.51.100.7/tcp/4529".into()], account: None }],
            removed: vec!["/ip4/198.51.100.8/tcp/4529".into()],
            ..NetworkFile::default()
        };
        save_network(&d, &set).unwrap();
        assert_eq!(load_network(&d).unwrap(), Some(set));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn broken_files_and_wrong_codes_are_refused_with_the_file_named() {
        let d = temp_dir("broken");
        std::fs::write(d.join(TERRITORY_FILE), "[\"UK\"]").unwrap();
        let e = load_territory(&d).unwrap_err();
        assert!(e.starts_with("territory.json: ") && e.contains("GB"), "{e}");
        std::fs::write(d.join(NETWORK_FILE), "{\"use\": tru").unwrap();
        assert!(load_network(&d).unwrap_err().contains("network.json"));
        std::fs::write(d.join(NETWORK_FILE), "{\"use\": true, \"serve\": false, \"extra\": 1}").unwrap();
        assert!(load_network(&d).is_err(), "an unknown field");
        assert!(check_territory(&["EU".into()]).unwrap_err().contains("member state"));
        // A folder that can't take the file changes nothing.
        assert!(save_network(&d.join("missing"), &NetworkFile::default()).unwrap_err().contains("nothing changed"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
