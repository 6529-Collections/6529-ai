//! The 6529 chain wallet this computer keeps ([`ai_chain::wallet`]), and
//! the transactions it signs and sends with it.
//!
//! | Route | Does |
//! | --- | --- |
//! | `GET /ai/v1/chain/wallet` | Whether this computer has a wallet, its address, whether it is unlocked, its $fake6529 balance and the credits held for it, its provider record, and where the provider setup stands |
//! | `POST /ai/v1/chain/wallet/create` | `{passphrase}`: makes a new key, seals it under the passphrase in the data folder, and unlocks it |
//! | `POST /ai/v1/chain/wallet/import` | `{secret, passphrase}`: seals an existing secret key the same way |
//! | `POST /ai/v1/chain/wallet/unlock` | `{passphrase}`: opens the wallet until the service stops or it is locked |
//! | `POST /ai/v1/chain/wallet/lock` | Forgets the unlocked key |
//! | `POST /ai/v1/chain/wallet/send` | `{action, model, to, amount}`: drafts a transaction as `POST /ai/v1/chain/draft` does, for the wallet's account, signs it and sends it |
//! | `POST /ai/v1/chain/wallet/provider` | Puts this computer on the chain as the wallet's provider: the account's authorization of the serving key, the provider record, then the grant, each sent once the one before is final |
//!
//! The wallet signs only transactions drafted as `POST /ai/v1/chain/draft`
//! drafts them: the node's draft, checked byte for byte against this
//! computer's own encoding, under `[chain] max_fee`, on the network the
//! config names, while the chain's currency is $fake6529. The key is on
//! disk only sealed, and no reply or log line carries it.

// Handlers return a response either way; see routes.rs.
#![allow(clippy::result_large_err)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ai_chain::api::TxState;
use ai_chain::read;
use ai_chain::register;
use ai_chain::wallet::{self, Wallet, WalletError};
use ai_keys::{Address, B32};
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::chain::{
    desk, hx, lock, now_ms, prepare_action, provider_view, refuse, signing_network, Action, ChainDesk, FAKE6529_LINE,
};
use crate::reply::{bad_request, error, json, Body, Reply};
use crate::routes::{read_body, Ctx};

/// How long a read of the wallet's balance, held credits and provider
/// record serves the page before the next one.
const VIEW_KEEP_MS: u64 = 15_000;
/// How often the setup asks where its transaction stands, and how long it
/// waits for one to be final.
const POLL: Duration = Duration::from_secs(15);
const WAIT_FINAL: Duration = Duration::from_secs(45 * 60);
/// How long the setup waits, after the authorization, for this computer
/// to serve on the network: it rereads the authorization every 15 s, and
/// a new onion service takes a minute or two.
const WAIT_SERVING: Duration = Duration::from_secs(240);

/// One step of the provider setup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Step {
    /// `authorization`, `provider` or `grant`.
    pub step: &'static str,
    /// `waiting`, `signing`, `sent`, `in_block`, `final`, `holds` (nothing
    /// to send), `signed` (the authorization) or `failed`.
    pub state: &'static str,
    pub op: Option<&'static str>,
    pub tx_id: Option<String>,
    pub height: Option<u64>,
    pub fee_paid: Option<String>,
}

/// Where the provider setup stands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Setup {
    pub running: bool,
    pub account: Option<String>,
    pub started_ms: u64,
    pub done_ms: u64,
    pub steps: Vec<Step>,
    pub problem: Option<String>,
}

/// A transaction the wallet sent.
#[derive(Clone, Debug)]
pub(crate) struct Sent {
    pub op: &'static str,
    pub tx_id: B32,
    pub max_fee: u128,
}

/// The wallet's file, the key while unlocked, and the setup's progress.
pub(crate) struct WalletDesk {
    path: Option<PathBuf>,
    unlocked: Mutex<Option<Arc<Wallet>>>,
    /// The last read of the wallet's state on the chain: when, for which
    /// address, and what it found.
    view: Mutex<Option<(u64, Address, Value)>>,
    setup: Mutex<Setup>,
    /// One create, import or unlock at a time: each runs PBKDF2.
    opening: tokio::sync::Mutex<()>,
}

