//! Transactions of module 0x10, and the two of the bank a wallet needs,
//! as the chain's `SignedTx v1`. The channel operations follow the stage 1
//! draft of 6529 AI's chain pages, and the champions' operations its
//! minimal page for founder-run champions. The chain has adopted neither
//! yet.
//!
//! A transaction is a [`TxHeader`] and a [`Body`]. Its txId is the EIP-712
//! digest of both under the chain's domain, `EIP712Domain(string
//! name,string version,bytes32 salt)` = {"6529 Network", "1",
//! NETWORK_ID}, with the primary type `<Op>(TxHeader header,<Op>Body
//! body)`. The wallet signs the txId, and [`Tx::signed`] puts the header,
//! the body and the signature into the bytes the chain API's `/v1/submit`
//! takes:
//!
//! `0x4001 || 0x0001 || NETWORK_ID || CE(header) || uint16 opType ||
//! uint16 opVersion || CE(body) || uint32 count || entries`
//!
//! Each entry is `uint8 role || uint8 keyType || bytes signature || bytes
//! proof`. A wallet's transaction has one entry: role 0, keyType 1, its
//! 65-byte `r || s || v` and an empty proof.
//!
//! [`Tx::typed_data`] gives the same transaction as EIP-712 typed data, for
//! a wallet's `eth_signTypedData_v4`, whose digest is the txId.

use ai_keys::eip712::{digest, hash_struct, type_hash, word_dynamic, word_uint, Domain};
use ai_keys::{keccak256, Address, B32};
use serde_json::{json, Map, Value};

use crate::ce::Writer;

/// The chain's domain name for transactions and off-chain messages.
pub const CHAIN_DOMAIN_NAME: &str = "6529 Network";
/// Its version.
pub const CHAIN_DOMAIN_VERSION: &str = "1";

/// `TxHeader`'s EIP-712 members. CE writes the three optional words as
/// options; EIP-712 writes zero for an absent one, and `ethRef` as its
/// number and hash.
pub const TX_HEADER_MEMBERS: &[(&str, &str)] = &[
    ("uint32", "ruleVersion"),
    ("bytes32", "principal"),
    ("uint8", "keyType"),
    ("bytes32", "keyId"),
    ("bytes32", "authRef"),
    ("uint32", "nonceLane"),
    ("uint64", "nonce"),
    ("uint64", "notBefore"),
    ("uint64", "expiresAt"),
    ("uint64", "ethRefNumber"),
    ("bytes32", "ethRefHash"),
    ("uint8", "feeMode"),
    ("bytes32", "sponsorRef"),
    ("uint128", "maxFee"),
    ("uint64", "maxWork"),
    ("uint128", "tipPerRU"),
];

/// keyType 1: a secp256k1 wallet.
pub const KEY_TYPE_WALLET: u8 = 1;
/// Fee mode 3: the signer pays from its own balance.
pub const FEE_MODE_SIGNER: u8 = 3;
/// The chain's largest transaction, in bytes.
pub const MAX_TX_BYTES: usize = 4_096;

/// A transaction's header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TxHeader {
    pub rule_version: u32,
    pub principal: B32,
    pub key_type: u8,
    pub key_id: B32,
    pub auth_ref: Option<B32>,
    pub nonce_lane: u32,
    pub nonce: u64,
    /// Unix ms from which the chain takes it.
    pub not_before: u64,
    /// Unix ms from which the chain no longer takes it.
    pub expires_at: u64,
    pub eth_ref: Option<(u64, B32)>,
    pub fee_mode: u8,
    pub sponsor_ref: Option<B32>,
    /// The most fee it pays, in base units of the chain's currency.
    pub max_fee: u128,
    /// The most work, in RU, it may use.
    pub max_work: u64,
    pub tip_per_ru: u128,
}

/// The 32-byte word of an address: 12 zero bytes, then the address.
pub fn address_word(a: &Address) -> B32 {
    let mut w = [0u8; 32];
    w[12..].copy_from_slice(&a.0);
    w
}

impl TxHeader {
    /// The header of a transaction an address account's wallet signs:
    /// principal zero, keyType 1, its address word as `keyId`, no
    /// `authRef`, nonce lane 0, the signer paying its own fee and no tip.
    pub fn wallet(
        rule_version: u32,
        account: &Address,
        nonce: u64,
        window: (u64, u64),
        max_fee: u128,
        max_work: u64,
    ) -> TxHeader {
        TxHeader {
            rule_version,
            principal: [0; 32],
            key_type: KEY_TYPE_WALLET,
            key_id: address_word(account),
            auth_ref: None,
            nonce_lane: 0,
            nonce,
            not_before: window.0,
            expires_at: window.1,
            eth_ref: None,
            fee_mode: FEE_MODE_SIGNER,
            sponsor_ref: None,
            max_fee,
            max_work,
            tip_per_ru: 0,
        }
    }

    /// The header's CE bytes.
    pub fn ce(&self) -> Vec<u8> {
        let mut w = Writer::new()
            .u32(self.rule_version)
            .fixed(&self.principal)
            .u8(self.key_type)
            .fixed(&self.key_id)
            .opt32(self.auth_ref.as_ref())
            .u32(self.nonce_lane)
            .u64(self.nonce)
            .u64(self.not_before)
            .u64(self.expires_at);
        w = match &self.eth_ref {
            None => w.u8(0),
            Some((n, h)) => w.u8(1).u64(*n).fixed(h),
        };
        w.u8(self.fee_mode)
            .opt32(self.sponsor_ref.as_ref())
            .u128(self.max_fee)
            .u64(self.max_work)
            .u128(self.tip_per_ru)
            .finish()
    }

    /// Reads a header's CE bytes.
    ///
    /// # Errors
    ///
    /// Bytes that aren't one header's CE.
    pub fn decode(bytes: &[u8]) -> Result<TxHeader, crate::ce::DecodeError> {
        let mut r = crate::ce::Reader::new(bytes);
        let h = Self::read(&mut r)?;
        r.end("header")?;
        Ok(h)
    }

