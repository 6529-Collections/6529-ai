//! The chain API client and the reader against a stand-in API over HTTP,
//! which serves the final state of the proposals' vectors as a validator's
//! `/v1/state` would, and drafts as `/v1/draft` would.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ai_chain::api::{ApiError, ChainApi, TxState};
use ai_chain::read;
use ai_chain::register::{self, Limits};
use ai_chain::tx::{Body, ModelRegister, Tx, TxHeader};
use ai_keys::{Address, B32};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn fixture(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn bytes(v: &Value) -> Vec<u8> {
    ai_keys::hex::decode(v.as_str().unwrap()).unwrap()
}

fn b32(v: &Value) -> B32 {
    ai_keys::hex::decode_fixed::<32>(v.as_str().unwrap()).unwrap()
}

/// What the stand-in serves.
struct Chain {
    network: B32,
    height: u64,
    time_ms: u64,
    ops: Vec<u16>,
    currency: B32,
    state: HashMap<String, String>,
    /// The next `/v1/draft` answer, and the bodies asked for.
    draft: Option<Value>,
    asked: Vec<Value>,
    submitted: Vec<String>,
    /// The txId `/v1/submit` answers with.
    submit_id: String,
    /// Records' reads, the counter's aside, answer a proxy's error page.
    failing: bool,
    /// Records' reads, the counter's aside, answer for the block before.
    records_behind: bool,
    /// State reads answer at the head block.
    at_head: bool,
    /// State reads answer `data: []`.
    no_value: bool,
    /// `/v1/status` answers 503.
    status_down: bool,
    /// What `/v1/status` gives as `head`, in place of the read stamp.
    status_head: Option<Value>,
    /// What `/v1/tx/...` answers; a 404 when `None`.
    tx: Option<Value>,
}

fn stamp(c: &Chain) -> Value {
    json!({
        "at": "finalized", "height": c.height, "root": ai_keys::hex32(&[7; 32]), "slot": 100, "time": c.time_ms,
        "finalizedHeight": c.height, "headHeight": c.height + 2, "network": ai_keys::hex32(&c.network),
    })
}

fn answer(c: &mut Chain, method: &str, path: &str, body: &str) -> (u16, Value) {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let read = stamp(c);
    if !query.is_empty() && query != format!("height={}", c.height) {
        return (409, json!({ "read": read, "error": { "code": "height_gone", "message": query } }));
    }
    match (method, path) {
        ("GET", "/v1/status") if c.status_down => {
            (503, json!({ "error": { "code": "not_ready", "message": "the node is catching up" } }))
        }
        ("GET", p) if p.starts_with("/v1/tx/") => match &c.tx {
            Some(d) => (200, json!({ "read": read, "data": d })),
            None => (404, json!({ "read": read, "error": { "code": "not_found", "message": path } })),
        },
        ("GET", "/v1/status") => (
            200,
            json!({ "data": { "node": "stand-in", "ready": true, "ruleVersion": 12,
                                                      "finalized": read, "head": c.status_head.clone().unwrap_or(read) } }),
        ),
        ("GET", "/v1/ops") => (
            200,
            json!({ "read": read, "data": {
            "ruleVersion": 12, "currencyAsset": ai_keys::hex32(&c.currency),
            "ops": c.ops.iter().map(|o| json!({ "opType": o })).collect::<Vec<_>>() } }),
        ),
        ("POST", "/v1/draft") => {
            c.asked.push(serde_json::from_str(body).unwrap());
            match c.draft.take() {
                Some(d) => (200, json!({ "read": read, "data": d })),
                None => (400, json!({ "read": read, "error": { "code": "bad", "message": "no draft set" } })),
            }
        }
        ("POST", "/v1/submit") => {
            let v: Value = serde_json::from_str(body).unwrap();
            c.submitted.push(v["signed"].as_str().unwrap().to_string());
            (200, json!({ "read": read, "data": { "txId": c.submit_id, "accepted": true } }))
        }
        ("GET", p) if c.failing && p.starts_with("/v1/state/") && !p.starts_with("/v1/state/0x0003") => {
            (502, json!(null))
        }
        ("GET", p) if p.starts_with("/v1/state/") => {
            let key = &p["/v1/state/".len()..];
            let value = c.state.get(key).cloned();
            let mut read = read;
            if c.records_behind && !key.starts_with("0x0003") {
                read["height"] = json!(c.height - 1);
            }
            if c.at_head {
                read["at"] = json!("head");
            }
            if c.no_value {
                return (200, json!({ "read": read, "data": [] }));
            }
            (200, json!({ "read": read, "data": { "key": key, "value": value } }))
        }
        _ => (404, json!({ "read": read, "error": { "code": "not_found", "message": path } })),
    }
}

/// Serves `chain` on 127.0.0.1 until the test ends; returns its base URL.
async fn serve(chain: Arc<Mutex<Chain>>) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else { return };
            let chain = chain.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 8192];
                // Read the head, then the body by its length.
                let (head, body) = loop {
                    let n = s.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..i]).to_string();
                        let len = head
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        while buf.len() < i + 4 + len {
                            let n = s.read(&mut tmp).await.unwrap_or(0);
                            if n == 0 {
                                return;
                            }
                            buf.extend_from_slice(&tmp[..n]);
                        }
                        break (head, String::from_utf8_lossy(&buf[i + 4..i + 4 + len]).to_string());
                    }
                };
                let mut first = head.lines().next().unwrap().split(' ');
                let (method, path) = (first.next().unwrap().to_string(), first.next().unwrap().to_string());
                let (status, v) = answer(&mut chain.lock().unwrap(), &method, &path, &body);
                // A proxy's error page, not JSON.
                let text = if status == 502 { "<html>502 Bad Gateway</html>".to_string() } else { v.to_string() };
                let out = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                    text.len()
                );
                let _ = s.write_all(out.as_bytes()).await;
            });
        }
    });
    format!("http://127.0.0.1:{port}")
}

