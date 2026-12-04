//! What this machine's own network already uses, so sessions keep out of
//! it. A session's host address in a range the machine already routes
//! takes that address from the real network: on an AWS test whose network
//! was the sessions' range, the host took the router's address for a
//! session's link and lost its way to the internet.
//!
//! The parsers are plain functions of text, so they are tested on any
//! system; only [`read`] looks at the machine, and only Linux has what it
//! reads.

use std::fmt;
use std::mem::discriminant;
use std::net::Ipv4Addr;
use std::time::Duration;

use crate::net::SessionRange;
use crate::runner::{HostCommand, Runner};

pub const ROUTES: &str = "/proc/net/route";

/// The interfaces 6529 AI makes: sessions' veths, Firecracker's taps and
/// the proxy's dummy interface. A run that ended badly can leave them,
/// and what is on them is the sessions' own, so it never counts against
/// a range.
const OURS: [&str; 3] = ["v6529h", "fc6529t", "ai6529"];

fn ours(iface: &str) -> bool {
    OURS.iter().any(|p| iface.starts_with(p))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub iface: String,
    pub dest: Ipv4Addr,
    pub mask: Ipv4Addr,
    /// 0.0.0.0 for a network reached directly.
    pub gateway: Ipv4Addr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub iface: String,
    pub addr: Ipv4Addr,
}

/// This machine's IPv4 routes and addresses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostNetwork {
    pub routes: Vec<Route>,
    pub addresses: Vec<Address>,
}

/// One way a range would take what the machine's network uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clash {
    Route { dest: Ipv4Addr, prefix: u32, iface: String },
    Gateway { gateway: Ipv4Addr, iface: String },
    Address { addr: Ipv4Addr, iface: String },
}

impl fmt::Display for Clash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Clash::Route { dest, prefix, iface } => write!(f, "overlaps the route to {dest}/{prefix} on {iface}"),
            Clash::Gateway { gateway, iface } => write!(f, "contains the gateway {gateway} on {iface}"),
            Clash::Address { addr, iface } => write!(f, "contains this machine's address {addr} on {iface}"),
        }
    }
}

impl HostNetwork {
    /// Everything in this machine's network that `range` would take. A
    /// range is free when this is empty.
    pub fn clashes(&self, range: SessionRange) -> Vec<Clash> {
        let routes = || self.routes.iter().filter(|r| !ours(&r.iface));
        let mut found = Vec::new();
        // A default route overlaps every range; only its gateway counts.
        for r in routes().filter(|r| !r.mask.is_unspecified() && range.overlaps(r.dest, r.mask)) {
            found.push(Clash::Route { dest: r.dest, prefix: r.mask.to_bits().count_ones(), iface: r.iface.clone() });
        }
        for r in routes().filter(|r| !r.gateway.is_unspecified() && range.contains(r.gateway)) {
            found.push(Clash::Gateway { gateway: r.gateway, iface: r.iface.clone() });
        }
        // An address can have no route of its own in the main table, as a
        // /32 on some clouds does, so addresses are checked too.
        for a in self.addresses.iter().filter(|a| !ours(&a.iface) && range.contains(a.addr)) {
            found.push(Clash::Address { addr: a.addr, iface: a.iface.clone() });
        }
        // The same gateway or route often appears twice, at two metrics.
        let mut unique: Vec<Clash> = Vec::new();
        for c in found {
            if !unique.contains(&c) {
                unique.push(c);
            }
        }
        unique
    }
}

/// "a", "a and b", "a, b and c".
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The first clash of each kind, which says why in one short line, and
/// how many more there are.
fn describe(clashes: &[Clash]) -> String {
    let mut shown: Vec<&Clash> = Vec::new();
    for c in clashes {
        if !shown.iter().any(|s| discriminant(*s) == discriminant(c)) {
            shown.push(c);
        }
    }
    let text = and_list(&shown.iter().map(|c| c.to_string()).collect::<Vec<_>>());
    match clashes.len() - shown.len() {
        0 => text,
        more => format!("{text} (and {more} more)"),
    }
}

/// The range sessions take, and the ranges passed over on the way to it,
/// each with why, for the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub range: SessionRange,
    pub passed_over: Vec<String>,
}

