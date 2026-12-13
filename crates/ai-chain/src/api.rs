//! A client of a validator's chain API (its API mode), over HTTP.
//!
//! Every read answers `{ "read": {...}, "data": ... }`, where `read` names
//! the block the answer comes from: its height, root, slot and time, and
//! the network's NETWORK_ID. [`ChainApi`] refuses an answer whose network
//! isn't the one it was built for, and [`Read::check_fresh`] one whose
//! block is too far behind this computer's clock.
//!
//! The client takes each answer on the API's word. It doesn't check the
//! records' proofs (`/v1/proof`), so an API that lies, or an attacker
//! between this computer and a plain-HTTP API, can show any record. The
//! service takes the API's URL from its config: HTTPS, or plain HTTP to
//! this computer's loopback.

use std::time::Duration;

use ai_keys::B32;
use serde_json::{json, Value};

/// How long one request to the API may take.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// The most bytes of one answer the client reads.
pub const MAX_ANSWER: usize = 4 << 20;

/// Why a call to the chain API failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    /// No answer: the connection, the timeout, or a body too large.
    Unreachable(String),
    /// The API refused, with its status, code and message.
    Refused { status: u16, code: String, message: String },
    /// An answer this client can't read.
    Shape(String),
    /// The answer names another network.
    OtherNetwork { want: B32, got: B32 },
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Unreachable(m) => write!(f, "the chain API didn't answer: {m}"),
            ApiError::Refused { status, code, message } => {
                write!(f, "the chain API refused ({status} {code}): {message}")
            }
            ApiError::Shape(m) => write!(f, "the chain API's answer can't be read: {m}"),
            ApiError::OtherNetwork { want, got } => {
                write!(f, "the chain API serves network {}, not {}", ai_keys::hex32(got), ai_keys::hex32(want))
            }
        }
    }
}

impl std::error::Error for ApiError {}

fn shape(what: impl Into<String>) -> ApiError {
    ApiError::Shape(what.into())
}

/// Text from an answer, as this computer shows and logs it: control
/// characters dropped, at most `most` characters.
pub fn clean(text: &str, most: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(most).collect()
}

/// The block an answer comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read {
    /// `finalized` or `head`.
    pub at: String,
    pub height: u64,
    pub root: B32,
    pub slot: u64,
    /// The block's time, Unix ms.
    pub time_ms: u64,
    pub finalized_height: u64,
    pub head_height: u64,
    /// The chain's NETWORK_ID.
    pub network: B32,
}

impl Read {
    fn parse(v: &Value) -> Result<Read, ApiError> {
        let at = match v["at"].as_str() {
            Some(a @ ("finalized" | "head")) => a.to_string(),
            _ => return Err(shape("read.at: finalized or head")),
        };
        Ok(Read {
            at,
            height: u64_of(&v["height"], "read.height")?,
            root: word(&v["root"], "read.root")?,
            slot: u64_of(&v["slot"], "read.slot")?,
            time_ms: u64_of(&v["time"], "read.time")?,
            finalized_height: u64_of(&v["finalizedHeight"], "read.finalizedHeight")?,
            head_height: u64_of(&v["headHeight"], "read.headHeight")?,
            network: word(&v["network"], "read.network")?,
        })
    }

    /// Refuses a block more than `max_lag_ms` behind `now_ms`, or as far
    /// ahead of it. A record read at an old block can show a retired key as
    /// active and a paused provider as active, so a reader takes no new
    /// provider from it. A block from the future means this computer's clock
    /// or the API is wrong.
    ///
    /// # Errors
    ///
    /// The block's time and how far behind or ahead it is.
    pub fn check_fresh(&self, now_ms: u64, max_lag_ms: u64) -> Result<(), String> {
        let ahead = self.time_ms.saturating_sub(now_ms);
        if ahead > max_lag_ms {
            return Err(format!(
                "the chain's {} block {} is {} minutes ahead of this computer's clock",
                self.at,
                self.height,
                ahead / 60_000
            ));
        }
        let lag = now_ms.saturating_sub(self.time_ms);
        if lag > max_lag_ms {
            return Err(format!(
                "the chain's {} block {} is {} minutes behind this computer's clock, over the {} minutes allowed",
                self.at,
                self.height,
                lag / 60_000,
                max_lag_ms / 60_000
            ));
        }
        Ok(())
    }
}

