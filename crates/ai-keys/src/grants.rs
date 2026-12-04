//! Whether an authorization is valid: its network, its keys, its wallet
//! signature and each key's proof.
//!
//! A [`ValidGrant`] exists only through [`validate_grant`]: its fields are
//! private. So a grant held as valid is one that names the checking
//! computer's network, whose wallet signature recovered to its own account,
//! and whose every key proved, for that account on that network, that the
//! computer offering it holds it.
//!
//! Across grants, the latest counts: an account's grant with the greatest
//! `authVersion` replaces the ones before it, so each lists every key the
//! account wants to serve. Two different grants with one `authVersion` void
//! that version. This service holds only the grants it drafted itself, so
//! [`crate::grant`] keeps one number per account and never drafts it twice.
//!
//! Copied from the 6529 validator (Apache-2.0) and changed for 6529 AI.
//! `crates/ai-keys/copied.tsv` names the source file and commit, and what
//! changed.

use std::collections::BTreeSet;
use std::fmt;

use crate::eip712::{GrantKey, RecoverError, ServingGrant};
use crate::provisional::GRANT_KEYS_MAX;
use crate::{serving, Address, B32};

/// One key of a grant, with its proof for the grant's account and network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignedKey {
    pub pubkey: [u8; 32],
    pub pop: [u8; 64],
}

/// A grant as it would go on the wire: the signed content, each key's
/// proof (which the typed data leaves out), and the wallet's signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub account: Address,
    /// NETWORK_ID of the network the grant names.
    pub network_id: B32,
    pub auth_version: u64,
    pub keys: Vec<SignedKey>,
    pub wallet_signature: [u8; 65],
}

impl Grant {
    /// The EIP-712 content the wallet signed.
    pub fn message(&self) -> ServingGrant {
        ServingGrant {
            account: self.account,
            network_id: self.network_id,
            auth_version: self.auth_version,
            keys: self.keys.iter().map(|k| GrantKey { pubkey: k.pubkey }).collect(),
        }
    }

    /// `grantHash`.
    pub fn grant_hash(&self, registry_domain: &B32) -> B32 {
        self.message().digest(registry_domain)
    }
}

/// Why a grant is invalid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GrantError {
    /// The grant names another network than the checking computer's.
    OtherNetwork,
    /// The wallet signature breaks the encoding rules.
    WalletSignature(RecoverError),
    /// The signature recovers to another address than `account`.
    WrongSigner,
    TooManyKeys,
    /// A public key listed twice, at this key index.
    DuplicateKey(usize),
    /// Not an Ed25519 public key, at this key index.
    BadKey(usize),
    /// A proof that does not verify for this account and network.
    BadPop(usize),
}

impl fmt::Display for GrantError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GrantError::OtherNetwork => f.write_str("the grant names another network than this one"),
            GrantError::WalletSignature(e) => write!(f, "wallet signature: {}", e),
            GrantError::WrongSigner => f.write_str("signature does not recover to account"),
            GrantError::TooManyKeys => write!(f, "more than {GRANT_KEYS_MAX} keys"),
            GrantError::DuplicateKey(i) => write!(f, "key {}: listed twice", i),
            GrantError::BadKey(i) => write!(f, "key {}: not an Ed25519 public key", i),
            GrantError::BadPop(i) => write!(f, "key {}: possession proof does not verify", i),
        }
    }
}

impl std::error::Error for GrantError {}

/// A grant that passed [`validate_grant`], with its hash. Only
/// [`validate_grant`] makes one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidGrant {
    grant: Grant,
    grant_hash: B32,
}

impl ValidGrant {
    pub fn grant(&self) -> &Grant {
        &self.grant
    }

    /// `grantHash`.
    pub fn grant_hash(&self) -> B32 {
        self.grant_hash
    }

    pub fn wallet(&self) -> Address {
        self.grant.account
    }

    /// Whether the grant lists `pubkey`.
    pub fn lists(&self, pubkey: &[u8; 32]) -> bool {
        self.grant.keys.iter().any(|k| k.pubkey == *pubkey)
    }
}

