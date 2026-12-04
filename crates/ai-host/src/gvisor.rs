//! gVisor: `runsc` with a generated OCI bundle. It needs no hardware
//! virtualization, so it runs on most cloud GPU instances, where nested
//! virtualization is off. A session granted a GPU gets it through gVisor's
//! nvproxy ([`crate::gpu`]).

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::backend::{guest_env, SessionPaths};
use crate::error::HostError;
use crate::gpu::{self, NvidiaHost};
use crate::net::SessionNet;
use crate::privileged;
use crate::runner::{HostCommand, ProcessRunner, Runner, Step};
use crate::spec::{SessionId, SessionSpec};
use crate::workspace;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GvisorConfig {
    pub runsc: String,
    /// runsc's own state, its `--root`.
    pub state_dir: String,
    pub sessions_dir: String,
    /// "systrap" needs nothing from the CPU; "kvm" is faster where KVM is
    /// available.
    pub platform: String,
    /// Lets processes write anywhere, into an overlay held in the session's
    /// memory, so a harness can install packages. The image itself is
    /// never written; only `/workspace` persists.
    pub writable_root: bool,
    pub stop_grace_ms: u64,
    /// The image of this computer's own programs, which
    /// [`crate::helper::make_host_image`] makes: a session that boots it
    /// gets the computer's `/usr` and the files in
    /// [`crate::helper::HOST_BINDS`], read-only.
    #[serde(default)]
    pub host_image: Option<String>,
    /// This computer's NVIDIA driver and GPUs, read and checked against
    /// runsc's nvproxy when the offer started. None gives no session a GPU.
    #[serde(default)]
    pub nvidia: Option<NvidiaHost>,
}

impl Default for GvisorConfig {
    fn default() -> Self {
        GvisorConfig {
            runsc: "/usr/local/bin/runsc".into(),
            state_dir: "/run/ai6529/runsc".into(),
            sessions_dir: "/var/lib/6529-ai/host/sessions".into(),
            platform: "systrap".into(),
            writable_root: true,
            stop_grace_ms: 10_000,
            host_image: None,
            nvidia: None,
        }
    }
}

const CAPS: [&str; 1] = ["CAP_NET_BIND_SERVICE"];
const CPU_PERIOD: u64 = 100_000;

/// Where a session with TLS recording finds the proxy's certificate
/// authority, read-only: the authority alone, and the bundle of the roots
/// the proxy checks sites against followed by the authority.
pub const TRUST_DIR: &str = "/etc/6529-ai";
pub const TRUST_CA: &str = "/etc/6529-ai/session-ca.crt";
pub const TRUST_BUNDLE: &str = "/etc/6529-ai/ca-bundle.crt";

/// The system trust bundles the bundle above covers, read-only, where the
/// image has them: Debian, Ubuntu and Alpine; Fedora and RHEL; Arch;
/// openSUSE. Their own roots are hidden while the session runs.
pub const SYSTEM_BUNDLES: [&str; 4] = [
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
    "/etc/ca-certificates/extracted/tls-ca-bundle.pem",
    "/etc/ssl/ca-bundle.pem",
];

/// The variables that point tools with trust stores of their own at the
/// authority. Node adds `NODE_EXTRA_CA_CERTS` to its roots; the others
/// replace theirs, so they get the whole bundle.
pub fn trust_env(spec: &SessionSpec) -> Vec<(String, String)> {
    if spec.trust.is_none() {
        return Vec::new();
    }
    let mut env: Vec<(String, String)> = ["SSL_CERT_FILE", "REQUESTS_CA_BUNDLE", "CURL_CA_BUNDLE", "GIT_SSL_CAINFO"]
        .iter()
        .map(|k| (k.to_string(), TRUST_BUNDLE.to_string()))
        .collect();
    env.push(("NODE_EXTRA_CA_CERTS".into(), TRUST_CA.into()));
    env
}

/// The session's environment: the proxy's and the trust variables, and
/// for a session with a GPU the driver's folders, then the request's own,
/// which win.
fn session_env(
    config: &GvisorConfig,
    spec: &SessionSpec,
    net: &SessionNet,
) -> std::collections::BTreeMap<String, String> {
    let mut env = guest_env(spec, net);
    let mut extra = trust_env(spec);
    // The image of this computer's programs has the driver's files where
    // the computer has them, on the loader's own path.
    if spec.gpu.is_some() && !boots_host_image(config, spec) {
        let path = env.get("PATH").cloned().unwrap_or_default();
        extra.extend(gpu::env(&path));
    }
    for (k, v) in extra {
        if !spec.process.env.contains_key(&k) {
            env.insert(k, v);
        }
    }
    env
}

/// The host's GPU a session's grant names, from this config's own list.
fn granted<'a>(config: &'a GvisorConfig, spec: &SessionSpec) -> Option<(&'a NvidiaHost, &'a gpu::GpuDevice)> {
    let grant = spec.gpu.as_ref()?;
    let host = config.nvidia.as_ref()?;
    Some((host, host.device(&grant.uuid)?))
}

/// Refuses a grant this config can't give: no GPUs here, a GPU it doesn't
/// list, or one in MIG mode.
pub fn check_grant(config: &GvisorConfig, spec: &SessionSpec) -> Result<(), HostError> {
    let Some(grant) = &spec.gpu else { return Ok(()) };
    let Some(host) = &config.nvidia else {
        return Err(HostError::NotSupported(format!(
            "session {} asks for a GPU, and this sandbox's config gives sessions none",
            spec.id
        )));
    };
    match host.device(&grant.uuid) {
        None => Err(HostError::Invalid(format!("session {}: no GPU {} on this computer", spec.id, grant.uuid))),
        Some(d) if d.mig => Err(HostError::NotSupported(format!(
            "GPU {} is in MIG mode, and gVisor's nvproxy doesn't support MIG; turn MIG off on it with: sudo \
             nvidia-smi -i {} -mig 0",
            d.index, d.index
        ))),
        Some(_) => Ok(()),
    }
}

/// Where the host keeps a session's trust files, mounted at `TRUST_DIR`.
fn trust_dir(paths: &SessionPaths) -> String {
    format!("{}/trust", paths.dir)
}

/// The session's own folder that its GPU's driver files are mounted into,
/// mounted at [`gpu::DRIVER_DIR`].
fn driver_dir(paths: &SessionPaths) -> String {
    format!("{}/nvidia", paths.dir)
}

/// Whether the session gets the driver's files under [`gpu::DRIVER_DIR`]:
/// it holds a GPU, and boots an image other than this computer's own
/// programs, which has them where the computer does.
fn mounts_driver<'a>(config: &'a GvisorConfig, spec: &SessionSpec) -> Option<&'a NvidiaHost> {
    let (host, _) = granted(config, spec)?;
    (!boots_host_image(config, spec)).then_some(host)
}