    /// Reads a header at the start of `bytes`, and how many bytes it took.
    ///
    /// # Errors
    ///
    /// Bytes that don't start with one header's CE.
    pub fn decode_prefix(bytes: &[u8]) -> Result<(TxHeader, usize), crate::ce::DecodeError> {
        let mut r = crate::ce::Reader::new(bytes);
        let h = Self::read(&mut r)?;
        Ok((h, bytes.len() - r.left()))
    }

    fn read(r: &mut crate::ce::Reader<'_>) -> Result<TxHeader, crate::ce::DecodeError> {
        Ok(TxHeader {
            rule_version: r.u32("ruleVersion")?,
            principal: r.b32("principal")?,
            key_type: r.u8("keyType")?,
            key_id: r.b32("keyId")?,
            auth_ref: r.opt32("authRef")?,
            nonce_lane: r.u32("nonceLane")?,
            nonce: r.u64("nonce")?,
            not_before: r.u64("notBefore")?,
            expires_at: r.u64("expiresAt")?,
            eth_ref: match r.u8("ethRef")? {
                0 => None,
                1 => Some((r.u64("ethRef")?, r.b32("ethRef")?)),
                t => return Err(crate::ce::DecodeError(format!("ethRef: option tag {t}"))),
            },
            fee_mode: r.u8("feeMode")?,
            sponsor_ref: r.opt32("sponsorRef")?,
            max_fee: r.u128("maxFee")?,
            max_work: r.u64("maxWork")?,
            tip_per_ru: r.u128("tipPerRU")?,
        })
    }

    fn words(&self) -> Vec<B32> {
        let (eth_n, eth_h) = self.eth_ref.unwrap_or((0, [0; 32]));
        vec![
            word_uint(self.rule_version.into()),
            self.principal,
            word_uint(self.key_type.into()),
            self.key_id,
            self.auth_ref.unwrap_or([0; 32]),
            word_uint(self.nonce_lane.into()),
            word_uint(self.nonce.into()),
            word_uint(self.not_before.into()),
            word_uint(self.expires_at.into()),
            word_uint(eth_n.into()),
            eth_h,
            word_uint(self.fee_mode.into()),
            self.sponsor_ref.unwrap_or([0; 32]),
            word_uint(self.max_fee),
            word_uint(self.max_work.into()),
            word_uint(self.tip_per_ru),
        ]
    }

    fn json(&self) -> Value {
        let (eth_n, eth_h) = self.eth_ref.unwrap_or((0, [0; 32]));
        json!({
            "ruleVersion": self.rule_version,
            "principal": hx(&self.principal),
            "keyType": self.key_type,
            "keyId": hx(&self.key_id),
            "authRef": hx(&self.auth_ref.unwrap_or([0; 32])),
            "nonceLane": self.nonce_lane,
            "nonce": self.nonce.to_string(),
            "notBefore": self.not_before.to_string(),
            "expiresAt": self.expires_at.to_string(),
            "ethRefNumber": eth_n.to_string(),
            "ethRefHash": hx(&eth_h),
            "feeMode": self.fee_mode,
            "sponsorRef": hx(&self.sponsor_ref.unwrap_or([0; 32])),
            "maxFee": self.max_fee.to_string(),
            "maxWork": self.max_work.to_string(),
            "tipPerRU": self.tip_per_ru.to_string(),
        })
    }
}

fn hx(b: &[u8]) -> String {
    ai_keys::hex::encode0x(b)
}

/// `AuditRef`: the fixed integer version of a model, for the proved class.
/// No rule version in force takes one yet (`AUDIT_REF_MAX` is 0); the
/// encoding is here so that a body with one hashes as the chain hashes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditRef {
    pub int_files_root: B32,
    pub int_spec_sha256: B32,
    pub intref_build: B32,
    pub commit_scheme: u16,
    pub prover_config_root: B32,
    pub max_context: u32,
    pub decode_modes: u8,
    pub proof_kinds: Vec<u16>,
}

/// `AuditRef`'s EIP-712 members.
pub const AUDIT_REF_MEMBERS: &[(&str, &str)] = &[
    ("bytes32", "intFilesRoot"),
    ("bytes32", "intSpecSha256"),
    ("bytes32", "intrefBuild"),
    ("uint16", "commitScheme"),
    ("bytes32", "proverConfigRoot"),
    ("uint32", "maxContext"),
    ("uint8", "decodeModes"),
    ("uint16[]", "proofKinds"),
];

impl AuditRef {
    fn ce(&self, w: Writer) -> Writer {
        w.fixed(&self.int_files_root)
            .fixed(&self.int_spec_sha256)
            .fixed(&self.intref_build)
            .u16(self.commit_scheme)
            .fixed(&self.prover_config_root)
            .u32(self.max_context)
            .u8(self.decode_modes)
            .list_u16(&self.proof_kinds)
    }

    fn hash(&self) -> B32 {
        let th = type_hash(&encode_type("AuditRef", &[("AuditRef", AUDIT_REF_MEMBERS)]));
        let kinds: Vec<u8> = self.proof_kinds.iter().flat_map(|k| word_uint((*k).into())).collect();
        hash_struct(
            &th,
            &[
                self.int_files_root,
                self.int_spec_sha256,
                self.intref_build,
                word_uint(self.commit_scheme.into()),
                self.prover_config_root,
                word_uint(self.max_context.into()),
                word_uint(self.decode_modes.into()),
                keccak256(&kinds),
            ],
        )
    }

    fn json(&self) -> Value {
        json!({
            "intFilesRoot": hx(&self.int_files_root),
            "intSpecSha256": hx(&self.int_spec_sha256),
            "intrefBuild": hx(&self.intref_build),
            "commitScheme": self.commit_scheme,
            "proverConfigRoot": hx(&self.prover_config_root),
            "maxContext": self.max_context,
            "decodeModes": self.decode_modes,
            "proofKinds": self.proof_kinds,
        })
    }
}

