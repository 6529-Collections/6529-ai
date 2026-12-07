//! The serving key's ML-DSA-65 key (FIPS 204), and its signature on a
//! receipt beside the Ed25519 one.
//!
//! Each serving key has one ML-DSA-65 key, made from the serving key's
//! secret ([`PqKey::of`]): the same serving key always gives the same
//! ML-DSA key, and a new serving key gives a new one. The two keys sign one
//! message together, the binding ([`binding_digest`]): the serving key's
//! public key and `keccak256` of the ML-DSA public key. A requester that
//! has checked a binding pins that ML-DSA key to that serving key.
//!
//! On `/6529/ai/3/infer` the provider signs each typed receipt's
//! `receiptDigest` with both keys. The Ed25519 signature is the one the
//! chain's part B reads, and its bytes don't change. The ML-DSA signature
//! travels beside it ([`PqWire`]), with the binding the first time a
//! requester asks for it. Computers on `/6529/ai/2/infer`, which 0.1.0-rc.10
//! speaks, neither send nor expect it.
//!
//! What it gives, and its limits:
//! - Someone who can forge Ed25519 signatures, such as a quantum computer
//!   large enough to run Shor's algorithm, can't make a receipt that
//!   checks under both keys without also breaking ML-DSA-65.
//! - The binding is made with the two keys alone. The account's
//!   authorization of the serving key is a secp256k1 signature, and the
//!   provider document an Ed25519 one, so the chain of trust from an
//!   account to its ML-DSA key is classical. A requester's record of the
//!   bindings it checked is what ties a key to a provider after such a
//!   forger exists.
//! - The chain reads no ML-DSA signature: part B's checks stay Ed25519.
//!
//! ML-DSA comes from aws-lc-rs, AWS-LC's Rust bindings, which rustls in
//! this workspace already builds: pure ML-DSA, with an empty context
//! string, signed with fresh randomness (FIPS 204's hedged variant).

use ai_keys::abi::Abi;
use ai_keys::serving::ServingKey;
use ai_keys::{keccak256, B32};
use aws_lc_rs::signature::{KeyPair, PqdsaKeyPair, UnparsedPublicKey, ML_DSA_65, ML_DSA_65_SIGNING};
use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::typed::AiReceipt;

/// The algorithm, as the wire names it.
pub const ALGORITHM: &str = "ml-dsa-65";
/// An ML-DSA-65 public key's length, in bytes.
pub const PUBLIC_KEY_BYTES: usize = 1952;
/// An ML-DSA-65 signature's length, in bytes.
pub const SIGNATURE_BYTES: usize = 3309;
/// The tag that makes the ML-DSA key's 32-byte seed from the serving key's
/// secret ([`ServingKey::derive`]).
pub const SEED_TAG: &str = "6529.AI.ServingKey.MlDsa65Seed.v1";
/// The tag of [`binding_digest`].
pub const BINDING_TAG: &str = "6529.AI.PqKeyBinding.v1";

/// A serving key's ML-DSA-65 key.
pub struct PqKey {
    pair: PqdsaKeyPair,
    public: Vec<u8>,
}

impl std::fmt::Debug for PqKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PqKey").field("id", &ai_keys::hex::encode0x(&self.id())).finish_non_exhaustive()
    }
}

impl PqKey {
    /// The ML-DSA-65 key of `serving`.
    ///
    /// # Errors
    ///
    /// When AWS-LC can't make the key.
    pub fn of(serving: &ServingKey) -> Result<PqKey, String> {
        PqKey::from_seed(&serving.derive(SEED_TAG))
    }

