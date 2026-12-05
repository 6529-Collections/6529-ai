//! `AiReceipt` and `AiHourLeaf`, the two objects a serving key signs for
//! the chain's part B: their fields, their canonical encodings (CE) and
//! their EIP-712 digests.
//!
//! Both are typed data under 6529 AI's domain:
//!
//! ```text
//! EIP712Domain(string name,string version,bytes32 salt)
//!   = {"6529 AI", "1", registryDomain("6529-ai")}
//! ```
//!
//! Each type carries `bytes32 networkId` right after `provider`, in the
//! typed data and not in the CE: whoever checks a signature fills in the
//! NETWORK_ID of the network the key serves on. The key signs the 32-byte
//! digest with Ed25519, checked under ZIP-215.
//!
//! A CE is the fields other than `networkId`, in order, each big-endian and
//! fixed-width: 435 bytes for a receipt and 90 for a leaf.

use ai_keys::abi::Abi;
use ai_keys::eip712::{digest, hash_struct, type_hash, word_uint, Domain};
use ai_keys::network::registry_domain;
use ai_keys::serving::ServingKey;
use ai_keys::{keccak256, B32};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// The domain's name and version, and the network family its salt names.
pub const DOMAIN_NAME: &str = "6529 AI";
pub const DOMAIN_VERSION: &str = "1";
pub const DOMAIN_FAMILY: &str = "6529-ai";

/// `encodeType(AiReceipt)`.
pub const RECEIPT_TYPE: &str = "AiReceipt(uint16 v,bytes32 provider,bytes32 networkId,uint16 keyIndex,uint32 hour,uint32 index,bytes32 channelId,bytes32 requestId,bytes32 prevReceipt,bytes32 modelId,uint8 class,bytes32 engineBuild,uint8 decodeMode,uint32 temperatureMilli,uint64 seed,bytes32 samplerHash,bytes32 requestCommit,bytes32 inputCommit,bytes32 outputCommit,uint32 nIn,uint32 nOut,uint128 priceInPerM,uint128 priceOutPerM,uint128 charge,uint128 cumulative,uint64 startedAt,uint32 ttftMs,uint32 durationMs,uint8 finish)";
/// `encodeType(AiHourLeaf)`.
pub const LEAF_TYPE: &str =
    "AiHourLeaf(bytes32 provider,bytes32 networkId,uint16 keyIndex,uint32 hour,uint32 count,bytes32 receiptsRoot,uint128 gross)";

/// A receipt's CE, and a leaf's.
pub const RECEIPT_CE_BYTES: usize = 435;
pub const LEAF_CE_BYTES: usize = 90;
/// The receipts one key signs in one hour, at most: part B's
/// `maxHourReceipts`.
pub const MAX_HOUR_RECEIPTS: u32 = 1 << 20;
/// One hour, in milliseconds.
pub const HOUR_MS: u64 = 3_600_000;

/// The hour that holds `ms`, Unix milliseconds.
pub fn hour_of(ms: u64) -> u32 {
    u32::try_from(ms / HOUR_MS).unwrap_or(u32::MAX)
}

/// 6529 AI's `domainSeparator`.
pub fn domain_separator() -> B32 {
    static SEP: OnceLock<B32> = OnceLock::new();
    *SEP.get_or_init(|| {
        Domain {
            name: Some(DOMAIN_NAME.into()),
            version: Some(DOMAIN_VERSION.into()),
            chain_id: None,
            verifying_contract: None,
            salt: Some(registry_domain(DOMAIN_FAMILY)),
        }
        .separator()
    })
}

/// A receipt's `class`.
pub const CLASS_FLOAT: u8 = 1;
pub const CLASS_PROVED: u8 = 2;
pub const CLASS_UPSTREAM: u8 = 3;

/// The class a provider document names, as a receipt numbers it: `float`
/// 1 and `upstream` 3. Anything else counts as float, the class of every
/// local engine.
pub fn class_number(class: &str) -> u8 {
    match class {
        "upstream" => CLASS_UPSTREAM,
        "proved" => CLASS_PROVED,
        _ => CLASS_FLOAT,
    }
}

/// A receipt's `finish`: 1 stop, 2 length, 3 cancel, 4 refused, 5 error,
/// 6 payment, from the finish reason an engine gives. A tool call ends the
/// reply as a stop does.
pub fn finish_number(reason: &str) -> u8 {
    match reason {
        "length" => 2,
        "cancel" | "cancelled" => 3,
        "content_filter" | "refused" => 4,
        "error" => 5,
        "payment" => 6,
        _ => 1,
    }
}

