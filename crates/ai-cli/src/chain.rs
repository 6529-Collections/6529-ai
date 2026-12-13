//! `chain`: the 6529 chain as this computer reads it, and
//! the transactions that put this computer on it.
//!
//! - `chain`, `chain providers` and `chain models` print what the service
//!   read last.
//! - `chain wallet` shows the wallet this computer keeps; `chain wallet
//!   create`, `unlock` and `import FILE` read its passphrase from standard
//!   input; `chain wallet provider` puts this computer on the chain with it,
//!   and `chain wallet send` signs and sends one transaction.
//! - `chain draft provider|grant|model --account A [--model NAME]` prints
//!   a transaction's EIP-712 typed data for the account's wallet to sign,
//!   such as with Foundry's `cast wallet sign --data --from-file`, and
//!   `chain submit TXID SIGNATURE` sends the signed transaction.
//! - `chain export provider|grant|model --account A [--model NAME] [--out
//!   FILE]` writes the same transaction as a file that another wallet's
//!   page, such as 6529.io's, posts from.
//! - With the test-wallet feature, `chain register FILE [--model NAME]...`
//!   signs each step itself with a test account's secret, waits for each
//!   transaction to be final, and goes on to the next.

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use crate::{s, Api};

/// How often `chain register` asks where a transaction stands, and for how
/// long.
const POLL: Duration = Duration::from_secs(5);
const WAIT: Duration = Duration::from_secs(600);
/// How long `chain wallet provider --wait` follows the setup: two
/// transactions, each about 15 minutes from sent to final.
const SETUP_WAIT: Duration = Duration::from_secs(100 * 60);