/// Whether `path`, absolute inside the image, is a regular file there,
/// reached without a symlink. The host follows a symlink on its own
/// filesystem, where it could point anywhere, so a path with one is left
/// alone.
fn image_has_file(image_root: &str, path: &str) -> bool {
    let mut at = std::path::PathBuf::from(image_root);
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => return false,
            Ok(m) if i + 1 == parts.len() => return m.is_file(),
            Ok(m) if m.is_dir() => {}
            _ => return false,
        }
    }
    false
}

fn boots_host_image(config: &GvisorConfig, spec: &SessionSpec) -> bool {
    config.host_image.as_deref() == Some(spec.image.path.as_str())
}

/// The computer's own folders and files that the image of its programs
/// takes, read-only, where the computer has them.
fn host_mounts(config: &GvisorConfig, spec: &SessionSpec) -> Vec<Value> {
    if !boots_host_image(config, spec) {
        return Vec::new();
    }
    crate::helper::HOST_BINDS
        .iter()
        .filter_map(|path| {
            let meta = std::fs::metadata(path).ok()?;
            let how = if meta.is_dir() { "rbind" } else { "bind" };
            Some(json!({ "destination": path, "type": "bind", "source": path,
                "options": [how, "ro", "nosuid", "nodev"] }))
        })
        .collect()
}

/// The read-only mounts that install the session's trust: its folder, and
/// the bundle over each system bundle the image has. The image of this
/// computer's programs has the computer's `/etc/ssl/certs`.
fn trust_mounts(config: &GvisorConfig, spec: &SessionSpec, paths: &SessionPaths) -> Vec<Value> {
    if spec.trust.is_none() {
        return Vec::new();
    }
    let dir = trust_dir(paths);
    let mut mounts = vec![json!({ "destination": TRUST_DIR, "type": "bind", "source": dir,
        "options": ["rbind", "ro", "nosuid", "nodev", "noexec"] })];
    let host = boots_host_image(config, spec);
    let has = |p: &&&str| match host {
        true => p.starts_with("/etc/ssl/certs/") && image_has_file("/", p),
        false => image_has_file(&spec.image.path, p),
    };
    for system in SYSTEM_BUNDLES.iter().filter(has) {
        mounts.push(json!({ "destination": system, "type": "bind", "source": format!("{dir}/ca-bundle.crt"),
            "options": ["bind", "ro", "nosuid", "nodev", "noexec"] }));
    }
    mounts
}

/// The bundle's `config.json`, per the OCI runtime spec 1.0.2.
pub fn oci_spec(config: &GvisorConfig, spec: &SessionSpec, net: &SessionNet, paths: &SessionPaths) -> Value {
    let env: Vec<String> = session_env(config, spec, net).into_iter().map(|(k, v)| format!("{k}={v}")).collect();
    let l = &spec.limits;
    let mut value = json!({
        "ociVersion": "1.0.2",
        "process": {
            "terminal": false,
            "user": { "uid": spec.process.uid, "gid": spec.process.gid },
            "args": spec.process.argv,
            "env": env,
            "cwd": spec.process.cwd,
            // Only binding ports below 1024, so a service can listen on 80
            // without running as root.
            "capabilities": {
                "bounding": CAPS, "effective": CAPS, "permitted": CAPS, "inheritable": CAPS, "ambient": CAPS
            },
            "rlimits": [{ "type": "RLIMIT_NOFILE", "hard": 65536, "soft": 65536 }],
            "noNewPrivileges": true
        },
        "root": { "path": spec.image.path, "readonly": !config.writable_root },
        "hostname": spec.id.as_str(),
        "mounts": [
            { "destination": "/proc", "type": "proc", "source": "proc" },
            { "destination": "/dev", "type": "tmpfs", "source": "tmpfs",
              "options": ["nosuid", "strictatime", "mode=755", "size=65536k"] },
            { "destination": "/dev/pts", "type": "devpts", "source": "devpts",
              "options": ["nosuid", "noexec", "newinstance", "ptmxmode=0666", "mode=0620"] },
            { "destination": "/dev/shm", "type": "tmpfs", "source": "shm",
              "options": ["nosuid", "noexec", "nodev", "mode=1777", "size=65536k"] },
            { "destination": "/sys", "type": "sysfs", "source": "sysfs", "options": ["nosuid", "noexec", "nodev", "ro"] },
            { "destination": "/tmp", "type": "tmpfs", "source": "tmpfs", "options": ["nosuid", "nodev", "mode=1777"] },
            { "destination": crate::WORKSPACE, "type": "bind", "source": paths.workspace_mount,
              "options": ["rbind", "rw", "nosuid", "nodev"] }
        ],
        "linux": {
            "namespaces": [
                { "type": "pid" }, { "type": "ipc" }, { "type": "uts" }, { "type": "mount" },
                { "type": "network", "path": format!("/run/netns/{}", net.netns()) }
            ],
            "cgroupsPath": format!("/ai6529/{}", spec.id),
            "resources": {
                // Equal to the memory limit: no swap on top of it.
                "memory": { "limit": l.memory_bytes, "swap": l.memory_bytes },
                "cpu": { "quota": u64::from(l.cpu_millis) * CPU_PERIOD / 1000, "period": CPU_PERIOD },
                "pids": { "limit": l.pids }
            },
            "maskedPaths": [
                "/proc/acpi", "/proc/asound", "/proc/kcore", "/proc/keys", "/proc/latency_stats",
                "/proc/timer_list", "/proc/timer_stats", "/proc/sched_debug", "/proc/scsi", "/sys/firmware"
            ],
            "readonlyPaths": ["/proc/bus", "/proc/fs", "/proc/irq", "/proc/sys", "/proc/sysrq-trigger"]
        }
    });
    if let Some(mounts) = value["mounts"].as_array_mut() {
        mounts.extend(host_mounts(config, spec));
        mounts.extend(trust_mounts(config, spec, paths));
    }
    // gVisor turns nvproxy on for a bundle that lists /dev/nvidiactl, and
    // for no other: a session without a grant gets neither.
    if let Some((host, device)) = granted(config, spec) {
        value["linux"]["devices"] = Value::Array(gpu::oci_devices(host, device));
    }
    if let (Some(host), Some(mounts)) = (mounts_driver(config, spec), value["mounts"].as_array_mut()) {
        mounts.extend(gpu::oci_mounts(host, &driver_dir(paths)));
    }
    value
}

