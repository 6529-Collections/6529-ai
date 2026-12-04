//! OpenVMM on Windows: a Linux VM per session on Windows Hypervisor
//! Platform, run by `openvmm.exe` as the service's own user.
//!
//! OpenVMM is Microsoft's virtual machine monitor, a separate program,
//! built from the source pinned in `pins/engines.tsv`. Windows Hypervisor
//! Platform is the interface through which Windows' hypervisor runs VMs for
//! programs, and it lets a user who is not an administrator make one. The
//! backend starts one `openvmm.exe` per running session with the command
//! line [`OpenVmmConfig::args`] builds. It boots the kernel directly, with
//! the image read-only as `/dev/vda` and the workspace as `/dev/vdb`, both
//! virtio block devices on a PCI Express port, and gives the VM no network
//! device. Its serial console goes to a file. OpenVMM stops the VM and
//! exits when the guest powers off, reboots or crashes, and when its
//! standard input closes.
//!
//! vsock carries everything else, as in Firecracker and on a Mac.
//! OpenVMM's virtio vsock device listens on the AF_UNIX socket `vsock`:
//! the host writes `CONNECT <port>\n` and reads `OK <port>\n`, so
//! the shared VM code reaches the guest agent as it does elsewhere. A guest's
//! connection to the host's vsock port `egress_port` arrives on the socket
//! `<vsock>_<egress_port>`, where this backend hands it to the internet
//! access proxy through an [`EgressSink`]. The proxy therefore knows a
//! session by the VM its connection came from, and the guest reaches no
//! other host service.
//!
//! The image is the Firecracker image, and the kernel the same `vmlinux`.
//! A new workspace is a file of zeros the size of the disk limit, which
//! `ai6529-init` formats on the first boot. A restore boots the VM once,
//! without the session's process, and sends the tar to the agent, so the
//! host never reads a file system or unpacks a tar that a session made.

use std::sync::Arc;

use crate::backend::EgressSink;
use crate::net::SessionNet;
use crate::spec::{SessionId, SessionSpec};

/// The longest socket path Windows takes.
pub const MAX_SOCKET_PATH: usize = 107;

/// What OpenVMM prints when Windows gives it no hypervisor.
#[cfg(windows)]
const NO_HYPERVISOR: &str = "no hypervisor available";

/// What a session's start says then.
pub const WHP_NOT_READY: &str = "OpenVMM found no hypervisor: Windows Hypervisor Platform is off, or Windows \
     hasn't restarted since it was turned on. Turn it on in the 6529 AI installer or in Windows Features, then \
     restart Windows.";

/// The PCI Express root complex: buses 0 to 3 hold the root ports and the
/// two disks. The default of 256 buses makes the guest's kernel probe them
/// all at boot, which took about 2 seconds under nested virtualization.
const ROOT_COMPLEX: &str = "rc0,end_bus=3";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenVmmConfig {
    /// `openvmm.exe`.
    pub openvmm: String,
    /// The uncompressed x86_64 kernel, `vmlinux`.
    pub kernel: String,
    pub sessions_dir: String,
    /// A short folder for the AF_UNIX sockets, whose paths Windows limits
    /// to [`MAX_SOCKET_PATH`] bytes.
    pub sockets_dir: String,
    /// The init inside the guest image.
    pub init: String,
    pub agent_port: u32,
    /// The host's vsock port the guest's proxy connections go to.
    pub egress_port: u32,
    pub boot_timeout_ms: u64,
    pub stop_grace_ms: u64,
}

impl Default for OpenVmmConfig {
    fn default() -> Self {
        OpenVmmConfig {
            openvmm: "openvmm.exe".into(),
            kernel: String::new(),
            sessions_dir: String::new(),
            sockets_dir: String::new(),
            init: "/sbin/ai6529-init".into(),
            agent_port: crate::agent::DEFAULT_PORT,
            egress_port: crate::net::PROXY_PORT.into(),
            boot_timeout_ms: 60_000,
            stop_grace_ms: 10_000,
        }
    }
}

/// Where a session's files live on the host. Paths are joined with '\',
/// since the backend runs on Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenVmmPaths {
    pub dir: String,
    pub workspace_image: String,
    /// The guest's serial console.
    pub log: String,
    /// What OpenVMM writes to its standard output and error.
    pub runner_log: String,
    pub sockets: String,
    pub vsock: String,
    pub egress: String,
}