fn chain_of(f: &Value, ops: Vec<u16>) -> Chain {
    let state = f["finalState"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["stateKey"].as_str().unwrap().to_string(), r["valueBytes"].as_str().unwrap().to_string()))
        .collect();
    Chain {
        network: b32(&f["networkId"]),
        height: f["lastBlock"]["height"].as_u64().unwrap(),
        time_ms: f["lastBlock"]["timeMs"].as_u64().unwrap(),
        ops,
        currency: register::fake6529(),
        state,
        draft: None,
        asked: Vec::new(),
        submitted: Vec::new(),
        submit_id: String::new(),
        failing: false,
        records_behind: false,
        at_head: false,
        no_value: false,
        status_down: false,
        status_head: None,
        tx: None,
    }
}

fn client(base: &str, network: Option<B32>) -> ChainApi {
    ChainApi::new(base, reqwest::Client::builder().build().unwrap(), network)
}

#[tokio::test]
async fn the_providers_are_listed_from_the_first_cuts_final_state() {
    let f = fixture(include_str!("first-cut.json"));
    let chain = Arc::new(Mutex::new(chain_of(&f, vec![0x1004, 0x1005, 0x1009])));
    let base = serve(chain.clone()).await;
    let api = client(&base, Some(b32(&f["networkId"])));
    let st = api.status().await.unwrap();
    assert_eq!(st.rule_version, Some(12));
    let (rv, ops, currency) = api.ops().await.unwrap();
    assert_eq!((rv, ops.len(), currency), (12, 3, register::fake6529()));

    let list = read::providers(&api).await.unwrap();
    assert_eq!(list.count, 3);
    assert!(list.problems.is_empty(), "{:?}", list.problems);
    assert_eq!(list.items.iter().map(|p| p.number).collect::<Vec<_>>(), [3, 2, 1], "newest first");
    let now = list.read.time_ms;
    for p in &list.items {
        // Every listed key's record was read, and the active ones count now.
        assert_eq!(p.keys.len(), p.record.keys.len());
        assert!(p.active_keys(now).len() <= p.keys.len());
    }
    // The vectors' paused provider and the one whose grant retired every
    // key are both skipped.
    let skipped: Vec<_> = list.items.iter().filter_map(|p| p.skip_reason(now)).collect();
    assert!(!skipped.is_empty());

    // One provider by its account, with its number.
    let p1 = &list.items[2];
    let (_, got) = read::provider_of(&api, &p1.address).await.unwrap();
    assert_eq!(got.unwrap(), *p1);
    let (_, none) = read::provider_of(&api, &Address([0x42; 20])).await.unwrap();
    assert!(none.is_none());

    // An API that stops answering partway through stops the listing: the
    // caller sees an error, not a short list.
    chain.lock().unwrap().failing = true;
    assert!(matches!(read::providers(&api).await, Err(ApiError::Refused { status: 502, .. })));
    chain.lock().unwrap().failing = false;

    // So does a record read that answers for another block than the one
    // the listing is pinned to.
    chain.lock().unwrap().records_behind = true;
    assert!(matches!(read::providers(&api).await, Err(ApiError::Shape(_))));
    chain.lock().unwrap().records_behind = false;

    // A listing reads a finalized block, never the head.
    chain.lock().unwrap().at_head = true;
    assert!(matches!(read::providers(&api).await, Err(ApiError::Shape(_))));
    chain.lock().unwrap().at_head = false;

    // A state answer without a value can't be read; it isn't read as a
    // record that doesn't exist, so a listing can't come back empty for it.
    chain.lock().unwrap().no_value = true;
    assert!(matches!(read::providers(&api).await, Err(ApiError::Shape(_))));
    chain.lock().unwrap().no_value = false;

    // A node that refuses its status says why.
    chain.lock().unwrap().status_down = true;
    assert!(matches!(api.status().await, Err(ApiError::Refused { status: 503, .. })));
    chain.lock().unwrap().status_down = false;

    // A transaction the node doesn't know yet is pending; an answer without
    // a status can't be read, rather than reading as pending.
    assert!(matches!(api.tx(&[5; 32]).await, Ok(TxState::Pending)));
    chain.lock().unwrap().tx = Some(json!({}));
    assert!(matches!(api.tx(&[5; 32]).await, Err(ApiError::Shape(_))));
    chain.lock().unwrap().tx = None;

    // An API that serves another network is refused.
    let wrong = client(&base, Some([9; 32]));
    assert!(matches!(wrong.status().await, Err(ApiError::OtherNetwork { .. })));

    // The head's stamp, when the node gives one that parses, and the
    // newest block time of the two.
    let time = chain.lock().unwrap().time_ms;
    let st = api.status().await.unwrap();
    assert_eq!((st.newest_ms(), st.head.map(|h| h.time_ms)), (Some(time), Some(time)));
    let mut head = stamp(&chain.lock().unwrap());
    head["time"] = json!(time + 5_000);
    chain.lock().unwrap().status_head = Some(head.clone());
    assert_eq!(api.status().await.unwrap().newest_ms(), Some(time + 5_000));
    // A node with no head stamp, or one that doesn't parse, still answers.
    for missing in [Value::Null, json!({ "height": "seven" })] {
        chain.lock().unwrap().status_head = Some(missing);
        let st = api.status().await.unwrap();
        assert_eq!((st.newest_ms(), st.head), (Some(time), None));
    }
    // A head stamp that names another network is refused.
    head["network"] = json!(ai_keys::hex32(&[9; 32]));
    chain.lock().unwrap().status_head = Some(head);
    assert!(matches!(api.status().await, Err(ApiError::OtherNetwork { .. })));
}