/// `H(tag, words...)`, every word 32 bytes.
fn h(tag: &str, words: &[&B32]) -> B32 {
    let mut a = Abi::tagged(tag);
    for w in words {
        a = a.bytes32(w);
    }
    a.hash()
}

fn uint_word(v: u64) -> B32 {
    word_uint(u128::from(v))
}

/// `requestCommit = H("6529.AI.RequestCommit.v1", saltIn, keccak256(request))`,
/// with `request` the request's RFC 8785 canonical JSON, without `x6529`.
pub fn request_commit(salt_in: &B32, canonical_request: &[u8]) -> B32 {
    h("6529.AI.RequestCommit.v1", &[salt_in, &keccak256(canonical_request)])
}

/// `inputCommit` over bytes: `H("6529.AI.InputCommit.v1", saltIn, nIn,
/// keccak256(input))`. Specification.md's 5.2 gives this form to the
/// upstream class, whose engines show no token IDs. The engines on the
/// network today stream text and no token IDs either, so every receipt the
/// network signs uses it, with `input` the request's canonical JSON.
pub fn input_commit(salt_in: &B32, n_in: u32, input: &[u8]) -> B32 {
    h("6529.AI.InputCommit.v1", &[salt_in, &uint_word(u64::from(n_in)), &keccak256(input)])
}

/// `outputCommit` over bytes, as [`input_commit`]: `H("6529.AI.OutputCommit.v1",
/// saltOut, nOut, keccak256(output))`.
pub fn output_commit(salt_out: &B32, n_out: u32, output: &[u8]) -> B32 {
    output_commit_hashed(salt_out, n_out, &keccak256(output))
}

/// [`output_commit`] from `keccak256(output)`, for a whole reply of up to
/// 64 MiB that the network hashes once.
pub fn output_commit_hashed(salt_out: &B32, n_out: u32, output_hash: &B32) -> B32 {
    h("6529.AI.OutputCommit.v1", &[salt_out, &uint_word(u64::from(n_out)), output_hash])
}

/// Token IDs as 32-bit big-endian words, which the token forms of 5.2
/// hash: `keccak256(tokens as 32-bit big-endian words)`.
pub fn token_words(tokens: &[u32]) -> Vec<u8> {
    tokens.iter().flat_map(|t| t.to_be_bytes()).collect()
}

/// `saltIn` (`which` 0) and `saltOut` (1) of specification.md's 5.2:
/// `H("6529.AI.Salt.v1", channelSecret, requestId, which)`.
pub fn salt(channel_secret: &B32, request_id: &B32, which: u64) -> B32 {
    h("6529.AI.Salt.v1", &[channel_secret, request_id, &uint_word(which)])
}

/// The receipt, field for field as part B's `AiReceipt` v1 lists them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiReceipt {
    pub v: u16,
    /// The provider's account, as an address word: 12 zero bytes, then the
    /// address.
    pub provider: B32,
    pub key_index: u16,
    pub hour: u32,
    pub index: u32,
    pub channel_id: B32,
    pub request_id: B32,
    pub prev_receipt: B32,
    pub model_id: B32,
    pub class: u8,
    pub engine_build: B32,
    pub decode_mode: u8,
    pub temperature_milli: u32,
    pub seed: u64,
    pub sampler_hash: B32,
    pub request_commit: B32,
    pub input_commit: B32,
    pub output_commit: B32,
    pub n_in: u32,
    pub n_out: u32,
    pub price_in_per_m: u128,
    pub price_out_per_m: u128,
    pub charge: u128,
    pub cumulative: u128,
    pub started_at: u64,
    pub ttft_ms: u32,
    pub duration_ms: u32,
    pub finish: u8,
}

/// Reads fixed-width big-endian fields off a CE.
struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0u8; N];
        out.copy_from_slice(&self.b[self.at..self.at + N]);
        self.at += N;
        out
    }
    fn u8(&mut self) -> u8 {
        self.take::<1>()[0]
    }
    fn u16(&mut self) -> u16 {
        u16::from_be_bytes(self.take())
    }
    fn u32(&mut self) -> u32 {
        u32::from_be_bytes(self.take())
    }
    fn u64(&mut self) -> u64 {
        u64::from_be_bytes(self.take())
    }
    fn u128(&mut self) -> u128 {
        u128::from_be_bytes(self.take())
    }
    fn b32(&mut self) -> B32 {
        self.take()
    }
}