/// The body of one operation of module 0x10.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body {
    /// 0x1004: the signer's provider record, its offers and contacts.
    ProviderRegister { offers: u8, classes: u8, doc_cid: Vec<u8>, doc_hash: B32, contact: Vec<Vec<u8>> },
    /// 0x1005: changes the record; `pause` 0 keeps the status, 1 pauses, 2
    /// resumes.
    ProviderUpdate {
        expected_version: u32,
        offers: u8,
        classes: u8,
        doc_cid: Vec<u8>,
        doc_hash: B32,
        pause: u8,
        contact: Vec<Vec<u8>>,
    },
    /// 0x1009 case 1: anyone posts a grant the wallet signed as a
    /// `ChainServingGrant`.
    ServingGrantPost {
        account: Address,
        auth_version: u64,
        keys: Vec<B32>,
        key_proofs: Vec<Vec<u8>>,
        key_count: u8,
        post_before: u64,
        anchor_epoch: u64,
        anchor_mix: B32,
        signature: Vec<u8>,
    },
    /// 0x1009 case 2: the wallet sets its own keys, and the transaction is
    /// the authorization.
    ServingGrantOwn {
        account: Address,
        auth_version: u64,
        keys: Vec<B32>,
        key_proofs: Vec<Vec<u8>>,
        key_count: u8,
        post_before: u64,
        post_before_seconds: u64,
    },
    /// 0x1001: an entry of the model registry.
    ModelRegister(ModelRegister),
    /// 0x1002: the registrant withdraws an entry.
    ModelWithdraw { model_id: B32 },
    /// 0x0901: moves `amount` of an asset to a holder; `recipient_kind` 2
    /// is an address, as its address word. CE writes `memo` as an option,
    /// and EIP-712 writes zero for none.
    BalanceTransfer { asset_id: B32, amount: u128, recipient_kind: u8, recipient: B32, memo: Option<B32> },
    /// 0x0903: the signer's address takes the credits held for it, 1 to
    /// 16, in ascending order.
    PendingClaim { pending_ids: Vec<B32> },
    /// 0x1010: the buyer locks `amount` for one provider, an address word,
    /// until `expires_at`, under one voucher key: keyType 1, an address
    /// word, or 2, an Ed25519 public key.
    ChannelOpen { provider: B32, amount: u128, expires_at: u64, key_type: u8, key: B32 },
    /// 0x1012: the provider claims a voucher: its fields and the voucher
    /// key's signature.
    ChannelClaim {
        channel_id: B32,
        cumulative: u128,
        increase: u128,
        seq: u64,
        last_receipt: B32,
        issued_at: u64,
        signature: Vec<u8>,
    },
    /// 0x1013: a close at `final_paid` both sides signed; the sending
    /// side's own signature may be empty.
    ChannelCloseCoop { channel_id: B32, final_paid: u128, payer_sig: Vec<u8>, provider_sig: Vec<u8>, valid_until: u64 },
    /// 0x0101, native: a wallet bound to no identity creates one and is its
    /// first wallet. `legacy_id` is absent outside the import, and `handle`
    /// and `profile_doc_cid` may be empty.
    IdentityCreate { legacy_id: Option<[u8; 16]>, handle: String, profile_doc_cid: Vec<u8> },
    /// 0x1101: the founder marks an identity with one wallet as a
    /// champion, with its charter's hash, its daily cap and its wallet's
    /// consent ([`crate::champion`]).
    ChampionCreate { champion: B32, charter_hash: B32, daily_out_cap: u128, consent: Vec<u8> },
    /// 0x1135: the founder changes the fields `fields` names: bit 0 the
    /// charter's hash, bit 1 the daily cap, bit 2 the pause.
    ChampionUpdate { champion: B32, fields: u8, charter_hash: B32, daily_out_cap: u128, paused: u8 },
    /// 0x1134: the champion records a new root of one of its knowledge
    /// stores: the store's index, the next version, the root's CID, its
    /// size and the hash of its manifest.
    StoreRootSet { store: u8, flags: u8, version: u32, cid: Vec<u8>, size_bytes: u64 },
}

/// MODEL_REGISTER's body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRegister {
    pub kind: u8,
    pub inputs: u8,
    pub outputs: u16,
    pub files_cid: Vec<u8>,
    pub cid_profile: u8,
    pub files_root: B32,
    pub total_bytes: u64,
    pub license_id: u16,
    pub license_class: u8,
    pub conditions: u32,
    pub engines: u16,
    pub manifest_cid: Vec<u8>,
    pub manifest_sha256: B32,
    pub base_model_id: B32,
    pub relation: u8,
    pub audit_ref: Vec<AuditRef>,
}

const PROVIDER_REGISTER_MEMBERS: &[(&str, &str)] =
    &[("uint8", "offers"), ("uint8", "classes"), ("bytes", "docCid"), ("bytes32", "docHash"), ("bytes[]", "contact")];
const PROVIDER_UPDATE_MEMBERS: &[(&str, &str)] = &[
    ("uint32", "expectedVersion"),
    ("uint8", "offers"),
    ("uint8", "classes"),
    ("bytes", "docCid"),
    ("bytes32", "docHash"),
    ("uint8", "pause"),
    ("bytes[]", "contact"),
];
const GRANT_POST_MEMBERS: &[(&str, &str)] = &[
    ("address", "account"),
    ("uint64", "authVersion"),
    ("bytes32[]", "keys"),
    ("bytes[]", "keyProofs"),
    ("uint8", "keyCount"),
    ("uint64", "postBefore"),
    ("uint64", "anchorEpoch"),
    ("bytes32", "anchorMix"),
    ("bytes", "signature"),
];
const GRANT_OWN_MEMBERS: &[(&str, &str)] = &[
    ("address", "account"),
    ("uint64", "authVersion"),
    ("bytes32[]", "keys"),
    ("bytes[]", "keyProofs"),
    ("uint8", "keyCount"),
    ("uint64", "postBefore"),
    ("uint64", "postBeforeSeconds"),
];
const MODEL_REGISTER_MEMBERS: &[(&str, &str)] = &[
    ("uint8", "kind"),
    ("uint8", "inputs"),
    ("uint16", "outputs"),
    ("bytes", "filesCid"),
    ("uint8", "cidProfile"),
    ("bytes32", "filesRoot"),
    ("uint64", "totalBytes"),
    ("uint16", "licenseId"),
    ("uint8", "licenseClass"),
    ("uint32", "conditions"),
    ("uint16", "engines"),
    ("bytes", "manifestCid"),
    ("bytes32", "manifestSha256"),
    ("bytes32", "baseModelId"),
    ("uint8", "relation"),
    ("AuditRef[]", "auditRef"),
];
const MODEL_WITHDRAW_MEMBERS: &[(&str, &str)] = &[("bytes32", "modelId")];
const BALANCE_TRANSFER_MEMBERS: &[(&str, &str)] = &[
    ("bytes32", "assetId"),
    ("uint128", "amount"),
    ("uint8", "recipientKind"),
    ("bytes32", "recipient"),
    ("bytes32", "memo"),
];
const PENDING_CLAIM_MEMBERS: &[(&str, &str)] = &[("bytes32[]", "pendingIds")];
const CHANNEL_OPEN_MEMBERS: &[(&str, &str)] = &[
    ("bytes32", "provider"),
    ("uint128", "amount"),
    ("uint64", "expiresAt"),
    ("uint8", "keyType"),
    ("bytes32", "key"),
];
const CHANNEL_CLAIM_MEMBERS: &[(&str, &str)] = &[
    ("bytes32", "channelId"),
    ("uint128", "cumulative"),
    ("uint128", "increase"),
    ("uint64", "seq"),
    ("bytes32", "lastReceipt"),
    ("uint64", "issuedAt"),
    ("bytes", "signature"),
];
const IDENTITY_CREATE_MEMBERS: &[(&str, &str)] =
    &[("bytes16", "legacyId"), ("string", "handle"), ("bytes", "profileDocCid")];
