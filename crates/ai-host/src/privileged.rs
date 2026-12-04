//! The commands that need root, for network devices, the firewall, loop
//! mounts and cgroups. Each function returns the commands; none runs
//! anything. Backends put them into their plans, and an operator can read
//! them.
//!
//! A service that doesn't run as root runs them through
//! `privileged_prefix`, such as `["sudo", "-n"]`. The sudo rule then names
//! these programs: `ip`, `nft`, `sysctl`, `mount`, `umount`, `mkdir`,
//! `rmdir` and `sh` (for cgroup files), and `runsc`, which
//! [`crate::gvisor`] runs as root too. That is not all the offers need.
//! Restoring a checkpoint sets file owners from inside the service's own
//! process ([`crate::workspace::restore`]), which needs root, so a restore
//! fails without it. A checkpoint reads the workspace from that process
//! too, so it fails on a file the session made unreadable to the service's
//! user. No test runs the offers through a prefix.

use std::net::SocketAddrV4;

use crate::net::SessionNet;
use crate::runner::{HostCommand, Step};
use crate::spec::Limits;

pub const NFT_TABLE: &str = "ai6529";
pub const PROXY_IFACE: &str = "ai6529-proxy";
const VETH_PREFIX: &str = "v6529h";
const TAP_PREFIX: &str = "fc6529t";
pub const CGROUP_ROOT: &str = "/sys/fs/cgroup/ai6529";

fn ip<const N: usize>(args: [&str; N]) -> HostCommand {
    HostCommand::privileged("ip", args)
}

fn nft<const N: usize>(args: [&str; N]) -> HostCommand {
    HostCommand::privileged("nft", args)
}

/// The firewall every session's link passes through. Sessions are let in
/// by adding their (interface, guest address) pair to the `sessions` set,
/// so a guest that forges another session's source address is refused
/// before the proxy, which identifies sessions by that address, sees it.
/// Everything else from a session's link is rejected at once, so a tool
/// that ignores the proxy fails fast instead of hanging.
///
/// A packet for an address beyond the host never reaches the input chain,
/// and with forwarding off, as on most hosts, the kernel drops it without
/// a word, so a connection to the internet would hang until it timed out.
/// So the prerouting chain sends every packet from a session's link to the
/// proxy's address, keeping its port. The input chain then rejects it,
/// unless it is for the proxy's port, where the proxy answers as at its
/// own address. Forwarding stays off.
pub fn firewall_ruleset(proxy: SocketAddrV4) -> String {
    let (addr, port) = (proxy.ip(), proxy.port());
    let mut rules = String::new();
    for prefix in [VETH_PREFIX, TAP_PREFIX] {
        // Replies to connections the host opened, such as a published
        // port's forwarder or a health check, are the only other traffic in.
        rules.push_str(&format!("    iifname \"{prefix}*\" ct state established,related accept\n"));
    }
    rules.push_str(&format!("    iifname . ip saddr @sessions ip daddr {addr} tcp dport {port} accept\n")); // scrub-check: allow(at-handle): an nftables set, not a handle
    for prefix in [VETH_PREFIX, TAP_PREFIX] {
        rules.push_str(&format!("    iifname \"{prefix}*\" meta l4proto tcp reject with tcp reset\n"));
        rules.push_str(&format!("    iifname \"{prefix}*\" reject\n"));
    }
    // The proxy's address is for sessions only, not for a neighbour on the
    // provider's network that routes the sessions' range here.
    rules.push_str(&format!("    ip daddr {addr} iifname != \"lo\" drop\n"));
    let mut prerouting = String::new();
    for prefix in [VETH_PREFIX, TAP_PREFIX] {
        prerouting.push_str(&format!("    iifname \"{prefix}*\" ip daddr != {addr} dnat ip to {addr}\n"));
    }
    let mut forward = String::new();
    for prefix in [VETH_PREFIX, TAP_PREFIX] {
        forward.push_str(&format!("    iifname \"{prefix}*\" reject\n"));
        forward.push_str(&format!("    oifname \"{prefix}*\" reject\n"));
    }
    // Declaring the table before deleting it makes the delete safe on a
    // host that has never had it, so the file can be loaded again and again.
    format!(
        "table inet {NFT_TABLE}\n\
         delete table inet {NFT_TABLE}\n\
         table inet {NFT_TABLE} {{\n\
         \x20 set sessions {{\n\
         \x20   type ifname . ipv4_addr\n\
         \x20 }}\n\
         \x20 chain prerouting {{\n\
         \x20   type nat hook prerouting priority dstnat; policy accept;\n\
         {prerouting}\
         \x20 }}\n\
         \x20 chain input {{\n\
         \x20   type filter hook input priority filter; policy accept;\n\
         {rules}\
         \x20 }}\n\
         \x20 chain forward {{\n\
         \x20   type filter hook forward priority filter; policy accept;\n\
         {forward}\
         \x20 }}\n\
         }}\n"
    )
}

