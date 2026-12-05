//! `chain`: the 6529 chain's test network as this computer reads it, and
//! the transactions that put this computer on it.
//!
//! - `chain`, `chain providers` and `chain models` print what the service
//!   read last.
//! - `chain draft provider|grant|model --account A [--model NAME]` prints
//!   a transaction's EIP-712 typed data for the account's wallet to sign,
//!   such as with Foundry's `cast wallet sign --data --from-file`, and
//!   `chain submit TXID SIGNATURE` sends the signed transaction.
//! - With the test-wallet feature, `chain register FILE [--model NAME]...`
//!   signs each step itself with a test account's secret, waits for each
//!   transaction to be final, and goes on to the next.

use std::time::Duration;

use serde_json::{json, Value};

use crate::{s, Api};

/// How often `chain register` asks where a transaction stands, and for how
/// long.
const POLL: Duration = Duration::from_secs(5);
const WAIT: Duration = Duration::from_secs(600);

pub(crate) fn status_text(v: &Value) -> String {
    let mut out = format!("chain API {}\n", s(&v["api"]));
    if let Some(p) = v["problem"].as_str() {
        out.push_str(&format!("last read failed: {p}\n"));
    }
    if v["network"].is_null() {
        out.push_str("not read yet\n");
        return out;
    }
    out.push_str(&format!(
        "network {}, rule version {}, finalized block {} ({})\n",
        s(&v["network"]),
        s(&v["ruleVersion"]),
        s(&v["finalized"]["height"]),
        s(&v["node"])
    ));
    let runs = &v["runs"];
    let yes = |k: &str| if runs[k] == Value::Bool(true) { "yes" } else { "not yet" };
    out.push_str(&format!(
        "provider records: {}; model registry: {}; channels: {}\n",
        yes("providers"),
        yes("models"),
        yes("channels")
    ));
    if !v["providers"].is_null() {
        out.push_str(&format!("{} providers registered\n", s(&v["providers"])));
    }
    if !v["models"].is_null() {
        out.push_str(&format!("{} model entries\n", s(&v["models"])));
    }
    if let Some(line) = v["currencyLine"].as_str() {
        out.push_str(&format!("$fake6529: {line}\n"));
    } else if !v["currency"].is_null() {
        out.push_str("the chain's currency isn't $fake6529: this computer drafts no transaction\n");
    }
    out
}

pub(crate) fn providers_text(v: &Value) -> String {
    if v["runs"] != Value::Bool(true) {
        return "the chain's rule version doesn't run provider records yet\n".into();
    }
    let mut out = String::new();
    for p in v["providers"].as_array().into_iter().flatten() {
        let active = p["keys"].as_array().map_or(0, |k| k.iter().filter(|k| k["activeNow"] == true).count());
        out.push_str(&format!(
            "{:>4}  {}  {}  {} keys active  {}{}\n",
            s(&p["number"]),
            s(&p["account"]),
            s(&p["status"]),
            active,
            p["contact"].as_array().map(|c| c.iter().map(s).collect::<Vec<_>>().join(" ")).unwrap_or_default(),
            p["skipped"].as_str().map(|w| format!("  (skipped: {w})")).unwrap_or_default(),
        ));
    }
    if out.is_empty() {
        out.push_str("no provider records\n");
    }
    out
}

pub(crate) fn models_text(v: &Value) -> String {
    if v["runs"] != Value::Bool(true) {
        return "the chain's rule version doesn't run the model registry yet\n".into();
    }
    let mut out = String::new();
    for m in v["models"].as_array().into_iter().flatten() {
        let name =
            m["name"].as_str().map(String::from).unwrap_or_else(|| format!("manifest {}", s(&m["manifestSha256"])));
        out.push_str(&format!("{:>4}  {}  {}  {}\n", s(&m["number"]), s(&m["status"]), name, s(&m["modelId"])));
    }
    if out.is_empty() {
        out.push_str("no model entries\n");
    }
    out
}

/// `chain draft ACTION --account A [--model NAME]`: the draft's typed data.
pub(crate) async fn draft(api: &Api, action: &str, account: &str, model: Option<&str>) -> Result<String, String> {
    let d = api
        .call(
            reqwest::Method::POST,
            "/ai/v1/chain/draft",
            Some(json!({ "action": action, "account": account, "model": model })),
        )
        .await?;
    Ok(format!(
        "{} {}, maxFee {} base units of $fake6529\n{}\n",
        s(&d["op"]),
        s(&d["txId"]),
        s(&d["maxFee"]),
        serde_json::to_string_pretty(&d["typedData"]).unwrap_or_default()
    ))
}