const CHANNEL_CLOSE_COOP_MEMBERS: &[(&str, &str)] = &[
    ("bytes32", "channelId"),
    ("uint128", "finalPaid"),
    ("bytes", "payerSig"),
    ("bytes", "providerSig"),
    ("uint64", "validUntil"),
];

/// `keccak256` over each item's hash: an EIP-712 `bytes[]`.
fn word_bytes_list<T: AsRef<[u8]>>(items: &[T]) -> B32 {
    let mut buf = Vec::with_capacity(32 * items.len());
    for i in items {
        buf.extend_from_slice(&keccak256(i.as_ref()));
    }
    keccak256(&buf)
}

/// `keccak256` over the words: an EIP-712 `bytes32[]`.
fn word_b32_list(items: &[B32]) -> B32 {
    let mut buf = Vec::with_capacity(32 * items.len());
    for i in items {
        buf.extend_from_slice(i);
    }
    keccak256(&buf)
}

fn word_address(a: &Address) -> B32 {
    address_word(a)
}

fn hex_list<T: AsRef<[u8]>>(items: &[T]) -> Value {
    Value::Array(items.iter().map(|i| Value::String(hx(i.as_ref()))).collect())
}

/// EIP-712 `encodeType` for `primary` among `types`: the primary type, then
/// each type it names, sorted by name.
pub fn encode_type(primary: &str, types: &[(&str, &[(&str, &str)])]) -> String {
    let sig = |name: &str, members: &[(&str, &str)]| {
        let f: Vec<String> = members.iter().map(|(t, n)| format!("{t} {n}")).collect();
        format!("{name}({})", f.join(","))
    };
    let find = |n: &str| types.iter().find(|(name, _)| *name == n).map(|(_, m)| *m);
    let mut deps = std::collections::BTreeSet::new();
    let mut stack = vec![primary.to_string()];
    while let Some(n) = stack.pop() {
        let Some(members) = find(&n) else { continue };
        for (t, _) in members {
            let base = t.split('[').next().unwrap_or(t);
            if base != primary && find(base).is_some() && deps.insert(base.to_string()) {
                stack.push(base.to_string());
            }
        }
    }
    let mut out = find(primary).map(|m| sig(primary, m)).unwrap_or_default();
    for d in deps {
        if let Some(m) = find(&d) {
            out.push_str(&sig(&d, m));
        }
    }
    out
}

impl Body {
    /// The operation's code, `opType`.
    pub fn op_type(&self) -> u16 {
        match self {
            Body::ModelRegister(_) => 0x1001,
            Body::ModelWithdraw { .. } => 0x1002,
            Body::ProviderRegister { .. } => 0x1004,
            Body::ProviderUpdate { .. } => 0x1005,
            Body::ServingGrantPost { .. } | Body::ServingGrantOwn { .. } => 0x1009,
            Body::BalanceTransfer { .. } => 0x0901,
            Body::PendingClaim { .. } => 0x0903,
            Body::ChannelOpen { .. } => 0x1010,
            Body::ChannelClaim { .. } => 0x1012,
            Body::ChannelCloseCoop { .. } => 0x1013,
            Body::IdentityCreate { .. } => 0x0101,
            Body::ChampionCreate { .. } => crate::champion::ids::CHAMPION_CREATE,
            Body::ChampionUpdate { .. } => crate::champion::ids::CHAMPION_UPDATE,
            Body::StoreRootSet { .. } => crate::champion::ids::STORE_ROOT_SET,
        }
    }

