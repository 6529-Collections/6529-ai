//! Transactions and records rebuilt from their fields, checked byte for
//! byte against the vectors of 6529 AI's proposals for module 0x10:
//! `first-cut.json` (PROVIDER_REGISTER, PROVIDER_UPDATE, SERVING_GRANT),
//! `part-a-models.json` (MODEL_REGISTER, MODEL_WITHDRAW) and
//! `stage1-channels.json` (CHANNEL_OPEN, CHANNEL_CLAIM, CHANNEL_CLOSE_COOP,
//! from the stage 1 draft). Each file's `source` names the vectors file and
//! commit it was copied from. `stage2a-champions.json` holds seven vectors of
//! the minimal page for founder-run champions: CHAMPION_CREATE with the
//! champion wallet's consent, CHAMPION_UPDATE and STORE_ROOT_SET.
//!
//! For each transaction: the header's and the body's CE, both EIP-712
//! hashes, the type string, the txId and the signed bytes. Where the
//! vector's signature recovers to its signer, signing the txId with the
//! signer's test secret gives that signature again.

use ai_chain::records::{self, Channel, ModelEntry, Provider, ServingKey};
use ai_chain::tx::{chain_domain, AuditRef, Body, ModelRegister, Tx, TxHeader};
use ai_keys::eip712::{recover, sign};
use ai_keys::{keccak256, Address, B32};
use serde_json::Value;

