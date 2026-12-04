//! The digest a serving key signs to prove, in a join code, that the
//! computer offering it holds it, for one account on one network.
//!
//! It is `H(tag, fields)`, built with [`crate::abi::Abi`].
//!
//! Copied from the 6529 validator (Apache-2.0) and changed for 6529 AI.
//! `crates/ai-keys/copied.tsv` names the source file and commit, and what
//! changed.

use crate::abi::Abi;
use crate::{Address, B32};

/// The tag of [`pop_digest`].
pub const SERVING_KEY_POP: &str = "6529.AI.ServingKeyPoP.v1";

/// `popDigest = H("6529.AI.ServingKeyPoP.v1", bytes32 registryDomain,
/// bytes32 NETWORK_ID, bytes32 pubkey, address account)`. An Ed25519 public
/// key is one word, so it stands where the validator's digest has the key's
/// ID. NETWORK_ID is the network the authorization's `networkId` names, as
/// the validator's chain proof binds its own, so a proof made for one
/// network fails on every other.
pub fn pop_digest(registry_domain: &B32, network_id: &B32, pubkey: &[u8; 32], account: &Address) -> B32 {
    Abi::tagged(SERVING_KEY_POP).bytes32(registry_domain).bytes32(network_id).bytes32(pubkey).address(account).hash()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::{tag, word_address};
    use crate::keccak256;

    /// The digest equals `keccak256` of the hand-built ABI words.
    #[test]
    fn digests_match_hand_built_abi_words() {
        let rd = [1u8; 32];
        let net = [0x5eu8; 32];
        let pk = [0xa5u8; 32];
        let acct = Address([0x22; 20]);
        let mut buf = Vec::new();
        buf.extend_from_slice(&tag("6529.AI.ServingKeyPoP.v1"));
        buf.extend_from_slice(&rd);
        buf.extend_from_slice(&net);
        buf.extend_from_slice(&pk);
        buf.extend_from_slice(&word_address(&acct));
        assert_eq!(pop_digest(&rd, &net, &pk, &acct), keccak256(&buf));
        assert_ne!(pop_digest(&rd, &net, &pk, &Address([0x23; 20])), pop_digest(&rd, &net, &pk, &acct));
        assert_ne!(pop_digest(&rd, &[0x5f; 32], &pk, &acct), pop_digest(&rd, &net, &pk, &acct), "another network");
    }
}