impl AiReceipt {
    /// The CE: 435 bytes.
    pub fn ce(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(RECEIPT_CE_BYTES);
        b.extend_from_slice(&self.v.to_be_bytes());
        b.extend_from_slice(&self.provider);
        b.extend_from_slice(&self.key_index.to_be_bytes());
        b.extend_from_slice(&self.hour.to_be_bytes());
        b.extend_from_slice(&self.index.to_be_bytes());
        b.extend_from_slice(&self.channel_id);
        b.extend_from_slice(&self.request_id);
        b.extend_from_slice(&self.prev_receipt);
        b.extend_from_slice(&self.model_id);
        b.push(self.class);
        b.extend_from_slice(&self.engine_build);
        b.push(self.decode_mode);
        b.extend_from_slice(&self.temperature_milli.to_be_bytes());
        b.extend_from_slice(&self.seed.to_be_bytes());
        b.extend_from_slice(&self.sampler_hash);
        b.extend_from_slice(&self.request_commit);
        b.extend_from_slice(&self.input_commit);
        b.extend_from_slice(&self.output_commit);
        b.extend_from_slice(&self.n_in.to_be_bytes());
        b.extend_from_slice(&self.n_out.to_be_bytes());
        b.extend_from_slice(&self.price_in_per_m.to_be_bytes());
        b.extend_from_slice(&self.price_out_per_m.to_be_bytes());
        b.extend_from_slice(&self.charge.to_be_bytes());
        b.extend_from_slice(&self.cumulative.to_be_bytes());
        b.extend_from_slice(&self.started_at.to_be_bytes());
        b.extend_from_slice(&self.ttft_ms.to_be_bytes());
        b.extend_from_slice(&self.duration_ms.to_be_bytes());
        b.push(self.finish);
        debug_assert_eq!(b.len(), RECEIPT_CE_BYTES);
        b
    }

    /// The receipt a CE encodes.
    ///
    /// # Errors
    ///
    /// When the CE is not 435 bytes.
    pub fn from_ce(b: &[u8]) -> Result<AiReceipt, String> {
        if b.len() != RECEIPT_CE_BYTES {
            return Err(format!("a receipt's CE is {RECEIPT_CE_BYTES} bytes, not {}", b.len()));
        }
        let mut r = Reader { b, at: 0 };
        Ok(AiReceipt {
            v: r.u16(),
            provider: r.b32(),
            key_index: r.u16(),
            hour: r.u32(),
            index: r.u32(),
            channel_id: r.b32(),
            request_id: r.b32(),
            prev_receipt: r.b32(),
            model_id: r.b32(),
            class: r.u8(),
            engine_build: r.b32(),
            decode_mode: r.u8(),
            temperature_milli: r.u32(),
            seed: r.u64(),
            sampler_hash: r.b32(),
            request_commit: r.b32(),
            input_commit: r.b32(),
            output_commit: r.b32(),
            n_in: r.u32(),
            n_out: r.u32(),
            price_in_per_m: r.u128(),
            price_out_per_m: r.u128(),
            charge: r.u128(),
            cumulative: r.u128(),
            started_at: r.u64(),
            ttft_ms: r.u32(),
            duration_ms: r.u32(),
            finish: r.u8(),
        })
    }

    /// `receiptDigest`, with `network_id` as `networkId`.
    pub fn digest(&self, network_id: &B32) -> B32 {
        static TH: OnceLock<B32> = OnceLock::new();
        let th = TH.get_or_init(|| type_hash(RECEIPT_TYPE));
        let u = |v: u64| uint_word(v);
        let words = [
            u(u64::from(self.v)),
            self.provider,
            *network_id,
            u(u64::from(self.key_index)),
            u(u64::from(self.hour)),
            u(u64::from(self.index)),
            self.channel_id,
            self.request_id,
            self.prev_receipt,
            self.model_id,
            u(u64::from(self.class)),
            self.engine_build,
            u(u64::from(self.decode_mode)),
            u(u64::from(self.temperature_milli)),
            u(self.seed),
            self.sampler_hash,
            self.request_commit,
            self.input_commit,
            self.output_commit,
            u(u64::from(self.n_in)),
            u(u64::from(self.n_out)),
            word_uint(self.price_in_per_m),
            word_uint(self.price_out_per_m),
            word_uint(self.charge),
            word_uint(self.cumulative),
            u(self.started_at),
            u(u64::from(self.ttft_ms)),
            u(u64::from(self.duration_ms)),
            u(u64::from(self.finish)),
        ];
        digest(&domain_separator(), &hash_struct(th, &words))
    }
}