impl WalletDesk {
    pub(crate) fn new(data_dir: Option<&Path>) -> WalletDesk {
        WalletDesk {
            path: data_dir.map(wallet::wallet_path),
            unlocked: Mutex::new(None),
            view: Mutex::new(None),
            setup: Mutex::new(Setup::default()),
            opening: tokio::sync::Mutex::new(()),
        }
    }

    /// The unlocked wallet's address, if one is unlocked. Nothing outside
    /// the desk holds the key: [`WalletDesk::sign`] signs while it holds the
    /// lock that locking takes, so no signature is made after a lock.
    pub(crate) fn unlocked(&self) -> Option<Address> {
        lock(&self.unlocked).as_ref().map(|w| w.address())
    }

    /// The unlocked wallet's signature over `digest`, while it is
    /// `account`'s.
    ///
    /// # Errors
    ///
    /// The wallet is locked, or another account's is unlocked.
    pub(crate) fn sign(&self, account: &Address, digest: &B32) -> Result<[u8; 65], String> {
        match lock(&self.unlocked).as_ref() {
            Some(w) if w.address() == *account => w.sign(digest),
            _ => Err("the chain wallet was locked".into()),
        }
    }

    fn path(&self) -> Result<PathBuf, Response<Body>> {
        self.path.clone().ok_or_else(|| {
            error(StatusCode::SERVICE_UNAVAILABLE, "no_data_folder", "this service has no data folder for a wallet")
        })
    }

    /// The wallet's address: the unlocked one's, else the file's.
    fn address(&self) -> Result<Option<Address>, WalletError> {
        if let Some(a) = self.unlocked() {
            return Ok(Some(a));
        }
        match &self.path {
            Some(p) => wallet::address_at(p),
            None => Ok(None),
        }
    }

    fn forget_view(&self) {
        *lock(&self.view) = None;
    }

    fn set_step(&self, i: usize, f: impl FnOnce(&mut Step)) {
        if let Some(s) = lock(&self.setup).steps.get_mut(i) {
            f(s);
        }
    }
}

fn wallet_error(e: WalletError) -> Response<Body> {
    match e {
        WalletError::NoWallet => error(StatusCode::NOT_FOUND, "no_wallet", e.to_string()),
        WalletError::Exists(_) => error(StatusCode::CONFLICT, "wallet_exists", e.to_string()),
        WalletError::WrongPassphrase => error(StatusCode::BAD_REQUEST, "wrong_passphrase", e.to_string()),
        WalletError::Refused(_) => bad_request(e.to_string()),
        WalletError::Damaged(_) | WalletError::Io(_) => {
            log::error!("chain wallet: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", e.to_string())
        }
    }
}

fn locked() -> Response<Body> {
    error(StatusCode::CONFLICT, "wallet_locked", "unlock the chain wallet with its passphrase first")
}

