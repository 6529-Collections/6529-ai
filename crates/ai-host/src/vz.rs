//! Apple's Virtualization framework: a Linux VM per session on a Mac, with
//! hardware virtualization, run by the VM runner `6529-ai-vm` as the
//! service's own user.
//!
//! The runner is a small Swift program in the app
//! (`deploy/release/macos/vm/`), since the framework is Objective-C and
//! this workspace forbids `unsafe` Rust. The backend writes a [`VmConfig`]
//! into the session's folder and starts `6529-ai-vm run <vm.json>`. The
//! runner checks the config against its own limits, boots the kernel with
//! the image read-only as `/dev/vda` and the workspace as `/dev/vdb`, and
//! gives the VM no network device, no shared folder and no other device
//! that reaches the host besides vsock. It prints `{"event":"started"}`
//! on its standard output once the VM runs, stops the VM when its standard
//! input closes, and exits when the VM stops.
//!
//! vsock carries everything else, as in Firecracker:
//! - the runner listens on the Unix socket `vsock_socket`, takes
//!   `CONNECT <port>\n` for the agent's port alone and answers `OK
//!   <port>\n`, so the shared module `vm` reaches the guest agent as it does in
//!   Firecracker;
//! - the guest's connections to the proxy arrive on the host's vsock port
//!   `egress_port`, and the runner carries each to the Unix socket
//!   `<vsock_socket>_<egress_port>`, where this backend hands it to the
//!   internet access proxy through an [`EgressSink`], as a connection from
//!   the session's own address. The proxy therefore knows a session by the
//!   VM its connection came from, and the guest can't reach any other host
//!   service.
//!
//! The image is the Firecracker image's, built for 64-bit ARM by
//! `deploy/guest/build.sh`. A new workspace is a sparse file of zeros the
//! size of the disk limit, which `ai6529-init` formats on the first boot.
//! A restore boots the VM once, without the session's process, and sends
//! the tar to the agent, so no file system or tar a session made is ever
//! read by the host's kernel or unpacked by this process.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub use crate::backend::{EgressSink, NoEgress};
use crate::net::SessionNet;
use crate::spec::{SessionId, SessionSpec};

/// macOS takes Unix socket paths up to 103 bytes.
pub const MAX_SOCKET_PATH: usize = 103;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VzConfig {
    /// The VM runner, `6529-ai-vm`.
    pub runner: String,
    /// An uncompressed 64-bit ARM Linux kernel (`Image`).
    pub kernel: String,
    pub sessions_dir: String,
    /// Where each session's Unix sockets go, by its slot in the sessions'
    /// range: a short path, since macOS caps a socket's at
    /// [`MAX_SOCKET_PATH`] bytes and the data folder can be long.
    pub sockets_dir: String,
    /// The init inside the guest image.
    pub init: String,
    pub agent_port: u32,
    /// The host's vsock port the guest's proxy connections go to.
    pub egress_port: u32,
    pub boot_timeout_ms: u64,
    pub stop_grace_ms: u64,
}

impl Default for VzConfig {
    fn default() -> Self {
        VzConfig {
            runner: "6529-ai-vm".into(),
            kernel: String::new(),
            sessions_dir: String::new(),
            sockets_dir: std::env::temp_dir().join("6529-ai-vm").to_string_lossy().into_owned(),
            init: "/sbin/ai6529-init".into(),
            agent_port: crate::agent::DEFAULT_PORT,
            egress_port: crate::net::PROXY_PORT.into(),
            boot_timeout_ms: 30_000,
            stop_grace_ms: 10_000,
        }
    }
}

/// What the runner reads: everything it needs to boot one VM, and nothing
/// that could give the VM another device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VmConfig {
    pub kernel: String,
    pub command_line: String,
    /// Attached read-only, as `/dev/vda`.
    pub root_image: String,
    /// Attached read-write, as `/dev/vdb`.
    pub workspace_image: String,
    pub cpus: u32,
    pub memory_mib: u64,
    pub console_log: String,
    pub vsock_socket: String,
    pub agent_port: u32,
    pub egress_port: u32,
    /// Where the next sleep saves the VM's state, for a session that may
    /// sleep. Set, the runner gives the VM a machine identifier and no
    /// entropy device, and checks that the framework can save it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub state_file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub machine_id_file: String,
    /// The state a wake restores, in place of a boot.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub restore_file: String,
}

/// Where a session's files live on the host. Paths are joined with '/',
/// since the backend runs on macOS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VzPaths {
    pub dir: String,
    pub workspace_image: String,
    pub config: String,
    pub log: String,
    /// What the runner writes to its standard error.
    pub runner_log: String,
    pub sockets: String,
    pub vsock: String,
    pub egress: String,
    /// The VM's machine identifier, for a session that may sleep: a
    /// restore needs the machine its state was saved from.
    pub machine_id: String,
}

impl VzConfig {
    pub fn paths(&self, id: &SessionId, net: &SessionNet) -> VzPaths {
        let dir = format!("{}/{id}", self.sessions_dir.trim_end_matches('/'));
        let sockets = format!("{}/{}", self.sockets_dir.trim_end_matches('/'), net.index);
        let vsock = format!("{sockets}/v.sock");
        VzPaths {
            workspace_image: format!("{dir}/workspace.img"),
            config: format!("{dir}/vm.json"),
            log: format!("{dir}/console.log"),
            runner_log: format!("{dir}/runner.log"),
            egress: format!("{vsock}_{}", self.egress_port),
            machine_id: format!("{dir}/machine-id"),
            dir,
            sockets,
            vsock,
        }
    }

