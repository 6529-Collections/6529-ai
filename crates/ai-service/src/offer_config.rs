//! The `[offers]` and `[guard]` sections of the service's config.
//!
//! A provider offers any of five things on any machine: inference, VMs
//! (agents' work sessions), hosting (agents' long-running apps), IPFS and
//! internet access. Each table gives its offer's settings. An offer is off
//! unless its table turns it on, or the page does (choices.rs); inference
//! is on when `[[serve]]` lists models. ai-probe only suggests: nothing here
//! refuses an offer because of the machine, only because of the operating
//! system, where a backend can't run at all.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};

use ai_egress::ProviderPolicy;
use ai_host::{GpuDevice, Limits, SessionRange};
use ai_types::{Offer, Os};
use serde::Deserialize;

const MIB: u64 = 1 << 20;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offers {
    #[serde(default)]
    pub inference: InferenceOffer,
    #[serde(default)]
    pub ipfs: IpfsOffer,
    #[serde(default)]
    pub vm: HostOffer,
    #[serde(default)]
    pub hosting: HostOffer,
    #[serde(default)]
    pub internet_access: InternetAccessOffer,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InferenceOffer {
    /// Left out, inference is on when `[[serve]]` lists models. `false`
    /// keeps the list but starts none of them.
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IpfsOffer {
    #[serde(default)]
    pub enabled: bool,
    /// Kubo's `ipfs` program. Left out, the first one on the PATH.
    pub kubo: Option<PathBuf>,
    /// The most the node may store, in GB. Pins past it are refused. Left
    /// out, 10, the limit Kubo itself sets in a new repository.
    #[serde(default = "default_storage_gb")]
    pub storage_gb: f64,
    /// Announce pinned content to the IPFS network. Off by default, because
    /// an announcement publishes this machine's address beside the CIDs it
    /// holds; at home that is the home's address.
    #[serde(default)]
    pub announce: bool,
    /// Multiaddrs to announce instead of the ones Kubo detects.
    #[serde(default)]
    pub announce_addrs: Vec<String>,
    /// Kubo's RPC API and gateway, both on 127.0.0.1, and the port peers
    /// connect to. Left out: 45001, 45080 and 4001.
    pub api_port: Option<u16>,
    pub gateway_port: Option<u16>,
    pub swarm_port: Option<u16>,
    /// Kubo's filestore, so a registry file from a gateway goes into Kubo
    /// by reference and takes its size on disk once. On unless set false.
    /// With it on, Kubo's RPC API can make Kubo read any file in the data
    /// folder that Kubo's user can read. The API takes only the service's
    /// secret, which that user and root alone can read on Linux and macOS,
    /// and they can read those files anyway (SECURITY.md).
    #[serde(default = "yes")]
    pub filestore: bool,
}

fn default_storage_gb() -> f64 {
    10.0
}

fn yes() -> bool {
    true
}

impl Default for IpfsOffer {
    fn default() -> Self {
        IpfsOffer {
            enabled: false,
            kubo: None,
            storage_gb: default_storage_gb(),
            announce: false,
            announce_addrs: Vec::new(),
            api_port: None,
            gateway_port: None,
            swarm_port: None,
            filestore: true,
        }
    }
}

impl IpfsOffer {
    /// Checks the settings as they would run.
    pub fn check_on(&self) -> Result<(), String> {
        if !(self.storage_gb.is_finite() && self.storage_gb > 0.0) {
            return Err("offers.ipfs.storage_gb, the most the node may store in GB, must be above 0".into());
        }
        if !self.announce && !self.announce_addrs.is_empty() {
            return Err("offers.ipfs.announce_addrs needs announce = true".into());
        }
        let ports = [self.api_port, self.gateway_port, self.swarm_port];
        if ports.contains(&Some(0)) {
            return Err("offers.ipfs: port 0 is not a port; leave it out for the default".into());
        }
        let given: Vec<u16> = ports.iter().flatten().copied().collect();
        if (1..given.len()).any(|i| given[..i].contains(&given[i])) {
            return Err("offers.ipfs: the API, gateway and swarm ports must differ".into());
        }
        Ok(())
    }
}

/// What the VM and hosting offers, their API and the page say on a system
/// with no backend.
pub const NOT_HERE: &str = ai_api::offers::SANDBOXES_LINUX_ONLY;

/// The environment variable that names the sandbox helper's socket when
/// the config doesn't.
pub const HELPER_ENV: &str = "AI_6529_SANDBOX_HELPER";

/// How the VM and hosting offers isolate a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Isolation {
    /// gVisor's runsc: no hardware virtualization needed, so it runs on
    /// most cloud GPU instances.
    Gvisor,
    /// Firecracker microVMs: needs KVM, and a kernel and images with
    /// `ai6529-init` as their init, which deploy/guest/build.sh builds: the
    /// config's, or on x86_64 the Linux guest that 6529 publishes.
    Firecracker,
    /// Linux VMs on Apple's Virtualization framework, on a Mac: the VM
    /// runner, `6529-ai-vm`, boots the Linux guest's kernel and image.
    Vz,
    /// Linux VMs through OpenVMM on Windows Hypervisor Platform, on
    /// Windows: the installer's `openvmm.exe` boots the Linux guest's
    /// kernel and image.
    Openvmm,
}

impl Isolation {
    /// What a Mac and Windows run when the config names no backend.
    pub fn default_for(os: Os) -> Option<Isolation> {
        match os {
            Os::Macos => Some(Isolation::Vz),
            Os::Windows => Some(Isolation::Openvmm),
            _ => None,
        }
    }
}

/// The most one session may use; a request may ask for less.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionLimits {
    /// Thousandths of a core: 2000 is two cores.
    #[serde(default = "default_cpu_millis")]
    pub cpu_millis: u32,
    #[serde(default = "default_memory_mb")]
    pub memory_mb: u64,
    /// The session's workspace volume.
    #[serde(default = "default_disk_mb")]
    pub disk_mb: u64,
    #[serde(default = "default_pids")]
    pub pids: u32,
}

fn default_cpu_millis() -> u32 {
    2000
}
fn default_memory_mb() -> u64 {
    2048
}
fn default_disk_mb() -> u64 {
    4096
}
fn default_pids() -> u32 {
    512
}

impl Default for SessionLimits {
    fn default() -> Self {
        SessionLimits {
            cpu_millis: default_cpu_millis(),
            memory_mb: default_memory_mb(),
            disk_mb: default_disk_mb(),
            pids: default_pids(),
        }
    }
}

