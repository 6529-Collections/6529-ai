//! The champions' routes, owner-only as every `/ai/` route is.
//!
//! | Route | Does |
//! | --- | --- |
//! | `GET /ai/v1/champions` | Every champion here, the network's models it can think with, and what runs here: IPFS, sessions, the chain's champion operations |
//! | `POST /ai/v1/champions` | `{name, passphrase, charter, everyMinutes, model, founder}`: makes a champion with a new wallet, unlocked and running |
//! | `GET /ai/v1/champions/{address}` | One champion: its charter, state, balance, stores and newest log lines |
//! | `POST /ai/v1/champions/{address}/{act}` | The founder's controls, below |
//!
//! The controls: `unlock` `{passphrase}` starts it; `stop` locks its key;
//! `pause` and `resume`; `wake` wakes it now; `charter` `{name, charter}`
//! and `settings` `{everyMinutes, model, founder}` change it; `withdraw`
//! `{amount}`, a number or `all`, sends its money to the founder; `fund`
//! `{amount}` sends money from this computer's chain wallet; `claim` takes
//! what the chain holds for it; `store-key` `{store, passphrase}` shows an
//! encrypted store's key; `chain` sends its CHAMPION_CREATE, once the
//! chain runs it, from this computer's chain wallet under the founder's
//! identity. `settings` also takes `identity` and `founderIdentity`. Once
//! the champion is on the chain, `pause`, `resume` and `charter` send a
//! CHAMPION_UPDATE too. `identity` sends the champion's own
//! IDENTITY_CREATE from its wallet, so it becomes an identity whose one
//! wallet is its own; identities the chain binds the wallets to are found
//! and kept without one.

// Handlers return a response either way; see routes.rs.
#![allow(clippy::result_large_err)]

use std::sync::Arc;

use ai_chain::champion as cc;
use ai_chain::tx::Body;
use ai_chain::wallet::{amount_text, parse_amount};
use ai_keys::{Address, B32};
use hyper::body::Incoming;
use hyper::{Request, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};

use super::charter::Charter;
use super::knowledge::StoreDir;
use super::{check_every, check_model, send_body, view, Champion, LogEntry, NewChampion, RunState};
use crate::chain::{hx, now_ms};
use crate::reply::{bad_request, error, json, Reply};
use crate::routes::{read_body, Ctx};

fn not_here() -> hyper::Response<crate::reply::Body> {
    error(StatusCode::NOT_FOUND, "no_champion", "no champion with that address on this computer")
}

fn locked() -> hyper::Response<crate::reply::Body> {
    error(StatusCode::CONFLICT, "champion_locked", "unlock the champion with its passphrase first")
}

fn refused(e: impl Into<String>) -> hyper::Response<crate::reply::Body> {
    error(StatusCode::CONFLICT, "champion_refused", e)
}

fn champion_of(ctx: &Ctx, address: &str) -> Result<Arc<Champion>, hyper::Response<crate::reply::Body>> {
    let a = Address::parse(address).map_err(|_| not_here())?;
    ctx.state.champions.get(&a).ok_or_else(not_here)
}

