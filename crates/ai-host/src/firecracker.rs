//! Firecracker: a microVM from a kernel and a root filesystem image,
//! configured through its API socket. Needs KVM.
//!
//! The guest image brings its own init, `ai6529-init` from
//! `crates/ai-guest`. It reads the `ai6529.*` boot arguments (the
//! workspace device, the process limit, the proxy and the agent's port),
//! mounts `/workspace` and starts the guest agent (see [`crate::agent`]).
//! The host starts the session's main process through the agent once it
//! answers. `deploy/guest/build.sh` builds a kernel and an image for it.
//!
//! A session's VM reaches the internet access proxy through a tap device
//! on this computer, or, with [`FirecrackerConfig::vsock_egress`], over
//! vsock alone, as on a Mac: the guest's connections to its proxy address
//! arrive on the Unix socket `v.sock_3128` in the VM's folder, where this
//! backend hands them to its [`EgressSink`].
//!
//! Each Firecracker works in a folder of its own, and the VM names its
//! files relative to it: `rootfs.ext4`, `workspace.ext4` and `v.sock`.
//! Without the jailer the folder is the session's, and Firecracker runs
//! there as this process's user. With [`FirecrackerConfig::jailer`] it is
//! the chroot the jailer makes ([`crate::jailer`]), with hard links to the
//! files. Either way a snapshot of one VM loads in another's folder, which
//! is what lets every session start from one template
//! ([`crate::template`]), and a warm pool keep restored, paused copies of
//! it ready.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::backend::{EgressSink, NoEgress, SessionPaths};
use crate::jailer::{self, JailState, JailerConfig};
use crate::net::SessionNet;
use crate::privileged;
use crate::runner::{ProcessRunner, Runner, Step};
use crate::spec::{Limits, SessionId, SessionSpec};
use crate::template;
use crate::workspace;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirecrackerConfig {
    pub firecracker: String,
    /// An uncompressed Linux kernel (`vmlinux`) built for Firecracker.
    pub kernel: String,
    pub sessions_dir: String,
    /// The init inside the guest image.
    pub init: String,
    pub agent_port: u32,
    pub boot_timeout_ms: u64,
    pub stop_grace_ms: u64,
    /// No network device: the guest reaches the proxy over vsock, through
    /// the backend's [`EgressSink`], and its saved state names no tap
    /// device of this computer's. A session then has no address on this
    /// computer's network, and the proxy tells sessions apart by the
    /// socket a connection came on.
    #[serde(default)]
    pub vsock_egress: bool,
    /// Runs each VM's Firecracker through its jailer. `None` runs it as
    /// this process's user, in the session's folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jailer: Option<JailerConfig>,
    #[serde(default)]
    pub snapshots: SnapshotConfig,
}

/// Starting sessions from templates, and the warm pool.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotConfig {
    /// New sessions start from a template of their key once one is
    /// built, and the first session of a key starts its build.
    #[serde(default)]
    pub enabled: bool,
    /// How many restored, paused guests to keep ready for each template
    /// a session has used. Each holds a Firecracker process and the pages
    /// it has touched.
    #[serde(default)]
    pub warm_pool: u32,
    /// The shapes templates are built for: the offer's own session limits.
    /// A session of another shape boots.
    #[serde(default)]
    pub shapes: Vec<template::Shape>,
}

impl SnapshotConfig {
    /// Whether a session with `limits` may start from a template.
    pub fn fits(&self, limits: &Limits) -> bool {
        self.enabled && self.shapes.contains(&template::Shape::of(limits))
    }
}

impl Default for FirecrackerConfig {
    fn default() -> Self {
        FirecrackerConfig {
            firecracker: "/usr/local/bin/firecracker".into(),
            kernel: "/var/lib/6529-ai/host/kernels/vmlinux".into(),
            sessions_dir: "/var/lib/6529-ai/host/sessions".into(),
            init: "/sbin/ai6529-init".into(),
            agent_port: crate::agent::DEFAULT_PORT,
            boot_timeout_ms: 30_000,
            stop_grace_ms: 10_000,
            vsock_egress: false,
            jailer: None,
            snapshots: SnapshotConfig::default(),
        }
    }
}

/// Firecracker's `--id` takes letters, digits and '-', so a session ID's
/// '_' becomes '-'. The ID only names the VM in Firecracker's own log.
pub fn instance_id(id: &SessionId) -> String {
    id.as_str().replace('_', "-")
}

/// The guest's vsock context ID. Each VM has its own vsock device, so
/// every guest can use the same one.
pub const GUEST_CID: u32 = 3;

/// What a VM's configuration names its files, relative to its folder.
pub const ROOTFS: &str = "rootfs.ext4";
pub const WORKSPACE_IMAGE: &str = "workspace.ext4";
pub const VSOCK: &str = "v.sock";
/// The kernel, in a chroot.
pub const KERNEL: &str = "vmlinux";

/// One call to Firecracker's API socket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiCall {
    pub method: String,
    pub path: String,
    pub body: Value,
}

fn put(path: &str, body: Value) -> ApiCall {
    ApiCall { method: "PUT".into(), path: path.into(), body }
}

/// The kernel command line. The guest's address comes from the kernel's
/// own `ip=` setting, so the network is up before init runs. With vsock
/// egress the guest has no network device: `ai6529.egress_port` tells its
/// init to carry connections to the proxy address over vsock instead.
/// `init_on_free=1` makes the kernel zero each page it frees, so a sleep's
/// memory file holds zeros where the guest holds nothing, and those become
/// holes. What it costs a session's work in CPU time is not measured.
pub fn boot_args(config: &FirecrackerConfig, spec: &SessionSpec, net: &SessionNet) -> String {
    let network = if config.vsock_egress {
        format!("ai6529.egress_port={}", crate::net::PROXY_PORT)
    } else {
        format!(
            "ip={guest}::{host}:{mask}:{id}:eth0:off",
            guest = net.guest_ip,
            host = net.host_ip,
            mask = SessionNet::NETMASK,
            id = spec.id,
        )
    };
    format!(
        "console=ttyS0 reboot=k panic=1 pci=off init_on_free=1 ro root=/dev/vda rootfstype=ext4 init={init} \
         {network} \
         ai6529.workspace=/dev/vdb ai6529.pids={pids} ai6529.proxy={proxy} ai6529.agent_port={port}",
        init = config.init,
        pids = spec.limits.pids,
        // Only the address: the guest's source address, or for vsock the
        // socket its connection came on, identifies it to the proxy, so no
        // password is put where every process can read it.
        proxy = net.proxy_url(None, None),
        port = config.agent_port,
    )
}

/// The calls that configure and boot the VM, in order. `kernel` is the
/// kernel's path as Firecracker sees it.
pub fn api_calls(config: &FirecrackerConfig, spec: &SessionSpec, net: &SessionNet, kernel: &str) -> Vec<ApiCall> {
    let mut calls = vec![
        put(
            "/machine-config",
            json!({ "vcpu_count": spec.limits.vcpus(), "mem_size_mib": spec.limits.memory_mib(), "smt": false }),
        ),
        put("/boot-source", json!({ "kernel_image_path": kernel, "boot_args": boot_args(config, spec, net) })),
        // The image is shared by every VM that boots it, so it is read-only;
        // the guest's writes go to the workspace and to memory.
        put(
            "/drives/rootfs",
            json!({ "drive_id": "rootfs", "path_on_host": ROOTFS, "is_root_device": true, "is_read_only": true }),
        ),
        put(
            "/drives/workspace",
            json!({
                "drive_id": "workspace", "path_on_host": WORKSPACE_IMAGE, "is_root_device": false, "is_read_only": false
            }),
        ),
    ];
    if !config.vsock_egress {
        calls.push(put(
            "/network-interfaces/eth0",
            json!({
                "iface_id": "eth0", "guest_mac": net.guest_mac(), "host_dev_name": net.tap()
            }),
        ));
    }
    calls.push(put("/vsock", json!({ "guest_cid": GUEST_CID, "uds_path": VSOCK })));
    calls.push(put("/actions", json!({ "action_type": "InstanceStart" })));
    calls
}

fn patch(path: &str, body: Value) -> ApiCall {
    ApiCall { method: "PATCH".into(), path: path.into(), body }
}

/// Pauses the VM's vCPUs, as a snapshot needs.
pub fn pause_call() -> ApiCall {
    patch("/vm", json!({ "state": "Paused" }))
}

pub fn resume_call() -> ApiCall {
    patch("/vm", json!({ "state": "Resumed" }))
}

/// Writes the paused VM's whole memory and its state, Firecracker's full
/// snapshot. A relative path is the VM's folder's.
pub fn snapshot_create_call(state: &str, memory: &str) -> ApiCall {
    put("/snapshot/create", json!({ "snapshot_type": "Full", "snapshot_path": state, "mem_file_path": memory }))
}

/// Loads a snapshot into a Firecracker that has run nothing, and leaves
/// the VM paused. The disks are the files the snapshot names in the VM's
/// folder. The vsock socket is the folder's `v.sock`, and with `tap` the
/// network device is that tap device, whatever the snapshot's were:
/// Firecracker 1.16 and later take both.
pub fn snapshot_load_call(state: &str, memory: &str, tap: Option<&str>) -> ApiCall {
    let mut body = json!({
        "snapshot_path": state,
        "mem_backend": { "backend_type": "File", "backend_path": memory },
        "track_dirty_pages": false,
        "resume_vm": false,
        "vsock_override": { "uds_path": VSOCK },
    });
    if let Some(tap) = tap {
        body["network_overrides"] = json!([{ "iface_id": "eth0", "host_dev_name": tap }]);
    }
    put("/snapshot/load", body)
}

/// Points a restored VM's workspace drive at the file now at its path:
/// for a VM from the warm pool, which loaded with a stand-in.
pub fn workspace_swap_call() -> ApiCall {
    patch("/drives/workspace", json!({ "drive_id": "workspace", "path_on_host": WORKSPACE_IMAGE }))
}

/// One sleep's files in the session's folder, named by its generation.
/// A woken VM reads its memory from its file for as long as it runs, so
/// the next sleep writes new ones beside them, and only then are these
/// deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SleepFiles {
    pub state: String,
    pub memory: String,
}

impl SleepFiles {
    pub fn new(paths: &SessionPaths, generation: u32) -> SleepFiles {
        let (state, memory) = Self::names(generation);
        SleepFiles { state: format!("{}/{state}", paths.dir), memory: format!("{}/{memory}", paths.dir) }
    }

    /// The files' names, which a jailed VM writes and reads at its root.
    pub fn names(generation: u32) -> (String, String) {
        (format!("sleep-{generation}.vmstate"), format!("sleep-{generation}.memory"))
    }
}

pub use crate::sleep::{read_record, record_path, sleeping, write_record};

/// The sleep record's `layout` for a VM that names its files relative to
/// its folder. Records without one, from 0.1.0-rc.7, name them by their
/// full paths.
pub const RELATIVE_LAYOUT: u32 = 1;

impl FirecrackerConfig {
    pub fn paths(&self, id: &SessionId) -> SessionPaths {
        SessionPaths::new(&self.sessions_dir, id)
    }

    fn dir(&self, name: &str) -> String {
        format!("{}/{name}", self.sessions_dir.trim_end_matches('/'))
    }

    /// Where templates are kept.
    pub fn templates_dir(&self) -> String {
        self.dir(crate::template::TEMPLATES_DIR)
    }

    /// Where the warm pool's VMs work without the jailer.
    pub fn pool_dir(&self) -> String {
        self.dir(crate::template::POOL_DIR)
    }

    /// The session's tap device, owned by `owner` for a jailed VM, or with
    /// vsock egress nothing.
    fn tap_up(&self, net: &SessionNet, owner: Option<u32>) -> Vec<Step> {
        if self.vsock_egress {
            Vec::new()
        } else {
            privileged::tap_up_owned(net, owner)
        }
    }

    fn tap_down(&self, net: &SessionNet) -> Vec<Step> {
        if self.vsock_egress {
            Vec::new()
        } else {
            privileged::tap_down(net)
        }
    }

