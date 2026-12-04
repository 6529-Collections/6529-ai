//! Each session's own small network: a /30 link to the host, and nothing
//! else. The only address it can reach is the internet access proxy.
//!
//! Sessions take their addresses from one /16, the [`SessionRange`]
//! (10.65.0.0/16 unless configured): session `n` gets the range's base +
//! 4n as its /30, the host side is .1 of that block, the guest .2. The
//! proxy listens on the range's .255.254, on a dummy interface of its own,
//! so it is the same address for every session and is never bound to a
//! public interface. The range must be one this machine's own network
//! leaves free; [`crate::hostnet`] checks that.

use std::collections::BTreeSet;
use std::fmt;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

pub const PROXY_PORT: u16 = 3128;
/// Where sessions in the default range reach the proxy: 10.65.255.254:3128.
pub const DEFAULT_PROXY: SocketAddrV4 = SessionRange::DEFAULT.proxy();
/// The last /30 holds the proxy's address, so it is never a session's.
const SLOTS: u16 = 16383;

/// The /16 sessions take their addresses from.
///
/// It must be private: sessions' addresses are routed to their links on
/// this machine, so a public range would hide those addresses on the
/// internet from the proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SessionRange(Ipv4Addr);

impl SessionRange {
    pub const DEFAULT: SessionRange = SessionRange(Ipv4Addr::new(10, 65, 0, 0));

    /// Tried in order when the config names no range. They sit in
    /// different blocks, so a network that takes one rarely takes the next:
    /// home routers use 192.168, clouds and offices mostly 10, Docker
    /// 172.17 to 172.29, and 100.64.0.0/10 is carrier-grade NAT's.
    pub const CANDIDATES: [SessionRange; 4] = [
        SessionRange::DEFAULT,
        SessionRange(Ipv4Addr::new(10, 165, 0, 0)),
        SessionRange(Ipv4Addr::new(172, 30, 0, 0)),
        SessionRange(Ipv4Addr::new(100, 100, 0, 0)),
    ];

    const MASK: u32 = 0xffff_0000;

    pub const fn network(self) -> Ipv4Addr {
        self.0
    }

    /// The proxy's address for sessions: the range's last usable address,
    /// in the /30 no session takes.
    pub const fn proxy(self) -> SocketAddrV4 {
        SocketAddrV4::new(Ipv4Addr::from_bits(self.0.to_bits() | 0xfffe), PROXY_PORT)
    }

    pub fn contains(self, ip: Ipv4Addr) -> bool {
        ip.to_bits() & Self::MASK == self.0.to_bits()
    }

    /// Whether this range and the network `dest`/`mask` share an address.
    /// Two prefixes share one exactly when they agree on the shorter mask.
    pub fn overlaps(self, dest: Ipv4Addr, mask: Ipv4Addr) -> bool {
        (self.0.to_bits() ^ dest.to_bits()) & Self::MASK & mask.to_bits() == 0
    }
}

impl fmt::Display for SessionRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/16", self.0)
    }
}

/// 100.64.0.0/10, shared address space: private in practice, though the
/// standard library's `is_private` leaves it out.
fn is_shared(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && b & 0xc0 == 64
}

impl FromStr for SessionRange {
    type Err = String;

    fn from_str(s: &str) -> Result<SessionRange, String> {
        let example = "such as 10.65.0.0/16";
        let (addr, len) = s.split_once('/').ok_or_else(|| format!("{s:?} is not a /16 {example}"))?;
        let addr: Ipv4Addr = addr.parse().map_err(|_| format!("{s:?} is not a /16 {example}"))?;
        match len.parse::<u8>() {
            Ok(16) => {}
            Ok(n) => return Err(format!("{s} is a /{n}; sessions take a /16, {example}")),
            Err(_) => return Err(format!("{s:?} is not a /16 {example}")),
        }
        let base = Ipv4Addr::from_bits(addr.to_bits() & Self::MASK);
        if base != addr {
            return Err(format!("{s} has bits set past its first 16; the /16 is {base}/16"));
        }
        if !(addr.is_private() || is_shared(addr)) {
            return Err(format!(
                "{s} is not a private range; sessions' addresses would hide the same addresses on the internet, \
                 so take one inside 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 or 100.64.0.0/10"
            ));
        }
        Ok(SessionRange(addr))
    }
}