    /// The kernel command line. The VM has no network device; the init
    /// gives the loopback device the proxy's address, formats the blank
    /// workspace and powers off at the end.
    pub fn boot_args(&self, spec: &SessionSpec, net: &SessionNet) -> String {
        format!(
            "console=hvc0 panic=1 ro root=/dev/vda rootfstype=ext4 init={init} ai6529.workspace=/dev/vdb \
             ai6529.pids={pids} ai6529.proxy={proxy} ai6529.agent_port={agent} ai6529.egress_port={egress} \
             ai6529.format={uid}:{gid} ai6529.halt=poweroff",
            init = self.init,
            pids = spec.limits.pids,
            proxy = net.proxy_url(None, None),
            agent = self.agent_port,
            egress = self.egress_port,
            uid = spec.process.uid,
            gid = spec.process.gid,
        )
    }

    pub fn vm_config(&self, spec: &SessionSpec, net: &SessionNet) -> VmConfig {
        let p = self.paths(&spec.id, net);
        let sleeps = spec.sleepable;
        VmConfig {
            kernel: self.kernel.clone(),
            command_line: self.boot_args(spec, net),
            root_image: spec.image.path.clone(),
            workspace_image: p.workspace_image.clone(),
            cpus: whole_cores(spec.limits.cpu_millis),
            memory_mib: spec.limits.memory_mib(),
            console_log: p.log.clone(),
            vsock_socket: p.vsock.clone(),
            agent_port: self.agent_port,
            egress_port: self.egress_port,
            state_file: if sleeps { p.state_file(1) } else { String::new() },
            machine_id_file: if sleeps { p.machine_id.clone() } else { String::new() },
            restore_file: String::new(),
        }
    }

    /// The config of a wake of `generation`: restored from its state, with
    /// the next sleep's state file beside it.
    pub fn wake_config(&self, spec: &SessionSpec, net: &SessionNet, generation: u32) -> VmConfig {
        let p = self.paths(&spec.id, net);
        VmConfig {
            state_file: p.state_file(generation + 1),
            machine_id_file: p.machine_id.clone(),
            restore_file: p.state_file(generation),
            ..self.vm_config(spec, net)
        }
    }
}

impl VzPaths {
    /// The VM state one sleep saves, named by its generation.
    pub fn state_file(&self, generation: u32) -> String {
        format!("{}/sleep-{generation}.vzstate", self.dir)
    }

    /// The paths the shared sleep record uses.
    pub fn session_paths(&self) -> crate::backend::SessionPaths {
        crate::backend::SessionPaths {
            dir: self.dir.clone(),
            workspace_image: self.workspace_image.clone(),
            workspace_mount: String::new(),
            staging: String::new(),
            bundle: String::new(),
            api_socket: String::new(),
            vsock: self.vsock.clone(),
            log: self.log.clone(),
        }
    }
}

/// macOS gives a process no share of a core, so a session gets whole
/// cores: its limit rounded down, and at least one. It never gets more
/// than the limit, past the one core every VM needs.
pub fn whole_cores(cpu_millis: u32) -> u32 {
    (cpu_millis / 1000).max(1)
}

/// The VM backend on a Mac.
pub struct VzBackend {
    config: VzConfig,
    #[cfg_attr(not(unix), allow(dead_code))]
    egress: Arc<dyn EgressSink>,
    #[cfg(unix)]
    sessions: std::sync::Mutex<std::collections::HashMap<SessionId, Arc<unix::Session>>>,
}