    /// The ML-DSA-65 key of a 32-byte seed, FIPS 204's ξ.
    ///
    /// # Errors
    ///
    /// When AWS-LC can't make the key.
    pub fn from_seed(seed: &[u8; 32]) -> Result<PqKey, String> {
        let pair = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, seed).map_err(|e| format!("ML-DSA-65 key: {e}"))?;
        let public = pair.public_key().as_ref().to_vec();
        Ok(PqKey { pair, public })
    }

    /// The public key, 1952 bytes.
    pub fn public(&self) -> &[u8] {
        &self.public
    }

    /// [`key_id`] of the public key.
    pub fn id(&self) -> B32 {
        key_id(&self.public)
    }

    /// An ML-DSA-65 signature over `msg`, 3309 bytes.
    ///
    /// # Errors
    ///
    /// When AWS-LC fails to sign.
    pub fn sign(&self, msg: &[u8]) -> Result<Vec<u8>, String> {
        let mut sig = vec![0u8; SIGNATURE_BYTES];
        let n = self.pair.sign(msg, &mut sig).map_err(|e| format!("ML-DSA-65 signature: {e}"))?;
        sig.truncate(n);
        Ok(sig)
    }

    /// This key's binding to `serving`, the key it was made from.
    ///
    /// # Errors
    ///
    /// When AWS-LC fails to sign.
    pub fn binding(&self, serving: &ServingKey) -> Result<Binding, String> {
        let d = binding_digest(&serving.public(), &self.public);
        Ok(Binding { key: self.public.clone(), ed_sig: serving.sign(&d), pq_sig: self.sign(&d)? })
    }

    /// Its signature over the receipt's `receiptDigest` for `network_id`.
    ///
    /// # Errors
    ///
    /// When AWS-LC fails to sign.
    pub fn sign_receipt(&self, receipt: &AiReceipt, network_id: &B32) -> Result<Vec<u8>, String> {
        self.sign(&receipt.digest(network_id))
    }
}

/// A key's ID: `keccak256` of the public key.
pub fn key_id(public: &[u8]) -> B32 {
    keccak256(public)
}

/// Whether `sig` is an ML-DSA-65 signature of `public` over `msg`.
pub fn verify(public: &[u8], msg: &[u8], sig: &[u8]) -> bool {
    public.len() == PUBLIC_KEY_BYTES
        && sig.len() == SIGNATURE_BYTES
        && UnparsedPublicKey::new(&ML_DSA_65, public).verify(msg, sig).is_ok()
}

/// Whether `sig` is the ML-DSA-65 signature of `public` over the receipt's
/// `receiptDigest` for `network_id`.
pub fn verify_receipt(public: &[u8], receipt: &AiReceipt, network_id: &B32, sig: &[u8]) -> bool {
    verify(public, &receipt.digest(network_id), sig)
}

/// `H("6529.AI.PqKeyBinding.v1", bytes32 servingKey, bytes32
/// keccak256(pqPublicKey))`: what both keys sign to bind one to the other.
pub fn binding_digest(serving: &[u8; 32], pq_public: &[u8]) -> B32 {
    Abi::tagged(BINDING_TAG).bytes32(serving).bytes32(&key_id(pq_public)).hash()
}

/// An ML-DSA key bound to a serving key: the ML-DSA public key, and both
/// keys' signatures over [`binding_digest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub key: Vec<u8>,
    pub ed_sig: [u8; 64],
    pub pq_sig: Vec<u8>,
}

impl Binding {
    /// Checks both signatures for the serving key `serving`.
    ///
    /// # Errors
    ///
    /// Says which part doesn't check.
    pub fn check(&self, serving: &[u8; 32]) -> Result<(), String> {
        if self.key.len() != PUBLIC_KEY_BYTES {
            return Err(format!("an ML-DSA-65 key is {PUBLIC_KEY_BYTES} bytes, not {}", self.key.len()));
        }
        let d = binding_digest(serving, &self.key);
        if !ai_keys::serving::verify(serving, &d, &self.ed_sig) {
            return Err("the serving key's signature on its ML-DSA key doesn't check".into());
        }
        if !verify(&self.key, &d, &self.pq_sig) {
            return Err("the ML-DSA key's signature on the serving key doesn't check".into());
        }
        Ok(())
    }

    pub fn id(&self) -> B32 {
        key_id(&self.key)
    }

