//! The management API's answers, as structs. The chat page's TypeScript
//! declarations, `crates/ai-web/static/api-types.d.ts`, are generated from
//! these and the types they hold, so a change to an answer shows up in the
//! page's type check.

use ai_egress::{ClientId, Record, RecordsHead};
use ai_engines::{EngineState, GpuFault};
use ai_guard::GuardStatus;
use ai_storage::PinRecord;
use ai_store::AppKey;
use ai_types::{Engine, MachineProfile, Modality, ModelBudget, Offer, OfferStatus, OfferSuggestion};
use serde::Serialize;

use crate::registry::{FetchStatus, TerritoryNote};
use crate::Mode;

/// A list, in the shape OpenAI's APIs use.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct List<T> {
    #[cfg_attr(test, ts(type = "\"list\""))]
    pub object: &'static str,
    pub data: Vec<T>,
}

impl<T> List<T> {
    pub fn new(data: Vec<T>) -> Self {
        List { object: "list", data }
    }
}

/// `GET /ai/v1/status`.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct StatusReply {
    pub version: &'static str,
    pub api: u32,
    pub mode: Mode,
    pub pid: u32,
    pub uptime_seconds: u64,
    pub engines: Vec<EngineReply>,
    /// The models that take requests now.
    pub models: Vec<String>,
    pub machine: MachineProfile,
    pub suggestions: Vec<OfferSuggestion>,
}

/// One served model's engine, in the status.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct EngineReply {
    pub model: String,
    pub modality: Modality,
    pub engine: Engine,
    #[cfg_attr(test, ts(type = "\"local\" | \"upstream\""))]
    pub owned_by: &'static str,
    pub state: EngineState,
    pub detail: Option<String>,
    /// The engine's loopback address, or the upstream's base URL.
    pub url: Option<String>,
    pub pid: Option<u32>,
    pub restarts: u32,
    /// Unix seconds when the state last changed.
    pub since: u64,
}

/// `GET /ai/v1/offers`. The three running pieces are null while their
/// offer doesn't run.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct OffersReply {
    pub machine: MachineProfile,
    /// How much memory this computer gives the models it serves, which
    /// the service checks before it starts one. Null when the probe read
    /// no memory, and nothing is checked then.
    pub model_budget: Option<ModelBudget>,
    pub suggestions: Vec<OfferSuggestion>,
    pub offers: Vec<OfferStatus>,
    pub ipfs: Option<IpfsReply>,
    pub host: Option<HostReply>,
    pub internet_access: Option<InternetAccessReply>,
    /// Null until the service has started the guard.
    pub guard: Option<GuardStatus>,
    /// The countries this computer runs in, which registry models'
    /// licenses are checked against. Null without `[registry]`.
    pub territory: Option<Vec<String>>,
    /// The Linux guest sessions boot here, and where it stands. Null where
    /// sessions need none, as with gVisor on Linux.
    pub guest: Option<crate::guest::GuestView>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct IpfsReply {
    /// Kubo's gateway, on loopback.
    pub gateway: String,
    pub announce: bool,
    pub limit_bytes: u64,
    pub free_bytes: u64,
    /// How many CIDs are pinned.
    pub pins: usize,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct HostReply {
    /// The VM and hosting offers that run.
    pub offers: Vec<Offer>,
    /// Where sessions reach the egress proxy.
    pub proxy: String,
    /// How many VM sessions run here.
    pub vm_sessions: usize,
    /// How many hosting sessions run here.
    pub hosting_sessions: usize,
    /// The GPUs the offers give sessions, when either gives any.
    #[cfg_attr(test, ts(optional = nullable))]
    pub gpu: Option<crate::gpus::GpuReply>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct InternetAccessReply {
    /// Where the egress proxy listens, and the address issued credentials
    /// name.
    pub listen: String,
    /// Where this machine's sessions reach it, when that is another
    /// address.
    pub sessions_listen: Option<String>,
    /// How many sessions may use it now: this machine's, and holders of
    /// issued credentials.
    pub clients: usize,
}

/// `POST /ai/v1/keys`: the key's record and the key itself, shown this once.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct CreatedKeyReply {
    #[serde(flatten)]
    pub info: AppKey,
    pub key: String,
}

/// `GET /ai/v1/ipfs/pins`.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PinsReply {
    #[cfg_attr(test, ts(type = "\"list\""))]
    pub object: &'static str,
    pub data: Vec<PinRecord>,
    pub stored_bytes: u64,
    pub limit_bytes: u64,
    pub free_bytes: u64,
}