impl VzBackend {
    pub fn new(config: VzConfig, egress: Arc<dyn EgressSink>) -> VzBackend {
        VzBackend {
            config,
            egress,
            #[cfg(unix)]
            sessions: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    pub fn config(&self) -> &VzConfig {
        &self.config
    }
}

/// Whether the user `uid` is logged in at the Mac's screen, with the
/// screen unlocked, from what `ioreg -n Root -d1 -a` prints. Apple's
/// framework saves and restores a VM with a key it keeps for the
/// signed-in user, and at a locked screen it can't use it
/// (`errKCInteractionNotAllowed`): a save stops the VM, and a restore
/// fails. macOS 14 and later can lock the screen at the moment it logs a
/// user in by itself (`autoLoginUserScreenLocked` in
/// `/Library/Preferences/com.apple.loginwindow`). Anything short of this
/// user's session on the console with no lock, an output that doesn't
/// read included, answers no.
pub fn unlocked_at_screen(ioreg: &str, uid: u32) -> bool {
    let user = format!("<key>kCGSSessionUserIDKey</key><integer>{uid}</integer>");
    ioreg.split("<dict>").skip(1).any(|d| {
        let d: String = d.split("</dict>").next().unwrap_or("").split_whitespace().collect();
        d.contains(&user)
            && d.contains("<key>kCGSSessionOnConsoleKey</key><true/>")
            && !d.contains("<key>CGSSessionScreenIsLocked</key><true/>")
    })
}

#[cfg(unix)]
mod unix {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    use std::path::Path;
    use std::process::Stdio;
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::net::UnixListener;
    use tokio::process::{Child, ChildStdin, Command};
    use tokio::task::JoinHandle;

    use super::*;
    use crate::agent::AgentHello;
    use crate::backend::{Backend, ExecOutput, ExecRequest, GuestStatus, SleepInfo, SleepRecord, WakeInfo};
    use crate::error::HostError;
    use crate::sleep::{allocated, now_ms, read_record, sleeping, write_record};
    use crate::vm::{self, AgentLink, MainSlot};
    use crate::workspace::Checkpoint;
    use crate::BoxFuture;

    /// Whether this user is at the Mac's screen, unlocked, now
    /// ([`unlocked_at_screen`]). An `ioreg` that fails answers no: a refused
    /// sleep costs a retry, and a save that fails costs the session's
    /// memory. Elsewhere than a Mac, where tests run this backend with a
    /// stand-in runner, the answer is yes.
    #[cfg(target_os = "macos")]
    async fn unlocked_now() -> bool {
        match Command::new("/usr/sbin/ioreg").args(["-n", "Root", "-d1", "-a"]).output().await {
            Ok(out) if out.status.success() => {
                unlocked_at_screen(&String::from_utf8_lossy(&out.stdout), rustix::process::getuid().as_raw())
            }
            _ => false,
        }
    }

    #[cfg(not(target_os = "macos"))]
    async fn unlocked_now() -> bool {
        true
    }

    /// The refusal of a sleep or a wake at a locked screen.
    fn locked_refusal(id: &SessionId, what: &str) -> HostError {
        HostError::Invalid(format!(
            "this Mac's screen is locked, or this service's user isn't logged in at it, and Apple's framework \
             {what} a VM only for a user at an unlocked screen; session {id} is left as it was. Unlock the \
             screen, then try again"
        ))
    }

    /// One run of the runner. Dropping `stdin` tells it to stop the VM;
    /// the line `sleep` on it saves the VM and ends the runner.
    pub struct Vm {
        child: Child,
        stdin: ChildStdin,
        /// The runner's events after `started`.
        events: tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
    }

    pub struct Session {
        spec: SessionSpec,
        net: SessionNet,
        paths: VzPaths,
        link: AgentLink,
        vm: tokio::sync::Mutex<Option<Vm>>,
        main: Arc<MainSlot>,
        egress: std::sync::Mutex<Option<JoinHandle<()>>>,
        /// What the guest agent of the current boot can do.
        hello: std::sync::Mutex<AgentHello>,
    }

    impl Session {
        fn new(spec: SessionSpec, net: SessionNet, paths: VzPaths, port: u32) -> Session {
            Session {
                link: AgentLink { socket: paths.vsock.clone(), port },
                spec,
                net,
                paths,
                vm: tokio::sync::Mutex::new(None),
                main: Arc::new(MainSlot::default()),
                egress: std::sync::Mutex::new(None),
                hello: std::sync::Mutex::new(AgentHello::default()),
            }
        }

        fn end_egress(&self) {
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

        /// The generation of its latest sleep, 0 before any.
        fn generation(&self) -> u32 {
            read_record(&self.paths.session_paths()).map(|r| r.info.generation).unwrap_or(0)
        }
    }

    /// Writes the runner's config through a new file renamed over the old.
    fn write_config(paths: &VzPaths, config: &VmConfig) -> Result<(), HostError> {
        let body = serde_json::to_vec_pretty(config).map_err(|e| HostError::Protocol(e.to_string()))?;
        let tmp = format!("{}.tmp", paths.config);
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&tmp)?;
        std::io::Write::write_all(&mut f, &body)?;
        drop(f);
        std::fs::rename(&tmp, &paths.config)?;
        Ok(())
    }

    fn private_dir(path: &str) -> std::io::Result<()> {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
    }

    impl VzBackend {
        fn session(&self, id: &SessionId) -> Result<Arc<Session>, HostError> {
            let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.get(id).cloned().ok_or_else(|| HostError::UnknownSession(id.to_string()))
        }

        /// The session, or one asleep in its folder since a run before,
        /// which becomes known from its record. Its proxy socket comes back
        /// at its wake.
        fn known(&self, id: &SessionId) -> Result<Arc<Session>, HostError> {
            if let Ok(s) = self.session(id) {
                return Ok(s);
            }
            let dir = format!("{}/{id}", self.config.sessions_dir.trim_end_matches('/'));
            let probe = crate::backend::SessionPaths { dir, ..crate::backend::SessionPaths::new("", id) };
            let record = read_record(&probe).ok_or_else(|| HostError::UnknownSession(id.to_string()))?;
            if record.spec.id != *id || record.backend != "vz" {
                return Err(HostError::Invalid(format!("{} isn't a Mac VM's sleep of session {id}", probe.dir)));
            }
            let paths = self.config.paths(id, &record.net);
            let s = Arc::new(Session::new(record.spec, record.net, paths, self.config.agent_port));
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            Ok(map.entry(id.clone()).or_insert(s).clone())
        }

        /// The runner's config for a boot: the session's, with the file its
        /// next sleep saves to.
        fn boot_config(&self, s: &Session) -> VmConfig {
            let mut config = self.config.vm_config(&s.spec, &s.net);
            if s.spec.sleepable {
                config.state_file = s.paths.state_file(s.generation() + 1);
            }
            config
        }

        /// Takes the guest's proxy connections on the session's socket.
        fn listen_egress(&self, s: &Session) -> Result<(), HostError> {
            let mut task = s.egress.lock().unwrap_or_else(|e| e.into_inner());
            if task.is_some() {
                return Ok(());
            }
            private_dir(&s.paths.sockets)?;
            let _ = std::fs::remove_file(&s.paths.egress);
            let listener = UnixListener::bind(&s.paths.egress)?;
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

        /// Starts the runner with `config`, boots or restores the VM and
        /// waits until the guest agent runs a command, or for a restore,
        /// only until the VM runs. Starts none of the session's own
        /// processes.
        async fn boot(&self, s: &Session, config: &VmConfig) -> Result<Vm, HostError> {
            write_config(&s.paths, config)?;
            let restoring = !config.restore_file.is_empty();
            let _ = tokio::fs::remove_file(&s.paths.vsock).await;
            let runner_log = std::fs::OpenOptions::new().create(true).append(true).open(&s.paths.runner_log)?;
            let mut child = Command::new(&self.config.runner)
                .arg("run")
                .arg(&s.paths.config)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(runner_log)
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| HostError::Io(std::io::Error::new(e.kind(), format!("{}: {e}", self.config.runner))))?;
            let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
                let _ = child.kill().await;
                return Err(HostError::Protocol("the VM runner's pipes are missing".into()));
            };
            let mut lines = BufReader::new(stdout).lines();
            let started = async {
                while let Some(line) = lines.next_line().await? {
                    let event: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
                    match event.get("event").and_then(|e| e.as_str()) {
                        Some("started") => return Ok(()),
                        Some("error") => {
                            let why = event.get("error").and_then(|e| e.as_str()).unwrap_or(&line);
                            return Err(HostError::Invalid(format!("the VM runner refused {}: {why}", s.spec.id)));
                        }
                        _ => log::info!("the VM runner of {}: {line}", s.spec.id),
                    }
                }
                Err(HostError::Io(std::io::Error::other(format!(
                    "the VM runner of {} ended before the VM started; the end of its log, {}:\n{}",
                    s.spec.id,
                    s.paths.runner_log,
                    vm::console_tail(&s.paths.runner_log)
                ))))
            };
            let started = match tokio::time::timeout(Duration::from_millis(self.config.boot_timeout_ms), started).await
            {
                Ok(r) => r,
                Err(_) => Err(HostError::Timeout(format!(
                    "the VM of {} didn't start in {} ms",
                    s.spec.id, self.config.boot_timeout_ms
                ))),
            };
            if let Err(e) = started {
                let _ = child.kill().await;
                return Err(e);
            }
            // Its later lines say why the VM stopped, or that it slept.
            let id = s.spec.id.clone();
            let (events_to, events) = tokio::sync::mpsc::unbounded_channel();
            tokio::spawn(async move {
                while let Ok(Some(line)) = lines.next_line().await {
                    log::info!("the VM runner of {id}: {line}");
                    if let Ok(event) = serde_json::from_str::<serde_json::Value>(&line) {
                        let _ = events_to.send(event);
                    }
                }
            });
            let mut vm = Vm { child, stdin, events };
            if restoring {
                // The guest runs on from its saved memory: its agent answers
                // once the wake's own call reaches it.
                return Ok(vm);
            }
            let timeout = self.config.boot_timeout_ms;
            let ready = async {
                vm::wait_for_agent(&s.link, &s.spec, &s.net, &mut vm.child, timeout, &s.paths.log).await?;
                vm::install_trust(&s.link, &s.spec).await
            };
            match ready.await {
                Ok(()) => {
                    s.set_hello(vm::hello(&s.link).await);
                    Ok(vm)
                }
                Err(e) => {
                    let _ = vm.child.kill().await;
                    Err(e)
                }
            }
        }

        /// The session's folder, workspace, runner config and proxy socket.
        async fn make(&self, spec: &SessionSpec, paths: &VzPaths) -> Result<(), HostError> {
            for (what, file) in [
                ("the VM runner", &self.config.runner),
                ("the guest kernel", &self.config.kernel),
                ("the image", &spec.image.path),
            ] {
                if !Path::new(file).is_file() {
                    return Err(HostError::NotSupported(format!("{what} is not at {file}")));
                }
            }
            let longest = paths.egress.len();
            if longest > MAX_SOCKET_PATH {
                return Err(HostError::Invalid(format!(
                    "the socket {} is {longest} bytes long, over the {MAX_SOCKET_PATH} macOS takes; give the VM \
                     sockets a shorter folder",
                    paths.egress
                )));
            }
            // What a run of the service before left under this session's
            // name or slot is no session's now.
            self.unmake(paths);
            private_dir(&paths.dir)?;
            private_dir(&paths.sockets)?;
            let ws =
                std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&paths.workspace_image)?;
            // Sparse: it takes disk as the guest writes.
            ws.set_len(spec.limits.disk_bytes)?;
            drop(ws);
            Ok(())
        }

        fn unmake(&self, paths: &VzPaths) {
            let _ = std::fs::remove_dir_all(&paths.sockets);
            let _ = std::fs::remove_dir_all(&paths.dir);
        }
    }