    /// Its name in the chain's catalogue.
    pub fn op_name(&self) -> &'static str {
        match self {
            Body::ModelRegister(_) => "MODEL_REGISTER",
            Body::ModelWithdraw { .. } => "MODEL_WITHDRAW",
            Body::ProviderRegister { .. } => "PROVIDER_REGISTER",
            Body::ProviderUpdate { .. } => "PROVIDER_UPDATE",
            Body::ServingGrantPost { .. } | Body::ServingGrantOwn { .. } => "SERVING_GRANT",
            Body::BalanceTransfer { .. } => "BALANCE_TRANSFER",
            Body::PendingClaim { .. } => "PENDING_CLAIM",
            Body::ChannelOpen { .. } => "CHANNEL_OPEN",
            Body::ChannelClaim { .. } => "CHANNEL_CLAIM",
            Body::ChannelCloseCoop { .. } => "CHANNEL_CLOSE_COOP",
            Body::IdentityCreate { .. } => "IDENTITY_CREATE",
            Body::ChampionCreate { .. } => "CHAMPION_CREATE",
            Body::ChampionUpdate { .. } => "CHAMPION_UPDATE",
            Body::StoreRootSet { .. } => "STORE_ROOT_SET",
        }
    }

    /// The transaction's EIP-712 primary type.
    pub fn primary(&self) -> &'static str {
        match self {
            Body::ModelRegister(_) => "ModelRegister",
            Body::ModelWithdraw { .. } => "ModelWithdraw",
            Body::ProviderRegister { .. } => "ProviderRegister",
            Body::ProviderUpdate { .. } => "ProviderUpdate",
            Body::ServingGrantPost { .. } => "ServingGrantPost",
            Body::ServingGrantOwn { .. } => "ServingGrantOwn",
            Body::BalanceTransfer { .. } => "BalanceTransfer",
            Body::PendingClaim { .. } => "PendingClaim",
            Body::ChannelOpen { .. } => "ChannelOpen",
            Body::ChannelClaim { .. } => "ChannelClaim",
            Body::ChannelCloseCoop { .. } => "ChannelCloseCoop",
            Body::IdentityCreate { .. } => "IdentityCreate",
            Body::ChampionCreate { .. } => "ChampionCreate",
            Body::ChampionUpdate { .. } => "ChampionUpdate",
            Body::StoreRootSet { .. } => "StoreRootSet",
        }
    }

    fn members(&self) -> &'static [(&'static str, &'static str)] {
        match self {
            Body::ModelRegister(_) => MODEL_REGISTER_MEMBERS,
            Body::ModelWithdraw { .. } => MODEL_WITHDRAW_MEMBERS,
            Body::ProviderRegister { .. } => PROVIDER_REGISTER_MEMBERS,
            Body::ProviderUpdate { .. } => PROVIDER_UPDATE_MEMBERS,
            Body::ServingGrantPost { .. } => GRANT_POST_MEMBERS,
            Body::ServingGrantOwn { .. } => GRANT_OWN_MEMBERS,
            Body::BalanceTransfer { .. } => BALANCE_TRANSFER_MEMBERS,
            Body::PendingClaim { .. } => PENDING_CLAIM_MEMBERS,
            Body::ChannelOpen { .. } => CHANNEL_OPEN_MEMBERS,
            Body::ChannelClaim { .. } => CHANNEL_CLAIM_MEMBERS,
            Body::ChannelCloseCoop { .. } => CHANNEL_CLOSE_COOP_MEMBERS,
            Body::IdentityCreate { .. } => IDENTITY_CREATE_MEMBERS,
            Body::ChampionCreate { .. } => crate::champion::CHAMPION_CREATE_MEMBERS,
            Body::ChampionUpdate { .. } => crate::champion::CHAMPION_UPDATE_MEMBERS,
            Body::StoreRootSet { .. } => crate::champion::STORE_ROOT_SET_MEMBERS,
        }
    }

    /// The body's type name, `<primary>Body`.
    pub fn body_type(&self) -> String {
        format!("{}Body", self.primary())
    }

    /// The transaction's EIP-712 types, `EIP712Domain` left out, as
    /// `(name, members)`.
    fn types(&self) -> Vec<(String, &'static [(&'static str, &'static str)])> {
        let mut t = vec![(self.body_type(), self.members()), ("TxHeader".to_string(), TX_HEADER_MEMBERS)];
        if matches!(self, Body::ModelRegister(_)) {
            t.push(("AuditRef".to_string(), AUDIT_REF_MEMBERS));
        }
        t
    }

    /// `encodeType` of the transaction's primary type.
    pub fn encode_type(&self) -> String {
        let body_type = self.body_type();
        let primary_members: Vec<(&str, &str)> = vec![("TxHeader", "header"), (body_type.as_str(), "body")];
        let owned = self.types();
        let mut all: Vec<(&str, &[(&str, &str)])> = owned.iter().map(|(n, m)| (n.as_str(), *m)).collect();
        all.push((self.primary(), &primary_members));
        encode_type(self.primary(), &all)
    }

    /// `opVersion`: 1 for every body here.
    pub fn op_version(&self) -> u16 {
        1
    }

    /// The body's CE bytes. SERVING_GRANT's body is a variant: its case, 1
    /// or 2, as a uint16 before the fields.
    pub fn ce(&self) -> Vec<u8> {
        match self {
            Body::ProviderRegister { offers, classes, doc_cid, doc_hash, contact } => {
                Writer::new().u8(*offers).u8(*classes).bytes(doc_cid).fixed(doc_hash).list_bytes(contact).finish()
            }
            Body::ProviderUpdate { expected_version, offers, classes, doc_cid, doc_hash, pause, contact } => {
                Writer::new()
                    .u32(*expected_version)
                    .u8(*offers)
                    .u8(*classes)
                    .bytes(doc_cid)
                    .fixed(doc_hash)
                    .u8(*pause)
                    .list_bytes(contact)
                    .finish()
            }
            Body::ServingGrantPost {
                account,
                auth_version,
                keys,
                key_proofs,
                key_count,
                post_before,
                anchor_epoch,
                anchor_mix,
                signature,
            } => Writer::new()
                .u16(1)
                .fixed(&account.0)
                .u64(*auth_version)
                .list32(keys)
                .list_bytes(key_proofs)
                .u8(*key_count)
                .u64(*post_before)
                .u64(*anchor_epoch)
                .fixed(anchor_mix)
                .bytes(signature)
                .finish(),
            Body::ServingGrantOwn {
                account,
                auth_version,
                keys,
                key_proofs,
                key_count,
                post_before,
                post_before_seconds,
            } => Writer::new()
                .u16(2)
                .fixed(&account.0)
                .u64(*auth_version)
                .list32(keys)
                .list_bytes(key_proofs)
                .u8(*key_count)
                .u64(*post_before)
                .u64(*post_before_seconds)
                .finish(),
            Body::ModelRegister(m) => {
                let mut w = Writer::new()
                    .u8(m.kind)
                    .u8(m.inputs)
                    .u16(m.outputs)
                    .bytes(&m.files_cid)
                    .u8(m.cid_profile)
                    .fixed(&m.files_root)
                    .u64(m.total_bytes)
                    .u16(m.license_id)
                    .u8(m.license_class)
                    .u32(m.conditions)
                    .u16(m.engines)
                    .bytes(&m.manifest_cid)
                    .fixed(&m.manifest_sha256)
                    .fixed(&m.base_model_id)
                    .u8(m.relation)
                    .u32(u32::try_from(m.audit_ref.len()).unwrap_or(u32::MAX));
                for a in &m.audit_ref {
                    w = a.ce(w);
                }
                w.finish()
            }
            Body::ModelWithdraw { model_id } => Writer::new().fixed(model_id).finish(),
            Body::BalanceTransfer { asset_id, amount, recipient_kind, recipient, memo } => Writer::new()
                .fixed(asset_id)
                .u128(*amount)
                .u8(*recipient_kind)
                .fixed(recipient)
                .opt32(memo.as_ref())
                .finish(),
            Body::PendingClaim { pending_ids } => Writer::new().list32(pending_ids).finish(),
            Body::ChannelOpen { provider, amount, expires_at, key_type, key } => {
                Writer::new().fixed(provider).u128(*amount).u64(*expires_at).u8(*key_type).fixed(key).finish()
            }
            Body::ChannelClaim { channel_id, cumulative, increase, seq, last_receipt, issued_at, signature } => {
                Writer::new()
                    .fixed(channel_id)
                    .u128(*cumulative)
                    .u128(*increase)
                    .u64(*seq)
                    .fixed(last_receipt)
                    .u64(*issued_at)
                    .bytes(signature)
                    .finish()
            }
            Body::ChannelCloseCoop { channel_id, final_paid, payer_sig, provider_sig, valid_until } => Writer::new()
                .fixed(channel_id)
                .u128(*final_paid)
                .bytes(payer_sig)
                .bytes(provider_sig)
                .u64(*valid_until)
                .finish(),
            Body::IdentityCreate { legacy_id, handle, profile_doc_cid } => {
                let w = match legacy_id {
                    None => Writer::new().u8(0),
                    Some(id) => Writer::new().u8(1).fixed(id),
                };
                w.bytes(handle.as_bytes()).bytes(profile_doc_cid).finish()
            }
            Body::ChampionCreate { champion, charter_hash, daily_out_cap, consent } => {
                Writer::new().fixed(champion).fixed(charter_hash).u128(*daily_out_cap).bytes(consent).finish()
            }
            Body::ChampionUpdate { champion, fields, charter_hash, daily_out_cap, paused } => {
                Writer::new().fixed(champion).u8(*fields).fixed(charter_hash).u128(*daily_out_cap).u8(*paused).finish()
            }
            Body::StoreRootSet { store, flags, version, cid, size_bytes } => {
                Writer::new().u8(*store).u8(*flags).u32(*version).bytes(cid).u64(*size_bytes).finish()
            }
        }
    }

    fn words(&self) -> Vec<B32> {
        let u = |v: u64| word_uint(v.into());
        match self {
            Body::ProviderRegister { offers, classes, doc_cid, doc_hash, contact } => {
                vec![
                    u((*offers).into()),
                    u((*classes).into()),
                    word_dynamic(doc_cid),
                    *doc_hash,
                    word_bytes_list(contact),
                ]
            }
            Body::ProviderUpdate { expected_version, offers, classes, doc_cid, doc_hash, pause, contact } => vec![
                u((*expected_version).into()),
                u((*offers).into()),
                u((*classes).into()),
                word_dynamic(doc_cid),
                *doc_hash,
                u((*pause).into()),
                word_bytes_list(contact),
            ],
            Body::ServingGrantPost {
                account,
                auth_version,
                keys,
                key_proofs,
                key_count,
                post_before,
                anchor_epoch,
                anchor_mix,
                signature,
            } => vec![
                word_address(account),
                u(*auth_version),
                word_b32_list(keys),
                word_bytes_list(key_proofs),
                u((*key_count).into()),
                u(*post_before),
                u(*anchor_epoch),
                *anchor_mix,
                word_dynamic(signature),
            ],
            Body::ServingGrantOwn {
                account,
                auth_version,
                keys,
                key_proofs,
                key_count,
                post_before,
                post_before_seconds,
            } => {
                vec![
                    word_address(account),
                    u(*auth_version),
                    word_b32_list(keys),
                    word_bytes_list(key_proofs),
                    u((*key_count).into()),
                    u(*post_before),
                    u(*post_before_seconds),
                ]
            }
            Body::ModelRegister(m) => {
                let audits: Vec<u8> = m.audit_ref.iter().flat_map(|a| a.hash()).collect();
                vec![
                    u(m.kind.into()),
                    u(m.inputs.into()),
                    u(m.outputs.into()),
                    word_dynamic(&m.files_cid),
                    u(m.cid_profile.into()),
                    m.files_root,
                    u(m.total_bytes),
                    u(m.license_id.into()),
                    u(m.license_class.into()),
                    u(m.conditions.into()),
                    u(m.engines.into()),
                    word_dynamic(&m.manifest_cid),
                    m.manifest_sha256,
                    m.base_model_id,
                    u(m.relation.into()),
                    keccak256(&audits),
                ]
            }
            Body::ModelWithdraw { model_id } => vec![*model_id],
            Body::BalanceTransfer { asset_id, amount, recipient_kind, recipient, memo } => {
                vec![*asset_id, word_uint(*amount), u((*recipient_kind).into()), *recipient, memo.unwrap_or([0; 32])]
            }
            Body::PendingClaim { pending_ids } => vec![word_b32_list(pending_ids)],
            Body::ChannelOpen { provider, amount, expires_at, key_type, key } => {
                vec![*provider, word_uint(*amount), u(*expires_at), u((*key_type).into()), *key]
            }
            Body::ChannelClaim { channel_id, cumulative, increase, seq, last_receipt, issued_at, signature } => vec![
                *channel_id,
                word_uint(*cumulative),
                word_uint(*increase),
                u(*seq),
                *last_receipt,
                u(*issued_at),
                word_dynamic(signature),
            ],
            Body::ChannelCloseCoop { channel_id, final_paid, payer_sig, provider_sig, valid_until } => vec![
                *channel_id,
                word_uint(*final_paid),
                word_dynamic(payer_sig),
                word_dynamic(provider_sig),
                u(*valid_until),
            ],
            Body::IdentityCreate { legacy_id, handle, profile_doc_cid } => {
                // EIP-712 pads a bytes16 on the right; an absent one is zero.
                let mut id = [0u8; 32];
                id[..16].copy_from_slice(&legacy_id.unwrap_or([0; 16]));
                vec![id, word_dynamic(handle.as_bytes()), word_dynamic(profile_doc_cid)]
            }
            Body::ChampionCreate { champion, charter_hash, daily_out_cap, consent } => {
                vec![*champion, *charter_hash, word_uint(*daily_out_cap), word_dynamic(consent)]
            }
            Body::ChampionUpdate { champion, fields, charter_hash, daily_out_cap, paused } => {
                vec![*champion, u((*fields).into()), *charter_hash, word_uint(*daily_out_cap), u((*paused).into())]
            }
            Body::StoreRootSet { store, flags, version, cid, size_bytes } => {
                vec![u((*store).into()), u((*flags).into()), u((*version).into()), word_dynamic(cid), u(*size_bytes)]
            }
        }
    }

    /// The body as a typed-data message. Integers of 64 bits and more are
    /// decimal strings, which wallets take for any `uint`.
    pub fn json(&self) -> Value {
        match self {
            Body::ProviderRegister { offers, classes, doc_cid, doc_hash, contact } => json!({
                "offers": offers, "classes": classes, "docCid": hx(doc_cid), "docHash": hx(doc_hash),
                "contact": hex_list(contact),
            }),
            Body::ProviderUpdate { expected_version, offers, classes, doc_cid, doc_hash, pause, contact } => json!({
                "expectedVersion": expected_version, "offers": offers, "classes": classes, "docCid": hx(doc_cid),
                "docHash": hx(doc_hash), "pause": pause, "contact": hex_list(contact),
            }),
            Body::ServingGrantPost {
                account,
                auth_version,
                keys,
                key_proofs,
                key_count,
                post_before,
                anchor_epoch,
                anchor_mix,
                signature,
            } => json!({
                "account": account.to_string(), "authVersion": auth_version.to_string(), "keys": hex_list(keys),
                "keyProofs": hex_list(key_proofs), "keyCount": key_count, "postBefore": post_before.to_string(),
                "anchorEpoch": anchor_epoch.to_string(), "anchorMix": hx(anchor_mix), "signature": hx(signature),
            }),
            Body::ServingGrantOwn {
                account,
                auth_version,
                keys,
                key_proofs,
                key_count,
                post_before,
                post_before_seconds,
            } => {
                json!({
                    "account": account.to_string(), "authVersion": auth_version.to_string(), "keys": hex_list(keys),
                    "keyProofs": hex_list(key_proofs), "keyCount": key_count, "postBefore": post_before.to_string(),
                    "postBeforeSeconds": post_before_seconds.to_string(),
                })
            }
            Body::ModelRegister(m) => json!({
                "kind": m.kind, "inputs": m.inputs, "outputs": m.outputs, "filesCid": hx(&m.files_cid),
                "cidProfile": m.cid_profile, "filesRoot": hx(&m.files_root), "totalBytes": m.total_bytes.to_string(),
                "licenseId": m.license_id, "licenseClass": m.license_class, "conditions": m.conditions,
                "engines": m.engines, "manifestCid": hx(&m.manifest_cid), "manifestSha256": hx(&m.manifest_sha256),
                "baseModelId": hx(&m.base_model_id), "relation": m.relation,
                "auditRef": m.audit_ref.iter().map(AuditRef::json).collect::<Vec<_>>(),
            }),
            Body::ModelWithdraw { model_id } => json!({ "modelId": hx(model_id) }),
            Body::BalanceTransfer { asset_id, amount, recipient_kind, recipient, memo } => json!({
                "assetId": hx(asset_id), "amount": amount.to_string(), "recipientKind": recipient_kind,
                "recipient": hx(recipient), "memo": hx(&memo.unwrap_or([0; 32])),
            }),
            Body::PendingClaim { pending_ids } => json!({ "pendingIds": hex_list(pending_ids) }),
            Body::ChannelOpen { provider, amount, expires_at, key_type, key } => json!({
                "provider": hx(provider), "amount": amount.to_string(), "expiresAt": expires_at.to_string(),
                "keyType": key_type, "key": hx(key),
            }),
            Body::ChannelClaim { channel_id, cumulative, increase, seq, last_receipt, issued_at, signature } => json!({
                "channelId": hx(channel_id), "cumulative": cumulative.to_string(), "increase": increase.to_string(),
                "seq": seq.to_string(), "lastReceipt": hx(last_receipt), "issuedAt": issued_at.to_string(),
                "signature": hx(signature),
            }),
            Body::ChannelCloseCoop { channel_id, final_paid, payer_sig, provider_sig, valid_until } => json!({
                "channelId": hx(channel_id), "finalPaid": final_paid.to_string(), "payerSig": hx(payer_sig),
                "providerSig": hx(provider_sig), "validUntil": valid_until.to_string(),
            }),
            Body::IdentityCreate { legacy_id, handle, profile_doc_cid } => json!({
                "legacyId": hx(&legacy_id.unwrap_or([0; 16])), "handle": handle, "profileDocCid": hx(profile_doc_cid),
            }),
            Body::ChampionCreate { champion, charter_hash, daily_out_cap, consent } => json!({
                "champion": hx(champion), "charterHash": hx(charter_hash), "dailyOutCap": daily_out_cap.to_string(),
                "consent": hx(consent),
            }),
            Body::ChampionUpdate { champion, fields, charter_hash, daily_out_cap, paused } => json!({
                "champion": hx(champion), "fields": fields, "charterHash": hx(charter_hash),
                "dailyOutCap": daily_out_cap.to_string(), "paused": paused,
            }),
            Body::StoreRootSet { store, flags, version, cid, size_bytes } => json!({
                "store": store, "flags": flags, "version": version, "cid": hx(cid), "sizeBytes": size_bytes.to_string(),
            }),
        }
    }
}