impl TryFrom<String> for SessionRange {
    type Error = String;

    fn try_from(s: String) -> Result<SessionRange, String> {
        s.parse()
    }
}

impl From<SessionRange> for String {
    fn from(r: SessionRange) -> String {
        r.to_string()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SessionNet {
    pub index: u16,
    pub host_ip: Ipv4Addr,
    pub guest_ip: Ipv4Addr,
    pub proxy: SocketAddrV4,
}

impl SessionNet {
    /// How many sessions a range holds.
    pub const SLOTS: u16 = SLOTS;

    pub fn for_index(range: SessionRange, index: u16, proxy: SocketAddrV4) -> SessionNet {
        let block = range.network().to_bits() + 4 * u32::from(index);
        SessionNet { index, host_ip: Ipv4Addr::from(block + 1), guest_ip: Ipv4Addr::from(block + 2), proxy }
    }

    // Interface names are capped at 15 bytes; the longest here, with
    // index 16382, is 11.

    pub fn netns(&self) -> String {
        format!("ai6529-{}", self.index)
    }

    pub fn veth_host(&self) -> String {
        format!("v6529h{}", self.index)
    }

    pub fn veth_guest(&self) -> String {
        format!("v6529g{}", self.index)
    }

    pub fn tap(&self) -> String {
        format!("fc6529t{}", self.index)
    }

    /// Locally administered and unicast, so it never clashes with a real
    /// card's address.
    pub fn guest_mac(&self) -> String {
        let [hi, lo] = self.index.to_be_bytes();
        format!("06:65:29:00:{hi:02x}:{lo:02x}")
    }

    pub const NETMASK: Ipv4Addr = Ipv4Addr::new(255, 255, 255, 252);

    /// The proxy URL for the guest's environment. Credentials go in only
    /// when the proxy knows sessions by them rather than by source address.
    pub fn proxy_url(&self, user: Option<&str>, password: Option<&str>) -> String {
        match (user, password) {
            (Some(u), Some(p)) => format!("http://{u}:{p}@{}", self.proxy), // scrub-check: allow(url-credentials): a template; the session's credentials fill it at run time
            _ => format!("http://{}", self.proxy),
        }
    }
}

/// Hands out session networks from one range and takes them back.
#[derive(Debug)]
pub struct AddressPool {
    range: SessionRange,
    proxy: SocketAddrV4,
    used: BTreeSet<u16>,
}

impl AddressPool {
    pub fn new(range: SessionRange, proxy: SocketAddrV4) -> AddressPool {
        AddressPool { range, proxy, used: BTreeSet::new() }
    }

    pub fn range(&self) -> SessionRange {
        self.range
    }

    pub fn allocate(&mut self) -> Option<SessionNet> {
        let index = (0..SLOTS).find(|i| !self.used.contains(i))?;
        self.used.insert(index);
        Some(SessionNet::for_index(self.range, index, self.proxy))
    }

    /// Marks a network as taken, for sessions found on disk after a restart.
    pub fn claim(&mut self, index: u16) -> Option<SessionNet> {
        (index < SLOTS && self.used.insert(index)).then(|| SessionNet::for_index(self.range, index, self.proxy))
    }

    pub fn release(&mut self, index: u16) {
        self.used.remove(&index);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT: SessionRange = SessionRange::DEFAULT;

    #[test]
    fn addresses_and_names() {
        let n = SessionNet::for_index(DEFAULT, 3, DEFAULT_PROXY);
        assert_eq!(n.host_ip, Ipv4Addr::new(10, 65, 0, 13));
        assert_eq!(n.guest_ip, Ipv4Addr::new(10, 65, 0, 14));
        assert_eq!(
            (n.netns(), n.veth_host(), n.veth_guest(), n.tap()),
            ("ai6529-3".into(), "v6529h3".into(), "v6529g3".into(), "fc6529t3".into())
        );
        assert_eq!(n.guest_mac(), "06:65:29:00:00:03");
        assert_eq!(n.proxy_url(None, None), "http://10.65.255.254:3128");

        let last = SessionNet::for_index(DEFAULT, SLOTS - 1, DEFAULT_PROXY);
        assert_eq!(last.guest_ip, Ipv4Addr::new(10, 65, 255, 250));
        assert!(last.tap().len() <= 15);
    }

    #[test]
    fn the_pool_reuses_released_slots() {
        let mut pool = AddressPool::new(DEFAULT, DEFAULT_PROXY);
        let a = pool.allocate().unwrap();
        let b = pool.allocate().unwrap();
        assert_eq!((a.index, b.index), (0, 1));
        pool.release(0);
        assert_eq!(pool.allocate().unwrap().index, 0);
        assert!(pool.claim(1).is_none());
        assert!(pool.claim(SLOTS).is_none());
        assert_eq!(pool.claim(9).unwrap().index, 9);
    }

    #[test]
    fn another_range_moves_every_address_and_the_proxy() {
        let range: SessionRange = "172.30.0.0/16".parse().unwrap();
        let proxy = range.proxy();
        assert_eq!(proxy, "172.30.255.254:3128".parse().unwrap());
        assert_eq!(DEFAULT.proxy(), DEFAULT_PROXY);
        let mut pool = AddressPool::new(range, proxy);
        let n = pool.allocate().unwrap();
        assert_eq!((n.host_ip, n.guest_ip), (Ipv4Addr::new(172, 30, 0, 1), Ipv4Addr::new(172, 30, 0, 2)));
        assert_eq!(n.proxy_url(None, None), "http://172.30.255.254:3128");
        assert_eq!(pool.range(), range);
        // The last session's /30 stays below the proxy's.
        let last = SessionNet::for_index(range, SLOTS - 1, proxy);
        assert!(range.contains(last.guest_ip) && last.guest_ip < *proxy.ip());
    }

    #[test]
    fn ranges_parse_and_print_as_a_16() {
        for r in SessionRange::CANDIDATES {
            assert_eq!(r.to_string().parse::<SessionRange>(), Ok(r));
        }
        for s in ["192.168.0.0/16", "100.64.0.0/16"] {
            assert_eq!(s.parse::<SessionRange>().unwrap().to_string(), s);
        }
        // Only documentation and benchmarking ranges stand in for public
        // ones here.
        let cases = [
            ("10.65.0.0", "is not a /16"),
            ("10.65.0.0/24", "is a /24"),
            ("10.65.0.0/x", "is not a /16"),
            ("10.65.1.0/16", "the /16 is 10.65.0.0/16"),
            ("ten/16", "is not a /16"),
            ("203.0.113.0/16", "has bits set"),
            ("198.18.0.0/16", "not a private range"),
        ];
        for (s, want) in cases {
            let e = s.parse::<SessionRange>().unwrap_err();
            assert!(e.contains(want), "{s}: wanted {want:?} in: {e}");
        }
    }

    #[test]
    fn overlap_and_containment() {
        let r = DEFAULT;
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        assert!(r.contains(ip("10.65.0.1")) && r.contains(ip("10.65.255.255")));
        assert!(!r.contains(ip("10.64.255.255")) && !r.contains(ip("10.66.0.0")));
        // A smaller network inside it, a larger one around it, and its
        // neighbours.
        assert!(r.overlaps(ip("10.65.0.0"), ip("255.255.255.0")));
        assert!(r.overlaps(ip("10.0.0.0"), ip("255.0.0.0")));
        assert!(r.overlaps(ip("10.65.0.1"), ip("255.255.255.255")));
        assert!(!r.overlaps(ip("10.66.0.0"), ip("255.255.0.0")));
        assert!(!r.overlaps(ip("10.64.0.0"), ip("255.255.255.0")));
        assert!(!r.overlaps(ip("192.168.0.0"), ip("255.255.0.0")));
    }
}