/// A number given as a JSON number or a decimal string.
pub fn u64_of(v: &Value, what: &str) -> Result<u64, ApiError> {
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).ok_or_else(|| shape(format!("{what}: not a number")))
}

/// A u128 given as a decimal string or a JSON number.
pub fn u128_of(v: &Value, what: &str) -> Result<u128, ApiError> {
    v.as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| v.as_u64().map(u128::from))
        .ok_or_else(|| shape(format!("{what}: not a number")))
}

/// `0x` and 64 hex digits.
pub fn word(v: &Value, what: &str) -> Result<B32, ApiError> {
    v.as_str()
        .and_then(|s| ai_keys::hex::decode_fixed::<32>(s).ok())
        .ok_or_else(|| shape(format!("{what}: not 0x and 64 hex digits")))
}

/// `0x` hex of any length.
pub fn hex_bytes(v: &Value, what: &str) -> Result<Vec<u8>, ApiError> {
    v.as_str().and_then(|s| ai_keys::hex::decode(s).ok()).ok_or_else(|| shape(format!("{what}: not 0x hex")))
}

/// What `/v1/status` says of the node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// The node's release.
    pub node: String,
    pub ready: bool,
    /// The rule version at the head's next slot.
    pub rule_version: Option<u32>,
    pub finalized: Option<Read>,
    /// The head block's read stamp, when the node gives one that parses.
    pub head: Option<Read>,
}

impl Status {
    /// The newest block time the node gave, head or finalized, Unix ms.
    pub fn newest_ms(&self) -> Option<u64> {
        self.head.iter().chain(&self.finalized).map(|r| r.time_ms).max()
    }
}

/// A transaction's state, as `/v1/tx/{id}` gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TxState {
    /// In the node's pool, or unknown to it.
    Pending,
    /// In a block, not final yet.
    InBlock { height: u64, code: u16, name: String, detail: u64, fee_paid: u128 },
    /// In a finalized block.
    Final { height: u64, code: u16, name: String, detail: u64, fee_paid: u128 },
    /// In a block, refused by its handler or out of work.
    Failed { height: u64, code: u16, name: String, detail: u64, fee_paid: u128 },
}

/// A draft from `/v1/draft`: the header the node chose, and what to
/// compare the client's own encoding with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub tx_id: B32,
    /// The transaction's bytes with an empty list of signatures.
    pub unsigned: Vec<u8>,
    pub typed_data: Value,
}

/// The request `POST /v1/draft` takes: the operation `op_type` by the
/// wallet `signer` under `principal` (zero for the wallet's own address
/// account), with `body` as JSON by field name, and the form for an
/// operation with more than one.
#[must_use]
pub fn draft_request(
    op_type: u16,
    variant_case: Option<u16>,
    signer: &ai_keys::Address,
    principal: &B32,
    body: &Value,
) -> Value {
    let mut req = json!({
        "opType": format!("0x{op_type:04x}"),
        "principal": ai_keys::hex32(principal),
        "keyType": 1,
        "signer": signer.to_string(),
        "body": body,
    });
    if let Some(c) = variant_case {
        req["variantCase"] = json!(c);
    }
    req
}

/// A credit held for an address that never signed on the chain, until a
/// PENDING_CLAIM takes it or it returns to its sender at `expires_ms`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldCredit {
    pub pending_id: B32,
    pub amount: u128,
    pub expires_ms: u64,
}

/// What `/v1/held/{address}` says of an address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub read: Read,
    /// Whether the address has signed on the chain, so credits to it arrive
    /// at once.
    pub proven: bool,
    /// The credits held for it.
    pub waiting: Vec<HeldCredit>,
    /// The most a claim takes at once.
    pub claim_max: usize,
}