impl SessionLimits {
    pub fn limits(&self) -> Limits {
        Limits {
            cpu_millis: self.cpu_millis,
            memory_bytes: self.memory_mb.saturating_mul(MIB),
            disk_bytes: self.disk_mb.saturating_mul(MIB),
            pids: self.pids,
        }
    }
}

/// Which of an offer's sessions may have a whole NVIDIA GPU, in gVisor
/// through its nvproxy: `[offers.vm.gpu]` or `[offers.hosting.gpu]`. Off
/// unless set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GpuGrants {
    /// This computer's own sessions: those started with the owner token or
    /// an app key.
    #[serde(default)]
    pub local: bool,
    /// Sessions other computers start over the network. A provider opts in
    /// here, offer by offer.
    #[serde(default)]
    pub network: bool,
    /// The GPUs sessions may have, by nvidia-smi's index or by UUID. Left
    /// out, every NVIDIA GPU that no `[[serve]]` entry places a model on
    /// with `gpus`.
    pub devices: Option<Vec<String>>,
}

impl GpuGrants {
    /// Whether any session may have a GPU.
    pub fn on(&self) -> bool {
        self.local || self.network
    }

    /// The GPUs of `all` that sessions may have: those `devices` names, or
    /// left out, every one `placed` doesn't name. A GPU in MIG mode never,
    /// since gVisor's nvproxy refuses MIG.
    pub fn grantable(&self, all: &[GpuDevice], placed: &[String]) -> Vec<GpuDevice> {
        all.iter()
            .filter(|d| !d.mig)
            .filter(|d| match &self.devices {
                Some(named) => named.iter().any(|n| d.is(n)),
                None => !placed.iter().any(|p| d.is(p)),
            })
            .cloned()
            .collect()
    }

    fn check(&self, name: &str) -> Result<(), String> {
        for d in self.devices.iter().flatten() {
            let d = d.trim();
            if d.starts_with("MIG-") {
                return Err(format!(
                    "offers.{name}.gpu.devices names the MIG instance {d}, and gVisor's nvproxy doesn't support MIG; \
                     name whole GPUs by index or by GPU- UUID"
                ));
            }
            if !(d.starts_with("GPU-") || (!d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))) {
                return Err(format!(
                    "offers.{name}.gpu.devices: {d:?} is neither an index such as \"0\" nor a UUID such as \"GPU-...\""
                ));
            }
        }
        Ok(())
    }
}

/// Whether Firecracker runs under its jailer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JailerMode {
    /// Every session runs under the jailer, or none runs.
    Required,
    /// Sessions run under the jailer where it can run, and without it
    /// elsewhere. Set in the config, sessions from the network run
    /// without it too; as the default, only this computer's own do.
    IfPossible,
    /// Firecracker runs as the service's user, as before the jailer.
    Off,
}

/// The VM offer or the hosting offer: they run on the same kind of sandbox.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostOffer {
    #[serde(default)]
    pub enabled: bool,
    pub backend: Option<Isolation>,
    /// gVisor's runsc. Left out, /usr/local/bin/runsc.
    pub runsc: Option<PathBuf>,
    /// runsc's platform: "systrap" needs nothing from the CPU.
    pub platform: Option<String>,
    /// Firecracker's program, left out /usr/local/bin/firecracker, and the
    /// uncompressed kernel VMs boot. On a Mac it is a 64-bit ARM `Image`.
    /// Left out, on a Mac, on Windows, and with Firecracker on x86_64
    /// Linux without the sandbox helper, it is the Linux guest's, which the
    /// service downloads the first time sessions start, and the guest's
    /// image goes in the images folder too.
    pub firecracker: Option<PathBuf>,
    pub kernel: Option<PathBuf>,
    /// Firecracker VMs with no network device: the guest reaches the
    /// internet access proxy over vsock, as on a Mac, and this computer
    /// gets no tap device for it. Not with the sandbox helper, whose
    /// sessions' folders the service can't put a socket in.
    #[serde(default)]
    pub firecracker_vsock: bool,
    /// Firecracker's jailer: "required", "if-possible" or "off". Left out,
    /// "required" for an offer that this file's `[network]` makes to
    /// others, and "if-possible" otherwise. Where the jailer can't run,
    /// without root or without cgroup v2, "required" refuses every
    /// session and "if-possible" runs them as before, and the Provider
    /// page says which. A left-out "if-possible" runs only this
    /// computer's own sessions without it, since serving turned on in
    /// the page changes no config; one written here runs the network's
    /// too.
    pub firecracker_jailer: Option<JailerMode>,
    /// The jailer's program. Left out, `jailer` beside `firecracker`.
    pub jailer: Option<PathBuf>,
    /// New Firecracker sessions start from a snapshot of a booted guest
    /// of their image and shape, kept in the sessions folder, once the
    /// first such session has had one made. On unless false.
    pub firecracker_snapshots: Option<bool>,
    /// Restored, paused Firecracker guests kept ready for each snapshot a
    /// session has used: 0, none, unless set, and at most 16.
    #[serde(default)]
    pub firecracker_warm_pool: u32,
    /// Whether `[network]` makes this offer to others; the config sets it
    /// once both are read.
    #[serde(skip)]
    pub on_network: bool,
    /// Images sessions may boot. Left out, `host/images` in the data folder.
    pub images_dir: Option<PathBuf>,
    /// Each session's workspace and sandbox files. Left out,
    /// `host/sessions` in the data folder.
    pub workspaces_dir: Option<PathBuf>,
    #[serde(default = "default_max_sessions")]
    pub max_sessions: usize,
    #[serde(default)]
    pub session: SessionLimits,
    /// Run the commands that need root through this, such as
    /// ["sudo", "-n"], when the service doesn't run as root. ai-host's
    /// privileged.rs lists them. A checkpoint restore still needs the
    /// service itself to run as root, because it sets file owners in its
    /// own process.
    #[serde(default)]
    pub privileged_prefix: Vec<String>,
    /// The sandbox helper's socket, such as
    /// "/run/6529-ai-sandbox/sandbox.sock". Set, the service asks the
    /// helper, a root process of its own, to put up the sessions' network
    /// and run their sandboxes, and runs no command as root itself. The
    /// helper takes its runsc, limits and images from its own config.
    /// Left out, `AI_6529_SANDBOX_HELPER` names it, as the Linux packages'
    /// unit does: a config with this key would stop a release from before
    /// it, which refuses keys it doesn't know, after an update goes back.
    pub helper: Option<PathBuf>,
    /// The /16 sessions take their addresses from, such as "10.65.0.0/16".
    /// It must be one this machine's own network doesn't use, or the
    /// offer won't start. Left out, the first of 10.65.0.0/16,
    /// 10.165.0.0/16, 172.30.0.0/16 and 100.100.0.0/16 that is free.
    pub session_network: Option<SessionRange>,
    /// Which sessions may have a GPU. Off unless set.
    #[serde(default)]
    pub gpu: GpuGrants,
}