impl GvisorConfig {
    fn runsc<I, S>(&self, args: I) -> HostCommand
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let overlay = if self.writable_root { "--overlay2=root:memory" } else { "--overlay2=none" };
        let mut all = vec![
            format!("--root={}", self.state_dir),
            format!("--platform={}", self.platform),
            "--network=sandbox".to_string(),
            overlay.to_string(),
        ];
        all.extend(args.into_iter().map(Into::into));
        // runsc sets up namespaces and cgroups for the sandbox, so it runs
        // as root like the network commands.
        HostCommand::privileged(&self.runsc, all)
    }

    pub fn paths(&self, id: &SessionId) -> SessionPaths {
        SessionPaths::new(&self.sessions_dir, id)
    }

    pub fn plan_create(&self, spec: &SessionSpec, net: &SessionNet, restore_from: Option<&str>) -> Vec<Step> {
        let p = self.paths(&spec.id);
        let mut steps = vec![
            Step::MkDir { path: p.dir.clone() },
            Step::MkDir { path: p.bundle.clone() },
            Step::MkDir { path: p.workspace_mount.clone() },
        ];
        steps.extend(workspace::image_steps(spec, &p.workspace_image, &p.staging, restore_from));
        steps.extend(privileged::mount_workspace(&p.workspace_image, &p.workspace_mount));
        steps.extend(privileged::netns_up(net));
        if let Some(host) = mounts_driver(self, spec) {
            let dir = driver_dir(&p);
            for sub in ["lib64", "bin"] {
                steps.push(Step::MkDir { path: format!("{dir}/{sub}") });
            }
            for file in gpu::skeleton(host) {
                steps.push(Step::WriteFile { path: format!("{dir}/{file}"), contents: String::new() });
            }
        }
        if let Some(trust) = &spec.trust {
            let dir = trust_dir(&p);
            steps.push(Step::MkDir { path: dir.clone() });
            steps.push(Step::WriteFile { path: format!("{dir}/session-ca.crt"), contents: trust.ca_pem.clone() });
            steps.push(Step::WriteFile { path: format!("{dir}/ca-bundle.crt"), contents: trust.bundle_pem.clone() });
        }
        let config = serde_json::to_string_pretty(&oci_spec(self, spec, net, &p)).unwrap_or_default();
        steps.push(Step::WriteFile { path: format!("{}/config.json", p.bundle), contents: config });
        steps
    }

    /// runsc can't start a stopped container again, so every start creates
    /// it afresh from the bundle; the workspace carries the state.
    pub fn plan_start(&self, id: &SessionId) -> Vec<Step> {
        let p = self.paths(id);
        vec![
            Step::try_run(self.delete_cmd(id)),
            Step::run(self.runsc([
                "create".to_string(),
                format!("--bundle={}", p.bundle),
                format!("--pid-file={}/runsc.pid", p.dir),
                id.to_string(),
            ])),
            Step::run(self.runsc(["start", id.as_str()])),
        ]
    }

    pub fn plan_destroy(&self, id: &SessionId, net: &SessionNet) -> Vec<Step> {
        let p = self.paths(id);
        let mut steps = vec![Step::try_run(self.delete_cmd(id))];
        steps.extend(privileged::netns_down(net));
        steps.extend(privileged::unmount_workspace(&p.workspace_mount));
        steps.push(Step::RemoveDir { path: p.dir });
        steps
    }

    pub fn exec_cmd(
        &self,
        spec: &SessionSpec,
        net: &SessionNet,
        argv: &[String],
        extra_env: &[(String, String)],
        cwd: Option<&str>,
    ) -> HostCommand {
        let mut env = session_env(self, spec, net);
        env.extend(extra_env.iter().cloned());
        let mut args = vec![
            "exec".to_string(),
            format!("--user={}:{}", spec.process.uid, spec.process.gid),
            format!("--cwd={}", cwd.unwrap_or(&spec.process.cwd)),
        ];
        args.extend(env.into_iter().map(|(k, v)| format!("--env={k}={v}")));
        args.push(spec.id.to_string());
        args.extend(argv.iter().cloned());
        self.runsc(args)
    }

    pub fn state_cmd(&self, id: &SessionId) -> HostCommand {
        self.runsc(["state", id.as_str()])
    }

    pub fn wait_cmd(&self, id: &SessionId) -> HostCommand {
        self.runsc(["wait", id.as_str()])
    }

    pub fn pause_cmd(&self, id: &SessionId) -> HostCommand {
        self.runsc(["pause", id.as_str()])
    }

    pub fn resume_cmd(&self, id: &SessionId) -> HostCommand {
        self.runsc(["resume", id.as_str()])
    }

    pub fn kill_cmd(&self, id: &SessionId, signal: &str) -> HostCommand {
        self.runsc(["kill", "--all", id.as_str(), signal])
    }

    pub fn delete_cmd(&self, id: &SessionId) -> HostCommand {
        self.runsc(["delete", "--force", id.as_str()])
    }

    /// One sleep's checkpoint folder in the session's folder.
    pub fn sleep_dir(&self, id: &SessionId, generation: u32) -> String {
        format!("{}/sleep-{generation}", self.paths(id).dir)
    }

    /// Saves the sandbox's memory, its root overlay and its processes'
    /// state to `dir`, then ends the container. Committed pages of zeros
    /// are left out.
    pub fn checkpoint_cmd(&self, id: &SessionId, dir: &str) -> HostCommand {
        self.runsc([
            "checkpoint".to_string(),
            format!("--image-path={dir}"),
            "--exclude-committed-zero-pages".to_string(),
            id.to_string(),
        ])
    }

    /// Starts the container again from the checkpoint in `dir`, with the
    /// bundle it was created from, and returns once it runs.
    pub fn restore_cmd(&self, id: &SessionId, dir: &str) -> HostCommand {
        let p = self.paths(id);
        self.runsc([
            "restore".to_string(),
            format!("--image-path={dir}"),
            format!("--bundle={}", p.bundle),
            format!("--pid-file={}/runsc.pid", p.dir),
            "--detach".to_string(),
            id.to_string(),
        ])
    }

    /// What a sleep takes down once the checkpoint is written: the
    /// container, the workspace's mount and the network namespace. The
    /// files stay.
    pub fn plan_sleep(&self, id: &SessionId, net: &SessionNet) -> Vec<Step> {
        let p = self.paths(id);
        let mut steps = vec![Step::try_run(self.delete_cmd(id))];
        steps.extend(privileged::unmount_workspace(&p.workspace_mount));
        steps.extend(privileged::netns_down(net));
        steps
    }

    /// What a wake puts back before the restore: the session's network
    /// namespace in its own slot, and its workspace at its mount point.
    pub fn plan_wake(&self, id: &SessionId, net: &SessionNet) -> Vec<Step> {
        let p = self.paths(id);
        let mut steps = vec![Step::try_run(self.delete_cmd(id))];
        steps.extend(privileged::netns_down(net));
        steps.extend(privileged::unmount_workspace(&p.workspace_mount));
        steps.push(Step::MkDir { path: p.workspace_mount.clone() });
        steps.extend(privileged::mount_workspace(&p.workspace_image, &p.workspace_mount));
        steps.extend(privileged::netns_up(net));
        steps
    }
}