#[tokio::test]
async fn the_model_list_is_read_and_each_entry_hashes_to_its_id() {
    let f = fixture(include_str!("part-a-models.json"));
    let chain = Arc::new(Mutex::new(chain_of(&f, vec![0x1001, 0x1002, 0x1004, 0x1005, 0x1009])));
    let base = serve(chain).await;
    let api = client(&base, None);
    let list = read::models(&api).await.unwrap();
    assert_eq!(list.count, 5);
    assert_eq!(list.items.len(), 5, "{:?}", list.problems);
    for m in &list.items {
        assert_eq!(ai_chain::records::model_id(&m.entry.body), m.model_id);
    }
}

fn vector<'a>(f: &'a Value, op: &str, name: &str) -> &'a Value {
    f["vectors"].as_array().unwrap().iter().find(|v| v["opType"] == op && v["name"] == name).unwrap()
}

fn u64_of(v: &Value) -> u64 {
    v.as_u64().unwrap()
}

/// A provider record that names no document, as the service writes today,
/// goes out with `docCid` "0x" and `docHash` 32 zero bytes.
#[test]
fn a_record_without_a_document_exports_empty_bytes_and_a_zero_hash() {
    let record =
        Body::ProviderRegister { offers: 1, classes: 0, doc_cid: Vec::new(), doc_hash: [0; 32], contact: Vec::new() };
    let file = register::export(&[7; 32], &Address([9; 20]), &record);
    let body = &file["draft"]["body"];
    assert_eq!(body["docCid"], "0x");
    assert_eq!(body["docHash"], format!("0x{}", "00".repeat(32)));
    assert_eq!(body["contact"], json!([]));
}