impl Held {
    fn parse(read: Read, d: &Value) -> Result<Held, ApiError> {
        let mut waiting = Vec::new();
        for (i, c) in d["waitingForYou"].as_array().ok_or_else(|| shape("held.waitingForYou"))?.iter().enumerate() {
            let id = c.get("pendingId").or_else(|| c.get("id")).unwrap_or(&Value::Null);
            waiting.push(HeldCredit {
                pending_id: word(id, &format!("held.waitingForYou[{i}].pendingId"))?,
                amount: u128_of(&c["amount"], &format!("held.waitingForYou[{i}].amount"))?,
                expires_ms: u64_of(
                    c.get("expiresAt").or_else(|| c.get("expiresMs")).unwrap_or(&Value::Null),
                    &format!("held.waitingForYou[{i}].expiresAt"),
                )?,
            });
        }
        let claim_max = d["claimMaxItems"].as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or(16).clamp(1, 16);
        Ok(Held { read, proven: d["usedChain"].as_bool().unwrap_or(false), waiting, claim_max })
    }
}

/// A validator's chain API at `base`, such as `https://chain.example`.
#[derive(Clone, Debug)]
pub struct ChainApi {
    base: String,
    http: reqwest::Client,
    network: Option<B32>,
}

impl ChainApi {
    /// The API at `base`, through `http`, whose answers must name `network`
    /// when given. The caller builds `http` with the TLS check it trusts.
    pub fn new(base: &str, http: reqwest::Client, network: Option<B32>) -> ChainApi {
        ChainApi { base: base.trim_end_matches('/').to_string(), http, network }
    }

    /// The API's base URL.
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The network its answers must name, once known.
    pub fn network(&self) -> Option<B32> {
        self.network
    }

    /// Takes the network of the node's finalized block, when none was
    /// configured.
    pub fn with_network(mut self, network: B32) -> ChainApi {
        self.network = Some(network);
        self
    }

    async fn call(&self, req: reqwest::RequestBuilder) -> Result<(u16, Value), ApiError> {
        let resp = req.timeout(REQUEST_TIMEOUT).send().await.map_err(|e| ApiError::Unreachable(e.to_string()))?;
        let status = resp.status().as_u16();
        let mut body = Vec::new();
        let mut resp = resp;
        while let Some(chunk) = resp.chunk().await.map_err(|e| ApiError::Unreachable(e.to_string()))? {
            if body.len() + chunk.len() > MAX_ANSWER {
                return Err(ApiError::Unreachable(format!("an answer over {MAX_ANSWER} bytes")));
            }
            body.extend_from_slice(&chunk);
        }
        match serde_json::from_slice::<Value>(&body) {
            Ok(v) => Ok((status, v)),
            // An error page that isn't JSON, such as a proxy's 502.
            Err(_) if !(200..300).contains(&status) => Err(ApiError::Refused {
                status,
                code: "not_json".into(),
                message: clean(&String::from_utf8_lossy(&body), 200),
            }),
            Err(e) => Err(shape(format!("not JSON ({status}): {e}"))),
        }
    }

    fn refused(status: u16, v: &Value) -> ApiError {
        let e = &v["error"];
        ApiError::Refused {
            status,
            code: clean(e["code"].as_str().unwrap_or("unknown"), 64),
            message: clean(e["message"].as_str().unwrap_or(""), 300),
        }
    }

    fn check_network(&self, read: &Read) -> Result<(), ApiError> {
        match self.network {
            Some(want) if want != read.network => Err(ApiError::OtherNetwork { want, got: read.network }),
            _ => Ok(()),
        }
    }

