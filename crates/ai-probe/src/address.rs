//! Whether the machine reaches the internet from a public address.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

/// Whether the address this machine uses for internet traffic is a public one.
///
/// `probe()` doesn't call this: whether to look is the caller's choice, and
/// the answer belongs in `MachineProfile::public_address`. Connecting a UDP
/// socket sends no packet; it only asks the operating system which local
/// address a packet would leave from. The destinations are documentation
/// addresses, so nothing names a real host. A public address can still sit
/// behind a firewall that drops incoming connections; this does not test that.
pub fn check_public_address() -> Option<bool> {
    let routes = [
        local_address(SocketAddr::from(([0, 0, 0, 0], 0)), SocketAddr::from(([192, 0, 2, 1], 9))),
        local_address(
            SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
            SocketAddr::from((Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1), 9)),
        ),
    ];
    let found: Vec<IpAddr> = routes.into_iter().flatten().collect();
    if found.is_empty() {
        return None;
    }
    Some(found.into_iter().any(is_public))
}

fn local_address(bind: SocketAddr, destination: SocketAddr) -> Option<IpAddr> {
    let socket = UdpSocket::bind(bind).ok()?;
    socket.connect(destination).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// Reachable from anywhere on the internet: not private, shared, loopback,
/// link-local, documentation or otherwise reserved space.
pub(crate) fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_public_v4(v4),
            None => is_public_v6(v6),
        },
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || a == 0
        // Carrier-grade NAT: the ISP shares one public address among many homes.
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || ip.is_documentation()
        || (a == 198 && (18..20).contains(&b))
        || a >= 240)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let [s0, s1, ..] = ip.segments();
    // Only 2000::/3 is global unicast.
    (s0 & 0xe000) == 0x2000
        // Documentation.
        && !(s0 == 0x2001 && s1 == 0x0db8)
        // Teredo tunnels, which reach the internet through a relay.
        && !(s0 == 0x2001 && s1 == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn public(s: &str) -> bool {
        is_public(s.parse().unwrap())
    }

    #[test]
    fn public_addresses() {
        assert!(public("1.1.1.1"));
        assert!(public("8.8.8.8"));
        assert!(public("2606:4700:4700::1111"));
        assert!(public("::ffff:1.1.1.1"));
    }

    #[test]
    fn addresses_that_are_not_public() {
        for s in [
            "10.0.0.5",
            "172.31.4.9",
            "192.168.1.20",
            "100.64.0.1",
            "100.127.255.1",
            "127.0.0.1",
            "169.254.169.254",
            "0.0.0.0",
            "192.0.2.1",
            "198.18.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::1",
            "fe80::1",
            "fd00:ec2::254",
            "2001:db8::1",
            "2001:0:4136:e378::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!public(s), "{s}");
        }
    }
}
