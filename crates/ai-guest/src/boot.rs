//! The `ai6529.*` boot arguments the host puts on the kernel command line
//! (`ai_host::firecracker::boot_args` and `ai_host::vz::boot_args`). The
//! kernel passes arguments with a dot to no program, so the init reads them
//! from `/proc/cmdline`.

use std::net::SocketAddrV4;

use ai_host::agent::DEFAULT_PORT;

/// How the guest ends the VM.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Halt {
    /// A reboot, which ends Firecracker under its `reboot=k`.
    #[default]
    Reboot,
    /// A power-off, which ends a VM of Apple's Virtualization framework.
    PowerOff,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootArgs {
    /// The workspace's block device.
    pub workspace: String,
    /// The most processes and threads the session's cgroup may hold.
    pub pids: u32,
    /// The internet access proxy's URL, for the agent's own environment.
    /// Each command gets its environment from the host.
    pub proxy: Option<String>,
    /// The vsock port the agent listens on.
    pub agent_port: u32,
    /// The host's vsock port the guest's connections to the proxy go to,
    /// in a VM that has no network device. Set, the init gives the
    /// loopback device the proxy's address, and the agent listens there
    /// and carries each connection to this port.
    pub egress_port: Option<u32>,
    /// The owner of the workspace's root when the init formats it: set,
    /// the init makes an ext4 file system on a workspace device that holds
    /// only zeros, as a new one from the host does.
    pub format_owner: Option<(u32, u32)>,
    pub halt: Halt,
    /// `ai6529.template=1`: the guest boots for no session yet, as the
    /// template the host snapshots and restores each new session from.
    /// The init mounts no workspace and makes no session cgroup; the
    /// agent waits for [`ai_host::agent::AgentOp::Adopt`], which does.
    pub template: bool,
}

impl Default for BootArgs {
    fn default() -> Self {
        BootArgs {
            workspace: "/dev/vdb".into(),
            pids: 512,
            proxy: None,
            agent_port: DEFAULT_PORT,
            egress_port: None,
            format_owner: None,
            halt: Halt::Reboot,
            template: false,
        }
    }
}

impl BootArgs {
    /// Reads a kernel command line. A value that doesn't parse keeps its
    /// default and comes back in the list of problems, for the console.
    pub fn parse(cmdline: &str) -> (BootArgs, Vec<String>) {
        let mut args = BootArgs::default();
        let mut problems = Vec::new();
        for word in cmdline.split_whitespace() {
            let Some((key, value)) = word.split_once('=') else { continue };
            let mut number = |what: &str| -> Option<u32> {
                match value.parse::<u32>() {
                    Ok(n) if n > 0 => Some(n),
                    _ => {
                        problems.push(format!("{key}={value} is not a {what}; keeping the default"));
                        None
                    }
                }
            };
            match key {
                "ai6529.workspace" if value.starts_with("/dev/") => args.workspace = value.to_string(),
                "ai6529.workspace" => problems.push(format!("{key}={value} is not a device under /dev")),
                "ai6529.pids" => args.pids = number("process count").unwrap_or(args.pids),
                "ai6529.agent_port" => args.agent_port = number("vsock port").unwrap_or(args.agent_port),
                "ai6529.egress_port" => args.egress_port = number("vsock port").or(args.egress_port),
                "ai6529.proxy" => args.proxy = Some(value.to_string()),
                "ai6529.format" => match owner(value) {
                    Some(o) => args.format_owner = Some(o),
                    None => problems.push(format!("{key}={value} is not UID:GID; the workspace is not formatted")),
                },
                "ai6529.template" => match value {
                    "1" => args.template = true,
                    "0" => args.template = false,
                    _ => problems.push(format!("{key}={value} is neither 1 nor 0; booting for a session")),
                },
                "ai6529.halt" => match value {
                    "reboot" => args.halt = Halt::Reboot,
                    "poweroff" => args.halt = Halt::PowerOff,
                    _ => problems.push(format!("{key}={value} is neither reboot nor poweroff; keeping reboot")),
                },
                _ => {}
            }
        }
        (args, problems)
    }