pub(crate) fn status_text(v: &Value) -> String {
    let mut out = format!("chain API {}\n", s(&v["api"]));
    if let Some(p) = v["problem"].as_str() {
        out.push_str(&format!("last read failed: {p}\n"));
    }
    if let Some(p) = v["modelsProblem"].as_str() {
        out.push_str(&format!("last model registry read failed: {p}\n"));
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

/// Why a listing has nothing: the last read's failure, no read yet, or a
/// rule version without `what`.
fn not_listed(v: &Value, what: &str) -> String {
    if let Some(p) = v["problem"].as_str() {
        return format!("the chain wasn't read: {p}\n");
    }
    if v["ruleVersion"].is_null() {
        return "the chain hasn't been read yet\n".into();
    }
    format!("the chain's rule version {} doesn't run {what} yet\n", s(&v["ruleVersion"]))
}

/// The records a listing counts but couldn't read, one line each.
fn unread_text(v: &Value) -> String {
    let mut out = String::new();
    for u in v["unread"].as_array().into_iter().flatten() {
        out.push_str(&format!("{:>4}  can't be read: {}\n", s(&u["number"]), s(&u["problem"])));
    }
    out
}

pub(crate) fn providers_text(v: &Value) -> String {
    if v["runs"] != Value::Bool(true) {
        return not_listed(v, "provider records");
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
    out.push_str(&unread_text(v));
    if out.is_empty() {
        out.push_str("no provider records\n");
    }
    out
}

pub(crate) fn models_text(v: &Value) -> String {
    if v["runs"] != Value::Bool(true) {
        return not_listed(v, "the model registry");
    }
    let mut out = String::new();
    if let Some(p) = v["problem"].as_str() {
        out.push_str(&format!("kept from block {}; the last read failed: {p}\n", s(&v["height"])));
    }
    for m in v["models"].as_array().into_iter().flatten() {
        let name =
            m["name"].as_str().map(String::from).unwrap_or_else(|| format!("manifest {}", s(&m["manifestSha256"])));
        out.push_str(&format!("{:>4}  {}  {}  {}\n", s(&m["number"]), s(&m["status"]), name, s(&m["modelId"])));
    }
    out.push_str(&unread_text(v));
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

/// `chain export ACTION --account A [--model NAME] [--out FILE]`: the file
/// another wallet's page posts the transaction from, written to `out` or
/// printed.
pub(crate) async fn export(
    api: &Api,
    action: &str,
    account: &str,
    model: Option<&str>,
    out: Option<&Path>,
) -> Result<String, String> {
    let d = api
        .call(
            reqwest::Method::POST,
            "/ai/v1/chain/export",
            Some(json!({ "action": action, "account": account, "model": model })),
        )
        .await?;
    write_export(&d, out)
}

/// The export `d` as text, written to `out` when there is one; then a line
/// that says what was written and, for a grant, when it lapses.
fn write_export(d: &Value, out: Option<&Path>) -> Result<String, String> {
    let text = format!("{}\n", serde_json::to_string_pretty(d).unwrap_or_default());
    let Some(path) = out else { return Ok(text) };
    std::fs::write(path, &text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    let lapses = d["postBefore"].as_u64().map(|ms| format!("; post it before {ms} (Unix ms)")).unwrap_or_default();
    Ok(format!("wrote {} for {} to {}{lapses}\n", s(&d["op"]), s(&d["account"]), path.display()))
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
    let d = match api.call_coded(reqwest::Method::POST, "/ai/v1/chain/draft", Some(body)).await {
        Ok(d) => d,
        // The chain holds it already: nothing to send.
        Err((code, _)) if code == "chain_holds_it" => return Ok(None),
        Err((_, e)) => return Err(e),
    };
    let id = d["txId"].as_str().ok_or("the draft has no txId")?.to_string();
    let digest = ai_keys::hex::decode_fixed::<32>(&id).map_err(|e| format!("the draft's txId: {e}"))?;
    let sig = ai_keys::eip712::sign(secret, &digest).map_err(|e| format!("signing the draft: {e}"))?;
    submit(api, &id, &ai_keys::hex::encode0x(&sig)).await?;
    let start = std::time::Instant::now();
    let late = || format!("{} {} isn't final after {} s", s(&d["op"]), id, WAIT.as_secs());
    loop {
        // Each ask is bound by the time left, so a service that stops
        // answering doesn't hold the command past WAIT.
        let left = WAIT.saturating_sub(start.elapsed());
        let t = tokio::time::timeout(left, api.call(reqwest::Method::GET, &format!("/ai/v1/chain/tx/{id}"), None))
            .await
            .map_err(|_| late())??;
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
            _ if start.elapsed() > WAIT => return Err(late()),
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

/// `chain wallet`: the wallet, its balance and held credits, this
/// computer's provider record, and where the provider setup stands.
pub(crate) fn wallet_text(v: &Value) -> String {
    if v["exists"] != Value::Bool(true) {
        return "this computer has no chain wallet: chain wallet create, or chain wallet import FILE\n".into();
    }
    let mut out = format!(
        "wallet {} ({})\n",
        s(&v["address"]),
        if v["unlocked"] == true { "unlocked" } else { "locked: chain wallet unlock" }
    );
    if !v["balanceText"].is_null() {
        out.push_str(&format!(
            "balance {} $fake6529 at finalized block {}\n",
            s(&v["balanceText"]),
            s(&v["readAt"]["height"])
        ));
    }
    for c in v["held"].as_array().into_iter().flatten() {
        out.push_str(&format!("held for it: {} $fake6529, {}\n", s(&c["amountText"]), s(&c["pendingId"])));
    }
    if v["held"].as_array().is_some_and(|h| !h.is_empty()) {
        out.push_str("chain wallet send claim takes them\n");
    }
    match v["provider"].as_object() {
        Some(p) => out.push_str(&format!(
            "provider {}, {}, contact {}\n",
            s(&p["number"]),
            s(&p["status"]),
            p["contact"].as_array().map(|c| c.iter().map(s).collect::<Vec<_>>().join(" ")).unwrap_or_default()
        )),
        None => out.push_str("no provider record\n"),
    }
    if v["keyListed"] == true {
        let from = v["keyActiveFrom"].as_u64().unwrap_or(0);
        let when = if v["keyActiveNow"] == true {
            "active".to_string()
        } else {
            format!("active from {}", ai_store::utc_text(i64::try_from(from / 1000).unwrap_or(0)))
        };
        out.push_str(&format!("this computer's serving key: listed, {when}\n"));
    } else {
        out.push_str("this computer's serving key: not listed\n");
    }
    out.push_str(&format!(
        "the account's authorization of it: {}\n",
        if v["authorized"] == true { "signed" } else { "not signed" }
    ));
    out.push_str(&setup_text(&v["setup"]));
    if let Some(p) = v["chainProblem"].as_str() {
        out.push_str(&format!("reading the chain failed: {p}\n"));
    }
    out
}

/// `chain channels`: one line for each channel.
pub(crate) fn channels_text(v: &Value) -> String {
    let mut out = String::new();
    for p in v["paying"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "paying {}  to {}  {}  spent {} of {} $fake6529, claimed {}{}\n",
            s(&p["channelId"]),
            s(&p["provider"]),
            s(&p["state"]),
            s(&p["spentText"]),
            s(&p["depositedText"]),
            s(&p["paidText"]),
            if p["closeHeld"] == true { ", a close held" } else { "" }
        ));
    }
    for c in v["served"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "paid by {}  {}  charged {}, collected {} of {} $fake6529{}\n",
            s(&c["payer"]),
            s(&c["channelId"]),
            s(&c["chargedText"]),
            s(&c["paidText"]),
            s(&c["depositedText"]),
            if c["ended"] == true { ", ended" } else { "" }
        ));
    }
    if out.is_empty() {
        out.push_str("no payment channel\n");
    }
    out
}

/// The provider setup's steps, one line each.
pub(crate) fn setup_text(v: &Value) -> String {
    let steps = v["steps"].as_array().map(Vec::as_slice).unwrap_or_default();
    if steps.is_empty() {
        return String::new();
    }
    let mut out = format!("provider setup{}:\n", if v["running"] == true { ", running" } else { "" });
    for st in steps {
        out.push_str(&format!("  {:<14} {:<9}", s(&st["step"]), s(&st["state"])));
        if let Some(op) = st["op"].as_str() {
            out.push_str(&format!(" {op}"));
        }
        if let Some(id) = st["txId"].as_str() {
            out.push_str(&format!(" {id}"));
        }
        if let Some(h) = st["height"].as_u64() {
            out.push_str(&format!(" block {h}"));
        }
        out.push('\n');
    }
    if let Some(p) = v["problem"].as_str() {
        out.push_str(&format!("  stopped: {p}\n"));
    }
    out
}

/// The passphrase, one line from standard input.
fn read_passphrase() -> Result<String, String> {
    use std::io::{BufRead, IsTerminal, Write};
    if std::io::stdin().is_terminal() {
        eprint!("passphrase (shown as you type): ");
        let _ = std::io::stderr().flush();
    }
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).map_err(|e| format!("reading the passphrase: {e}"))?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

/// `chain wallet create|unlock|import FILE`.
pub(crate) async fn wallet_open(api: &Api, how: &str, secret_file: Option<&std::path::Path>) -> Result<String, String> {
    let mut body = json!({ "passphrase": read_passphrase()? });
    if let Some(path) = secret_file {
        // The service checks the secret's form.
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        body["secret"] = json!(text.trim());
    }
    let r = api.call(reqwest::Method::POST, &format!("/ai/v1/chain/wallet/{how}"), Some(body)).await?;
    Ok(format!("wallet {} is unlocked\n", s(&r["address"])))
}

/// `chain wallet provider [--wait]`: starts the setup, and with `wait`
/// follows it until it ends.
pub(crate) async fn wallet_provider(api: &Api, wait: bool) -> Result<String, String> {
    let mut v = api.call(reqwest::Method::POST, "/ai/v1/chain/wallet/provider", Some(json!({}))).await?;
    // The setup this command started or joined, by when it started.
    let ours = v["startedMs"].clone();
    let start = std::time::Instant::now();
    let late = |v: &Value| {
        format!("the setup is still running after {} minutes\n{}", SETUP_WAIT.as_secs() / 60, setup_text(v))
    };
    while wait && v["running"] == true {
        if start.elapsed() > SETUP_WAIT {
            return Err(late(&v));
        }
        tokio::time::sleep(POLL).await;
        // Each ask is bound by the time left, so a service that stops
        // answering doesn't hold the command past its budget.
        let left = SETUP_WAIT.saturating_sub(start.elapsed());
        let next = match tokio::time::timeout(left, api.call(reqwest::Method::GET, "/ai/v1/chain/wallet", None)).await {
            Ok(r) => r?["setup"].clone(),
            Err(_) => return Err(late(&v)),
        };
        if next["startedMs"] != ours {
            return Err(format!("another setup replaced this one; chain wallet shows it\n{}", setup_text(&v)));
        }
        v = next;
    }
    match v["problem"].as_str() {
        Some(p) if !v["running"].as_bool().unwrap_or(false) && wait => {
            Err(format!("{}the setup stopped: {p}", setup_text(&v)))
        }
        _ => Ok(setup_text(&v)),
    }
}

/// What `chain wallet send` sends.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SendArgs {
    pub action: String,
    pub model: Option<String>,
    pub to: Option<String>,
    pub amount: Option<String>,
    pub channel: Option<String>,
    pub days: Option<u64>,
    pub hours: Option<u64>,
}

/// `chain wallet send ACTION [OPTIONS]`.
pub(crate) async fn wallet_send(api: &Api, a: &SendArgs) -> Result<String, String> {
    let body = json!({
        "action": a.action, "model": a.model, "to": a.to, "amount": a.amount, "channel": a.channel, "days": a.days,
        "hours": a.hours,
    });
    let r = api.call(reqwest::Method::POST, "/ai/v1/chain/wallet/send", Some(body)).await?;
    Ok(format!("sent {} {}, at most {} $fake6529 in fees\n", s(&r["op"]), s(&r["txId"]), s(&r["maxFeeText"])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_export_is_printed_or_written_with_its_lapse() {
        let grant =
            json!({ "op": "SERVING_GRANT", "account": "0xab", "postBefore": 1_797_416_400_000_u64, "draft": {} });
        let printed = write_export(&grant, None).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&printed).unwrap(), grant);
        let dir = std::env::temp_dir().join(format!("ai-cli-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("grant.json");
        let said = write_export(&grant, Some(path.as_path())).unwrap();
        assert!(said.starts_with("wrote SERVING_GRANT for 0xab to "), "{said}");
        assert!(said.ends_with("; post it before 1797416400000 (Unix ms)\n"), "{said}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), printed);
        let model = json!({ "op": "MODEL_REGISTER", "account": "0xab", "draft": {} });
        let said = write_export(&model, Some(path.as_path())).unwrap();
        assert!(!said.contains("post it before"), "only a grant lapses: {said}");
        let missing = dir.join("no-such-folder").join("m.json");
        assert!(write_export(&model, Some(missing.as_path())).unwrap_err().starts_with("cannot write "));
        std::fs::remove_dir_all(&dir).unwrap();
    }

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
        let kept = json!({ "runs": true, "height": 7, "models": [], "problem": "the model registry: timed out" });
        assert!(models_text(&kept).contains("kept from block 7; the last read failed: the model registry: timed out"));
        let lacks = json!({ "runs": false, "ruleVersion": 11, "problem": null });
        assert!(models_text(&lacks).contains("rule version 11 doesn't run the model registry"));
        assert!(models_text(&json!({ "runs": false })).contains("hasn't been read yet"));
        let failed = json!({ "runs": false, "ruleVersion": 11, "problem": "the chain API didn't answer" });
        assert!(providers_text(&failed).contains("wasn't read: the chain API didn't answer"));
    }

    #[test]
    fn records_that_cant_be_read_are_listed() {
        let p = json!({ "runs": true, "providers": [], "unread": [{ "number": 3, "problem": "no Provider record" }] });
        let t = providers_text(&p);
        assert!(t.contains("3  can't be read: no Provider record"), "{t}");
        assert!(!t.contains("no provider records"), "{t}");
        assert!(providers_text(&json!({ "runs": true, "providers": [] })).contains("no provider records"));
    }

    #[test]
    fn the_wallet_says_what_it_holds_and_where_the_setup_stands() {
        assert!(wallet_text(&json!({ "exists": false })).contains("no chain wallet"));
        let v = json!({
            "exists": true, "unlocked": false, "address": "0xab", "balanceText": "1.5", "readAt": { "height": 9 },
            "held": [{ "amountText": "2", "pendingId": "0x44" }], "provider": null, "keyListed": false,
            "authorized": false, "setup": { "running": true, "steps": [
                { "step": "provider", "state": "sent", "op": "PROVIDER_REGISTER", "txId": "0x1", "height": null },
            ], "problem": null },
        });
        let t = wallet_text(&v);
        assert!(t.contains("wallet 0xab (locked: chain wallet unlock)"), "{t}");
        assert!(t.contains("balance 1.5 $fake6529 at finalized block 9"), "{t}");
        assert!(t.contains("held for it: 2 $fake6529, 0x44"), "{t}");
        assert!(t.contains("no provider record"), "{t}");
        assert!(t.contains("provider setup, running:"), "{t}");
        assert!(t.contains("provider       sent      PROVIDER_REGISTER 0x1"), "{t}");
    }
}