/// Reads `runsc state` output: "created", "running", "paused" or "stopped".
pub fn parse_state(stdout: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(stdout).ok()?;
    v.get("status")?.as_str().map(str::to_string)
}

/// Reads `runsc wait` output, `{"id": ..., "exitStatus": n}`.
pub fn parse_wait(stdout: &[u8]) -> Option<i32> {
    let v: Value = serde_json::from_slice(stdout).ok()?;
    v.get("exitStatus")?.as_i64().and_then(|n| i32::try_from(n).ok())
}

/// Which session holds each GPU, by UUID in capitals. Every gVisor backend
/// of one process shares one, through [`GvisorBackend::with_gpu_holds`],
/// so a GPU is one session's across the VM and hosting offers.
pub type GpuHolds = Arc<std::sync::Mutex<std::collections::BTreeMap<String, SessionId>>>;

/// The gVisor backend. Every call needs Linux and root, or a runner whose
/// privileged prefix gives root.
pub struct GvisorBackend<R: Runner = ProcessRunner> {
    config: GvisorConfig,
    runner: Arc<R>,
    #[cfg(target_os = "linux")]
    sessions: std::sync::Mutex<std::collections::HashMap<SessionId, Arc<linux::Session>>>,
    /// Which session holds each GPU. A GPU is one session's at a time,
    /// whoever asks: the service, or the sandbox helper for it.
    gpus: GpuHolds,
}

impl<R: Runner> GvisorBackend<R> {
    pub fn new(config: GvisorConfig, runner: R) -> Self {
        GvisorBackend {
            config,
            runner: Arc::new(runner),
            #[cfg(target_os = "linux")]
            sessions: std::sync::Mutex::new(std::collections::HashMap::new()),
            gpus: GpuHolds::default(),
        }
    }

    /// Takes the GPUs' holders from `holds`, which the other offer's
    /// backend shares. Each backend holds its own map otherwise, and then a
    /// GPU both offers list could go to a session of each.
    pub fn with_gpu_holds(mut self, holds: GpuHolds) -> Self {
        self.gpus = holds;
        self
    }

    /// Takes the GPU `spec` was granted for its session, once
    /// [`check_grant`] passes and no other session holds it.
    pub fn take_gpu(&self, spec: &SessionSpec) -> Result<(), HostError> {
        check_grant(&self.config, spec)?;
        let Some(grant) = &spec.gpu else { return Ok(()) };
        let key = grant.uuid.to_ascii_uppercase();
        let mut gpus = self.gpus.lock().unwrap_or_else(|e| e.into_inner());
        match gpus.get(&key) {
            Some(holder) if *holder != spec.id => Err(HostError::Invalid(format!(
                "GPU {} is session {holder}'s; a GPU is one session's at a time",
                grant.index
            ))),
            _ => {
                gpus.insert(key, spec.id.clone());
                Ok(())
            }
        }
    }