fn fixture(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn bytes(v: &Value) -> Vec<u8> {
    ai_keys::hex::decode(v.as_str().unwrap()).unwrap()
}

fn b32(v: &Value) -> B32 {
    ai_keys::hex::decode_fixed::<32>(v.as_str().unwrap()).unwrap()
}

fn addr(v: &Value) -> Address {
    Address::parse(v.as_str().unwrap()).unwrap()
}

fn num(v: &Value) -> u64 {
    v.as_u64().unwrap_or_else(|| v.as_str().unwrap().parse().unwrap())
}

fn list(v: &Value) -> Vec<Vec<u8>> {
    v.as_array().unwrap().iter().map(bytes).collect()
}

fn list32(v: &Value) -> Vec<B32> {
    v.as_array().unwrap().iter().map(b32).collect()
}

/// A test account's secret, from the fixture's `accounts`.
fn secret(f: &Value, signer: &str) -> [u8; 32] {
    let s = &f["accounts"][signer];
    if let Some(n) = s["int"].as_u64() {
        let mut k = [0u8; 32];
        k[24..].copy_from_slice(&n.to_be_bytes());
        k
    } else if let Some(h) = s["hex"].as_str() {
        ai_keys::hex::decode_fixed::<32>(h).unwrap()
    } else {
        keccak256(s["keccak"].as_str().unwrap().as_bytes())
    }
}

fn audit_ref(a: &Value) -> AuditRef {
    AuditRef {
        int_files_root: b32(&a["intFilesRoot"]),
        int_spec_sha256: b32(&a["intSpecSha256"]),
        intref_build: b32(&a["intrefBuild"]),
        commit_scheme: num(&a["commitScheme"]) as u16,
        prover_config_root: b32(&a["proverConfigRoot"]),
        max_context: num(&a["maxContext"]) as u32,
        decode_modes: num(&a["decodeModes"]) as u8,
        proof_kinds: a["proofKinds"].as_array().unwrap().iter().map(|k| num(k) as u16).collect(),
    }
}

fn model_register(b: &Value) -> ModelRegister {
    ModelRegister {
        kind: num(&b["kind"]) as u8,
        inputs: num(&b["inputs"]) as u8,
        outputs: num(&b["outputs"]) as u16,
        files_cid: bytes(&b["filesCid"]),
        cid_profile: num(&b["cidProfile"]) as u8,
        files_root: b32(&b["filesRoot"]),
        total_bytes: num(&b["totalBytes"]),
        license_id: num(&b["licenseId"]) as u16,
        license_class: num(&b["licenseClass"]) as u8,
        conditions: num(&b["conditions"]) as u32,
        engines: num(&b["engines"]) as u16,
        manifest_cid: bytes(&b["manifestCid"]),
        manifest_sha256: b32(&b["manifestSha256"]),
        base_model_id: b32(&b["baseModelId"]),
        relation: num(&b["relation"]) as u8,
        audit_ref: b["auditRef"].as_array().unwrap().iter().map(audit_ref).collect(),
    }
}

fn body_of(v: &Value) -> Body {
    let b = &v["body"];
    let key_count = |b: &Value| b.get("keyCount").map(num).unwrap_or(b["keys"].as_array().unwrap().len() as u64) as u8;
    match (v["opType"].as_str().unwrap(), v["variantCase"].as_u64()) {
        ("0x1001", _) => Body::ModelRegister(model_register(b)),
        ("0x1002", _) => Body::ModelWithdraw { model_id: b32(&b["modelId"]) },
        ("0x1004", _) => Body::ProviderRegister {
            offers: num(&b["offers"]) as u8,
            classes: num(&b["classes"]) as u8,
            doc_cid: bytes(&b["docCid"]),
            doc_hash: b32(&b["docHash"]),
            contact: list(&b["contact"]),
        },
        ("0x1005", _) => Body::ProviderUpdate {
            expected_version: num(&b["expectedVersion"]) as u32,
            offers: num(&b["offers"]) as u8,
            classes: num(&b["classes"]) as u8,
            doc_cid: bytes(&b["docCid"]),
            doc_hash: b32(&b["docHash"]),
            pause: num(&b["pause"]) as u8,
            contact: list(&b["contact"]),
        },
        ("0x1009", Some(1)) => Body::ServingGrantPost {
            account: addr(&b["account"]),
            auth_version: num(&b["authVersion"]),
            keys: list32(&b["keys"]),
            key_proofs: list(&b["keyProofs"]),
            key_count: key_count(b),
            post_before: num(&b["postBefore"]),
            anchor_epoch: num(&b["anchorEpoch"]),
            anchor_mix: b32(&b["anchorMix"]),
            signature: bytes(&b["signature"]),
        },
        ("0x1009", Some(2)) => Body::ServingGrantOwn {
            account: addr(&b["account"]),
            auth_version: num(&b["authVersion"]),
            keys: list32(&b["keys"]),
            key_proofs: list(&b["keyProofs"]),
            key_count: key_count(b),
            post_before: num(&b["postBefore"]),
            post_before_seconds: b
                .get("postBeforeSeconds")
                .map(num)
                .unwrap_or_else(|| ai_chain::tx::secs(num(&b["postBefore"]))),
        },
        ("0x1010", _) => Body::ChannelOpen {
            provider: b32(&b["provider"]),
            amount: num128(&b["amount"]),
            expires_at: num(&b["expiresAt"]),
            key_type: num(&b["keyType"]) as u8,
            key: b32(&b["key"]),
        },
        ("0x1012", _) => Body::ChannelClaim {
            channel_id: b32(&b["channelId"]),
            cumulative: num128(&b["cumulative"]),
            increase: num128(&b["increase"]),
            seq: num(&b["seq"]),
            last_receipt: b32(&b["lastReceipt"]),
            issued_at: num(&b["issuedAt"]),
            signature: bytes(&b["signature"]),
        },
        ("0x1013", _) => Body::ChannelCloseCoop {
            channel_id: b32(&b["channelId"]),
            final_paid: num128(&b["finalPaid"]),
            payer_sig: bytes(&b["payerSig"]),
            provider_sig: bytes(&b["providerSig"]),
            valid_until: num(&b["validUntil"]),
        },
        other => panic!("no body for {other:?}"),
    }
}

/// A u128 given as a JSON number or a decimal string.
fn num128(v: &Value) -> u128 {
    v.as_u64()
        .map(u128::from)
        .unwrap_or_else(|| v.as_str().map_or_else(|| v.to_string(), String::from).parse().unwrap())
}

/// Rebuilds every transaction of a fixture. Each envelope signature that
/// recovers to its vector's signer is made again from the signer's secret;
/// returns how many transactions there are and the names of those whose
/// signature doesn't recover to the signer, for the caller to name.
fn check_transactions(f: &Value) -> (usize, Vec<String>) {
    let net = b32(&f["networkId"]);
    let mut not_theirs = Vec::new();
    let all = f["vectors"].as_array().unwrap();
    for v in all {
        let name = v["name"].as_str().unwrap();
        let t = &v["tx"];
        let header = TxHeader::decode(&bytes(&t["ceHeader"])).unwrap();
        assert_eq!(header.ce(), bytes(&t["ceHeader"]), "{name}: header CE");
        let tx = Tx { header, body: body_of(v) };
        assert_eq!(tx.body.ce(), bytes(&t["ceBody"]), "{name}: body CE");
        assert_eq!(tx.body.encode_type(), t["encodeType"].as_str().unwrap(), "{name}: type");
        assert_eq!(chain_domain(&net).separator(), b32(&t["domainSeparator"]), "{name}: domain");
        assert_eq!(tx.header_hash(), b32(&t["headerHash"]), "{name}: header hash");
        assert_eq!(tx.payload_hash(), b32(&t["payloadHash"]), "{name}: payload hash");
        let id = tx.tx_id(&net);
        assert_eq!(id, b32(&t["txId"]), "{name}: txId");
        let sig = bytes(&t["signature"]);
        let signed = tx.signed(&net, &sig);
        // A vector may name another keyType in the header than its one
        // wallet entry carries, to show the refusal; the app signs as a
        // wallet alone.
        if tx.header.key_type == ai_chain::tx::KEY_TYPE_WALLET {
            assert_eq!(signed, bytes(&t["signedTx"]), "{name}: signed bytes");
            assert_eq!(signed.len() as u64, num(&t["size"]), "{name}: size");
        }
        let signer = v["signer"].as_str().unwrap();
        let theirs = <[u8; 65]>::try_from(sig.as_slice())
            .ok()
            .filter(|arr| recover(&id, arr).map(|a| a.to_string()) == Ok(signer.to_string()));
        match theirs {
            Some(arr) => assert_eq!(sign(&secret(f, signer), &id).unwrap(), arr, "{name}: signature"),
            None => not_theirs.push(name.to_string()),
        }
        // Admission and the result are apart: an admitted transaction can
        // still be refused when it runs.
        let code = v["code"].as_str().unwrap();
        assert_eq!(code == "0x0000", name.contains(" accepted"), "{name}: result {code}");
        assert!(v["admitted"] == true || code != "0x0000", "{name}: accepted but not admitted");
    }
    (all.len(), not_theirs)
}

#[test]
fn the_first_cuts_transactions_match_byte_for_byte() {
    let f = fixture(include_str!("first-cut.json"));
    let (n, not_theirs) = check_transactions(&f);
    assert!(n >= 40, "{n} transactions");
    // Only the vectors whose envelope another wallet signed.
    assert_eq!(
        not_theirs,
        [
            "SERVING_GRANT refused: the own form, and the envelope signed by another wallet",
            "SERVING_GRANT refused: rule version 12, the own form of a wallet with a helper in its policy, one member alone",
        ]
    );
    for case in [1, 2] {
        assert!(
            f["vectors"].as_array().unwrap().iter().any(|v| v["variantCase"] == case && v["code"] == "0x0000"),
            "an accepted grant of case {case}"
        );
    }
}

#[test]
fn the_model_lists_transactions_match_byte_for_byte() {
    let f = fixture(include_str!("part-a-models.json"));
    let (n, not_theirs) = check_transactions(&f);
    assert!(n >= 50, "{n} transactions");
    assert_eq!(not_theirs, Vec::<String>::new());
}

#[test]
fn the_stage1_channels_transactions_match_byte_for_byte() {
    let f = fixture(include_str!("stage1-channels.json"));
    let (n, not_theirs) = check_transactions(&f);
    assert!(n >= 60, "{n} transactions");
    // Those whose envelope a wallet the vector names as another signs.
    for name in &not_theirs {
        assert!(name.contains("refused"), "{name}: an accepted transaction's signature recovers to its signer");
    }
    for op in ["0x1010", "0x1012", "0x1013"] {
        assert!(
            f["vectors"].as_array().unwrap().iter().any(|v| v["opType"] == op && v["code"] == "0x0000"),
            "an accepted {op}"
        );
    }
}

/// Each accepted CHANNEL_OPEN's channel ID is `ObjectId(txId, 0, 0x1204)`,
/// and its Channel record holds the body's fields.
#[test]
fn a_channels_id_and_record_follow_its_opening() {
    let f = fixture(include_str!("stage1-channels.json"));
    let opens: Vec<&Value> = f["records"].as_array().unwrap().iter().filter(|r| !r["openTxId"].is_null()).collect();
    assert!(opens.len() >= 4, "{} openings", opens.len());
    for r in opens {
        let id = records::channel_id(&b32(&r["openTxId"]));
        assert_eq!(id, b32(&r["key"]["channelId"]));
        let v = f["vectors"].as_array().unwrap().iter().find(|v| v["tx"]["txId"] == r["openTxId"]).unwrap();
        let Body::ChannelOpen { provider, amount, expires_at, key_type, key } = body_of(v) else { unreachable!() };
        let c = Channel::decode(&bytes(&r["valueBytes"])).unwrap();
        assert_eq!(
            (c.provider, c.deposited, c.expires_at, c.key_type, c.key),
            (provider, amount, expires_at, key_type, key)
        );
        assert_eq!((c.paid, c.opened_at), (0, num(&v["blockTimeMs"])));
        assert_eq!(c.settle_at, c.expires_at + num(&f["parameters"]["CH_GRACE"]));
    }
}

fn key_of(r: &Value) -> Vec<u8> {
    let k = &r["key"];
    match r["family"].as_str().unwrap() {
        "Provider" => records::provider_key(&b32(&k["provider"])),
        "ServingKey" => records::serving_key_key(&b32(&k["provider"]), num(&k["keyIndex"]) as u16),
        "ServingKeyOwner" => records::serving_key_owner_key(&b32(&k["publicKey"])),
        "NumberCounter" => records::number_counter_key(num(&k["kind"]) as u8),
        "NumberToId" => records::number_to_id_key(num(&k["kind"]) as u8, num(&k["number"])),
        "IdToNumber" => records::id_to_number_key(num(&k["kind"]) as u8, &b32(&k["id"])),
        "ModelEntry" => records::model_entry_key(&b32(&k["modelId"])),
        "Channel" => records::channel_key(&b32(&k["channelId"])),
        other => panic!("{other}"),
    }
}

fn check_records(f: &Value) -> usize {
    let all = f["records"].as_array().unwrap();
    for r in all {
        let fam = r["family"].as_str().unwrap();
        assert_eq!(key_of(r), bytes(&r["stateKey"]), "{fam}: state key");
        let value = bytes(&r["valueBytes"]);
        let x = &r["value"];
        match fam {
            "Provider" => {
                // Every field from the fixture, so an encoder and decoder
                // wrong the same way don't pass.
                let want = Provider {
                    version: num(&x["version"]) as u32,
                    status: num(&x["status"]) as u8,
                    offers: num(&x["offers"]) as u8,
                    classes: num(&x["classes"]) as u8,
                    doc_cid: bytes(&x["docCid"]),
                    doc_hash: b32(&x["docHash"]),
                    contact: list(&x["contact"]),
                    grant_version: num(&x["grantVersion"]),
                    registered_at: num(&x["registeredAt"]),
                    next_key_index: num(&x["nextKeyIndex"]) as u16,
                    keys: x["keys"].as_array().unwrap().iter().map(|k| num(k) as u16).collect(),
                };
                assert_eq!(Provider::decode(&value).unwrap(), want);
                assert_eq!(want.encode(), value);
            }
            "ServingKey" => {
                let k = ServingKey::decode(&value).unwrap();
                assert_eq!(k.encode(), value);
                assert_eq!(k.public_key, b32(&x["publicKey"]));
                assert_eq!(k.active_from, num(&x["activeFrom"]));
                assert_eq!(k.retired_at, num(&x["retiredAt"]));
            }
            "ServingKeyOwner" => {
                let (p, i) = records::decode_serving_key_owner(&value).unwrap();
                assert_eq!(p, b32(&x["provider"]));
                assert_eq!(i as u64, num(&x["keyIndex"]));
            }
            "NumberCounter" => assert_eq!(records::decode_number_counter(&value).unwrap(), num(&x["next"])),
            "NumberToId" => {
                assert_eq!(records::decode_number_to_id(&value).unwrap(), (b32(&x["id"]), num(&x["assignedHeight"])))
            }
            "IdToNumber" => {
                assert_eq!(
                    records::decode_id_to_number(&value).unwrap(),
                    (num(&x["number"]), num(&x["assignedHeight"]))
                )
            }
            "Channel" => {
                let want = Channel {
                    payer: b32(&x["payer"]),
                    provider: b32(&x["provider"]),
                    asset_id: b32(&x["assetId"]),
                    deposited: num128(&x["deposited"]),
                    paid: num128(&x["paid"]),
                    key_type: num(&x["keyType"]) as u8,
                    key: b32(&x["key"]),
                    opened_at: num(&x["openedAt"]),
                    expires_at: num(&x["expiresAt"]),
                    settle_at: num(&x["settleAt"]),
                };
                assert_eq!(Channel::decode(&value).unwrap(), want);
                assert_eq!(want.encode(), value);
            }
            "ModelEntry" => {
                let e = ModelEntry::decode(&value).unwrap();
                assert_eq!(e.registrant, b32(&x["registrant"]));
                assert_eq!(e.status as u64, num(&x["status"]));
                assert_eq!(e.registered_at, num(&x["registeredAt"]));
                assert_eq!(e.withdrawn_at, num(&x["withdrawnAt"]));
                assert_eq!(e.body, model_register(x));
                assert_eq!(records::model_id(&e.body), b32(&r["key"]["modelId"]), "modelId");
            }
            other => panic!("{other}"),
        }
    }
    all.len()
}

#[test]
fn the_records_decode_and_their_keys_match() {
    assert!(check_records(&fixture(include_str!("first-cut.json"))) >= 10);
    assert!(check_records(&fixture(include_str!("stage1-channels.json"))) >= 10);
    let a = fixture(include_str!("part-a-models.json"));
    assert!(check_records(&a) >= 30);
    // The accepted withdrawal's record is among them: its model, WITHDRAWN,
    // with the time it was withdrawn.
    let withdrawn = a["vectors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["opType"] == "0x1002" && v["code"] == "0x0000")
        .map(|v| b32(&v["body"]["modelId"]))
        .unwrap();
    assert!(a["records"].as_array().unwrap().iter().any(|r| r["family"] == "ModelEntry"
        && b32(&r["key"]["modelId"]) == withdrawn
        && num(&r["value"]["status"]) == records::WITHDRAWN as u64
        && num(&r["value"]["withdrawnAt"]) > 0));
}

#[test]
fn unsigned_bytes_parse_back_into_the_transaction() {
    for text in
        [include_str!("first-cut.json"), include_str!("part-a-models.json"), include_str!("stage1-channels.json")]
    {
        let f = fixture(text);
        let net = b32(&f["networkId"]);
        for v in f["vectors"].as_array().unwrap() {
            let t = &v["tx"];
            let header = TxHeader::decode(&bytes(&t["ceHeader"])).unwrap();
            let tx = Tx { header: header.clone(), body: body_of(v) };
            let unsigned = tx.unsigned(&net);
            let signed = bytes(&t["signedTx"]);
            // The signed bytes are the unsigned ones and a list of one entry.
            let cut = 4 + 32 + bytes(&t["ceHeader"]).len() + 4 + bytes(&t["ceBody"]).len();
            assert_eq!(unsigned, signed[..cut]);
            let u = ai_chain::register::parse_unsigned(&unsigned).unwrap();
            assert_eq!(u.network, net);
            assert_eq!(u.header, header);
            assert_eq!(u.op_type, tx.body.op_type());
            assert_eq!(u.body, bytes(&t["ceBody"]));
            // A draft's bytes are compared whole, so signed bytes never pass
            // for unsigned ones.
            assert_ne!(signed, unsigned);
        }
    }
}

/// The results that refuse a MODEL_REGISTER for its body alone: too long,
/// out of range, fields that don't agree, and a CID of the wrong form.
const BODY_REFUSALS: &[&str] = &["0x0109", "0x010a", "0x010d", "0x0111"];

#[test]
fn the_app_checks_model_bodies_as_the_chain_does() {
    let f = fixture(include_str!("part-a-models.json"));
    let (mut passed, mut refused) = (0, 0);
    for v in f["vectors"].as_array().unwrap() {
        if v["opType"] != "0x1001" {
            continue;
        }
        let Body::ModelRegister(m) = body_of(v) else { unreachable!() };
        let got = ai_chain::register::check_model(&m);
        if !m.audit_ref.is_empty() {
            // The app sends no auditRef until the proved class's row is live,
            // though a chain whose AUDIT_REF_MAX is above 0 takes one.
            assert!(got.is_err(), "{}", v["name"]);
        } else if v["admitted"] == true {
            // An admitted body passes the app's own checks, though the
            // chain's state may still refuse the transaction.
            got.unwrap_or_else(|e| panic!("{}: {e}", v["name"]));
            passed += 1;
        } else if BODY_REFUSALS.contains(&v["code"].as_str().unwrap()) {
            assert!(got.is_err(), "{}: the app takes a body the chain refuses", v["name"]);
            refused += 1;
        }
    }
    assert!(passed >= 5 && refused >= 20, "{passed} passed, {refused} refused");
}

/// Every case of part A's `filesTree`, the page's definition of `filesRoot`.
#[test]
fn files_root_matches_part_as_cases() {
    let f = fixture(include_str!("part-a-models.json"));
    let cases = f["filesTree"]["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 10);
    for c in cases {
        let shas: Vec<B32> = c["sha256s"].as_array().unwrap().iter().map(b32).collect();
        assert_eq!(shas.len() as u64, c["files"].as_u64().unwrap());
        assert_eq!(ai_chain::register::files_root(&shas), b32(&c["filesRoot"]), "{}", c["name"]);
    }
}

fn champion_body(v: &Value) -> Body {
    let b = &v["body"];
    match v["entry"].as_str().unwrap() {
        "0x1101 CHAMPION_CREATE" => Body::ChampionCreate {
            champion: b32(&b["champion"]),
            charter_hash: b32(&b["charterHash"]),
            daily_out_cap: num128(&b["dailyOutCap"]),
            consent: bytes(&b["consent"]),
        },
        "0x1135 CHAMPION_UPDATE" => Body::ChampionUpdate {
            champion: b32(&b["champion"]),
            fields: num(&b["fields"]) as u8,
            charter_hash: b32(&b["charterHash"]),
            daily_out_cap: num128(&b["dailyOutCap"]),
            paused: num(&b["paused"]) as u8,
        },
        "0x1134 STORE_ROOT_SET" => Body::StoreRootSet {
            store: num(&b["store"]) as u8,
            flags: num(&b["flags"]) as u8,
            version: num(&b["version"]) as u32,
            cid: bytes(&b["cid"]),
            size_bytes: num(&b["sizeBytes"]),
        },
        other => panic!("no body for {other}"),
    }
}

#[test]
fn the_champions_transactions_match_the_stage_2a_vectors() {
    let f = fixture(include_str!("stage2a-champions.json"));
    let net = b32(&f["networkId"]);
    let all = f["vectors"].as_array().unwrap();
    assert_eq!(all.len(), 7);
    assert_eq!(f["ruleVersion"], 16);
    let wallet_of = |id: &B32| {
        let persons = f["persons"].as_object().unwrap();
        persons.values().find(|p| b32(&p["id"]) == *id).map(|p| addr(&p["address"]))
    };
    for v in all {
        let name = v["name"].as_str().unwrap();
        let t = &v["tx"];
        let header = TxHeader::decode(&bytes(&t["ceHeader"])).unwrap();
        let tx = Tx { header, body: champion_body(v) };
        assert_eq!(tx.body.ce(), bytes(&t["ceBody"]), "{name}: body CE");
        assert_eq!(keccak256(tx.body.encode_type().as_bytes()), b32(&t["typeHash"]), "{name}: type");
        assert_eq!(tx.header_hash(), b32(&t["headerHash"]), "{name}: header hash");
        assert_eq!(tx.payload_hash(), b32(&t["payloadHash"]), "{name}: payload hash");
        let id = tx.tx_id(&net);
        assert_eq!(id, b32(&t["txId"]), "{name}: txId");
        assert_eq!(tx.signed(&net, &bytes(&t["signature"])), bytes(&t["signedTx"]), "{name}: signed bytes");
        if let Body::ChampionCreate { champion, charter_hash, daily_out_cap, consent } = &tx.body {
            // The consent recovers to the champion's own wallet in every
            // vector but the one the chain refuses for its consent.
            let d =
                ai_chain::champion::consent_digest(&net, champion, &tx.header.principal, charter_hash, *daily_out_cap);
            let by = recover(&d, &<[u8; 65]>::try_from(consent.as_slice()).unwrap()).unwrap();
            assert_eq!(Some(by) == wallet_of(champion), v["expected"]["code"] != "0x3143", "{name}: consent");
        }
    }
}

/// T1 of the chain's reference vectors: a native IDENTITY_CREATE, the
/// operation a champion's fresh wallet sends to become an identity.
#[test]
fn identity_create_matches_the_chains_reference_vector() {
    let f = fixture(include_str!("identity-create.json"));
    let net = b32(&f["networkId"]);
    let t = &f["tx"];
    let header = TxHeader::decode(&bytes(&t["ceHeader"])).unwrap();
    let body = Body::IdentityCreate {
        legacy_id: None,
        handle: f["body"]["handle"].as_str().unwrap().into(),
        profile_doc_cid: bytes(&f["body"]["profileDocCid"]),
    };
    let tx = Tx { header, body };
    assert_eq!(tx.body.ce(), bytes(&t["ceBody"]), "body CE");
    assert_eq!(tx.body.encode_type(), t["encodeType"].as_str().unwrap());
    assert_eq!(keccak256(tx.body.encode_type().as_bytes()), b32(&t["typeHash"]));
    assert_eq!(chain_domain(&net).separator(), b32(&t["domainSeparator"]));
    assert_eq!(tx.header_hash(), b32(&t["headerHash"]));
    assert_eq!(tx.payload_hash(), b32(&t["payloadHash"]));
    let id = tx.tx_id(&net);
    assert_eq!(id, b32(&t["txId"]));
    assert_eq!(tx.signed(&net, &bytes(&t["signature"])), bytes(&t["signedTx"]));
    let sig = <[u8; 65]>::try_from(bytes(&t["signature"]).as_slice()).unwrap();
    // The signature recovers to the wallet the header names as its keyId.
    assert_eq!(ai_chain::tx::address_word(&recover(&id, &sig).unwrap()), tx.header.key_id);
    assert_eq!(ai_chain::champion::identity_of_create(&id), b32(&t["principalId"]), "the identity it makes");
}
