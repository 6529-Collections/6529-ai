//! The account this computer serves for: its serving key, the account's
//! authorization of it, and the drafts a wallet signs.
//!
//! | Route | Does |
//! | --- | --- |
//! | `GET /ai/v1/account` | This computer's serving key, made the first time, the network drafts name, and the authorization signed last here |
//! | `POST /ai/v1/account/draft` | Drafts an authorization for this computer's network: `{account, keys, revoke}`. Each key is a public key or a join code |
//! | `POST /ai/v1/account/authorization` | The wallet's signature for a draft: `{account, authVersion, signature}`. Kept when it recovers to the account |
//! | `GET /ai/v1/account/authorization` | The authorization signed last here for this computer's network, whole: typed data, each key's proof and the signature |
//! | `POST /ai/v1/account/join-code` | This computer's join code for `{account}`, for this computer's network |
//!
//! The signed authorization stays in `account/` in the data folder. While
//! the network runs here and this computer serves on it, its provider
//! document carries the authorization to the network; nothing else sends
//! it anywhere.
//!
//! Every draft names one network ([`ApiState::grant_network`]): the one
//! running, else the one the config names. An authorization kept here for
//! another network, or signed before authorizations named one, shows with
//! `forThisNetwork` false and links nothing, until the wallet signs one for
//! this network.
//!
//! [`ApiState::grant_network`]: crate::ApiState::grant_network

// Handlers return a response either way; see routes.rs.
#![allow(clippy::result_large_err)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ai_keys::grant::{self, DraftFile, DraftRequest, Fail, JoinCode, KeySpec};
use ai_keys::serving::ServingKey;
use ai_keys::{hex, provisional, Address};
use ai_net::grant::{GrantProof, ListingError};
use ai_net::{Net, NetworkId};
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};
use serde::Deserialize;

use crate::replies::{
    AccountReply, AuthorizationReply, AuthorizedKey, DraftReply, GrantDomainReply, GrantNetworkReply, JoinCodeReply,
};
use crate::reply::{bad_request, error, json, Body, Reply};
use crate::routes::{read_body, Ctx};

/// The account folder and the serving key, one request at a time.
pub struct AccountDesk {
    data_dir: PathBuf,
    key: Mutex<Option<Arc<ServingKey>>>,
    /// Drafts and imports read and write the same files.
    files: Mutex<()>,
}

impl AccountDesk {
    pub fn new(data_dir: PathBuf) -> AccountDesk {
        AccountDesk { data_dir, key: Mutex::new(None), files: Mutex::new(()) }
    }

    fn dir(&self) -> PathBuf {
        self.data_dir.join("account")
    }

    /// This computer's serving key, made the first time it is needed.
    pub(crate) fn serving_key(&self) -> Result<Arc<ServingKey>, Response<Body>> {
        self.key()
    }

    /// While the network runs, a peer may carry a newer authorization
    /// or one that wins a tie with the copy signed here.
    fn listing(
        &self,
        nid: &[u8; 32],
        mine: &[u8; 32],
        online: Option<&Net>,
    ) -> Result<Option<GrantProof>, ListingError> {
        if let Some(net) = online.filter(|n| n.network().id() == nid) {
            return net.checked_serving_grant(&self.dir(), mine);
        }
        let Some(local) = grant::latest_signed_for(&self.dir(), nid) else { return Ok(None) };
        local.verify_signed(&provisional::registry_domain(), nid).map_err(|e| e.to_string())?;
        if local.lists(mine) {
            return Ok(Some(GrantProof::from_draft(&local)?));
        }
        Ok(None)
    }

    /// Whether this computer can serve for the wallet's account.
    pub(crate) fn authorized(&self, nid: &[u8; 32], account: &Address, online: Option<&Net>) -> bool {
        let Ok(key) = self.key() else { return false };
        let _files = self.files.lock().unwrap_or_else(|p| p.into_inner());
        for_account(self.listing(nid, &key.public(), online).ok().flatten().as_ref(), account)
    }