/// Checks a grant on the network `network_id`: it names that network; at
/// most [`GRANT_KEYS_MAX`] keys, none twice, each an Ed25519 public key; the
/// wallet signature recovers to `account`; each key's proof verifies for
/// `account` and the network under ZIP-215.
pub fn validate_grant(grant: &Grant, registry_domain: &B32, network_id: &B32) -> Result<ValidGrant, GrantError> {
    if grant.network_id != *network_id {
        return Err(GrantError::OtherNetwork);
    }
    if grant.keys.len() > GRANT_KEYS_MAX {
        return Err(GrantError::TooManyKeys);
    }
    let mut seen = BTreeSet::new();
    for (i, k) in grant.keys.iter().enumerate() {
        if !seen.insert(k.pubkey) {
            return Err(GrantError::DuplicateKey(i));
        }
        if !serving::is_public_key(&k.pubkey) {
            return Err(GrantError::BadKey(i));
        }
    }
    let grant_hash = grant.grant_hash(registry_domain);
    let signer = crate::eip712::recover(&grant_hash, &grant.wallet_signature).map_err(GrantError::WalletSignature)?;
    if signer != grant.account {
        return Err(GrantError::WrongSigner);
    }
    for (i, k) in grant.keys.iter().enumerate() {
        if !serving::verify_pop(registry_domain, network_id, &k.pubkey, &grant.account, &k.pop) {
            return Err(GrantError::BadPop(i));
        }
    }
    Ok(ValidGrant { grant: grant.clone(), grant_hash })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eip712::{address_of_secret, sign};
    use crate::keccak256;
    use crate::serving::ServingKey;

    const NET: B32 = [0x5e; 32];

    fn signed_on(wallet: &[u8; 32], keys: &[ServingKey], version: u64, net: &B32) -> Grant {
        let rd = crate::provisional::registry_domain();
        let account = address_of_secret(wallet).unwrap();
        let mut g = Grant {
            account,
            network_id: *net,
            auth_version: version,
            keys: keys.iter().map(|k| SignedKey { pubkey: k.public(), pop: k.pop(&rd, net, &account) }).collect(),
            wallet_signature: [0; 65],
        };
        g.wallet_signature = sign(wallet, &g.grant_hash(&rd)).unwrap();
        g
    }

    fn signed(wallet: &[u8; 32], keys: &[ServingKey], version: u64) -> Grant {
        signed_on(wallet, keys, version, &NET)
    }

    #[test]
    fn a_good_grant_passes_and_each_fault_is_named() {
        let rd = crate::provisional::registry_domain();
        let wallet = keccak256(b"cow");
        let keys = [ServingKey::from_secret([1; 32]), ServingKey::from_secret([2; 32])];
        let g = signed(&wallet, &keys, 3);
        let v = validate_grant(&g, &rd, &NET).unwrap();
        assert_eq!(v.wallet(), g.account);
        assert!(v.lists(&keys[1].public()));
        assert_eq!(v.grant_hash(), g.grant_hash(&rd));

        // Signed by another wallet.
        let mut other = g.clone();
        other.wallet_signature = sign(&keccak256(b"another"), &g.grant_hash(&rd)).unwrap();
        assert_eq!(validate_grant(&other, &rd, &NET), Err(GrantError::WrongSigner));
        // Changed after signing: the signature recovers someone else.
        let mut changed = g.clone();
        changed.auth_version = 4;
        assert_eq!(validate_grant(&changed, &rd, &NET), Err(GrantError::WrongSigner));
        // Another network family's salt.
        assert_eq!(validate_grant(&g, &[0; 32], &NET), Err(GrantError::WrongSigner));
        // A malformed signature.
        let mut bad = g.clone();
        bad.wallet_signature[64] = 1;
        assert_eq!(validate_grant(&bad, &rd, &NET), Err(GrantError::WalletSignature(RecoverError::BadV)));
        // A key listed twice.
        let twice = signed(&wallet, &[ServingKey::from_secret([1; 32]), ServingKey::from_secret([1; 32])], 3);
        assert_eq!(validate_grant(&twice, &rd, &NET), Err(GrantError::DuplicateKey(1)));
        // A proof made for another account.
        let mut stolen = g.clone();
        stolen.keys[1].pop = keys[1].pop(&rd, &NET, &Address([9; 20]));
        assert_eq!(validate_grant(&stolen, &rd, &NET), Err(GrantError::BadPop(1)));
        // No keys: every key stops.
        assert!(validate_grant(&signed(&wallet, &[], 5), &rd, &NET).is_ok());
    }

    /// A grant counts on the network it names and nowhere else, even when
    /// the message is rewritten to name the other network: the wallet's
    /// signature then recovers to someone else, and each proof fails.
    #[test]
    fn a_grant_counts_on_its_own_network_only() {
        let rd = crate::provisional::registry_domain();
        let wallet = keccak256(b"cow");
        let keys = [ServingKey::from_secret([1; 32])];
        let g = signed(&wallet, &keys, 1);
        let other_net = [0x5f; 32];
        assert_eq!(validate_grant(&g, &rd, &other_net), Err(GrantError::OtherNetwork));
        let mut moved = g.clone();
        moved.network_id = other_net;
        assert_eq!(validate_grant(&moved, &rd, &other_net), Err(GrantError::WrongSigner));
        // Signed again for the other network, with the first network's
        // proofs: the proofs fail there.
        let mut resigned = moved.clone();
        resigned.wallet_signature = sign(&wallet, &moved.grant_hash(&rd)).unwrap();
        assert_eq!(validate_grant(&resigned, &rd, &other_net), Err(GrantError::BadPop(0)));
        assert!(validate_grant(&signed_on(&wallet, &keys, 1, &other_net), &rd, &other_net).is_ok());
        assert_ne!(signed_on(&wallet, &keys, 1, &other_net).grant_hash(&rd), g.grant_hash(&rd));
    }

    #[test]
    fn at_most_64_keys() {
        let rd = crate::provisional::registry_domain();
        let wallet = keccak256(b"cow");
        let keys: Vec<ServingKey> = (0..65u8).map(|i| ServingKey::from_secret(keccak256(&[i]))).collect();
        assert!(validate_grant(&signed(&wallet, &keys[..64], 1), &rd, &NET).is_ok());
        assert_eq!(validate_grant(&signed(&wallet, &keys, 1), &rd, &NET), Err(GrantError::TooManyKeys));
    }

    #[test]
    fn a_point_off_the_curve_is_no_key() {
        let rd = crate::provisional::registry_domain();
        let wallet = keccak256(b"cow");
        let mut g = signed(&wallet, &[ServingKey::from_secret([1; 32])], 1);
        // About half of all y values have no x on the curve.
        let off = (2u8..=255)
            .map(|y| {
                let mut b = [0u8; 32];
                b[0] = y;
                b
            })
            .find(|b| !serving::is_public_key(b))
            .expect("a y with no point");
        g.keys[0].pubkey = off;
        assert_eq!(validate_grant(&g, &rd, &NET), Err(GrantError::BadKey(0)));
    }
}