    impl Backend for VzBackend {
        fn name(&self) -> &'static str {
            "vz"
        }

        fn create<'a>(
            &'a self,
            spec: &'a SessionSpec,
            net: &'a SessionNet,
            restore_from: Option<&'a Path>,
        ) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move {
                spec.validate()?;
                crate::backend::refuse_taken(&spec.id, self.sessions.lock().unwrap_or_else(|e| e.into_inner()).keys())?;
                let paths = self.config.paths(&spec.id, net);
                // A sleep that a session whose ID differs from this one only
                // in case left in this folder is still that session's, so
                // the folder is left as it is.
                if let Some(r) = read_record(&paths.session_paths()) {
                    if r.spec.id != spec.id {
                        return Err(HostError::Invalid(format!(
                            "{} holds the sleep of session {}, whose ID differs from {} only in case",
                            paths.dir, r.spec.id, spec.id
                        )));
                    }
                }
                let session = Arc::new(Session::new(spec.clone(), net.clone(), paths, self.config.agent_port));
                let made = async {
                    self.make(spec, &session.paths).await?;
                    write_config(&session.paths, &self.boot_config(&session))?;
                    self.listen_egress(&session)
                };
                if let Err(e) = made.await {
                    session.end_egress();
                    self.unmake(&session.paths);
                    return Err(e);
                }
                if let Some(tar) = restore_from {
                    // The VM formats the workspace and unpacks the tar on
                    // a boot of its own, then powers off.
                    let restored = async {
                        let mut vm = self.boot(&session, &self.boot_config(&session)).await?;
                        let result = vm::restore(&session.link, spec, tar).await;
                        let halted = vm::halt(&session.link, &mut vm.child, self.config.stop_grace_ms).await;
                        result.and(halted)
                    };
                    if let Err(e) = restored.await {
                        session.end_egress();
                        self.unmake(&session.paths);
                        return Err(e);
                    }
                }
                self.sessions.lock().unwrap_or_else(|e| e.into_inner()).insert(spec.id.clone(), session);
                Ok(())
            })
        }

        fn start<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move {
                let s = self.session(id)?;
                let mut slot = s.vm.lock().await;
                if let Some(vm) = slot.as_mut() {
                    if vm.child.try_wait()?.is_none() {
                        return Err(HostError::Invalid(format!("{id} is already running")));
                    }
                }
                if sleeping(&s.paths.session_paths()) {
                    return Err(HostError::Invalid(format!("session {id} is asleep; wake it before you start it")));
                }
                s.main.end();
                let mut vm = self.boot(&s, &self.boot_config(&s)).await?;
                let req = vm::agent_request(&s.spec, &s.net, &ExecRequest::new(s.spec.process.argv.clone()));
                if let Err(e) = s.main.start(&s.link, s.hello(), req).await {
                    let _ = vm.child.kill().await;
                    return Err(e);
                }
                *slot = Some(vm);
                Ok(())
            })
        }

        fn exec<'a>(&'a self, id: &'a SessionId, req: &'a ExecRequest) -> BoxFuture<'a, Result<ExecOutput, HostError>> {
            Box::pin(async move {
                let s = self.session(id)?;
                vm::exec(&s.link, &s.spec, &s.net, req).await
            })
        }

        fn checkpoint<'a>(
            &'a self,
            id: &'a SessionId,
            checkpoints: &'a Path,
        ) -> BoxFuture<'a, Result<Checkpoint, HostError>> {
            Box::pin(async move {
                let s = self.session(id)?;
                let mut slot = s.vm.lock().await;
                let running = match slot.as_mut() {
                    Some(vm) => vm.child.try_wait()?.is_none(),
                    None => false,
                };
                if running {
                    drop(slot);
                    return vm::write_checkpoint(&s.link, &s.spec, checkpoints).await;
                }
                if sleeping(&s.paths.session_paths()) {
                    return Err(HostError::Invalid(format!(
                        "session {id} is asleep; wake it before you checkpoint it"
                    )));
                }
                // As in Firecracker: a VM that is off boots again, without
                // the session's process, so only the guest's kernel reads
                // the workspace.
                let mut vm = self.boot(&s, &self.boot_config(&s)).await?;
                let result = vm::write_checkpoint(&s.link, &s.spec, checkpoints).await;
                let halted = vm::halt(&s.link, &mut vm.child, self.config.stop_grace_ms).await;
                let cp = result?;
                halted?;
                Ok(cp)
            })
        }

        fn status<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<GuestStatus, HostError>> {
            Box::pin(async move {
                let s = self.known(id)?;
                let mut slot = s.vm.lock().await;
                Ok(match slot.as_mut() {
                    None if sleeping(&s.paths.session_paths()) => GuestStatus::Asleep,
                    None => GuestStatus::Created,
                    Some(vm) => match vm.child.try_wait()? {
                        None => match s.main.exit(&s.link).await {
                            None => GuestStatus::Running,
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
                let mut slot = s.vm.lock().await;
                let result = match slot.as_mut() {
                    Some(vm) => vm::halt(&s.link, &mut vm.child, self.config.stop_grace_ms).await,
                    None => Ok(()),
                };
                s.main.end();
                result
            })
        }

        fn destroy<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move {
                let s = self.known(id)?;
                if let Some(mut vm) = s.vm.lock().await.take() {
                    let _ = vm.child.kill().await;
                }
                s.main.end();
                s.end_egress();
                self.unmake(&s.paths);
                self.sessions.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
                Ok(())
            })
        }

        fn sleep<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<SleepInfo, HostError>> {
            Box::pin(async move {
                let s = self.session(id)?;
                if !s.spec.sleepable {
                    return Err(HostError::NotSupported(format!(
                        "session {id} started without a sleep policy, so its VM booted without what Apple's \
                         framework needs to save it"
                    )));
                }
                if s.spec.trust.is_some() {
                    return Err(HostError::NotSupported(format!(
                        "session {id} records inside its HTTPS, and the proxy's authority for it lives in the \
                         service's memory only, so it can't sleep"
                    )));
                }
                // A save at a locked screen would stop the VM.
                if !unlocked_now().await {
                    return Err(locked_refusal(id, "saves"));
                }
                let mut slot = s.vm.lock().await;
                let Some(vm) = slot.as_mut() else {
                    return Err(HostError::Invalid(format!("session {id}'s VM isn't running, so it can't sleep")));
                };
                if vm.child.try_wait()?.is_some() {
                    return Err(HostError::Invalid(format!("session {id}'s VM isn't running, so it can't sleep")));
                }
                if !s.hello().sleep || !s.main.detached() {
                    return Err(HostError::NotSupported(format!(
                        "the guest agent in session {id}'s image can't sleep: its Linux guest was built before \
                         sleeping sessions, and deploy/guest/build.sh builds one that can"
                    )));
                }
                let generation = s.generation() + 1;
                let state = s.paths.state_file(generation);
                let started = std::time::Instant::now();
                vm::ready_for_sleep(&s.link, &s.spec).await?;
                let saved = async {
                    tokio::io::AsyncWriteExt::write_all(&mut vm.stdin, b"sleep\n").await?;
                    let wait = async {
                        while let Some(event) = vm.events.recv().await {
                            match event.get("event").and_then(|e| e.as_str()) {
                                Some("slept") => return Ok(()),
                                Some("error") => {
                                    let why = event.get("error").and_then(|e| e.as_str()).unwrap_or("no reason");
                                    return Err(HostError::Invalid(format!("the VM runner didn't save {id}: {why}")));
                                }
                                _ => {}
                            }
                        }
                        Err(HostError::Io(std::io::Error::other(format!(
                            "the VM runner of {id} ended before it said the VM slept"
                        ))))
                    };
                    tokio::time::timeout(Duration::from_secs(600), wait)
                        .await
                        .map_err(|_| HostError::Timeout(format!("saving the VM of {id}")))?
                };
                if let Err(e) = saved.await {
                    let _ = std::fs::remove_file(&state);
                    if let Err(e) = vm::woke(&s.link, &s.spec, Duration::from_secs(10)).await {
                        log::warn!("session {id}: its processes may still be frozen after a failed sleep: {e}");
                    }
                    return Err(e);
                }
                let _ = tokio::time::timeout(Duration::from_secs(30), vm.child.wait()).await;
                *slot = None;
                let mut spec = s.spec.clone();
                spec.egress = Default::default();
                let memory_bytes = s.spec.limits.memory_mib() << 20;
                let info = SleepInfo {
                    generation,
                    slept_ms: now_ms(),
                    disk_bytes: allocated(&state) + allocated(&s.paths.workspace_image),
                    memory_bytes,
                    memory_kept_bytes: allocated(&state),
                    took_ms: started.elapsed().as_millis() as u64,
                };
                let record = SleepRecord {
                    format: 1,
                    backend: "vz".into(),
                    spec,
                    net: s.net.clone(),
                    info,
                    woken_ms: None,
                    layout: 0,
                };
                write_record(&s.paths.session_paths(), &record)?;
                let _ = std::fs::remove_file(s.paths.state_file(generation - 1));
                log::info!(
                    "session {id} sleeps as generation {generation}: a state file of {} bytes, in {} ms",
                    record.info.memory_kept_bytes,
                    record.info.took_ms
                );
                Ok(record.info)
            })
        }

        fn wake<'a>(&'a self, id: &'a SessionId, generation: u32) -> BoxFuture<'a, Result<WakeInfo, HostError>> {
            Box::pin(async move {
                let s = self.known(id)?;
                let mut slot = s.vm.lock().await;
                if let Some(vm) = slot.as_mut() {
                    if vm.child.try_wait()?.is_none() {
                        return Err(HostError::Invalid(format!("session {id} runs; it isn't asleep")));
                    }
                }
                let sp = s.paths.session_paths();
                let mut record = read_record(&sp)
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
                // A restore at a locked screen fails, after the generation
                // is marked spent below.
                if !unlocked_now().await {
                    return Err(locked_refusal(id, "restores"));
                }
                let started = std::time::Instant::now();
                self.listen_egress(&s)?;
                // The restored guest writes to its workspace as soon as it
                // runs, so the generation is marked first.
                record.woken_ms = Some(now_ms());
                write_record(&sp, &record)?;
                let config = self.config.wake_config(&s.spec, &s.net, generation);
                let mut vm = self.boot(&s, &config).await.map_err(|e| {
                    HostError::Invalid(format!(
                        "session {id} didn't restore from generation {generation}, which is spent: {e}"
                    ))
                })?;
                let notes = match vm::woke(&s.link, &s.spec, Duration::from_secs(30)).await {
                    Ok(notes) => notes,
                    Err(e) => {
                        let _ = vm.child.kill().await;
                        return Err(e);
                    }
                };
                let hello = vm::hello(&s.link).await;
                s.set_hello(hello);
                if hello.main {
                    s.main.take_up_detached();
                }
                *slot = Some(vm);
                let took_ms = started.elapsed().as_millis() as u64;
                log::info!("session {id} woke from generation {generation} in {took_ms} ms");
                Ok(WakeInfo { generation, took_ms, notes })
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
                    let Ok(s) = self.known(&id) else { continue };
                    match read_record(&s.paths.session_paths()) {
                        Some(r) if r.woken_ms.is_none() && r.backend == "vz" => out.push(r),
                        _ => {}
                    }
                }
                out.sort_by_key(|r| (r.info.slept_ms, r.spec.id.clone()));
                Ok(out)
            })
        }
    }
}