fn join(dir: &str, name: &str) -> String {
    format!("{}\\{name}", dir.trim_end_matches(['\\', '/']))
}

impl OpenVmmConfig {
    pub fn paths(&self, id: &SessionId, net: &SessionNet) -> OpenVmmPaths {
        let dir = join(&self.sessions_dir, id.as_str());
        let sockets = join(&self.sockets_dir, &net.index.to_string());
        let vsock = join(&sockets, "v");
        OpenVmmPaths {
            workspace_image: join(&dir, "workspace.img"),
            log: join(&dir, "console.log"),
            runner_log: join(&dir, "openvmm.log"),
            egress: format!("{vsock}_{}", self.egress_port),
            dir,
            sockets,
            vsock,
        }
    }

    /// The kernel command line, after the `panic=-1 debug` OpenVMM puts
    /// first; the later `panic` and `quiet` win. The VM has no network
    /// device: the init gives the loopback device the proxy's address,
    /// formats the blank workspace and powers off at the end.
    ///
    /// `no_timer_check` skips the kernel's test of the timer's interrupt
    /// through the IO-APIC. Under nested virtualization that test sometimes
    /// failed ("MP-BIOS bug: 8254 timer not connected to IO-APIC"), the
    /// kernel then routed the timer another way, and OpenVMM's Windows
    /// Hypervisor Platform backend panicked on the interrupt's type, so the
    /// VM stopped while it booted. Linux sets the same flag itself when it
    /// finds Hyper-V; the guest's kernel has no Hyper-V support.
    pub fn boot_args(&self, spec: &SessionSpec, net: &SessionNet) -> String {
        format!(
            "console=ttyS0 quiet panic=1 no_timer_check ro root=/dev/vda rootfstype=ext4 init={init} ai6529.workspace=/dev/vdb \
             ai6529.pids={pids} ai6529.proxy={proxy} ai6529.agent_port={agent} ai6529.egress_port={egress} \
             ai6529.format={uid}:{gid} ai6529.halt=poweroff",
            init = self.init,
            pids = spec.limits.pids,
            // Only the address: the guest's source identifies it to the
            // proxy, so no password is put where every process reads it.
            proxy = net.proxy_url(None, None),
            agent = self.agent_port,
            egress = self.egress_port,
            uid = spec.process.uid,
            gid = spec.process.gid,
        )
    }

    /// OpenVMM's whole command line for one run of the session. Nothing in
    /// it gives the VM a network device, a shared folder or a device other
    /// than the two disks, the serial port and vsock.
    pub fn args(&self, spec: &SessionSpec, net: &SessionNet) -> Vec<String> {
        let p = self.paths(&spec.id, net);
        let mut a: Vec<String> = Vec::new();
        let mut push = |items: &[&str]| a.extend(items.iter().map(|s| s.to_string()));
        push(&["-k", &self.kernel, "-c", &self.boot_args(spec, net)]);
        push(&["-p", &crate::vz::whole_cores(spec.limits.cpu_millis).to_string()]);
        push(&["-m", &format!("{}MB", spec.limits.memory_mib())]);
        push(&["--pcie-root-complex", ROOT_COMPLEX, "--pcie-root-port", "rc0:p0", "--pcie-root-port", "rc0:p1"]);
        push(&["--virtio-blk", &format!("file:{},ro,pcie_port=p0", spec.image.path)]);
        push(&["--virtio-blk", &format!("file:{},pcie_port=p1", p.workspace_image)]);
        push(&["--virtio-vsock-path", &p.vsock, "--virtio-vsock-bus", "mmio"]);
        push(&["--com1", &format!("file={}", p.log)]);
        push(&["--guest-shutdown-action", "exit", "--guest-reset-action", "exit", "--guest-crash-action", "exit"]);
        a
    }
}

/// The VM backend on Windows.
pub struct OpenVmmBackend {
    config: OpenVmmConfig,
    #[cfg_attr(not(windows), allow(dead_code))]
    egress: Arc<dyn EgressSink>,
    #[cfg(windows)]
    sessions: std::sync::Mutex<std::collections::HashMap<SessionId, Arc<windows::Session>>>,
}