    /// Has `sign`, the account's wallet, sign an authorization of this
    /// computer's serving key for the network `nid`, keeping the keys the
    /// account's last authorization here for it lists. False when this
    /// computer already has an effective authorization for the account.
    ///
    /// # Errors
    ///
    /// The key or the folder can't be used, or the signature isn't kept.
    pub(crate) fn authorize_with(
        &self,
        nid: &[u8; 32],
        account: &Address,
        online: Option<&Net>,
        sign: impl FnOnce(&[u8; 32]) -> Result<[u8; 65], String>,
    ) -> Result<bool, String> {
        self.authorize_checked(nid, account, |mine| self.listing(nid, mine, online), sign)
    }

    fn authorize_checked(
        &self,
        nid: &[u8; 32],
        account: &Address,
        listing: impl FnOnce(&[u8; 32]) -> Result<Option<GrantProof>, ListingError>,
        sign: impl FnOnce(&[u8; 32]) -> Result<[u8; 65], String>,
    ) -> Result<bool, String> {
        let key = self.key().map_err(|_| "this computer's serving key can't be read".to_string())?;
        let mine = key.public();
        let _files = self.files.lock().unwrap_or_else(|p| p.into_inner());
        let dir = self.dir();
        let rd = provisional::registry_domain();
        match listing(&mine) {
            Ok(proof) if for_account(proof.as_ref(), account) => return Ok(false),
            Ok(_) | Err(ListingError::OtherNetwork(_)) => {}
            Err(ListingError::Invalid(why)) => return Err(why),
        }
        let in_force = grant::latest_signed_for(&dir, nid);
        if let Some(current) =
            in_force.filter(|a| a.account.eq_ignore_ascii_case(&account.to_string()) && a.lists(&mine))
        {
            return Err(format!(
                "This computer's key is in local authorization {}, but the authorization in force leaves it out. \
                 On the computer where you signed the latest authorization, open Keys, review the keys to keep \
                 and sign a new authorization for this network.",
                current.auth_version
            ));
        }
        // The account's own last authorization for the network, even when
        // another account's was signed after it: a new one that left out
        // its other computers' keys would stop them.
        let last = grant::latest_for(&dir, account, nid);
        if let Some(a) = &last {
            a.verify_signed(&rd, nid).map_err(|e| e.to_string())?;
        }
        let mut keys: Vec<KeySpec> = last
            .iter()
            .flat_map(|a| a.keys.iter())
            .filter_map(|k| k.public())
            .map(|p| KeySpec::Key(hex::encode0x(&p)))
            .collect();
        // Its own last one may list this computer's key already, while
        // another account's is in force.
        if !last.as_ref().is_some_and(|a| a.lists(&mine)) {
            keys.push(KeySpec::Key(hex::encode0x(&mine)));
        }
        let req = DraftRequest { account: *account, keys, revoke: false };
        let (_, drafted) = grant::draft(&dir, &rd, nid, &key, &req, now()).map_err(|e| fail_text(&e))?;
        let digest = hex::decode_fixed::<32>(&drafted.digest).map_err(|e| format!("the draft's digest: {e}"))?;
        let signature = sign(&digest)?;
        let signed = grant::import(&dir, &rd, nid, account, Some(drafted.auth_version), signature, now())
            .map_err(|e| fail_text(&e))?;
        log::info!(
            "kept authorization {} for {} ({} keys), signed by this computer's chain wallet",
            signed.auth_version,
            signed.account,
            signed.keys.len()
        );
        Ok(true)
    }

    /// The serving key, made and kept the first time it is needed.
    fn key(&self) -> Result<Arc<ServingKey>, Response<Body>> {
        let mut k = self.key.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(k) = k.as_ref() {
            return Ok(k.clone());
        }
        let made = ServingKey::load_or_create(&self.data_dir).map_err(|e| {
            log::error!("serving key: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", format!("the serving key: {e}"))
        })?;
        let made = Arc::new(made);
        *k = Some(made.clone());
        Ok(made)
    }
}

fn for_account(grant: Option<&GrantProof>, account: &Address) -> bool {
    grant.is_some_and(|g| g.account.eq_ignore_ascii_case(&account.to_string()))
}

