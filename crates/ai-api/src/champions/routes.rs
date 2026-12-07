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
//! chain runs it.

// Handlers return a response either way; see routes.rs.
#![allow(clippy::result_large_err)]

use std::sync::Arc;

use ai_chain::champion::{self as cc, ChampionCreate};
use ai_chain::tx::Body;
use ai_chain::wallet::{amount_text, parse_amount};
use ai_keys::Address;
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
                "champions": ops.contains(&cc::CHAMPION_CREATE),
                "roots": ops.contains(&cc::STORE_ROOT_SET),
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
        }
        "resume" => {
            if !c.unlocked() {
                return Err(locked());
            }
            c.change(|f| f.state = RunState::Running).map_err(refused)?;
            founder_note("Resumed it.".into());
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
            let s = send_body(st, &c, body, amount, None).await.map_err(refused)?;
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
            let s = send_body(st, &c, body, 0, None).await.map_err(refused)?;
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
        "chain" => {
            if !c.unlocked() {
                return Err(locked());
            }
            let f = c.snapshot();
            if f.chain_create_tx.is_some() {
                return Err(refused("it was put on the chain already"));
            }
            let body = create_body(st, &c).await.map_err(refused)?;
            let s = send_body(st, &c, body, 0, None).await.map_err(refused)?;
            let tx = hx(&s.tx_id);
            c.change(|f| f.chain_create_tx = Some(tx.clone())).map_err(refused)?;
            c.note_entry(LogEntry {
                t: now_ms(),
                wake: 0,
                kind: "founder".into(),
                text: "Sent its CHAMPION_CREATE.".into(),
                tx_id: Some(tx),
                cid: None,
                amount: None,
            });
        }
        other => {
            return Err(bad_request(format!(
                "{other:?}: unlock, stop, pause, resume, wake, charter, settings, withdraw, fund, claim, store-key or chain"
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

/// CHAMPION_CREATE in the stage 2 draft's form, as a founder-run champion
/// with a wallet sends it until validator v1 settles the minimal rule's:
/// the founder's address word as the one founder, the champion's own as
/// its key, the charter on IPFS, the daily cap and the stores.
async fn create_body(st: &crate::ApiState, c: &Champion) -> Result<Body, String> {
    let f = c.snapshot();
    let founder = f.founder.as_deref().ok_or("set the founder's address first")?;
    let founder = Address::parse(founder).map_err(|e| format!("founder: {e}"))?;
    let ipfs = st.offers.ipfs().ok_or("IPFS is off here, and the charter goes on IPFS first")?;
    let text = f.charter.text(&f.name);
    let added = ipfs.client.add("charter.txt", text.as_bytes(), false).await.map_err(|e| e.to_string())?;
    ipfs.pinner.pin(added.cid, &format!("champion {}", c.address)).await.map_err(|e| e.to_string())?;
    let caps = f.charter.check(&f.name)?;
    let mut salt = [0u8; 32];
    salt.copy_from_slice(&ai_store::random_bytes(32));
    let body = ChampionCreate {
        salt,
        founders: vec![ai_chain::tx::address_word(&founder)],
        founder_key: super::chain_id(c),
        charter_hash: f.charter.hash(&f.name),
        charter_cid: added.cid.to_bytes(),
        daily_out_cap: caps.daily,
        stores: f
            .charter
            .stores
            .iter()
            .enumerate()
            .map(|(i, s)| cc::StoreDecl {
                index: i as u8,
                kind: if s.encrypted { cc::STORE_ENCRYPTED } else { cc::STORE_PUBLIC },
                name_hash: cc::name_hash(s.name.trim()),
            })
            .collect(),
        assents: Vec::new(),
    };
    body.check()?;
    Ok(Body::ChampionCreate(body))
}