impl OpenVmmBackend {
    pub fn new(config: OpenVmmConfig, egress: Arc<dyn EgressSink>) -> OpenVmmBackend {
        OpenVmmBackend {
            config,
            egress,
            #[cfg(windows)]
            sessions: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    pub fn config(&self) -> &OpenVmmConfig {
        &self.config
    }
}

#[cfg(windows)]
mod windows {
    use std::path::Path;
    use std::process::Stdio;
    use std::sync::Arc;

    use tokio::process::{Child, ChildStdin, Command};

    use super::*;
    use crate::backend::{Backend, ExecOutput, ExecRequest, GuestStatus};
    use crate::error::HostError;
    use crate::uds;
    use crate::vm::{self, AgentLink, MainSlot};
    use crate::workspace::Checkpoint;
    use crate::BoxFuture;

    /// One run of OpenVMM. Dropping `stdin` tells it to stop the VM.
    pub struct Vm {
        child: Child,
        _stdin: ChildStdin,
    }

    pub struct Session {
        spec: SessionSpec,
        net: SessionNet,
        paths: OpenVmmPaths,
        link: AgentLink,
        vm: tokio::sync::Mutex<Option<Vm>>,
        main: Arc<MainSlot>,
        egress: std::sync::Mutex<Option<uds::Listener>>,
    }

    impl Session {
        fn end_egress(&self) {
            drop(self.egress.lock().unwrap_or_else(|e| e.into_inner()).take());
        }
    }

    /// Marks the workspace file sparse, so it takes disk only as the guest
    /// writes. Windows offers no call for it in Rust's standard library,
    /// so `fsutil`, which ships with Windows, sets the flag. Without it the
    /// file still works, and NTFS sets aside the whole size at once.
    async fn make_sparse(path: &str) {
        let fsutil = std::env::var_os("SystemRoot")
            .map(|r| Path::new(&r).join("System32").join("fsutil.exe"))
            .unwrap_or_else(|| "fsutil.exe".into());
        match Command::new(fsutil).args(["sparse", "setflag", path]).output().await {
            Ok(o) if o.status.success() => {}
            Ok(o) => log::warn!(
                "fsutil couldn't make {path} sparse ({}); it takes its whole size on disk",
                String::from_utf8_lossy(&o.stdout).trim()
            ),
            Err(e) => log::warn!("fsutil couldn't run ({e}); {path} takes its whole size on disk"),
        }
    }

    impl OpenVmmBackend {
        fn session(&self, id: &SessionId) -> Result<Arc<Session>, HostError> {
            let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.get(id).cloned().ok_or_else(|| HostError::UnknownSession(id.to_string()))
        }

        /// Starts OpenVMM and waits until the guest agent runs a command.
        /// Starts none of the session's own processes.
        async fn boot(&self, s: &Session) -> Result<Vm, HostError> {
            let _ = tokio::fs::remove_file(&s.paths.vsock).await;
            let runner_log = std::fs::OpenOptions::new().create(true).append(true).open(&s.paths.runner_log)?;
            let mut child = Command::new(&self.config.openvmm)
                .args(self.config.args(&s.spec, &s.net))
                .stdin(Stdio::piped())
                .stdout(runner_log.try_clone()?)
                .stderr(runner_log)
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| HostError::Io(std::io::Error::new(e.kind(), format!("{}: {e}", self.config.openvmm))))?;
            let Some(stdin) = child.stdin.take() else {
                let _ = child.kill().await;
                return Err(HostError::Protocol("OpenVMM's standard input is missing".into()));
            };
            let mut vm = Vm { child, _stdin: stdin };
            let timeout = self.config.boot_timeout_ms;
            let ready = async {
                vm::wait_for_agent(&s.link, &s.spec, &s.net, &mut vm.child, timeout, &s.paths.log).await?;
                vm::install_trust(&s.link, &s.spec).await
            };
            match ready.await {
                Ok(()) => Ok(vm),
                Err(e) => {
                    let _ = vm.child.kill().await;
                    let log = std::fs::read_to_string(&s.paths.runner_log).unwrap_or_default();
                    if log.contains(NO_HYPERVISOR) {
                        return Err(HostError::NotSupported(WHP_NOT_READY.into()));
                    }
                    Err(match e {
                        HostError::Io(io) => HostError::Io(std::io::Error::new(
                            io.kind(),
                            format!(
                                "{io}\nthe end of OpenVMM's log, {}:\n{}",
                                s.paths.runner_log,
                                vm::console_tail(&s.paths.runner_log)
                            ),
                        )),
                        other => other,
                    })
                }
            }
        }

        /// The session's folders, blank workspace and proxy socket.
        async fn make(
            &self,
            spec: &SessionSpec,
            net: &SessionNet,
            paths: &OpenVmmPaths,
        ) -> Result<uds::Listener, HostError> {
            for (what, file) in [
                ("OpenVMM", &self.config.openvmm),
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
                    "the socket {} is {longest} bytes long, over the {MAX_SOCKET_PATH} Windows takes; give the VM \
                     sockets a shorter folder",
                    paths.egress
                )));
            }
            // What a run of the service before left under this session's
            // name or slot is no session's now.
            self.unmake(paths);
            std::fs::create_dir_all(&paths.dir)?;
            std::fs::create_dir_all(&paths.sockets)?;
            std::fs::OpenOptions::new().create_new(true).write(true).open(&paths.workspace_image)?;
            make_sparse(&paths.workspace_image).await;
            std::fs::OpenOptions::new().write(true).open(&paths.workspace_image)?.set_len(spec.limits.disk_bytes)?;
            let (sink, net) = (self.egress.clone(), net.clone());
            let listener =
                uds::Listener::bind(Path::new(&paths.egress), move |stream| sink.connection(&net, Box::new(stream)))?;
            Ok(listener)
        }

        fn unmake(&self, paths: &OpenVmmPaths) {
            let _ = std::fs::remove_dir_all(&paths.sockets);
            let _ = std::fs::remove_dir_all(&paths.dir);
        }
    }

    impl Backend for OpenVmmBackend {
        fn name(&self) -> &'static str {
            "openvmm"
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
                let egress = match self.make(spec, net, &paths).await {
                    Ok(listener) => listener,
                    Err(e) => {
                        self.unmake(&paths);
                        return Err(e);
                    }
                };
                let session = Arc::new(Session {
                    spec: spec.clone(),
                    net: net.clone(),
                    link: AgentLink { socket: paths.vsock.clone(), port: self.config.agent_port },
                    paths,
                    vm: tokio::sync::Mutex::new(None),
                    main: Arc::new(MainSlot::default()),
                    egress: std::sync::Mutex::new(Some(egress)),
                });
                if let Some(tar) = restore_from {
                    // The VM formats the workspace and unpacks the tar on
                    // a boot of its own, then powers off.
                    let restored = async {
                        let mut vm = self.boot(&session).await?;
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
                s.main.end();
                let mut vm = self.boot(&s).await?;
                let hello = vm::hello(&s.link).await;
                let req = vm::agent_request(&s.spec, &s.net, &ExecRequest::new(s.spec.process.argv.clone()));
                if let Err(e) = s.main.start(&s.link, hello, req).await {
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
                // As in Firecracker: a VM that is off boots again, without
                // the session's process, so only the guest's kernel reads
                // the workspace.
                let mut vm = self.boot(&s).await?;
                let result = vm::write_checkpoint(&s.link, &s.spec, checkpoints).await;
                let halted = vm::halt(&s.link, &mut vm.child, self.config.stop_grace_ms).await;
                let cp = result?;
                halted?;
                Ok(cp)
            })
        }

        fn status<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<GuestStatus, HostError>> {
            Box::pin(async move {
                let s = self.session(id)?;
                let mut slot = s.vm.lock().await;
                Ok(match slot.as_mut() {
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
                let s = self.session(id)?;
                if let Some(mut vm) = s.vm.lock().await.take() {
                    let _ = vm.child.kill().await;
                    // Windows keeps a file open until the process holding
                    // it is gone, so wait before removing the workspace.
                    let _ = vm.child.wait().await;
                }
                s.main.end();
                s.end_egress();
                self.unmake(&s.paths);
                self.sessions.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
                Ok(())
            })
        }
    }
}

#[cfg(not(windows))]
mod stub {
    use std::path::Path;

    use super::*;
    use crate::backend::{Backend, ExecOutput, ExecRequest, GuestStatus};
    use crate::error::HostError;
    use crate::workspace::Checkpoint;
    use crate::BoxFuture;

    fn unsupported<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T, HostError>> {
        Box::pin(async {
            Err(HostError::NotSupported("OpenVMM sessions run on Windows only; not supported on this OS".into()))
        })
    }

    impl Backend for OpenVmmBackend {
        fn name(&self) -> &'static str {
            "openvmm"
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

    fn fixture() -> (OpenVmmConfig, SessionSpec, SessionNet) {
        let config = OpenVmmConfig {
            openvmm: r"C:\Program Files\6529 AI\bin\openvmm.exe".into(),
            kernel: r"C:\Program Files\6529 AI\guest\vmlinux".into(),
            sessions_dir: r"C:\Users\ai\AppData\Local\6529-ai\host\sessions".into(),
            sockets_dir: r"C:\Users\ai\AppData\Local\6529-ai\host\v".into(),
            ..OpenVmmConfig::default()
        };
        (config, crate::fixtures::spec(), SessionNet::for_index(SessionRange::DEFAULT, 3, DEFAULT_PROXY))
    }

    #[test]
    fn the_command_line_matches_the_fixture() {
        let (config, spec, net) = fixture();
        let got = serde_json::to_string_pretty(&config.args(&spec, &net)).unwrap() + "\n";
        crate::fixtures::check("work-session.openvmm.json", &got);
    }

    #[test]
    fn the_vm_gets_no_device_beyond_its_disks_serial_port_and_vsock() {
        let (config, spec, net) = fixture();
        let args = config.args(&spec, &net);
        let flags: Vec<&str> = args.iter().filter(|a| a.starts_with('-')).map(String::as_str).collect();
        let allowed = [
            "-k",
            "-c",
            "-p",
            "-m",
            "--pcie-root-complex",
            "--pcie-root-port",
            "--virtio-blk",
            "--virtio-vsock-path",
            "--virtio-vsock-bus",
            "--com1",
            "--guest-shutdown-action",
            "--guest-reset-action",
            "--guest-crash-action",
        ];
        for f in &flags {
            assert!(allowed.contains(f), "{f} is not one the backend may pass");
        }
        assert_eq!(flags.iter().filter(|f| **f == "--virtio-blk").count(), 2);
        let image = args.iter().find(|a| a.starts_with("file:") && a.contains(",ro,")).unwrap();
        assert!(image.contains(&spec.image.path), "{image}");
    }

    #[test]
    fn sockets_go_by_slot_and_the_proxys_takes_the_vsock_port() {
        let (config, spec, net) = fixture();
        let p = config.paths(&spec.id, &net);
        assert_eq!(p.vsock, r"C:\Users\ai\AppData\Local\6529-ai\host\v\3\v");
        assert_eq!(p.egress, r"C:\Users\ai\AppData\Local\6529-ai\host\v\3\v_3128");
        assert!(p.egress.len() <= MAX_SOCKET_PATH);
        assert_eq!(p.workspace_image, format!(r"{}\{}\workspace.img", config.sessions_dir, spec.id));
    }

    #[test]
    fn limits_become_whole_cores_and_megabytes() {
        let (config, mut spec, net) = fixture();
        spec.limits.cpu_millis = 2500;
        spec.limits.memory_bytes = 1536 << 20;
        let args = config.args(&spec, &net);
        let at = |flag: &str| args[args.iter().position(|a| a == flag).unwrap() + 1].clone();
        assert_eq!(at("-p"), "2");
        assert_eq!(at("-m"), "1536MB");
        let boot = at("-c");
        assert!(boot.contains(&format!("ai6529.pids={}", spec.limits.pids)), "{boot}");
        assert!(boot.contains("ai6529.halt=poweroff") && boot.contains("ai6529.egress_port=3128"), "{boot}");
        assert!(!boot.contains("pci=off"), "the disks are on PCI Express: {boot}");
    }

    #[test]
    fn the_kernel_skips_the_timer_check_that_crashed_openvmm() {
        let (config, spec, net) = fixture();
        let args = config.args(&spec, &net);
        let boot = &args[args.iter().position(|a| a == "-c").unwrap() + 1];
        assert!(boot.split(' ').any(|w| w == "no_timer_check"), "{boot}");
    }

    #[test]
    fn the_offer_states_isolation_5() {
        use crate::backend::Backend;
        let b = OpenVmmBackend::new(fixture().0, Arc::new(crate::backend::NoEgress));
        assert_eq!(crate::isolation(b.name()), 5);
        assert_eq!(crate::helper::image_kind(b.name()), "ext4");
    }

    #[cfg(not(windows))]
    #[tokio::test]
    async fn other_systems_get_a_clear_refusal() {
        use crate::backend::Backend;
        let (config, spec, net) = fixture();
        let b = OpenVmmBackend::new(config, Arc::new(crate::backend::NoEgress));
        let err = b.create(&spec, &net, None).await.unwrap_err();
        assert!(err.to_string().contains("not supported on this OS"), "{err}");
    }
}

/// The backend against the stand-in for OpenVMM, `examples/fake_openvmm.rs`,
/// which serves the real guest agent and runs its commands on this
/// computer. OpenVMM and a VM are tested on Windows with Windows Hypervisor
/// Platform on (docs/TESTING.md).
#[cfg(all(test, windows))]
mod windows_tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;
    use crate::backend::{Backend, ExecRequest, GuestStatus, NoEgress};
    use crate::error::HostError;
    use crate::helper::Duplex;
    use crate::net::{SessionRange, DEFAULT_PROXY};

    fn target() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        exe.parent().and_then(Path::parent).unwrap().to_path_buf()
    }

    fn fake_openvmm() -> PathBuf {
        let path = target().join("examples").join("fake_openvmm.exe");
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
        backend: OpenVmmBackend,
        sink: Arc<EchoSink>,
        root: PathBuf,
        image: String,
    }

    fn setup(tag: &str, kernel: &str) -> Setup {
        // In the build folder, with a short path for the sockets.
        let root = target().join(format!("ovt-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(kernel), "kernel").unwrap();
        std::fs::write(root.join("rootfs.ext4"), "image").unwrap();
        let sink = Arc::new(EchoSink::default());
        let config = OpenVmmConfig {
            openvmm: fake_openvmm().to_string_lossy().into_owned(),
            kernel: root.join(kernel).to_string_lossy().into_owned(),
            sessions_dir: root.join("sessions").to_string_lossy().into_owned(),
            sockets_dir: root.join("s").to_string_lossy().into_owned(),
            boot_timeout_ms: 10_000,
            stop_grace_ms: 2_000,
            ..OpenVmmConfig::default()
        };
        let image = root.join("rootfs.ext4").to_string_lossy().into_owned();
        Setup { backend: OpenVmmBackend::new(config, sink.clone()), sink, root, image }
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

    fn cmd(script: &str) -> ExecRequest {
        ExecRequest::new(["cmd", "/d", "/c", script])
    }

    fn text(out: &[u8]) -> String {
        String::from_utf8_lossy(out).replace("\r\n", "\n")
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_runs_checkpoints_restores_and_goes() {
        let s = setup("life", "vmlinux");
        let b = &s.backend;
        let a = spec("ov-a", &s.image);
        b.create(&a, &net(0), None).await.unwrap();
        let p = b.config().paths(&a.id, &net(0));
        let ws = std::fs::metadata(&p.workspace_image).unwrap();
        assert_eq!(ws.len(), 64 << 20, "the workspace is the disk limit's size");
        assert_eq!(b.status(&a.id).await.unwrap(), GuestStatus::Created);

        b.start(&a.id).await.unwrap();
        let console = std::fs::read_to_string(&p.log).unwrap();
        assert!(console.contains("ai6529.egress_port=3128"), "{console}");
        let out = b.exec(&a.id, &cmd("echo kept> note&& type note&& echo %HTTPS_PROXY%")).await.unwrap();
        assert_eq!(text(&out.stdout), "kept\nhttp://10.65.255.254:3128\n");
        let e = b.start(&a.id).await.unwrap_err();
        assert!(e.to_string().contains("already running"), "{e}");

        // A connection the guest opens to the proxy reaches the sink as
        // this session's.
        let mut c = crate::uds::connect(Path::new(&p.egress)).await.unwrap();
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
        let r = spec("ov-r", &s.image);
        b.create(&r, &net(1), Some(&first.path)).await.unwrap();
        b.start(&r.id).await.unwrap();
        let out = b.exec(&r.id, &cmd("type note")).await.unwrap();
        assert_eq!(text(&out.stdout), "kept\n");

        for id in [&a.id, &r.id] {
            b.destroy(id).await.unwrap();
        }
        assert!(!Path::new(&p.dir).exists() && !Path::new(&p.sockets).exists());
        assert!(matches!(b.exec(&a.id, &cmd("ver")).await, Err(HostError::UnknownSession(_))));
        let _ = std::fs::remove_dir_all(&s.root);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refusals_say_why_and_leave_nothing() {
        let s = setup("refuse", "vmlinux-refuse-me");
        let b = &s.backend;
        let a = spec("ov-x", &s.image);
        b.create(&a, &net(2), None).await.unwrap();
        let e = b.start(&a.id).await.unwrap_err().to_string();
        assert!(e.contains("stopped") && e.contains("WHvCreatePartition"), "{e}");
        b.destroy(&a.id).await.unwrap();

        // With Windows Hypervisor Platform off, the start says so plainly.
        let off = setup("nohv", "vmlinux-no-hypervisor");
        let n = spec("ov-n", &off.image);
        off.backend.create(&n, &net(6), None).await.unwrap();
        let e = off.backend.start(&n.id).await.unwrap_err();
        assert!(matches!(e, HostError::NotSupported(_)) && e.to_string().ends_with(WHP_NOT_READY), "{e}");
        off.backend.destroy(&n.id).await.unwrap();
        let _ = std::fs::remove_dir_all(&off.root);

        // A restore that can't boot leaves no session behind.
        let tar = s.root.join("cp.tar");
        std::fs::write(&tar, b"").unwrap();
        assert!(b.create(&spec("ov-y", &s.image), &net(3), Some(&tar)).await.is_err());
        assert!(!Path::new(&b.config().paths(&SessionId::new("ov-y").unwrap(), &net(3)).dir).exists());

        let missing = spec("ov-z", r"C:\nowhere\rootfs.ext4");
        let e = b.create(&missing, &net(4), None).await.unwrap_err();
        assert!(matches!(e, HostError::NotSupported(_)) && e.to_string().contains(r"C:\nowhere\rootfs.ext4"), "{e}");

        // An ID that differs from a running session's only in case names
        // the same folder on NTFS, so it is refused, and the running
        // session's files stay.
        let c = spec("ov-case", &s.image);
        b.create(&c, &net(7), None).await.unwrap();
        let e = b.create(&spec("OV-Case", &s.image), &net(8), None).await.unwrap_err();
        assert!(e.to_string().contains("differs from it only in case"), "{e}");
        assert!(Path::new(&b.config().paths(&c.id, &net(7)).workspace_image).is_file());
        b.destroy(&c.id).await.unwrap();

        let long = OpenVmmBackend::new(
            OpenVmmConfig { sockets_dir: format!(r"C:\{}", "x".repeat(100)), ..b.config().clone() },
            Arc::new(NoEgress),
        );
        let e = long.create(&spec("ov-l", &s.image), &net(5), None).await.unwrap_err();
        assert!(e.to_string().contains("over the 107 Windows takes"), "{e}");
        let _ = std::fs::remove_dir_all(&s.root);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_socket_listener_hands_over_and_stops() {
        let root = target().join(format!("ovt-uds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("s");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let listener = crate::uds::Listener::bind(&path, move |mut s| {
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4];
                s.read_exact(&mut buf).await.unwrap();
                s.write_all(b"pong").await.unwrap();
                tx.send(buf).unwrap();
            });
        })
        .unwrap();
        let mut c = crate::uds::connect(&path).await.unwrap();
        c.write_all(b"ping").await.unwrap();
        let mut back = [0u8; 4];
        c.read_exact(&mut back).await.unwrap();
        assert_eq!(&back, b"pong");
        assert_eq!(&rx.recv().await.unwrap(), b"ping");
        drop(listener);
        assert!(!path.exists(), "the socket file goes with the listener");
        let e = crate::uds::connect(&path).await.unwrap_err();
        assert!(e.to_string().contains("ovt-uds"), "the error names the socket: {e}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