/// The examples in docs/chain-export, which 6529.io's screens are built
/// against, are what `register::export` writes for the chain's accepted
/// vectors: the provider record's two operations, SERVING_GRANT's two
/// forms and a MODEL_REGISTER.
#[test]
fn the_export_examples_are_what_the_code_writes() {
    let f = fixture(include_str!("first-cut.json"));
    let net = b32(&f["networkId"]);
    let example = |text: &str| -> Value { serde_json::from_str(text).unwrap() };
    let signer = |v: &Value| Address::parse(v["signer"].as_str().unwrap()).unwrap();
    let keys = |b: &Value| -> Vec<B32> { b["keys"].as_array().unwrap().iter().map(b32).collect() };
    let proofs = |b: &Value| -> Vec<Vec<u8>> { b["keyProofs"].as_array().unwrap().iter().map(bytes).collect() };
    let byte = |v: &Value| u8::try_from(u64_of(v)).unwrap();
    let contact = |b: &Value| -> Vec<Vec<u8>> { b["contact"].as_array().unwrap().iter().map(bytes).collect() };

    let v =
        vector(&f, "0x1004", "PROVIDER_REGISTER accepted: the first provider, inference and VMs, one onion contact");
    let b = &v["body"];
    let record = Body::ProviderRegister {
        offers: byte(&b["offers"]),
        classes: byte(&b["classes"]),
        doc_cid: bytes(&b["docCid"]),
        doc_hash: b32(&b["docHash"]),
        contact: contact(b),
    };
    let file = register::export(&net, &signer(v), &record);
    assert_eq!(file, example(include_str!("../../../docs/chain-export/provider-register.json")));

    let v = vector(&f, "0x1005", "PROVIDER_UPDATE accepted: pause");
    let b = &v["body"];
    let update = Body::ProviderUpdate {
        expected_version: u32::try_from(u64_of(&b["expectedVersion"])).unwrap(),
        offers: byte(&b["offers"]),
        classes: byte(&b["classes"]),
        doc_cid: bytes(&b["docCid"]),
        doc_hash: b32(&b["docHash"]),
        pause: byte(&b["pause"]),
        contact: contact(b),
    };
    let file = register::export(&net, &signer(v), &update);
    assert_eq!(file, example(include_str!("../../../docs/chain-export/provider-update.json")));

    let v = vector(&f, "0x1009", "SERVING_GRANT accepted: two new keys, posted by another account");
    let b = &v["body"];
    let post = Body::ServingGrantPost {
        account: Address::parse(b["account"].as_str().unwrap()).unwrap(),
        auth_version: u64_of(&b["authVersion"]),
        keys: keys(b),
        key_proofs: proofs(b),
        key_count: u8::try_from(u64_of(&b["keyCount"])).unwrap(),
        post_before: u64_of(&b["postBefore"]),
        anchor_epoch: u64_of(&b["anchorEpoch"]),
        anchor_mix: b32(&b["anchorMix"]),
        signature: bytes(&b["signature"]),
    };
    let file = register::export(&net, &signer(v), &post);
    assert_eq!(file, example(include_str!("../../../docs/chain-export/grant-form-1.json")));

    let v = vector(&f, "0x1009", "SERVING_GRANT accepted: the own form, posted by the account itself, while PAUSED");
    let b = &v["body"];
    let own = Body::ServingGrantOwn {
        account: Address::parse(b["account"].as_str().unwrap()).unwrap(),
        auth_version: u64_of(&b["authVersion"]),
        keys: keys(b),
        key_proofs: proofs(b),
        key_count: u8::try_from(u64_of(&b["keyCount"])).unwrap(),
        post_before: u64_of(&b["postBefore"]),
        post_before_seconds: u64_of(&b["postBeforeSeconds"]),
    };
    let file = register::export(&net, &signer(v), &own);
    assert_eq!(file, example(include_str!("../../../docs/chain-export/grant-form-2.json")));

    let m = fixture(include_str!("part-a-models.json"));
    let v = vector(&m, "0x1001", "MODEL_REGISTER accepted: a text model llama.cpp runs, Apache-2.0");
    let b = &v["body"];
    let small = |name: &str| u64_of(&b[name]);
    let model = Body::ModelRegister(ModelRegister {
        kind: u8::try_from(small("kind")).unwrap(),
        inputs: u8::try_from(small("inputs")).unwrap(),
        outputs: u16::try_from(small("outputs")).unwrap(),
        files_cid: bytes(&b["filesCid"]),
        cid_profile: u8::try_from(small("cidProfile")).unwrap(),
        files_root: b32(&b["filesRoot"]),
        total_bytes: small("totalBytes"),
        license_id: u16::try_from(small("licenseId")).unwrap(),
        license_class: u8::try_from(small("licenseClass")).unwrap(),
        conditions: u32::try_from(small("conditions")).unwrap(),
        engines: u16::try_from(small("engines")).unwrap(),
        manifest_cid: bytes(&b["manifestCid"]),
        manifest_sha256: b32(&b["manifestSha256"]),
        base_model_id: b32(&b["baseModelId"]),
        relation: u8::try_from(small("relation")).unwrap(),
        audit_ref: Vec::new(),
    });
    assert!(b["auditRef"].as_array().unwrap().is_empty());
    let file = register::export(&b32(&m["networkId"]), &signer(v), &model);
    assert_eq!(file, example(include_str!("../../../docs/chain-export/model.json")));
}