/// The most restored, paused guests the warm pool keeps for one snapshot.
pub const MAX_WARM_POOL: u32 = 16;

fn default_max_sessions() -> usize {
    4
}

impl Default for HostOffer {
    fn default() -> Self {
        HostOffer {
            enabled: false,
            backend: None,
            runsc: None,
            platform: None,
            firecracker: None,
            kernel: None,
            firecracker_vsock: false,
            firecracker_jailer: None,
            jailer: None,
            firecracker_snapshots: None,
            firecracker_warm_pool: 0,
            on_network: false,
            images_dir: None,
            workspaces_dir: None,
            max_sessions: default_max_sessions(),
            session: SessionLimits::default(),
            privileged_prefix: Vec::new(),
            helper: None,
            session_network: None,
            gpu: GpuGrants::default(),
        }
    }
}

impl HostOffer {
    pub fn runsc(&self) -> PathBuf {
        self.runsc.clone().unwrap_or_else(|| PathBuf::from("/usr/local/bin/runsc"))
    }

    /// The sandbox helper's socket: `helper`, else `AI_6529_SANDBOX_HELPER`.
    pub fn helper_socket(&self) -> Option<PathBuf> {
        self.helper.clone().or_else(|| std::env::var_os(HELPER_ENV).filter(|v| !v.is_empty()).map(PathBuf::from))
    }

    pub fn firecracker(&self) -> PathBuf {
        self.firecracker.clone().unwrap_or_else(|| PathBuf::from("/usr/local/bin/firecracker"))
    }

    /// How Firecracker's jailer is asked for: the config's, else
    /// "required" for an offer made on the network and "if-possible"
    /// otherwise.
    pub fn jailer_mode(&self) -> JailerMode {
        self.firecracker_jailer.unwrap_or(if self.on_network { JailerMode::Required } else { JailerMode::IfPossible })
    }

    /// The Firecracker backend's jailer, or none when it is off.
    pub fn jailer_config(&self) -> Option<ai_host::jailer::JailerConfig> {
        let required = match self.jailer_mode() {
            JailerMode::Off => return None,
            JailerMode::Required => true,
            JailerMode::IfPossible => false,
        };
        let program = self.jailer.clone().unwrap_or_else(|| {
            self.firecracker().parent().map(|d| d.join("jailer")).unwrap_or_else(|| PathBuf::from("jailer"))
        });
        Some(ai_host::jailer::JailerConfig {
            jailer: program.to_string_lossy().into_owned(),
            uid_base: ai_host::jailer::DEFAULT_UID_BASE,
            required,
            // Turning on serving in the page leaves the config's choice
            // alone, so sessions from the network go without the jailer
            // only when the config says "if-possible" itself.
            network_without: self.firecracker_jailer == Some(JailerMode::IfPossible),
        })
    }

    /// Snapshots and the warm pool, for the Firecracker backend.
    pub fn snapshot_config(&self) -> ai_host::firecracker::SnapshotConfig {
        ai_host::firecracker::SnapshotConfig {
            enabled: self.firecracker_snapshots.unwrap_or(true),
            warm_pool: self.firecracker_warm_pool,
            // A session that asks for no limits gets the offer's, so
            // that's the one shape worth a template.
            shapes: vec![ai_host::template::Shape::of(&self.session.limits())],
        }
    }

    pub fn platform(&self) -> String {
        self.platform.clone().unwrap_or_else(|| "systrap".into())
    }

    /// The backend sessions run in on `os`: the config's, else the one
    /// that system has.
    pub fn backend_on(&self, os: Os) -> Option<Isolation> {
        self.backend.or_else(|| Isolation::default_for(os))
    }

    pub fn images_dir(&self, data: &Path) -> PathBuf {
        self.images_dir.clone().unwrap_or_else(|| data.join("host").join("images"))
    }

    pub fn workspaces_dir(&self, data: &Path) -> PathBuf {
        self.workspaces_dir.clone().unwrap_or_else(|| data.join("host").join("sessions"))
    }

    /// The check of the config as the service reads it. Linux checks the
    /// settings at once. A Mac and Windows take a config that turns the
    /// offer on, so a config written for another computer still starts the
    /// service there, and the offer then fails at start with the reason.
    fn check(&self, name: &str, os: Os) -> Result<(), String> {
        match (self.enabled, os) {
            (false, _) | (_, Os::Macos | Os::Windows) => Ok(()),
            (true, Os::Linux) => self.check_on(name, os),
            (true, _) => Err(format!("the {name} offer: {NOT_HERE}")),
        }
    }

