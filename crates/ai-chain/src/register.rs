//! What this computer asks the chain for: its provider record, the grant
//! that seats its serving key, and registry entries for its models.
//!
//! The account's wallet signs each transaction. [`prepare`] asks the node
//! for a draft (`/v1/draft`), which fixes the nonce, the validity window,
//! `maxWork` and `maxFee`, then encodes the same transaction itself and
//! refuses the draft unless the node's unsigned bytes and txId are its
//! own, byte for byte. A wallet then signs a transaction whose every
//! field this computer chose or checked, and [`Prepared::signed`] puts the
//! signature in.

use ai_keys::{Address, B32};
use serde_json::Value;

use crate::api::ChainApi;
use crate::read::ChainProvider;
use crate::records::{self, Provider};
use crate::tx::{self, secs, Body, ModelRegister, Tx, TxHeader};

/// A grant's posting window: it lapses a day after it is drafted.
pub const GRANT_POST_MS: u64 = 24 * 3_600_000;

/// The chain's `assetId` of $fake6529, `DerivedId(0, 1, 0x0902)`.
pub fn fake6529() -> B32 {
    records::derived_id(&[0; 32], 1, 0x0902)
}

/// What this computer's provider record should hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThisProvider {
    /// Bits 0 to 4: inference, VM, hosting, IPFS, internet access.
    pub offers: u8,
    /// Bits 0 to 3: float, proved, TEE, upstream; 0 without inference.
    pub classes: u8,
    /// 1 to 3 binary multiaddrs, without `/p2p`.
    pub contact: Vec<Vec<u8>>,
    /// The provider document's CID and SHA-256, or empty and zero.
    pub doc_cid: Vec<u8>,
    pub doc_hash: B32,
}

impl ThisProvider {
    /// Checks the fields as PROVIDER_REGISTER's step 6 does, so a body the
    /// chain refuses is never drafted.
    ///
    /// # Errors
    ///
    /// The first field the chain would refuse.
    pub fn check(&self) -> Result<(), String> {
        if self.offers == 0 || self.offers & !0x1F != 0 {
            return Err(format!("offers {:#04x}: one or more of bits 0 to 4", self.offers));
        }
        if self.classes & !0x0F != 0 || (self.classes != 0) != (self.offers & 1 != 0) {
            return Err("classes: nonzero exactly when the offers include inference".into());
        }
        if !cid_ok(&self.doc_cid) || (self.doc_cid.is_empty() != (self.doc_hash == [0; 32])) {
            return Err("the document: a CIDv1 with a SHA-256 multihash and its hash, or neither".into());
        }
        if self.contact.is_empty() || self.contact.len() > records::MAX_CONTACTS {
            return Err(format!("{} contact addresses: 1 to 3", self.contact.len()));
        }
        for (i, c) in self.contact.iter().enumerate() {
            if !contact_ok(c) {
                return Err(format!("contact {}: not one of the five forms a provider record takes", i + 1));
            }
            if self.contact[..i].contains(c) {
                return Err(format!("contact {}: the same as one before it", i + 1));
            }
        }
        Ok(())
    }
}

/// The chain's Cid: empty, or a CIDv1 of a one- or two-byte codec with a
/// SHA-256 multihash.
pub fn cid_ok(c: &[u8]) -> bool {
    match c.len() {
        0 => true,
        36 => c[0] == 1 && c[1] < 0x80 && c[2..4] == [0x12, 0x20],
        37 => c[0] == 1 && c[1] >= 0x80 && c[2] > 0 && c[2] < 0x80 && c[3..5] == [0x12, 0x20],
        _ => false,
    }
}

/// One of the five binary multiaddrs a contact takes: `/onion3/...:port`,
/// or `/ip4` or `/ip6` with `/tcp/port` or `/udp/port/quic-v1`, the port
/// above 0. The chain checks an onion address's version byte, not its
/// checksum.
pub fn contact_ok(c: &[u8]) -> bool {
    let port_ok = |p: &[u8]| u16::from_be_bytes([p[0], p[1]]) != 0;
    if c.len() == 39 && c[..2] == [0xbd, 0x03] {
        return c[36] == 3 && port_ok(&c[37..39]);
    }
    for (fam, n) in [(0x04u8, 4usize), (0x29, 16)] {
        if c.first() == Some(&fam) && c.len() > n {
            let rest = &c[1 + n..];
            if rest.len() == 3 && rest[0] == 0x06 {
                return port_ok(&rest[1..]);
            }
            if rest.len() == 6 && rest[..2] == [0x91, 0x02] && rest[4..] == [0xcd, 0x03] {
                return port_ok(&rest[2..4]);
            }
        }
    }
    false
}

