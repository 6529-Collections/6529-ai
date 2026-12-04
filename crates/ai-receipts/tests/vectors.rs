//! The receipts and the hourly leaf of part B's test vectors, rebuilt here
//! byte for byte: each CE, digest, tree leaf and signature, and the leaf's
//! root over its four receipts. `part-b-offchain.json` holds them, copied
//! from the vectors file its `source` names.

use ai_keys::serving::ServingKey;
use ai_keys::{keccak256, B32};
use ai_receipts::tree;
use ai_receipts::typed::{AiHourLeaf, AiReceipt, SignedLeaf, SignedReceipt, LEAF_TYPE, RECEIPT_TYPE};
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("part-b-offchain.json")).unwrap()
}

fn b32(v: &Value) -> B32 {
    ai_keys::hex::decode_fixed::<32>(v.as_str().unwrap()).unwrap()
}

fn n<T: TryFrom<u64>>(v: &Value) -> T
where
    T::Error: std::fmt::Debug,
{
    T::try_from(v.as_u64().unwrap()).unwrap()
}

fn receipt(f: &Value) -> AiReceipt {
    AiReceipt {
        v: n(&f["v"]),
        provider: b32(&f["provider"]),
        key_index: n(&f["keyIndex"]),
        hour: n(&f["hour"]),
        index: n(&f["index"]),
        channel_id: b32(&f["channelId"]),
        request_id: b32(&f["requestId"]),
        prev_receipt: b32(&f["prevReceipt"]),
        model_id: b32(&f["modelId"]),
        class: n(&f["class"]),
        engine_build: b32(&f["engineBuild"]),
        decode_mode: n(&f["decodeMode"]),
        temperature_milli: n(&f["temperatureMilli"]),
        seed: n(&f["seed"]),
        sampler_hash: b32(&f["samplerHash"]),
        request_commit: b32(&f["requestCommit"]),
        input_commit: b32(&f["inputCommit"]),
        output_commit: b32(&f["outputCommit"]),
        n_in: n(&f["nIn"]),
        n_out: n(&f["nOut"]),
        price_in_per_m: u128::from(f["priceInPerM"].as_u64().unwrap()),
        price_out_per_m: u128::from(f["priceOutPerM"].as_u64().unwrap()),
        charge: u128::from(f["charge"].as_u64().unwrap()),
        cumulative: u128::from(f["cumulative"].as_u64().unwrap()),
        started_at: n(&f["startedAt"]),
        ttft_ms: n(&f["ttftMs"]),
        duration_ms: n(&f["durationMs"]),
        finish: n(&f["finish"]),
    }
}

/// Part B's test serving key `i` (from 1): its seed is
/// `keccak256("6529 AI test serving key <i>")`.
fn test_key(i: usize) -> ServingKey {
    ServingKey::from_secret(keccak256(format!("6529 AI test serving key {i}").as_bytes()))
}

#[test]
fn the_type_strings_and_type_hashes_are_part_bs() {
    let f = fixture();
    let types = &f["offchainTypes"];
    assert_eq!(types["AiReceipt"]["encodeType"], RECEIPT_TYPE);
    assert_eq!(types["AiHourLeaf"]["encodeType"], LEAF_TYPE);
    assert_eq!(b32(&types["AiReceipt"]["typeHash"]), keccak256(RECEIPT_TYPE.as_bytes()));
    assert_eq!(b32(&types["AiHourLeaf"]["typeHash"]), keccak256(LEAF_TYPE.as_bytes()));
    assert_eq!(b32(&types["AiReceipt"]["domain"]["salt"]), ai_keys::network::registry_domain("6529-ai"));
}

#[test]
fn receipts_and_the_leaf_match_part_bs_bytes() {
    let f = fixture();
    let net = b32(&f["networkId"]);
    let mut a_leaves = Vec::new();
    let mut checked = 0;
    for o in f["offchain"].as_array().unwrap() {
        let label = o["label"].as_str().unwrap();
        let sig = ai_keys::hex::decode_fixed::<64>(o["signature"].as_str().unwrap()).unwrap();
        let ce = ai_keys::hex::decode(o["ce"].as_str().unwrap()).unwrap();
        // Provider A's key 0 signs with test key 1, and B's key 0 with test
        // key 4.
        let key = if label.starts_with("A ") { test_key(1) } else { test_key(4) };
        match o["type"].as_str().unwrap() {
            "AiReceipt" => {
                let r = receipt(&o["fields"]);
                assert_eq!(r.ce(), ce, "{label}: CE");
                assert_eq!(AiReceipt::from_ce(&ce).unwrap(), r, "{label}: decoded");
                let digest = r.digest(&net);
                assert_eq!(digest, b32(&o["digest"]), "{label}: digest");
                assert_eq!(tree::receipt_leaf(&digest), b32(&o["treeLeaf"]), "{label}: tree leaf");
                let signed = SignedReceipt::sign(r, &key, &net);
                assert_eq!(signed.sig, sig, "{label}: signature");
                assert!(signed.verify(&key.public(), &net), "{label}: verifies");
                if label.starts_with("A key 0, hour h0, receipt") {
                    a_leaves.push(b32(&o["treeLeaf"]));
                }
            }
            "AiHourLeaf" => {
                let x = &o["fields"];
                let l = AiHourLeaf {
                    provider: b32(&x["provider"]),
                    key_index: n(&x["keyIndex"]),
                    hour: n(&x["hour"]),
                    count: n(&x["count"]),
                    receipts_root: b32(&x["receiptsRoot"]),
                    gross: u128::from(x["gross"].as_u64().unwrap()),
                };
                assert_eq!(l.ce(), ce, "{label}: CE");
                assert_eq!(l.digest(&net), b32(&o["digest"]), "{label}: digest");
                assert_eq!(tree::hour_leaf(&l.digest(&net)), b32(&o["treeLeaf"]), "{label}: tree leaf");
                let signed = SignedLeaf::sign(l, &key, &net);
                assert_eq!(signed.sig, sig, "{label}: signature");
            }
            t => panic!("{t}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 6);
    // The leaf's root is the tree over A key 0's four receipts of h0.
    assert_eq!(a_leaves.len(), 4);
    let leaf = f["offchain"].as_array().unwrap().iter().find(|o| o["type"] == "AiHourLeaf").unwrap();
    assert_eq!(tree::root(tree::HOUR_RECEIPTS, &a_leaves), b32(&leaf["fields"]["receiptsRoot"]));
}