    /// Checks the settings as they would run on `os`: on a system with no
    /// backend, [`NOT_HERE`] first, whatever the settings.
    pub fn check_on(&self, name: &str, os: Os) -> Result<(), String> {
        if !matches!(os, Os::Linux | Os::Macos | Os::Windows) {
            return Err(NOT_HERE.to_string());
        }
        let backend = self.backend_on(os).ok_or_else(|| {
            format!("offers.{name} needs backend = \"gvisor\" (no hardware virtualization needed) or \"firecracker\" (needs KVM)")
        })?;
        match (backend, os) {
            (Isolation::Gvisor, Os::Linux) => {
                let p = self.platform();
                if !["systrap", "kvm", "ptrace"].contains(&p.as_str()) {
                    return Err(format!("offers.{name}.platform is systrap, kvm or ptrace, not {p:?}"));
                }
            }
            // Left out, the kernel is the Linux guest's, which 6529 publishes
            // for x86_64 only; the sandbox helper's own config names its own.
            (Isolation::Firecracker, Os::Linux) => {
                if self.kernel.is_none() && (!cfg!(target_arch = "x86_64") || self.helper_socket().is_some()) {
                    return Err(format!(
                        "offers.{name} with firecracker needs kernel, a vmlinux built for Firecracker: the Linux \
                         guest that 6529 publishes stands in for it only on x86_64, without the sandbox helper"
                    ));
                }
                if self.firecracker_vsock && self.helper_socket().is_some() {
                    return Err(format!(
                        "offers.{name}.firecracker_vsock works without the sandbox helper only: the helper's sessions' \
                         folders are root's, and the service can't take the guests' connections there"
                    ));
                }
                if self.firecracker_warm_pool > MAX_WARM_POOL {
                    return Err(format!(
                        "offers.{name}.firecracker_warm_pool is {}; it keeps at most {MAX_WARM_POOL} guests ready",
                        self.firecracker_warm_pool
                    ));
                }
            }
            (Isolation::Vz, Os::Macos) => {
                if self.helper.is_some() || !self.privileged_prefix.is_empty() {
                    return Err(format!(
                        "offers.{name}: on a Mac sessions run as your own user, with no root helper; leave helper and \
                         privileged_prefix out"
                    ));
                }
            }
            (Isolation::Openvmm, Os::Windows) => {
                if self.helper.is_some() || !self.privileged_prefix.is_empty() {
                    return Err(format!(
                        "offers.{name}: on Windows sessions run as your own user, with no root helper; leave helper \
                         and privileged_prefix out"
                    ));
                }
            }
            (Isolation::Vz, _) => {
                return Err(format!(
                    "offers.{name}.backend = \"vz\" is Apple's Virtualization framework, on a Mac only; on Linux use \
                     \"gvisor\" or \"firecracker\""
                ))
            }
            (Isolation::Openvmm, _) => {
                return Err(format!(
                "offers.{name}.backend = \"openvmm\" runs on Windows only; on Linux use \"gvisor\" or \"firecracker\""
            ))
            }
            (other, _) => {
                let name_of = if other == Isolation::Gvisor { "gvisor" } else { "firecracker" };
                let (system, own) = if os == Os::Windows { ("Windows", "openvmm") } else { ("a Mac", "vz") };
                return Err(format!(
                    "offers.{name}.backend = \"{name_of}\" runs on Linux only; on {system} leave backend out, or set it \
                     to \"{own}\""
                ));
            }
        }
        if self.gpu.on() && !(backend == Isolation::Gvisor && os == Os::Linux) {
            return Err(format!(
                "offers.{name}.gpu: sessions get a GPU in gVisor on Linux only, through its nvproxy; set backend = \
                 \"gvisor\", or turn local and network off. Firecracker would need the GPU passed through with \
                 VFIO, which isn't built"
            ));
        }
        self.gpu.check(name)?;
        if self.max_sessions == 0 {
            return Err(format!("offers.{name}.max_sessions must be at least 1"));
        }
        self.session.limits().validate().map_err(|e| format!("offers.{name}.session: {e}"))?;
        if self.privileged_prefix.iter().any(|a| a.trim().is_empty()) {
            return Err(format!("offers.{name}.privileged_prefix has an empty word"));
        }
        if self.helper.is_some() && !self.privileged_prefix.is_empty() {
            return Err(format!(
                "offers.{name} names both helper and privileged_prefix; with the sandbox helper the service runs \
                 no privileged command, so leave privileged_prefix out"
            ));
        }
        Ok(())
    }

    fn paths_mut(&mut self) -> impl Iterator<Item = &mut PathBuf> {
        [
            &mut self.runsc,
            &mut self.firecracker,
            &mut self.kernel,
            &mut self.images_dir,
            &mut self.workspaces_dir,
            &mut self.helper,
        ]
        .into_iter()
        .flatten()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InternetAccessOffer {
    #[serde(default)]
    pub enabled: bool,
    /// Where the proxy listens. Left out, 127.0.0.1:3128, and also, while
    /// the VM or hosting offer runs, the address sessions reach it at: the
    /// sessions' range's .255.254 on port 3128 (10.65.255.254:3128 in the
    /// usual range).
    pub listen: Option<SocketAddr>,
    /// The provider's own rules: hosts and ports refused, whether private
    /// addresses are, and the most body kept per request.
    #[serde(default)]
    pub policy: ProviderPolicy,
}

impl InternetAccessOffer {
    /// Checks `listen`, with `sessions` the sessions' range while the VM or
    /// hosting offer runs.
    pub fn check_listen(&self, sessions: Option<SessionRange>) -> Result<(), String> {
        let Some(listen) = self.listen else { return Ok(()) };
        let sessions_proxy = sessions.unwrap_or(SessionRange::DEFAULT).proxy();
        if listen.ip().is_unspecified() {
            return Err(format!(
                "offers.internet_access.listen {listen} would open the proxy to every network; \
                 name one address, such as {sessions_proxy} for this machine's sessions"
            ));
        }
        if listen.port() == 0 {
            return Err("offers.internet_access.listen needs a port".into());
        }
        if sessions.is_some() {
            match listen.ip() {
                IpAddr::V4(ip) if !ip.is_loopback() => {}
                _ => {
                    return Err(format!(
                        "with the vm or hosting offer, offers.internet_access.listen must be an IPv4 address \
                         sessions can reach, such as {sessions_proxy}; {listen} is out of their reach"
                    ))
                }
            }
        }
        Ok(())
    }
}

impl Offers {
    /// Whether `offer` is on in this config.
    pub fn enabled(&self, offer: Offer, serves: usize) -> bool {
        match offer {
            Offer::Inference => self.inference.enabled.unwrap_or(serves > 0),
            Offer::Ipfs => self.ipfs.enabled,
            Offer::Vm => self.vm.enabled,
            Offer::Hosting => self.hosting.enabled,
            Offer::InternetAccess => self.internet_access.enabled,
        }
    }

    /// Turns `offer` on or off, as the page does.
    pub fn set_enabled(&mut self, offer: Offer, on: bool) {
        match offer {
            Offer::Inference => self.inference.enabled = Some(on),
            Offer::Ipfs => self.ipfs.enabled = on,
            Offer::Vm => self.vm.enabled = on,
            Offer::Hosting => self.hosting.enabled = on,
            Offer::InternetAccess => self.internet_access.enabled = on,
        }
    }

    pub fn host_enabled(&self) -> bool {
        self.vm.enabled || self.hosting.enabled
    }

    /// The sessions' range as configured, by whichever host offer that is
    /// on names one; `check` makes sure two that do agree.
    pub fn session_network(&self) -> Option<SessionRange> {
        [&self.vm, &self.hosting].into_iter().filter(|c| c.enabled).find_map(|c| c.session_network)
    }

    /// The sessions' range as configured, else the usual one. The service
    /// picks the range it uses when the sessions' network comes up.
    pub fn session_range(&self) -> SessionRange {
        self.session_network().unwrap_or(SessionRange::DEFAULT)
    }

    /// Where the internet access proxy listens for everyone.
    pub fn proxy_listen(&self) -> SocketAddr {
        self.internet_access.listen.unwrap_or(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 3128)))
    }

