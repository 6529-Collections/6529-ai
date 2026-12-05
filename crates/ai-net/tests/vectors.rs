//! The network's typed receipts and vouchers against the chain's own test
//! vectors, the files `ai-receipts` and `ai-pay` copy from the chain:
//! part B's four receipts of one channel run through a payer's tab as the
//! network reads their money fields; its receipt without a channel is the
//! form a request without a voucher gets; its hourly leaf crosses
//! `/6529/ai/1/receipt` in a path answer and checks; and part A's two
//! vouchers cross the stream's wire form with their digests and
//! signatures unchanged.

use ai_keys::serving::ServingKey;
use ai_keys::{keccak256, B32};
use ai_net::frames::VoucherWire;
use ai_net::receipts::{check_no_money, money_of, PathAnswer};
use ai_pay::messages::{PayKey, PaySigner};
use ai_pay::tab::{PayerTab, Prices, Terms};
use ai_receipts::held::{Answer, Held, Status};
use ai_receipts::hours::Inclusion;
use ai_receipts::tree;
use ai_receipts::typed::{SignedLeaf, SignedReceipt, Wire};
use serde_json::Value;

fn part_b() -> Value {
    serde_json::from_str(include_str!("../../ai-receipts/tests/part-b-offchain.json")).unwrap()
}

fn part_a() -> Value {
    serde_json::from_str(include_str!("../../ai-pay/tests/part-a-offchain.json")).unwrap()
}

fn b32(v: &Value) -> B32 {
    ai_keys::hex::decode_fixed::<32>(v.as_str().unwrap()).unwrap()
}

/// Part B's test serving key `i`, as `ai-receipts`' vector test derives it.
fn test_key(i: usize) -> ServingKey {
    ServingKey::from_secret(keccak256(format!("6529 AI test serving key {i}").as_bytes()))
}

/// The signed objects whose label starts with `prefix`, in the file's order.
fn signed(f: &Value, prefix: &str) -> Vec<(Wire, B32)> {
    f["offchain"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["label"].as_str().unwrap().starts_with(prefix))
        .map(|o| {
            let w = Wire { ce: o["ce"].as_str().unwrap().into(), sig: o["signature"].as_str().unwrap().into() };
            (w, b32(&o["digest"]))
        })
        .collect()
}

fn a_receipts(f: &Value) -> Vec<(SignedReceipt, B32)> {
    signed(f, "A key 0, hour h0, receipt")
        .into_iter()
        .map(|(w, d)| (SignedReceipt::from_wire(&w).unwrap(), d))
        .collect()
}

#[test]
fn part_bs_channel_receipts_chain_in_a_payers_tab() {
    let f = part_b();
    let net = b32(&f["networkId"]);
    let receipts = a_receipts(&f);
    assert_eq!(receipts.len(), 4);
    let first = &receipts[0].0.receipt;
    let prices = Prices { in_per_m: first.price_in_per_m, out_per_m: first.price_out_per_m };
    let signer = PaySigner::from_secret([3; 32]);
    let key = signer.pay_key();
    let mut tab = PayerTab::new(first.channel_id, first.provider, u128::MAX, Terms::new(prices), net, signer);
    for (r, digest) in &receipts {
        let x = &r.receipt;
        assert!(r.verify(&test_key(1).public(), &net), "signed by A's key");
        let money = money_of(r, &net);
        assert_eq!(money.digest, *digest, "the digest the network reads is part B's");
        tab.open(u64::from(x.n_in), 1_000).unwrap();
        assert!(tab.on_tokens(u64::from(x.n_out), 1_000).is_none(), "the credit window covers the reply");
        let ack = tab.on_receipt(&money, u64::from(x.n_out), 1_000).unwrap();
        assert_eq!(ack.voucher.last_receipt, *digest, "the ack names the receipt");
        // The ack crosses the stream's wire form as it was signed.
        let wire = ai_net::tabs::to_wire(&ack, &key);
        let (back, k) = ai_net::tabs::from_wire(&wire, first.provider).unwrap();
        assert_eq!((back, k), (ack, key));
    }
    let leaf = signed(&f, "A key 0, hour h0, leaf");
    let leaf = SignedLeaf::from_wire(&leaf[0].0).unwrap();
    assert_eq!(tab.charged(), leaf.leaf.gross, "the tab's total is the leaf's gross");
}

#[test]
fn a_payers_tab_refuses_part_bs_receipts_out_of_order_or_changed() {
    let f = part_b();
    let net = b32(&f["networkId"]);
    let receipts = a_receipts(&f);
    let x = &receipts[0].0.receipt;
    let prices = Prices { in_per_m: x.price_in_per_m, out_per_m: x.price_out_per_m };
    let tab =
        || PayerTab::new(x.channel_id, x.provider, u128::MAX, Terms::new(prices), net, PaySigner::from_secret([3; 32]));
    let mut t = tab();
    t.open(64, 1_000).unwrap();
    let second = &receipts[1].0;
    let e = t.on_receipt(&money_of(second, &net), u64::from(second.receipt.n_out), 1_000).unwrap_err();
    assert!(e.contains("total") || e.contains("follow"), "{e}");
    let mut t = tab();
    t.open(64, 1_000).unwrap();
    let mut changed = money_of(&receipts[0].0, &net);
    changed.cumulative += 1;
    assert!(t.on_receipt(&changed, u64::from(x.n_out), 1_000).is_err(), "a total that doesn't add up");
    let mut t = tab();
    t.open(64, 1_000).unwrap();
    assert!(t.on_receipt(&money_of(&receipts[0].0, &net), u64::from(x.n_out) + 1, 1_000).is_err(), "another count");
}

