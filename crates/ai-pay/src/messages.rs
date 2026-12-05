//! Part A's `AiVoucher` and `AiChannelClose`, and the pay keys that sign
//! them.
//!
//! Both are EIP-712 typed data under 6529 AI's domain, `{"6529 AI", "1",
//! registryDomain("6529-ai")}`, with `bytes32 networkId` after `provider`.
//! No message a party sends carries `networkId`: each verifier fills in the
//! NETWORK_ID of the network it is on. Three more fields are for a wallet's
//! screen and every verifier derives them: `provider` from the channel,
//! `issuedAtSeconds` and `validUntilSeconds` as the time in whole seconds.
//!
//! A pay key is one of two kinds:
//! - keyType 1, secp256k1, given as an address word. It signs 65 bytes,
//!   `r || s || v`, with `v` 27 or 28 and a low `s`, which recover to the
//!   address;
//! - keyType 2, Ed25519. It signs 64 bytes, checked under ZIP-215.

use ai_keys::eip712::{digest, hash_struct, type_hash, word_uint, Domain};
use ai_keys::network::registry_domain;
use ai_keys::serving::ServingKey;
use ai_keys::B32;
use std::sync::{Arc, OnceLock};

/// `encodeType(AiVoucher)`.
pub const VOUCHER_TYPE: &str = "AiVoucher(bytes32 channelId,bytes32 provider,bytes32 networkId,uint128 cumulative,uint128 increase,uint64 seq,bytes32 lastReceipt,uint64 issuedAt,uint64 issuedAtSeconds)";
/// `encodeType(AiChannelClose)`.
pub const CLOSE_TYPE: &str = "AiChannelClose(bytes32 channelId,bytes32 provider,bytes32 networkId,uint128 finalPaid,uint64 validUntil,uint64 validUntilSeconds)";

/// 6529 AI's `domainSeparator`, the same one receipts sign under.
pub fn domain_separator() -> B32 {
    static SEP: OnceLock<B32> = OnceLock::new();
    *SEP.get_or_init(|| {
        Domain {
            name: Some("6529 AI".into()),
            version: Some("1".into()),
            chain_id: None,
            verifying_contract: None,
            salt: Some(registry_domain("6529-ai")),
        }
        .separator()
    })
}

fn u(v: u64) -> B32 {
    word_uint(u128::from(v))
}

/// A voucher: the payer authorizes the provider to take `cumulative` from
/// the channel, in all, ever.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiVoucher {
    pub channel_id: B32,
    /// The channel's provider, as an address word.
    pub provider: B32,
    pub cumulative: u128,
    /// What this voucher adds to the payer's last one.
    pub increase: u128,
    pub seq: u64,
    /// The digest of the newest receipt the payer accepted, or zero.
    pub last_receipt: B32,
    /// The earliest block time at which it can be claimed, Unix
    /// milliseconds.
    pub issued_at: u64,
}

impl AiVoucher {
    /// The digest a pay key signs, for the network `network_id`.
    pub fn digest(&self, network_id: &B32) -> B32 {
        static TH: OnceLock<B32> = OnceLock::new();
        let th = TH.get_or_init(|| type_hash(VOUCHER_TYPE));
        let words = [
            self.channel_id,
            self.provider,
            *network_id,
            word_uint(self.cumulative),
            word_uint(self.increase),
            u(self.seq),
            self.last_receipt,
            u(self.issued_at),
            u(self.issued_at / 1000),
        ];
        digest(&domain_separator(), &hash_struct(th, &words))
    }
}

/// A cooperative close: both sides agree the channel pays `final_paid` in
/// all, and refunds the rest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiChannelClose {
    pub channel_id: B32,
    pub provider: B32,
    pub final_paid: u128,
    /// The latest block time at which the close can land, Unix milliseconds.
    pub valid_until: u64,
}

impl AiChannelClose {
    pub fn digest(&self, network_id: &B32) -> B32 {
        static TH: OnceLock<B32> = OnceLock::new();
        let th = TH.get_or_init(|| type_hash(CLOSE_TYPE));
        let words = [
            self.channel_id,
            self.provider,
            *network_id,
            word_uint(self.final_paid),
            u(self.valid_until),
            u(self.valid_until / 1000),
        ];
        digest(&domain_separator(), &hash_struct(th, &words))
    }
}

/// A pay key as a channel names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PayKey {
    /// keyType 1: the address word of a secp256k1 key.
    Secp256k1(B32),
    /// keyType 2: an Ed25519 public key.
    Ed25519([u8; 32]),
}

impl PayKey {
    pub fn key_type(&self) -> u8 {
        match self {
            PayKey::Secp256k1(_) => 1,
            PayKey::Ed25519(_) => 2,
        }
    }