/// The hourly leaf, as part B's `AiHourLeaf` lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiHourLeaf {
    pub provider: B32,
    pub key_index: u16,
    pub hour: u32,
    pub count: u32,
    pub receipts_root: B32,
    pub gross: u128,
}

impl AiHourLeaf {
    /// The CE: 90 bytes.
    pub fn ce(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(LEAF_CE_BYTES);
        b.extend_from_slice(&self.provider);
        b.extend_from_slice(&self.key_index.to_be_bytes());
        b.extend_from_slice(&self.hour.to_be_bytes());
        b.extend_from_slice(&self.count.to_be_bytes());
        b.extend_from_slice(&self.receipts_root);
        b.extend_from_slice(&self.gross.to_be_bytes());
        b
    }

    /// The leaf a CE encodes.
    ///
    /// # Errors
    ///
    /// When the CE is not 90 bytes.
    pub fn from_ce(b: &[u8]) -> Result<AiHourLeaf, String> {
        if b.len() != LEAF_CE_BYTES {
            return Err(format!("an hourly leaf's CE is {LEAF_CE_BYTES} bytes, not {}", b.len()));
        }
        let mut r = Reader { b, at: 0 };
        Ok(AiHourLeaf {
            provider: r.b32(),
            key_index: r.u16(),
            hour: r.u32(),
            count: r.u32(),
            receipts_root: r.b32(),
            gross: r.u128(),
        })
    }

    /// `leafDigest`, with `network_id` as `networkId`.
    pub fn digest(&self, network_id: &B32) -> B32 {
        static TH: OnceLock<B32> = OnceLock::new();
        let th = TH.get_or_init(|| type_hash(LEAF_TYPE));
        let words = [
            self.provider,
            *network_id,
            uint_word(u64::from(self.key_index)),
            uint_word(u64::from(self.hour)),
            uint_word(u64::from(self.count)),
            self.receipts_root,
            word_uint(self.gross),
        ];
        digest(&domain_separator(), &hash_struct(th, &words))
    }
}

/// An object as its CE and a serving key's signature, both `0x` hex: how
/// receipts and leaves go on the wire and into files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wire {
    pub ce: String,
    pub sig: String,
}

/// A signed receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedReceipt {
    pub receipt: AiReceipt,
    pub sig: [u8; 64],
}

/// A signed hourly leaf.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedLeaf {
    pub leaf: AiHourLeaf,
    pub sig: [u8; 64],
}

fn parse_wire(w: &Wire) -> Result<(Vec<u8>, [u8; 64]), String> {
    let ce = ai_keys::hex::decode(&w.ce).map_err(|e| format!("the CE: {e}"))?;
    let sig = ai_keys::hex::decode_fixed::<64>(&w.sig).map_err(|e| format!("the signature: {e}"))?;
    Ok((ce, sig))
}

impl SignedReceipt {
    /// `key` signs `receipt` for the network `network_id`.
    pub fn sign(receipt: AiReceipt, key: &ServingKey, network_id: &B32) -> SignedReceipt {
        let sig = key.sign(&receipt.digest(network_id));
        SignedReceipt { receipt, sig }
    }

    /// Whether `key` signed it for the network `network_id`, under ZIP-215.
    pub fn verify(&self, key: &[u8; 32], network_id: &B32) -> bool {
        ai_keys::serving::verify(key, &self.receipt.digest(network_id), &self.sig)
    }

    pub fn wire(&self) -> Wire {
        Wire { ce: ai_keys::hex::encode0x(&self.receipt.ce()), sig: ai_keys::hex::encode0x(&self.sig) }
    }

    /// # Errors
    ///
    /// When the hex, the CE's length or the signature's is wrong.
    pub fn from_wire(w: &Wire) -> Result<SignedReceipt, String> {
        let (ce, sig) = parse_wire(w)?;
        Ok(SignedReceipt { receipt: AiReceipt::from_ce(&ce)?, sig })
    }
}

impl SignedLeaf {
    /// `key` signs `leaf` for the network `network_id`.
    pub fn sign(leaf: AiHourLeaf, key: &ServingKey, network_id: &B32) -> SignedLeaf {
        let sig = key.sign(&leaf.digest(network_id));
        SignedLeaf { leaf, sig }
    }