/// `GET /ai/v1/egress/sessions/{id}`: the records' head and the last 50
/// records, oldest first.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct EgressRecordsReply {
    pub id: ClientId,
    /// Whether the session may still use the proxy.
    pub active: bool,
    pub head: RecordsHead,
    pub records: Vec<Record>,
}

/// `DELETE /ai/v1/egress/sessions/{id}`: the head of the closed records.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct EgressEndedReply {
    pub id: ClientId,
    pub active: bool,
    pub head: RecordsHead,
}

/// `GET /ai/v1/session`: whether this browser is signed in, the token it
/// sends back with every change, and whether the page shows the network.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SessionReply {
    /// A session, or the owner token, came with the request.
    pub authenticated: bool,
    /// The session's CSRF token for `X-CSRF-Token`; null without a session.
    pub csrf: Option<String>,
    /// Whether the page shows the 6529 AI network: the first run's choice,
    /// the Network and Other providers sections, and the account that
    /// serving needs. False when the config's `[network] show_in_page` is
    /// false. The network's routes answer either way.
    pub network: bool,
}

/// `POST /ai/v1/session/login`: the session a sign-in link opened, which
/// the page keeps in its own storage and sends in `Authorization: Session`.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SignInReply {
    /// The session's id: 64 hex digits.
    pub session: String,
    /// The session's CSRF token for `X-CSRF-Token`.
    pub csrf: String,
}

/// `POST /ai/v1/session/login-url`.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct LoginUrlReply {
    /// `http://127.0.0.1:<port>/login?token=...`, usable once, for 24 hours.
    pub url: String,
}

/// The authorization's EIP-712 domain.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct GrantDomainReply {
    pub name: &'static str,
    pub version: &'static str,
    /// `registryDomain("6529-ai")`, `0x` hex.
    pub salt: String,
}

/// The network an authorization names in its `networkId`: the one drafts
/// are for, and the only one where an authorization counts.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct GrantNetworkReply {
    /// `name` in the config's `[network]`.
    pub name: String,
    /// Its NETWORK_ID, `0x` hex.
    pub id: String,
}

/// One key of an authorization or a draft.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct AuthorizedKey {
    /// The Ed25519 public key, `0x` hex.
    pub pubkey: String,
    /// This computer's own key.
    pub local: bool,
}

/// A signed authorization, as the page shows it.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AuthorizationReply {
    pub account: String,
    /// The NETWORK_ID it names, `0x` hex; empty for one signed before
    /// authorizations named a network.
    pub network_id: String,
    /// Whether it names this computer's network. One that doesn't serves
    /// nowhere here, and the wallet must sign a new one for this network.
    pub for_this_network: bool,
    pub auth_version: u64,
    pub keys: Vec<AuthorizedKey>,
    pub grant_hash: String,
    /// Unix seconds.
    pub signed_at: u64,
    /// Whether the network carries it: this computer serves on the network,
    /// and its provider document carries the authorization, which lists
    /// this computer's key.
    pub published: bool,
}

/// `GET /ai/v1/network/receipts/{digest}`: a typed receipt this computer
/// keeps, as the chain takes it, and what checking its path found.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct HeldReceiptReply {
    /// The receipt's digest, `0x` hex.
    pub digest: String,
    /// Its canonical encoding, 435 bytes, and the serving key's signature,
    /// `0x` hex.
    pub ce: String,
    pub sig: String,
    /// The serving key that signed it, and the provider's peer ID.
    pub key: String,
    pub peer: String,
    /// Unix milliseconds when this computer took it.
    pub received: u64,
    /// `held`, `included`, `missing`, `conflict`, `refused` or `expired`.
    pub status: String,
    pub note: String,
    /// When its path was last checked, or 0.
    pub checked: u64,
    /// The hourly leaf the provider answered with, its CE and signature,
    /// when it gave one.
    pub leaf: Option<LeafView>,
    /// The serving key's ML-DSA-65 signature over the receipt, when it came
    /// with one: `null` for a receipt signed with Ed25519 alone.
    pub pq: Option<PqSigView>,
}