#[cfg(not(unix))]
mod stub {
    use std::path::Path;

    use super::*;
    use crate::backend::{Backend, ExecOutput, ExecRequest, GuestStatus};
    use crate::error::HostError;
    use crate::workspace::Checkpoint;
    use crate::BoxFuture;

    fn unsupported<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T, HostError>> {
        Box::pin(async {
            Err(HostError::NotSupported(
                "Apple's Virtualization framework runs on macOS only; not supported on this OS".into(),
            ))
        })
    }

    impl Backend for VzBackend {
        fn name(&self) -> &'static str {
            "vz"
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
    /// `ioreg -n Root -d1 -a`'s console users on an EC2 Mac with macOS
    /// 15.8.3, its user, 502, logged in by itself at an unlocked screen
    /// (5 December 2026).
    const IOREG_UNLOCKED: &str = include_str!("vz/ioreg-unlocked.plist");

    #[test]
    fn a_locked_screen_is_read_from_ioreg() {
        use super::unlocked_at_screen;
        assert!(unlocked_at_screen(IOREG_UNLOCKED, 502));
        // The same, locked, as the Mac printed it right after a locked
        // auto-login.
        let locked = IOREG_UNLOCKED.replace(
            "\t\t<key>CGSSessionUniqueSessionUUID</key>",
            "\t\t<key>CGSSessionScreenIsLocked</key>\n\t\t<true/>\n\t\t<key>CGSSessionScreenLockedTime</key>\n\t\t<integer>1796491936</integer>\n\t\t<key>CGSSessionUniqueSessionUUID</key>",
        );
        assert_ne!(locked, IOREG_UNLOCKED);
        assert!(!unlocked_at_screen(&locked, 502));
        // A user with no session at the screen, as 50 is beside 502, and
        // an output that doesn't read, answer no.
        assert!(!unlocked_at_screen(IOREG_UNLOCKED, 50));
        assert!(!unlocked_at_screen("", 502));
        assert!(!unlocked_at_screen("ioreg: error", 502));
        // So does a session that isn't the console's.
        let away = IOREG_UNLOCKED.replace(
            "<key>kCGSSessionOnConsoleKey</key>\n\t\t<true/>",
            "<key>kCGSSessionOnConsoleKey</key>\n\t\t<false/>",
        );
        assert_ne!(away, IOREG_UNLOCKED);
        assert!(!unlocked_at_screen(&away, 502));
    }