/// The configured range if this machine's network leaves it free; with
/// none configured, the first of [`SessionRange::CANDIDATES`] it leaves
/// free.
pub fn choose(configured: Option<SessionRange>, host: &HostNetwork) -> Result<Chosen, String> {
    if let Some(range) = configured {
        let clashes = host.clashes(range);
        if clashes.is_empty() {
            return Ok(Chosen { range, passed_over: Vec::new() });
        }
        return Err(format!("session_network {range} {}; choose another /16", describe(&clashes)));
    }
    let mut passed_over = Vec::new();
    for range in SessionRange::CANDIDATES {
        let clashes = host.clashes(range);
        if clashes.is_empty() {
            return Ok(Chosen { range, passed_over });
        }
        passed_over.push(format!("{range} {}", describe(&clashes)));
    }
    Err(format!(
        "this machine's network leaves no session range free: {}; set session_network to a /16 it doesn't use",
        passed_over.join("; ")
    ))
}

/// An address as /proc/net/route prints it: the 32-bit number in this
/// machine's byte order, in hex, so 10.65.0.1 is 0100410A on x86 and Arm.
fn proc_addr(hex: &str) -> Option<Ipv4Addr> {
    let n = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 8)?;
    Some(Ipv4Addr::from(n.to_ne_bytes()))
}

/// Parses /proc/net/route: a header that names the columns, then a route
/// per line.
pub fn parse_routes(text: &str) -> Result<Vec<Route>, String> {
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().unwrap_or_default().split_whitespace().collect();
    let column = |name: &str| header.iter().position(|h| *h == name).ok_or_else(|| format!("no {name} column"));
    let (iface, dest, gateway, mask) = (column("Iface")?, column("Destination")?, column("Gateway")?, column("Mask")?);
    let mut routes = Vec::new();
    for (i, line) in lines.enumerate() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.is_empty() {
            continue;
        }
        let at = i + 2;
        let field = |c: usize| fields.get(c).copied().ok_or_else(|| format!("line {at} has too few columns"));
        let addr =
            |c: usize| field(c).and_then(|f| proc_addr(f).ok_or_else(|| format!("line {at}: {f:?} is not an address")));
        routes.push(Route {
            iface: field(iface)?.to_string(),
            dest: addr(dest)?,
            mask: addr(mask)?,
            gateway: addr(gateway)?,
        });
    }
    Ok(routes)
}

/// Parses `ip -o -4 addr show`, an address per line:
/// `2: eth0    inet 10.0.0.5/24 brd 10.0.0.255 scope global eth0\ ...`.
pub fn parse_addresses(text: &str) -> Result<Vec<Address>, String> {
    let mut addresses = Vec::new();
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(at) = words.iter().position(|w| *w == "inet") else { continue };
        let (Some(name), Some(cidr)) = (words.get(1).filter(|_| at >= 2), words.get(at + 1)) else {
            return Err(format!("cannot read {line:?}"));
        };
        // A veth can show as name@peer.
        let iface = name.split('@').next().unwrap_or(name);
        let addr = cidr.split('/').next().unwrap_or(cidr);
        let addr = addr.parse().map_err(|_| format!("{addr:?} in {line:?} is not an address"))?;
        addresses.push(Address { iface: iface.to_string(), addr });
    }
    Ok(addresses)
}