/// The chain's view of `account`: balance, held credits, provider record
/// and this computer's serving key in it, read at most every
/// [`VIEW_KEEP_MS`].
async fn chain_view(state: &crate::ApiState, d: &ChainDesk, account: &Address) -> Value {
    let now = now_ms();
    if let Some((t, a, v)) = lock(&d.wallet.view).as_ref() {
        if a == account && now.saturating_sub(*t) < VIEW_KEEP_MS {
            return v.clone();
        }
    }
    let api = d.api();
    let mut problems = Vec::new();
    let balance = read::balance(&api, account, &register::fake6529())
        .await
        .map_err(|e| problems.push(format!("the balance: {e}")))
        .ok();
    let held = api.held(account).await.map_err(|e| problems.push(format!("the held credits: {e}"))).ok();
    let provider = read::provider_of(&api, account)
        .await
        .map_err(|e| problems.push(format!("the provider record: {e}")))
        .ok()
        .and_then(|(r, p)| p.map(|p| (r, p)));
    let key = state.account.as_ref().and_then(|a| a.serving_key().ok()).map(|k| k.public());
    // A key's times count against the chain's clock, as its records were
    // read at the provider read's finalized block.
    let block_ms = provider.as_ref().map_or(now, |(r, _)| r.time_ms);
    let provider = provider.map(|(_, p)| p);
    // Whether the record holds this computer's offers and contact as they
    // are now, while the network runs here.
    let me = crate::chain::this_provider(state).ok();
    let current =
        provider.as_ref().zip(me.as_ref()).map(|(p, me)| register::provider_body(Some(&p.record), me).is_none());
    let contact: Option<Vec<String>> = me.as_ref().map(|me| {
        me.contact
            .iter()
            .map(|c| ai_net::Multiaddr::try_from(c.clone()).map(|m| m.to_string()).unwrap_or_else(|_| hx(c)))
            .collect()
    });
    let listed = provider
        .as_ref()
        .zip(key)
        .and_then(|(p, k)| p.keys.iter().find(|(_, s)| s.public_key == k).map(|(_, s)| s.clone()));
    let v = json!({
        "balance": balance.as_ref().map(|(_, b)| b.to_string()),
        "balanceText": balance.as_ref().map(|(_, b)| wallet::amount_text(*b)),
        "readAt": balance.as_ref().map(|(r, _)| json!({ "height": r.height, "timeMs": r.time_ms })),
        "proven": held.as_ref().map(|h| h.proven),
        "held": held.as_ref().map(|h| h.waiting.iter().map(|c| json!({
            "pendingId": hx(&c.pending_id), "amount": c.amount.to_string(),
            "amountText": wallet::amount_text(c.amount), "expiresMs": c.expires_ms,
        })).collect::<Vec<_>>()),
        "provider": provider.as_ref().map(|p| provider_view(p, block_ms)),
        "servingKey": key.map(|k| hx(&k)),
        "keyListed": listed.is_some(),
        "keyActiveFrom": listed.as_ref().map(|k| k.active_from),
        "keyActiveNow": listed.as_ref().is_some_and(|k| k.counts_at(block_ms)),
        "recordCurrent": current,
        "thisContact": contact,
        "chainProblem": if problems.is_empty() { None } else { Some(problems.join("; ")) },
    });
    *lock(&d.wallet.view) = Some((now, *account, v.clone()));
    v
}