    use super::*;
    use crate::net::{SessionRange, DEFAULT_PROXY};

    fn fixture() -> (VzConfig, SessionSpec, SessionNet) {
        let config = VzConfig {
            runner: "/Applications/6529 AI.app/Contents/Resources/6529-ai/bin/6529-ai-vm".into(),
            kernel: "/Applications/6529 AI.app/Contents/Resources/6529-ai/guest/Image".into(),
            sessions_dir: "/Users/ai/Library/Application Support/6529-ai/host/sessions".into(),
            sockets_dir: "/var/folders/xy/abcdefgh/T/6529-ai-vm".into(),
            ..VzConfig::default()
        };
        (config, crate::fixtures::spec(), SessionNet::for_index(SessionRange::DEFAULT, 3, DEFAULT_PROXY))
    }

    #[test]
    fn the_runners_config_matches_the_fixture() {
        let (config, spec, net) = fixture();
        let got = serde_json::to_string_pretty(&config.vm_config(&spec, &net)).unwrap() + "\n";
        crate::fixtures::check("work-session.vz.json", &got);
    }

    #[test]
    fn sockets_go_by_slot_and_the_proxys_takes_the_vsock_port() {
        let (config, spec, net) = fixture();
        let p = config.paths(&spec.id, &net);
        assert_eq!(p.vsock, "/var/folders/xy/abcdefgh/T/6529-ai-vm/3/v.sock");
        assert_eq!(p.egress, "/var/folders/xy/abcdefgh/T/6529-ai-vm/3/v.sock_3128");
        assert!(p.egress.len() <= MAX_SOCKET_PATH);
        assert!(p.workspace_image.starts_with(&config.sessions_dir));
    }

