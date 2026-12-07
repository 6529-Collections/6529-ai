//! What the three protocols send: the inference stream's frames (the
//! specification's section 4.3), the quote, the docs exchange, the
//! provider's receipt and the requester's proof of its account.
//!
//! The inference stream, on `/6529/ai/1/infer`, one stream per request:
//!
//! | Frame | From | Holds |
//! | --- | --- | --- |
//! | `open` | Requester | The request ID, the model's ID, the request as JSON, the two salts, and the requester's proof when it gives one |
//! | `accepted` | Provider | How many requests run before it, and the serving key that serves it |
//! | `refused` | Provider | A code and a reason |
//! | `tokens` | Provider | The index of the first token, how many, the text, the reasoning text and tool-call deltas, every 50 ms or 16 tokens |
//! | `reply` | Provider | A whole reply's HTTP status, content type and size, in place of `tokens` |
//! | `data` | Either | A piece of a whole reply, or of a transcription's audio file, in base64 |
//! | `final` | Provider | Usage, the finish reason, and the receipt signed by the serving key |
//! | `cancel` | Either | A reason |
//!
//! [`crate::call`] says which route sends which.
//!
//! On `/6529/ai/2/infer` the same frames run, `open` carries version 2 and
//! may carry an opening voucher, and three more frames run:
//!
//! | Frame | From | Holds |
//! | --- | --- | --- |
//! | `voucher` | Requester | A voucher raising the tab's total, while the reply streams |
//! | `receipt` | Provider | Right after `final`: the chain's typed receipt, `AiReceipt`, signed by the serving key |
//! | `ack` | Requester | A voucher whose `lastReceipt` names the typed receipt it took |
//!
//! On `/6529/ai/3/infer` the same frames run as on `/6529/ai/2/infer`,
//! `open` carries version 3 and may name the ML-DSA key the requester holds
//! for the provider's serving key, and `receipt` carries the serving key's
//! ML-DSA-65 signature beside the Ed25519 one ([`ai_receipts::pq`]), with
//! the key's binding unless `open` named that key.
//!
//! [`crate::tabs`] says what a voucher holds. Offers carry no price, so
//! every voucher authorizes 0 and every receipt charges 0: no money moves,
//! and nothing redeems a voucher.

use ai_keys::abi::Abi;
use ai_keys::serving::ServingKey;
use ai_keys::{keccak256, Address, B32};
use libp2p::PeerId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::call::Route;
use crate::doc::{Offer, ProviderDoc};
use crate::grant::{GrantProof, VerifiedGrant};
use crate::network::NetworkId;
use crate::signed::{canonical, hex32, parse32, Signed, SignedKind};

/// The protocols' version.
pub const VERSION: u32 = 1;
/// The version an `open` on `/6529/ai/2/infer` carries.
pub const VERSION_2: u32 = 2;
/// The version an `open` on `/6529/ai/3/infer` carries.
pub const VERSION_3: u32 = 3;

/// The largest `open` frame: a 1 MiB request and room for the rest.
pub const MAX_OPEN_BYTES: usize = (1 << 20) + (32 << 10);
/// The largest request inside `open`, as JSON.
pub const MAX_REQUEST_BYTES: usize = 1 << 20;
/// The largest frame a provider sends.
pub const MAX_PROVIDER_FRAME: usize = 256 << 10;
/// The largest quote request or answer.
pub const MAX_QUOTE_BYTES: usize = 64 << 10;
/// The largest docs answer: room for a document of 16 KiB and the 64
/// offers of 2 KiB each that it can list.
pub const MAX_DOCS_ANSWER: usize = 256 << 10;

/// Why a provider refuses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RefuseCode {
    /// Its allowlist or denylist, or an account proof that doesn't check.
    Policy,
    /// It runs as many requests as it takes, or the requester passed its
    /// rate.
    Capacity,
    /// The request is too large.
    Context,
    /// It doesn't serve that model now.
    Model,
    /// It doesn't make that offer on the network now: VMs, hosting, IPFS
    /// or internet access.
    Offer,
    /// The opening voucher doesn't check. Sent on `/6529/ai/2/infer` only.
    Payment,
}

impl RefuseCode {
    pub fn as_str(self) -> &'static str {
        match self {
            RefuseCode::Policy => "policy",
            RefuseCode::Capacity => "capacity",
            RefuseCode::Context => "context",
            RefuseCode::Model => "model",
            RefuseCode::Offer => "offer",
            RefuseCode::Payment => "payment",
        }
    }
}

