//! The authorization's fixed values in one place: its EIP-712 domain, the
//! sentence the wallet shows, and the network family its salt names.
//!
//! No network publishes authorizations yet, so these can still change. A
//! change to any of them changes every digest, so an authorization signed
//! under the old values no longer matches its draft.
//!
//! Copied from the 6529 validator (Apache-2.0) and changed for 6529 AI.
//! `crates/ai-keys/copied.tsv` names the source file and commit, and what
//! changed.

use crate::B32;

/// The network family the authorization's EIP-712 salt names. It differs
/// from the validator's `6529-validator`, so an authorization counts for
/// 6529 AI only.
pub const NETWORK_FAMILY: &str = "6529-ai";

/// `registryDomain = H("6529.RegistryDomain.v1", keccak256("6529-ai"))`:
/// the authorization's EIP-712 salt, derived as the validator derives its
/// own.
pub fn registry_domain() -> B32 {
    crate::network::registry_domain(NETWORK_FAMILY)
}

/// The authorization's EIP-712 domain name. The domain has name, version
/// and salt only; the salt is [`registry_domain`].
pub const GRANT_DOMAIN_NAME: &str = "6529 AI";

/// The authorization's EIP-712 domain version.
pub const GRANT_DOMAIN_VERSION: &str = "1";

/// The fixed `purpose` field of every authorization. The service writes it
/// into each draft, and wallets display it.
pub const GRANT_PURPOSE: &str =
    "These keys may serve 6529 AI offers for this account and nothing else. They cannot move NFTs or funds.";

/// The most serving keys one authorization lists: one per machine, as an
/// account's provider record holds at most 64 (the specification's
/// section 3.3).
pub const GRANT_KEYS_MAX: usize = 64;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_salt_is_this_familys_registry_domain() {
        assert_eq!(
            crate::hex::encode0x(&registry_domain()),
            "0x01f526c73688025024ae60ff78aaf44cb0b2a5e53dac8176aff293f02c3f3004"
        );
        assert_ne!(registry_domain(), crate::network::v1_registry_domain());
    }
}