/// The body that brings `record` to `me`: PROVIDER_REGISTER without a
/// record, PROVIDER_UPDATE when a field differs or the record is paused,
/// and `None` when it already holds `me` and is active.
pub fn provider_body(record: Option<&Provider>, me: &ThisProvider) -> Option<Body> {
    let Some(r) = record else {
        return Some(Body::ProviderRegister {
            offers: me.offers,
            classes: me.classes,
            doc_cid: me.doc_cid.clone(),
            doc_hash: me.doc_hash,
            contact: me.contact.clone(),
        });
    };
    let same = r.offers == me.offers
        && r.classes == me.classes
        && r.doc_cid == me.doc_cid
        && r.doc_hash == me.doc_hash
        && r.contact == me.contact;
    let paused = r.status == records::PAUSED;
    if same && !paused {
        return None;
    }
    Some(Body::ProviderUpdate {
        expected_version: r.version,
        offers: me.offers,
        classes: me.classes,
        doc_cid: me.doc_cid.clone(),
        doc_hash: me.doc_hash,
        pause: if paused { 2 } else { 0 },
        contact: me.contact.clone(),
    })
}

/// The own-form SERVING_GRANT that adds `key` to the keys `current` lists,
/// keeping each of them, or `None` when the record lists it already.
/// `owner` is `key`'s ServingKeyOwner: `None` for a key no provider ever
/// listed. `proof` is the key's proof of possession for `account` on this
/// chain's NETWORK_ID, which a key new to the provider carries.
///
/// # Errors
///
/// The key is another provider's, the record lists 60 keys already, or
/// its version can't rise.
pub fn grant_body(
    account: &Address,
    current: &ChainProvider,
    key: &B32,
    owner: Option<(B32, u16)>,
    proof: &[u8; 64],
    now_ms: u64,
) -> Result<Option<Body>, String> {
    let me = tx::address_word(account);
    if let Some((p, i)) = owner {
        if p != me {
            return Err("this computer's serving key is listed by another provider's record".into());
        }
        if current.record.keys.contains(&i) {
            return Ok(None);
        }
    }
    let mut keys: Vec<B32> = current.keys.iter().map(|(_, k)| k.public_key).collect();
    if keys.len() >= records::MAX_KEYS {
        return Err(format!("the record lists {} keys, the most a grant lists", keys.len()));
    }
    keys.push(*key);
    let auth_version = current.record.grant_version.checked_add(1).ok_or("the record's grant version can't rise")?;
    let post_before = now_ms.saturating_add(GRANT_POST_MS);
    Ok(Some(Body::ServingGrantOwn {
        account: *account,
        auth_version,
        key_count: u8::try_from(keys.len()).map_err(|_| "too many keys")?,
        keys,
        key_proofs: vec![proof.to_vec()],
        post_before,
        post_before_seconds: secs(post_before),
    }))
}

/// A body checked by MODEL_REGISTER's step 6 rules that need no state,
/// with the license table of the model list's row (0 to 5).
///
/// # Errors
///
/// The first field the chain would refuse.
pub fn check_model(m: &ModelRegister) -> Result<(), String> {
    let upstream = m.engines == 0x80;
    let no_files = m.files_cid.is_empty();
    let rule = |ok: bool, what: &str| if ok { Ok(()) } else { Err(what.to_string()) };
    rule(m.kind == 1 || m.kind == 2, "kind: 1 a model, 2 an agent image")?;
    rule(m.inputs & !0x0F == 0 && (m.kind == 1) == (m.inputs != 0), "inputs")?;
    rule(m.outputs & !0x3FF == 0 && (m.kind == 1) == (m.outputs != 0), "outputs")?;
    rule(cid_ok(&m.files_cid) && no_files == upstream, "filesCid")?;
    rule(m.cid_profile <= 2 && (m.cid_profile == 0) == no_files, "cidProfile")?;
    rule((m.files_root == [0; 32]) == no_files, "filesRoot")?;
    rule((m.total_bytes == 0) == no_files, "totalBytes")?;
    rule(m.license_id <= 5, "licenseId: 0 to 5 in the license table")?;
    rule((1..=4).contains(&m.license_class) && (m.license_class == 4) == upstream, "licenseClass")?;
    rule(m.conditions & !0x7FFF == 0 && (m.license_class != 1 || m.conditions & !1 == 0), "conditions")?;
    rule(m.engines & !0x1FF == 0 && (m.kind == 1) == (m.engines != 0), "engines")?;
    let raw = m.manifest_cid.len() == 36 && m.manifest_cid[..4] == [0x01, 0x55, 0x12, 0x20];
    rule(raw, "manifestCid: a raw-codec CIDv1 of SHA-256")?;
    rule(m.manifest_cid[4..] == m.manifest_sha256, "manifestSha256: the manifest CID's digest")?;
    rule(m.relation <= 5 && (m.relation == 0) == (m.base_model_id == [0; 32]), "relation")?;
    rule(m.audit_ref.is_empty(), "auditRef: none until the proved class's row")?;
    Ok(())
}