/// Token counts, as OpenAI's `usage` gives them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

/// A requester's proof that it serves for an account: a serving key the
/// account's authorization lists signs the request's ID with both peers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequesterProof {
    pub grant: GrantProof,
    /// The signing serving key, `0x` hex.
    pub key: String,
    /// Its signature, `0x` hex, over [`requester_digest`].
    pub sig: String,
}

/// `H("6529.AI.Requester.v1", NETWORK_ID, id, keccak256(provider peer ID),
/// keccak256(requester peer ID))`: bound to one request and both peers, so
/// a provider can't replay it to another provider, and nobody else can
/// send it.
pub fn requester_digest(net: &NetworkId, id: &B32, provider: &PeerId, requester: &PeerId) -> B32 {
    Abi::tagged("6529.AI.Requester.v1")
        .bytes32(net.id())
        .bytes32(id)
        .bytes32(&keccak256(&provider.to_bytes()))
        .bytes32(&keccak256(&requester.to_bytes()))
        .hash()
}

impl RequesterProof {
    /// A proof by `key`, which `grant` lists.
    pub fn sign(
        net: &NetworkId,
        key: &ServingKey,
        grant: &GrantProof,
        id: &B32,
        provider: &PeerId,
        requester: &PeerId,
    ) -> RequesterProof {
        let sig = key.sign(&requester_digest(net, id, provider, requester));
        RequesterProof { grant: grant.clone(), key: hex32(&key.public()), sig: ai_keys::hex::encode0x(&sig) }
    }

    /// The account's authorization and the key that signed, once the proof
    /// checks for this request between these peers. The proof carries the
    /// authorization it was made under, so a provider still checks the key
    /// against the latest authorization it knows for the account
    /// ([`crate::book::Book::check_proof`]).
    ///
    /// # Errors
    ///
    /// The fault, in words.
    pub fn verify(&self, net: &NetworkId, id: &B32, provider: &PeerId, requester: &PeerId) -> Result<Proved, String> {
        let grant = self.grant.verify(net)?;
        let key = parse32(&self.key).map_err(|e| format!("the requester's key: {e}"))?;
        if !grant.lists(&key) {
            return Err("the requester's authorization doesn't list its key".into());
        }
        let sig = ai_keys::hex::decode_fixed::<64>(&self.sig).map_err(|e| format!("the requester's signature: {e}"))?;
        if !ai_keys::serving::verify(&key, &requester_digest(net, id, provider, requester), &sig) {
            return Err("the requester's signature doesn't check".into());
        }
        Ok(Proved { grant, key })
    }
}

/// A requester's proof that checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proved {
    /// The authorization it was made under.
    pub grant: VerifiedGrant,
    /// The serving key that signed it, which the authorization lists.
    pub key: [u8; 32],
}

impl Proved {
    pub fn account(&self) -> Address {
        self.grant.account
    }
}

/// The request a requester opens a stream with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Open {
    pub version: u32,
    /// 32 random bytes, `0x` hex.
    pub request_id: String,
    /// The model's ID, `0x` hex.
    pub model_id: String,
    /// The route, `chat/completions` when left out.
    #[serde(default)]
    pub route: Route,
    /// The OpenAI request, with the provider's own name for the model in
    /// `model`. A transcription's names its audio file in `file`.
    pub request: Value,
    /// 32 random bytes each, `0x` hex: the receipt commits to the request
    /// and the reply with them.
    pub salt_in: String,
    pub salt_out: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requester: Option<RequesterProof>,
    /// The opening voucher, on `/6529/ai/2/infer` only. Left out of the
    /// JSON when there is none, so an `open` on `/6529/ai/1/infer` is the
    /// one 0.1.0-rc.9.1 takes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voucher: Option<VoucherWire>,
    /// On `/6529/ai/3/infer`: the ID, `0x` hex, of the ML-DSA key this
    /// requester holds for the provider's serving key
    /// ([`ai_receipts::pq::key_id`]). When it is the provider's, the
    /// `receipt` frame leaves the key's binding out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pq_key: Option<String>,
}