    /// The key from its type and its 32 bytes.
    ///
    /// # Errors
    ///
    /// When the type is not 1 or 2, a type-1 word isn't an address word, or
    /// a type-2 key isn't a point on the curve.
    pub fn new(key_type: u8, key: B32) -> Result<PayKey, String> {
        match key_type {
            1 if key[..12].iter().all(|b| *b == 0) && key[12..].iter().any(|b| *b != 0) => Ok(PayKey::Secp256k1(key)),
            1 => Err("a keyType-1 pay key is an address word: 12 zero bytes, then an address that isn't zero".into()),
            2 if ai_keys::serving::is_public_key(&key) => Ok(PayKey::Ed25519(key)),
            2 => Err("a keyType-2 pay key is an Ed25519 public key".into()),
            t => Err(format!("pay key type {t}; only 1 (secp256k1) and 2 (Ed25519) are known")),
        }
    }

    /// Whether `sig` is this key's signature over `digest`.
    pub fn verifies(&self, digest: &B32, sig: &[u8]) -> bool {
        match self {
            PayKey::Ed25519(k) => <[u8; 64]>::try_from(sig).is_ok_and(|s| ai_keys::serving::verify(k, digest, &s)),
            // A word made without PayKey::new is held to the same rule.
            PayKey::Secp256k1(word) => {
                word[..12].iter().all(|b| *b == 0)
                    && <[u8; 65]>::try_from(sig)
                        .is_ok_and(|s| ai_keys::eip712::recover(digest, &s).is_ok_and(|a| a.0[..] == word[12..]))
            }
        }
    }
}

/// An Ed25519 pay key this computer holds, made on it for one purpose and
/// never imported (part A's rule for where pay keys come from). A clone
/// signs with the same key, for each channel's tab.
#[derive(Clone)]
pub struct PaySigner {
    key: Arc<ServingKey>,
}

impl PaySigner {
    pub fn from_secret(secret: [u8; 32]) -> PaySigner {
        PaySigner { key: Arc::new(ServingKey::from_secret(secret)) }
    }

    /// The signer of a key read from its file
    /// ([`ai_keys::serving::pay_key_path`]).
    pub fn from_key(key: ServingKey) -> PaySigner {
        PaySigner { key: Arc::new(key) }
    }

    pub fn pay_key(&self) -> PayKey {
        PayKey::Ed25519(self.key.public())
    }

    /// Its signature over `digest`.
    pub fn sign(&self, digest: &B32) -> Vec<u8> {
        self.key.sign(digest).to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secp256k1_word_is_the_whole_identity() {
        let secret = [7u8; 32];
        let addr = ai_keys::eip712::address_of_secret(&secret).unwrap();
        let mut word = [0u8; 32];
        word[12..].copy_from_slice(&addr.0);
        let d = AiVoucher { cumulative: 5, increase: 5, seq: 1, ..AiVoucher::default() }.digest(&[1; 32]);
        let sig = ai_keys::eip712::sign(&secret, &d).unwrap();
        let key = PayKey::new(1, word).unwrap();
        assert!(key.verifies(&d, &sig));
        // The same 20 bytes behind a prefix that isn't zero, made without
        // PayKey::new: not the same key.
        let mut dirty = word;
        dirty[0] = 0xff;
        assert!(!PayKey::Secp256k1(dirty).verifies(&d, &sig));
        assert!(!key.verifies(&d, &sig[..64]), "a 64-byte signature for a secp256k1 key");
    }

    #[test]
    fn a_key_signs_for_its_network_only() {
        let s = PaySigner::from_secret([4; 32]);
        let v = AiVoucher { cumulative: 10, increase: 10, seq: 1, ..AiVoucher::default() };
        let sig = s.sign(&v.digest(&[1; 32]));
        assert!(s.pay_key().verifies(&v.digest(&[1; 32]), &sig));
        assert!(!s.pay_key().verifies(&v.digest(&[2; 32]), &sig), "another network");
        assert!(!s.pay_key().verifies(&v.digest(&[1; 32]), &sig[..63]), "a short signature");
        assert!(PayKey::new(1, [0; 32]).is_err(), "the zero address");
        assert!(PayKey::new(1, [1; 32]).is_err(), "not an address word");
        assert!(PayKey::new(3, [1; 32]).is_err());
        assert_eq!(
            PayKey::new(
                2,
                match s.pay_key() {
                    PayKey::Ed25519(k) => k,
                    PayKey::Secp256k1(w) => w,
                }
            )
            .unwrap(),
            s.pay_key()
        );
    }
}