/// `filesRoot`, as part A's page defines it: a leaf `H("6529.AI.FileLeaf.v1",
/// sha256)` for each file, in the order of the manifest's `files`, a file
/// listed twice giving two leaves, the chain's list tree, and the root
/// `H("6529.AI.ModelFiles.v1", uint64 count, TOP)`. One file's TOP is its
/// leaf. No files give 32 zero bytes, as MODEL_REGISTER's check 6 asks.
/// The chain checks only that `filesRoot` is zero exactly when `filesCid`
/// is empty.
pub fn files_root(sha256s: &[B32]) -> B32 {
    if sha256s.is_empty() {
        return [0; 32];
    }
    use ai_keys::abi::Abi;
    let node = |l: &B32, r: &B32| Abi::tagged("6529.MerkleNode.v1").bytes32(l).bytes32(r).hash();
    let mut level: Vec<B32> = sha256s.iter().map(|s| Abi::tagged("6529.AI.FileLeaf.v1").bytes32(s).hash()).collect();
    let count = level.len() as u64;
    while level.len() > 1 {
        let mut next: Vec<B32> = level.chunks_exact(2).map(|p| node(&p[0], &p[1])).collect();
        if level.len() % 2 == 1 {
            next.push(level[level.len() - 1]);
        }
        level = next;
    }
    let top = level[0];
    Abi::tagged("6529.AI.ModelFiles.v1").uint(count).bytes32(&top).hash()
}

/// The parts of a transaction's unsigned bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsigned {
    pub network: B32,
    pub header: TxHeader,
    pub op_type: u16,
    pub op_version: u16,
    /// The body's CE, everything after `opVersion`.
    pub body: Vec<u8>,
}

/// Takes apart a transaction's unsigned bytes: up to and including the
/// body, with no signature list. Signed bytes parse too, their signatures
/// read as part of the body, so a caller compares the bytes whole with its
/// own encoding, as [`prepare`] does.
///
/// # Errors
///
/// Bytes of another form.
pub fn parse_unsigned(bytes: &[u8]) -> Result<Unsigned, String> {
    if bytes.len() < 4 + 32 || bytes[..4] != [0x40, 0x01, 0x00, 0x01] {
        return Err("not a SignedTx v1".into());
    }
    let mut network = [0u8; 32];
    network.copy_from_slice(&bytes[4..36]);
    let rest = &bytes[36..];
    // The header has options, so its length comes from reading it.
    let (header, header_len) = TxHeader::decode_prefix(rest).map_err(|e| e.to_string())?;
    let after = &rest[header_len..];
    if after.len() < 4 {
        return Err("no operation after the header".into());
    }
    Ok(Unsigned {
        network,
        header,
        op_type: u16::from_be_bytes([after[0], after[1]]),
        op_version: u16::from_be_bytes([after[2], after[3]]),
        body: after[4..].to_vec(),
    })
}

/// The limits a draft's header must keep before this computer offers it
/// for signing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most fee, in base units, one transaction may name.
    pub max_fee: u128,
    /// The longest validity window, ms.
    pub max_window_ms: u64,
    /// This computer's time, Unix ms: the window must be open within
    /// `max_skew_ms` of it, and close no later than a full window after it.
    pub now_ms: u64,
    pub max_skew_ms: u64,
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

impl Default for Limits {
    /// 0.1 of the currency, a window of at most a day, and 10 minutes
    /// between the clocks, at this computer's time now.
    fn default() -> Limits {
        Limits {
            max_fee: 100_000_000_000_000_000,
            max_window_ms: 24 * 3_600_000,
            now_ms: unix_ms(),
            max_skew_ms: 600_000,
        }
    }
}