/// The chain's EIP-712 domain for `network_id`.
pub fn chain_domain(network_id: &B32) -> Domain {
    Domain {
        name: Some(CHAIN_DOMAIN_NAME.into()),
        version: Some(CHAIN_DOMAIN_VERSION.into()),
        salt: Some(*network_id),
        ..Domain::default()
    }
}

/// A transaction before its signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tx {
    pub header: TxHeader,
    pub body: Body,
}

impl Tx {
    /// `hashStruct` of the header.
    pub fn header_hash(&self) -> B32 {
        hash_struct(&type_hash(&encode_type("TxHeader", &[("TxHeader", TX_HEADER_MEMBERS)])), &self.header.words())
    }

    /// `hashStruct` of the body.
    pub fn payload_hash(&self) -> B32 {
        let owned = self.body.types();
        let all: Vec<(&str, &[(&str, &str)])> = owned.iter().map(|(n, m)| (n.as_str(), *m)).collect();
        hash_struct(&type_hash(&encode_type(&self.body.body_type(), &all)), &self.body.words())
    }

    /// The txId: the EIP-712 digest the wallet signs.
    pub fn tx_id(&self, network_id: &B32) -> B32 {
        let th = type_hash(&self.body.encode_type());
        let mut buf = Vec::with_capacity(96);
        buf.extend_from_slice(&th);
        buf.extend_from_slice(&self.header_hash());
        buf.extend_from_slice(&self.payload_hash());
        digest(&chain_domain(network_id).separator(), &keccak256(&buf))
    }

