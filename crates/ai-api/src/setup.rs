//! What the page sets beside the offers: the countries this computer runs
//! in, and how it takes part in the 6529 AI network. Each choice is kept in
//! a file in the data folder, `territory.json` and `network.json`, which
//! wins over the config at the next start, as `offers.json` does for the
//! offers. The service never writes the config.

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
/// The page's network choice, such as `{"use": true, "serve": false}`.
pub const NETWORK_FILE: &str = "network.json";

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
    /// How the network connects: `tor`, `direct` or `both`, as `transport`
    /// in `[network]` sets it or the mode's default.
    pub transport: String,
    /// Why the network last failed to start from the page, until it
    /// starts again.
    pub failed: Option<String>,
}

/// Starts, stops or changes the network while the service runs. The
/// service implements it, and `POST /ai/v1/network` calls it.
pub trait NetworkSwitch: Send + Sync {
    /// The choice in force.
    fn choice(&self) -> NetworkChoiceView;
    /// Keeps `choice` for the next start and acts on it now: the network
    /// stops, and starts again as chosen. An error says why, and leaves the
    /// network as it was.
    fn set(&self, choice: NetworkChoice) -> SwitchFuture<'_>;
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

/// The network choice the page made, or None when the config decides.
pub fn load_network(data: &Path) -> Result<Option<NetworkChoice>, String> {
    Ok(load::<NetworkChoice>(data, NETWORK_FILE)?.map(NetworkChoice::normalized))
}

/// Keeps the network choice for the next start.
pub fn save_network(data: &Path, choice: NetworkChoice) -> Result<(), String> {
    save(data, NETWORK_FILE, &choice.normalized())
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
/// check read them.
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
    Ok(json(StatusCode::OK, &TerritoryReply { territory: codes, registry: registry.is_some() }))
}

/// `POST /ai/v1/network`: keeps the choice and starts, stops or changes
/// the network to match, then answers as `GET /ai/v1/network` does.
pub(crate) async fn set_network(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let choice: NetworkChoice = body(req, "network choice").await?;
    let switch = ctx.state.network_switch().ok_or_else(|| {
        error(StatusCode::SERVICE_UNAVAILABLE, "offer_unavailable", "the service is still starting the network")
    })?;
    switch.set(choice.normalized()).await.map_err(|e| error(StatusCode::CONFLICT, "network_failed", e))?;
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
        save_network(&d, NetworkChoice { use_network: false, serve: true }).unwrap();
        let text = std::fs::read_to_string(d.join(NETWORK_FILE)).unwrap();
        assert_eq!(text, "{\n  \"use\": true,\n  \"serve\": true\n}\n", "serving uses the network too");
        assert_eq!(load_network(&d).unwrap(), Some(NetworkChoice { use_network: true, serve: true }));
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
        assert!(save_network(&d.join("missing"), NetworkChoice::default()).unwrap_err().contains("nothing changed"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