/// A transaction the node drafted and this computer encoded the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prepared {
    pub network: B32,
    pub tx: Tx,
    pub tx_id: B32,
    /// For a wallet's `eth_signTypedData_v4`; its digest is `tx_id`.
    pub typed_data: Value,
}

impl Prepared {
    /// The signed transaction with the wallet's 65-byte signature.
    ///
    /// # Errors
    ///
    /// The signature isn't one `account`'s wallet made over the txId.
    pub fn signed(&self, account: &Address, signature: &[u8; 65]) -> Result<Vec<u8>, String> {
        let by = ai_keys::eip712::recover(&self.tx_id, signature).map_err(|e| format!("the signature: {e}"))?;
        if by != *account {
            return Err(format!("the signature recovers to {by}, not the account {account}"));
        }
        Ok(self.tx.signed(&self.network, signature))
    }
}

/// `body`'s form, for an operation with more than one, and its fields as
/// the node's draft takes them.
fn draft_fields(body: &Body) -> (Option<u16>, Value) {
    let case = match body {
        Body::ServingGrantPost { .. } => Some(1),
        Body::ServingGrantOwn { .. } => Some(2),
        _ => None,
    };
    let mut fields = body.json();
    // SERVING_GRANT's own form takes postBeforeSeconds in its body; the
    // node's draft builds the rest from these fields.
    if let Value::Object(o) = &mut fields {
        o.retain(|_, v| !v.is_null());
    }
    (case, fields)
}

/// The `format` of an [`export`] file.
pub const EXPORT_FORMAT: &str = "6529-ai chain draft 1";

/// The file that lets another wallet's page, such as 6529.io's, post
/// `body` from `account` on `network`: the operation's name, and under
/// `draft` the `POST /v1/draft` request this computer sends the node for
/// it, byte for byte the same JSON. The page sends that request to the
/// node, has the wallet sign the typed data the node answers with, and
/// submits the signed transaction.
///
/// A grant's `postBefore` (Unix ms) is when the serving key's proof in it
/// lapses; the node refuses the grant after that. A grant names the
/// record's next grant version, so the node also refuses it once the record
/// has taken another grant.
#[must_use]
pub fn export(network: &B32, account: &Address, body: &Body) -> Value {
    let (case, fields) = draft_fields(body);
    let mut v = serde_json::json!({
        "format": EXPORT_FORMAT,
        "op": body.op_name(),
        "network": ai_keys::hex32(network),
        "account": account.to_string(),
        "draft": crate::api::draft_request(body.op_type(), case, account, &[0; 32], &fields),
    });
    if let Body::ServingGrantPost { post_before, .. } | Body::ServingGrantOwn { post_before, .. } = body {
        v["postBefore"] = serde_json::json!(post_before);
    }
    v
}

/// Asks the node to draft `body` for `account`'s wallet on `network`, and
/// checks the draft against this computer's own encoding. `network` is the
/// operator's, never the node's: the wallet's signature counts on that
/// chain alone.
///
/// # Errors
///
/// The node refused, or its draft differs from this computer's encoding,
/// names another network or signer, or passes `limits`.
pub async fn prepare(
    api: &ChainApi,
    network: &B32,
    account: &Address,
    body: Body,
    limits: Limits,
) -> Result<Prepared, String> {
    prepare_as(api, network, account, &[0; 32], body, limits).await
}

/// [`prepare`] for a wallet that signs under `principal`: an identity's
/// bound wallet, or zero for its own address account.
///
/// # Errors
///
/// As [`prepare`], and a draft under another principal.
pub async fn prepare_as(
    api: &ChainApi,
    network: &B32,
    account: &Address,
    principal: &B32,
    body: Body,
    limits: Limits,
) -> Result<Prepared, String> {
    let (case, fields) = draft_fields(&body);
    let draft = api.draft_as(body.op_type(), case, account, principal, &fields).await.map_err(|e| e.to_string())?;
    let u = parse_unsigned(&draft.unsigned)?;
    let tx = Tx { header: u.header.clone(), body };
    check_header(&u, &tx, account, principal, network, limits)?;
    if u.body != tx.body.ce() || u.op_type != tx.body.op_type() || u.op_version != tx.body.op_version() {
        return Err(format!("the node drafted another {} body than this computer's", tx.body.op_name()));
    }
    let tx_id = tx.tx_id(&u.network);
    if tx_id != draft.tx_id {
        return Err("the node's txId differs from this computer's encoding of the same transaction".into());
    }
    if tx.unsigned(&u.network) != draft.unsigned {
        return Err("the node's unsigned bytes differ from this computer's encoding".into());
    }
    Ok(Prepared { network: u.network, typed_data: tx.typed_data(&u.network), tx, tx_id })
}