/// Once per host: the proxy's own address on a dummy interface, and the
/// firewall. `ruleset_path` is where the ruleset file is written.
pub fn host_up(proxy: SocketAddrV4, ruleset_path: &str) -> Vec<Step> {
    let cidr = format!("{}/32", proxy.ip());
    vec![
        Step::try_run(ip(["link", "add", PROXY_IFACE, "type", "dummy"])),
        // A run that ended badly can leave the interface with the proxy's
        // address in another range, which would shadow that address on
        // the machine's network.
        Step::try_run(ip(["addr", "flush", "dev", PROXY_IFACE])),
        Step::try_run(ip(["addr", "add", &cidr, "dev", PROXY_IFACE])),
        Step::run(ip(["link", "set", PROXY_IFACE, "up"])),
        Step::WriteFile { path: ruleset_path.to_string(), contents: firewall_ruleset(proxy) },
        Step::run(nft(["-f", ruleset_path])),
    ]
}

pub fn host_down() -> Vec<Step> {
    vec![Step::try_run(nft(["delete", "table", "inet", NFT_TABLE])), Step::try_run(ip(["link", "del", PROXY_IFACE]))]
}

fn session_element(iface: &str, net: &SessionNet) -> String {
    format!("{{ \"{iface}\" . {} }}", net.guest_ip)
}

fn disable_ipv6(iface: &str) -> Step {
    // A kernel without IPv6 has no such setting, and then there is nothing
    // to disable.
    Step::try_run(HostCommand::privileged("sysctl", ["-q", "-w", &format!("net.ipv6.conf.{iface}.disable_ipv6=1")]))
}

/// gVisor: a network namespace whose one interface is the guest end of a
/// veth pair. runsc's netstack takes its address and route from there.
pub fn netns_up(net: &SessionNet) -> Vec<Step> {
    let (ns, host, guest) = (net.netns(), net.veth_host(), net.veth_guest());
    let host_cidr = format!("{}/30", net.host_ip);
    let guest_cidr = format!("{}/30", net.guest_ip);
    let gw = net.host_ip.to_string();
    let element = session_element(&host, net);
    vec![
        Step::run(ip(["netns", "add", &ns])),
        Step::run(ip(["link", "add", &host, "type", "veth", "peer", "name", &guest])),
        Step::run(ip(["link", "set", &guest, "netns", &ns])),
        disable_ipv6(&host),
        Step::run(ip(["addr", "add", &host_cidr, "dev", &host])),
        Step::run(ip(["link", "set", &host, "up"])),
        Step::run(ip(["-n", &ns, "addr", "add", &guest_cidr, "dev", &guest])),
        Step::run(ip(["-n", &ns, "link", "set", &guest, "up"])),
        Step::run(ip(["-n", &ns, "link", "set", "lo", "up"])),
        // A default route, so traffic not for the proxy reaches the
        // firewall and is rejected at once rather than finding no route.
        Step::run(ip(["-n", &ns, "route", "add", "default", "via", &gw])),
        Step::run(nft(["add", "element", "inet", NFT_TABLE, "sessions", &element])),
    ]
}

pub fn netns_down(net: &SessionNet) -> Vec<Step> {
    let element = session_element(&net.veth_host(), net);
    vec![
        Step::try_run(nft(["delete", "element", "inet", NFT_TABLE, "sessions", &element])),
        // Deleting the namespace deletes the veth pair with it.
        Step::try_run(ip(["netns", "del", &net.netns()])),
        Step::try_run(ip(["link", "del", &net.veth_host()])),
    ]
}