// A peer's proof can link this computer without publishing the local copy.
fn link_status(shown: Option<&DraftFile>, listing: Option<&GrantProof>, serving: bool) -> (bool, bool) {
    let published_local =
        serving && listing.is_some_and(|g| shown.and_then(|a| GrantProof::from_draft(a).ok()).as_ref() == Some(g));
    (listing.is_some(), published_local)
}

fn desk(ctx: &Ctx) -> Result<&AccountDesk, Response<Body>> {
    ctx.state.account.as_ref().ok_or_else(|| {
        error(StatusCode::SERVICE_UNAVAILABLE, "no_data_folder", "this service has no data folder for the account")
    })
}

fn fail(e: Fail) -> Response<Body> {
    match e {
        Fail::Usage(m) => bad_request(m),
        Fail::Conflict(m) => error(StatusCode::CONFLICT, "conflict", m),
        Fail::Io(m) => {
            log::error!("account folder: {m}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", m)
        }
    }
}

fn fail_text(e: &Fail) -> String {
    match e {
        Fail::Usage(m) | Fail::Conflict(m) | Fail::Io(m) => m.clone(),
    }
}

fn address(s: &str) -> Result<Address, Response<Body>> {
    Address::parse(s.trim()).map_err(|_| bad_request(format!("{s:?} is not a wallet address: 0x and 40 hex digits")))
}

fn keys_of(d: &DraftFile) -> Vec<AuthorizedKey> {
    d.keys.iter().map(|k| AuthorizedKey { pubkey: k.pubkey.clone(), local: k.local }).collect()
}

fn authorization_reply(d: &DraftFile, mine: &[u8; 32], net: &NetworkId, published: bool) -> AuthorizationReply {
    let mut keys = keys_of(d);
    // Whether a key is this computer's, as the key file says now.
    for (k, dk) in keys.iter_mut().zip(&d.keys) {
        k.local = dk.public().as_ref() == Some(mine);
    }
    let for_this_network = d.names_network(net.id());
    AuthorizationReply {
        account: d.account.clone(),
        network_id: d.network_id.to_ascii_lowercase(),
        for_this_network,
        auth_version: d.auth_version,
        keys,
        grant_hash: d.grant_hash.clone().unwrap_or_default(),
        signed_at: d.signed_unix.unwrap_or(0),
        published: published && for_this_network && d.lists(mine),
    }
}

fn network_reply(net: &NetworkId) -> GrantNetworkReply {
    GrantNetworkReply { name: net.name().to_string(), id: hex::encode0x(net.id()) }
}

/// Whether this computer serves on the network now, so that its provider
/// document carries the authorization that lists its key.
fn serving(ctx: &Ctx) -> bool {
    ctx.state.network().is_some_and(|n| n.serving())
}

fn now() -> u64 {
    u64::try_from(ai_store::now_unix()).unwrap_or(0)
}

/// `GET /ai/v1/account`.
pub(crate) fn account(ctx: &Ctx) -> Reply {
    let d = desk(ctx)?;
    let key = d.key()?;
    let mine = key.public();
    let net = ctx.state.grant_network();
    let online = ctx.state.network();
    let (shown, listing) = {
        let _files = d.files.lock().unwrap_or_else(|p| p.into_inner());
        (grant::shown(&d.dir(), net.id()), d.listing(net.id(), &mine, online.as_deref()).ok().flatten())
    };
    let rd = provisional::registry_domain();
    let serving = online.is_some_and(|n| n.network() == &net && n.serving());
    let (linked, local_published) = link_status(shown.as_ref(), listing.as_ref(), serving);
    Ok(json(
        StatusCode::OK,
        &AccountReply {
            serving_key: hex::encode0x(&mine),
            linked,
            authorization: shown.as_ref().map(|a| authorization_reply(a, &mine, &net, local_published)),
            published: serving && linked,
            domain: GrantDomainReply {
                name: provisional::GRANT_DOMAIN_NAME,
                version: provisional::GRANT_DOMAIN_VERSION,
                salt: hex::encode0x(&rd),
            },
            network: network_reply(&net),
            purpose: provisional::GRANT_PURPOSE,
            max_keys: provisional::GRANT_KEYS_MAX as u32,
        },
    ))
}

