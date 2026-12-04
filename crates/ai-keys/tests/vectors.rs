//! `tests/vectors/authorization.json`: one account's authorization of two
//! serving keys on each of two networks, with its EIP-712 hashes, each
//! key's proof and the wallet's signature, all from fixed test keys. The
//! same account and keys give each network its own digest and proofs, and
//! neither network's proofs or signature count on the other. The page's
//! Node tests read the same file, so the page's checks run on the typed
//! data exactly as the service drafts it.
//!
//! Every value is deterministic: Ed25519 signatures are, and secp256k1
//! uses RFC 6979 nonces. Run with `AI_KEYS_WRITE_VECTORS=1` to write the
//! file again; otherwise the test recomputes every value and asserts the
//! file equals it.
//!
//! Copied from the 6529 validator (Apache-2.0) and changed for 6529 AI.
//! `crates/ai-keys/copied.tsv` names the source file and commit, and what
//! changed.

use std::path::PathBuf;

use ai_keys::eip712::{self, GrantKey, ServingGrant};
use ai_keys::grant::{self, DraftRequest, KeySpec};
use ai_keys::grants::validate_grant;
use ai_keys::hex::{decode_fixed, encode0x};
use ai_keys::serving::{self, ServingKey};
use ai_keys::{keccak256, network, provisional, B32};
use serde_json::{json, Value};

/// EIP-712's example signer: its secret is `keccak256("cow")`, published
/// with EIP-712, so it belongs to no one.
const WALLET_LABEL: &str = "cow";
const KEY_LABELS: [&str; 2] = ["6529 AI test serving key 1", "6529 AI test serving key 2"];

/// The two networks: the one a config gets when it names none, whose
/// NETWORK_ID comes from its name (the specification's section 4.6), and a
/// chain's, whose NETWORK_ID comes from its chain ID and genesis
/// commitment, as `ai-keys`' network.rs's devnet example.
fn networks() -> [(&'static str, String, B32); 2] {
    let name = "6529-ai-test-1";
    let genesis = keccak256(b"example genesis commitment");
    [
        (
            name,
            "H(\"6529.Network.v1\", keccak256(name), keccak256(name || \" no genesis\")): the network named \
             6529-ai-test-1, without the chain"
                .into(),
            network::network_id(name, &keccak256(format!("{name} no genesis").as_bytes())),
        ),
        (
            "6529-devnet-1",
            "H(\"6529.Network.v1\", keccak256(chainId), genesisCommitment): the chain 6529-devnet-1 with the \
             genesis commitment keccak256(\"example genesis commitment\")"
                .into(),
            network::network_id("6529-devnet-1", &genesis),
        ),
    ]
}

fn path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("vectors").join("authorization.json")
}

