//! How a computer reaches peers and how they reach it: direct
//! connections, Tor, or both, and which of a provider's addresses it
//! dials.
//!
//! | Transport | Dials | Listens | Its document gives |
//! | --- | --- | --- | --- |
//! | `direct` | TCP and QUIC addresses | TCP and QUIC | Its direct addresses |
//! | `tor` | `/onion3` addresses through Tor, and direct ones only with `allow_direct` for a provider with no onion address | Its onion service | Its onion address |
//! | `both` | A provider's direct addresses, or its onion address when it gives none | TCP, QUIC and its onion service | Both |
//!
//! On `tor` without `allow_direct`, the swarm has no TCP or QUIC transport
//! at all, so libp2p opens no connection outside Tor.

use std::fmt;

use libp2p::Multiaddr;
use serde::{Deserialize, Serialize};

use crate::onion::is_onion;

/// The transport a computer uses on the network.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    /// TCP and QUIC only: each side sees the other's IP address.
    Direct,
    /// Onion services only: peers see an onion address.
    #[default]
    Tor,
    /// An onion service and direct addresses, for a provider with a public
    /// address that serves requesters on either.
    Both,
}

impl Transport {
    /// Its name in the config: `direct`, `tor` or `both`.
    pub fn as_str(self) -> &'static str {
        match self {
            Transport::Direct => "direct",
            Transport::Tor => "tor",
            Transport::Both => "both",
        }
    }

    /// Whether it runs a Tor client.
    pub fn uses_tor(self) -> bool {
        self != Transport::Direct
    }
}

impl fmt::Display for Transport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The transport, and whether a computer on Tor may dial direct addresses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dialing {
    pub transport: Transport,
    /// On `tor`: dial a provider's direct addresses when its document gives
    /// no onion address. That provider then sees this computer's IP address.
    pub allow_direct: bool,
}

impl Dialing {
    /// Direct connections only.
    pub const DIRECT: Dialing = Dialing { transport: Transport::Direct, allow_direct: false };

    /// Whether the swarm needs TCP and QUIC, to listen or to dial.
    pub fn direct_transports(&self) -> bool {
        match self.transport {
            Transport::Direct | Transport::Both => true,
            Transport::Tor => self.allow_direct,
        }
    }

    /// Whether it listens on direct addresses and gives them in its
    /// document. `allow_direct` only dials: a provider on Tor gives its
    /// onion address alone.
    pub fn listens_direct(&self) -> bool {
        self.transport != Transport::Tor
    }

    /// The addresses of `addrs`, a peer's, that this computer dials.
    /// Empty when it can reach none of them.
    pub fn dial_addrs(&self, addrs: &[Multiaddr]) -> Vec<Multiaddr> {
        let (onion, direct): (Vec<Multiaddr>, Vec<Multiaddr>) = addrs.iter().cloned().partition(is_onion);
        match self.transport {
            Transport::Direct => direct,
            Transport::Tor if !onion.is_empty() || !self.allow_direct => onion,
            Transport::Tor => direct,
            // The direct addresses are public already, and faster.
            Transport::Both if !direct.is_empty() => direct,
            Transport::Both => onion,
        }
    }

    /// Whether a dial to `addrs` goes through Tor.
    pub fn over_tor(&self, addrs: &[Multiaddr]) -> bool {
        let chosen = self.dial_addrs(addrs);
        !chosen.is_empty() && chosen.iter().all(is_onion)
    }

    /// Whether peers learn this computer's IP address from the network:
    /// from its document, or from its connections to them.
    pub fn shows_ip(&self) -> bool {
        self.direct_transports()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONION: &str = "/onion3/2gzyxa5ihm7nsggfxnu52rck2vv4rvmdlkiu3zzui5du4xyclen53wid:4529";
    const TCP: &str = "/ip4/198.51.100.7/tcp/4529";
    const QUIC: &str = "/ip4/198.51.100.7/udp/4529/quic-v1";

    fn a(list: &[&str]) -> Vec<Multiaddr> {
        list.iter().map(|s| s.parse().unwrap()).collect()
    }

    fn d(transport: Transport, allow_direct: bool) -> Dialing {
        Dialing { transport, allow_direct }
    }

    #[test]
    fn tor_dials_only_onion_addresses_unless_direct_is_allowed() {
        let tor = d(Transport::Tor, false);
        assert_eq!(tor.dial_addrs(&a(&[TCP, ONION, QUIC])), a(&[ONION]));
        assert!(tor.dial_addrs(&a(&[TCP, QUIC])).is_empty(), "a provider with no onion address isn't dialed");
        assert!(!tor.direct_transports() && !tor.shows_ip() && !tor.listens_direct());
        let allowed = d(Transport::Tor, true);
        assert_eq!(allowed.dial_addrs(&a(&[TCP, ONION])), a(&[ONION]), "the onion address first");
        assert_eq!(allowed.dial_addrs(&a(&[TCP, QUIC])), a(&[TCP, QUIC]));
        assert!(allowed.direct_transports() && allowed.shows_ip());
        assert!(!allowed.listens_direct(), "allow_direct dials, and never publishes a direct address");
        assert!(tor.over_tor(&a(&[TCP, ONION])) && !allowed.over_tor(&a(&[TCP])));
    }

    #[test]
    fn direct_never_dials_an_onion_address() {
        let direct = d(Transport::Direct, false);
        assert_eq!(direct.dial_addrs(&a(&[ONION, TCP])), a(&[TCP]));
        assert!(direct.dial_addrs(&a(&[ONION])).is_empty());
        assert!(direct.shows_ip() && !direct.over_tor(&a(&[ONION])) && direct.listens_direct());
    }

    #[test]
    fn both_prefers_direct_addresses() {
        let both = d(Transport::Both, false);
        assert!(both.listens_direct() && both.direct_transports());
        assert_eq!(both.dial_addrs(&a(&[ONION, TCP, QUIC])), a(&[TCP, QUIC]));
        assert_eq!(both.dial_addrs(&a(&[ONION])), a(&[ONION]));
        assert!(both.over_tor(&a(&[ONION])) && !both.over_tor(&a(&[ONION, TCP])));
    }

    #[test]
    fn names_in_the_config() {
        for (t, name) in [(Transport::Direct, "direct"), (Transport::Tor, "tor"), (Transport::Both, "both")] {
            assert_eq!(t.as_str(), name);
            assert_eq!(serde_json::to_value(t).unwrap(), name);
            assert_eq!(serde_json::from_value::<Transport>(name.into()).unwrap(), t);
        }
        assert_eq!(Transport::default(), Transport::Tor);
        assert!(serde_json::from_value::<Transport>("onion".into()).is_err());
    }
}