/// A held receipt's ML-DSA-65 signature.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PqSigView {
    /// `ml-dsa-65`.
    pub alg: String,
    /// The ML-DSA key's ID, `keccak256` of its public key, `0x` hex.
    pub key: String,
    /// Standard base64.
    pub sig: String,
}

/// An hourly leaf a serving key signed.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LeafView {
    pub ce: String,
    pub sig: String,
}

impl HeldReceiptReply {
    pub fn of(h: &ai_receipts::held::HeldReceipt) -> HeldReceiptReply {
        let w = h.receipt.wire();
        HeldReceiptReply {
            digest: ai_net::signed::hex32(&h.digest),
            ce: w.ce,
            sig: w.sig,
            key: ai_net::signed::hex32(&h.key),
            peer: h.peer.clone(),
            received: h.received_ms,
            status: h.status.as_str().into(),
            note: h.note.clone(),
            checked: h.checked_ms,
            leaf: h.leaf.as_ref().map(|l| {
                let w = l.wire();
                LeafView { ce: w.ce, sig: w.sig }
            }),
            pq: h.pq.as_ref().map(|p| PqSigView {
                alg: ai_receipts::pq::ALGORITHM.into(),
                key: ai_net::signed::hex32(&p.key_id),
                sig: ai_receipts::pq::b64(&p.sig),
            }),
        }
    }
}

/// `GET /ai/v1/network`: the network's state, or `enabled: false` with no
/// status when the config's `[network]` is off.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct NetworkReply {
    pub enabled: bool,
    pub status: Option<ai_net::NetStatus>,
    /// The choice in force, and whether the page made it. Null when the
    /// page can't change the network.
    pub choice: Option<crate::setup::NetworkChoiceView>,
}

/// `POST /ai/v1/territory`: the territory in force from now on.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TerritoryReply {
    /// ISO 3166-1 alpha-2 codes in capitals, sorted. Empty states none.
    pub territory: Vec<String>,
    /// Whether the config has `[registry]`, whose models' licenses the
    /// territory is checked against. Without one it changes nothing yet.
    pub registry: bool,
}

/// `POST /ai/v1/network/sessions`: the provider the session started on,
/// and the session as that provider shows it.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteSessionReply {
    /// The provider's peer ID.
    pub provider: String,
    #[cfg_attr(test, ts(type = "SessionView"))]
    pub session: serde_json::Value,
}

/// `GET /ai/v1/network/sessions`: this computer's sessions on each
/// provider asked.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteSessionsReply {
    #[cfg_attr(test, ts(type = "\"list\""))]
    pub object: &'static str,
    pub data: Vec<RemoteSessionsAt>,
}

/// This computer's sessions on one provider.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteSessionsAt {
    pub provider: String,
    #[cfg_attr(test, ts(type = "Array<SessionView>"))]
    pub sessions: Vec<serde_json::Value>,
    #[cfg_attr(test, ts(type = "Array<SuspendedSession>"))]
    pub suspended: Vec<serde_json::Value>,
    /// Why the provider didn't answer, when it didn't.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub error: Option<String>,
}

/// A port of a session on another provider, forwarded to this computer's
/// loopback. Any program on this computer can connect to it while it is
/// open.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ForwardView {
    /// Where it listens: `127.0.0.1:<port>`.
    pub listen: String,
    pub provider: String,
    pub session: String,
    /// The port on the session.
    pub port: u16,
    /// Connections it carried since it opened.
    pub connections: u64,
}

/// `GET /ai/v1/account`.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AccountReply {
    /// This computer's serving key, `0x` hex.
    pub serving_key: String,
    /// The authorization in force lists this computer's key. Online, a
    /// peer can carry a list that takes precedence over the local copy.
    pub linked: bool,
    /// The authorization signed last here for this computer's network, or
    /// else the one signed last for any network, which `forThisNetwork`
    /// then says doesn't count here.
    pub authorization: Option<AuthorizationReply>,
    /// Whether this computer serves on the network, with its provider
    /// document carrying the authorization.
    pub published: bool,
    pub domain: GrantDomainReply,
    /// The network drafts name, and where an authorization counts.
    pub network: GrantNetworkReply,
    /// The sentence every authorization carries, as wallets show it.
    pub purpose: &'static str,
    pub max_keys: u32,
}