/// A voucher as the inference stream carries it: part A's `AiVoucher`
/// without the fields each verifier fills in (`provider`, from its own
/// account, `networkId` and `issuedAtSeconds`), the pay key that signed
/// it, and the signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoucherWire {
    /// The channel, or the tab that stands in for one, `0x` hex.
    pub channel_id: String,
    /// Decimal strings: amounts are 128 bits wide.
    pub cumulative: String,
    pub increase: String,
    pub seq: u64,
    /// The digest of the newest typed receipt the payer took, or zero,
    /// `0x` hex.
    pub last_receipt: String,
    /// Unix milliseconds.
    pub issued_at: u64,
    /// 1 secp256k1, its key an address word; 2 Ed25519.
    pub key_type: u8,
    pub key: String,
    /// 65 bytes for type 1, 64 for type 2, `0x` hex.
    pub sig: String,
}

/// A frame on the inference stream.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "frame", rename_all = "camelCase", deny_unknown_fields)]
pub enum Frame {
    Open(Box<Open>),
    Accepted {
        /// Requests the provider runs now, before this one.
        queue: u32,
        /// The serving key that serves the request and signs its receipt.
        key: String,
    },
    Refused {
        code: RefuseCode,
        reason: String,
    },
    Tokens {
        /// The index, in the reply, of this frame's first token.
        from: u64,
        /// How many tokens the frame carries. The engines' OpenAI streams
        /// carry text, not token IDs, so the frame has no IDs.
        count: u32,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        reasoning: String,
        /// Tool-call deltas, each as the engine streamed it in
        /// `delta.tool_calls`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tools: Vec<Value>,
    },
    /// A whole reply follows in `data` frames: the engine's HTTP status, its
    /// content type, and the reply's size in bytes.
    #[serde(rename_all = "camelCase")]
    Reply {
        status: u16,
        content_type: String,
        bytes: u64,
    },
    /// Bytes from `from` on, in base64: a piece of a whole reply, or of a
    /// transcription's upload.
    Data {
        from: u64,
        data: String,
    },
    Final {
        usage: Usage,
        finish: String,
        receipt: Box<Signed<Receipt>>,
    },
    Cancel {
        reason: String,
    },
    /// On `/6529/ai/2/infer`: a voucher while the reply streams.
    Voucher {
        voucher: VoucherWire,
    },
    /// On `/6529/ai/2/infer`, right after `final`: the typed receipt, its
    /// CE and the serving key's signature. On `/6529/ai/3/infer` also the
    /// serving key's ML-DSA signature, left out of the JSON on the others.
    #[serde(rename = "receipt")]
    Typed {
        receipt: ai_receipts::typed::Wire,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pq: Option<ai_receipts::pq::PqWire>,
    },
    /// On `/6529/ai/2/infer`: the voucher that names the typed receipt.
    Ack {
        voucher: VoucherWire,
    },
    /// On `/6529/ai/2/infer`, after the `ack` of a request paid on a chain
    /// channel: the provider's wallet's signature over a close, which the
    /// requester's wallet can send to close the channel.
    Close {
        close: CloseWire,
    },
}

/// An `AiChannelClose` the provider's wallet signed, as the stream carries
/// it. `provider` is the channel's, and the network the verifier's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloseWire {
    /// `0x` hex.
    pub channel_id: String,
    /// A decimal string.
    pub final_paid: String,
    /// Unix milliseconds.
    pub valid_until: u64,
    /// 65 bytes, `0x` hex.
    pub sig: String,
}

/// What the provider signs at the end of a request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Receipt {
    pub request_id: String,
    pub model_id: String,
    pub route: Route,
    /// The provider's account and peer.
    pub account: String,
    pub peer: String,
    /// [`input_commit`] of the request it received.
    pub input: String,
    /// [`crate::call::reply_commit`] of the streamed reply it sent, or
    /// [`crate::call::body_commit`] of the whole reply.
    pub output: String,
    pub usage: Usage,
    pub finish: String,
    /// Unix milliseconds when it accepted the request and when it ended.
    pub started: u64,
    pub ended: u64,
}

impl SignedKind for Receipt {
    const TAG: &'static str = "6529.AI.Receipt.v1";
}

/// `keccak256(saltIn || JCS(request))`.
pub fn input_commit(salt: &B32, request: &Value) -> B32 {
    let mut b = salt.to_vec();
    b.extend_from_slice(&canonical(request).unwrap_or_else(|_| request.to_string().into_bytes()));
    keccak256(&b)
}