    /// The Unix socket the guest's connections to the proxy arrive on,
    /// with vsock egress, for a VM working in the session's folder.
    pub fn egress_socket(&self, paths: &SessionPaths) -> String {
        format!("{}/{VSOCK}_{}", paths.dir, crate::net::PROXY_PORT)
    }

    /// What a sleep takes down once the VM's process ends: its tap device
    /// and the VM's cgroup, `cgroup`. The files stay.
    pub fn plan_sleep(&self, net: &SessionNet, cgroup: &str) -> Vec<Step> {
        let mut steps = self.tap_down(net);
        steps.extend(privileged::cgroup_down(cgroup));
        steps
    }

    /// What a wake puts back before Firecracker loads the snapshot: the tap
    /// device of the session's own slot, whose addresses the guest holds,
    /// and its cgroup, which the jailer makes itself for a jailed VM.
    pub fn plan_wake(&self, spec: &SessionSpec, net: &SessionNet, jailed: Option<u32>) -> Vec<Step> {
        // Whatever a sleep that failed part way left goes first.
        let mut steps = self.tap_down(net);
        steps.extend(self.tap_up(net, jailed));
        steps.extend(self.cgroup_up(spec, jailed));
        steps
    }

    fn cgroup_up(&self, spec: &SessionSpec, jailed: Option<u32>) -> Vec<Step> {
        match jailed {
            Some(_) => privileged::cgroup_parent_up(),
            None => privileged::cgroup_up(spec.id.as_str(), &spec.limits),
        }
    }

    /// The session's folder and workspace, its tap device and its cgroup.
    /// `jailed` is the user a jailed VM runs as, who then owns the tap.
    pub fn plan_create(
        &self,
        spec: &SessionSpec,
        net: &SessionNet,
        restore_from: Option<&str>,
        jailed: Option<u32>,
    ) -> Vec<Step> {
        let p = self.paths(&spec.id);
        let mut steps = vec![Step::MkDir { path: p.dir.clone() }];
        steps.extend(workspace::image_steps(spec, &p.workspace_image, &p.staging, restore_from));
        steps.extend(self.tap_up(net, jailed));
        steps.extend(self.cgroup_up(spec, jailed));
        steps
    }

    /// Takes everything down: the tap device, the session's cgroup and the
    /// VM's when that is another (a jailed VM's, or one from the warm
    /// pool), the VM's folder when it is another, and the session's folder.
    pub fn plan_destroy(&self, id: &SessionId, net: &SessionNet, vm_cgroup: &str, vm_dir: Option<&str>) -> Vec<Step> {
        let mut steps = self.tap_down(net);
        steps.extend(privileged::cgroup_down(id.as_str()));
        if vm_cgroup != id.as_str() {
            steps.extend(privileged::cgroup_down(vm_cgroup));
        }
        if let Some(dir) = vm_dir {
            steps.push(Step::RemoveDir { path: dir.to_string() });
        }
        steps.push(Step::RemoveDir { path: self.paths(id).dir });
        steps
    }
}

/// Where one Firecracker process works.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmFolder {
    /// The folder on this computer: the chroot's root under the jailer,
    /// else the folder Firecracker runs in.
    pub root: String,
    /// The VM's cgroup, under `ai6529/`.
    pub cgroup: String,
    /// The jail, when the jailer starts it.
    pub jail: Option<jailer::Jail>,
    /// A folder of the VM's own that goes when it ends: the jail's, or a
    /// warm pool VM's. `None` for the session's own folder.
    pub own_dir: Option<String>,
}

impl VmFolder {
    pub fn path(&self, name: &str) -> String {
        format!("{}/{name}", self.root)
    }

    pub fn api_socket(&self) -> String {
        self.path(jailer::API_SOCKET)
    }

    pub fn vsock(&self) -> String {
        self.path(VSOCK)
    }

    pub fn egress_socket(&self) -> String {
        format!("{}_{}", self.vsock(), crate::net::PROXY_PORT)
    }

    /// The user a jailed VM runs as.
    pub fn uid(&self) -> Option<u32> {
        self.jail.as_ref().map(|j| j.uid)
    }

    /// A file of this computer's, as the VM's Firecracker reaches it: its
    /// link in the chroot, or the file itself.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn sees<'a>(&self, name: &'a str, host_path: &'a str) -> &'a str {
        if self.jail.is_some() {
            name
        } else {
            host_path
        }
    }

    /// Links `from` into the folder as `name`: a hard link into a chroot,
    /// through `cache` when the two are on different file systems, and a
    /// symbolic link otherwise. A writable file goes to the VM's user.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn link(&self, from: &str, name: &str, cache: Option<String>, writable: bool) -> Vec<Step> {
        let to = self.path(name);
        match &self.jail {
            Some(j) => {
                let mut steps = vec![Step::HardLink { from: from.to_string(), to: to.clone(), cache }];
                if writable {
                    steps.push(Step::Chown { path: to, uid: j.uid, gid: j.gid });
                }
                steps
            }
            None if from == to => Vec::new(),
            None => vec![Step::Symlink { target: from.to_string(), link: to }],
        }
    }
}

/// What the backend learns of where its sessions run, for the Provider
/// page and the log.
fn notes(jail: &JailState, network_without: bool, snapshots: &SnapshotConfig) -> Vec<String> {
    let mut notes = Vec::new();
    match jail {
        JailState::On(_) => notes.push(
            "each VM's Firecracker runs under its jailer: in a chroot, as a user of its own, in a cgroup at the \
             session's limits and a PID namespace of its own, with Firecracker's seccomp filters"
                .to_string(),
        ),
        JailState::Without(why) => {
            notes.push(why.clone());
            notes.extend(network_refusal(jail, network_without));
        }
        JailState::Off => notes.push("Firecracker runs as this process's user, without its jailer".to_string()),
        JailState::Refused(_) => {}
    }
    if snapshots.enabled {
        let pool = match snapshots.warm_pool {
            0 => String::new(),
            n => format!(", with {n} restored guests kept paused for each"),
        };
        notes.push(format!("new sessions start from a snapshot of a booted guest of their image{pool}"));
    }
    notes
}

/// Why sessions from the network don't run: the jailer can't run here,
/// and the config didn't say `firecracker_jailer = "if-possible"` itself.
/// Turning on serving in the page changes no config, so it doesn't lift
/// this.
fn network_refusal(jail: &JailState, network_without: bool) -> Option<String> {
    match jail {
        JailState::Without(_) if !network_without => Some(
            "sessions from the network don't run, since they need Firecracker's jailer; firecracker_jailer = \
             \"if-possible\" in the offer's config runs them without it"
                .to_string(),
        ),
        _ => None,
    }
}

/// The Firecracker backend.
pub struct FirecrackerBackend<R: Runner + 'static = ProcessRunner> {
    core: Arc<Core<R>>,
    /// Where the guest's connections go with vsock egress.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    egress: Arc<dyn EgressSink>,
    #[cfg(target_os = "linux")]
    sessions: std::sync::Mutex<std::collections::HashMap<SessionId, Arc<linux::Session>>>,
}

/// What background work on templates and the warm pool shares with the
/// backend.
struct Core<R: Runner> {
    config: FirecrackerConfig,
    runner: R,
    jail: JailState,
    #[cfg(target_os = "linux")]
    pool: linux::Pool,
}

impl<R: Runner> Core<R> {
    /// Whether the config lets sessions from the network run without the
    /// jailer.
    fn network_without(&self) -> bool {
        self.config.jailer.as_ref().is_some_and(|j| j.network_without)
    }
}