/// `POST /ai/v1/account/draft`.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct DraftReply {
    pub account: String,
    /// The network the draft names.
    pub network: GrantNetworkReply,
    pub auth_version: u64,
    /// The `eth_signTypedData_v4` payload, as the text the wallet gets.
    pub typed_data: String,
    /// The EIP-712 digest the wallet signs.
    pub digest: String,
    pub keys: Vec<AuthorizedKey>,
}

/// `GET /ai/v1/registry`: the registry's models, as the query filters them.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RegistryReply {
    #[cfg_attr(test, ts(type = "\"list\""))]
    pub object: &'static str,
    pub data: Vec<RegistryModelReply>,
    /// The index's CID, or the file the config names.
    pub index: String,
}

/// One registry model, as the index lists it, and how it stands here.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RegistryModelReply {
    pub name: String,
    /// "model" or "agent-image".
    pub kind: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub engines: Vec<String>,
    /// "permissive", "conditional", "non-commercial" or "closed".
    pub license_class: String,
    /// The license's conditions bitmask (specification section 3.2).
    pub conditions: u32,
    pub total_bytes: u64,
    pub files_cid: String,
    pub manifest_cid: String,
    /// An engine serves it here, or prepares to, or it is served but not
    /// started, as `notStarted` says.
    pub served: bool,
    /// That engine's state.
    pub engine_state: Option<EngineState>,
    /// That engine's words on its state, such as "loading the model into
    /// memory, 9.8 GB read from disk".
    pub engine_detail: Option<String>,
    /// Unix seconds when that engine's state last changed.
    pub engine_since: Option<u64>,
    /// The GPU fault that stopped that engine, while it starts again; its
    /// detail then says what happened and what to do.
    pub engine_fault: Option<GpuFault>,
    /// Every file is on disk and was checked.
    pub on_disk: bool,
    /// The last fetch since the service started.
    pub fetch: Option<FetchStatus>,
    /// What its license's territories mean on this computer, when they
    /// exclude something it does and the manifest was read: a refusal, or
    /// a warning when the config states no territory.
    pub territory: Option<TerritoryNote>,
    /// The engine this service starts for it, by the registry's name, such
    /// as "llama.cpp". Null when it can't serve the model.
    pub engine: Option<String>,
    /// Why this service can't serve it: it has no engine or route for the
    /// model, or the config names no program for its engine. Serving it
    /// is refused then.
    pub cannot_serve: Option<String>,
    /// Why the service didn't start it although it is served: it doesn't
    /// fit this computer's memory beside the models started before it,
    /// such as "it needs about 6.6 GB, and this Mac gives models about
    /// 2.7 GB". Serving it with `force` starts it anyway.
    pub not_started: Option<String>,
}

/// `GET /ai/v1/registry/{name}`: the model and what its manifest says.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RegistryDetailReply {
    #[serde(flatten)]
    pub model: RegistryModelReply,
    /// The model's name as its publisher gives it.
    pub title: String,
    pub publisher: Option<String>,
    pub format: String,
    pub quantization: Option<String>,
    /// The SPDX identifier, or the license's name.
    pub license: String,
    /// The license's conditions in plain words.
    pub license_summary: String,
    pub files: Vec<RegistryFileReply>,
}

/// One file of a registry model.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RegistryFileReply {
    pub path: String,
    pub role: String,
    pub bytes: u64,
    pub sha256: String,
    pub cid: String,
}

/// `POST /ai/v1/account/join-code`.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct JoinCodeReply {
    /// One line of JSON: `{pubkey, pop, account, networkId}`. Its proof
    /// counts on this computer's network only.
    pub code: String,
}

#[cfg(test)]
mod tests {
    use std::any::TypeId;
    use std::collections::{BTreeMap, HashSet};
    use std::path::PathBuf;