/// Firecracker: a tap device. The guest's kernel takes its address from
/// the boot arguments.
pub fn tap_up(net: &SessionNet) -> Vec<Step> {
    tap_up_owned(net, None)
}

/// A tap device that a jailed Firecracker, which runs as `owner` and
/// group `owner`, may open.
pub fn tap_up_owned(net: &SessionNet, owner: Option<u32>) -> Vec<Step> {
    let tap = net.tap();
    let mut steps = vec![tap_add(&tap, owner)];
    steps.extend(tap_session_side(&tap, net));
    steps
}

fn tap_add(tap: &str, owner: Option<u32>) -> Step {
    match owner {
        Some(id) => {
            let id = id.to_string();
            Step::run(ip(["tuntap", "add", "dev", tap, "mode", "tap", "user", &id, "group", &id]))
        }
        None => Step::run(ip(["tuntap", "add", "dev", tap, "mode", "tap"])),
    }
}

/// The host's end of a session's link on `tap`: its address, the device
/// up, and the session let through the firewall.
fn tap_session_side(tap: &str, net: &SessionNet) -> Vec<Step> {
    let cidr = format!("{}/30", net.host_ip);
    let element = session_element(tap, net);
    vec![
        disable_ipv6(tap),
        Step::run(ip(["addr", "add", &cidr, "dev", tap])),
        Step::run(ip(["link", "set", tap, "up"])),
        Step::run(nft(["add", "element", "inet", NFT_TABLE, "sessions", &element])),
    ]
}

/// A tap device of no session's, for a VM that is a template or waits in
/// the warm pool: no address, down, and outside the firewall's set, so
/// nothing from it reaches the proxy.
pub fn spare_tap_up(tap: &str, owner: Option<u32>) -> Vec<Step> {
    vec![Step::try_run(ip(["link", "del", tap])), tap_add(tap, owner), disable_ipv6(tap)]
}

pub fn spare_tap_down(tap: &str) -> Vec<Step> {
    vec![Step::try_run(ip(["link", "del", tap]))]
}

/// Gives a session the spare tap device its VM from the warm pool holds
/// open: the session's own device goes, and the spare takes its name,
/// address and place in the firewall's set.
pub fn tap_take_over(spare: &str, net: &SessionNet) -> Vec<Step> {
    let tap = net.tap();
    let mut steps = tap_down(net);
    steps.push(Step::run(ip(["link", "set", "dev", spare, "down"])));
    steps.push(Step::run(ip(["link", "set", "dev", spare, "name", &tap])));
    steps.extend(tap_session_side(&tap, net));
    steps
}

pub fn tap_down(net: &SessionNet) -> Vec<Step> {
    let element = session_element(&net.tap(), net);
    vec![
        Step::try_run(nft(["delete", "element", "inet", NFT_TABLE, "sessions", &element])),
        Step::try_run(ip(["link", "del", &net.tap()])),
    ]
}

/// gVisor's workspace: the session's ext4 image, so the disk limit is the
/// file system's size and nothing can grow past it.
pub fn mount_workspace(image: &str, mount_point: &str) -> Vec<Step> {
    vec![Step::run(HostCommand::privileged("mount", ["-o", "loop,nosuid,nodev", image, mount_point]))]
}

pub fn unmount_workspace(mount_point: &str) -> Vec<Step> {
    vec![Step::try_run(HostCommand::privileged("umount", [mount_point]))]
}

fn write_cgroup(path: String, value: String) -> Step {
    // `sh -c` with the value and path as arguments, never spliced into the
    // script, so nothing in them is read as shell.
    Step::run(HostCommand::privileged("sh", ["-c", "printf '%s' \"$1\" > \"$2\"", "sh", &value, &path]))
}