    /// `GET /v1/<path>`: the read and its data; `None` for a 404.
    async fn get_opt(&self, path: &str) -> Result<Option<(Read, Value)>, ApiError> {
        let (status, v) = self.call(self.http.get(format!("{}/v1/{path}", self.base))).await?;
        if let Some(r) = v.get("read").filter(|r| !r.is_null()) {
            self.check_network(&Read::parse(r)?)?;
        }
        if status == 404 {
            return Ok(None);
        }
        if status != 200 {
            return Err(Self::refused(status, &v));
        }
        let read = Read::parse(&v["read"])?;
        Ok(Some((read, v["data"].clone())))
    }

    async fn get(&self, path: &str) -> Result<(Read, Value), ApiError> {
        self.get_opt(path).await?.ok_or_else(|| ApiError::Refused {
            status: 404,
            code: "not_found".into(),
            message: format!("/v1/{path}"),
        })
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value, ApiError> {
        let req = self.http.post(format!("{}/v1/{path}", self.base)).header("Content-Type", "application/json");
        let (status, v) = self.call(req.body(body.to_string())).await?;
        if let Some(r) = v.get("read").filter(|r| !r.is_null()) {
            self.check_network(&Read::parse(r)?)?;
        }
        if status != 200 {
            return Err(Self::refused(status, &v));
        }
        // An answer the client acts on must say which network it is from.
        self.check_network(&Read::parse(&v["read"])?)?;
        Ok(v["data"].clone())
    }

    /// `GET /v1/status`.
    pub async fn status(&self) -> Result<Status, ApiError> {
        let (code, v) = self.call(self.http.get(format!("{}/v1/status", self.base))).await?;
        if code != 200 {
            return Err(Self::refused(code, &v));
        }
        let d = &v["data"];
        let finalized = match &d["finalized"] {
            Value::Null => None,
            r => Some(Read::parse(r)?),
        };
        if let Some(f) = &finalized {
            self.check_network(f)?;
        }
        // An older node may give no head stamp; one that names another
        // network is refused all the same.
        let head = Read::parse(&d["head"]).ok();
        if let Some(h) = &head {
            self.check_network(h)?;
        }
        Ok(Status {
            node: clean(d["node"].as_str().unwrap_or(""), 64),
            ready: d["ready"].as_bool().unwrap_or(false),
            rule_version: d["ruleVersion"].as_u64().and_then(|v| u32::try_from(v).ok()),
            finalized,
            head,
        })
    }

    /// `GET /v1/ops`: the operations the rule version at the head's next
    /// slot runs, by `opType`, and the chain's currency.
    pub async fn ops(&self) -> Result<(u32, Vec<u16>, B32), ApiError> {
        let (_, d) = self.get("ops").await?;
        let rv =
            u32::try_from(u64_of(&d["ruleVersion"], "ruleVersion")?).map_err(|_| shape("ruleVersion: over 32 bits"))?;
        let list = d["ops"].as_array().or_else(|| d["operations"].as_array()).ok_or_else(|| shape("ops: no list"))?;
        let mut ops = Vec::new();
        for o in list {
            let t = &o["opType"];
            let code = t
                .as_u64()
                .or_else(|| t.as_str().and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok()))
                .ok_or_else(|| shape("ops: opType"))?;
            ops.push(u16::try_from(code).map_err(|_| shape("ops: opType over 16 bits"))?);
        }
        Ok((rv, ops, word(&d["currencyAsset"], "currencyAsset")?))
    }

    /// `GET /v1/state/{key}`: the record's value, `None` when absent.
    pub async fn state(&self, key: &[u8]) -> Result<(Read, Option<Vec<u8>>), ApiError> {
        self.state_path(&format!("state/{}", ai_keys::hex::encode0x(key))).await
    }

    /// `GET /v1/state/{key}?at=head`: the record's value at the head block,
    /// which a later block can still replace.
    pub async fn state_head(&self, key: &[u8]) -> Result<(Read, Option<Vec<u8>>), ApiError> {
        self.state_path(&format!("state/{}?at=head", ai_keys::hex::encode0x(key))).await
    }