/// A grant's export names SERVING_GRANT's own form, the wallet that signs
/// it, and when the grant lapses.
#[test]
fn a_grants_export_names_its_form_and_when_it_lapses() {
    let account = Address([5; 20]);
    let body = Body::ServingGrantOwn {
        account,
        auth_version: 2,
        keys: vec![[3; 32]],
        key_proofs: vec![vec![4; 64]],
        key_count: 1,
        post_before: 1_800_000_000_000,
        post_before_seconds: 1_800_000_000,
    };
    let file = register::export(&[9; 32], &account, &body);
    assert_eq!(file["op"], "SERVING_GRANT");
    assert_eq!(file["postBefore"], 1_800_000_000_000_u64);
    let draft = &file["draft"];
    assert_eq!(draft["opType"], "0x1009");
    assert_eq!(draft["variantCase"], 2);
    assert_eq!(draft["signer"], account.to_string());
    assert_eq!(draft["principal"], ai_keys::hex32(&[0; 32]));
    assert_eq!(draft["keyType"], 1);
    // Integers of 64 bits are decimal strings in the body, and the key
    // count, a byte, a number.
    assert_eq!(draft["body"]["authVersion"], "2");
    assert_eq!(draft["body"]["postBefore"], "1800000000000");
    assert_eq!(draft["body"]["postBeforeSeconds"], "1800000000");
    assert_eq!(draft["body"]["keyCount"], 1);
}