/// `GET /ai/v1/chain/wallet`.
pub(crate) async fn view(ctx: &Ctx) -> Reply {
    let d = desk(ctx)?;
    let address = d.wallet.address().map_err(wallet_error)?;
    let mut v = json!({
        "exists": address.is_some(),
        "unlocked": d.wallet.unlocked().is_some(),
        "address": address.map(|a| a.to_string()),
        "minPassphrase": wallet::MIN_PASSPHRASE,
        "currencyLine": FAKE6529_LINE,
        "signProblem": signing_network(&d).err().map(|_| "the chain hasn't been read on the network the config names yet"),
        "setup": lock(&d.wallet.setup).clone(),
    });
    if let Some(account) = address {
        let nid = *ctx.state.grant_network().id();
        let online = ctx.state.network();
        v["authorized"] =
            json!(ctx.state.account.as_ref().is_some_and(|a| a.authorized(&nid, &account, online.as_deref())));
        if let (Value::Object(o), Value::Object(c)) = (&mut v, chain_view(&ctx.state, &d, &account).await) {
            o.extend(c);
        }
    }
    Ok(json(StatusCode::OK, &v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenBody {
    passphrase: String,
    #[serde(default)]
    secret: Option<String>,
}

/// How an open makes the wallet: from its path, the passphrase and the
/// secret an import sends.
type Opener = fn(&Path, &str, Option<&str>) -> Result<Wallet, WalletError>;

/// Opens or makes the wallet with `how`, off the async threads since
/// PBKDF2 takes a while, and keeps it unlocked.
async fn open_with(ctx: &Ctx, req: Request<Incoming>, what: &'static str, how: Opener) -> Reply {
    let d = desk(ctx)?;
    let path = d.wallet.path()?;
    // The request's bytes and the strings parsed from them are wiped once
    // used, or when the request is dropped. The HTTP layer's own buffers
    // aren't, nor are the copies serde makes while it parses.
    let raw = Zeroizing::new(read_body(req, 8 << 10).await?.to_vec());
    let b: OpenBody = serde_json::from_slice(&raw).map_err(|_| bad_request("bad wallet request: send {passphrase}"))?;
    let (pass, secret) = (Zeroizing::new(b.passphrase), b.secret.map(Zeroizing::new));
    drop(raw);
    let _one = d.wallet.opening.lock().await;
    let w = tokio::task::spawn_blocking(move || how(&path, &pass, secret.as_ref().map(|s| s.as_str())))
        .await
        .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", e.to_string()))?
        .map_err(wallet_error)?;
    let address = w.address();
    *lock(&d.wallet.unlocked) = Some(Arc::new(w));
    d.wallet.forget_view();
    log::info!("chain wallet: {what} {address}");
    Ok(json(StatusCode::OK, &json!({ "address": address.to_string(), "unlocked": true })))
}

/// `POST /ai/v1/chain/wallet/create`.
pub(crate) async fn create(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    open_with(ctx, req, "made", |p, pass, _| Wallet::create(p, pass)).await
}

/// `POST /ai/v1/chain/wallet/import`.
pub(crate) async fn import(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    open_with(ctx, req, "imported", |p, pass, secret| match secret {
        Some(s) => Wallet::import(p, s, pass),
        None => Err(WalletError::Refused("an import sends {secret, passphrase}".into())),
    })
    .await
}

/// `POST /ai/v1/chain/wallet/unlock`.
pub(crate) async fn unlock(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    open_with(ctx, req, "unlocked", |p, pass, _| Wallet::unlock(p, pass)).await
}

/// `POST /ai/v1/chain/wallet/lock`. An open still running finishes first,
/// so the wallet is locked when this answers.
pub(crate) async fn lock_wallet(ctx: &Ctx) -> Reply {
    let d = desk(ctx)?;
    let _one = d.wallet.opening.lock().await;
    if lock(&d.wallet.unlocked).take().is_some() {
        log::info!("chain wallet: locked");
    }
    Ok(json(StatusCode::OK, &json!({ "unlocked": false })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendBody {
    action: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    amount: Option<String>,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    days: Option<u64>,
    #[serde(default)]
    hours: Option<u64>,
}

/// Drafts `a` for `account`, signs it with the wallet while that is still
/// unlocked, and sends it.
pub(crate) async fn send_one(
    state: &crate::ApiState,
    d: &ChainDesk,
    account: &Address,
    a: &Action,
) -> Result<Sent, Response<Body>> {
    let account = *account;
    let (prepared, op) = prepare_action(state, d, a, &account).await?;
    let sig = d.wallet.sign(&account, &prepared.tx_id).map_err(|e| error(StatusCode::CONFLICT, "wallet_locked", e))?;
    let signed = prepared.signed(&account, &sig).map_err(refuse)?;
    // An opening is noted before it goes out: a submit whose answer is lost
    // may still have reached the chain, and the book follows it by its txId.
    d.note_body(op, &prepared.tx.body, &account, &prepared.tx_id, false);
    let id = match d.api().submit(&signed).await {
        Ok(id) => id,
        Err(e) => {
            if let ai_chain::api::ApiError::Refused { .. } = e {
                d.note_refused(&prepared.tx_id, &e.to_string());
            }
            return Err(refuse(e.to_string()));
        }
    };
    if id != prepared.tx_id {
        return Err(refuse("the node took the transaction under another txId"));
    }
    log::info!("chain wallet: sent {op} for {account}, txId {}", hx(&id));
    d.wallet.forget_view();
    d.note_body(op, &prepared.tx.body, &account, &id, true);
    Ok(Sent { op, tx_id: id, max_fee: prepared.tx.header.max_fee })
}

/// `POST /ai/v1/chain/wallet/send`.
pub(crate) async fn send(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let d = desk(ctx)?;
    let raw = read_body(req, 16 << 10).await?;
    let b: SendBody = serde_json::from_slice(&raw).map_err(|e| bad_request(format!("bad send request: {e}")))?;
    let account = d.wallet.unlocked().ok_or_else(locked)?;
    let a = Action {
        action: b.action,
        model: b.model,
        to: b.to,
        amount: b.amount,
        channel: b.channel,
        days: b.days,
        hours: b.hours,
    };
    let sent = send_one(&ctx.state, &d, &account, &a).await?;
    Ok(json(
        StatusCode::OK,
        &json!({
            "op": sent.op, "txId": hx(&sent.tx_id), "maxFee": sent.max_fee.to_string(),
            "maxFeeText": wallet::amount_text(sent.max_fee), "currencyLine": FAKE6529_LINE,
        }),
    ))
}

/// `POST /ai/v1/chain/wallet/provider`: starts the setup, or answers where
/// the one running stands.
pub(crate) async fn provider(ctx: &Ctx) -> Reply {
    let d = desk(ctx)?;
    let account = d.wallet.unlocked().ok_or_else(locked)?;
    signing_network(&d)?;
    {
        let mut s = lock(&d.wallet.setup);
        if s.running {
            return Ok(json(StatusCode::ACCEPTED, &*s));
        }
        let step = |name| Step { step: name, state: "waiting", op: None, tx_id: None, height: None, fee_paid: None };
        *s = Setup {
            running: true,
            account: Some(account.to_string()),
            started_ms: now_ms(),
            done_ms: 0,
            steps: vec![step("authorization"), step("provider"), step("grant")],
            problem: None,
        };
    }
    let (state, desk) = (ctx.state.clone(), d.clone());
    tokio::spawn(async move {
        let r = run_setup(&state, &desk, &account).await;
        let mut s = lock(&desk.wallet.setup);
        s.running = false;
        s.done_ms = now_ms();
        if let Err(e) = r {
            log::warn!("chain wallet: the provider setup stopped: {e}");
            if let Some(step) = s.steps.iter_mut().find(|st| !matches!(st.state, "final" | "holds" | "signed")) {
                step.state = "failed";
            }
            s.problem = Some(e);
        } else {
            log::info!("chain wallet: the provider setup is done");
        }
        drop(s);
        desk.wallet.forget_view();
    });
    let s = lock(&d.wallet.setup).clone();
    Ok(json(StatusCode::ACCEPTED, &s))
}

/// The error code and message of a refusal.
pub(crate) async fn refusal(r: Response<Body>) -> (String, String) {
    use http_body_util::BodyExt;
    let code = r.extensions().get::<crate::metrics::ErrorCode>().map(|c| c.0.clone()).unwrap_or_default();
    let bytes = r.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
    let message = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(String::from))
        .unwrap_or_else(|| format!("refused ({code})"));
    (code, message)
}

/// The authorization, the provider record and the grant, in order, each
/// signed while the wallet is still `account`'s and unlocked.
async fn run_setup(state: &crate::ApiState, d: &ChainDesk, account: &Address) -> Result<(), String> {
    let account = *account;
    d.wallet.set_step(0, |s| s.state = "signing");
    let desk = state.account.as_ref().ok_or("this service has no data folder for its serving key")?;
    let nid = *state.grant_network().id();
    let signed =
        desk.authorize_with(&nid, &account, state.network().as_deref(), |digest| d.wallet.sign(&account, digest))?;
    d.wallet.set_step(0, |s| s.state = if signed { "signed" } else { "holds" });
    // The network serves, and its document gives the addresses the record
    // names, only once it has read the new authorization.
    wait_serving(state).await;
    for (i, action) in [(1, "provider"), (2, "grant")] {
        // A wallet locked meanwhile signs nothing more.
        if d.wallet.unlocked() != Some(account) {
            return Err("the wallet was locked".into());
        }
        d.wallet.set_step(i, |s| s.state = "signing");
        match send_one(state, d, &account, &Action::bare(action)).await {
            Ok(sent) => {
                d.wallet.set_step(i, |s| {
                    s.state = "sent";
                    s.op = Some(sent.op);
                    s.tx_id = Some(hx(&sent.tx_id));
                });
                wait_final(d, i, &sent.tx_id).await?;
            }
            Err(r) => {
                let (code, message) = refusal(r).await;
                if code == "chain_holds_it" {
                    d.wallet.set_step(i, |s| s.state = "holds");
                    continue;
                }
                return Err(message);
            }
        }
    }
    Ok(())
}

/// Waits, for at most [`WAIT_SERVING`], until this computer serves on the
/// network with an address to give: its onion address or an announced
/// one. The provider draft then says why when it still can't.
async fn wait_serving(state: &crate::ApiState) {
    let start = tokio::time::Instant::now();
    while start.elapsed() < WAIT_SERVING {
        let Some(net) = state.network() else { return };
        let st = net.status();
        if st.serving.state == ai_net::status::ServingState::On
            && (st.transport.onion.is_some() || !st.announce.is_empty())
        {
            return;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// Waits until transaction `id` of step `i` is final.
async fn wait_final(d: &ChainDesk, i: usize, id: &B32) -> Result<(), String> {
    let start = tokio::time::Instant::now();
    loop {
        match d.api().tx(id).await {
            Ok(TxState::Final { height, code, name, detail, fee_paid }) => {
                d.wallet.set_step(i, |s| {
                    s.height = Some(height);
                    s.fee_paid = Some(fee_paid.to_string());
                    s.state = if code == 0 { "final" } else { "failed" };
                });
                if code == 0 {
                    return Ok(());
                }
                return Err(format!("{} failed on the chain: {name} ({code:#06x}, detail {detail})", hx(id)));
            }
            Ok(TxState::Failed { height, code, name, detail, fee_paid }) => {
                d.wallet.set_step(i, |s| {
                    s.height = Some(height);
                    s.fee_paid = Some(fee_paid.to_string());
                    s.state = "failed";
                });
                return Err(format!("{} failed on the chain: {name} ({code:#06x}, detail {detail})", hx(id)));
            }
            Ok(TxState::InBlock { height, .. }) => d.wallet.set_step(i, |s| {
                s.state = "in_block";
                s.height = Some(height);
            }),
            // Still in the pool, or the API missed one ask: wait on.
            Ok(TxState::Pending) => {}
            Err(e) => log::info!("chain wallet: asking for {}: {e}", hx(id)),
        }
        if start.elapsed() > WAIT_FINAL {
            return Err(format!("{} isn't final after {} minutes", hx(id), WAIT_FINAL.as_secs() / 60));
        }
        tokio::time::sleep(POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_desk_has_no_wallet_and_says_why_it_cant_send() {
        let w = WalletDesk::new(None);
        assert_eq!(w.address(), Ok(None));
        assert!(w.unlocked().is_none());
        assert_eq!(w.path().unwrap_err().status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(locked().status(), StatusCode::CONFLICT);
    }

    #[test]
    fn errors_have_their_codes() {
        let status = |e| wallet_error(e).status();
        assert_eq!(status(WalletError::NoWallet), StatusCode::NOT_FOUND);
        assert_eq!(status(WalletError::Exists(Address([1; 20]))), StatusCode::CONFLICT);
        assert_eq!(status(WalletError::WrongPassphrase), StatusCode::BAD_REQUEST);
        assert_eq!(status(WalletError::Io("x".into())), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[tokio::test]
    async fn a_refusal_gives_its_code_and_message() {
        let (code, message) = refusal(crate::chain::holds_it("held already")).await;
        assert_eq!(code, "chain_holds_it");
        assert_eq!(message, "held already");
    }
}
