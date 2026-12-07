//! Which network a computer is on, and the protocol names it speaks.
//!
//! Without the chain there is no genesis to take NETWORK_ID from. A network
//! has a name instead, from the config, and its NETWORK_ID is derived the
//! way the 6529 validator derives the ID of its first chain, which has no
//! genesis either:
//!
//! `NETWORK_ID = H("6529.Network.v1", keccak256(name), keccak256(name || " no genesis"))`
//!
//! The tag, the ID's first 8 hex digits, goes into identify's protocol
//! version, so computers on two networks drop each other once identify says
//! which network each is on.

use ai_keys::{keccak256, B32};
use libp2p::StreamProtocol;

/// The network name a config gets when it names none.
pub const DEFAULT_NETWORK: &str = "6529-ai-test-1";

/// `/6529/ai/1/quote`: a provider's offers for a model, and whether it
/// would serve this requester now.
pub const QUOTE_PROTOCOL: StreamProtocol = StreamProtocol::new("/6529/ai/1/quote");
/// `/6529/ai/1/infer`: the inference stream, as 0.1.0-rc.9.1 and earlier
/// speak it.
pub const INFER_PROTOCOL: StreamProtocol = StreamProtocol::new("/6529/ai/1/infer");
/// `/6529/ai/2/infer`: the inference stream with vouchers and the typed
/// receipt ([`crate::frames`]). A requester opens it only to a provider
/// whose identify lists it, and `/6529/ai/1/infer` to any other.
pub const INFER2_PROTOCOL: StreamProtocol = StreamProtocol::new("/6529/ai/2/infer");
/// `/6529/ai/3/infer`: `/6529/ai/2/infer` with the serving key's ML-DSA-65
/// signature beside each typed receipt's Ed25519 one ([`ai_receipts::pq`]).
/// A requester opens it only to a provider whose identify lists it, and
/// `/6529/ai/2/infer` or `/6529/ai/1/infer` to any other.
pub const INFER3_PROTOCOL: StreamProtocol = StreamProtocol::new("/6529/ai/3/infer");
/// The hybrid handshake's name ([`crate::pq_noise::PROTOCOL`]), which
/// identify lists so that a peer can tell a connection on `/noise` alone
/// from one an attacker downgraded. A stream opened on it closes at once.
pub const PQ_NOISE_PROTOCOL: StreamProtocol = StreamProtocol::new(crate::pq_noise::PROTOCOL);
/// `/6529/ai/1/receipt`: a typed receipt's path to its hourly leaf
/// ([`crate::receipts`]).
pub const RECEIPT_PROTOCOL: StreamProtocol = StreamProtocol::new("/6529/ai/1/receipt");
/// `/6529/ai/1/docs`: a provider's own document and standing offers, for a
/// computer that lists it.
pub const DOCS_PROTOCOL: StreamProtocol = StreamProtocol::new("/6529/ai/1/docs");

/// A network: its name and the NETWORK_ID derived from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkId {
    name: String,
    id: B32,
}

impl NetworkId {
    /// The network called `name`: 1 to 64 characters of lowercase letters,
    /// digits, `-` and `.`.
    ///
    /// # Errors
    ///
    /// A name with other characters, or of another length.
    pub fn new(name: &str) -> Result<NetworkId, String> {
        let ok = !name.is_empty()
            && name.len() <= 64
            && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.');
        if !ok {
            return Err(format!(
                "network name {name:?}: use 1 to 64 lowercase letters, digits, '-' and '.', such as {DEFAULT_NETWORK}"
            ));
        }
        let genesis = keccak256(format!("{name} no genesis").as_bytes());
        Ok(NetworkId { name: name.to_string(), id: ai_keys::network::network_id(name, &genesis) })
    }

    /// The name from the config.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// NETWORK_ID.
    pub fn id(&self) -> &B32 {
        &self.id
    }

    /// The first 8 hex digits of NETWORK_ID.
    pub fn tag(&self) -> String {
        self.id[..4].iter().map(|b| format!("{b:02x}")).collect()
    }

    /// What identify announces: `/6529/ai/1/<tag>`. A peer that announces
    /// anything else is on another network and is dropped.
    pub fn identify_version(&self) -> String {
        format!("/6529/ai/1/{}", self.tag())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_as_the_validators_first_chain() {
        // The validator's first chain, "6529-validator-1", has no genesis;
        // a network named the same gets the validator's NETWORK_ID.
        let v = NetworkId::new("6529-validator-1").unwrap();
        assert_eq!(v.id(), &ai_keys::network::v1_network_id());
        assert_eq!(v.tag(), "305a60a8");
        let t = NetworkId::new(DEFAULT_NETWORK).unwrap();
        assert_ne!(t.tag(), v.tag());
        assert_eq!(t.identify_version(), format!("/6529/ai/1/{}", t.tag()));
    }

    #[test]
    fn bad_names_are_refused() {
        for bad in ["", "Main", "a b", "x/y", &"a".repeat(65)] {
            assert!(NetworkId::new(bad).is_err(), "{bad:?}");
        }
        assert!(NetworkId::new("lab.2").is_ok());
    }
}