impl<R: Runner + 'static> FirecrackerBackend<R> {
    pub fn new(config: FirecrackerConfig, runner: R) -> Self {
        let jail = jailer::decide(config.jailer.as_ref(), &config.firecracker, &config.sessions_dir);
        match &jail {
            JailState::On(j) => log::info!("Firecracker runs under its jailer, {}, in {}", j.config.jailer, j.base),
            JailState::Without(why) => log::warn!("{why}"),
            JailState::Refused(why) => log::error!("{why}"),
            JailState::Off => {}
        }
        FirecrackerBackend {
            core: Arc::new(Core {
                config,
                runner,
                jail,
                #[cfg(target_os = "linux")]
                pool: Default::default(),
            }),
            egress: Arc::new(NoEgress),
            #[cfg(target_os = "linux")]
            sessions: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// Hands the guest's connections to `egress`, with vsock egress.
    /// Without it they close, and a session has no way out.
    pub fn with_egress(mut self, egress: Arc<dyn EgressSink>) -> Self {
        self.egress = egress;
        self
    }

    pub fn config(&self) -> &FirecrackerConfig {
        &self.core.config
    }

    pub fn runner(&self) -> &R {
        &self.core.runner
    }

    /// Whether Firecracker runs under its jailer here.
    pub fn jail_state(&self) -> &JailState {
        &self.core.jail
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::path::Path;
    use std::process::Stdio;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use http_body_util::{BodyExt, Full};
    use hyper::body::Bytes;
    use hyper::Request;
    use hyper_util::rt::TokioIo;
    use tokio::net::UnixStream;
    use tokio::process::{Child, Command};

    use super::*;
    use crate::agent::{AgentHello, AgentOp, ADOPT_TEMPLATE_UNUSABLE};
    use crate::backend::{Backend, ExecOutput, ExecRequest, GuestStatus, SleepInfo, SleepRecord, WakeInfo};
    use crate::error::HostError;
    use crate::jailer::Jailer;
    use crate::privileged::CGROUP_ROOT;
    use crate::runner::{execute, HostCommand};
    use crate::spec::Limits;
    use crate::template::{self, TemplateFiles, TemplateKey, TemplateState};
    use crate::vm::{self, AgentLink, MainSlot, VmProcess};
    use crate::workspace::Checkpoint;
    use crate::BoxFuture;

    /// A VM's Firecracker: a child of this process, or, under the jailer,
    /// one in a PID namespace of its own whose cgroup this process watches
    /// and kills.
    pub(super) enum VmProc {
        Plain(Child),
        Jailed { pid: u32, cgroup: String },
    }

    impl VmProc {
        pub fn pid(&self) -> Option<u32> {
            match self {
                VmProc::Plain(c) => c.id(),
                VmProc::Jailed { pid, .. } => Some(*pid),
            }
        }
    }

    impl VmProcess for VmProc {
        fn ended(&mut self) -> std::io::Result<Option<String>> {
            match self {
                VmProc::Plain(c) => VmProcess::ended(c),
                VmProc::Jailed { cgroup, .. } => {
                    match std::fs::read_to_string(format!("{CGROUP_ROOT}/{cgroup}/cgroup.events")) {
                        Ok(ev) if ev.lines().any(|l| l.trim() == "populated 0") => {
                            Ok(Some("no process is left in its cgroup".into()))
                        }
                        Ok(_) => Ok(None),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Some("its cgroup is gone".into())),
                        Err(e) => Err(e),
                    }
                }
            }
        }

        fn kill(&mut self) -> BoxFuture<'_, std::io::Result<()>> {
            Box::pin(async move {
                let (pid, cgroup) = match self {
                    VmProc::Plain(c) => return Child::kill(c).await,
                    VmProc::Jailed { pid, cgroup } => (*pid, cgroup.clone()),
                };
                // Everything in the cgroup, so nothing of the VM's PID
                // namespace outlives it.
                if std::fs::write(format!("{CGROUP_ROOT}/{cgroup}/cgroup.kill"), "1").is_err() {
                    let _ = Command::new("kill").args(["-KILL", &pid.to_string()]).status().await;
                }
                let deadline = Instant::now() + Duration::from_secs(5);
                while self.ended()?.is_none() {
                    if Instant::now() > deadline {
                        return Err(std::io::Error::other(format!("Firecracker, PID {pid}, outlived its kill")));
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Ok(())
            })
        }

        fn wait_end(&mut self) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                if let VmProc::Plain(c) = self {
                    let _ = c.wait().await;
                    return;
                }
                while matches!(self.ended(), Ok(None)) {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
        }
    }

    pub struct Session {
        spec: SessionSpec,
        net: SessionNet,
        paths: SessionPaths,
        port: u32,
        /// Where the current run's Firecracker works.
        folder: std::sync::Mutex<VmFolder>,
        /// The Firecracker process of the current run.
        vm: tokio::sync::Mutex<Option<VmProc>>,
        main: Arc<MainSlot>,
        /// What the guest agent of the current boot can do.
        hello: std::sync::Mutex<AgentHello>,
        /// With vsock egress, the task that takes the guest's connections
        /// to the proxy.
        egress: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    }

    impl Session {
        fn new(spec: SessionSpec, net: SessionNet, paths: SessionPaths, port: u32, folder: VmFolder) -> Session {
            Session {
                spec,
                net,
                paths,
                port,
                folder: std::sync::Mutex::new(folder),
                vm: tokio::sync::Mutex::new(None),
                main: Arc::new(MainSlot::default()),
                hello: std::sync::Mutex::new(AgentHello::default()),
                egress: std::sync::Mutex::new(None),
            }
        }

        fn folder(&self) -> VmFolder {
            self.folder.lock().unwrap_or_else(|e| e.into_inner()).clone()
        }

        fn set_folder(&self, folder: VmFolder) {
            *self.folder.lock().unwrap_or_else(|e| e.into_inner()) = folder;
        }

        fn link(&self) -> AgentLink {
            AgentLink { socket: self.folder().vsock(), port: self.port }
        }

        /// Stops taking the guest's connections to the proxy. Those open
        /// end with the VM.
        fn stop_egress(&self) {
            if let Some(task) = self.egress.lock().unwrap_or_else(|e| e.into_inner()).take() {
                task.abort();
            }
        }

        fn hello(&self) -> AgentHello {
            *self.hello.lock().unwrap_or_else(|e| e.into_inner())
        }

        fn set_hello(&self, hello: AgentHello) {
            *self.hello.lock().unwrap_or_else(|e| e.into_inner()) = hello;
        }
    }

    /// A Firecracker to start: its name in its own log, the limits of its
    /// cgroup, and its console log.
    #[derive(Clone, Copy)]
    struct Launch<'a> {
        name: &'a str,
        limits: &'a Limits,
        log: &'a str,
    }

    /// Every template this process knows of, shared by its backends: the
    /// VM and hosting offers can boot the same image in the same shape.
    fn templates() -> &'static template::Templates {
        static T: std::sync::OnceLock<template::Templates> = std::sync::OnceLock::new();
        T.get_or_init(Default::default)
    }

    /// Counts the warm pool's VMs, so each gets a name of its own.
    static POOLED: AtomicU32 = AtomicU32::new(0);

    /// The name of this process's `n`th warm pool VM: `p`, the process's
    /// ID and the count, in hex, at most 16 characters. No two VMs of one
    /// process share it, and the process ID keeps a service that starts
    /// again off the names of VMs a crash left behind.
    pub(super) fn pool_name(n: u32) -> String {
        format!("p{:x}-{n:x}", std::process::id())
    }

    /// Why no VM may start in `folder`: a Firecracker answers on its API
    /// socket, or a process is left in its cgroup. Every VM's folder and
    /// cgroup have names of their own, so this trips only on a VM that
    /// something before left running; it keeps a new VM from deleting a
    /// live one's chroot and binding its sockets.
    pub(super) async fn held(folder: &VmFolder) -> Option<String> {
        let socket = folder.api_socket();
        if UnixStream::connect(&socket).await.is_ok() {
            return Some(format!("a Firecracker answers on {socket}"));
        }
        cgroup_populated(&folder.cgroup).then(|| format!("cgroup {CGROUP_ROOT}/{} has processes", folder.cgroup))
    }

    fn cgroup_populated(name: &str) -> bool {
        std::fs::read_to_string(format!("{CGROUP_ROOT}/{name}/cgroup.events"))
            .is_ok_and(|ev| ev.lines().any(|l| l.trim() == "populated 1"))
    }

    /// Restored, paused guests by template, ready for a session.
    #[derive(Default)]
    pub(super) struct Pool {
        ready: std::sync::Mutex<HashMap<String, Vec<Pooled>>>,
        /// Templates whose pool is being filled now.
        filling: std::sync::Mutex<std::collections::HashSet<String>>,
        /// The cgroups of VMs of no session's that start or build now: a
        /// template's, or one for the pool. A jailed one is no child of
        /// this process, so the backend's end kills them through these.
        busy: std::sync::Mutex<std::collections::HashSet<String>>,
    }

    impl Pool {
        fn busy(&self, cgroup: &str, on: bool) {
            let mut busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
            if on {
                busy.insert(cgroup.to_string());
            } else {
                busy.remove(cgroup);
            }
        }
    }

    pub(super) struct Pooled {
        folder: VmFolder,
        proc: VmProc,
        /// The spare tap device it holds open, with a tap device.
        tap: Option<String>,
    }

    use crate::sleep::{allocated, now_ms};

    /// A refusal to touch a session that sleeps, whose workspace only its
    /// own woken guest may change.
    fn asleep_refusal(id: &SessionId, what: &str) -> HostError {
        HostError::Invalid(format!("session {id} is asleep; wake it before you {what}"))
    }

    async fn api(socket: &str, call: &ApiCall) -> Result<(), HostError> {
        let proto = |e: &dyn std::fmt::Display| HostError::Protocol(format!("{} {}: {e}", call.method, call.path));
        let stream = UnixStream::connect(socket).await?;
        let (mut sender, conn) =
            hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.map_err(|e| proto(&e))?;
        tokio::spawn(conn);
        let body = serde_json::to_vec(&call.body).map_err(|e| proto(&e))?;
        let req = Request::builder()
            .method(call.method.as_str())
            .uri(call.path.as_str())
            .header("host", "localhost")
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .body(Full::new(Bytes::from(body)))
            .map_err(|e| proto(&e))?;
        let resp = sender.send_request(req).await.map_err(|e| proto(&e))?;
        if resp.status().is_success() {
            return Ok(());
        }
        let status = resp.status();
        let text = resp.into_body().collect().await.map(|b| b.to_bytes()).unwrap_or_default();
        Err(proto(&format!("{status}: {}", String::from_utf8_lossy(&text))))
    }

    fn ms(since: Instant) -> u128 {
        since.elapsed().as_millis()
    }

    impl<R: Runner + 'static> Core<R> {
        fn jailer(&self) -> Option<&Jailer> {
            match &self.jail {
                JailState::On(j) => Some(j),
                _ => None,
            }
        }

        /// A copy of `from` that a chroot can link when `from` is on
        /// another file system, named by its path, size and time.
        fn link_cache(&self, from: &str) -> Option<String> {
            let j = self.jailer()?;
            let meta = std::fs::metadata(from).ok()?;
            let stamp = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let name = workspace::hex(&<sha2::Sha256 as sha2::Digest>::digest(
                format!("{from}\n{}\n{stamp}", meta.len()).as_bytes(),
            ));
            Some(format!("{}/files/{}", j.base, &name[..24]))
        }

        /// The folder a session's VM works in when it isn't from the warm
        /// pool.
        fn session_folder(&self, id: &SessionId, net: &SessionNet) -> VmFolder {
            match self.jailer() {
                Some(j) => {
                    let jail = j.jail(&jailer::session_jail_id(id), j.uid_for_slot(net.index));
                    VmFolder {
                        root: jail.root.clone(),
                        cgroup: jail.id.clone(),
                        own_dir: Some(jail.dir.clone()),
                        jail: Some(jail),
                    }
                }
                None => VmFolder {
                    root: self.config.paths(id).dir,
                    cgroup: id.as_str().to_string(),
                    jail: None,
                    own_dir: None,
                },
            }
        }

        /// A folder for a VM of no session's: a template or one in the
        /// warm pool, named `name`, running as spare ID `n` when jailed.
        /// Without the jailer its cgroup starts with `_`, which no
        /// session's ID, and so no session's cgroup, starts with.
        fn spare_folder(&self, name: &str, n: u32, plain_root: String) -> VmFolder {
            match self.jailer() {
                Some(j) => {
                    let jail = j.jail(name, j.spare_uid(n));
                    VmFolder {
                        root: jail.root.clone(),
                        cgroup: name.to_string(),
                        own_dir: Some(jail.dir.clone()),
                        jail: Some(jail),
                    }
                }
                None => VmFolder {
                    root: plain_root.clone(),
                    cgroup: format!("_{name}"),
                    jail: None,
                    own_dir: Some(plain_root),
                },
            }
        }

        /// Starts a Firecracker that works in `folder` and waits for its
        /// API socket. It runs no VM yet. `prepare` puts the VM's files in
        /// the folder first. It refuses a folder a live VM holds.
        async fn spawn(&self, folder: &VmFolder, launch: Launch<'_>, prepare: Vec<Step>) -> Result<VmProc, HostError> {
            let Launch { name, limits, log } = launch;
            if let Some(why) = held(folder).await {
                return Err(HostError::Invalid(format!("{name} can't start in {}: {why}", folder.root)));
            }
            if let Some(jail) = &folder.jail {
                // A chroot from a run before goes first: the jailer copies
                // Firecracker into it and won't write over a file there.
                let mut steps =
                    vec![Step::RemoveDir { path: jail.dir.clone() }, Step::MkDir { path: jail.root.clone() }];
                steps.extend(privileged::cgroup_down(&jail.id));
                execute(&self.runner, &steps).await?;
                if let Some(j) = self.jailer() {
                    j.link_program(false)
                        .map_err(|e| HostError::Io(std::io::Error::new(e.kind(), format!("{}: {e}", j.exec_file))))?;
                }
            } else {
                execute(&self.runner, &[Step::MkDir { path: folder.root.clone() }]).await?;
                for stale in [folder.api_socket(), folder.vsock()] {
                    let _ = tokio::fs::remove_file(stale).await;
                }
            }
            execute(&self.runner, &prepare).await?;
            let log_file = || std::fs::OpenOptions::new().create(true).append(true).open(log);
            let mut proc = match (&folder.jail, self.jailer()) {
                (Some(jail), Some(j)) => {
                    let cmd = j.command(jail, limits);
                    let mut jailer = Command::new(&cmd.program)
                        .args(&cmd.args)
                        .stdin(Stdio::null())
                        .stdout(log_file()?)
                        .stderr(log_file()?)
                        .kill_on_drop(true)
                        .spawn()?;
                    // With a new PID namespace the jailer starts Firecracker
                    // and exits.
                    let status = tokio::time::timeout(Duration::from_secs(10), jailer.wait())
                        .await
                        .map_err(|_| HostError::Timeout(format!("the jailer for {name} never exited")))??;
                    if !status.success() {
                        return Err(vm::stopped(log, format!("the jailer for {name} failed ({status})")));
                    }
                    let pid_file = j.pid_file(jail);
                    let pid = std::fs::read_to_string(&pid_file)
                        .ok()
                        .and_then(|p| p.trim().parse().ok())
                        .ok_or_else(|| HostError::Protocol(format!("the jailer left no PID in {pid_file}")))?;
                    VmProc::Jailed { pid, cgroup: jail.id.clone() }
                }
                _ => {
                    let child = Command::new(&self.config.firecracker)
                        .args(["--api-sock", &folder.api_socket(), "--id", name])
                        .current_dir(&folder.root)
                        .stdin(Stdio::null())
                        .stdout(log_file()?)
                        .stderr(log_file()?)
                        .kill_on_drop(true)
                        .spawn()?;
                    let mut proc = VmProc::Plain(child);
                    // The VM doesn't run until InstanceStart or a snapshot's
                    // load, so joining the cgroup now still covers all of
                    // its work.
                    let pid = proc.pid().unwrap_or(0);
                    if let Err(e) = execute(&self.runner, &privileged::cgroup_join(&folder.cgroup, pid)).await {
                        let _ = proc.kill().await;
                        return Err(e);
                    }
                    proc
                }
            };
            let deadline = Instant::now() + Duration::from_secs(5);
            while !Path::new(&folder.api_socket()).exists() {
                if let Some(status) = proc.ended()? {
                    return Err(vm::stopped(
                        log,
                        format!("Firecracker ended ({status}) before its API socket appeared"),
                    ));
                }
                if Instant::now() > deadline {
                    let _ = proc.kill().await;
                    return Err(HostError::Timeout(format!(
                        "Firecracker's API socket {} never appeared",
                        folder.api_socket()
                    )));
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            Ok(proc)
        }

        /// Kills a VM of no session's and takes down what it had.
        async fn end_spare(&self, folder: &VmFolder, mut proc: VmProc, tap: Option<&str>) {
            let _ = proc.kill().await;
            let mut steps = privileged::cgroup_down(&folder.cgroup);
            if let Some(tap) = tap {
                steps.extend(privileged::spare_tap_down(tap));
            }
            if let Some(dir) = &folder.own_dir {
                steps.push(Step::RemoveDir { path: dir.clone() });
            }
            if let Err(e) = execute(&self.runner, &steps).await {
                log::warn!("a VM of no session's, in {}, left something behind: {e}", folder.root);
            }
        }

        /// The template for a session's key: ready, or `None` while there
        /// is none, in which case one is built in the background unless a
        /// build failed before.
        fn template_for(self: &Arc<Self>, spec: &SessionSpec, net: &SessionNet) -> Option<Arc<TemplateFiles>> {
            if !self.config.snapshots.fits(&spec.limits) {
                return None;
            }
            let key = match templates().key(&self.config, spec, &net.proxy.to_string()) {
                Ok(k) => k,
                Err(e) => {
                    log::warn!("session {} boots: its template's key can't be worked out: {e}", spec.id);
                    return None;
                }
            };
            let id = key.id();
            let slot = format!("{}/{id}", self.config.templates_dir());
            match templates().state(&slot) {
                Some(TemplateState::Ready(t)) => {
                    template::touch(&t);
                    return Some(t);
                }
                Some(TemplateState::Building | TemplateState::Failed(_)) => return None,
                None => {}
            }
            if let Some(found) = template::on_disk(&self.config.templates_dir(), &key) {
                template::touch(&found);
                let t = Arc::new(found);
                let cached = t.clone();
                tokio::task::spawn_blocking(move || template::warm(&cached));
                templates().set(&slot, TemplateState::Ready(t.clone()));
                self.clone().fill_pool(t.clone(), spec.limits);
                return Some(t);
            }
            if templates().claim_build(&slot) {
                let core = self.clone();
                let limits = spec.limits;
                tokio::spawn(async move {
                    let started = Instant::now();
                    match core.build_template(&key, &limits).await {
                        Ok(t) => {
                            log::info!("template {id} built in {} ms, in {}", ms(started), t.dir);
                            let t = Arc::new(t);
                            templates().set(&slot, TemplateState::Ready(t.clone()));
                            core.clone().fill_pool(t, limits);
                        }
                        Err(e) => {
                            log::warn!(
                                "template {id} can't be built, so sessions of its kind boot until the service starts \
                                 again: {e}"
                            );
                            templates().set(&slot, TemplateState::Failed(e.to_string()));
                        }
                    }
                });
            }
            None
        }

        /// Boots a template's VM, waits for its agent, and writes its
        /// snapshot to the templates folder.
        async fn build_template(&self, key: &TemplateKey, limits: &Limits) -> Result<TemplateFiles, HostError> {
            let id = key.id();
            let dir = self.config.templates_dir();
            let work = format!("{dir}/.{id}{}", template::building_suffix());
            execute(&self.runner, &[Step::RemoveDir { path: work.clone() }, Step::MkDir { path: work.clone() }])
                .await?;
            template::sweep(&dir, key);
            let in_use = |path: &str| matches!(templates().state(path), Some(TemplateState::Ready(_)));
            template::make_room(&dir, &in_use).map_err(HostError::NotSupported)?;
            let name = format!("t{id}");
            let folder = self.spare_folder(&name, 0, work.clone());
            let tap = (!self.config.vsock_egress).then(|| template::template_tap(&id));
            let log = format!("{work}/console.log");
            let mut steps = Vec::new();
            if let Some(tap) = &tap {
                steps.extend(privileged::spare_tap_up(tap, folder.uid()));
            }
            if folder.jail.is_none() {
                steps.extend(privileged::cgroup_up(&folder.cgroup, limits));
            } else {
                steps.extend(privileged::cgroup_parent_up());
            }
            execute(&self.runner, &steps).await?;
            let mut prepare = vec![Step::SparseFile { path: folder.path(WORKSPACE_IMAGE), bytes: key.disk_bytes }];
            if let Some(j) = &folder.jail {
                prepare.push(Step::Chown { path: folder.path(WORKSPACE_IMAGE), uid: j.uid, gid: j.gid });
                prepare.extend(folder.link(&self.config.kernel, KERNEL, self.link_cache(&self.config.kernel), false));
            }
            prepare.extend(folder.link(&key.image_path, ROOTFS, self.link_cache(&key.image_path), false));
            let launch = Launch { name: &name, limits, log: &log };
            self.pool.busy(&folder.cgroup, true);
            let mut result = match self.spawn(&folder, launch, prepare).await {
                Err(e) => Err(e),
                Ok(mut proc) => {
                    let r = self.snapshot_template(key, &folder, tap.as_deref(), &log, &mut proc).await;
                    let _ = proc.kill().await;
                    r
                }
            };
            self.pool.busy(&folder.cgroup, false);
            // The template's files leave its chroot before the chroot goes.
            if result.is_ok() && folder.jail.is_some() {
                for f in [template::STATE, template::MEMORY] {
                    if let Err(e) = tokio::fs::rename(folder.path(f), format!("{work}/{f}")).await {
                        result = Err(e.into());
                    }
                }
            }
            let mut steps = privileged::cgroup_down(&folder.cgroup);
            if let Some(tap) = &tap {
                steps.extend(privileged::spare_tap_down(tap));
            }
            if let Some(j) = &folder.jail {
                steps.push(Step::RemoveDir { path: j.dir.clone() });
            }
            if let Err(e) = execute(&self.runner, &steps).await {
                log::warn!("template {id}: its VM left something behind: {e}");
            }
            if let Err(e) = result {
                let _ = tokio::fs::remove_dir_all(&work).await;
                return Err(e);
            }
            let memory = format!("{work}/{}", template::MEMORY);
            let dig = HostCommand::new("fallocate", ["--dig-holes", memory.as_str()]);
            if let Err(e) = self.runner.run(&dig, b"", Some(Duration::from_secs(600))).await {
                log::warn!("template {id}: the zeros in its memory file stay on the disk: {e}");
            }
            // Only the snapshot, its key and the console log stay; the
            // template's files are read-only to every VM.
            if let Ok(entries) = std::fs::read_dir(&work) {
                for entry in entries.flatten() {
                    let n = entry.file_name().to_string_lossy().into_owned();
                    if ![template::STATE, template::MEMORY, "console.log"].contains(&n.as_str()) {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
            let key_json = serde_json::to_vec_pretty(key).map_err(|e| HostError::Protocol(e.to_string()))?;
            std::fs::write(format!("{work}/{}", template::KEY_FILE), key_json)?;
            for f in [template::STATE, template::MEMORY] {
                let path = format!("{work}/{f}");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444))?;
                }
                if self.jailer().is_some() {
                    execute(&self.runner, &[Step::Chown { path, uid: 0, gid: 0 }]).await?;
                }
            }
            let done = format!("{dir}/{id}");
            let _ = tokio::fs::remove_dir_all(&done).await;
            tokio::fs::rename(&work, &done).await?;
            let files = TemplateFiles { key: key.clone(), dir: done.clone() };
            let cached = files.clone();
            let _ = tokio::task::spawn_blocking(move || template::warm(&cached)).await;
            log::info!(
                "template {id}: {} bytes of its {} MiB memory kept",
                allocated(&format!("{done}/{}", template::MEMORY)),
                key.memory_mib
            );
            Ok(files)
        }

        /// Configures and boots a template's VM, waits for its agent, and
        /// writes its snapshot in the VM's folder.
        async fn snapshot_template(
            &self,
            key: &TemplateKey,
            folder: &VmFolder,
            tap: Option<&str>,
            log: &str,
            proc: &mut VmProc,
        ) -> Result<(), HostError> {
            let kernel = folder.sees(KERNEL, &self.config.kernel);
            for call in template::api_calls(&self.config, key, kernel, tap) {
                api(&folder.api_socket(), &call).await?;
            }
            let link = AgentLink { socket: folder.vsock(), port: self.config.agent_port };
            let hello = vm::wait_for_hello(&link, proc, self.config.boot_timeout_ms, log).await?;
            if !hello.adopt {
                return Err(HostError::NotSupported(
                    "the guest's ai6529-init was built before sessions started from snapshots, and boots no \
                     template; deploy/guest/build.sh builds one that does"
                        .into(),
                ));
            }
            vm::agent_op(&link, AgentOp::Sleep, b"", vm::SLEEP_READY, "readying the template for its snapshot").await?;
            api(&folder.api_socket(), &pause_call()).await?;
            // The memory file's page cache counts against the cgroup.
            execute(&self.runner, &privileged::cgroup_memory_unlimited(&folder.cgroup)).await?;
            api(&folder.api_socket(), &snapshot_create_call(template::STATE, template::MEMORY)).await
        }

        /// Loads `t` into a Firecracker that works in `folder`, paused,
        /// with its workspace put there by `workspace`, and with a tap
        /// device `tap`.
        async fn load_template(
            &self,
            t: &TemplateFiles,
            folder: &VmFolder,
            launch: Launch<'_>,
            workspace: Step,
            tap: Option<&str>,
        ) -> Result<VmProc, HostError> {
            let mut prepare = vec![workspace];
            if let Some(j) = &folder.jail {
                prepare.push(Step::Chown { path: folder.path(WORKSPACE_IMAGE), uid: j.uid, gid: j.gid });
            }
            prepare.extend(folder.link(&t.key.image_path, ROOTFS, self.link_cache(&t.key.image_path), false));
            let (state, memory) = (t.state(), t.memory());
            if folder.jail.is_some() {
                prepare.extend(folder.link(&state, template::STATE, None, false));
                prepare.extend(folder.link(&memory, template::MEMORY, None, false));
            }
            let mut proc = self.spawn(folder, launch, prepare).await?;
            let load =
                snapshot_load_call(folder.sees(template::STATE, &state), folder.sees(template::MEMORY, &memory), tap);
            if let Err(e) = api(&folder.api_socket(), &load).await {
                let _ = proc.kill().await;
                return Err(vm::stopped(launch.log, format!("the template {} didn't load: {e}", t.dir)));
            }
            Ok(proc)
        }

        /// Keeps the warm pool of `t` at its size, in the background.
        fn fill_pool(self: Arc<Self>, t: Arc<TemplateFiles>, limits: Limits) {
            let want = self.config.snapshots.warm_pool as usize;
            let id = t.key.id();
            if want == 0 || !self.pool.filling.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone()) {
                return;
            }
            tokio::spawn(async move {
                loop {
                    let have = self.pool.ready.lock().unwrap_or_else(|e| e.into_inner()).get(&id).map_or(0, Vec::len);
                    if have >= want || !self.usable(&t) {
                        break;
                    }
                    match self.pool_one(&t, &limits).await {
                        // A template given up while its guest loaded keeps
                        // no pool.
                        Ok(p) if !self.usable(&t) => {
                            self.end_spare(&p.folder, p.proc, p.tap.as_deref()).await;
                            break;
                        }
                        Ok(p) => self
                            .pool
                            .ready
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .entry(id.clone())
                            .or_default()
                            .push(p),
                        Err(e) => {
                            log::warn!("the warm pool of template {id} stays at {have}: {e}");
                            break;
                        }
                    }
                }
                self.pool.filling.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            });
        }

        /// One restored, paused guest for the warm pool, with a stand-in
        /// workspace and a spare tap device.
        async fn pool_one(&self, t: &TemplateFiles, limits: &Limits) -> Result<Pooled, HostError> {
            let n = POOLED.fetch_add(1, Ordering::SeqCst);
            let name = pool_name(n);
            let folder = self.spare_folder(&name, 1 + n, format!("{}/{name}", self.config.pool_dir()));
            // Each pool VM's spare tap device is its own: the counter
            // keeps names apart within this process.
            let tap = (!self.config.vsock_egress).then(|| format!("fc6529p{:x}", n));
            let mut steps = Vec::new();
            if let Some(tap) = &tap {
                steps.extend(privileged::spare_tap_up(tap, folder.uid()));
            }
            if folder.jail.is_none() {
                steps.extend(privileged::cgroup_up(&folder.cgroup, limits));
            } else {
                steps.extend(privileged::cgroup_parent_up());
            }
            execute(&self.runner, &steps).await?;
            let log = format!("{}/{name}.console.log", self.config.pool_dir());
            let _ = tokio::fs::create_dir_all(self.config.pool_dir()).await;
            let stand_in = Step::SparseFile { path: folder.path(WORKSPACE_IMAGE), bytes: t.key.disk_bytes };
            let launch = Launch { name: &name, limits, log: &log };
            self.pool.busy(&folder.cgroup, true);
            let loaded = self.load_template(t, &folder, launch, stand_in, tap.as_deref()).await;
            self.pool.busy(&folder.cgroup, false);
            match loaded {
                Ok(proc) => Ok(Pooled { folder, proc, tap }),
                Err(e) => {
                    let mut steps = privileged::cgroup_down(&folder.cgroup);
                    if let Some(tap) = &tap {
                        steps.extend(privileged::spare_tap_down(tap));
                    }
                    if let Some(d) = &folder.own_dir {
                        steps.push(Step::RemoveDir { path: d.clone() });
                    }
                    let _ = execute(&self.runner, &steps).await;
                    Err(e)
                }
            }
        }

        fn take_pooled(&self, t: &TemplateFiles) -> Option<Pooled> {
            self.pool.ready.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&t.key.id()).and_then(Vec::pop)
        }

        /// Whether sessions still start from `t`.
        fn usable(&self, t: &TemplateFiles) -> bool {
            let slot = format!("{}/{}", self.config.templates_dir(), t.key.id());
            matches!(templates().state(&slot), Some(TemplateState::Ready(_)))
        }

        /// Starts no more sessions from `t`, whose guest couldn't make its
        /// randomness and identity a session's own, and ends its warm
        /// pool. A new service tries it again.
        async fn give_up(&self, t: &TemplateFiles, why: &str) {
            let id = t.key.id();
            log::warn!("template {id}: its sessions boot until the service starts again, since its guest {why}");
            let slot = format!("{}/{id}", self.config.templates_dir());
            templates().set(&slot, TemplateState::Failed(format!("its guest {why}")));
            let pooled = self.pool.ready.lock().unwrap_or_else(|e| e.into_inner()).remove(&id).unwrap_or_default();
            for p in pooled {
                self.end_spare(&p.folder, p.proc, p.tap.as_deref()).await;
            }
        }

        /// Ends every VM in the warm pool.
        async fn drain_pool(&self) {
            let all: Vec<Pooled> =
                self.pool.ready.lock().unwrap_or_else(|e| e.into_inner()).drain().flat_map(|(_, v)| v).collect();
            for p in all {
                self.end_spare(&p.folder, p.proc, p.tap.as_deref()).await;
            }
        }
    }

    impl<R: Runner + 'static> FirecrackerBackend<R> {
        fn session(&self, id: &SessionId) -> Result<Arc<Session>, HostError> {
            let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.get(id).cloned().ok_or_else(|| HostError::UnknownSession(id.to_string()))
        }

        fn new_session(&self, spec: SessionSpec, net: SessionNet) -> Session {
            let paths = self.core.config.paths(&spec.id);
            let folder = self.core.session_folder(&spec.id, &net);
            Session::new(spec, net, paths, self.core.config.agent_port, folder)
        }

        /// The session, or one asleep in its folder since a run before,
        /// which becomes known from its record.
        fn known(&self, id: &SessionId) -> Result<Arc<Session>, HostError> {
            if let Ok(s) = self.session(id) {
                return Ok(s);
            }
            let paths = self.core.config.paths(id);
            let record = read_record(&paths).ok_or_else(|| HostError::UnknownSession(id.to_string()))?;
            if record.spec.id != *id {
                return Err(HostError::Invalid(format!(
                    "{} names session {}, not {id}",
                    record_path(&paths),
                    record.spec.id
                )));
            }
            let s = Arc::new(self.new_session(record.spec, record.net));
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            Ok(map.entry(id.clone()).or_insert(s).clone())
        }

        fn refused(&self) -> Result<(), HostError> {
            match &self.core.jail {
                JailState::Refused(why) => Err(HostError::NotSupported(why.clone())),
                _ => Ok(()),
            }
        }

        /// Takes the guest's connections to its proxy address, which
        /// Firecracker carries from vsock to `v.sock_3128` in the VM's
        /// folder, and hands each to the egress sink as the session's. It
        /// listens anew for each run, once the VM's folder is ready, since
        /// a jailed VM's chroot is made anew each time.
        fn listen_egress(&self, s: &Session, folder: &VmFolder) -> Result<(), HostError> {
            if !self.core.config.vsock_egress {
                return Ok(());
            }
            s.stop_egress();
            let mut task = s.egress.lock().unwrap_or_else(|e| e.into_inner());
            let socket = folder.egress_socket();
            let _ = std::fs::remove_file(&socket);
            let listener = tokio::net::UnixListener::bind(&socket)
                .map_err(|e| HostError::Io(std::io::Error::new(e.kind(), format!("{socket}: {e}"))))?;
            if let Some(j) = &folder.jail {
                // The jailed Firecracker connects to it as its own user.
                std::os::unix::fs::chown(&socket, Some(j.uid), Some(j.gid))?;
            }
            let (sink, net) = (self.egress.clone(), s.net.clone());
            *task = Some(tokio::spawn(async move {
                loop {
                    match listener.accept().await {
                        Ok((stream, _)) => sink.connection(&net, Box::new(stream)),
                        Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                    }
                }
            }));
            Ok(())
        }

        /// The steps that put a session's image and workspace in its VM's
        /// folder.
        fn session_files(&self, s: &Session, folder: &VmFolder) -> Vec<Step> {
            let core = &self.core;
            let mut steps = folder.link(&s.spec.image.path, ROOTFS, core.link_cache(&s.spec.image.path), false);
            steps.extend(folder.link(&s.paths.workspace_image, WORKSPACE_IMAGE, None, true));
            steps
        }

        /// Starts the session's VM and waits until its agent runs a
        /// command, from a warm pool's guest, a template, or a boot, the
        /// first that works. Starts none of the session's own processes.
        async fn bring_up(&self, s: &Session) -> Result<VmProc, HostError> {
            if let Some(t) = self.core.template_for(&s.spec, &s.net) {
                if let Some(p) = self.core.take_pooled(&t) {
                    self.core.clone().fill_pool(t.clone(), s.spec.limits);
                    match self.take_up_pooled(s, &t, p).await {
                        Ok(proc) => return Ok(proc),
                        Err(e) => log::warn!("session {}: a warm pool's guest didn't take: {e}", s.spec.id),
                    }
                }
                // A pool guest that refused its adoption gave the template
                // up, and a restore would fail the same way.
                if self.core.usable(&t) {
                    match self.restore(s, &t).await {
                        Ok(proc) => return Ok(proc),
                        Err(e) => log::warn!("session {} boots, since its template didn't restore: {e}", s.spec.id),
                    }
                }
            }
            self.boot(s).await
        }

        /// Starts Firecracker, boots the VM and waits until its agent runs
        /// a command.
        async fn boot(&self, s: &Session) -> Result<VmProc, HostError> {
            let started = Instant::now();
            let core = &self.core;
            let folder = core.session_folder(&s.spec.id, &s.net);
            s.set_folder(folder.clone());
            let mut prepare = self.session_files(s, &folder);
            if folder.jail.is_some() {
                prepare.extend(folder.link(&core.config.kernel, KERNEL, core.link_cache(&core.config.kernel), false));
            }
            let name = instance_id(&s.spec.id);
            let launch = Launch { name: &name, limits: &s.spec.limits, log: &s.paths.log };
            let mut proc = core.spawn(&folder, launch, prepare).await?;
            let configured = async {
                self.listen_egress(s, &folder)?;
                let kernel = folder.sees(KERNEL, &core.config.kernel);
                for call in api_calls(&core.config, &s.spec, &s.net, kernel) {
                    api(&folder.api_socket(), &call).await?;
                }
                vm::wait_for_agent(&s.link(), &s.spec, &s.net, &mut proc, core.config.boot_timeout_ms, &s.paths.log)
                    .await
            };
            match configured.await {
                Ok(()) => {
                    s.set_hello(vm::hello(&s.link()).await);
                    log::info!("session {} booted in {} ms", s.spec.id, ms(started));
                    Ok(proc)
                }
                Err(e) => {
                    let _ = proc.kill().await;
                    Err(e)
                }
            }
        }

        /// Resumes a VM that loaded template `t`, paused, and has the agent
        /// adopt it for the session. A guest that couldn't make its
        /// randomness and identity the session's fails it, and no later
        /// session starts from `t`.
        async fn adopt(
            &self,
            s: &Session,
            t: &TemplateFiles,
            folder: &VmFolder,
            proc: &mut VmProc,
        ) -> Result<(), HostError> {
            api(&folder.api_socket(), &resume_call()).await?;
            let with_tap = !self.core.config.vsock_egress;
            let notes = match vm::adopt(&s.link(), &s.spec, &s.net, with_tap, Duration::from_secs(10)).await {
                Err(HostError::Command { command, code: Some(ADOPT_TEMPLATE_UNUSABLE), stderr }) => {
                    self.core.give_up(t, &format!("refused session {}: {stderr}", s.spec.id)).await;
                    return Err(HostError::Command { command, code: Some(ADOPT_TEMPLATE_UNUSABLE), stderr });
                }
                r => r?,
            };
            if !notes.is_empty() {
                log::warn!("session {}'s restored guest said: {notes}", s.spec.id);
            }
            if let Some(status) = proc.ended()? {
                return Err(vm::stopped(&s.paths.log, format!("the restored VM ended ({status})")));
            }
            s.set_hello(vm::hello(&s.link()).await);
            Ok(())
        }

        /// Starts the session's VM from its template.
        async fn restore(&self, s: &Session, t: &TemplateFiles) -> Result<VmProc, HostError> {
            let started = Instant::now();
            let core = &self.core;
            let folder = core.session_folder(&s.spec.id, &s.net);
            s.set_folder(folder.clone());
            let workspace = match folder.jail {
                Some(_) => Step::HardLink {
                    from: s.paths.workspace_image.clone(),
                    to: folder.path(WORKSPACE_IMAGE),
                    cache: None,
                },
                None => Step::MkDir { path: folder.root.clone() },
            };
            let tap = (!core.config.vsock_egress).then(|| s.net.tap());
            let name = instance_id(&s.spec.id);
            let launch = Launch { name: &name, limits: &s.spec.limits, log: &s.paths.log };
            let mut proc = core.load_template(t, &folder, launch, workspace, tap.as_deref()).await?;
            let loaded = ms(started);
            let adopted = async {
                self.listen_egress(s, &folder)?;
                self.adopt(s, t, &folder, &mut proc).await
            };
            if let Err(e) = adopted.await {
                let _ = proc.kill().await;
                if folder.jail.is_some() {
                    let _ = execute(&core.runner, &privileged::cgroup_down(&folder.cgroup)).await;
                }
                return Err(e);
            }
            log::info!(
                "session {} restored from template {} in {} ms ({loaded} ms to load)",
                s.spec.id,
                t.key.id(),
                ms(started)
            );
            Ok(proc)
        }

        /// Gives the session a warm pool's guest: its workspace in place of
        /// the stand-in, its tap device, its limits, then the adoption.
        async fn take_up_pooled(&self, s: &Session, t: &TemplateFiles, p: Pooled) -> Result<VmProc, HostError> {
            let started = Instant::now();
            let core = &self.core;
            let Pooled { folder, mut proc, tap } = p;
            let mut steps = vec![Step::HardLink {
                from: s.paths.workspace_image.clone(),
                to: folder.path(WORKSPACE_IMAGE),
                cache: None,
            }];
            if let Some(j) = &folder.jail {
                steps.push(Step::Chown { path: folder.path(WORKSPACE_IMAGE), uid: j.uid, gid: j.gid });
            }
            // The VM's process moves into the session's own cgroup, at the
            // session's limits, where the service and the sandbox helper's
            // client find its CPU time. A cgroup v2 can't be renamed.
            let own = core.session_folder(&s.spec.id, &s.net);
            let pool_cgroup = folder.cgroup.clone();
            if cgroup_populated(&own.cgroup) {
                core.end_spare(&folder, proc, tap.as_deref()).await;
                return Err(HostError::Invalid(format!(
                    "session {}'s cgroup {CGROUP_ROOT}/{} has processes, so no VM joins it",
                    s.spec.id, own.cgroup
                )));
            }
            if own.jail.is_some() {
                steps.extend(privileged::cgroup_up(&own.cgroup, &s.spec.limits));
            }
            steps.extend(privileged::cgroup_join(&own.cgroup, proc.pid().unwrap_or(0)));
            steps.extend(privileged::cgroup_down(&pool_cgroup));
            let folder = VmFolder { cgroup: own.cgroup.clone(), ..folder };
            if let VmProc::Jailed { cgroup, .. } = &mut proc {
                cgroup.clone_from(&own.cgroup);
            }
            let swapped = async {
                execute(&core.runner, &steps).await?;
                api(&folder.api_socket(), &workspace_swap_call()).await?;
                if let Some(spare) = &tap {
                    execute(&core.runner, &privileged::tap_take_over(spare, &s.net)).await?;
                }
                Ok::<(), HostError>(())
            };
            let adopted = match swapped.await {
                Ok(()) => {
                    let handed = ms(started);
                    // From here the VM is the session's: its tap device has
                    // the session's name, and its folder goes when it ends.
                    s.set_folder(folder.clone());
                    let r = async {
                        self.listen_egress(s, &folder)?;
                        self.adopt(s, t, &folder, &mut proc).await
                    };
                    r.await.map(|()| handed)
                }
                Err(e) => Err(e),
            };
            let handed = match adopted {
                Ok(handed) => handed,
                Err(e) => {
                    // The session falls back to its template or a boot, with
                    // a tap device of its own again: the pool's may have taken
                    // its name, and belongs to the pool VM's user.
                    // Wherever the move got to, both cgroups go, and
                    // without the jailer the session makes its own again.
                    let mut steps = privileged::cgroup_kill(&pool_cgroup);
                    steps.extend(privileged::cgroup_down(&pool_cgroup));
                    let _ = execute(&core.runner, &steps).await;
                    core.end_spare(&folder, proc, tap.as_deref()).await;
                    let mut steps = Vec::new();
                    if tap.is_some() {
                        steps.extend(privileged::tap_down(&s.net));
                        steps.extend(privileged::tap_up_owned(&s.net, own.uid()));
                    }
                    if own.jail.is_none() {
                        steps.extend(privileged::cgroup_up(s.spec.id.as_str(), &s.spec.limits));
                    }
                    if let Err(e) = execute(&core.runner, &steps).await {
                        log::warn!("session {}: its tap device or cgroup didn't come back: {e}", s.spec.id);
                    }
                    return Err(e);
                }
            };
            log::info!(
                "session {} started from the warm pool in {} ms ({handed} ms to hand the guest over)",
                s.spec.id,
                ms(started)
            );
            Ok(proc)
        }

        /// Ends a VM whose memory is saved, or whose wake failed, and takes
        /// its tap device and cgroup down. Its files stay.
        async fn end_vm(&self, s: &Session, mut proc: VmProc) {
            let _ = proc.kill().await;
            s.stop_egress();
            let folder = s.folder();
            if let Err(e) = execute(&self.core.runner, &self.core.config.plan_sleep(&s.net, &folder.cgroup)).await {
                log::warn!("session {}: its tap device or cgroup didn't come down: {e}", s.spec.id);
            }
        }

        /// Removes a VM folder of the VM's own, once the VM has ended.
        async fn drop_folder(&self, s: &Session) {
            if let Some(dir) = s.folder().own_dir {
                if let Err(e) = execute(&self.core.runner, &[Step::RemoveDir { path: dir.clone() }]).await {
                    log::warn!("session {}: {dir} stays: {e}", s.spec.id);
                }
            }
        }

        /// Freezes the guest, pauses the VM and writes its snapshot, then
        /// moves the files into the session's folder. On an error the
        /// caller puts the VM back with [`Self::undo_sleep`].
        async fn save(&self, s: &Session, generation: u32) -> Result<SleepFiles, HostError> {
            vm::ready_for_sleep(&s.link(), &s.spec).await?;
            let folder = s.folder();
            let files = SleepFiles::new(&s.paths, generation);
            let (state, memory) = SleepFiles::names(generation);
            let saved = async {
                api(&folder.api_socket(), &pause_call()).await?;
                execute(&self.core.runner, &privileged::cgroup_memory_unlimited(&folder.cgroup)).await?;
                api(&folder.api_socket(), &snapshot_create_call(&state, &memory)).await?;
                if folder.root != s.paths.dir {
                    tokio::fs::rename(folder.path(&state), &files.state).await?;
                    tokio::fs::rename(folder.path(&memory), &files.memory).await?;
                }
                Ok::<(), HostError>(())
            };
            if let Err(e) = saved.await {
                for f in [&files.state, &files.memory, &folder.path(&state), &folder.path(&memory)] {
                    let _ = tokio::fs::remove_file(f).await;
                }
                return Err(e);
            }
            Ok(files)
        }

        /// Puts the VM back as it was after a sleep that failed part way.
        async fn undo_sleep(&self, s: &Session) {
            let folder = s.folder();
            let limit = privileged::cgroup_memory_limit(&folder.cgroup, &s.spec.limits);
            if let Err(e) = execute(&self.core.runner, &limit).await {
                log::warn!("session {}: its memory limit didn't come back after a failed sleep: {e}", s.spec.id);
            }
            let _ = api(&folder.api_socket(), &resume_call()).await;
            if let Err(e) = vm::woke(&s.link(), &s.spec, Duration::from_secs(10)).await {
                log::warn!("session {}: its processes may still be frozen after a failed sleep: {e}", s.spec.id);
            }
        }

        /// A wake's files in the VM's folder, and how Firecracker names
        /// them. A record from 0.1.0-rc.7 names the image and the
        /// workspace by their full paths, so a chroot gets links there too.
        fn wake_files(&self, s: &Session, folder: &VmFolder, record: &SleepRecord, generation: u32) -> Vec<Step> {
            let core = &self.core;
            let mut steps = self.session_files(s, folder);
            if folder.jail.is_some() {
                let files = SleepFiles::new(&s.paths, generation);
                let (state, memory) = SleepFiles::names(generation);
                steps.extend(folder.link(&files.state, &state, None, false));
                steps.extend(folder.link(&files.memory, &memory, None, false));
                if record.layout < RELATIVE_LAYOUT {
                    for (from, writable) in [(&s.spec.image.path, false), (&s.paths.workspace_image, true)] {
                        let inside = format!("{}{from}", folder.root);
                        if let Some(parent) = Path::new(&inside).parent() {
                            steps.push(Step::MkDir { path: parent.to_string_lossy().into_owned() });
                        }
                        let rel = from.trim_start_matches('/');
                        let cache = if writable { None } else { core.link_cache(from) };
                        steps.extend(folder.link(from, rel, cache, writable));
                    }
                }
            }
            steps
        }
    }

    impl<R: Runner + 'static> Backend for FirecrackerBackend<R> {
        fn name(&self) -> &'static str {
            "firecracker"
        }

        fn readiness(&self) -> Result<Vec<String>, String> {
            match &self.core.jail {
                JailState::Refused(why) => Err(why.clone()),
                jail => Ok(notes(jail, self.core.network_without(), &self.core.config.snapshots)),
            }
        }

        fn network_refusal(&self) -> Option<String> {
            network_refusal(&self.core.jail, self.core.network_without())
        }

        fn create<'a>(
            &'a self,
            spec: &'a SessionSpec,
            net: &'a SessionNet,
            restore_from: Option<&'a Path>,
        ) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move {
                spec.validate()?;
                self.refused()?;
                if !Path::new("/dev/kvm").exists() {
                    return Err(HostError::NotSupported("Firecracker needs KVM, and /dev/kvm is missing".into()));
                }
                let restore = restore_from.map(|p| p.to_string_lossy().into_owned());
                let session = self.new_session(spec.clone(), net.clone());
                let folder = session.folder();
                let steps = self.core.config.plan_create(spec, net, restore.as_deref(), folder.uid());
                if let Err(e) = execute(&self.core.runner, &steps).await {
                    let undo = self.core.config.plan_destroy(&spec.id, net, &folder.cgroup, folder.own_dir.as_deref());
                    let _ = execute(&self.core.runner, &undo).await;
                    return Err(e);
                }
                self.sessions.lock().unwrap_or_else(|e| e.into_inner()).insert(spec.id.clone(), Arc::new(session));
                Ok(())
            })
        }

        fn start<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move {
                self.refused()?;
                let s = self.session(id)?;
                let mut vm = s.vm.lock().await;
                if let Some(c) = vm.as_mut() {
                    if c.ended()?.is_none() {
                        return Err(HostError::Invalid(format!("{id} is already running")));
                    }
                }
                if sleeping(&s.paths) {
                    return Err(asleep_refusal(id, "start it"));
                }
                s.main.end();
                let mut proc = self.bring_up(&s).await?;
                let req = vm::agent_request(&s.spec, &s.net, &ExecRequest::new(s.spec.process.argv.clone()));
                if let Err(e) = s.main.start(&s.link(), s.hello(), req).await {
                    let _ = proc.kill().await;
                    return Err(e);
                }
                *vm = Some(proc);
                Ok(())
            })
        }

        fn exec<'a>(&'a self, id: &'a SessionId, req: &'a ExecRequest) -> BoxFuture<'a, Result<ExecOutput, HostError>> {
            Box::pin(async move {
                let s = self.session(id)?;
                vm::exec(&s.link(), &s.spec, &s.net, req).await
            })
        }

        fn checkpoint<'a>(
            &'a self,
            id: &'a SessionId,
            checkpoints: &'a Path,
        ) -> BoxFuture<'a, Result<Checkpoint, HostError>> {
            Box::pin(async move {
                let s = self.session(id)?;
                let mut vm = s.vm.lock().await;
                let running = match vm.as_mut() {
                    Some(c) => c.ended()?.is_none(),
                    None => false,
                };
                if running {
                    drop(vm);
                    return vm::write_checkpoint(&s.link(), &s.spec, checkpoints).await;
                }
                if sleeping(&s.paths) {
                    return Err(asleep_refusal(id, "checkpoint it"));
                }
                // A VM that is off has no agent to ask, so it starts again,
                // without the session's process, for the agent to write
                // the tar. The host kernel never mounts the workspace,
                // whose file system the session could have shaped to
                // attack it.
                let mut proc = self.bring_up(&s).await?;
                let result = vm::write_checkpoint(&s.link(), &s.spec, checkpoints).await;
                let halted = vm::halt(&s.link(), &mut proc, self.core.config.stop_grace_ms).await;
                let cp = result?;
                halted?;
                Ok(cp)
            })
        }

        fn status<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<GuestStatus, HostError>> {
            Box::pin(async move {
                let s = self.known(id)?;
                let mut vm = s.vm.lock().await;
                Ok(match vm.as_mut() {
                    None if sleeping(&s.paths) => GuestStatus::Asleep,
                    None => GuestStatus::Created,
                    Some(c) => match c.ended()? {
                        None => match s.main.exit(&s.link()).await {
                            None => GuestStatus::Running,
                            // The main process ended; the VM runs until the
                            // session stops, so commands still run in it.
                            Some(code) => GuestStatus::Exited(code),
                        },
                        Some(_) => GuestStatus::Exited(s.main.known_exit().flatten()),
                    },
                })
            })
        }

        fn stop<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move {
                let s = self.session(id)?;
                let mut vm = s.vm.lock().await;
                let result = match vm.as_mut() {
                    Some(c) => vm::halt(&s.link(), c, self.core.config.stop_grace_ms).await,
                    None => Ok(()),
                };
                s.main.end();
                result
            })
        }

        fn destroy<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move {
                let s = self.known(id)?;
                if let Some(mut c) = s.vm.lock().await.take() {
                    let _ = c.kill().await;
                }
                s.stop_egress();
                s.main.end();
                let folder = s.folder();
                let steps = self.core.config.plan_destroy(id, &s.net, &folder.cgroup, folder.own_dir.as_deref());
                execute(&self.core.runner, &steps).await?;
                self.sessions.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
                Ok(())
            })
        }

        fn sleep<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<SleepInfo, HostError>> {
            Box::pin(async move {
                let s = self.session(id)?;
                let mut vm = s.vm.lock().await;
                let running = match vm.as_mut() {
                    Some(c) => c.ended()?.is_none(),
                    None => false,
                };
                if !running {
                    return Err(HostError::Invalid(format!("session {id}'s VM isn't running, so it can't sleep")));
                }
                if !s.hello().sleep || !s.main.detached() {
                    return Err(HostError::NotSupported(format!(
                        "the guest agent in session {id}'s image can't sleep: its Linux guest was built before \
                         sleeping sessions, and deploy/guest/build.sh builds one that can"
                    )));
                }
                let generation = read_record(&s.paths).map(|r| r.info.generation).unwrap_or(0) + 1;
                let started = Instant::now();
                let files = match self.save(&s, generation).await {
                    Ok(files) => files,
                    Err(e) => {
                        self.undo_sleep(&s).await;
                        return Err(e);
                    }
                };
                let memory_bytes = s.spec.limits.memory_mib() << 20;
                let mut spec = s.spec.clone();
                spec.egress = Default::default();
                spec.trust = None;
                let mut record = SleepRecord {
                    format: 1,
                    backend: "firecracker".into(),
                    spec,
                    net: s.net.clone(),
                    info: SleepInfo {
                        generation,
                        slept_ms: now_ms(),
                        disk_bytes: 0,
                        memory_bytes,
                        memory_kept_bytes: memory_bytes,
                        took_ms: 0,
                    },
                    woken_ms: None,
                    layout: RELATIVE_LAYOUT,
                };
                // Recorded before the VM's process ends: from here a wake can
                // take the session up, whatever fails after.
                if let Err(e) = write_record(&s.paths, &record) {
                    for f in [&files.state, &files.memory] {
                        let _ = tokio::fs::remove_file(f).await;
                    }
                    self.undo_sleep(&s).await;
                    return Err(HostError::Io(std::io::Error::new(
                        e.kind(),
                        format!("session {id}'s sleep can't be recorded in {}: {e}", record_path(&s.paths)),
                    )));
                }
                if let Some(proc) = vm.take() {
                    self.end_vm(&s, proc).await;
                }
                self.drop_folder(&s).await;
                // The memory file's zeros, mostly pages the guest freed or
                // never used, become holes.
                let dig = HostCommand::new("fallocate", ["--dig-holes", files.memory.as_str()]);
                if let Err(e) = self.core.runner.run(&dig, b"", Some(Duration::from_secs(600))).await {
                    log::warn!("session {id}: the zeros in {} stay on the disk: {e}", files.memory);
                }
                let previous = SleepFiles::new(&s.paths, generation - 1);
                for f in [&previous.state, &previous.memory] {
                    let _ = tokio::fs::remove_file(f).await;
                }
                record.info.memory_kept_bytes = allocated(&files.memory);
                record.info.disk_bytes =
                    record.info.memory_kept_bytes + allocated(&files.state) + allocated(&s.paths.workspace_image);
                record.info.took_ms = started.elapsed().as_millis() as u64;
                if let Err(e) = write_record(&s.paths, &record) {
                    log::warn!("session {id} sleeps, but its record keeps no sizes: {e}");
                }
                log::info!(
                    "session {id} sleeps as generation {generation}: {} of its {} bytes of memory kept, {} bytes on \
                     the disk in all, in {} ms",
                    record.info.memory_kept_bytes,
                    memory_bytes,
                    record.info.disk_bytes,
                    record.info.took_ms
                );
                Ok(record.info)
            })
        }

        fn wake<'a>(&'a self, id: &'a SessionId, generation: u32) -> BoxFuture<'a, Result<WakeInfo, HostError>> {
            Box::pin(async move {
                self.refused()?;
                let s = self.known(id)?;
                let mut vm = s.vm.lock().await;
                if let Some(c) = vm.as_mut() {
                    if c.ended()?.is_none() {
                        return Err(HostError::Invalid(format!("session {id} runs; it isn't asleep")));
                    }
                }
                let mut record = read_record(&s.paths)
                    .ok_or_else(|| HostError::Invalid(format!("session {id} has no sleep to wake from here")))?;
                if record.info.generation != generation {
                    return Err(HostError::Invalid(format!(
                        "session {id} sleeps as generation {}, not {generation}",
                        record.info.generation
                    )));
                }
                if let Some(at) = record.woken_ms {
                    return Err(HostError::Invalid(format!(
                        "generation {generation} of session {id} woke at Unix millisecond {at}; a generation wakes once"
                    )));
                }
                let started = Instant::now();
                let core = &self.core;
                let folder = core.session_folder(id, &s.net);
                s.set_folder(folder.clone());
                if let Err(e) = execute(&core.runner, &core.config.plan_wake(&s.spec, &s.net, folder.uid())).await {
                    let _ = execute(&core.runner, &core.config.plan_sleep(&s.net, &folder.cgroup)).await;
                    return Err(e);
                }
                let prepare = self.wake_files(&s, &folder, &record, generation);
                let name = instance_id(id);
                let spawned = async {
                    let proc = core
                        .spawn(&folder, Launch { name: &name, limits: &s.spec.limits, log: &s.paths.log }, prepare)
                        .await?;
                    if let Err(e) = self.listen_egress(&s, &folder) {
                        let mut proc = proc;
                        let _ = proc.kill().await;
                        return Err(e);
                    }
                    Ok(proc)
                };
                let proc = match spawned.await {
                    Ok(c) => c,
                    Err(e) => {
                        s.stop_egress();
                        let _ = execute(&core.runner, &core.config.plan_sleep(&s.net, &folder.cgroup)).await;
                        self.drop_folder(&s).await;
                        return Err(e);
                    }
                };
                let files = SleepFiles::new(&s.paths, generation);
                let (state, memory) = SleepFiles::names(generation);
                let tap = (!core.config.vsock_egress).then(|| s.net.tap());
                let load = snapshot_load_call(
                    folder.sees(&state, &files.state),
                    folder.sees(&memory, &files.memory),
                    tap.as_deref(),
                );
                if let Err(e) = api(&folder.api_socket(), &load).await {
                    self.end_vm(&s, proc).await;
                    self.drop_folder(&s).await;
                    return Err(vm::stopped(&s.paths.log, format!("session {id}'s snapshot didn't load: {e}")));
                }
                // The guest hasn't run yet. Once it does it writes to its
                // workspace, and its saved memory no longer matches the
                // disk, so the generation is marked first.
                record.woken_ms = Some(now_ms());
                if let Err(e) = write_record(&s.paths, &record) {
                    self.end_vm(&s, proc).await;
                    self.drop_folder(&s).await;
                    return Err(HostError::Io(std::io::Error::new(
                        e.kind(),
                        format!("session {id}'s wake can't be recorded in {}: {e}", record_path(&s.paths)),
                    )));
                }
                let resumed = async {
                    api(&folder.api_socket(), &resume_call()).await?;
                    vm::woke(&s.link(), &s.spec, Duration::from_secs(15)).await
                };
                let notes = match resumed.await {
                    Ok(notes) => notes,
                    Err(e) => {
                        self.end_vm(&s, proc).await;
                        self.drop_folder(&s).await;
                        return Err(vm::stopped(
                            &s.paths.log,
                            format!(
                                "session {id} loaded but didn't run again, and generation {generation} is spent: {e}"
                            ),
                        ));
                    }
                };
                let hello = vm::hello(&s.link()).await;
                s.set_hello(hello);
                if hello.main {
                    s.main.take_up_detached();
                }
                *vm = Some(proc);
                let took_ms = started.elapsed().as_millis() as u64;
                log::info!("session {id} woke from generation {generation} in {took_ms} ms");
                if !notes.is_empty() {
                    log::warn!("session {id} woke, and its guest said: {notes}");
                }
                Ok(WakeInfo { generation, took_ms, notes })
            })
        }

        fn cpu_usage_us(&self, id: &SessionId) -> Option<u64> {
            let cgroup = self.session(id).map(|s| s.folder().cgroup).unwrap_or_else(|_| id.to_string());
            privileged::cgroup_cpu_usage_us(&cgroup)
        }

        fn asleep(&self) -> BoxFuture<'_, Result<Vec<SleepRecord>, HostError>> {
            Box::pin(async move {
                let entries = match std::fs::read_dir(&self.core.config.sessions_dir) {
                    Ok(e) => e,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
                    Err(e) => return Err(e.into()),
                };
                let mut out = Vec::new();
                for entry in entries.flatten() {
                    let Ok(id) = SessionId::new(&entry.file_name().to_string_lossy()) else { continue };
                    let paths = self.core.config.paths(&id);
                    match read_record(&paths) {
                        Some(r) if r.woken_ms.is_none() && r.spec.id == id => {
                            self.known(&id)?;
                            out.push(r);
                        }
                        _ => {}
                    }
                }
                out.sort_by_key(|r| (r.info.slept_ms, r.spec.id.clone()));
                Ok(out)
            })
        }
    }

    impl<R: Runner + 'static> Drop for FirecrackerBackend<R> {
        fn drop(&mut self) {
            // The warm pool's VMs, and a template's being built, belong to
            // no session, so nothing else ends them. A jailed one is no
            // child of this process: its cgroup kills it now, whether or
            // not the runtime runs the clean-up below.
            let pool = &self.core.pool;
            let mut cgroups: Vec<String> =
                pool.busy.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect();
            cgroups.extend(pool.ready.lock().unwrap_or_else(|e| e.into_inner()).values().flatten().filter_map(|p| {
                match &p.proc {
                    VmProc::Jailed { cgroup, .. } => Some(cgroup.clone()),
                    VmProc::Plain(_) => None,
                }
            }));
            if self.core.jailer().is_some() {
                for c in cgroups {
                    let _ = std::fs::write(format!("{CGROUP_ROOT}/{c}/cgroup.kill"), "1");
                }
            }
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                let core = self.core.clone();
                let all: Vec<Pooled> =
                    core.pool.ready.lock().unwrap_or_else(|e| e.into_inner()).drain().flat_map(|(_, v)| v).collect();
                if all.is_empty() {
                    return;
                }
                rt.spawn(async move {
                    for mut p in all {
                        let _ = p.proc.kill().await;
                        let mut steps = privileged::cgroup_down(&p.folder.cgroup);
                        if let Some(tap) = &p.tap {
                            steps.extend(privileged::spare_tap_down(tap));
                        }
                        if let Some(d) = &p.folder.own_dir {
                            steps.push(Step::RemoveDir { path: d.clone() });
                        }
                        let _ = execute(&core.runner, &steps).await;
                    }
                });
            }
        }
    }

    impl<R: Runner + 'static> FirecrackerBackend<R> {
        /// Builds the template for `spec`'s key now, or waits for the one
        /// being built, and fills its warm pool. Tests and an operator's
        /// warm-up call it; sessions start a build themselves.
        pub async fn prepare_template(&self, spec: &SessionSpec, net: &SessionNet) -> Result<TemplateFiles, HostError> {
            if !self.core.config.snapshots.enabled {
                return Err(HostError::NotSupported("snapshots are off in this backend's config".into()));
            }
            if !self.core.config.snapshots.fits(&spec.limits) {
                return Err(HostError::NotSupported(format!(
                    "session {}'s limits aren't a shape this backend builds templates for",
                    spec.id
                )));
            }
            let deadline = Instant::now() + Duration::from_secs(300);
            loop {
                if let Some(t) = self.core.template_for(spec, net) {
                    return Ok((*t).clone());
                }
                let key = templates().key(&self.core.config, spec, &net.proxy.to_string()).map_err(HostError::Io)?;
                let slot = format!("{}/{}", self.core.config.templates_dir(), key.id());
                if let Some(TemplateState::Failed(why)) = templates().state(&slot) {
                    return Err(HostError::Protocol(why));
                }
                if Instant::now() > deadline {
                    return Err(HostError::Timeout(format!("template {} never finished", key.id())));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }

        /// How many restored, paused guests wait in the warm pool now.
        pub fn warm_pool_len(&self) -> usize {
            self.core.pool.ready.lock().unwrap_or_else(|e| e.into_inner()).values().map(Vec::len).sum()
        }

        /// The PIDs of the warm pool's Firecrackers, outside their PID
        /// namespaces, to measure what they hold.
        pub fn warm_pool_pids(&self) -> Vec<u32> {
            self.core
                .pool
                .ready
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .values()
                .flatten()
                .filter_map(|p| p.proc.pid())
                .collect()
        }

        /// Where the session's current Firecracker works, and its PID.
        pub fn vm_of(&self, id: &SessionId) -> Option<(VmFolder, Option<u32>)> {
            let s = self.session(id).ok()?;
            let pid = s.vm.try_lock().ok().and_then(|v| v.as_ref().and_then(VmProc::pid));
            Some((s.folder(), pid))
        }

        /// Ends the warm pool's VMs.
        pub async fn end_warm_pool(&self) {
            self.core.drain_pool().await;
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod stub {
    use std::path::Path;

    use super::*;
    use crate::backend::{Backend, ExecOutput, ExecRequest, GuestStatus};
    use crate::error::HostError;
    use crate::workspace::Checkpoint;
    use crate::BoxFuture;

    fn unsupported<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T, HostError>> {
        Box::pin(async {
            Err(HostError::NotSupported("Firecracker runs on Linux with KVM only; not supported on this OS".into()))
        })
    }

    impl<R: Runner + 'static> Backend for FirecrackerBackend<R> {
        fn name(&self) -> &'static str {
            "firecracker"
        }
        fn readiness(&self) -> Result<Vec<String>, String> {
            match &self.core.jail {
                JailState::Refused(why) => Err(why.clone()),
                jail => Ok(notes(jail, self.core.network_without(), &self.core.config.snapshots)),
            }
        }

        fn network_refusal(&self) -> Option<String> {
            network_refusal(&self.core.jail, self.core.network_without())
        }
        fn create<'a>(
            &'a self,
            _: &'a SessionSpec,
            _: &'a SessionNet,
            _: Option<&'a Path>,
        ) -> BoxFuture<'a, Result<(), HostError>> {
            unsupported()
        }
        fn start<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
            unsupported()
        }
        fn exec<'a>(&'a self, _: &'a SessionId, _: &'a ExecRequest) -> BoxFuture<'a, Result<ExecOutput, HostError>> {
            unsupported()
        }
        fn checkpoint<'a>(&'a self, _: &'a SessionId, _: &'a Path) -> BoxFuture<'a, Result<Checkpoint, HostError>> {
            unsupported()
        }
        fn status<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<GuestStatus, HostError>> {
            unsupported()
        }
        fn stop<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
            unsupported()
        }
        fn destroy<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
            unsupported()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{SessionRange, DEFAULT_PROXY};
    use crate::runner::to_shell;

    fn fixture() -> (FirecrackerConfig, SessionSpec, SessionNet) {
        let spec: SessionSpec = crate::fixtures::spec();
        (FirecrackerConfig::default(), spec, SessionNet::for_index(SessionRange::DEFAULT, 3, DEFAULT_PROXY))
    }

    #[test]
    fn api_calls_match_the_fixture() {
        let (config, spec, net) = fixture();
        let got = serde_json::to_value(api_calls(&config, &spec, &net, &config.kernel)).unwrap();
        crate::fixtures::check("work-session.firecracker.json", &(serde_json::to_string_pretty(&got).unwrap() + "\n"));
    }

    #[test]
    fn plans_match_the_fixture() {
        let (config, spec, net) = fixture();
        let mut steps = config.plan_create(&spec, &net, None, None);
        steps.extend(config.plan_destroy(&spec.id, &net, spec.id.as_str(), None));
        crate::fixtures::check("firecracker-plan.sh", &to_shell(&steps));
    }

    #[test]
    fn a_jailed_vms_plans_leave_its_cgroup_to_the_jailer_and_take_down_its_chroot() {
        let (config, spec, net) = fixture();
        let shell = to_shell(&config.plan_create(&spec, &net, None, Some(6_529_003)));
        assert!(shell.contains("mode tap user 6529003 group 6529003"), "{shell}");
        assert!(shell.contains("mkdir -p /sys/fs/cgroup/ai6529\n"), "{shell}");
        assert!(!shell.contains(&format!("ai6529/{}", spec.id)), "the jailer makes the VM's cgroup: {shell}");
        let down = to_shell(&config.plan_destroy(&spec.id, &net, "s0123456789a", Some("/srv/s/.jail/fc/s0123456789a")));
        for line in
            ["rmdir /sys/fs/cgroup/ai6529/s0123456789a", "rm -rf /srv/s/.jail/fc/s0123456789a", "ip link del fc6529t3"]
        {
            assert!(down.contains(line), "{line}: {down}");
        }
        let wake = to_shell(&config.plan_wake(&spec, &net, Some(6_529_003)));
        assert!(wake.contains("user 6529003") && !wake.contains(&format!("ai6529/{}", spec.id)), "{wake}");
    }

    #[test]
    fn vsock_egress_has_no_network_device() {
        let (mut config, spec, net) = fixture();
        config.vsock_egress = true;
        let calls = api_calls(&config, &spec, &net, &config.kernel);
        assert!(!calls.iter().any(|c| c.path.starts_with("/network-interfaces")));
        assert!(calls.iter().any(|c| c.path == "/vsock"));
        let args = boot_args(&config, &spec, &net);
        assert!(args.contains(" ai6529.egress_port=3128 ") && !args.contains("ip="), "{args}");
        assert!(args.contains(&format!("ai6529.proxy={}", net.proxy_url(None, None))), "{args}");
        let mut steps = config.plan_create(&spec, &net, None, None);
        steps.extend(config.plan_wake(&spec, &net, None));
        steps.extend(config.plan_sleep(&net, spec.id.as_str()));
        steps.extend(config.plan_destroy(&spec.id, &net, spec.id.as_str(), None));
        let shell = to_shell(&steps);
        assert!(!shell.contains("tuntap") && !shell.contains(&net.tap()), "{shell}");
        assert_eq!(
            config.egress_socket(&config.paths(&spec.id)),
            format!("{}/v.sock_3128", config.paths(&spec.id).dir)
        );
        let load = snapshot_load_call("t.vmstate", "t.memory", None);
        assert!(load.body.get("network_overrides").is_none(), "{load:?}");
    }

    #[test]
    fn a_load_puts_the_sessions_own_tap_and_socket_in_place_of_the_snapshots() {
        let load = snapshot_load_call("sleep-2.vmstate", "/s/w/sleep-2.memory", Some("fc6529t3"));
        assert_eq!(load.path, "/snapshot/load");
        assert_eq!(load.body["resume_vm"], false);
        assert_eq!(load.body["mem_backend"], json!({ "backend_type": "File", "backend_path": "/s/w/sleep-2.memory" }));
        assert_eq!(load.body["vsock_override"], json!({ "uds_path": "v.sock" }));
        assert_eq!(load.body["network_overrides"], json!([{ "iface_id": "eth0", "host_dev_name": "fc6529t3" }]));
        let create = snapshot_create_call("sleep-2.vmstate", "sleep-2.memory");
        assert_eq!(create.body["snapshot_path"], "sleep-2.vmstate");
        assert_eq!(workspace_swap_call().body["path_on_host"], "workspace.ext4");
    }

    #[test]
    fn a_vm_folder_links_into_a_chroot_and_points_elsewhere_without_one() {
        let plain = VmFolder { root: "/s/work-1".into(), cgroup: "work-1".into(), jail: None, own_dir: None };
        assert_eq!(plain.sees(KERNEL, "/k/vmlinux"), "/k/vmlinux");
        assert_eq!(
            to_shell(&plain.link("/img/debian.ext4", ROOTFS, None, false)),
            "#!/bin/sh\nset -e\nln -sfn /img/debian.ext4 /s/work-1/rootfs.ext4\n"
        );
        assert!(plain.link("/s/work-1/workspace.ext4", WORKSPACE_IMAGE, None, true).is_empty(), "already there");
        let jail = jailer::Jail {
            id: "s0123456789a".into(),
            dir: "/s/.jail/fc/s0123456789a".into(),
            root: "/s/.jail/fc/s0123456789a/root".into(),
            uid: 6_529_003,
            gid: 6_529_003,
        };
        let jailed = VmFolder {
            root: jail.root.clone(),
            cgroup: jail.id.clone(),
            own_dir: Some(jail.dir.clone()),
            jail: Some(jail),
        };
        assert_eq!(jailed.sees(KERNEL, "/k/vmlinux"), "vmlinux");
        let shell = to_shell(&jailed.link("/s/work-1/workspace.ext4", WORKSPACE_IMAGE, None, true));
        assert!(
            shell.contains("ln -f /s/work-1/workspace.ext4 /s/.jail/fc/s0123456789a/root/workspace.ext4"),
            "{shell}"
        );
        assert!(shell.contains("chown 6529003:6529003 /s/.jail/fc/s0123456789a/root/workspace.ext4"), "{shell}");
        assert_eq!(jailed.egress_socket(), "/s/.jail/fc/s0123456789a/root/v.sock_3128");
        assert_eq!(jailed.uid(), Some(6_529_003));
    }

    #[test]
    fn the_provider_page_hears_how_vms_run() {
        let off = notes(&JailState::Off, false, &SnapshotConfig::default());
        assert_eq!(off, ["Firecracker runs as this process's user, without its jailer"]);
        let snapshots = SnapshotConfig { enabled: true, warm_pool: 2, shapes: Vec::new() };
        let without = notes(&JailState::Without("no root".into()), false, &snapshots);
        assert_eq!(without[0], "no root");
        assert!(without[1].starts_with("sessions from the network don't run"), "{without:?}");
        assert!(without[2].contains("2 restored guests"), "{without:?}");
        let allowed = notes(&JailState::Without("no root".into()), true, &snapshots);
        assert_eq!(allowed.len(), 2, "the config lets them run: {allowed:?}");
    }

    #[test]
    fn instance_ids_keep_to_what_firecracker_takes() {
        assert_eq!(instance_id(&SessionId::new("work_1-a").unwrap()), "work-1-a");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn warm_pool_vms_never_share_a_name() {
        let names: std::collections::HashSet<String> = (0..10_000).map(linux::pool_name).collect();
        assert_eq!(names.len(), 10_000, "no count wraps back onto a name in use");
        assert_ne!(linux::pool_name(1), linux::pool_name(1 + 4096));
        let longest = linux::pool_name(u32::MAX);
        assert!(longest.len() <= 16 && longest.len() < jailer::LONGEST_ID, "{longest}");
        assert!(longest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'), "the jailer's --id takes it");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn no_vm_starts_in_a_folder_a_live_one_holds() {
        let dir = std::env::temp_dir().join(format!("ai-host-fc-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let folder = VmFolder {
            root: dir.to_string_lossy().into_owned(),
            cgroup: format!("_no-such-vm-{}", std::process::id()),
            jail: None,
            own_dir: None,
        };
        assert_eq!(linux::held(&folder).await, None, "an empty folder");
        // A VM that ended leaves its socket file, which nothing answers.
        drop(std::os::unix::net::UnixListener::bind(folder.api_socket()).unwrap());
        assert_eq!(linux::held(&folder).await, None, "a dead VM's socket");
        std::fs::remove_file(folder.api_socket()).unwrap();
        let live = tokio::net::UnixListener::bind(folder.api_socket()).unwrap();
        let why = linux::held(&folder).await.expect("a live VM's socket holds the folder");
        assert!(why.contains("answers on"), "{why}");
        drop(live);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(not(target_os = "linux"))]
    #[tokio::test]
    async fn other_systems_get_a_clear_refusal() {
        use crate::backend::Backend;
        let (config, spec, net) = fixture();
        let b = FirecrackerBackend::new(config, ProcessRunner::default());
        let err = b.create(&spec, &net, None).await.unwrap_err();
        assert!(err.to_string().contains("not supported on this OS"), "{err}");
    }
}