    /// The proxy's address, from its URL: where the agent listens for the
    /// guest's connections when `egress_port` is set.
    pub fn proxy_addr(&self) -> Option<SocketAddrV4> {
        let rest = self.proxy.as_deref()?.strip_prefix("http://")?;
        rest.trim_end_matches('/').parse().ok()
    }
}

fn owner(value: &str) -> Option<(u32, u32)> {
    let (uid, gid) = value.split_once(':')?;
    Some((uid.parse().ok()?, gid.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_hosts_boot_arguments() {
        // As ai_host::firecracker::boot_args writes them.
        let line = "console=ttyS0 reboot=k panic=1 pci=off ro root=/dev/vda rootfstype=ext4 init=/sbin/ai6529-init \
                    ip=10.65.0.14::10.65.0.13:255.255.255.252:work-1:eth0:off ai6529.workspace=/dev/vdb \
                    ai6529.pids=256 ai6529.proxy=http://10.65.255.254:3128 ai6529.agent_port=7000\n";
        let (args, problems) = BootArgs::parse(line);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(
            args,
            BootArgs {
                workspace: "/dev/vdb".into(),
                pids: 256,
                proxy: Some("http://10.65.255.254:3128".into()),
                agent_port: 7000,
                ..BootArgs::default()
            }
        );
        assert_eq!(args.halt, Halt::Reboot);
    }

    #[test]
    fn reads_a_vm_without_a_network_device() {
        // As ai_host::vz::boot_args writes them.
        let line = "console=hvc0 panic=1 ro root=/dev/vda rootfstype=ext4 init=/sbin/ai6529-init \
                    ai6529.workspace=/dev/vdb ai6529.pids=512 ai6529.proxy=http://10.65.255.254:3128 \
                    ai6529.agent_port=6529 ai6529.egress_port=3128 ai6529.format=1000:1000 ai6529.halt=poweroff";
        let (args, problems) = BootArgs::parse(line);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(args.egress_port, Some(3128));
        assert_eq!(args.format_owner, Some((1000, 1000)));
        assert_eq!(args.halt, Halt::PowerOff);
        assert_eq!(args.proxy_addr(), Some("10.65.255.254:3128".parse().unwrap()));
        assert!(!args.template);
    }

    #[test]
    fn reads_a_template_boot() {
        // As ai_host::template::boot_args writes them.
        let line = "console=ttyS0 reboot=k panic=1 pci=off init_on_free=1 ro root=/dev/vda rootfstype=ext4 \
                    init=/sbin/ai6529-init ai6529.template=1 ai6529.egress_port=3128 \
                    ai6529.proxy=http://10.65.255.254:3128 ai6529.agent_port=6529";
        let (args, problems) = BootArgs::parse(line);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(args.template);
        assert_eq!(args.egress_port, Some(3128));
        let (args, problems) = BootArgs::parse("ai6529.template=yes");
        assert!(!args.template);
        assert_eq!(problems.len(), 1, "{problems:?}");
    }

    #[test]
    fn a_bad_value_keeps_its_default_and_is_reported() {
        let (args, problems) = BootArgs::parse(
            "ai6529.pids=lots ai6529.agent_port=0 ai6529.workspace=vdb ai6529.format=me ai6529.halt=later \
             ai6529.egress_port=-1",
        );
        assert_eq!(args, BootArgs::default());
        assert_eq!(problems.len(), 6, "{problems:?}");
        assert!(problems[0].contains("ai6529.pids=lots"));
        assert!(problems[3].contains("not UID:GID"));
        let no_url = BootArgs { proxy: Some("socks5://10.65.255.254:1080".into()), ..BootArgs::default() };
        assert_eq!(no_url.proxy_addr(), None);
    }
}