fn check_header(
    u: &Unsigned,
    tx: &Tx,
    account: &Address,
    principal: &B32,
    network: &B32,
    limits: Limits,
) -> Result<(), String> {
    let h = &tx.header;
    if *network != u.network {
        return Err("the node drafted for another network".into());
    }
    if h.nonce_lane != 0 || h.eth_ref.is_some() {
        return Err("the node's draft names another nonce lane or an Ethereum reference".into());
    }
    if h.principal != *principal || h.key_type != tx::KEY_TYPE_WALLET || h.key_id != tx::address_word(account) {
        return Err("the node's draft isn't signed by the account's wallet".into());
    }
    if h.auth_ref.is_some() || h.sponsor_ref.is_some() || h.fee_mode != tx::FEE_MODE_SIGNER || h.tip_per_ru != 0 {
        return Err("the node's draft names a session key, a sponsor or a tip".into());
    }
    if h.max_fee > limits.max_fee {
        return Err(format!("the draft's maxFee {} is over this computer's limit {}", h.max_fee, limits.max_fee));
    }
    if h.expires_at <= h.not_before || h.expires_at - h.not_before > limits.max_window_ms {
        return Err("the draft's validity window is empty or longer than this computer allows".into());
    }
    // A window that opens later than now, or closes long after it, would
    // let whoever holds the signed bytes post them when it chooses.
    let late = limits.now_ms.saturating_add(limits.max_skew_ms);
    if h.not_before > late
        || h.expires_at > late.saturating_add(limits.max_window_ms)
        || h.expires_at <= limits.now_ms.saturating_sub(limits.max_skew_ms)
    {
        return Err("the draft's validity window isn't open now by this computer's clock".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn onion(port: u16) -> Vec<u8> {
        let mut c = vec![0xbd, 0x03];
        c.extend_from_slice(&[7; 32]);
        c.extend_from_slice(&[0xaa, 0xbb, 3]);
        c.extend_from_slice(&port.to_be_bytes());
        c
    }

    fn me() -> ThisProvider {
        ThisProvider { offers: 1, classes: 1, contact: vec![onion(4529)], doc_cid: Vec::new(), doc_hash: [0; 32] }
    }

    #[test]
    fn the_five_contact_forms_and_no_other() {
        assert!(contact_ok(&onion(4529)));
        assert!(!contact_ok(&onion(0)), "port 0");
        let mut v2 = onion(1);
        v2[36] = 2;
        assert!(!contact_ok(&v2), "onion version 2");
        assert!(contact_ok(&[0x04, 192, 0, 2, 1, 0x06, 0x11, 0xb1]));
        assert!(contact_ok(&[0x04, 192, 0, 2, 1, 0x91, 0x02, 0x11, 0xb1, 0xcd, 0x03]));
        assert!(!contact_ok(&[0x04, 192, 0, 2, 1, 0x91, 0x02, 0x11, 0xb1, 0xcc, 0x03]), "draft-29 QUIC");
        let mut v6 = vec![0x29];
        v6.extend_from_slice(&[0x20; 16]);
        v6.extend_from_slice(&[0x06, 0x11, 0xb1]);
        assert!(contact_ok(&v6));
        assert!(!contact_ok(&[0x04, 192, 0, 2, 1, 0x06, 0x11, 0xb1, 0xa5]), "a trailing byte");
    }

    #[test]
    fn a_provider_body_follows_the_record() {
        let m = me();
        m.check().unwrap();
        assert!(matches!(provider_body(None, &m), Some(Body::ProviderRegister { .. })));
        let rec = Provider {
            version: 3,
            status: records::ACTIVE,
            offers: m.offers,
            classes: m.classes,
            doc_cid: Vec::new(),
            doc_hash: [0; 32],
            contact: m.contact.clone(),
            grant_version: 1,
            registered_at: 1,
            next_key_index: 1,
            keys: vec![0],
        };
        assert_eq!(provider_body(Some(&rec), &m), None);
        let paused = Provider { status: records::PAUSED, ..rec.clone() };
        match provider_body(Some(&paused), &m) {
            Some(Body::ProviderUpdate { expected_version: 3, pause: 2, .. }) => {}
            other => panic!("{other:?}"),
        }
        let moved = ThisProvider { contact: vec![onion(4530)], ..m.clone() };
        match provider_body(Some(&rec), &moved) {
            Some(Body::ProviderUpdate { pause: 0, contact, .. }) => assert_eq!(contact, vec![onion(4530)]),
            other => panic!("{other:?}"),
        }
        let bad = ThisProvider { classes: 0, ..m };
        assert!(bad.check().is_err());
    }

    #[test]
    fn a_grant_adds_this_computers_key_and_keeps_the_others() {
        let account = Address([5; 20]);
        let word = tx::address_word(&account);
        let other = records::ServingKey { public_key: [1; 32], active_from: 10, retired_at: 0 };
        let p = ChainProvider {
            number: 1,
            address: account,
            record: Provider {
                version: 1,
                status: records::ACTIVE,
                offers: 1,
                classes: 1,
                doc_cid: Vec::new(),
                doc_hash: [0; 32],
                contact: vec![onion(1)],
                grant_version: 4,
                registered_at: 0,
                next_key_index: 1,
                keys: vec![0],
            },
            keys: vec![(0, other)],
        };
        let body = grant_body(&account, &p, &[2; 32], None, &[9; 64], 1_000).unwrap().unwrap();
        match body {
            Body::ServingGrantOwn {
                auth_version: 5,
                keys,
                key_proofs,
                key_count: 2,
                post_before,
                post_before_seconds,
                ..
            } => {
                assert_eq!(keys, vec![[1; 32], [2; 32]]);
                assert_eq!(key_proofs, vec![vec![9; 64]]);
                assert_eq!(post_before, 1_000 + GRANT_POST_MS);
                assert_eq!(post_before_seconds, post_before / 1000);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(grant_body(&account, &p, &[1; 32], Some((word, 0)), &[9; 64], 1).unwrap(), None, "listed already");
        assert!(grant_body(&account, &p, &[2; 32], Some(([8; 32], 0)), &[9; 64], 1).is_err(), "another's key");
        // A key of this provider's that a grant retired is seated again.
        assert!(grant_body(&account, &p, &[2; 32], Some((word, 3)), &[9; 64], 1).unwrap().is_some());
    }

    #[test]
    fn a_files_root_has_fixed_values() {
        // One file: the root over its leaf alone. Three: leaves 1 and 2 make
        // a node, and leaf 3 is promoted beside it.
        use ai_keys::abi::Abi;
        let leaf = |s: &B32| Abi::tagged("6529.AI.FileLeaf.v1").bytes32(s).hash();
        let node = |l: &B32, r: &B32| Abi::tagged("6529.MerkleNode.v1").bytes32(l).bytes32(r).hash();
        let root = |n: u64, top: &B32| Abi::tagged("6529.AI.ModelFiles.v1").uint(n).bytes32(top).hash();
        let (a, b, c) = ([1; 32], [2; 32], [3; 32]);
        assert_eq!(files_root(&[a]), root(1, &leaf(&a)));
        assert_eq!(files_root(&[a, b, c]), root(3, &node(&node(&leaf(&a), &leaf(&b)), &leaf(&c))));
        assert_eq!(files_root(&[]), [0; 32], "no files");
        // The values part A's page gives for its definition.
        assert_eq!(
            ai_keys::hex32(&files_root(&[a])),
            "0x9070e0420dfa32379305358d28e60b940ce2df900270cf477194268914700a7b"
        );
        assert_eq!(
            ai_keys::hex32(&files_root(&[a, b])),
            "0x6b6777f3bc1f09b758944c9f75af2a5dadc7d66d7d45839830cd6dc0c59f1a0f"
        );
        assert_eq!(
            ai_keys::hex32(&files_root(&[a, a])),
            "0x1b3536cad5d06de2272f92088b7c071d557435807e8c9dcfbcbf9c14cb088cb0",
            "a file listed twice gives two leaves"
        );
    }

    #[test]
    fn a_files_root_binds_the_count_and_the_order() {
        let a = files_root(&[[1; 32], [2; 32], [3; 32]]);
        assert_ne!(a, files_root(&[[2; 32], [1; 32], [3; 32]]));
        assert_ne!(a, files_root(&[[1; 32], [2; 32]]));
        assert_ne!(files_root(&[[1; 32]]), [0; 32]);
    }

    #[test]
    fn the_fake6529_asset_is_the_chains() {
        // The chain's specification, 1.6: assetId($fake6529).
        assert_eq!(ai_keys::hex32(&fake6529()), "0x805b35235135136ad5839eac3681ad25542413fad4eb1b6d19e9f491d047872e");
    }
}