    /// The signed transaction's bytes, with one entry: role 0, the
    /// header's keyType, `signature` and an empty proof.
    pub fn signed(&self, network_id: &B32, signature: &[u8]) -> Vec<u8> {
        let mut out = Writer::new()
            .u8(0x40)
            .u8(0x01)
            .u16(1)
            .fixed(network_id)
            .fixed(&self.header.ce())
            .u16(self.body.op_type())
            .u16(self.body.op_version())
            .fixed(&self.body.ce())
            .u32(1)
            .u8(0)
            .u8(self.header.key_type)
            .bytes(signature)
            .bytes(&[])
            .finish();
        out.shrink_to_fit();
        out
    }

    /// The transaction's bytes up to and including the body, with no
    /// signature list: the unsigned form the chain API's `/v1/draft` gives.
    pub fn unsigned(&self, network_id: &B32) -> Vec<u8> {
        Writer::new()
            .u8(0x40)
            .u8(0x01)
            .u16(1)
            .fixed(network_id)
            .fixed(&self.header.ce())
            .u16(self.body.op_type())
            .u16(self.body.op_version())
            .fixed(&self.body.ce())
            .finish()
    }

    /// The transaction as EIP-712 typed data for a wallet to sign: its
    /// digest is [`Tx::tx_id`].
    pub fn typed_data(&self, network_id: &B32) -> Value {
        let member_json = |m: &[(&str, &str)]| -> Value {
            Value::Array(m.iter().map(|(t, n)| json!({ "name": n, "type": t })).collect())
        };
        let mut types = Map::new();
        types.insert(
            "EIP712Domain".into(),
            json!([
                { "name": "name", "type": "string" },
                { "name": "version", "type": "string" },
                { "name": "salt", "type": "bytes32" },
            ]),
        );
        types.insert(
            self.body.primary().into(),
            json!([{ "name": "header", "type": "TxHeader" }, { "name": "body", "type": self.body.body_type() }]),
        );
        for (name, members) in self.body.types() {
            types.insert(name, member_json(members));
        }
        json!({
            "types": types,
            "primaryType": self.body.primary(),
            "domain": { "name": CHAIN_DOMAIN_NAME, "version": CHAIN_DOMAIN_VERSION, "salt": hx(network_id) },
            "message": { "header": self.header.json(), "body": self.body.json() },
        })
    }
}