    pub fn wire(&self) -> BindingWire {
        BindingWire {
            alg: ALGORITHM.into(),
            key: b64(&self.key),
            ed_sig: ai_keys::hex::encode0x(&self.ed_sig),
            pq_sig: b64(&self.pq_sig),
        }
    }

    /// The binding a wire form holds, unchecked.
    ///
    /// # Errors
    ///
    /// When a field doesn't parse, or names another algorithm.
    pub fn from_wire(w: &BindingWire) -> Result<Binding, String> {
        if w.alg != ALGORITHM {
            return Err(format!("the algorithm {:?}, not {ALGORITHM}", w.alg));
        }
        Ok(Binding {
            key: unb64(&w.key, PUBLIC_KEY_BYTES).map_err(|e| format!("the key: {e}"))?,
            ed_sig: ai_keys::hex::decode_fixed::<64>(&w.ed_sig).map_err(|e| format!("the Ed25519 signature: {e}"))?,
            pq_sig: unb64(&w.pq_sig, SIGNATURE_BYTES).map_err(|e| format!("the ML-DSA signature: {e}"))?,
        })
    }
}

/// A binding as the wire and the held-receipts file carry it: the ML-DSA
/// bytes in standard base64, the Ed25519 signature in `0x` hex.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BindingWire {
    /// [`ALGORITHM`].
    pub alg: String,
    pub key: String,
    pub ed_sig: String,
    pub pq_sig: String,
}

/// What the `receipt` frame carries beside the typed receipt on
/// `/6529/ai/3/infer`: the ML-DSA signature over `receiptDigest`, and the
/// binding when the requester's `open` didn't name the key as one it holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PqWire {
    /// [`ALGORITHM`].
    pub alg: String,
    /// Standard base64.
    pub sig: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<BindingWire>,
}

impl PqWire {
    /// The signature's bytes.
    ///
    /// # Errors
    ///
    /// When it doesn't parse, or names another algorithm.
    pub fn sig(&self) -> Result<Vec<u8>, String> {
        if self.alg != ALGORITHM {
            return Err(format!("the algorithm {:?}, not {ALGORITHM}", self.alg));
        }
        unb64(&self.sig, SIGNATURE_BYTES)
    }
}

/// Standard base64, with padding.
pub fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