    #[test]
    fn cores_round_down_to_at_least_one() {
        assert_eq!(whole_cores(100), 1);
        assert_eq!(whole_cores(1000), 1);
        assert_eq!(whole_cores(1999), 1);
        assert_eq!(whole_cores(2000), 2);
        assert_eq!(whole_cores(8500), 8);
    }

    #[test]
    fn the_vm_config_takes_no_field_it_doesnt_know() {
        let (config, spec, net) = fixture();
        let mut v = serde_json::to_value(config.vm_config(&spec, &net)).unwrap();
        v["network"] = serde_json::json!("nat");
        let e = serde_json::from_value::<VmConfig>(v).unwrap_err();
        assert!(e.to_string().contains("unknown field `network`"), "{e}");
    }

    #[cfg(not(unix))]
    #[tokio::test]
    async fn other_systems_get_a_clear_refusal() {
        use crate::backend::Backend;
        let (config, spec, net) = fixture();
        let b = VzBackend::new(config, Arc::new(NoEgress));
        let err = b.create(&spec, &net, None).await.unwrap_err();
        assert!(err.to_string().contains("not supported on this OS"), "{err}");
    }
}

/// The backend against the stand-in runner, `examples/fake_vm_runner.rs`,
/// which serves the real guest agent and runs its commands on this
/// computer. The runner and a VM are tested on a Mac (docs/TESTING.md).
#[cfg(all(test, unix))]
mod unix_tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;
    use crate::backend::{Backend, ExecRequest, GuestStatus};
    use crate::error::HostError;
    use crate::helper::Duplex;
    use crate::net::{SessionRange, DEFAULT_PROXY};