    /// Whether `key` signed it for the network `network_id`, under ZIP-215.
    pub fn verify(&self, key: &[u8; 32], network_id: &B32) -> bool {
        ai_keys::serving::verify(key, &self.leaf.digest(network_id), &self.sig)
    }

    pub fn wire(&self) -> Wire {
        Wire { ce: ai_keys::hex::encode0x(&self.leaf.ce()), sig: ai_keys::hex::encode0x(&self.sig) }
    }

    /// # Errors
    ///
    /// When the hex, the CE's length or the signature's is wrong.
    pub fn from_wire(w: &Wire) -> Result<SignedLeaf, String> {
        let (ce, sig) = parse_wire(w)?;
        Ok(SignedLeaf { leaf: AiHourLeaf::from_ce(&ce)?, sig })
    }
}

/// An account's address as the word `provider` holds: 12 zero bytes, then
/// the 20 bytes.
pub fn address_word(a: &ai_keys::Address) -> B32 {
    let mut w = [0u8; 32];
    w[12..].copy_from_slice(&a.0);
    w
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_keys::eip712::encode_type;
    use ai_keys::eip712::StructType;

    #[test]
    fn the_type_strings_are_encode_types() {
        // Each type string is what EIP-712's encodeType gives for its fields.
        let fields = |s: &'static str| -> Vec<(&'static str, &'static str)> {
            let inner = &s[s.find('(').unwrap() + 1..s.len() - 1];
            inner
                .split(',')
                .map(|f| {
                    let (t, n) = f.split_once(' ').unwrap();
                    (t, n)
                })
                .collect()
        };
        let r = fields(RECEIPT_TYPE).leak();
        assert_eq!(encode_type("AiReceipt", &[StructType { name: "AiReceipt", members: r }]), RECEIPT_TYPE);
        let l = fields(LEAF_TYPE).leak();
        assert_eq!(encode_type("AiHourLeaf", &[StructType { name: "AiHourLeaf", members: l }]), LEAF_TYPE);
        assert_eq!(r.len(), 29, "28 CE fields and networkId");
        assert_eq!(l.len(), 7);
    }

    #[test]
    fn a_ce_round_trips() {
        let r = AiReceipt {
            v: 1,
            provider: [1; 32],
            key_index: 2,
            hour: 3,
            index: 4,
            price_in_per_m: u128::MAX,
            charge: 7,
            finish: 6,
            seed: u64::MAX,
            ..AiReceipt::default()
        };
        let ce = r.ce();
        assert_eq!(ce.len(), RECEIPT_CE_BYTES);
        assert_eq!(AiReceipt::from_ce(&ce).unwrap(), r);
        assert!(AiReceipt::from_ce(&ce[1..]).is_err());
        let l = AiHourLeaf { provider: [9; 32], key_index: 1, hour: 2, count: 3, receipts_root: [4; 32], gross: 5 };
        assert_eq!(AiHourLeaf::from_ce(&l.ce()).unwrap(), l);
        assert_eq!(l.ce().len(), LEAF_CE_BYTES);
    }

    #[test]
    fn a_signature_counts_on_its_network_only() {
        let key = ServingKey::from_secret([7; 32]);
        let r = AiReceipt { v: 1, hour: 10, ..AiReceipt::default() };
        let s = SignedReceipt::sign(r, &key, &[1; 32]);
        assert!(s.verify(&key.public(), &[1; 32]));
        assert!(!s.verify(&key.public(), &[2; 32]), "another network");
        assert!(!s.verify(&ServingKey::from_secret([8; 32]).public(), &[1; 32]), "another key");
        let back = SignedReceipt::from_wire(&s.wire()).unwrap();
        assert_eq!(back, s);
        let mut changed = s.clone();
        changed.receipt.charge = 1;
        assert!(!changed.verify(&key.public(), &[1; 32]), "a changed field");
    }

    #[test]
    fn finish_and_class_numbers() {
        assert_eq!(finish_number("stop"), 1);
        assert_eq!(finish_number("tool_calls"), 1);
        assert_eq!(finish_number("length"), 2);
        assert_eq!(finish_number("payment"), 6);
        assert_eq!(class_number("float"), CLASS_FLOAT);
        assert_eq!(class_number("upstream"), CLASS_UPSTREAM);
        assert_eq!(hour_of(HOUR_MS * 5 + 1), 5);
    }
}