/// `chain submit TXID SIGNATURE`.
pub(crate) async fn submit(api: &Api, tx_id: &str, signature: &str) -> Result<String, String> {
    let r = api
        .call(reqwest::Method::POST, "/ai/v1/chain/submit", Some(json!({ "txId": tx_id, "signature": signature })))
        .await?;
    Ok(format!("sent {} {}\n", s(&r["op"]), s(&r["txId"])))
}

/// Drafts `action`, signs it with `secret`, sends it and waits until it is
/// final. `None` when the chain already holds what the draft would set.
#[cfg_attr(not(feature = "test-wallet"), allow(dead_code))]
async fn step(
    api: &Api,
    secret: &[u8; 32],
    account: &str,
    action: &str,
    model: Option<&str>,
) -> Result<Option<String>, String> {
    let body = json!({ "action": action, "account": account, "model": model });
    let d = match api.call(reqwest::Method::POST, "/ai/v1/chain/draft", Some(body)).await {
        Ok(d) => d,
        // The record already holds it: nothing to send.
        Err(e) if e.contains("already") => return Ok(None),
        Err(e) => return Err(e),
    };
    let id = d["txId"].as_str().ok_or("the draft has no txId")?.to_string();
    let digest = ai_keys::hex::decode_fixed::<32>(&id).map_err(|e| format!("the draft's txId: {e}"))?;
    let sig = ai_keys::eip712::sign(secret, &digest).map_err(|e| format!("signing the draft: {e}"))?;
    submit(api, &id, &ai_keys::hex::encode0x(&sig)).await?;
    let start = std::time::Instant::now();
    loop {
        let t = api.call(reqwest::Method::GET, &format!("/ai/v1/chain/tx/{id}"), None).await?;
        match t["status"].as_str() {
            Some("final") if t["ok"] == true => {
                return Ok(Some(format!("{} {} final at height {}", s(&d["op"]), id, s(&t["height"]))))
            }
            Some("final" | "failed") => {
                return Err(format!(
                    "{} {} failed: {} {} detail {}",
                    s(&d["op"]),
                    id,
                    s(&t["code"]),
                    s(&t["name"]),
                    s(&t["detail"])
                ))
            }
            _ if start.elapsed() > WAIT => {
                return Err(format!("{} {} isn't final after {} s", s(&d["op"]), id, WAIT.as_secs()))
            }
            _ => tokio::time::sleep(POLL).await,
        }
    }
}

/// `chain register FILE [--model NAME]...`: this computer's provider
/// record, the grant that seats its serving key, then each model's entry,
/// each signed with the test account's secret in FILE.
#[cfg(feature = "test-wallet")]
pub(crate) async fn register(api: &Api, path: &std::path::Path, models: &[String]) -> Result<String, String> {
    let secret = crate::account::read_secret(path)?;
    let account = ai_keys::eip712::address_of_secret(&secret)
        .map_err(|e| format!("{} does not hold a usable secp256k1 secret: {e}", path.display()))?
        .to_string();
    let mut out = String::new();
    let mut said = |what: &str, r: Option<String>| match r {
        Some(line) => out.push_str(&format!("{line}\n")),
        None => out.push_str(&format!("{what}: the chain holds it already\n")),
    };
    said("the provider record", step(api, &secret, &account, "provider", None).await?);
    said("the serving key", step(api, &secret, &account, "grant", None).await?);
    for m in models {
        said(m, step(api, &secret, &account, "model", Some(m)).await?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_says_what_the_chain_runs() {
        let v = json!({
            "api": "https://chain.example", "network": "0xab", "ruleVersion": 12, "node": "0.31.4",
            "finalized": { "height": 9 }, "runs": { "providers": true, "models": false, "channels": false },
            "providers": 2, "currencyLine": "Test money.", "problem": null,
        });
        let t = status_text(&v);
        assert!(t.contains("rule version 12, finalized block 9"), "{t}");
        assert!(t.contains("provider records: yes; model registry: not yet"), "{t}");
        assert!(t.contains("$fake6529: Test money."), "{t}");
        let real = json!({ "api": "x", "network": "0x1", "runs": {}, "currency": "0x2", "finalized": {} });
        assert!(status_text(&real).contains("isn't $fake6529"));
    }

    #[test]
    fn providers_and_models_print_one_line_each() {
        let p = json!({ "runs": true, "providers": [{ "number": 1, "account": "0xa", "status": "active",
            "keys": [{ "activeNow": true }], "contact": ["/onion3/x:4529"], "skipped": null }] });
        assert!(providers_text(&p).contains("1 keys active  /onion3/x:4529"));
        let m = json!({ "runs": true, "models": [{ "number": 2, "status": "listed", "name": null,
            "manifestSha256": "ab", "modelId": "0x1" }] });
        assert!(models_text(&m).contains("listed  manifest ab"));
        assert!(models_text(&json!({ "runs": false })).contains("doesn't run"));
    }
}