    fn fake_runner() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let target = exe.parent().and_then(Path::parent).unwrap();
        let path = target.join("examples").join("fake_vm_runner");
        assert!(path.is_file(), "{} is missing; `cargo test` builds it", path.display());
        path
    }

    /// Echoes each connection back, and records which session it came
    /// from.
    #[derive(Default)]
    struct EchoSink(Mutex<Vec<u16>>);

    impl EgressSink for EchoSink {
        fn connection(&self, net: &SessionNet, stream: Box<dyn Duplex>) {
            self.0.lock().unwrap().push(net.index);
            tokio::spawn(async move {
                let (mut r, mut w) = tokio::io::split(stream);
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    }

    struct Setup {
        backend: VzBackend,
        sink: Arc<EchoSink>,
        root: PathBuf,
        image: String,
    }

    fn setup(tag: &str, kernel: &str) -> Setup {
        // Short, for the sockets.
        let root = PathBuf::from(format!("/tmp/vz-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(kernel), "kernel").unwrap();
        std::fs::write(root.join("rootfs.ext4"), "image").unwrap();
        let sink = Arc::new(EchoSink::default());
        let config = VzConfig {
            runner: fake_runner().to_string_lossy().into_owned(),
            kernel: root.join(kernel).to_string_lossy().into_owned(),
            sessions_dir: root.join("sessions").to_string_lossy().into_owned(),
            sockets_dir: root.join("s").to_string_lossy().into_owned(),
            boot_timeout_ms: 10_000,
            stop_grace_ms: 2_000,
            ..VzConfig::default()
        };
        let image = root.join("rootfs.ext4").to_string_lossy().into_owned();
        Setup { backend: VzBackend::new(config, sink.clone()), sink, root, image }
    }

    fn spec(id: &str, image: &str) -> SessionSpec {
        let mut s: SessionSpec = crate::fixtures::spec();
        s.id = SessionId::new(id).unwrap();
        s.image.path = image.into();
        s.limits.disk_bytes = 64 << 20;
        s
    }

    fn net(index: u16) -> SessionNet {
        SessionNet::for_index(SessionRange::DEFAULT, index, DEFAULT_PROXY)
    }

    fn sh(script: &str) -> ExecRequest {
        ExecRequest::new(["sh", "-c", script])
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_runs_checkpoints_restores_and_goes() {
        let s = setup("life", "Image");
        let b = &s.backend;
        let a = spec("vz-a", &s.image);
        b.create(&a, &net(0), None).await.unwrap();
        let p = b.config().paths(&a.id, &net(0));
        let ws = std::fs::metadata(&p.workspace_image).unwrap();
        assert_eq!(ws.len(), 64 << 20, "the workspace is the disk limit's size");
        let cfg: VmConfig = serde_json::from_slice(&std::fs::read(&p.config).unwrap()).unwrap();
        assert!(cfg.command_line.contains("ai6529.egress_port=3128"));
        assert_eq!(b.status(&a.id).await.unwrap(), GuestStatus::Created);

        b.start(&a.id).await.unwrap();
        let out = b.exec(&a.id, &sh("echo kept > note && cat note && echo \"$HTTPS_PROXY\"")).await.unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "kept\nhttp://10.65.255.254:3128\n");
        let e = b.start(&a.id).await.unwrap_err();
        assert!(e.to_string().contains("already running"), "{e}");

        // A connection the guest opens to the proxy reaches the sink as
        // this session's.
        let mut c = tokio::net::UnixStream::connect(&p.egress).await.unwrap();
        c.write_all(b"CONNECT example.com:443 HTTP/1.1\r\n\r\n").await.unwrap();
        let mut back = [0u8; 8];
        c.read_exact(&mut back).await.unwrap();
        assert_eq!(&back, b"CONNECT ");
        assert_eq!(*s.sink.0.lock().unwrap(), [0]);

        let cps = s.root.join("checkpoints");
        let first = b.checkpoint(&a.id, &cps).await.unwrap();
        assert!(first.path.is_file());
        b.stop(&a.id).await.unwrap();
        assert!(matches!(b.status(&a.id).await.unwrap(), GuestStatus::Exited(_)));
        // A checkpoint of the stopped session boots it again for the agent.
        let again = b.checkpoint(&a.id, &cps).await.unwrap();
        assert_eq!(again.sha256, first.sha256);

        // Another session starts from the checkpoint, unpacked by its agent.
        let r = spec("vz-r", &s.image);
        b.create(&r, &net(1), Some(&first.path)).await.unwrap();
        b.start(&r.id).await.unwrap();
        let out = b.exec(&r.id, &ExecRequest::new(["cat", "note"])).await.unwrap();
        assert_eq!(out.stdout, b"kept\n");

        for id in [&a.id, &r.id] {
            b.destroy(id).await.unwrap();
        }
        assert!(!Path::new(&p.dir).exists() && !Path::new(&p.sockets).exists());
        assert!(matches!(b.exec(&a.id, &sh("true")).await, Err(HostError::UnknownSession(_))));
        let _ = std::fs::remove_dir_all(&s.root);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refusals_say_why_and_leave_nothing() {
        let s = setup("refuse", "Image-refuse-me");
        let b = &s.backend;
        let a = spec("vz-x", &s.image);
        b.create(&a, &net(2), None).await.unwrap();
        let e = b.start(&a.id).await.unwrap_err();
        assert!(e.to_string().contains("the VM runner refused vz-x: cpus: 64 is over"), "{e}");
        b.destroy(&a.id).await.unwrap();

        // A restore that can't boot leaves no session behind.
        let tar = s.root.join("cp.tar");
        std::fs::write(&tar, b"").unwrap();
        assert!(b.create(&spec("vz-y", &s.image), &net(3), Some(&tar)).await.is_err());
        assert!(!Path::new(&b.config().paths(&SessionId::new("vz-y").unwrap(), &net(3)).dir).exists());

        let missing = spec("vz-z", "/nowhere/rootfs.ext4");
        let e = b.create(&missing, &net(4), None).await.unwrap_err();
        assert!(matches!(e, HostError::NotSupported(_)) && e.to_string().contains("/nowhere/rootfs.ext4"), "{e}");

        // An ID that differs from a running session's only in case would
        // share its folder on a Mac's volume, so it is refused, and the
        // running session's files stay.
        let c = spec("vz-case", &s.image);
        b.create(&c, &net(6), None).await.unwrap();
        let e = b.create(&spec("VZ-Case", &s.image), &net(7), None).await.unwrap_err();
        assert!(e.to_string().contains("differs from it only in case"), "{e}");
        assert!(Path::new(&b.config().paths(&c.id, &net(6)).workspace_image).is_file());
        b.destroy(&c.id).await.unwrap();
        // So is one whose folder holds a sleep of such a session, as a
        // Mac's volume shows the folder of "vz-sleeper" under "VZ-Sleeper".
        let twin = spec("VZ-Sleeper", &s.image);
        let p = b.config().paths(&twin.id, &net(8));
        std::fs::create_dir_all(&p.dir).unwrap();
        let record = crate::backend::SleepRecord {
            format: 1,
            backend: "vz".into(),
            spec: spec("vz-sleeper", &s.image),
            net: net(8),
            info: crate::backend::SleepInfo {
                generation: 1,
                slept_ms: 0,
                disk_bytes: 0,
                memory_bytes: 0,
                memory_kept_bytes: 0,
                took_ms: 0,
            },
            woken_ms: None,
            layout: 0,
        };
        crate::sleep::write_record(&p.session_paths(), &record).unwrap();
        let e = b.create(&twin, &net(8), None).await.unwrap_err();
        assert!(e.to_string().contains("holds the sleep of session vz-sleeper"), "{e}");
        assert!(crate::sleep::read_record(&p.session_paths()).is_some(), "the sleep stays");

        let long = VzBackend::new(
            VzConfig { sockets_dir: format!("/tmp/{}", "x".repeat(100)), ..b.config().clone() },
            Arc::new(NoEgress),
        );
        let e = long.create(&spec("vz-l", &s.image), &net(5), None).await.unwrap_err();
        assert!(e.to_string().contains("over the 103 macOS takes"), "{e}");
        let _ = std::fs::remove_dir_all(&s.root);
    }
}