/// `secs(t)`: a time in ms as whole seconds, a floor, as the chain derives
/// `postBeforeSeconds`.
pub fn secs(ms: u64) -> u64 {
    ms / 1000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_primary_type_names_its_body_and_header() {
        let b = Body::ModelWithdraw { model_id: [1; 32] };
        assert_eq!(
            b.encode_type(),
            format!(
                "ModelWithdraw(TxHeader header,ModelWithdrawBody body)ModelWithdrawBody(bytes32 modelId)TxHeader({})",
                TX_HEADER_MEMBERS.iter().map(|(t, n)| format!("{t} {n}")).collect::<Vec<_>>().join(",")
            )
        );
    }

    #[test]
    fn a_wallet_header_is_principal_zero_and_its_address_word() {
        let a = Address([7; 20]);
        let h = TxHeader::wallet(10, &a, 3, (1, 2), 5, 6);
        assert_eq!(h.principal, [0; 32]);
        assert_eq!(&h.key_id[12..], &a.0);
        assert_eq!(h.key_id[..12], [0; 12]);
        assert_eq!(h.fee_mode, FEE_MODE_SIGNER);
    }

    #[test]
    fn the_bank_bodies_have_the_chains_type_hashes() {
        // The chain's specification, 1.10: PendingClaim's typeHash.
        let claim = Body::PendingClaim { pending_ids: vec![[1; 32]] };
        assert_eq!(
            ai_keys::hex32(&type_hash(&claim.encode_type())),
            "0x66536801abc866d79dc35cc1c4dd233d8e4f5ef82b2d6c6c73d91371c2bb3eed"
        );
        assert_eq!(claim.ce(), [vec![0, 0, 0, 1], vec![1; 32]].concat());
        let t =
            Body::BalanceTransfer { asset_id: [2; 32], amount: 5, recipient_kind: 2, recipient: [3; 32], memo: None };
        assert_eq!(t.op_type(), 0x0901);
        // As the chain API's draft wrote it: no memo is one zero byte.
        assert_eq!(t.ce(), [vec![2; 32], 5u128.to_be_bytes().to_vec(), vec![2], vec![3; 32], vec![0]].concat());
        assert!(t.encode_type().starts_with("BalanceTransfer(TxHeader header,BalanceTransferBody body)"));
    }
}