/// Standard base64 of exactly `len` bytes.
pub(crate) fn unb64(s: &str, len: usize) -> Result<Vec<u8>, String> {
    // A longer text can't hold `len` bytes; refused before decoding.
    if s.len() > len.div_ceil(3) * 4 {
        return Err(format!("longer than {len} bytes in base64"));
    }
    let b = base64::engine::general_purpose::STANDARD.decode(s).map_err(|e| format!("not base64: {e}"))?;
    if b.len() != len {
        return Err(format!("{} bytes, not {len}", b.len()));
    }
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt() -> AiReceipt {
        AiReceipt { v: 1, hour: 499_000, index: 3, n_in: 12, n_out: 34, finish: 1, ..AiReceipt::default() }
    }

    #[test]
    fn the_key_comes_from_the_serving_key_alone() {
        let s = ServingKey::from_secret([0x11; 32]);
        let a = PqKey::of(&s).unwrap();
        let b = PqKey::of(&ServingKey::from_secret([0x11; 32])).unwrap();
        assert_eq!(a.public(), b.public(), "the same serving key, the same ML-DSA key");
        assert_eq!(a.public().len(), PUBLIC_KEY_BYTES);
        let c = PqKey::of(&ServingKey::from_secret([0x12; 32])).unwrap();
        assert_ne!(a.public(), c.public(), "another serving key, another ML-DSA key");
        assert_eq!(a.public(), PqKey::from_seed(&s.derive(SEED_TAG)).unwrap().public());
        assert!(!format!("{a:?}").contains("pair"), "Debug shows the key's ID only");
    }

    #[test]
    fn a_receipt_signature_checks_for_its_receipt_network_and_key_only() {
        let s = ServingKey::from_secret([0x11; 32]);
        let k = PqKey::of(&s).unwrap();
        let net = [0x5e; 32];
        let r = receipt();
        let sig = k.sign_receipt(&r, &net).unwrap();
        assert_eq!(sig.len(), SIGNATURE_BYTES);
        assert!(verify_receipt(k.public(), &r, &net, &sig));
        assert!(!verify_receipt(k.public(), &r, &[0x5f; 32], &sig), "another network");
        let other = AiReceipt { n_out: 35, ..r.clone() };
        assert!(!verify_receipt(k.public(), &other, &net, &sig), "another receipt");
        let k2 = PqKey::of(&ServingKey::from_secret([0x12; 32])).unwrap();
        assert!(!verify_receipt(k2.public(), &r, &net, &sig), "another key");
        let mut bad = sig.clone();
        bad[100] ^= 1;
        assert!(!verify_receipt(k.public(), &r, &net, &bad), "a changed byte");
        assert!(!verify_receipt(k.public(), &r, &net, &sig[..SIGNATURE_BYTES - 1]), "a short signature");
        assert!(!verify(&k.public()[1..], &r.digest(&net), &sig), "a short key");
    }

    #[test]
    fn a_binding_checks_for_its_own_serving_key_only() {
        let s = ServingKey::from_secret([0x11; 32]);
        let k = PqKey::of(&s).unwrap();
        let b = k.binding(&s).unwrap();
        b.check(&s.public()).unwrap();
        assert_eq!(b.id(), k.id());
        let w = b.wire();
        assert_eq!(Binding::from_wire(&w).unwrap(), b, "the wire form round-trips");
        let other = ServingKey::from_secret([0x12; 32]);
        assert!(b.check(&other.public()).unwrap_err().contains("serving key's signature"), "another serving key");
        // Another serving key's ML-DSA key, signed for by this serving key:
        // the ML-DSA key's own signature is over another binding.
        let k2 = PqKey::of(&other).unwrap();
        let d = binding_digest(&s.public(), k2.public());
        let stolen =
            Binding { key: k2.public().to_vec(), ed_sig: s.sign(&d), pq_sig: k2.binding(&other).unwrap().pq_sig };
        assert!(stolen.check(&s.public()).unwrap_err().contains("ML-DSA key's signature"));
        let mut w2 = w.clone();
        w2.alg = "ml-dsa-87".into();
        assert!(Binding::from_wire(&w2).is_err());
        w2 = w.clone();
        w2.key = b64(&k.public()[..100]);
        assert!(Binding::from_wire(&w2).unwrap_err().contains("100 bytes"));
        w2 = w;
        w2.pq_sig = "A".repeat(10_000);
        assert!(Binding::from_wire(&w2).unwrap_err().contains("longer than"));
    }

    #[test]
    fn the_wire_names_its_algorithm() {
        let w = PqWire { alg: ALGORITHM.into(), sig: b64(&[7u8; SIGNATURE_BYTES]), binding: None };
        assert_eq!(w.sig().unwrap(), vec![7u8; SIGNATURE_BYTES]);
        let text = serde_json::to_string(&w).unwrap();
        assert!(!text.contains("binding"), "left out when there is none: {}", &text[..40]);
        assert!(PqWire { alg: "ml-dsa-44".into(), ..w.clone() }.sig().is_err());
        assert!(serde_json::from_str::<PqWire>(&text.replace("}", ",\"x\":1}")).is_err(), "unknown fields refused");
    }

    /// The binding's digest equals `keccak256` of the hand-built ABI words.
    #[test]
    fn the_binding_digest_is_its_abi_words() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&ai_keys::abi::tag(BINDING_TAG));
        buf.extend_from_slice(&[0xa5; 32]);
        buf.extend_from_slice(&keccak256(&[1, 2, 3]));
        assert_eq!(binding_digest(&[0xa5; 32], &[1, 2, 3]), keccak256(&buf));
    }
}