    use ai_egress::{ClientPolicy, Route};
    use ai_host::{CheckpointRecord, SessionRecord};
    use ai_storage::{Answer, Challenge};
    use ai_types::ApiError;
    use ts_rs::{Config, TypeVisitor, TS};

    use super::*;
    use crate::account::{DraftBody, JoinCodeBody, SignedBody};
    use crate::checkpoints::SuspendedSession;
    use crate::ipfs::{IpfsSettingsBody, IpfsView, PinBody, ShareBody, UnpinBody};
    use crate::network_offers::{ForwardBody, HoldBody};
    use crate::offer_routes::{AddRouteBody, IssueBody, OfferSwitchBody};
    use crate::offers::{CreateSession, ProxyCredentials, SessionView};
    use crate::registry_routes::ServeBody;
    use crate::routes::CreateKey;

    const WRITE: &str = "AI_WRITE_PAGE_TYPES";

    /// Every type with a declaration of its own that a visited type
    /// reaches, by name.
    struct Collect {
        cfg: Config,
        seen: HashSet<TypeId>,
        decls: BTreeMap<String, String>,
    }

    impl TypeVisitor for Collect {
        fn visit<T: TS + 'static + ?Sized>(&mut self) {
            if !self.seen.insert(TypeId::of::<T>()) {
                return;
            }
            T::visit_dependencies(self);
            T::visit_generics(self);
            // Only derived types have an output path; String, Vec and the
            // like are written inline.
            if T::output_path().is_some() {
                let docs = T::docs().unwrap_or_default();
                let decl = format!("{docs}export {}\n", T::decl(&self.cfg));
                self.decls.insert(T::ident(&self.cfg), decl);
            }
        }
    }

    fn page_types() -> String {
        // JSON.parse gives numbers, never bigints, and the 64-bit values
        // here (bytes, milliseconds, Unix seconds) stay below 2^53.
        let cfg = Config::new().with_large_int("number");
        let mut c = Collect { cfg, seen: HashSet::new(), decls: BTreeMap::new() };
        // What the page reads, then what it sends.
        c.visit::<StatusReply>();
        c.visit::<OffersReply>();
        c.visit::<crate::guest::GuestView>();
        c.visit::<List<AppKey>>();
        c.visit::<CreatedKeyReply>();
        c.visit::<List<SessionView>>();
        c.visit::<List<ai_host::helper::ImageInfo>>();
        c.visit::<CheckpointRecord>();
        c.visit::<List<SuspendedSession>>();
        c.visit::<SessionRecord>();
        c.visit::<IpfsView>();
        c.visit::<PinsReply>();
        c.visit::<PinRecord>();
        c.visit::<Answer>();
        c.visit::<ProxyCredentials>();
        c.visit::<EgressRecordsReply>();
        c.visit::<EgressEndedReply>();
        c.visit::<List<Route>>();
        c.visit::<ApiError>();
        c.visit::<SessionReply>();
        c.visit::<SignInReply>();
        c.visit::<LoginUrlReply>();
        c.visit::<AccountReply>();
        c.visit::<NetworkReply>();
        c.visit::<TerritoryReply>();
        c.visit::<DraftReply>();
        c.visit::<JoinCodeReply>();
        c.visit::<RegistryReply>();
        c.visit::<RegistryDetailReply>();
        c.visit::<RemoteSessionReply>();
        c.visit::<RemoteSessionsReply>();
        c.visit::<List<ForwardView>>();
        c.visit::<List<ai_net::receipts::ReceiptView>>();
        c.visit::<HeldReceiptReply>();
        c.visit::<ai_net::HoldReport>();
        // POST /ai/v1/offers/{offer} answers with the offer's status.
        c.visit::<OfferStatus>();
        c.visit::<CreateKey>();
        c.visit::<DraftBody>();
        c.visit::<SignedBody>();
        c.visit::<JoinCodeBody>();
        c.visit::<PinBody>();
        c.visit::<UnpinBody>();
        c.visit::<IpfsSettingsBody>();
        c.visit::<ShareBody>();
        c.visit::<Challenge>();
        c.visit::<IssueBody>();
        c.visit::<AddRouteBody>();
        c.visit::<ClientPolicy>();
        c.visit::<OfferSwitchBody>();
        c.visit::<CreateSession>();
        c.visit::<crate::offers::InternetChange>();
        c.visit::<crate::offer_routes::WakeBody>();
        c.visit::<ServeBody>();
        c.visit::<ForwardBody>();
        c.visit::<HoldBody>();
        c.visit::<crate::setup::NetworkChoice>();
        c.visit::<crate::setup::NetworkSettings>();
        c.visit::<crate::setup::ProviderBody>();
        c.visit::<crate::setup::RemoveProviderBody>();
        c.visit::<crate::setup::TerritoryBody>();
        c.visit::<crate::update::UpdateView>();
        c.visit::<crate::update::UpdateSettingsBody>();
        c.visit::<crate::update::UpdateSeenBody>();
        c.visit::<crate::upstreams::UpstreamsReply>();
        c.visit::<crate::upstreams::UpstreamModelsReply>();
        // DELETE /ai/v1/upstreams/{id} and POST .../models answer with it.
        c.visit::<crate::upstreams::UpstreamView>();
        c.visit::<crate::upstreams::AddUpstreamBody>();
        c.visit::<crate::upstreams::ChooseModelsBody>();
        c.visit::<crate::tools::ToolsReply>();
        c.visit::<crate::tools::ToolRecordsReply>();
        c.visit::<crate::tools::PageReply>();
        c.visit::<crate::tools::ToolSettingsBody>();
        c.visit::<crate::tools::ReadPageBody>();
        c.visit::<crate::tools::RunReply>();
        c.visit::<crate::tools::RunBody>();
        c.visit::<crate::tools::RunStopBody>();
        c.visit::<crate::tools::SearchReply>();
        c.visit::<crate::tools::SearchBody>();
        c.visit::<crate::tools::SearchKeyBody>();
        c.visit::<crate::tools::FolderReply>();
        c.visit::<crate::tools::PeekReply>();
        c.visit::<crate::tools::PickedFolder>();
        c.visit::<crate::tools::PickFolderBody>();
        c.visit::<crate::tools::FolderPathBody>();
        c.visit::<crate::tools::FolderWriteBody>();
        c.visit::<crate::loras::LorasReply>();
        // POST /ai/v1/loras, POST /ai/v1/loras/{id} and DELETE answer with it.
        c.visit::<crate::loras::LoraView>();
        c.visit::<crate::loras::LoraChangeBody>();
        c.visit::<crate::mcp::routes::McpReply>();
        c.visit::<crate::mcp::routes::ApprovalsReply>();
        c.visit::<crate::mcp::routes::McpSettingsBody>();
        c.visit::<crate::mcp::routes::McpKeyBody>();
        c.visit::<crate::mcp::routes::AnswerBody>();
        c.visit::<crate::mcp::servers::McpServersReply>();
        // POST /ai/v1/mcp/servers and POST .../{id} answer with it.
        c.visit::<crate::mcp::servers::McpServerView>();
        c.visit::<crate::mcp::servers::AddServerBody>();
        c.visit::<crate::mcp::servers::ChangeServerBody>();
        c.visit::<crate::mcp::servers::CallServerBody>();
        c.visit::<crate::mcp::servers::CallServerReply>();
        let mut out = format!(
            "// The management API's answers and request bodies, generated from\n\
             // the Rust types that write and read them. Don't edit it by hand:\n\
             // after changing one of those types, run\n\
             //\n\
             //     {WRITE}=1 cargo test -p ai-api page_types\n\
             //\n\
             // 64-bit integers are `number`, since JSON.parse reads numbers.\n"
        );
        for decl in c.decls.values() {
            out.push('\n');
            out.push_str(decl);
        }
        out
    }

    #[test]
    fn page_types_match_the_rust_types() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ai-web/static/api-types.d.ts");
        let fresh = page_types();
        if std::env::var_os(WRITE).is_some() {
            std::fs::write(&path, &fresh).unwrap();
        }
        let committed = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
        assert!(
            committed == fresh,
            "{} differs from the Rust types; run `{WRITE}=1 cargo test -p ai-api page_types` and commit it",
            path.display()
        );
    }
}