    /// A `/v1/state/...` path, a query such as `?height=` included.
    pub(crate) async fn state_path(&self, path: &str) -> Result<(Read, Option<Vec<u8>>), ApiError> {
        let (read, d) = self.get(path).await?;
        // `value: null` is a record that doesn't exist; an answer with no
        // `value` at all can't be read.
        let value = match d.get("value") {
            None => return Err(shape("state.value")),
            Some(Value::Null) => None,
            Some(v) => Some(hex_bytes(v, "state.value")?),
        };
        Ok((read, value))
    }

    /// `GET /v1/providers/{address}`: the record with its keys, or `None`.
    pub async fn provider(&self, address: &ai_keys::Address) -> Result<Option<(Read, Value)>, ApiError> {
        self.get_opt(&format!("providers/{address}")).await
    }

    /// `GET /v1/providers/keys/{publicKey}`: who a key belongs to, or
    /// `None` for a key no provider ever listed.
    pub async fn key_owner(&self, public_key: &B32) -> Result<Option<(Read, Value)>, ApiError> {
        self.get_opt(&format!("providers/keys/{}", ai_keys::hex32(public_key))).await
    }

    /// `GET /v1/held/{address}?at=head`: the credits held for an address at
    /// the head block, where a claim's admission looks for them, so a credit
    /// can be claimed once it is in a block.
    pub async fn held(&self, address: &ai_keys::Address) -> Result<Held, ApiError> {
        let (read, d) = self.get(&format!("held/{address}?at=head")).await?;
        Held::parse(read, &d)
    }

    /// `POST /v1/draft`: the node's draft of an operation by an address
    /// account's wallet, `signer`, with `body` as JSON by field name.
    pub async fn draft(
        &self,
        op_type: u16,
        variant_case: Option<u16>,
        signer: &ai_keys::Address,
        body: &Value,
    ) -> Result<Draft, ApiError> {
        self.draft_as(op_type, variant_case, signer, &[0; 32], body).await
    }

    /// `POST /v1/draft` for a wallet that signs under `principal`: an
    /// identity's bound wallet, or zero for the wallet's own address
    /// account.
    pub async fn draft_as(
        &self,
        op_type: u16,
        variant_case: Option<u16>,
        signer: &ai_keys::Address,
        principal: &B32,
        body: &Value,
    ) -> Result<Draft, ApiError> {
        let req = draft_request(op_type, variant_case, signer, principal, body);
        let d = self.post("draft", &req).await?;
        Ok(Draft {
            tx_id: word(&d["txId"], "draft.txId")?,
            unsigned: hex_bytes(&d["unsigned"], "draft.unsigned")?,
            typed_data: d["typedData"].clone(),
        })
    }

    /// `GET /v1/level/{principal}?at=finalized`: an identity's level as the
    /// chain computes it, with its REP, its TDH, the value the freeze tests
    /// and, for a champion, its freeze, pause and daily cap. The answer as
    /// the node gives it; None while the node has no such read.
    ///
    /// # Errors
    ///
    /// The node can't be reached or answers with another error.
    pub async fn level(&self, principal: &B32) -> Result<Option<Value>, ApiError> {
        Ok(self.get_opt(&format!("level/{}?at=finalized", ai_keys::hex32(principal))).await?.map(|(_, d)| d))
    }

    /// `POST /v1/submit` with the signed bytes: the txId the node took.
    pub async fn submit(&self, signed: &[u8]) -> Result<B32, ApiError> {
        let d = self.post("submit", &json!({ "signed": ai_keys::hex::encode0x(signed) })).await?;
        word(&d["txId"], "submit.txId")
    }