/// `POST /ai/v1/account/draft`.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DraftBody {
    account: String,
    /// Each key: a public key (`0x` and 64 hex digits) of this computer or
    /// of the account's latest authorization here, or a join code's JSON.
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    keys: Vec<String>,
    /// An authorization with no keys: every key stops.
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    revoke: bool,
}

pub(crate) async fn draft(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let d = desk(ctx)?;
    let body = read_body(req, 256 << 10).await?;
    let b: DraftBody = serde_json::from_slice(&body).map_err(|e| bad_request(format!("bad draft request: {e}")))?;
    let account = address(&b.account)?;
    let mut keys = Vec::with_capacity(b.keys.len());
    for k in &b.keys {
        if k.trim_start().starts_with('{') {
            keys.push(KeySpec::Code(JoinCode::parse(k).map_err(bad_request)?));
        } else {
            keys.push(KeySpec::Key(k.clone()));
        }
    }
    let key = d.key()?;
    let rd = provisional::registry_domain();
    let net = ctx.state.grant_network();
    let _files = d.files.lock().unwrap_or_else(|p| p.into_inner());
    let (_, drafted) =
        grant::draft(&d.dir(), &rd, net.id(), &key, &DraftRequest { account, keys, revoke: b.revoke }, now())
            .map_err(fail)?;
    log::info!(
        "drafted authorization {} for {} with {} keys, for the network {}",
        drafted.auth_version,
        drafted.account,
        drafted.keys.len(),
        net.name()
    );
    Ok(json(
        StatusCode::OK,
        &DraftReply {
            account: drafted.account.clone(),
            network: network_reply(&net),
            auth_version: drafted.auth_version,
            typed_data: drafted.typed_data_text(),
            digest: drafted.digest.clone(),
            keys: keys_of(&drafted),
        },
    ))
}

/// `POST /ai/v1/account/authorization`.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SignedBody {
    account: String,
    auth_version: u64,
    /// The wallet's signature: `0x` and 130 hex digits.
    signature: String,
}

pub(crate) async fn submit(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let d = desk(ctx)?;
    let body = read_body(req, 64 << 10).await?;
    let b: SignedBody = serde_json::from_slice(&body).map_err(|e| bad_request(format!("bad signature: {e}")))?;
    let account = address(&b.account)?;
    let signature = grant::parse_signature(&b.signature).map_err(fail)?;
    let key = d.key()?;
    let rd = provisional::registry_domain();
    let net = ctx.state.grant_network();
    let _files = d.files.lock().unwrap_or_else(|p| p.into_inner());
    let signed =
        grant::import(&d.dir(), &rd, net.id(), &account, Some(b.auth_version), signature, now()).map_err(fail)?;
    log::info!(
        "kept authorization {} for {} ({} keys, for the network {}, grant hash {})",
        signed.auth_version,
        signed.account,
        signed.keys.len(),
        net.name(),
        signed.grant_hash.as_deref().unwrap_or("")
    );
    Ok(json(StatusCode::OK, &authorization_reply(&signed, &key.public(), &net, serving(ctx))))
}

/// `GET /ai/v1/account/authorization`: the whole file, ready to publish.
pub(crate) fn signed(ctx: &Ctx) -> Reply {
    let d = desk(ctx)?;
    let net = ctx.state.grant_network();
    let _files = d.files.lock().unwrap_or_else(|p| p.into_inner());
    match grant::latest_signed_for(&d.dir(), net.id()) {
        Some(a) => Ok(json(StatusCode::OK, &a)),
        None => Err(error(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("no authorization is signed on this computer for the network {} yet", net.name()),
        )),
    }
}

/// `POST /ai/v1/account/join-code`.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct JoinCodeBody {
    account: String,
}