fn compute() -> Value {
    let rd = provisional::registry_domain();
    let wallet = keccak256(WALLET_LABEL.as_bytes());
    let account = eip712::address_of_secret(&wallet).unwrap();
    let keys: Vec<ServingKey> = KEY_LABELS.iter().map(|l| ServingKey::from_secret(keccak256(l.as_bytes()))).collect();

    let mut per_network = Vec::new();
    for (name, from, nid) in networks() {
        // Drafted as the service drafts it: this computer's key, then
        // another computer's by its join code.
        let dir = std::env::temp_dir().join(format!("ai-keys-vectors-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let code = grant::join_code(&keys[1], &rd, &nid, &account);
        let req = DraftRequest {
            account,
            keys: vec![KeySpec::Key(encode0x(&keys[0].public())), KeySpec::Code(code.clone())],
            revoke: false,
        };
        let (_, draft) = grant::draft(&dir, &rd, &nid, &keys[0], &req, 1_700_000_000).unwrap();
        let message = ServingGrant {
            account,
            network_id: nid,
            auth_version: 1,
            keys: keys.iter().map(|k| GrantKey { pubkey: k.public() }).collect(),
        };
        let digest = message.digest(&rd);
        assert_eq!(draft.digest, encode0x(&digest), "the draft hashes as the message does");
        let signature = eip712::sign(&wallet, &digest).unwrap();
        let signed = grant::import(&dir, &rd, &nid, &account, Some(1), signature, 1_700_000_100).unwrap();
        let valid = validate_grant(&signed.grant(signature).unwrap(), &rd, &nid).unwrap();
        assert_eq!(valid.grant_hash(), digest);
        let _ = std::fs::remove_dir_all(&dir);
        per_network.push(json!({
            "name": name,
            "network_id_from": from,
            "network_id": encode0x(&nid),
            "pops": keys.iter().map(|k| encode0x(&k.pop(&rd, &nid, &account))).collect::<Vec<_>>(),
            "join_code": serde_json::to_string(&code).unwrap(),
            "struct_hash": encode0x(&message.struct_hash()),
            "grant_hash": encode0x(&digest),
            "wallet_signature": encode0x(&signature),
            "typed_data": draft.typed_data,
        }));
    }

    let domain = eip712::grant_domain(&rd);
    json!({
        "description": "One account's 6529 AI authorization of two serving keys on each of two networks, from \
                        fixed test keys. Test keys only. Each key's pop in a network is its proof for that \
                        network, in the order of serving_keys.",
        "registry_domain": encode0x(&rd),
        "wallet_label": WALLET_LABEL,
        "account": account.to_string(),
        "serving_keys": keys.iter().zip(KEY_LABELS).map(|(k, l)| json!({
            "label": l,
            "pubkey": encode0x(&k.public()),
        })).collect::<Vec<_>>(),
        "domain_type": domain.encode_type(),
        "domain_separator": encode0x(&domain.separator()),
        "grant_type": eip712::SERVING_GRANT_ENCODED,
        "grant_type_hash": encode0x(&eip712::type_hash(eip712::SERVING_GRANT_ENCODED)),
        "key_type_hash": encode0x(&eip712::type_hash(eip712::SERVING_KEY_ENCODED)),
        "networks": per_network,
    })
}

#[test]
fn authorization_vectors() {
    let computed = compute();
    if std::env::var_os("AI_KEYS_WRITE_VECTORS").is_some() {
        let mut text = serde_json::to_string_pretty(&computed).unwrap();
        text.push('\n');
        std::fs::write(path(), text).unwrap();
    }
    let text =
        std::fs::read_to_string(path()).expect("tests/vectors/authorization.json (run with AI_KEYS_WRITE_VECTORS=1)");
    let stored: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(stored, computed, "authorization.json differs from the computed vectors");
}

fn read() -> Value {
    serde_json::from_str(&std::fs::read_to_string(path()).unwrap()).unwrap()
}

fn text(v: &Value, p: &str) -> String {
    v.pointer(p).and_then(Value::as_str).unwrap_or_else(|| panic!("{p}")).to_string()
}

/// The stored values check without `compute`: on each network the
/// signature recovers to the account and each proof verifies; on the other
/// network the same signature recovers to someone else and no proof
/// verifies.
#[test]
fn stored_vectors_verify_on_their_own_network_only() {
    let v = read();
    let rd = decode_fixed::<32>(&text(&v, "/registry_domain")).unwrap();
    let account = ai_keys::Address::parse(&text(&v, "/account")).unwrap();
    let keys: Vec<[u8; 32]> =
        (0..2).map(|i| decode_fixed::<32>(&text(&v, &format!("/serving_keys/{i}/pubkey"))).unwrap()).collect();
    assert_eq!(v["networks"].as_array().unwrap().len(), 2);
    for (n, other) in [(0, 1), (1, 0)] {
        let at = |p: &str| text(&v, &format!("/networks/{n}{p}"));
        let nid = decode_fixed::<32>(&at("/network_id")).unwrap();
        let other_nid = decode_fixed::<32>(&text(&v, &format!("/networks/{other}/network_id"))).unwrap();
        let sig = decode_fixed::<65>(&at("/wallet_signature")).unwrap();
        let digest = decode_fixed::<32>(&at("/grant_hash")).unwrap();
        assert_eq!(eip712::recover(&digest, &sig), Ok(account));
        let message = ServingGrant {
            account,
            network_id: nid,
            auth_version: 1,
            keys: keys.iter().map(|&pubkey| GrantKey { pubkey }).collect(),
        };
        assert_eq!(message.digest(&rd), digest);
        let moved = ServingGrant { network_id: other_nid, ..message };
        assert_ne!(eip712::recover(&moved.digest(&rd), &sig), Ok(account), "the signature on the other network");
        for (i, pk) in keys.iter().enumerate() {
            let pop = decode_fixed::<64>(&at(&format!("/pops/{i}"))).unwrap();
            assert!(serving::verify_pop(&rd, &nid, pk, &account, &pop), "key {i} on network {n}");
            assert!(!serving::verify_pop(&rd, &other_nid, pk, &account, &pop), "key {i}'s proof on the other network");
        }
        let typed = &v["networks"][n]["typed_data"];
        assert_eq!(typed["primaryType"], "ServingGrant");
        assert_eq!(typed["domain"]["name"], "6529 AI");
        assert_eq!(typed["message"]["networkId"], at("/network_id").as_str());
        let code = grant::JoinCode::parse(&at("/join_code")).unwrap();
        assert_eq!(code.check(&rd, &nid).unwrap().0, keys[1]);
        assert!(code.check(&rd, &other_nid).is_err(), "network {n}'s join code on the other network");
    }
}

/// The same account and keys make different digests and proofs on the two
/// networks, while everything outside the message stays the same.
#[test]
fn each_network_has_its_own_digest_and_proofs() {
    let v = read();
    let a = &v["networks"][0];
    let b = &v["networks"][1];
    for field in ["network_id", "struct_hash", "grant_hash", "wallet_signature"] {
        assert_ne!(a[field], b[field], "{field}");
    }
    for i in 0..2 {
        assert_ne!(a["pops"][i], b["pops"][i], "key {i}'s proof");
    }
    assert_eq!(a["typed_data"]["domain"], b["typed_data"]["domain"], "one domain for every network");
    assert_eq!(a["typed_data"]["types"], b["typed_data"]["types"]);
    assert_eq!(text(&v, "/networks/0/name"), "6529-ai-test-1");
}