/// `keccak256(saltOut || text || 0x00 || reasoning)`: the reply's text
/// and reasoning text as the provider sent them.
pub fn output_commit(salt: &B32, text: &str, reasoning: &str) -> B32 {
    let mut b = salt.to_vec();
    b.extend_from_slice(text.as_bytes());
    b.push(0);
    b.extend_from_slice(reasoning.as_bytes());
    keccak256(&b)
}

/// A quote request, on `/6529/ai/1/quote`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuoteRequest {
    pub version: u32,
    /// 32 random bytes, `0x` hex, which the requester's proof signs.
    pub nonce: String,
    /// The model's ID, or none for every model the provider offers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requester: Option<RequesterProof>,
}

/// A provider's answer to a quote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "camelCase", deny_unknown_fields)]
pub enum QuoteAnswer {
    Offers {
        offers: Vec<Signed<Offer>>,
        /// Requests it runs now, and the most it runs at once.
        running: u32,
        max_concurrent: u32,
    },
    Refused {
        code: RefuseCode,
        reason: String,
    },
}

/// A docs request, on `/6529/ai/1/docs`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsRequest {
    pub version: u32,
}

/// A provider's own document and standing offers: None and no offers from
/// a computer that serves nothing now. Never another computer's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsAnswer {
    pub doc: Option<Signed<ProviderDoc>>,
    pub offers: Vec<Signed<Offer>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grant::sign_for_tests;
    use libp2p::identity::Keypair;

    #[test]
    fn a_requester_proof_holds_for_its_request_and_peers_only() {
        let net = NetworkId::new("t").unwrap();
        let key = ServingKey::from_secret([5; 32]);
        let grant = sign_for_tests(&[0x42; 32], &net, 1, &[key.public()]).unwrap();
        let (p, r) =
            (Keypair::generate_ed25519().public().to_peer_id(), Keypair::generate_ed25519().public().to_peer_id());
        let id = [3u8; 32];
        let proof = RequesterProof::sign(&net, &key, &grant, &id, &p, &r);
        let proved = proof.verify(&net, &id, &p, &r).unwrap();
        assert_eq!((proved.account().to_string(), proved.key), (grant.account.clone(), key.public()));
        assert!(proof.verify(&net, &[4; 32], &p, &r).is_err(), "another request");
        assert!(proof.verify(&net, &id, &r, &p).is_err(), "other peers");
        let unlisted = sign_for_tests(&[0x42; 32], &net, 1, &[ServingKey::from_secret([6; 32]).public()]).unwrap();
        let mut stolen = proof.clone();
        stolen.grant = unlisted;
        assert!(stolen.verify(&net, &id, &p, &r).is_err(), "an authorization that doesn't list the key");
        // Signed for another network, with the key's signature made for
        // this one: the authorization doesn't count here.
        let elsewhere = sign_for_tests(&[0x42; 32], &NetworkId::new("u").unwrap(), 1, &[key.public()]).unwrap();
        let mut moved = proof.clone();
        moved.grant = elsewhere;
        assert!(moved.verify(&net, &id, &p, &r).unwrap_err().contains("is for the network"), "another network");
    }

    #[test]
    fn frames_have_their_names() {
        let f = Frame::Tokens { from: 3, count: 2, text: "hi".into(), reasoning: String::new(), tools: vec![] };
        let t = serde_json::to_string(&f).unwrap();
        assert_eq!(t, r#"{"frame":"tokens","from":3,"count":2,"text":"hi"}"#);
        let back: Frame = serde_json::from_str(&t).unwrap();
        assert_eq!(back, f);
        let r: Frame = serde_json::from_str(r#"{"frame":"refused","code":"policy","reason":"no"}"#).unwrap();
        assert_eq!(r, Frame::Refused { code: RefuseCode::Policy, reason: "no".into() });
        assert_ne!(output_commit(&[0; 32], "ab", ""), output_commit(&[0; 32], "a", "b"));
        let r: Frame =
            serde_json::from_str(r#"{"frame":"reply","status":200,"contentType":"application/json","bytes":3}"#)
                .unwrap();
        assert_eq!(r, Frame::Reply { status: 200, content_type: "application/json".into(), bytes: 3 });
        let o: Open = serde_json::from_str(
            r#"{"version":1,"requestId":"0x","modelId":"0x","request":{},"saltIn":"0x","saltOut":"0x"}"#,
        )
        .unwrap();
        assert_eq!(o.route, Route::Chat, "an open frame without a route is a chat request");
    }
}