    /// `GET /v1/tx/{id}`.
    pub async fn tx(&self, id: &B32) -> Result<TxState, ApiError> {
        let Some((_, d)) = self.get_opt(&format!("tx/{}", ai_keys::hex32(id))).await? else {
            return Ok(TxState::Pending);
        };
        let status = d["status"].as_str().ok_or_else(|| shape("tx.status"))?;
        if status == "pending" {
            return Ok(TxState::Pending);
        }
        let height = u64_of(&d["height"], "tx.height")?;
        let r = &d["result"];
        let code_text = r["code"].as_str().ok_or_else(|| shape("tx.result.code"))?;
        let code = u16::from_str_radix(code_text.trim_start_matches("0x"), 16).map_err(|_| shape("tx.result.code"))?;
        let name = clean(r["name"].as_str().unwrap_or(""), 64);
        let detail = u64_of(&r["detail"], "tx.result.detail")?;
        let fee_paid = u128_of(&r["feePaid"], "tx.result.feePaid")?;
        Ok(match status {
            "final" => TxState::Final { height, code, name, detail, fee_paid },
            "failed" => TxState::Failed { height, code, name, detail, fee_paid },
            "in_block" => TxState::InBlock { height, code, name, detail, fee_paid },
            other => return Err(shape(format!("tx.status: {}", clean(other, 32)))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_block_time_is_the_head_s_or_the_finalized() {
        let status = |finalized: Option<u64>, head: Option<u64>| Status {
            node: String::new(),
            ready: true,
            rule_version: None,
            finalized: finalized.map(read),
            head: head.map(read),
        };
        assert_eq!(status(Some(5), Some(9)).newest_ms(), Some(9));
        assert_eq!(status(Some(5), None).newest_ms(), Some(5), "an older node gives no head stamp");
        assert_eq!(status(None, None).newest_ms(), None);
    }

    fn read(time: u64) -> Read {
        Read {
            at: "finalized".into(),
            height: 7,
            root: [0; 32],
            slot: 1,
            time_ms: time,
            finalized_height: 7,
            head_height: 9,
            network: [1; 32],
        }
    }

    #[test]
    fn an_old_block_is_refused() {
        let hour = 3_600_000;
        assert!(read(10 * hour).check_fresh(11 * hour, hour).is_ok());
        assert!(read(10 * hour).check_fresh(11 * hour + 1, hour).is_err());
        // A block a little ahead of the clock is taken; far ahead isn't.
        assert!(read(12 * hour).check_fresh(11 * hour, hour).is_ok());
        assert!(read(12 * hour + 1).check_fresh(11 * hour, hour).is_err());
    }

    #[test]
    fn a_read_parses_from_the_apis_stamp() {
        let v = json!({
            "at": "finalized", "height": 7, "root": ai_keys::hex32(&[0; 32]), "slot": 1, "time": 5,
            "finalizedHeight": 7, "headHeight": 9, "network": ai_keys::hex32(&[1; 32]),
        });
        assert_eq!(Read::parse(&v).unwrap(), read(5));
        assert!(Read::parse(&json!({ "at": "finalized" })).is_err());
        let mut odd = v.clone();
        odd["at"] = json!("later");
        assert!(Read::parse(&odd).is_err(), "at is finalized or head");
        assert_eq!(clean("a\u{1b}[31mb\nc", 3), "a[3");
    }

    #[test]
    fn held_credits_parse_from_the_apis_answer() {
        let r = read(1);
        let d = json!({ "usedChain": false, "claimMaxItems": 16, "waitingForYou": [
            { "pendingId": ai_keys::hex32(&[4; 32]), "amount": "1000000000000000000", "expiresAt": "99",
              "sender": ai_keys::hex32(&[5; 32]), "sentAt": "98", "txId": ai_keys::hex32(&[6; 32]) },
        ]});
        let h = Held::parse(r.clone(), &d).unwrap();
        assert!(!h.proven);
        assert_eq!(
            h.waiting,
            vec![HeldCredit { pending_id: [4; 32], amount: 1_000_000_000_000_000_000, expires_ms: 99 }]
        );
        assert!(Held::parse(r.clone(), &json!({ "usedChain": true })).is_err(), "no list");
        let none = Held::parse(r, &json!({ "usedChain": true, "waitingForYou": [] })).unwrap();
        assert!(none.proven && none.waiting.is_empty() && none.claim_max == 16);
    }
}