/// A cgroup for a Firecracker process: the VM's CPU share, its memory plus
/// the VMM's own overhead, and the VMM's threads. Processes inside the
/// guest are counted by the guest, from the `ai6529.pids` boot argument.
pub fn cgroup_up(name: &str, limits: &Limits) -> Vec<Step> {
    let dir = format!("{CGROUP_ROOT}/{name}");
    let (quota, period) = crate::jailer::cpu_max(limits);
    // Firecracker's VMM takes a few tens of MiB beyond guest memory.
    let memory = crate::jailer::vm_memory_max(limits);
    let mut steps = cgroup_parent_up();
    steps.extend([
        Step::run(HostCommand::privileged("mkdir", ["-p", &dir])),
        write_cgroup(format!("{dir}/cpu.max"), format!("{quota} {period}")),
        write_cgroup(format!("{dir}/memory.max"), memory.to_string()),
        write_cgroup(format!("{dir}/memory.swap.max"), "0".into()),
        write_cgroup(format!("{dir}/pids.max"), crate::jailer::vm_threads(limits).to_string()),
    ]);
    steps
}

/// The cgroup every session's cgroup is made in, with the controllers
/// they need. Firecracker's jailer makes a VM's own cgroup in it.
pub fn cgroup_parent_up() -> Vec<Step> {
    // A controller reaches a cgroup only through every level above it, and
    // systemd turns on at the root only what its own units use, which
    // often leaves out cpu.
    vec![
        write_cgroup("/sys/fs/cgroup/cgroup.subtree_control".into(), "+cpu +memory +pids".into()),
        Step::run(HostCommand::privileged("mkdir", ["-p", CGROUP_ROOT])),
        write_cgroup(format!("{CGROUP_ROOT}/cgroup.subtree_control"), "+cpu +memory +pids".into()),
    ]
}

/// Sets a VM's CPU and process limits to a session's: for a VM from the
/// warm pool, whose memory was the template's and is the same.
pub fn cgroup_limits(name: &str, limits: &Limits) -> Vec<Step> {
    let dir = format!("{CGROUP_ROOT}/{name}");
    let (quota, period) = crate::jailer::cpu_max(limits);
    vec![
        write_cgroup(format!("{dir}/cpu.max"), format!("{quota} {period}")),
        write_cgroup(format!("{dir}/pids.max"), crate::jailer::vm_threads(limits).to_string()),
    ]
}

/// Lifts a session's memory limit while Firecracker writes its paused VM's
/// memory to a file: that file's page cache counts against the cgroup,
/// beside the guest's memory, and would get the VM killed half saved.
pub fn cgroup_memory_unlimited(name: &str) -> Vec<Step> {
    vec![write_cgroup(format!("{CGROUP_ROOT}/{name}/memory.max"), "max".into())]
}

/// Puts a session's memory limit back, as [`cgroup_up`] sets it.
pub fn cgroup_memory_limit(name: &str, limits: &Limits) -> Vec<Step> {
    vec![write_cgroup(format!("{CGROUP_ROOT}/{name}/memory.max"), crate::jailer::vm_memory_max(limits).to_string())]
}

/// Kills every process in a VM's cgroup at once, which ends a jailed
/// Firecracker and anything left in its PID namespace. Linux 5.14 and
/// later.
pub fn cgroup_kill(name: &str) -> Vec<Step> {
    vec![Step::try_run(HostCommand::privileged(
        "sh",
        ["-c", "printf '%s' \"$1\" > \"$2\"", "sh", "1", &format!("{CGROUP_ROOT}/{name}/cgroup.kill")],
    ))]
}

pub fn cgroup_join(name: &str, pid: u32) -> Vec<Step> {
    vec![write_cgroup(format!("{CGROUP_ROOT}/{name}/cgroup.procs"), pid.to_string())]
}

/// The CPU time a session's cgroup has used, in microseconds, from its
/// `cpu.stat`, which anyone may read. `None` when the cgroup isn't there.
pub fn cgroup_cpu_usage_us(name: &str) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("{CGROUP_ROOT}/{name}/cpu.stat")).ok()?;
    stat.lines().find_map(|l| l.strip_prefix("usage_usec ")).and_then(|v| v.trim().parse().ok())
}