/// Reads this machine's routes and addresses. Linux only: elsewhere
/// there is no /proc/net/route, and no sessions either.
pub async fn read(runner: &dyn Runner) -> Result<HostNetwork, String> {
    let text = tokio::fs::read_to_string(ROUTES).await.map_err(|e| format!("cannot read {ROUTES}: {e}"))?;
    let routes = parse_routes(&text).map_err(|e| format!("{ROUTES}: {e}"))?;
    // Reading addresses needs no root, so this goes without the
    // privileged prefix.
    let cmd = HostCommand::new("ip", ["-o", "-4", "addr", "show"]);
    let line = cmd.shell_line();
    let out =
        runner.run(&cmd, b"", Some(Duration::from_secs(10))).await.map_err(|e| format!("cannot run {line}: {e}"))?;
    if !out.success() {
        return Err(format!("{line} failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let addresses = parse_addresses(&String::from_utf8_lossy(&out.stdout)).map_err(|e| format!("{line}: {e}"))?;
    Ok(HostNetwork { routes, addresses })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;
    use crate::net::{SessionNet, DEFAULT_PROXY};
    use crate::privileged::PROXY_IFACE;

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }

    fn range(s: &str) -> SessionRange {
        s.parse().unwrap()
    }

    /// A route to `cidr` on `iface`, through `via` unless it is 0.0.0.0.
    fn route(iface: &str, cidr: &str, via: &str) -> Route {
        let (dest, prefix) = cidr.split_once('/').unwrap();
        let prefix: u32 = prefix.parse().unwrap();
        let mask = Ipv4Addr::from_bits(u32::MAX.checked_shl(32 - prefix).unwrap_or(0));
        Route { iface: iface.into(), dest: ip(dest), mask, gateway: ip(via) }
    }

    fn address(iface: &str, addr: &str) -> Address {
        Address { iface: iface.into(), addr: ip(addr) }
    }

    /// The AWS test machine: its subnet was 10.65.0.0/24 inside a
    /// 10.65.0.0/16 VPC, with the router on 10.65.0.1.
    fn aws() -> HostNetwork {
        HostNetwork {
            routes: parse_routes(&fixtures::read("route-aws.txt")).unwrap(),
            addresses: parse_addresses(&fixtures::read("addr-aws.txt")).unwrap(),
        }
    }

    #[test]
    fn the_aws_routes_and_addresses_parse() {
        let host = aws();
        assert_eq!(
            host.routes,
            [
                route("enp39s0", "0.0.0.0/0", "10.65.0.1"),
                route("enp39s0", "10.65.0.0/24", "0.0.0.0"),
                route("enp39s0", "10.65.0.1/32", "0.0.0.0"),
                route("enp39s0", "10.65.0.2/32", "0.0.0.0"),
            ]
        );
        assert_eq!(host.addresses, [address("lo", "127.0.0.1"), address("enp39s0", "10.65.0.12")]);
    }

    #[test]
    fn the_aws_network_refuses_its_own_range_and_takes_the_next() {
        let host = aws();
        let e = choose(Some(SessionRange::DEFAULT), &host).unwrap_err();
        assert_eq!(
            e,
            "session_network 10.65.0.0/16 overlaps the route to 10.65.0.0/24 on enp39s0, contains the gateway \
             10.65.0.1 on enp39s0 and contains this machine's address 10.65.0.12 on enp39s0 (and 2 more); \
             choose another /16"
        );
        let chosen = choose(None, &host).unwrap();
        assert_eq!(chosen.range, range("10.165.0.0/16"));
        assert_eq!(chosen.passed_over.len(), 1);
        assert!(chosen.passed_over[0].starts_with("10.65.0.0/16 overlaps the route to 10.65.0.0/24"));
        // A range it leaves free is taken as configured.
        let free = choose(Some(range("192.168.0.0/16")), &host).unwrap();
        assert_eq!(free, Chosen { range: range("192.168.0.0/16"), passed_over: Vec::new() });
    }

    #[test]
    fn our_own_leftover_interfaces_are_ignored() {
        // A home machine on 192.168.1.0/24 with Docker, after a run that
        // left a veth, a tap and the proxy's dummy interface behind.
        let host = HostNetwork {
            routes: parse_routes(&fixtures::read("route-home.txt")).unwrap(),
            addresses: parse_addresses(&fixtures::read("addr-home.txt")).unwrap(),
        };
        assert_eq!(host.routes.len(), 5);
        assert!(host.addresses.contains(&address("v6529h0", "10.65.0.1")), "the veth's peer is cut off");
        assert!(host.addresses.contains(&address(PROXY_IFACE, "10.65.255.254")));
        assert_eq!(host.clashes(SessionRange::DEFAULT), []);
        assert_eq!(choose(None, &host).unwrap(), Chosen { range: SessionRange::DEFAULT, passed_over: Vec::new() });
        // Docker's network still counts.
        let docker = choose(Some(range("172.17.0.0/16")), &host).unwrap_err();
        assert!(docker.contains("overlaps the route to 172.17.0.0/16 on docker0"), "{docker}");
        // Every name 6529 AI gives an interface is one it ignores.
        let n = SessionNet::for_index(SessionRange::DEFAULT, 16382, DEFAULT_PROXY);
        assert!([n.veth_host(), n.tap(), PROXY_IFACE.to_string()].iter().all(|i| ours(i)));
        assert!(!ours("eth0") && !ours("veth1234") && !ours("docker0"));
    }

    #[test]
    fn routes_gateways_and_addresses_each_clash() {
        let r = range("10.165.0.0/16");
        let only = |routes: Vec<Route>, addresses: Vec<Address>| HostNetwork { routes, addresses }.clashes(r);
        // A wider network around the range, and a narrower one inside it.
        assert_eq!(
            only(vec![route("tun0", "10.0.0.0/8", "0.0.0.0")], vec![]),
            [Clash::Route { dest: ip("10.0.0.0"), prefix: 8, iface: "tun0".into() }]
        );
        assert_eq!(only(vec![route("eth0", "10.165.9.0/24", "0.0.0.0")], vec![]).len(), 1);
        // A default route alone takes nothing; its gateway inside does.
        assert_eq!(only(vec![route("eth0", "0.0.0.0/0", "192.168.1.1")], vec![]), []);
        assert_eq!(
            only(vec![route("eth0", "0.0.0.0/0", "10.165.7.1")], vec![]),
            [Clash::Gateway { gateway: ip("10.165.7.1"), iface: "eth0".into() }]
        );
        // An address with no route of its own, as a /32 on a cloud.
        assert_eq!(
            only(vec![], vec![address("ens4", "10.165.0.5")]),
            [Clash::Address { addr: ip("10.165.0.5"), iface: "ens4".into() }]
        );
        // Neighbours are free.
        let near = vec![route("eth0", "10.164.0.0/16", "0.0.0.0"), route("eth0", "10.166.0.0/15", "10.166.0.1")];
        assert_eq!(only(near, vec![address("eth0", "10.166.0.9")]), []);
        // The same default route at two metrics is one clash.
        let twice = vec![route("eth0", "0.0.0.0/0", "10.165.0.1"), route("eth0", "0.0.0.0/0", "10.165.0.1")];
        assert_eq!(only(twice, vec![]).len(), 1);
    }

    #[test]
    fn ranges_are_tried_in_order() {
        assert_eq!(
            SessionRange::CANDIDATES.map(|r| r.to_string()),
            ["10.65.0.0/16", "10.165.0.0/16", "172.30.0.0/16", "100.100.0.0/16"]
        );
        // A VPN that routes all of 10/8 and a Docker network on 172.30
        // leave only the last.
        let mut host = HostNetwork {
            routes: vec![route("tun0", "10.0.0.0/8", "0.0.0.0"), route("br-1a2b", "172.30.0.0/16", "0.0.0.0")],
            addresses: vec![],
        };
        let chosen = choose(None, &host).unwrap();
        assert_eq!(chosen.range, range("100.100.0.0/16"));
        assert_eq!(chosen.passed_over.len(), 3);
        assert!(chosen.passed_over[2].starts_with("172.30.0.0/16 overlaps the route to 172.30.0.0/16 on br-1a2b"));
        // With carrier-grade NAT on the uplink too, none is left.
        host.routes.push(route("wwan0", "100.64.0.0/10", "0.0.0.0"));
        let e = choose(None, &host).unwrap_err();
        assert!(e.starts_with("this machine's network leaves no session range free: 10.65.0.0/16 overlaps"), "{e}");
        assert!(e.contains("; 100.100.0.0/16 overlaps the route to 100.64.0.0/10 on wwan0;"), "{e}");
        assert!(e.ends_with("set session_network to a /16 it doesn't use"), "{e}");
    }

    #[test]
    fn unreadable_text_is_an_error() {
        assert!(parse_routes("").unwrap_err().contains("no Iface column"));
        let header = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n";
        assert_eq!(parse_routes(header).unwrap(), []);
        let e = parse_routes(&format!("{header}eth0\t0000410A\n")).unwrap_err();
        assert_eq!(e, "line 2 has too few columns");
        let e = parse_routes(&format!("{header}eth0\t410A\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n")).unwrap_err();
        assert_eq!(e, "line 2: \"410A\" is not an address");
        // The kernel pads lines with spaces; they don't matter.
        let padded = format!("{header}eth0\t0000410A\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0      \n");
        assert_eq!(parse_routes(&padded).unwrap(), [route("eth0", "10.65.0.0/24", "0.0.0.0")]);

        assert!(parse_addresses("2: eth0    inet 10.65.0/24 scope global eth0").unwrap_err().contains("10.65.0"));
        assert!(parse_addresses("inet 10.65.0.1/24").is_err());
        // A point-to-point address has no prefix.
        let ptp = parse_addresses("6: ppp0    inet 10.64.64.1 peer 10.64.64.64/32 scope global ppp0").unwrap();
        assert_eq!(ptp, [address("ppp0", "10.64.64.1")]);
    }
}