/// A draft the node answers with the vector's own bytes is taken; one whose
/// bytes the node changed is refused before any wallet sees it.
#[tokio::test]
async fn a_draft_is_taken_only_when_it_is_this_computers_encoding() {
    let f = fixture(include_str!("first-cut.json"));
    let net = b32(&f["networkId"]);
    // The vectors' first accepted PROVIDER_REGISTER.
    let v = f["vectors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["opType"] == "0x1004" && v["admitted"] == true && v["name"].as_str().unwrap().contains("accepted"))
        .unwrap()
        .clone();
    let t = &v["tx"];
    let header = TxHeader::decode(&bytes(&t["ceHeader"])).unwrap();
    let b = &v["body"];
    let body = Body::ProviderRegister {
        offers: b["offers"].as_u64().unwrap() as u8,
        classes: b["classes"].as_u64().unwrap() as u8,
        doc_cid: bytes(&b["docCid"]),
        doc_hash: b32(&b["docHash"]),
        contact: b["contact"].as_array().unwrap().iter().map(bytes).collect(),
    };
    let tx = Tx { header, body: body.clone() };
    let account = Address::parse(v["signer"].as_str().unwrap()).unwrap();
    let good = json!({ "txId": t["txId"], "unsigned": ai_keys::hex::encode0x(&tx.unsigned(&net)), "typedData": {} });

    let chain = Arc::new(Mutex::new(chain_of(&f, vec![0x1004, 0x1005, 0x1009])));
    let base = serve(chain.clone()).await;
    let api = client(&base, Some(net));

    chain.lock().unwrap().draft = Some(good.clone());
    chain.lock().unwrap().submit_id = t["txId"].as_str().unwrap().to_string();
    // This computer's clock at the vector's drafting time.
    let at = Limits { now_ms: tx.header.not_before + 1_000, ..Limits::default() };
    let p = register::prepare(&api, &net, &account, body.clone(), at).await.unwrap();
    assert_eq!(p.tx_id, b32(&t["txId"]));
    assert_eq!(p.typed_data["primaryType"], "ProviderRegister");
    assert_eq!(p.typed_data["domain"]["salt"], ai_keys::hex32(&net));
    // The node was asked for this operation by this signer.
    let asked = chain.lock().unwrap().asked[0].clone();
    assert_eq!(asked["opType"], "0x1004");
    assert_eq!(asked["signer"], account.to_string());
    assert_eq!(asked["body"]["contact"], b["contact"]);
    // The export file carries the same request, for a wallet's page to send.
    let file = register::export(&net, &account, &body);
    assert_eq!(file["draft"], asked);
    assert_eq!(file["format"], register::EXPORT_FORMAT);
    assert_eq!(file["op"], "PROVIDER_REGISTER");
    assert_eq!(file["network"], ai_keys::hex32(&net));
    assert_eq!(file["account"], account.to_string());
    assert!(file.get("postBefore").is_none(), "only a grant lapses");
    // The signature goes in, and only the account's.
    let sig: [u8; 65] = bytes(&t["signature"]).try_into().unwrap();
    assert_eq!(p.signed(&account, &sig).unwrap(), bytes(&t["signedTx"]));
    assert!(p.signed(&Address([1; 20]), &sig).is_err());
    let sent = api.submit(&p.signed(&account, &sig).unwrap()).await.unwrap();
    assert_eq!(sent, p.tx_id);
    assert_eq!(chain.lock().unwrap().submitted, [t["signedTx"].as_str().unwrap()]);

    // The node changes a byte of the body: refused.
    let mut bad_unsigned = tx.unsigned(&net);
    let n = bad_unsigned.len();
    bad_unsigned[n - 6] ^= 1;
    chain.lock().unwrap().draft =
        Some(json!({ "txId": t["txId"], "unsigned": ai_keys::hex::encode0x(&bad_unsigned), "typedData": {} }));
    assert!(register::prepare(&api, &net, &account, body.clone(), at).await.is_err());

    // The node's txId differs from the bytes: refused.
    chain.lock().unwrap().draft = Some(json!({ "txId": ai_keys::hex32(&[3; 32]),
        "unsigned": ai_keys::hex::encode0x(&tx.unsigned(&net)), "typedData": {} }));
    assert!(register::prepare(&api, &net, &account, body.clone(), at).await.is_err());

    // A maxFee over this computer's limit: refused.
    chain.lock().unwrap().draft = Some(good.clone());
    let low = Limits { max_fee: tx.header.max_fee - 1, ..at };
    let e = register::prepare(&api, &net, &account, body.clone(), low).await.unwrap_err();
    assert!(e.contains("maxFee"), "{e}");

    // A window that opens a week after this computer's clock: refused, so a
    // node can't hold signed bytes to post later.
    chain.lock().unwrap().draft = Some(good.clone());
    let early = Limits { now_ms: tx.header.not_before - 7 * 24 * 3_600_000, ..at };
    let e = register::prepare(&api, &net, &account, body.clone(), early).await.unwrap_err();
    assert!(e.contains("isn't open now"), "{e}");
    // A window 3 hours after the clock is taken with a 6-hour allowance, as
    // on a chain clock that runs fast and moves on between the read and
    // the draft.
    chain.lock().unwrap().draft = Some(good.clone());
    let fast = Limits { now_ms: tx.header.not_before - 3 * 3_600_000, max_skew_ms: 6 * 3_600_000, ..at };
    assert!(register::prepare(&api, &net, &account, body.clone(), fast).await.is_ok());

    // Another nonce lane: refused.
    let mut lane = tx.clone();
    lane.header.nonce_lane = 1;
    chain.lock().unwrap().draft = Some(json!({ "txId": ai_keys::hex32(&lane.tx_id(&net)),
        "unsigned": ai_keys::hex::encode0x(&lane.unsigned(&net)), "typedData": {} }));
    let e = register::prepare(&api, &net, &account, body.clone(), at).await.unwrap_err();
    assert!(e.contains("nonce lane"), "{e}");

    // A draft for another network than the operator's: refused.
    chain.lock().unwrap().draft = Some(good);
    let e = register::prepare(&api, &[9; 32], &account, body, at).await.unwrap_err();
    assert!(e.contains("another network"), "{e}");
}