pub fn cgroup_down(name: &str) -> Vec<Step> {
    vec![Step::try_run(HostCommand::privileged("rmdir", [format!("{CGROUP_ROOT}/{name}")]))]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{SessionRange, DEFAULT_PROXY};
    use crate::runner::to_shell;

    #[test]
    fn every_step_here_is_privileged_or_a_ruleset_file() {
        let net = SessionNet::for_index(SessionRange::DEFAULT, 3, DEFAULT_PROXY);
        let limits = Limits { cpu_millis: 1500, memory_bytes: 1 << 30, disk_bytes: 1 << 30, pids: 256 };
        let all = [
            host_up(DEFAULT_PROXY, "/run/ai6529.nft"),
            host_down(),
            netns_up(&net),
            netns_down(&net),
            tap_up(&net),
            tap_up_owned(&net, Some(6_529_003)),
            tap_down(&net),
            spare_tap_up("fc6529p1", Some(7)),
            spare_tap_down("fc6529p1"),
            tap_take_over("fc6529p1", &net),
            cgroup_limits("s1", &limits),
            cgroup_kill("s1"),
            mount_workspace("/w.ext4", "/w"),
            unmount_workspace("/w"),
            cgroup_up("s1", &limits),
            cgroup_join("s1", 42),
            cgroup_down("s1"),
        ];
        for step in all.iter().flatten() {
            assert!(step.is_privileged() || matches!(step, Step::WriteFile { .. }), "{step:?}");
        }
    }

    #[test]
    fn netns_plan_matches_the_fixture() {
        let net = SessionNet::for_index(SessionRange::DEFAULT, 3, DEFAULT_PROXY);
        let mut steps = netns_up(&net);
        steps.extend(netns_down(&net));
        crate::fixtures::check("netns-3.sh", &to_shell(&steps));
    }

    #[test]
    fn tap_and_cgroup_plans_match_the_fixture() {
        let net = SessionNet::for_index(SessionRange::DEFAULT, 3, DEFAULT_PROXY);
        let limits = Limits { cpu_millis: 1500, memory_bytes: 1 << 30, disk_bytes: 1 << 30, pids: 256 };
        let mut steps = tap_up(&net);
        steps.extend(cgroup_up("s1", &limits));
        steps.extend(cgroup_join("s1", 4242));
        steps.extend(cgroup_down("s1"));
        steps.extend(tap_down(&net));
        crate::fixtures::check("tap-3.sh", &to_shell(&steps));
    }

    #[test]
    fn a_jailed_vms_tap_belongs_to_its_user_and_a_spare_takes_a_sessions_place() {
        let net = SessionNet::for_index(SessionRange::DEFAULT, 3, DEFAULT_PROXY);
        let owned = to_shell(&tap_up_owned(&net, Some(6_529_003)));
        assert!(owned.contains("ip tuntap add dev fc6529t3 mode tap user 6529003 group 6529003\n"), "{owned}");
        assert_eq!(to_shell(&tap_up_owned(&net, None)), to_shell(&tap_up(&net)));
        let spare = to_shell(&spare_tap_up("fc6529p1", None));
        assert!(!spare.contains("addr add") && !spare.contains("nft"), "{spare}");
        let taken = to_shell(&tap_take_over("fc6529p1", &net));
        let rename = taken.find("ip link set dev fc6529p1 name fc6529t3").expect("a rename");
        assert!(taken.find("ip link del fc6529t3").unwrap() < rename, "{taken}");
        assert!(rename < taken.find("ip addr add 10.65.0.13/30 dev fc6529t3").unwrap(), "{taken}");
        assert!(taken.ends_with("sessions '{ \"fc6529t3\" . 10.65.0.14 }'\n"), "{taken}");
    }

    #[test]
    fn the_proxy_interface_keeps_only_this_runs_address() {
        let proxy = SessionRange::CANDIDATES[1].proxy();
        let shell = to_shell(&host_up(proxy, "/run/ai6529.nft"));
        let flush = shell.find("ip addr flush dev ai6529-proxy").expect("a flush");
        let add = shell.find("ip addr add 10.165.255.254/32 dev ai6529-proxy").expect("the address");
        assert!(flush < add, "{shell}");
    }

    #[test]
    fn the_ruleset_matches_the_fixture() {
        crate::fixtures::check("ai6529.nft", &firewall_ruleset(DEFAULT_PROXY));
    }
}