    /// The proxy's second address, where sessions in `range` reach it:
    /// none when the config names `listen`, since sessions then reach it
    /// there.
    pub fn sessions_listen(&self, range: SessionRange) -> Option<SocketAddrV4> {
        self.internet_access.listen.is_none().then(|| range.proxy())
    }

    /// `session_proxy_in` the configured or usual range.
    #[cfg(test)]
    pub fn session_proxy(&self) -> SocketAddrV4 {
        self.session_proxy_in(self.session_range())
    }

    /// The address sessions in `range` send their traffic to: the proxy's
    /// `listen` when the config names one and internet access is on, else
    /// the usual address in their range. While internet access is off
    /// nothing listens there, and every connection is refused at once.
    pub fn session_proxy_in(&self, range: SessionRange) -> SocketAddrV4 {
        match self.internet_access.listen {
            Some(SocketAddr::V4(a)) if self.internet_access.enabled => a,
            _ => range.proxy(),
        }
    }

    /// Checks the offers as they would run on `os`.
    pub fn check(&self, os: Os, serves: usize) -> Result<(), String> {
        if self.inference.enabled == Some(true) && serves == 0 {
            return Err("offers.inference is on, but no [[serve]] lists a model".into());
        }
        if self.ipfs.enabled {
            self.ipfs.check_on()?;
        }
        self.vm.check("vm", os)?;
        self.hosting.check("hosting", os)?;
        // One address pool and firewall serve both offers.
        if let (true, true, Some(vm), Some(hosting)) =
            (self.vm.enabled, self.hosting.enabled, self.vm.session_network, self.hosting.session_network)
        {
            if vm != hosting {
                return Err(format!(
                    "offers.vm.session_network is {vm} but offers.hosting.session_network is {hosting}; \
                     the two offers share one session network, so name the same /16 in both, or name it in one"
                ));
            }
        }
        if self.internet_access.enabled {
            // A Mac's and Windows' VMs reach the proxy over their vsock, so
            // its address needn't be one their network reaches.
            let vsock = matches!(os, Os::Macos | Os::Windows);
            self.internet_access.check_listen((self.host_enabled() && !vsock).then(|| self.session_range()))?;
        }
        Ok(())
    }

    /// Paths in the offers, for reading them from the config's folder.
    pub fn paths_mut(&mut self) -> impl Iterator<Item = &mut PathBuf> {
        let kubo = self.ipfs.kubo.as_mut().into_iter();
        kubo.chain(self.vm.paths_mut()).chain(self.hosting.paths_mut())
    }
}

/// The back-off rules for a computer that also runs a validator (spec 1.7).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Guard {
    /// Below-normal CPU priority for the service and everything it starts.
    #[serde(default)]
    pub low_priority: bool,
    /// The validator's pressure signal on this computer, such as
    /// "http://127.0.0.1:8080/api/v1/pressure". Left out, nothing is polled.
    pub pressure_url: Option<String>,
    #[serde(default = "default_poll_seconds")]
    pub poll_seconds: u64,
}

fn default_poll_seconds() -> u64 {
    5
}

impl Default for Guard {
    fn default() -> Self {
        Guard { low_priority: false, pressure_url: None, poll_seconds: default_poll_seconds() }
    }
}

impl Guard {
    pub fn check(&self) -> Result<(), String> {
        if let Some(url) = &self.pressure_url {
            ai_guard::pressure::check_url(url).map_err(|e| format!("guard.pressure_url: {e}"))?;
        }
        if self.poll_seconds == 0 {
            return Err("guard.poll_seconds must be at least 1".into());
        }
        Ok(())
    }
}