    /// Frees whatever GPU session `id` holds.
    pub fn free_gpu(&self, id: &SessionId) {
        self.gpus.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, holder| holder != id);
    }

    pub fn config(&self) -> &GvisorConfig {
        &self.config
    }

    pub fn runner(&self) -> &R {
        &self.runner
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::*;
    use crate::backend::{Backend, ExecOutput, ExecRequest, GuestStatus, SleepInfo, SleepRecord, WakeInfo};
    use crate::error::HostError;
    use crate::runner::{check, execute, COMMAND_TIMEOUT};
    use crate::sleep::{allocated, now_ms, read_record, record_path, sleeping, write_record};
    use crate::workspace::Checkpoint;
    use crate::BoxFuture;

    /// The longest a checkpoint or a restore may take: a sandbox of 2 GiB
    /// writes its memory in seconds on a local disk [E].
    const SLEEP_TIMEOUT: Duration = Duration::from_secs(600);

    pub struct Session {
        pub(super) spec: SessionSpec,
        pub(super) net: SessionNet,
        /// Set by the `runsc wait` task when the main process ends, with
        /// the start it belongs to, so a wait left over from before a
        /// restart can't mark the new run as ended.
        exit: Mutex<(u64, Option<Option<i32>>)>,
    }

    impl Session {
        /// Begins a new run: a wait left from the run before can't end it.
        fn next_run(&self) -> u64 {
            let mut exit = self.exit.lock().unwrap_or_else(|e| e.into_inner());
            *exit = (exit.0 + 1, None);
            exit.0
        }
    }

    impl<R: Runner + 'static> GvisorBackend<R> {
        fn session(&self, id: &SessionId) -> Result<Arc<Session>, HostError> {
            let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.get(id).cloned().ok_or_else(|| HostError::UnknownSession(id.to_string()))
        }

        /// The session, or one asleep in its folder since a run before,
        /// which becomes known from its record.
        fn known(&self, id: &SessionId) -> Result<Arc<Session>, HostError> {
            if let Ok(s) = self.session(id) {
                return Ok(s);
            }
            let paths = self.config.paths(id);
            let record = read_record(&paths).ok_or_else(|| HostError::UnknownSession(id.to_string()))?;
            if record.spec.id != *id || record.backend != "gvisor" {
                return Err(HostError::Invalid(format!(
                    "{} isn't a gVisor sleep of session {id}",
                    record_path(&paths)
                )));
            }
            let s = Arc::new(Session { spec: record.spec, net: record.net, exit: Mutex::new((0, None)) });
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            Ok(map.entry(id.clone()).or_insert(s).clone())
        }

        async fn run_ok(&self, cmd: &HostCommand) -> Result<ExecOutput, HostError> {
            check(cmd, self.runner.run(cmd, &[], Some(COMMAND_TIMEOUT)).await?)
        }

        /// Follows the run's main process with `runsc wait`, which returns
        /// when it ends: how a service's exit code reaches the restart
        /// policy.
        fn watch(&self, id: &SessionId, s: &Arc<Session>, run: u64) {
            let (runner, cmd, s2) = (self.runner.clone(), self.config.wait_cmd(id), s.clone());
            tokio::spawn(async move {
                let code = match runner.run(&cmd, &[], None).await {
                    Ok(out) => parse_wait(&out.stdout),
                    Err(_) => None,
                };
                let mut exit = s2.exit.lock().unwrap_or_else(|e| e.into_inner());
                if exit.0 == run {
                    exit.1 = Some(code);
                }
            });
        }
    }

    impl<R: Runner + 'static> Backend for GvisorBackend<R> {
        fn name(&self) -> &'static str {
            "gvisor"
        }

        fn create<'a>(
            &'a self,
            spec: &'a SessionSpec,
            net: &'a SessionNet,
            restore_from: Option<&'a Path>,
        ) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move {
                spec.validate()?;
                self.take_gpu(spec)?;
                let restore = restore_from.map(|p| p.to_string_lossy().into_owned());
                let steps = self.config.plan_create(spec, net, restore.as_deref());
                if let Err(e) = execute(self.runner.as_ref(), &steps).await {
                    let _ = execute(self.runner.as_ref(), &self.config.plan_destroy(&spec.id, net)).await;
                    self.free_gpu(&spec.id);
                    return Err(e);
                }
                let session = Session { spec: spec.clone(), net: net.clone(), exit: Mutex::new((0, None)) };
                self.sessions.lock().unwrap_or_else(|e| e.into_inner()).insert(spec.id.clone(), Arc::new(session));
                Ok(())
            })
        }

        fn start<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move {
                let s = self.session(id)?;
                if sleeping(&self.config.paths(id)) {
                    return Err(HostError::Invalid(format!("session {id} is asleep; wake it before you start it")));
                }
                let run = s.next_run();
                execute(self.runner.as_ref(), &self.config.plan_start(id)).await?;
                self.watch(id, &s, run);
                Ok(())
            })
        }

        fn exec<'a>(&'a self, id: &'a SessionId, req: &'a ExecRequest) -> BoxFuture<'a, Result<ExecOutput, HostError>> {
            Box::pin(async move {
                let s = self.session(id)?;
                let env: Vec<(String, String)> = req.env.clone().into_iter().collect();
                let cmd = self.config.exec_cmd(&s.spec, &s.net, &req.argv, &env, req.cwd.as_deref());
                self.runner.run(&cmd, &req.stdin, req.timeout).await.map_err(|e| match e.kind() {
                    std::io::ErrorKind::TimedOut => HostError::Timeout(req.argv.join(" ")),
                    _ => HostError::Io(e),
                })
            })
        }

        fn checkpoint<'a>(
            &'a self,
            id: &'a SessionId,
            checkpoints: &'a Path,
        ) -> BoxFuture<'a, Result<Checkpoint, HostError>> {
            Box::pin(async move {
                let s = self.session(id)?;
                // A stopped session has no container left to ask, and its
                // workspace is still mounted, so it is read as it is.
                let running = matches!(self.status(id).await, Ok(GuestStatus::Running));
                if running {
                    // Flush what the sandbox has buffered, then hold every
                    // process still while the files are read.
                    let sync = ExecRequest { timeout: Some(Duration::from_secs(60)), ..ExecRequest::new(["sync"]) };
                    let _ = self.exec(id, &sync).await;
                    self.run_ok(&self.config.pause_cmd(id)).await?;
                }
                let mount = self.config.paths(&s.spec.id).workspace_mount;
                let dest = checkpoints.to_path_buf();
                let result = tokio::task::spawn_blocking(move || workspace::checkpoint(Path::new(&mount), &dest)).await;
                if running {
                    self.run_ok(&self.config.resume_cmd(id)).await?;
                }
                Ok(result.map_err(|e| HostError::Io(std::io::Error::other(e)))??)
            })
        }

        fn status<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<GuestStatus, HostError>> {
            Box::pin(async move {
                let s = self.known(id)?;
                if sleeping(&self.config.paths(id)) {
                    return Ok(GuestStatus::Asleep);
                }
                let exited = s.exit.lock().unwrap_or_else(|e| e.into_inner()).1;
                if let Some(code) = exited {
                    return Ok(GuestStatus::Exited(code));
                }
                let out = self.run_ok(&self.config.state_cmd(id)).await?;
                Ok(match parse_state(&out.stdout).as_deref() {
                    Some("created") => GuestStatus::Created,
                    Some("running") => GuestStatus::Running,
                    Some("paused") => GuestStatus::Paused,
                    _ => GuestStatus::Exited(None),
                })
            })
        }

        fn stop<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move {
                self.session(id)?;
                let _ = self.runner.run(&self.config.kill_cmd(id, "SIGTERM"), &[], Some(COMMAND_TIMEOUT)).await;
                let deadline = Instant::now() + Duration::from_millis(self.config.stop_grace_ms);
                while Instant::now() < deadline {
                    if matches!(self.status(id).await, Ok(GuestStatus::Exited(_)) | Err(_)) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                let _ = self.runner.run(&self.config.kill_cmd(id, "SIGKILL"), &[], Some(COMMAND_TIMEOUT)).await;
                self.run_ok(&self.config.delete_cmd(id)).await?;
                Ok(())
            })
        }

        fn destroy<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move {
                let s = self.known(id)?;
                execute(self.runner.as_ref(), &self.config.plan_destroy(id, &s.net)).await?;
                self.sessions.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
                self.free_gpu(id);
                Ok(())
            })
        }

        fn sleep<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<SleepInfo, HostError>> {
            Box::pin(async move {
                let s = self.session(id)?;
                if s.spec.gpu.is_some() {
                    return Err(HostError::NotSupported(format!(
                        "session {id} holds a GPU, and a session with a GPU can't sleep: runsc's checkpoint of a \
                         sandbox with nvproxy is not tested here"
                    )));
                }
                if s.spec.trust.is_some() {
                    return Err(HostError::NotSupported(format!(
                        "session {id} records inside its HTTPS, and the proxy's authority for it lives in the \
                         service's memory only, so it can't sleep"
                    )));
                }
                if !matches!(self.status(id).await?, GuestStatus::Running) {
                    return Err(HostError::Invalid(format!("session {id}'s sandbox isn't running, so it can't sleep")));
                }
                let paths = self.config.paths(id);
                let generation = read_record(&paths).map(|r| r.info.generation).unwrap_or(0) + 1;
                let dir = self.config.sleep_dir(id, generation);
                let started = Instant::now();
                let _ = tokio::fs::remove_dir_all(&dir).await;
                tokio::fs::create_dir_all(&dir).await?;
                // What the session wrote reaches the workspace's disk first.
                let sync = ExecRequest { timeout: Some(Duration::from_secs(60)), ..ExecRequest::new(["sync"]) };
                let _ = self.exec(id, &sync).await;
                // The container ends after the checkpoint, and that end
                // belongs to no run.
                let run = s.next_run();
                let cmd = self.config.checkpoint_cmd(id, &dir);
                if let Err(e) = check(&cmd, self.runner.run(&cmd, &[], Some(SLEEP_TIMEOUT)).await?) {
                    let _ = tokio::fs::remove_dir_all(&dir).await;
                    // A checkpoint that failed can leave the sandbox paused.
                    let _ = self.runner.run(&self.config.resume_cmd(id), &[], Some(COMMAND_TIMEOUT)).await;
                    self.watch(id, &s, run);
                    return Err(e);
                }
                let mut spec = s.spec.clone();
                spec.egress = Default::default();
                let memory_bytes = s.spec.limits.memory_bytes;
                let mut record = SleepRecord {
                    format: 1,
                    backend: "gvisor".into(),
                    spec,
                    net: s.net.clone(),
                    info: SleepInfo {
                        generation,
                        slept_ms: now_ms(),
                        disk_bytes: 0,
                        memory_bytes,
                        memory_kept_bytes: allocated(&dir),
                        took_ms: 0,
                    },
                    woken_ms: None,
                    layout: 0,
                };
                write_record(&paths, &record).map_err(|e| {
                    HostError::Io(std::io::Error::new(
                        e.kind(),
                        format!(
                            "session {id}'s checkpoint is in {dir}, but its sleep can't be recorded in {}: {e}",
                            record_path(&paths)
                        ),
                    ))
                })?;
                if let Err(e) = execute(self.runner.as_ref(), &self.config.plan_sleep(id, &s.net)).await {
                    log::warn!("session {id} sleeps, but its container, mount or network didn't all come down: {e}");
                }
                let _ = tokio::fs::remove_dir_all(self.config.sleep_dir(id, generation - 1)).await;
                record.info.disk_bytes = allocated(&dir) + allocated(&paths.workspace_image);
                record.info.took_ms = started.elapsed().as_millis() as u64;
                if let Err(e) = write_record(&paths, &record) {
                    log::warn!("session {id} sleeps, but its record keeps no sizes: {e}");
                }
                log::info!(
                    "session {id} sleeps as generation {generation}: a checkpoint of {} bytes, {} bytes on the disk \
                     in all, in {} ms",
                    record.info.memory_kept_bytes,
                    record.info.disk_bytes,
                    record.info.took_ms
                );
                Ok(record.info)
            })
        }

        fn wake<'a>(&'a self, id: &'a SessionId, generation: u32) -> BoxFuture<'a, Result<WakeInfo, HostError>> {
            Box::pin(async move {
                let s = self.known(id)?;
                let paths = self.config.paths(id);
                let mut record = read_record(&paths)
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
                if let Err(e) = execute(self.runner.as_ref(), &self.config.plan_wake(id, &s.net)).await {
                    let _ = execute(self.runner.as_ref(), &self.config.plan_sleep(id, &s.net)).await;
                    return Err(e);
                }
                // gVisor serves the workspace's files to the sandbox from
                // the host, so they change as soon as a restored process
                // runs: the generation is marked before the restore.
                record.woken_ms = Some(now_ms());
                write_record(&paths, &record)?;
                let run = s.next_run();
                let dir = self.config.sleep_dir(id, generation);
                let cmd = self.config.restore_cmd(id, &dir);
                if let Err(e) = check(&cmd, self.runner.run(&cmd, &[], Some(SLEEP_TIMEOUT)).await?) {
                    let _ = execute(self.runner.as_ref(), &self.config.plan_sleep(id, &s.net)).await;
                    return Err(HostError::Invalid(format!(
                        "session {id} didn't restore from generation {generation}, which is spent: {e}"
                    )));
                }
                self.watch(id, &s, run);
                let took_ms = started.elapsed().as_millis() as u64;
                log::info!("session {id} woke from generation {generation} in {took_ms} ms");
                Ok(WakeInfo { generation, took_ms, notes: String::new() })
            })
        }

        fn asleep(&self) -> BoxFuture<'_, Result<Vec<SleepRecord>, HostError>> {
            Box::pin(async move {
                let entries = match std::fs::read_dir(&self.config.sessions_dir) {
                    Ok(e) => e,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
                    Err(e) => return Err(e.into()),
                };
                let mut out = Vec::new();
                for entry in entries.flatten() {
                    let Ok(id) = SessionId::new(&entry.file_name().to_string_lossy()) else { continue };
                    match read_record(&self.config.paths(&id)) {
                        Some(r) if r.woken_ms.is_none() && r.spec.id == id && r.backend == "gvisor" => {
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

        fn cpu_usage_us(&self, id: &SessionId) -> Option<u64> {
            privileged::cgroup_cpu_usage_us(id.as_str())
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
        Box::pin(async { Err(HostError::NotSupported("gVisor runs on Linux only; not supported on this OS".into())) })
    }

    impl<R: Runner> Backend for GvisorBackend<R> {
        fn name(&self) -> &'static str {
            "gvisor"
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

    fn fixture() -> (GvisorConfig, SessionSpec, SessionNet) {
        let spec: SessionSpec = crate::fixtures::spec();
        (GvisorConfig::default(), spec, SessionNet::for_index(SessionRange::DEFAULT, 3, DEFAULT_PROXY))
    }

    #[test]
    fn the_bundle_matches_the_fixture() {
        let (config, spec, net) = fixture();
        let got = oci_spec(&config, &spec, &net, &config.paths(&spec.id));
        crate::fixtures::check("work-session.oci.json", &(serde_json::to_string_pretty(&got).unwrap() + "\n"));
    }

    #[test]
    fn plans_match_the_fixture() {
        let (config, spec, net) = fixture();
        let mut steps = config.plan_create(&spec, &net, Some("/var/lib/6529-ai/host/checkpoints/abc.tar"));
        // The bundle is checked on its own above; here only that it is written.
        let last = steps.pop().unwrap();
        assert!(matches!(&last, Step::WriteFile { path, .. } if path.ends_with("/bundle/config.json")));
        steps.extend(config.plan_start(&spec.id));
        steps.extend(config.plan_destroy(&spec.id, &net));
        crate::fixtures::check("gvisor-plan.sh", &to_shell(&steps));
    }

    #[test]
    fn exec_passes_user_folder_and_environment() {
        let (config, spec, net) = fixture();
        let cmd = config.exec_cmd(&spec, &net, &["ls".into(), "-la".into()], &[("X".into(), "1".into())], None);
        let line = cmd.shell_line();
        assert!(line.contains("exec --user=1000:1000 --cwd=/workspace "), "{line}");
        assert!(line.contains("--env=HTTPS_PROXY=http://10.65.255.254:3128 "), "{line}");
        assert!(line.contains("--env=X=1 "), "{line}");
        assert!(line.ends_with(" work-1 ls -la"), "{line}");
        assert!(cmd.privileged);
    }

    #[test]
    fn a_session_with_tls_recording_trusts_the_proxys_authority() {
        let (config, mut spec, net) = fixture();
        let image = std::env::temp_dir().join(format!("ai-host-trust-image-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&image);
        std::fs::create_dir_all(image.join("etc/ssl/certs")).unwrap();
        std::fs::write(image.join("etc/ssl/certs/ca-certificates.crt"), "the image's roots").unwrap();
        // A folder where a bundle's file would be is no bundle.
        std::fs::create_dir_all(image.join("etc/ssl/ca-bundle.pem")).unwrap();
        #[cfg(unix)]
        {
            // A symlink could lead the host's check anywhere; it is skipped.
            std::fs::create_dir_all(image.join("etc/pki/ca-trust")).unwrap();
            std::os::unix::fs::symlink("/etc", image.join("etc/pki/ca-trust/extracted")).unwrap();
        }
        spec.image.path = image.to_string_lossy().into_owned();
        spec.process.env.insert("CURL_CA_BUNDLE".into(), "/mine.pem".into());
        let paths = config.paths(&spec.id);
        let plain = oci_spec(&config, &spec, &net, &paths);
        spec.trust = Some(crate::SessionTrust { ca_pem: "CA".into(), bundle_pem: "ROOTS\nCA".into() });
        let got = oci_spec(&config, &spec, &net, &paths);

        let mounts = got["mounts"].as_array().unwrap();
        assert_eq!(mounts.len(), plain["mounts"].as_array().unwrap().len() + 2);
        let added: Vec<(&str, &str)> = mounts[mounts.len() - 2..]
            .iter()
            .map(|m| (m["destination"].as_str().unwrap(), m["source"].as_str().unwrap()))
            .collect();
        let dir = format!("{}/trust", paths.dir);
        assert_eq!(
            added,
            [
                (TRUST_DIR, dir.as_str()),
                ("/etc/ssl/certs/ca-certificates.crt", format!("{dir}/ca-bundle.crt").as_str())
            ]
        );
        assert!(mounts[mounts.len() - 2..].iter().all(|m| m["options"].as_array().unwrap().contains(&json!("ro"))));
        let env: Vec<&str> = got["process"]["env"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        for want in [
            "SSL_CERT_FILE=/etc/6529-ai/ca-bundle.crt",
            "REQUESTS_CA_BUNDLE=/etc/6529-ai/ca-bundle.crt",
            "GIT_SSL_CAINFO=/etc/6529-ai/ca-bundle.crt",
            "NODE_EXTRA_CA_CERTS=/etc/6529-ai/session-ca.crt",
            "CURL_CA_BUNDLE=/mine.pem",
        ] {
            assert!(env.contains(&want), "{want} missing from {env:?}");
        }
        let plain_env = plain["process"]["env"].as_array().unwrap();
        assert!(!plain_env.iter().any(|v| v.as_str().unwrap().starts_with("SSL_CERT_FILE=")));

        let steps = config.plan_create(&spec, &net, None);
        let written: Vec<(&str, &str)> = steps
            .iter()
            .filter_map(|s| match s {
                Step::WriteFile { path, contents } if path.contains("/trust/") => {
                    Some((path.as_str(), contents.as_str()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            written,
            [(format!("{dir}/session-ca.crt").as_str(), "CA"), (format!("{dir}/ca-bundle.crt").as_str(), "ROOTS\nCA")]
        );
        let line = config.exec_cmd(&spec, &net, &["true".into()], &[], None).shell_line();
        assert!(line.contains("--env=SSL_CERT_FILE=/etc/6529-ai/ca-bundle.crt "), "{line}");
        let _ = std::fs::remove_dir_all(&image);
    }

    #[test]
    fn the_host_image_takes_the_computers_programs_read_only() {
        let (mut config, spec, net) = fixture();
        let paths = config.paths(&spec.id);
        let plain = oci_spec(&config, &spec, &net, &paths);
        let before = plain["mounts"].as_array().unwrap().len();
        config.host_image = Some("/var/lib/6529-ai-sandbox/images/this-computer".into());
        // Another image gets none of the computer's files.
        assert_eq!(oci_spec(&config, &spec, &net, &paths), plain);
        config.host_image = Some(spec.image.path.clone());
        let got = oci_spec(&config, &spec, &net, &paths);
        let added = &got["mounts"].as_array().unwrap()[before..];
        let want: Vec<&str> =
            crate::helper::HOST_BINDS.iter().copied().filter(|p| std::path::Path::new(p).exists()).collect();
        let dests: Vec<&str> = added.iter().map(|m| m["destination"].as_str().unwrap()).collect();
        assert_eq!(dests, want);
        for m in added {
            let opts = m["options"].as_array().unwrap();
            for o in ["ro", "nosuid", "nodev"] {
                assert!(opts.contains(&json!(o)), "{m}");
            }
            assert_eq!(m["source"], m["destination"]);
        }
    }

    fn nvidia() -> NvidiaHost {
        let gpu = |index: u32, minor: u32, mig: bool| gpu::GpuDevice {
            index,
            uuid: format!("GPU-0000000{index}-aaaa-bbbb-cccc-dddddddddddd"),
            name: "NVIDIA L4".into(),
            memory_bytes: 23034 << 20,
            minor,
            mig,
        };
        NvidiaHost {
            driver: "580.95.05".into(),
            devices: vec![gpu(0, 0, false), gpu(1, 1, false), gpu(2, 2, true)],
            uvm_major: 509,
            files: vec![gpu::DriverFile {
                source: "/usr/lib/x86_64-linux-gnu/libcuda.so.580.95.05".into(),
                dir: gpu::DRIVER_LIBS.into(),
                names: vec!["libcuda.so.580.95.05".into(), "libcuda.so.1".into()],
            }],
        }
    }

    fn with_gpu(spec: &SessionSpec, host: &NvidiaHost, index: usize) -> SessionSpec {
        SessionSpec { gpu: Some(gpu::GpuGrant::of(&host.devices[index], &host.driver)), ..spec.clone() }
    }

    #[test]
    fn a_session_with_a_gpu_gets_its_device_the_drivers_files_and_their_paths() {
        let (mut config, spec, net) = fixture();
        config.nvidia = Some(nvidia());
        let paths = config.paths(&spec.id);
        let plain = oci_spec(&config, &spec, &net, &paths);
        // Without a grant: no device, so gVisor leaves nvproxy off.
        assert!(plain["linux"].get("devices").is_none(), "{}", plain["linux"]);
        let gpu_spec = with_gpu(&spec, config.nvidia.as_ref().unwrap(), 1);
        let got = oci_spec(&config, &gpu_spec, &net, &paths);
        let devices: Vec<&str> =
            got["linux"]["devices"].as_array().unwrap().iter().map(|d| d["path"].as_str().unwrap()).collect();
        assert_eq!(devices, ["/dev/nvidiactl", "/dev/nvidia-uvm", "/dev/nvidia1"]);
        let added = &got["mounts"].as_array().unwrap()[plain["mounts"].as_array().unwrap().len()..];
        let dests: Vec<(&str, &str)> =
            added.iter().map(|m| (m["destination"].as_str().unwrap(), m["source"].as_str().unwrap())).collect();
        let lib = "/usr/lib/x86_64-linux-gnu/libcuda.so.580.95.05";
        let own = format!("{}/nvidia", paths.dir);
        assert_eq!(
            dests,
            [
                ("/usr/local/nvidia", own.as_str()),
                ("/usr/local/nvidia/lib64/libcuda.so.580.95.05", lib),
                ("/usr/local/nvidia/lib64/libcuda.so.1", lib)
            ]
        );
        // Each file's mount point is made in the session's own folder, never
        // in the image's.
        let made: Vec<String> = config
            .plan_create(&gpu_spec, &net, None)
            .into_iter()
            .filter_map(|s| match s {
                Step::MkDir { path } | Step::WriteFile { path, .. } if path.starts_with(&own) => Some(path),
                _ => None,
            })
            .collect();
        assert_eq!(
            made,
            [
                format!("{own}/lib64"),
                format!("{own}/bin"),
                format!("{own}/lib64/libcuda.so.580.95.05"),
                format!("{own}/lib64/libcuda.so.1")
            ]
        );
        assert!(!config
            .plan_create(&spec, &net, None)
            .iter()
            .any(|s| matches!(s, Step::WriteFile { path, .. } if path.starts_with(&own))));
        let env: Vec<&str> = got["process"]["env"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert!(env.contains(&"LD_LIBRARY_PATH=/usr/local/nvidia/lib64"), "{env:?}");
        assert!(
            env.contains(&"PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/usr/local/nvidia/bin"),
            "{env:?}"
        );
        // The request's own variables win, in the bundle and in an exec.
        let mut own = gpu_spec.clone();
        own.process.env.insert("LD_LIBRARY_PATH".into(), "/opt/lib".into());
        let line = config.exec_cmd(&own, &net, &["nvidia-smi".into()], &[], None).shell_line();
        assert!(line.contains("--env=LD_LIBRARY_PATH=/opt/lib "), "{line}");
        assert!(line.contains(":/usr/local/nvidia/bin "), "{line}");
        // Everything else in the bundle is as without the grant.
        let mut same = got.clone();
        same["linux"].as_object_mut().unwrap().remove("devices");
        same["mounts"] = plain["mounts"].clone();
        same["process"]["env"] = plain["process"]["env"].clone();
        assert_eq!(same, plain);
    }

    #[test]
    fn the_host_image_with_a_gpu_gets_the_device_and_the_computers_own_driver_files() {
        let (mut config, spec, net) = fixture();
        config.nvidia = Some(nvidia());
        config.host_image = Some(spec.image.path.clone());
        let paths = config.paths(&spec.id);
        let plain = oci_spec(&config, &spec, &net, &paths);
        let got = oci_spec(&config, &with_gpu(&spec, config.nvidia.as_ref().unwrap(), 0), &net, &paths);
        assert_eq!(got["linux"]["devices"].as_array().unwrap().len(), 3);
        assert_eq!(got["mounts"], plain["mounts"]);
        assert_eq!(got["process"]["env"], plain["process"]["env"]);
    }

    #[test]
    fn a_gpu_is_one_sessions_at_a_time_and_mig_or_none_is_refused() {
        let (mut config, spec, _) = fixture();
        let host = nvidia();
        let none = GvisorBackend::new(config.clone(), ProcessRunner::default());
        let err = none.take_gpu(&with_gpu(&spec, &host, 0)).unwrap_err().to_string();
        assert!(err.contains("gives sessions none"), "{err}");
        none.take_gpu(&spec).unwrap();
        config.nvidia = Some(host.clone());
        let b = GvisorBackend::new(config, ProcessRunner::default());
        let a = with_gpu(&spec, &host, 0);
        b.take_gpu(&a).unwrap();
        // The same session again keeps it; another is refused.
        b.take_gpu(&a).unwrap();
        let mut other = with_gpu(&spec, &host, 0);
        other.id = SessionId::new("work-2").unwrap();
        let err = b.take_gpu(&other).unwrap_err().to_string();
        assert!(err.contains("GPU 0 is session work-1's"), "{err}");
        other.gpu = Some(gpu::GpuGrant::of(&host.devices[1], &host.driver));
        b.take_gpu(&other).unwrap();
        b.free_gpu(&a.id);
        let mut third = with_gpu(&spec, &host, 0);
        third.id = SessionId::new("work-3").unwrap();
        b.take_gpu(&third).unwrap();
        // A backend for the other offer, sharing the holds, can't give the
        // same GPU to a session of its own; one with its own map could.
        let config = b.config().clone();
        let hosting = GvisorBackend::new(config.clone(), ProcessRunner::default()).with_gpu_holds(b.gpus.clone());
        let mut service = with_gpu(&spec, &host, 0);
        service.id = SessionId::new("service-1").unwrap();
        let err = hosting.take_gpu(&service).unwrap_err().to_string();
        assert!(err.contains("GPU 0 is session work-3's"), "{err}");
        GvisorBackend::new(config, ProcessRunner::default()).take_gpu(&service).unwrap();
        hosting.free_gpu(&third.id);
        hosting.take_gpu(&service).unwrap();
        assert!(b.take_gpu(&third).unwrap_err().to_string().contains("session service-1's"));
        let err = b.take_gpu(&with_gpu(&spec, &host, 2)).unwrap_err().to_string();
        assert!(err.contains("MIG mode") && err.contains("nvidia-smi -i 2 -mig 0"), "{err}");
        let mut unknown = with_gpu(&spec, &host, 0);
        unknown.gpu.as_mut().unwrap().uuid = "GPU-ffffffff".into();
        assert!(b.take_gpu(&unknown).unwrap_err().to_string().contains("no GPU GPU-ffffffff"));
    }

    #[test]
    fn runsc_output_parses() {
        assert_eq!(parse_state(br#"{"id":"x","status":"running","pid":4}"#).as_deref(), Some("running"));
        assert_eq!(parse_wait(br#"{"id":"x","exitStatus":3}"#), Some(3));
        assert_eq!(parse_wait(b"garbage"), None);
    }

    #[cfg(not(target_os = "linux"))]
    #[tokio::test]
    async fn other_systems_get_a_clear_refusal() {
        use crate::backend::Backend;
        let (config, spec, _) = fixture();
        let b = GvisorBackend::new(config, ProcessRunner::default());
        let err = b.start(&spec.id).await.unwrap_err();
        assert!(err.to_string().contains("not supported on this OS"), "{err}");
    }
}