pub(crate) async fn join_code(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let d = desk(ctx)?;
    let body = read_body(req, 4 << 10).await?;
    let b: JoinCodeBody =
        serde_json::from_slice(&body).map_err(|e| bad_request(format!("bad join code request: {e}")))?;
    let account = address(&b.account)?;
    let key = d.key()?;
    let code = grant::join_code(&key, &provisional::registry_domain(), ctx.state.grant_network().id(), &account);
    let text = serde_json::to_string(&code).map_err(|e| bad_request(e.to_string()))?;
    Ok(json(StatusCode::OK, &JoinCodeReply { code: text }))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn local_network() -> Net {
        Net::start(ai_net::NetConfig {
            network: NetworkId::new("setup-t").unwrap(),
            listen: vec!["/ip4/127.0.0.1/tcp/0".parse().unwrap()],
            announce: vec![],
            providers: vec![],
            peer_key: ai_net::Keypair::generate_ed25519(),
            policy: ai_net::Policy::default(),
            prove_account: true,
            timing: ai_net::Timing::default(),
            software: "6529-ai/test".into(),
            data_dir: None,
            dialing: ai_net::Dialing::DIRECT,
            onion_service: false,
            dial_private_addrs: false,
            post_quantum: true,
        })
        .await
        .unwrap()
    }

    // Like the old-file fixture in ai-keys, keep a signed record but remove
    // the network field. The old signature never grants access on this network.
    async fn upgrade_old_file(listed: bool) {
        let dir = std::env::temp_dir().join(format!("ai-api-old-{listed}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let desk = AccountDesk::new(dir.clone());
        let net = local_network().await;
        let t = net.network().id();
        let secret = [0x31; 32];
        let account = ai_keys::eip712::address_of_secret(&secret).unwrap();
        let mine = desk.key().unwrap();
        let other = ServingKey::from_secret([0x32; 32]);
        let previous = if listed { mine.as_ref() } else { &other };
        let req = DraftRequest { account, keys: vec![KeySpec::Key(hex::encode0x(&previous.public()))], revoke: false };
        let rd = provisional::registry_domain();
        let (path, draft) = grant::draft(&desk.dir(), &rd, t, previous, &req, 1).unwrap();
        let mut old = serde_json::to_value(&draft).unwrap();
        old["format"] = 1.into();
        old.as_object_mut().unwrap().remove("networkId");
        old["state"] = grant::SIGNED.into();
        old["signature"] = hex::encode0x(&[0x1b; 65]).into();
        let original = serde_json::to_vec_pretty(&old).unwrap();
        std::fs::write(&path, &original).unwrap();
        assert!(!desk.authorized(t, &account, Some(&net)));
        assert!(grant::latest_for(&desk.dir(), &account, t).is_none());
        let lookup = net.checked_serving_grant(&desk.dir(), &mine.public());
        if listed {
            assert!(matches!(lookup, Err(ListingError::OtherNetwork(_))));
        } else {
            assert_eq!(lookup, Ok(None));
        }
        let mut calls = 0;
        let result = desk.authorize_with(t, &account, Some(&net), |digest| {
            calls += 1;
            ai_keys::eip712::sign(&secret, digest).map_err(|e| e.to_string())
        });
        assert_eq!(result, Ok(true));
        assert_eq!(calls, 1);
        let new = grant::latest_for(&desk.dir(), &account, t).unwrap();
        assert_eq!(new.format, grant::DRAFT_FORMAT);
        assert_eq!(new.auth_version, draft.auth_version + 1);
        assert_eq!(new.keys.len(), 1);
        assert!(new.lists(&mine.public()));
        new.verify_signed(&rd, t).unwrap();
        assert_eq!(desk.authorize_with(t, &account, Some(&net), |_| panic!("signed twice")), Ok(false));
        assert_eq!(grant::drafts(&desk.dir()).len(), 2);
        assert_eq!(std::fs::read(&path).unwrap(), original);
        net.stop().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn format_one_listing_this_key_needs_one_new_signature() {
        upgrade_old_file(true).await;
    }

    #[tokio::test]
    async fn format_one_listing_another_key_needs_one_new_signature() {
        upgrade_old_file(false).await;
    }

    #[tokio::test]
    async fn format_one_route_refuses_damage_and_other_formats() {
        let dir = std::env::temp_dir().join(format!("ai-api-format-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let desk = AccountDesk::new(dir.clone());
        let net = local_network().await;
        let t = net.network().id();
        let secret = [0x34; 32];
        let account = ai_keys::eip712::address_of_secret(&secret).unwrap();
        let sign = |d: &[u8; 32]| ai_keys::eip712::sign(&secret, d).map_err(|e| e.to_string());
        assert_eq!(desk.authorize_with(t, &account, None, sign), Ok(true));
        let (path, d) = grant::drafts(&desk.dir()).pop().unwrap();
        assert_eq!(path, dir.join(format!("account/{account}-1.json")));
        let check = |record: &DraftFile| {
            let bytes = serde_json::to_vec(record).unwrap();
            std::fs::write(&path, &bytes).unwrap();
            let error = desk.authorize_with(t, &account, Some(&net), |_| panic!("must not sign")).unwrap_err();
            if record.format > grant::DRAFT_FORMAT {
                assert_eq!(
                    error,
                    format!(
                        "account/{account}-1.json was saved by a newer release of 6529 AI. \
                         Install the newest release from 6529.io/ai now."
                    )
                );
            } else if record.format < grant::DRAFT_FORMAT || record.network_id.is_empty() {
                assert_eq!(
                    error,
                    format!(
                        "Authorization number 1 of {account} is damaged: account/{account}-1.json. \
                         Move the file out of the account folder, then try again."
                    )
                );
            }
            assert!(!desk.authorized(t, &account, Some(&net)));
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            assert_eq!(grant::drafts(&desk.dir()).len(), 1);
        };
        for (format, id) in [(2, ""), (3, ""), (2, "0x12"), (1, &d.network_id), (3, &d.network_id)] {
            let mut bad = d.clone();
            bad.format = format;
            bad.network_id = id.into();
            check(&bad);
            bad.keys.clear();
            check(&bad);
        }
        let mut bad = d.clone();
        bad.network_id.clear();
        bad.format = 1;
        bad.signature = None;
        check(&bad);
        bad.signature = Some("0x12".into());
        check(&bad);
        let mut sig = hex::decode_fixed::<65>(d.signature.as_deref().unwrap()).unwrap();
        sig[64] = 29;
        bad.signature = Some(hex::encode0x(&sig));
        check(&bad);
        bad.signature.clone_from(&d.signature);
        bad.keys[0].pubkey = "0x12".into();
        check(&bad);
        bad.keys[0].pubkey = format!("0x{}zz", "11".repeat(31));
        check(&bad);
        net.stop().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn online_setup_signs_once_for_this_network_and_keeps_the_other() {
        let dir = std::env::temp_dir().join(format!("ai-api-online-switch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let desk = AccountDesk::new(dir.clone());
        let u = NetworkId::new("setup-u").unwrap();
        let net = local_network().await;
        let t = net.network();
        let secret = [0x25; 32];
        let account = ai_keys::eip712::address_of_secret(&secret).unwrap();
        let sign = |d: &[u8; 32]| ai_keys::eip712::sign(&secret, d).map_err(|e| e.to_string());
        assert_eq!(desk.authorize_with(u.id(), &account, None, sign), Ok(true));
        let mine = desk.key().unwrap().public();
        let (path, before) = grant::drafts(&desk.dir()).pop().unwrap();
        let original = std::fs::read(&path).unwrap();
        assert!(net.serving_grant(&desk.dir(), &mine).unwrap_err().contains("signed for another network"));
        assert!(matches!(desk.listing(t.id(), &mine, Some(&net)), Err(ListingError::OtherNetwork(_))));
        // An invalid record with similar diagnostic text must still stop setup.
        let invalid = |_: &[u8; 32]| Err(ListingError::Invalid("signed for another network".into()));
        assert!(desk.authorize_checked(t.id(), &account, invalid, |_| panic!("must not sign")).is_err());
        assert!(!desk.authorized(t.id(), &account, Some(&net)));
        let mut calls = 0;
        let result = desk.authorize_with(t.id(), &account, Some(&net), |d| {
            calls += 1;
            sign(d)
        });
        assert_eq!(result, Ok(true));
        assert_eq!(calls, 1);
        let after = grant::latest_for(&desk.dir(), &account, t.id()).unwrap();
        assert_eq!(after.auth_version, before.auth_version + 1);
        assert_eq!(after.keys.len(), 1);
        assert!(after.lists(&mine));
        after.verify_signed(&provisional::registry_domain(), t.id()).unwrap();
        assert!(after.verify_signed(&provisional::registry_domain(), u.id()).is_err());
        assert!(desk.authorized(t.id(), &account, Some(&net)));
        assert_eq!(desk.authorize_with(t.id(), &account, Some(&net), |_| panic!("signed twice")), Ok(false));
        assert_eq!(std::fs::read(path).unwrap(), original);
        assert_eq!(grant::latest_for(&desk.dir(), &account, u.id()), Some(before));
        assert_eq!(desk.authorize_with(u.id(), &account, None, |_| panic!("replaced U")), Ok(false));
        let other = ai_keys::eip712::address_of_secret(&[0x27; 32]).unwrap();
        assert!(!desk.authorized(t.id(), &other, Some(&net)));
        assert!(grant::latest_for(&desk.dir(), &other, t.id()).is_none());
        net.stop().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn online_setup_refuses_damaged_authorizations_on_either_network() {
        let dir = std::env::temp_dir().join(format!("ai-api-online-damage-{}", std::process::id()));
        let net = local_network().await;
        let target = net.network().id();
        let account = ai_keys::eip712::address_of_secret(&[0x26; 32]).unwrap();
        for nid in [target, NetworkId::new("setup-u").unwrap().id()] {
            let _ = std::fs::remove_dir_all(&dir);
            let desk = AccountDesk::new(dir.clone());
            let sign = |d: &[u8; 32]| ai_keys::eip712::sign(&[0x26; 32], d).map_err(|e| e.to_string());
            assert_eq!(desk.authorize_with(nid, &account, None, sign), Ok(true));
            let (path, mut d) = grant::drafts(&desk.dir()).pop().unwrap();
            d.signature = None;
            let damaged = serde_json::to_vec(&d).unwrap();
            std::fs::write(&path, &damaged).unwrap();
            assert!(desk.authorize_with(target, &account, Some(&net), |_| panic!("must not sign")).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), damaged);
            assert_eq!(grant::drafts(&desk.dir()).len(), 1);
            std::fs::write(&path, b"{").unwrap();
            assert!(desk.authorize_with(target, &account, Some(&net), |_| panic!("must not sign")).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), b"{");
        }
        net.stop().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_excluded_local_key_is_unlinked_and_setup_signs_nothing() {
        let dir = std::env::temp_dir().join(format!("ai-api-excluded-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let desk = AccountDesk::new(dir.clone());
        let net = NetworkId::new("excluded-key").unwrap();
        let wallet = [0x33; 32];
        let account = ai_keys::eip712::address_of_secret(&wallet).unwrap();
        let sign = |d: &[u8; 32]| ai_keys::eip712::sign(&wallet, d).map_err(|e| e.to_string());
        assert_eq!(desk.authorize_with(net.id(), &account, None, sign), Ok(true));
        let shown = grant::shown(&desk.dir(), net.id()).unwrap();
        let local = GrantProof::from_draft(&shown).unwrap();
        assert_eq!(link_status(Some(&shown), Some(&local), true), (true, true));
        // serving_grant returns None when a winning authorization leaves this key out.
        assert_eq!(link_status(Some(&shown), None, true), (false, false));
        assert!(!for_account(None, &account));
        let result = desk.authorize_checked(net.id(), &account, |_| Ok(None), |_| panic!("must not sign"));
        assert!(result.unwrap_err().contains("computer where you signed the latest authorization"));
        assert_eq!(grant::drafts(&desk.dir()).len(), 1);
        assert!(desk.authorized(net.id(), &account, None), "the offline copy is unchanged");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_carried_listing_links_only_its_account_without_signing_locally() {
        let dir = std::env::temp_dir().join(format!("ai-api-carried-{}", std::process::id()));
        let desk = AccountDesk::new(dir.clone());
        let net = NetworkId::new("carried-key").unwrap();
        let key = desk.key().unwrap().public();
        let proof = ai_net::grant::sign_for_tests(&[0x44; 32], &net, 2, &[key]).unwrap();
        let account = proof.verify(&net).unwrap().account;
        assert!(for_account(Some(&proof), &account));
        assert!(!for_account(Some(&proof), &Address([0; 20])));
        assert_eq!(link_status(None, Some(&proof), true), (true, false));
        let result = desk.authorize_checked(net.id(), &account, |_| Ok(Some(proof)), |_| panic!("must not sign"));
        assert_eq!(result, Ok(false));
        assert!(grant::drafts(&desk.dir()).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_changed_authorization_cannot_silently_keep_or_add_keys() {
        let dir = std::env::temp_dir().join(format!("ai-api-grant-check-{}", std::process::id()));
        let desk = AccountDesk::new(dir.clone());
        let nid = [7u8; 32];
        let secret = ai_keys::keccak256(b"cow");
        let account = ai_keys::eip712::address_of_secret(&secret).unwrap();
        let sign = |d: &[u8; 32]| ai_keys::eip712::sign(&secret, d).map_err(|e| e.to_string());
        assert_eq!(desk.authorize_with(&nid, &account, None, sign), Ok(true));
        let (path, mut d) = grant::drafts(&dir.join("account")).pop().unwrap();
        d.signature = None;
        std::fs::write(&path, serde_json::to_vec(&d).unwrap()).unwrap();
        assert!(!desk.authorized(&nid, &account, None));
        assert!(desk.authorize_with(&nid, &account, None, |_| panic!("must not sign")).is_err());
        d.keys.clear();
        std::fs::write(&path, serde_json::to_vec(&d).unwrap()).unwrap();
        assert!(desk.authorize_with(&nid, &account, None, |_| panic!("must not sign")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An authorization is signed when another account's is in force, and
    /// lists this computer's key once even when the account's own last one
    /// listed it already.
    #[test]
    fn a_wallet_authorizes_this_computer_again_after_another_did() {
        let dir = std::env::temp_dir().join(format!("ai-api-authorize-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let desk = AccountDesk::new(dir.clone());
        let nid = [7u8; 32];
        let (sa, sb) = ([0x11u8; 32], [0x22u8; 32]);
        let a = ai_keys::eip712::address_of_secret(&sa).unwrap();
        let b = ai_keys::eip712::address_of_secret(&sb).unwrap();
        let by = |s: [u8; 32]| move |d: &[u8; 32]| ai_keys::eip712::sign(&s, d).map_err(|e| e.to_string());
        // The one signed last counts, by the second it was signed in.
        let tick = || std::thread::sleep(std::time::Duration::from_millis(1100));
        assert_eq!(desk.authorize_with(&nid, &a, None, by(sa)), Ok(true));
        assert!(desk.authorized(&nid, &a, None));
        assert_eq!(desk.authorize_with(&nid, &a, None, by(sa)), Ok(false), "in force already");
        tick();
        assert_eq!(desk.authorize_with(&nid, &b, None, by(sb)), Ok(true));
        assert!(!desk.authorized(&nid, &a, None) && desk.authorized(&nid, &b, None));
        tick();
        assert_eq!(desk.authorize_with(&nid, &a, None, by(sa)), Ok(true), "A again, its own last one listing the key");
        assert!(desk.authorized(&nid, &a, None));
        let mine = desk.key().unwrap().public();
        let shown = grant::latest_signed_for(&dir.join("account"), &nid).unwrap();
        assert_eq!(shown.keys.iter().filter(|k| k.public() == Some(mine)).count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