/// The operating system this build runs on.
pub fn this_os() -> Os {
    if cfg!(target_os = "linux") {
        Os::Linux
    } else if cfg!(target_os = "macos") {
        Os::Macos
    } else if cfg!(windows) {
        Os::Windows
    } else {
        Os::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use ai_host::net::DEFAULT_PROXY;

    const BASE: &str = "mode = \"local\"\ncatalog = \"catalog.toml\"\n";

    fn parse(extra: &str, os: Os) -> Result<Config, String> {
        Config::parse_for(&format!("{BASE}{extra}"), os)
    }

    #[test]
    fn the_jailer_is_required_for_others_sessions_and_tried_for_ones_own() {
        let fc = "[offers.vm]\nenabled = true\nbackend = \"firecracker\"\nkernel = \"/k\"\n";
        let local = parse(fc, Os::Linux).unwrap();
        assert!(!local.offers.vm.on_network);
        assert_eq!(local.offers.vm.jailer_mode(), JailerMode::IfPossible);
        let j = local.offers.vm.jailer_config().unwrap();
        assert!(!j.required);
        assert_eq!(PathBuf::from(&j.jailer), Path::new("/usr/local/bin").join("jailer"), "beside firecracker");
        let shapes = vec![ai_host::template::Shape::of(&local.offers.vm.session.limits())];
        let on = ai_host::firecracker::SnapshotConfig { enabled: true, warm_pool: 0, shapes: shapes.clone() };
        assert_eq!(local.offers.vm.snapshot_config(), on);
        assert!(on.fits(&local.offers.vm.session.limits()));
        let mut odd = local.offers.vm.session.limits();
        odd.disk_bytes += 1;
        assert!(!on.fits(&odd), "a requester's own disk size boots");

        let served = parse(
            &format!(
                "{fc}firecracker = \"/opt/fc/firecracker\"\nfirecracker_warm_pool = 2\nfirecracker_snapshots = false\n\
                 [network]\nenabled = true\noffers = [\"vm\"]\n"
            ),
            Os::Linux,
        )
        .unwrap();
        assert!(served.offers.vm.on_network && !served.offers.hosting.on_network);
        let j = served.offers.vm.jailer_config().unwrap();
        assert!(j.required);
        assert_eq!(PathBuf::from(&j.jailer), Path::new("/opt/fc").join("jailer"));
        let off = ai_host::firecracker::SnapshotConfig { enabled: false, warm_pool: 2, shapes };
        assert_eq!(served.offers.vm.snapshot_config(), off);

        let none = parse(
            &format!("{fc}firecracker_jailer = \"off\"\n[network]\nenabled = true\noffers = [\"vm\"]\n"),
            Os::Linux,
        )
        .unwrap();
        assert!(none.offers.vm.jailer_config().is_none());
        // The default "if-possible" runs only this computer's own sessions
        // without the jailer; the config saying so runs the network's too.
        assert!(!local.offers.vm.jailer_config().unwrap().network_without);
        let lenient = parse(&format!("{fc}firecracker_jailer = \"if-possible\"\n"), Os::Linux).unwrap();
        assert!(lenient.offers.vm.jailer_config().unwrap().network_without);
        let e = parse(&format!("{fc}firecracker_warm_pool = 17\n"), Os::Linux).unwrap_err();
        assert!(e.contains("at most 16"), "{e}");
        assert!(parse(&format!("{fc}firecracker_jailer = \"maybe\"\n"), Os::Linux).is_err());
    }

    const ALL: &str = r#"
[offers.ipfs]
enabled = true
kubo = "bin/ipfs"
storage_gb = 50

[offers.vm]
enabled = true
backend = "gvisor"
runsc = "/opt/gvisor/runsc"
max_sessions = 2

[offers.vm.session]
cpu_millis = 1000
memory_mb = 1024

[offers.hosting]
enabled = true
backend = "firecracker"
kernel = "/srv/vmlinux"

[offers.internet_access]
enabled = true

[offers.internet_access.policy]
deny_hosts = ["*.mail.example"]
deny_ports = [25, 465]
max_session_records_bytes = 1048576

[guard]
low_priority = true
pressure_url = "http://127.0.0.1:8080/api/v1/pressure"
"#;

    #[test]
    fn every_offer_is_off_unless_turned_on() {
        let c = parse("", Os::Linux).unwrap();
        assert_eq!(c.offers, Offers::default());
        assert!(!c.offers.host_enabled() && !c.offers.ipfs.enabled && !c.offers.internet_access.enabled);
        assert!(!c.inference_on(), "no [[serve]], no inference");
        assert_eq!(c.guard, Guard::default());
    }

    #[test]
    fn all_five_parse_with_their_settings() {
        let c = parse(ALL, Os::Linux).unwrap();
        let o = &c.offers;
        assert_eq!((o.ipfs.storage_gb, o.ipfs.announce), (50.0, false));
        assert_eq!(o.vm.backend, Some(Isolation::Gvisor));
        assert_eq!(o.vm.runsc(), PathBuf::from("/opt/gvisor/runsc"));
        assert_eq!(o.vm.platform(), "systrap");
        assert_eq!(o.vm.max_sessions, 2);
        let l = o.vm.session.limits();
        assert_eq!((l.cpu_millis, l.memory_bytes, l.disk_bytes, l.pids), (1000, 1 << 30, 4096 * MIB, 512));
        assert_eq!(o.hosting.backend, Some(Isolation::Firecracker));
        assert_eq!(o.hosting.firecracker(), PathBuf::from("/usr/local/bin/firecracker"));
        assert_eq!(o.vm.images_dir(Path::new("/data")), Path::new("/data").join("host").join("images"));
        // With sessions here, the proxy also sits where they can reach it.
        assert_eq!(o.proxy_listen(), "127.0.0.1:3128".parse::<SocketAddr>().unwrap());
        assert_eq!(o.sessions_listen(o.session_range()), Some(DEFAULT_PROXY));
        assert_eq!(o.session_proxy(), DEFAULT_PROXY);
        assert_eq!(o.internet_access.policy.deny_ports, [25, 465]);
        // A session's records and kept bodies have limits, by default and as
        // set.
        assert_eq!(o.internet_access.policy.max_session_records_bytes, 1 << 20);
        assert_eq!(o.internet_access.policy.max_session_kept_bytes, ai_egress::DEFAULT_MAX_SESSION_KEPT);
        assert!(o.internet_access.policy.refuse_non_public, "private addresses stay refused");
        assert!(c.guard.low_priority);
        // macOS takes a config written for Linux; the offer then fails at
        // start and says why. Without a backend a Mac runs its own.
        let mac = parse(ALL, Os::Macos).unwrap();
        let e = mac.offers.vm.check_on("vm", Os::Macos).unwrap_err();
        assert!(e.contains("backend = \"gvisor\" runs on Linux only; on a Mac leave backend out"), "{e}");
        let e = mac.offers.hosting.check_on("hosting", Os::Macos).unwrap_err();
        assert!(e.contains("\"firecracker\" runs on Linux only"), "{e}");
        let plain = HostOffer::default();
        assert_eq!(plain.backend_on(Os::Macos), Some(Isolation::Vz));
        assert_eq!(plain.backend_on(Os::Linux), None);
        plain.check_on("vm", Os::Macos).unwrap();
        let vz = parse("[offers.vm]\nenabled = true\nbackend = \"vz\"\n", Os::Macos).unwrap();
        vz.offers.vm.check_on("vm", Os::Macos).unwrap();
        let e = vz.offers.vm.check_on("vm", Os::Linux).unwrap_err();
        assert!(e.contains("on a Mac only"), "{e}");
        let helper = HostOffer { helper: Some("/run/x.sock".into()), ..HostOffer::default() };
        assert!(helper.check_on("vm", Os::Macos).unwrap_err().contains("no root helper"));
    }

    #[test]
    fn windows_runs_openvmm_and_refuses_the_linux_backends() {
        // Windows takes a config written for Linux; the offer says why at
        // start.
        let c = parse("[offers.vm]\nenabled = true\nbackend = \"gvisor\"\n", Os::Windows).unwrap();
        let e = c.offers.vm.check_on("vm", Os::Windows).unwrap_err();
        assert!(e.contains("backend = \"gvisor\" runs on Linux only; on Windows leave backend out"), "{e}");
        let c = parse("[offers.hosting]\nenabled = true\nbackend = \"firecracker\"\n", Os::Windows).unwrap();
        let e = c.offers.hosting.check_on("hosting", Os::Windows).unwrap_err();
        assert!(e.contains("set it to \"openvmm\""), "{e}");
        // Without a backend, Windows runs OpenVMM.
        let plain = HostOffer::default();
        assert_eq!(plain.backend_on(Os::Windows), Some(Isolation::Openvmm));
        plain.check_on("vm", Os::Windows).unwrap();
        let ov = parse("[offers.vm]\nenabled = true\nbackend = \"openvmm\"\n", Os::Windows).unwrap();
        ov.offers.vm.check_on("vm", Os::Windows).unwrap();
        let e = parse("[offers.vm]\nenabled = true\nbackend = \"openvmm\"\n", Os::Linux).unwrap_err();
        assert!(e.contains("\"openvmm\" runs on Windows only"), "{e}");
        let e = ov.offers.vm.check_on("vm", Os::Macos).unwrap_err();
        assert!(e.contains("\"openvmm\" runs on Windows only"), "{e}");
        let helper = HostOffer { helper: Some(r"C:\x.sock".into()), ..HostOffer::default() };
        assert!(helper.check_on("vm", Os::Windows).unwrap_err().contains("no root helper"));
        // A system with no backend says so.
        assert_eq!(plain.check_on("vm", Os::Other).unwrap_err(), NOT_HERE);
        // Its VMs reach the proxy over vsock, so a loopback listen is fine
        // there, as it isn't on Linux.
        let both =
            "[offers.vm]\nenabled = true\n[offers.internet_access]\nenabled = true\nlisten = \"127.0.0.1:3128\"\n";
        parse(both, Os::Windows).unwrap();
        parse(both, Os::Macos).unwrap();
        let linux = "[offers.vm]\nenabled = true\nbackend = \"gvisor\"\n[offers.internet_access]\nenabled = true\nlisten = \"127.0.0.1:3128\"\n";
        assert!(parse(linux, Os::Linux).unwrap_err().contains("out of their reach"));
        // Turned off, the table is fine anywhere.
        parse("[offers.vm]\nbackend = \"gvisor\"\n", Os::Windows).unwrap();
        // IPFS and internet access run on Windows.
        let both = "[offers.ipfs]\nenabled = true\nstorage_gb = 5\n[offers.internet_access]\nenabled = true\n";
        parse(both, Os::Windows).unwrap();
    }

    #[test]
    fn mistakes_get_clear_errors() {
        let gvisor = "[offers.vm]\nenabled = true\nbackend = \"gvisor\"\n";
        let cases = [
            ("[offers.ipfs]\nenabled = true\nstorage_gb = 0\n".to_string(), "storage_gb"),
            (
                "[offers.ipfs]\nenabled = true\nstorage_gb = 5\nannounce_addrs = [\"/ip4/192.0.2.7/tcp/4001\"]\n"
                    .into(),
                "announce = true",
            ),
            (
                "[offers.ipfs]\nenabled = true\nstorage_gb = 5\napi_port = 4001\nswarm_port = 4001\n".into(),
                "must differ",
            ),
            ("[offers.vm]\nenabled = true\n".into(), "backend = \"gvisor\""),
            ("[offers.vm]\nenabled = true\nbackend = \"qemu\"\n".into(), "unknown variant"),
            (
                "[offers.vm]\nenabled = true\nbackend = \"firecracker\"\nhelper = \"/run/6529-ai-sandbox/s.sock\"\n"
                    .into(),
                "needs kernel",
            ),
            (
                "[offers.vm]\nenabled = true\nbackend = \"firecracker\"\nkernel = \"/srv/vmlinux\"\n\
                 firecracker_vsock = true\nhelper = \"/run/6529-ai-sandbox/s.sock\"\n"
                    .into(),
                "without the sandbox helper only",
            ),
            (format!("{gvisor}platform = \"magic\"\n"), "systrap"),
            (format!("{gvisor}max_sessions = 0\n"), "max_sessions"),
            (
                format!("{gvisor}helper = \"/run/6529-ai-sandbox/sandbox.sock\"\nprivileged_prefix = [\"sudo\"]\n"),
                "both helper and privileged_prefix",
            ),
            (format!("{gvisor}[offers.vm.session]\nmemory_mb = 64\n"), "128 MiB"),
            (
                "[offers.vm]\nenabled = true\nbackend = \"firecracker\"\nkernel = \"/srv/vmlinux\"\n[offers.vm.gpu]\n\
                 local = true\n"
                    .into(),
                "VFIO, which isn't built",
            ),
            (format!("{gvisor}[offers.vm.gpu]\nlocal = true\ndevices = [\"MIG-1c2e\"]\n"), "doesn't support MIG"),
            (format!("{gvisor}[offers.vm.gpu]\nnetwork = true\ndevices = [\"first\"]\n"), "neither an index"),
            (format!("{gvisor}[offers.vm.gpu]\nlocal = true\nmemory_mb = 4096\n"), "unknown field"),
            ("[offers.internet_access]\nenabled = true\nlisten = \"0.0.0.0:3128\"\n".into(), "every network"),
            (
                format!("{gvisor}[offers.internet_access]\nenabled = true\nlisten = \"127.0.0.1:3128\"\n"),
                "out of their reach",
            ),
            (format!("{gvisor}session_network = \"10.65.0.0/24\"\n"), "is a /24; sessions take a /16"),
            (format!("{gvisor}session_network = \"10.65.1.0/16\"\n"), "the /16 is 10.65.0.0/16"),
            (format!("{gvisor}session_network = \"198.18.0.0/16\"\n"), "not a private range"),
            (
                format!(
                    "{gvisor}session_network = \"10.165.0.0/16\"\n[offers.hosting]\nenabled = true\n\
                     backend = \"gvisor\"\nsession_network = \"172.30.0.0/16\"\n"
                ),
                "share one session network",
            ),
            ("[offers.inference]\nenabled = true\n".into(), "no [[serve]]"),
            ("[offers.cdn]\nenabled = true\n".into(), "unknown field"),
            ("[guard]\npressure_url = \"http://validator.example/api/v1/pressure\"\n".into(), "loopback"),
            ("[guard]\npoll_seconds = 0\n".into(), "poll_seconds"),
        ];
        for (extra, want) in cases {
            let e = parse(&extra, Os::Linux).unwrap_err();
            assert!(e.contains(want), "for\n{extra}\nwanted {want:?} in: {e}");
        }
    }

    #[test]
    fn gpu_grants_are_off_unless_set_and_name_whole_gpus() {
        let gvisor = "[offers.vm]\nenabled = true\nbackend = \"gvisor\"\n";
        let off = parse(gvisor, Os::Linux).unwrap();
        assert_eq!(off.offers.vm.gpu, GpuGrants::default());
        assert!(!off.offers.vm.gpu.on() && !off.offers.hosting.gpu.on());
        let on = parse(&format!("{gvisor}[offers.vm.gpu]\nlocal = true\n"), Os::Linux).unwrap();
        assert!(on.offers.vm.gpu.local && !on.offers.vm.gpu.network && on.offers.vm.gpu.on());
        // A Mac and Windows take the table, and the offer's start says why it can't.
        let vz = "[offers.vm]\nenabled = true\n[offers.vm.gpu]\nlocal = true\n";
        let mac = parse(vz, Os::Macos).unwrap();
        assert!(mac.offers.vm.check_on("vm", Os::Macos).unwrap_err().contains("gVisor on Linux only"));

        let gpu = |index: u32, mig: bool| GpuDevice {
            index,
            uuid: format!("GPU-{index}aaa"),
            name: "NVIDIA L4".into(),
            memory_bytes: 1 << 30,
            minor: index,
            mig,
        };
        let all = [gpu(0, false), gpu(1, false), gpu(2, true), gpu(3, false)];
        let indexes = |g: &GpuGrants, placed: &[&str]| -> Vec<u32> {
            let placed: Vec<String> = placed.iter().map(|p| p.to_string()).collect();
            g.grantable(&all, &placed).iter().map(|d| d.index).collect()
        };
        let every = GpuGrants { local: true, ..GpuGrants::default() };
        // Left out: every GPU no model is placed on, and never one in MIG mode.
        assert_eq!(indexes(&every, &[]), [0, 1, 3]);
        assert_eq!(indexes(&every, &["0", "GPU-3aaa"]), [1]);
        // Named: those, whatever is placed.
        let named = GpuGrants { devices: Some(vec!["GPU-1AAA".into(), " 3".into(), "2".into()]), ..every };
        assert_eq!(indexes(&named, &["1"]), [1, 3]);
    }

    #[test]
    fn inference_can_be_turned_off_without_emptying_serve() {
        let serve = "[[serve]]\nmodel = \"qwen\"\n";
        let on = parse(serve, Os::Linux).unwrap();
        assert!(on.inference_on());
        let off = parse(&format!("[offers.inference]\nenabled = false\n{serve}"), Os::Linux).unwrap();
        assert!(!off.inference_on());
        assert_eq!(off.serve.len(), 1, "the list stays for when it is turned back on");
    }

    #[test]
    fn the_proxy_listens_on_loopback_without_sessions_here() {
        let c = parse("[offers.internet_access]\nenabled = true\n", Os::Linux).unwrap();
        assert_eq!(c.offers.proxy_listen(), "127.0.0.1:3128".parse::<SocketAddr>().unwrap());
        let c = parse("[offers.vm]\nenabled = true\nbackend = \"gvisor\"\n", Os::Linux).unwrap();
        assert_eq!(c.offers.session_proxy(), DEFAULT_PROXY, "sessions still have one way out, closed");
    }

    #[test]
    fn the_proxy_follows_the_session_network() {
        let range: SessionRange = "172.30.0.0/16".parse().unwrap();
        let both = "[offers.vm]\nenabled = true\nbackend = \"gvisor\"\nsession_network = \"172.30.0.0/16\"\n\
                    [offers.hosting]\nenabled = true\nbackend = \"gvisor\"\n\
                    [offers.internet_access]\nenabled = true\n";
        let o = parse(both, Os::Linux).unwrap().offers;
        // Named in one offer, it is both offers' range.
        assert_eq!((o.session_network(), o.session_range()), (Some(range), range));
        assert_eq!(o.sessions_listen(range).unwrap().to_string(), "172.30.255.254:3128");
        assert_eq!(o.session_proxy(), range.proxy());

        // Left out, the proxy follows the range the service picks.
        let o = parse(ALL, Os::Linux).unwrap().offers;
        assert_eq!((o.session_network(), o.session_proxy()), (None, DEFAULT_PROXY));
        let picked: SessionRange = "10.165.0.0/16".parse().unwrap();
        assert_eq!(o.session_proxy_in(picked).to_string(), "10.165.255.254:3128");
        assert_eq!(o.sessions_listen(picked), Some(picked.proxy()));

        // A listen address the config names stays, and is the only one.
        let mut o = parse(&format!("{both}listen = \"192.168.1.5:3128\"\n"), Os::Linux).unwrap().offers;
        assert_eq!(o.session_proxy_in(picked).to_string(), "192.168.1.5:3128");
        assert_eq!((o.proxy_listen().to_string(), o.sessions_listen(picked)), ("192.168.1.5:3128".into(), None));
        // With internet access off, sessions get the usual address, where
        // nothing listens.
        o.set_enabled(Offer::InternetAccess, false);
        assert_eq!(o.session_proxy_in(picked), picked.proxy());

        // An offer that is off names nothing.
        let off = "[offers.vm]\nsession_network = \"172.30.0.0/16\"\n[offers.hosting]\nenabled = true\nbackend = \"gvisor\"\n";
        assert_eq!(parse(off, Os::Linux).unwrap().offers.session_network(), None);
    }

    #[test]
    fn each_offer_turns_on_and_off_and_checks_its_own_settings() {
        let mut o = parse("[[serve]]\nmodel = \"qwen\"\n", Os::Linux).unwrap().offers;
        assert!(o.enabled(Offer::Inference, 1) && !o.enabled(Offer::Inference, 0));
        for offer in Offer::ALL {
            o.set_enabled(offer, true);
            assert!(o.enabled(offer, 0), "{offer:?}");
            o.set_enabled(offer, false);
            assert!(!o.enabled(offer, 1), "{offer:?}");
        }
        // With no [offers.ipfs], the defaults run: 10 GB.
        assert_eq!(o.ipfs.storage_gb, 10.0);
        o.ipfs.check_on().unwrap();
        // With no [offers.vm], the VM offer has no backend.
        let e = o.vm.check_on("vm", Os::Linux).unwrap_err();
        assert!(e.contains("backend = \"gvisor\""), "{e}");
        assert_eq!(o.vm.check_on("vm", Os::Other).unwrap_err(), NOT_HERE);
        o.internet_access.check_listen(None).unwrap();
        o.internet_access.listen = Some("127.0.0.1:3128".parse().unwrap());
        o.internet_access.check_listen(None).unwrap();
        let e = o.internet_access.check_listen(Some(SessionRange::DEFAULT)).unwrap_err();
        assert!(e.contains("out of their reach"), "{e}");
    }

    #[test]
    fn offer_paths_are_read_from_the_config_folder() {
        let dir = std::env::temp_dir().join(format!("ai-service-offer-paths-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("6529-ai.toml");
        std::fs::write(&path, format!("{BASE}{ALL}")).unwrap();
        let c = Config::load_for(&path, Os::Linux).unwrap();
        assert_eq!(c.offers.ipfs.kubo, Some(dir.join("bin/ipfs")));
        // An absolute path stays (on Windows it gains the folder's drive).
        assert!(c.offers.vm.runsc.unwrap().ends_with("opt/gvisor/runsc"));
        assert!(c.offers.hosting.kernel.unwrap().ends_with("srv/vmlinux"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
