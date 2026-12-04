//! Network identity: `NETWORK_ID` and `registryDomain`, and the 6529
//! validator's values, which the tests use as vectors.
//!
//! Copied from the 6529 validator (Apache-2.0) and changed for 6529 AI.
//! `crates/ai-keys/copied.tsv` names the source file and commit, and what
//! changed.

use crate::abi::Abi;
use crate::{keccak256, B32};

/// `NETWORK_ID = H("6529.Network.v1", keccak256(chainId), genesisCommitment)`.
pub fn network_id(chain_id: &str, genesis_commitment: &B32) -> B32 {
    Abi::tagged("6529.Network.v1").bytes32(&keccak256(chain_id.as_bytes())).bytes32(genesis_commitment).hash()
}

/// `registryDomain = H("6529.RegistryDomain.v1", keccak256(networkFamily))`.
pub fn registry_domain(network_family: &str) -> B32 {
    Abi::tagged("6529.RegistryDomain.v1").bytes32(&keccak256(network_family.as_bytes())).hash()
}

/// The validator's first chain ID.
pub const V1_CHAIN_ID: &str = "6529-validator-1";
/// Its network family: the chain ID without the `-<n>` suffix.
pub const V1_NETWORK_FAMILY: &str = "6529-validator";

/// The validator's first chain has no genesis:
/// `keccak256("6529-validator-1 no genesis")`.
pub fn v1_genesis_commitment() -> B32 {
    keccak256(format!("{} no genesis", V1_CHAIN_ID).as_bytes())
}

/// The validator's first NETWORK_ID.
pub fn v1_network_id() -> B32 {
    network_id(V1_CHAIN_ID, &v1_genesis_commitment())
}

/// The validator's registryDomain, which its grants bind.
pub fn v1_registry_domain() -> B32 {
    registry_domain(V1_NETWORK_FAMILY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hex32;

    #[test]
    fn a_devnet_example() {
        let genesis = keccak256(b"example genesis commitment");
        assert_eq!(hex32(&genesis), "0x142b99b0a73b278bc1fefb70e9eb7da7a2d8c0b695e70fca04799a067ca1212c");
        assert_eq!(
            hex32(&network_id("6529-devnet-1", &genesis)),
            "0x53929f81f84ac199d1155e0cff0ae25cc43ca45d7434abdabf675c583f1c02b5"
        );
    }

    #[test]
    fn the_validators_values() {
        assert_eq!(
            hex32(&v1_genesis_commitment()),
            "0x05eb09bc3525f6e121674468220dd8c766451772faa99763fb20fd17bad7dee8"
        );
        assert_eq!(hex32(&v1_network_id()), "0x305a60a8768fcb3908a775373e58a0f8c60642dba778d8158c8cbd75284cd102");
        assert_eq!(hex32(&v1_registry_domain()), "0xa4d41ae1171d32737944fb118f91b8dba1d7084559658d457310a4bf12e52bf0");
    }
}