/// `GET /ai/v1/champions`.
pub(crate) async fn list(ctx: &Ctx) -> Reply {
    let st = &ctx.state;
    let now = now_ms();
    let models: Vec<Value> = st
        .network()
        .map(|n| {
            n.models()
                .into_iter()
                .filter(|m| m.modality == "chat")
                .map(|m| json!({ "id": m.id, "name": m.name, "providers": m.providers, "free": m.prices.is_free() }))
                .collect()
        })
        .unwrap_or_default();
    let ops = st.chain().map(|d| d.ops()).unwrap_or_default();
    Ok(json(
        StatusCode::OK,
        &json!({
            "champions": st.champions.all().iter().map(|c| view(c, now)).collect::<Vec<_>>(),
            "problem": st.champions.problem(),
            "network": st.network().is_some(),
            "models": models,
            "ipfs": st.offers.ipfs().is_some(),
            "sessions": super::wake::reads_in_session(st),
            "chain": {
                "on": st.chain().is_some(),
                "champions": ops.contains(&cc::ids::CHAMPION_CREATE),
                "roots": ops.contains(&cc::ids::STORE_ROOT_SET),
                "updates": ops.contains(&cc::ids::CHAMPION_UPDATE),
                "identities": ops.contains(&cc::IDENTITY_CREATE),
                "channels": ops.contains(&0x1010),
            },
            "limits": {
                "champions": super::MAX_CHAMPIONS, "minEvery": super::MIN_EVERY, "maxEvery": super::MAX_EVERY,
                "sources": super::charter::MAX_SOURCES, "stores": super::charter::MAX_STORES,
            },
            "dataFolder": st.data_dir.is_some(),
        }),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateBody {
    name: String,
    passphrase: String,
    charter: Charter,
    every_minutes: u32,
    model: String,
    #[serde(default)]
    founder: Option<String>,
}

/// `POST /ai/v1/champions`.
pub(crate) async fn create(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let raw = zeroize::Zeroizing::new(read_body(req, 64 << 10).await?.to_vec());
    let b: CreateBody = serde_json::from_slice(&raw).map_err(|e| bad_request(format!("bad champion: {e}")))?;
    let founder = match b.founder.filter(|f| !f.trim().is_empty()) {
        Some(f) => Some(f),
        // The founder's address defaults to this computer's chain wallet.
        None => ctx.state.chain().and_then(|d| {
            d.settings().data_dir.as_deref().and_then(|dir| {
                ai_chain::wallet::address_at(&ai_chain::wallet::wallet_path(dir)).ok().flatten().map(|a| a.to_string())
            })
        }),
    };
    let c = ctx
        .state
        .champions
        .create(NewChampion {
            name: b.name,
            passphrase: b.passphrase,
            charter: b.charter,
            every_minutes: b.every_minutes,
            model: b.model,
            founder,
        })
        .await
        .map_err(bad_request)?;
    Ok(json(StatusCode::CREATED, &view(&c, now_ms())))
}

/// `GET /ai/v1/champions/{address}`.
pub(crate) async fn one(ctx: &Ctx, address: &str) -> Reply {
    let c = champion_of(ctx, address)?;
    let mut v = view(&c, now_ms());
    let f = c.snapshot();
    let stores: Vec<Value> = f
        .charter
        .stores
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let i = i as u8;
            match StoreDir::new(&c.dir, i).load(i, &s.name, s.encrypted) {
                Ok(b) => json!({
                    "index": i, "name": s.name, "encrypted": s.encrypted, "version": b.version, "root": b.root,
                    "size": b.size, "publishedMs": b.published_ms, "documents": b.docs.len(), "raw": b.raw.len(),
                    "logDays": b.log.len(), "waiting": b.dirty,
                    "newest": b.docs.iter().rev().take(8).map(|d| json!({ "path": d.path, "title": d.title, "addedMs": d.added_ms })).collect::<Vec<_>>(),
                    "manifestSha256": b.manifest_sha256,
                }),
                Err(e) => json!({ "index": i, "name": s.name, "encrypted": s.encrypted, "problem": e }),
            }
        })
        .collect();
    v["stores"] = json!(stores);
    v["log"] = json!(c.log_tail(100));
    v["wallet"] = super::wake::balance(&ctx.state, &c).await;
    // The identities the chain binds the champion's wallet and this
    // computer's wallet to, kept once found.
    learn_identities(&ctx.state, &c).await;
    let f = c.snapshot();
    v["identity"] = json!(f.identity);
    v["founderIdentity"] = json!(f.founder_identity);
    v["onChain"] = on_chain(&ctx.state, &f).await;
    v["level"] = level_view(&ctx.state, &f).await;
    Ok(json(StatusCode::OK, &v))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ActBody {
    #[serde(default)]
    passphrase: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    charter: Option<Charter>,
    #[serde(default)]
    every_minutes: Option<u32>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    founder: Option<String>,
    #[serde(default)]
    amount: Option<String>,
    #[serde(default)]
    store: Option<u8>,
    #[serde(default)]
    identity: Option<String>,
    #[serde(default)]
    founder_identity: Option<String>,
}

/// `POST /ai/v1/champions/{address}/{act}`.
pub(crate) async fn act(req: Request<Incoming>, ctx: &Ctx, address: &str, what: &str) -> Reply {
    let c = champion_of(ctx, address)?;
    let raw = zeroize::Zeroizing::new(read_body(req, 64 << 10).await?.to_vec());
    let b: ActBody = if raw.iter().all(u8::is_ascii_whitespace) {
        ActBody::default()
    } else {
        serde_json::from_slice(&raw).map_err(|e| bad_request(format!("bad request: {e}")))?
    };
    let st = &ctx.state;
    let founder_note = |text: String| c.note(0, "founder", text);
    match what {
        "unlock" => {
            let pass = b.passphrase.ok_or_else(|| bad_request("send {passphrase}"))?;
            st.champions.unlock(&c, pass).await.map_err(|e| error(StatusCode::BAD_REQUEST, "wrong_passphrase", e))?;
            c.change(|f| f.state = RunState::Running).map_err(refused)?;
            founder_note("Unlocked and started it.".into());
        }
        "stop" => {
            c.set_key(None);
            c.change(|f| f.state = RunState::Stopped).map_err(refused)?;
            founder_note("Stopped it and locked its key.".into());
        }
        "pause" => {
            c.change(|f| f.state = RunState::Paused).map_err(refused)?;
            founder_note("Paused it.".into());
            chain_update(st, &c, cc::SET_PAUSED, 1).await;
        }
        "resume" => {
            if !c.unlocked() {
                return Err(locked());
            }
            c.change(|f| f.state = RunState::Running).map_err(refused)?;
            founder_note("Resumed it.".into());
            chain_update(st, &c, cc::SET_PAUSED, 0).await;
        }
        "wake" => {
            if !c.unlocked() {
                return Err(locked());
            }
            c.wake_now.store(true, std::sync::atomic::Ordering::Relaxed);
            founder_note("Asked it to wake now.".into());
        }
        "charter" => {
            let next = b.charter.ok_or_else(|| bad_request("send {charter}"))?;
            let f = c.snapshot();
            let name = b.name.map(|n| n.trim().to_string()).unwrap_or(f.name.clone());
            next.check(&name).map_err(bad_request)?;
            f.charter.keeps_stores(&next).map_err(bad_request)?;
            let sha = ai_keys::hex::encode(&next.hash(&name));
            if sha == f.charter_sha256 {
                return Err(bad_request("the charter is the same as before"));
            }
            let v = c
                .change(|f| {
                    f.charter = next;
                    f.name = name;
                    f.charter_version += 1;
                    f.charter_sha256 = sha.clone();
                    f.charter_version
                })
                .map_err(refused)?;
            founder_note(format!("Changed the charter to version {v}, SHA-256 {sha}."));
            chain_update(st, &c, cc::SET_CHARTER | cc::SET_CAP, 0).await;
        }
        "settings" => {
            if let Some(m) = b.every_minutes {
                check_every(m).map_err(bad_request)?;
            }
            if let Some(m) = &b.model {
                check_model(m).map_err(bad_request)?;
            }
            if let Some(a) = b.founder.as_deref().filter(|a| !a.trim().is_empty()) {
                Address::parse(a.trim()).map_err(|e| bad_request(format!("founder: {e}")))?;
            }
            let identity = match b.identity.as_deref().filter(|s| !s.trim().is_empty()) {
                Some(s) => Some(super::check_identity(s).map_err(bad_request)?),
                None => None,
            };
            let founder_identity = match b.founder_identity.as_deref().filter(|s| !s.trim().is_empty()) {
                Some(s) => Some(super::check_identity(s).map_err(bad_request)?),
                None => None,
            };
            if identity.is_some() && c.snapshot().chain_create_tx.is_some() {
                return Err(refused("it is on the chain already under its identity"));
            }
            c.change(|f| {
                if let Some(m) = b.every_minutes {
                    f.every_minutes = m;
                }
                if let Some(m) = &b.model {
                    f.model = m.trim().to_string();
                }
                if let Some(a) = &b.founder {
                    f.founder = Some(a.trim().to_ascii_lowercase()).filter(|a| !a.is_empty());
                }
                if identity.is_some() {
                    f.identity = identity.clone();
                }
                if founder_identity.is_some() {
                    f.founder_identity = founder_identity.clone();
                }
            })
            .map_err(refused)?;
            let f = c.snapshot();
            founder_note(format!(
                "Set a wake every {} minutes, the model {}, withdrawals to {}.",
                f.every_minutes,
                f.model,
                f.founder.as_deref().unwrap_or("no one yet")
            ));
        }
        "withdraw" => {
            if !c.unlocked() {
                return Err(locked());
            }
            let f = c.snapshot();
            let to = f.founder.as_deref().ok_or_else(|| refused("set the founder's address first"))?;
            let to = Address::parse(to).map_err(|e| refused(format!("founder: {e}")))?;
            let text = b.amount.ok_or_else(|| bad_request("send {amount}: a number, or \"all\""))?;
            let d = st.chain().ok_or_else(|| refused("the 6529 chain is off on this computer"))?;
            let amount = if text.trim() == "all" {
                let (_, bal) = ai_chain::read::balance(&d.api(), &c.address, &ai_chain::register::fake6529())
                    .await
                    .map_err(|e| refused(format!("the balance: {e}")))?;
                // All but the most fee this computer lets a transaction name.
                bal.checked_sub(d.settings().max_fee).filter(|a| *a > 0).ok_or_else(|| refused("too little to withdraw"))?
            } else {
                parse_amount(text.trim()).map_err(|e| bad_request(format!("amount {e}")))?
            };
            let body = transfer(&to, amount);
            let s = send_body(st, &c, &[0; 32], body, amount, None).await.map_err(refused)?;
            c.note_entry(LogEntry {
                t: now_ms(),
                wake: 0,
                kind: "founder".into(),
                text: format!("Withdrew {} $fake6529 to the founder, {to}.", amount_text(amount)),
                tx_id: Some(hx(&s.tx_id)),
                cid: None,
                amount: Some(amount_text(amount)),
            });
        }
        "fund" => {
            let d = st.chain().ok_or_else(|| refused("the 6529 chain is off on this computer"))?;
            let from = d.wallet.unlocked().ok_or_else(|| refused("unlock this computer's chain wallet first"))?;
            let amount = b.amount.ok_or_else(|| bad_request("send {amount}"))?;
            let a = crate::chain::Action {
                action: "transfer".into(),
                to: Some(c.address.to_string()),
                amount: Some(amount.clone()),
                ..crate::chain::Action::default()
            };
            let s = crate::chain_wallet::send_one(st, &d, &from, &a).await?;
            c.note_entry(LogEntry {
                t: now_ms(),
                wake: 0,
                kind: "founder".into(),
                text: format!("Sent it {amount} $fake6529 from this computer's wallet, {from}."),
                tx_id: Some(hx(&s.tx_id)),
                cid: None,
                amount: Some(amount),
            });
        }
        "claim" => {
            if !c.unlocked() {
                return Err(locked());
            }
            let d = st.chain().ok_or_else(|| refused("the 6529 chain is off on this computer"))?;
            let held = d.api().held(&c.address).await.map_err(|e| refused(e.to_string()))?;
            if held.waiting.is_empty() {
                return Err(refused("the chain holds nothing for it"));
            }
            let body = Body::PendingClaim { pending_ids: crate::chain::claim_ids(&held) };
            let s = send_body(st, &c, &[0; 32], body, 0, None).await.map_err(refused)?;
            c.note_entry(LogEntry {
                t: now_ms(),
                wake: 0,
                kind: "claim".into(),
                text: "Claimed what the chain held for it.".into(),
                tx_id: Some(hx(&s.tx_id)),
                cid: None,
                amount: None,
            });
        }
        "store-key" => {
            let i = b.store.ok_or_else(|| bad_request("send {store, passphrase}"))?;
            let f = c.snapshot();
            match f.charter.stores.get(usize::from(i)) {
                Some(s) if s.encrypted => {}
                Some(_) => return Err(bad_request("that store is public: it has no key")),
                None => return Err(bad_request("no such store")),
            }
            let pass = b.passphrase.ok_or_else(|| bad_request("send {store, passphrase}"))?;
            let w = st
                .champions
                .open_wallet(&c, pass)
                .await
                .map_err(|e| error(StatusCode::BAD_REQUEST, "wrong_passphrase", e))?;
            let key = super::wake::store_key(&w, i);
            founder_note(format!("Showed the key of store {i}."));
            return Ok(json(
                StatusCode::OK,
                &json!({ "store": i, "cipher": super::knowledge::CIPHER, "key": ai_keys::hex::encode(key.as_slice()) }),
            ));
        }
        "identity" => {
            if !c.unlocked() {
                return Err(locked());
            }
            learn_identities(st, &c).await;
            if c.snapshot().identity.is_some() {
                return Err(refused("it has an identity already"));
            }
            let body = Body::IdentityCreate { legacy_id: None, handle: String::new(), profile_doc_cid: Vec::new() };
            let s = send_body(st, &c, &[0; 32], body, 0, None).await.map_err(refused)?;
            let id = hx(&cc::identity_of_create(&s.tx_id));
            c.change(|f| f.identity = Some(id.clone())).map_err(refused)?;
            c.note_entry(LogEntry {
                t: now_ms(),
                wake: 0,
                kind: "founder".into(),
                text: format!("Sent its IDENTITY_CREATE from its own wallet: its identity is {id} once that lands."),
                tx_id: Some(hx(&s.tx_id)),
                cid: None,
                amount: None,
            });
        }
        "chain" => {
            if !c.unlocked() {
                return Err(locked());
            }
            learn_identities(st, &c).await;
            let f = c.snapshot();
            if f.chain_create_tx.is_some() {
                return Err(refused("it was put on the chain already"));
            }
            let s = send_create(st, &c).await.map_err(refused)?;
            let tx = hx(&s.tx_id);
            c.change(|f| f.chain_create_tx = Some(tx.clone())).map_err(refused)?;
            c.note_entry(LogEntry {
                t: now_ms(),
                wake: 0,
                kind: "founder".into(),
                text: "Sent its CHAMPION_CREATE from this computer's chain wallet, under the founder's identity."
                    .into(),
                tx_id: Some(tx),
                cid: None,
                amount: None,
            });
        }
        other => {
            return Err(bad_request(format!(
                "{other:?}: unlock, stop, pause, resume, wake, charter, settings, withdraw, fund, claim, store-key, identity or chain"
            )))
        }
    }
    Ok(json(StatusCode::OK, &view(&c, now_ms())))
}

fn transfer(to: &Address, amount: u128) -> Body {
    Body::BalanceTransfer {
        asset_id: ai_chain::register::fake6529(),
        amount,
        recipient_kind: ai_chain::records::HOLDER_ADDRESS,
        recipient: ai_chain::tx::address_word(to),
        memo: None,
    }
}

/// The chain's Champion record of this champion, read at the finalized
/// block: its founder, whether its charter hash is this charter's, its
/// cap, what it sent that day, its pause and its freeze. Null while the
/// chain is off, runs no champions, or holds no record of it.
async fn on_chain(st: &crate::ApiState, f: &super::ChampionFile) -> Value {
    let (Some(d), Some(id)) = (st.chain(), super::identity(f)) else { return Value::Null };
    if !d.ops().contains(&cc::ids::CHAMPION_CREATE) {
        return Value::Null;
    }
    match d.api().state(&cc::champion_key(&id)).await {
        Ok((read, Some(v))) => match cc::ChampionRecord::decode(&v) {
            Ok(r) => json!({
                "founder": hx(&r.founder),
                "charterMatches": f.charter.hash(&f.name) == r.charter_hash,
                "dailyCap": amount_text(r.daily_out_cap),
                "leftToday": amount_text(r.left_at(read.time_ms)),
                "paused": r.paused != 0,
                "frozen": r.frozen_at(read.time_ms),
                "frozenSinceMs": r.frozen_since_ms,
                "clearAtMs": r.clear_at_ms,
                "readAt": { "height": read.height, "timeMs": read.time_ms },
            }),
            Err(e) => json!({ "problem": format!("the record doesn't read: {e}") }),
        },
        Ok((_, None)) => json!({ "problem": "the chain holds no champion record under its identity" }),
        Err(e) => json!({ "problem": e.to_string() }),
    }
}

/// The identity the chain binds `wallet` to, read at the head block.
async fn bound_identity(api: &ai_chain::api::ChainApi, wallet: &Address) -> Option<B32> {
    match api.state_head(&cc::address_binding_key(wallet)).await {
        Ok((_, Some(v))) => cc::bound_identity(&v).ok(),
        _ => None,
    }
}

/// Fills in the champion's identity and the founder's from the chain,
/// where the founder named neither: the identity the champion's wallet is
/// bound to, and the one this computer's chain wallet is bound to.
async fn learn_identities(st: &crate::ApiState, c: &Champion) {
    let Some(d) = st.chain() else { return };
    let f = c.snapshot();
    let api = d.api();
    let mine = if f.identity.is_none() { bound_identity(&api, &c.address).await } else { None };
    let founder_wallet = d
        .settings()
        .data_dir
        .as_deref()
        .and_then(|dir| ai_chain::wallet::address_at(&ai_chain::wallet::wallet_path(dir)).ok().flatten());
    let founder = match (&f.founder_identity, founder_wallet) {
        (None, Some(w)) => bound_identity(&api, &w).await,
        _ => None,
    };
    if mine.is_some() || founder.is_some() {
        let _ = c.change(|f| {
            if let Some(id) = mine {
                f.identity = Some(hx(&id));
            }
            if let Some(id) = founder {
                f.founder_identity = Some(hx(&id));
            }
        });
    }
}

/// The champion's level as the chain computes it, when the node gives the
/// read and the champion has an identity: its REP, TDH, the value the
/// freeze tests, its level and its freeze. Null otherwise.
async fn level_view(st: &crate::ApiState, f: &super::ChampionFile) -> Value {
    let (Some(d), Some(id)) = (st.chain(), super::identity(f)) else { return Value::Null };
    match d.api().level(&id).await {
        Ok(Some(v)) => v,
        Ok(None) => Value::Null,
        Err(e) => json!({ "problem": e.to_string() }),
    }
}

/// Sends `body` from this computer's chain wallet, the founder's bound
/// wallet, under the founder's identity.
async fn send_as_founder(st: &crate::ApiState, f: &super::ChampionFile, body: Body) -> Result<super::Sent, String> {
    let d = st.chain().ok_or("the 6529 chain is off on this computer")?;
    let wallet = d.wallet.unlocked().ok_or("unlock this computer's chain wallet, the founder's, first")?;
    let founder = super::founder_identity(f).ok_or("name the founder's identity first")?;
    let network = crate::chain::signing_network(&d).map_err(|_| "the chain hasn't been read yet".to_string())?;
    let api = d.api();
    let (_, ops, currency) = api.ops().await.map_err(|e| format!("the chain's operations: {e}"))?;
    if currency != ai_chain::register::fake6529() {
        return Err("the chain's currency isn't $fake6529".into());
    }
    let op = body.op_name();
    if !ops.contains(&body.op_type()) {
        return Err(format!("the chain's rule version doesn't run {op} yet"));
    }
    let limits = ai_chain::register::Limits { max_fee: d.settings().max_fee, ..Default::default() };
    let prepared = ai_chain::register::prepare_as(&api, &network, &wallet, &founder, body, limits).await?;
    let sig = d.wallet.sign(&wallet, &prepared.tx_id)?;
    let signed = prepared.signed(&wallet, &sig)?;
    let id = api.submit(&signed).await.map_err(|e| e.to_string())?;
    if id != prepared.tx_id {
        return Err("the node took the transaction under another txId".into());
    }
    Ok(super::Sent { op, tx_id: id, max_fee: prepared.tx.header.max_fee })
}

/// CHAMPION_CREATE: the founder marks the champion's identity, with the
/// charter's SHA-256, its daily cap, and the consent the champion's
/// wallet signs here.
async fn send_create(st: &crate::ApiState, c: &Champion) -> Result<super::Sent, String> {
    let f = c.snapshot();
    let champion = super::identity(&f)
        .ok_or("name the champion's identity first: the identity its wallet is the one wallet of")?;
    let founder = super::founder_identity(&f).ok_or("name the founder's identity first")?;
    let d = st.chain().ok_or("the 6529 chain is off on this computer")?;
    let network = crate::chain::signing_network(&d).map_err(|_| "the chain hasn't been read yet".to_string())?;
    let caps = f.charter.check(&f.name)?;
    let charter_hash = f.charter.hash(&f.name);
    // The chain marks only an identity whose wallet has signed there, so
    // no credit to the champion is held.
    let held = d.api().held(&c.address).await.map_err(|e| format!("whether its wallet has signed: {e}"))?;
    if !held.proven {
        return Err("its wallet hasn't signed on the chain yet: fund it, and it signs when it claims the funds".into());
    }
    let w = c.wallet().ok_or("the champion's key is locked")?;
    let consent = w.sign(&cc::consent_digest(&network, &champion, &founder, &charter_hash, caps.daily))?;
    let body = Body::ChampionCreate { champion, charter_hash, daily_out_cap: caps.daily, consent: consent.to_vec() };
    send_as_founder(st, &f, body).await
}

/// CHAMPION_UPDATE of the fields `fields` names, once the champion is on
/// the chain and the chain runs it: the charter's hash and cap as the
/// charter now has them, and `paused`. Logged either way; a failure stops
/// nothing here.
async fn chain_update(st: &crate::ApiState, c: &Champion, fields: u8, paused: u8) {
    let f = c.snapshot();
    let (Some(champion), Some(_)) = (super::identity(&f), f.chain_create_tx.as_ref()) else { return };
    let Some(d) = st.chain() else { return };
    if !d.ops().contains(&cc::ids::CHAMPION_UPDATE) {
        return;
    }
    let Ok(caps) = f.charter.check(&f.name) else { return };
    let set = |bit: u8| fields & bit != 0;
    let body = Body::ChampionUpdate {
        champion,
        fields,
        charter_hash: if set(cc::SET_CHARTER) { f.charter.hash(&f.name) } else { [0; 32] },
        daily_out_cap: if set(cc::SET_CAP) { caps.daily } else { 0 },
        paused: if set(cc::SET_PAUSED) { paused } else { 0 },
    };
    match send_as_founder(st, &f, body).await {
        Ok(s) => c.note_entry(LogEntry {
            t: now_ms(),
            wake: 0,
            kind: "founder".into(),
            text: "Sent its CHAMPION_UPDATE from this computer's chain wallet.".into(),
            tx_id: Some(hx(&s.tx_id)),
            cid: None,
            amount: None,
        }),
        Err(e) => c.note(0, "problem", format!("The chain's record wasn't updated: {e}")),
    }
}