#[test]
fn a_receipt_without_a_tab_is_part_bs_receipt_without_a_channel() {
    let f = part_b();
    let b = signed(&f, "B key 0, hour h0, receipt");
    let b = SignedReceipt::from_wire(&b[0].0).unwrap();
    assert!(b.verify(&test_key(4).public(), &b32(&f["networkId"])));
    check_no_money(&b).unwrap();
    for (r, _) in a_receipts(&f) {
        assert!(check_no_money(&r).is_err(), "a receipt on a channel, with prices");
    }
}

#[test]
fn a_path_answer_carries_part_bs_leaf_and_checks() {
    let f = part_b();
    let net = b32(&f["networkId"]);
    let receipts = a_receipts(&f);
    let leaves: Vec<B32> = receipts.iter().map(|(_, d)| tree::receipt_leaf(d)).collect();
    let leaf = SignedLeaf::from_wire(&signed(&f, "A key 0, hour h0, leaf")[0].0).unwrap();
    let key = test_key(1).public();
    let held = Held::open(None, net, 0, u64::MAX).unwrap();
    for (i, (r, digest)) in receipts.iter().enumerate() {
        let path = Inclusion { leaf: leaf.clone(), index: i as u32, siblings: tree::path(&leaves, i) };
        let text = serde_json::to_string(&PathAnswer::Path { path: path.wire() }).unwrap();
        let PathAnswer::Path { path } = serde_json::from_str(&text).unwrap() else { panic!("{text}") };
        let path = Inclusion::from_wire(&path).unwrap();
        path.check(r, &key, &net).unwrap();
        held.take(r.clone(), key, "peer", 0).unwrap();
        let end = (u64::from(r.receipt.hour) + 1) * 3_600_000;
        assert_eq!(held.answered(digest, Answer::Path(path.clone()), end + 600_000), Status::Included);
        // The same path for another index doesn't check.
        let wrong = Inclusion { index: (i as u32 + 1) % 4, ..path };
        assert!(wrong.check(r, &key, &net).is_err());
    }
    let unknown = serde_json::to_string(&PathAnswer::Unknown { leaf: leaf.wire() }).unwrap();
    assert!(unknown.contains("\"answer\":\"unknown\""), "{unknown}");
    for a in [PathAnswer::NotYet, PathAnswer::NoHour, PathAnswer::Busy] {
        let t = serde_json::to_string(&a).unwrap();
        assert_eq!(serde_json::from_str::<PathAnswer>(&t).unwrap(), a);
    }
}

#[test]
fn part_as_vouchers_cross_the_wire_unchanged() {
    let f = part_a();
    let net = b32(&f["networkId"]);
    for m in f["messages"].as_array().unwrap().iter().filter(|m| m["type"] == "AiVoucher") {
        let v = &m["value"];
        let ed = m["name"].as_str().unwrap().contains("Ed25519");
        let (key_type, key) = if ed {
            (2, f["voucherKey1"]["publicKey"].as_str().unwrap().to_string())
        } else {
            (1, f["secpVoucherKey"]["word"].as_str().unwrap().to_string())
        };
        let w = VoucherWire {
            channel_id: v["channelId"].as_str().unwrap().into(),
            cumulative: v["cumulative"].as_u64().unwrap().to_string(),
            increase: v["increase"].as_u64().unwrap().to_string(),
            seq: v["seq"].as_u64().unwrap(),
            last_receipt: v["lastReceipt"].as_str().unwrap().into(),
            issued_at: v["issuedAt"].as_u64().unwrap(),
            key_type,
            key,
            sig: m["signature"].as_str().unwrap().into(),
        };
        let (sv, k) = ai_net::tabs::from_wire(&w, b32(&v["provider"])).unwrap();
        assert_eq!(sv.voucher.digest(&net), b32(&m["digest"]), "{}", m["name"]);
        assert!(k.verifies(&sv.voucher.digest(&net), &sv.sig), "{}", m["name"]);
        assert_eq!(k.key_type(), key_type);
        assert_eq!(ai_net::tabs::to_wire(&sv, &k), w, "back to the same wire form");
        // Filled in by a provider of another account, the digest moves and
        // the signature fails.
        let (other, _) = ai_net::tabs::from_wire(&w, [9; 32]).unwrap();
        assert!(!k.verifies(&other.voucher.digest(&net), &other.sig));
        let _ = PayKey::new(key_type, b32(&Value::String(w.key.clone()))).unwrap();
    }
}
