//! What the VM backends share: a session's guest agent reached over a
//! Unix socket that stands for the guest's vsock, the session's main
//! process as the host sees it, and the agent's commands, checkpoints,
//! restores and power-off. Firecracker ([`crate::firecracker`]) exposes the
//! vsock itself; on a Mac the VM runner does ([`crate::vz`]), and on
//! Windows OpenVMM ([`crate::openvmm`]). Each takes `CONNECT <port>\n` and
//! answers `OK <n>\n` (see [`crate::agent`]).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tokio::process::Child;
use tokio::task::JoinHandle;

use crate::agent::{self, AgentHello, AgentOp, AgentRequest, MainState};
use crate::backend::{guest_env, ExecOutput, ExecRequest};
use crate::error::HostError;
use crate::net::SessionNet;
use crate::runner::{cut_note, MAX_OUTPUT};
use crate::spec::SessionSpec;
use crate::workspace::{self, hex, Checkpoint};
use crate::BoxFuture;

/// A VM's process on this computer, as the backends that share this
/// module see it: a child process, or with Firecracker's jailer one in a
/// PID namespace of its own that the jailer started and left.
pub(crate) trait VmProcess: Send {
    /// How it ended, once it has.
    fn ended(&mut self) -> std::io::Result<Option<String>>;
    fn kill(&mut self) -> BoxFuture<'_, std::io::Result<()>>;
    /// Returns once it has ended.
    fn wait_end(&mut self) -> BoxFuture<'_, ()>;
}

impl VmProcess for Child {
    fn ended(&mut self) -> std::io::Result<Option<String>> {
        Ok(self.try_wait()?.map(|s| s.to_string()))
    }

    fn kill(&mut self) -> BoxFuture<'_, std::io::Result<()>> {
        Box::pin(Child::kill(self))
    }

    fn wait_end(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let _ = self.wait().await;
        })
    }
}

/// Where the host reaches a session's guest agent.
#[derive(Clone, Debug)]
pub(crate) struct AgentLink {
    /// The Unix socket that stands for the guest's vsock.
    pub socket: String,
    pub port: u32,
}

/// One connection to the guest agent.
#[cfg(unix)]
pub(crate) type AgentStream = tokio::net::UnixStream;
/// One connection to the guest agent: an AF_UNIX socket, which tokio
/// drives as it does a TCP one (see [`crate::uds`]).
#[cfg(windows)]
pub(crate) type AgentStream = tokio::net::TcpStream;

impl AgentLink {
    pub async fn connect(&self) -> Result<AgentStream, HostError> {
        #[cfg(unix)]
        let mut stream = tokio::net::UnixStream::connect(&self.socket).await?;
        #[cfg(windows)]
        let mut stream = crate::uds::connect(Path::new(&self.socket)).await?;
        agent::vsock_connect(&mut stream, self.port).await?;
        Ok(stream)
    }
}

/// A command of the session's, with the session's environment, user and
/// working folder. A session under TLS recording also gets the variables
/// that point tools at the proxy's authority, which only a backend that
/// installs it is given (see [`install_trust`]).
pub(crate) fn agent_request(spec: &SessionSpec, net: &SessionNet, req: &ExecRequest) -> AgentRequest {
    let mut env = guest_env(spec, net);
    for (k, v) in crate::gvisor::trust_env(spec) {
        if !spec.process.env.contains_key(&k) {
            env.insert(k, v);
        }
    }
    env.extend(req.env.clone());
    AgentRequest {
        argv: req.argv.clone(),
        env,
        cwd: req.cwd.clone().unwrap_or_else(|| spec.process.cwd.clone()),
        uid: spec.process.uid,
        gid: spec.process.gid,
        detach: false,
        main: false,
        op: None,
    }
}

/// What the agent in a booted VM can do. An agent that doesn't answer
/// hello, as one built before sleeping sessions, can do neither.
pub(crate) async fn hello(link: &AgentLink) -> AgentHello {
    let ask = async {
        let stream = link.connect().await?;
        let mut out = Vec::new();
        let r = agent::run_limited(stream, &AgentRequest::op(AgentOp::Hello), &b""[..], &mut out, 4096, 4096).await?;
        Ok::<_, HostError>((r.code, out))
    };
    match tokio::time::timeout(Duration::from_secs(5), ask).await {
        Ok(Ok((Some(0), out))) => serde_json::from_slice(&out).unwrap_or_default(),
        _ => AgentHello::default(),
    }
}

/// Runs one of the agent's own operations and returns its stdout, or the
/// error with what the agent said.
pub(crate) async fn agent_op(
    link: &AgentLink,
    op: AgentOp,
    stdin: &[u8],
    timeout: Duration,
    what: &str,
) -> Result<Vec<u8>, HostError> {
    let run = async {
        let stream = link.connect().await?;
        let mut out = Vec::new();
        let r = agent::run_limited(stream, &AgentRequest::op(op), stdin, &mut out, 1 << 16, 1 << 16).await?;
        Ok::<_, HostError>((r, out))
    };
    let (r, out) = tokio::time::timeout(timeout, run).await.map_err(|_| {
        HostError::Timeout(format!("{what}: the guest agent didn't answer in {} s", timeout.as_secs()))
    })??;
    if r.code == Some(0) {
        Ok(out)
    } else {
        Err(HostError::Command {
            command: what.to_string(),
            code: r.code,
            stderr: String::from_utf8_lossy(&r.stderr).into_owned(),
        })
    }
}

/// The session's main process, as the host sees it through the agent.
#[derive(Default)]
pub(crate) struct Main {
    /// Counts starts, so the task of an earlier run can't mark this one
    /// as ended.
    run: u64,
    /// Set when the main process ended, with its exit code when the
    /// agent sent one.
    exit: Option<Option<i32>>,
    task: Option<JoinHandle<()>>,
    /// The agent runs it detached and keeps its exit, so the host asks for
    /// it with [`AgentOp::Main`] in place of watching a connection.
    detached: bool,
}

pub(crate) struct MainSlot(Mutex<Main>);

impl Default for MainSlot {
    fn default() -> Self {
        MainSlot(Mutex::new(Main::default()))
    }
}

impl MainSlot {
    fn lock(&self) -> MutexGuard<'_, Main> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Stops watching the main process of the run before.
    pub fn end(&self) {
        let mut m = self.lock();
        if let Some(task) = m.task.take() {
            task.abort();
        }
        m.detached = false;
    }

    /// Whether the agent keeps the main process's exit: only then can the
    /// VM's connections reset, as at a snapshot, without ending it.
    pub fn detached(&self) -> bool {
        self.lock().detached
    }

    /// The main process's exit once it ended. A detached one is asked of
    /// the agent, which can't answer while the VM is paused or off; the
    /// last answer stands then.
    pub async fn exit(&self, link: &AgentLink) -> Option<Option<i32>> {
        if !self.detached() {
            return self.lock().exit;
        }
        let asked = agent_op(link, AgentOp::Main, b"", Duration::from_secs(5), "asking for the main process").await;
        if let Some(state) = asked.ok().and_then(|out| serde_json::from_slice::<MainState>(&out).ok()) {
            if state.ended {
                self.lock().exit = Some(state.code);
            }
        }
        self.lock().exit
    }

    /// The exit known without asking the agent.
    pub fn known_exit(&self) -> Option<Option<i32>> {
        self.lock().exit
    }

    /// Follows a detached main process this slot didn't start: one in a
    /// guest woken from a sleep that an earlier run of the service began.
    /// The agent, whose memory the sleep kept, still knows it.
    #[cfg(unix)]
    pub fn take_up_detached(&self) {
        let mut m = self.lock();
        if let Some(task) = m.task.take() {
            task.abort();
        }
        m.detached = true;
    }

    /// Starts the session's main process: detached when the agent keeps
    /// its exit, and otherwise on its own connection, whose exit frame is
    /// the session's exit, as `runsc wait` is for gVisor. A connection
    /// that drops ends the process, so only a detached one survives a
    /// sleep.
    pub async fn start(
        self: &std::sync::Arc<Self>,
        link: &AgentLink,
        hello: AgentHello,
        mut req: AgentRequest,
    ) -> Result<(), HostError> {
        let stream = link.connect().await?;
        let run = {
            let mut m = self.lock();
            m.run += 1;
            m.exit = None;
            m.detached = hello.main;
            m.run
        };
        if hello.main {
            req.main = true;
            req.detach = true;
            let r = agent::run(stream, &req, &b""[..], &mut tokio::io::sink(), 1 << 16).await?;
            if r.code.is_some() {
                // A detached start answers with no code; one means it
                // didn't start, as a program that isn't there. The session
                // runs on, as it does when its main process ends, and its
                // status says so with the code.
                log::warn!(
                    "the main process, {}, didn't start ({:?}): {}",
                    req.argv.join(" "),
                    r.code,
                    String::from_utf8_lossy(&r.stderr).trim()
                );
                let mut m = self.lock();
                m.exit = Some(r.code);
                m.detached = false;
            }
            return Ok(());
        }
        let slot = self.clone();
        let task = tokio::spawn(async move {
            let code = match agent::run(stream, &req, &b""[..], &mut tokio::io::sink(), 0).await {
                Ok(r) => r.code,
                Err(_) => None,
            };
            let mut m = slot.lock();
            if m.run == run {
                m.exit = Some(code);
            }
        });
        self.lock().task = Some(task);
        Ok(())
    }
}

/// How long the guest has to freeze the session's processes, flush the
/// workspace and drop its page cache before a sleep.
#[cfg(unix)]
pub(crate) const SLEEP_READY: Duration = Duration::from_secs(60);

/// Asks the agent to ready the guest for a snapshot. On an error the
/// processes may be frozen, so the caller thaws them with [`woke`] before
/// it gives up.
#[cfg(unix)]
pub(crate) async fn ready_for_sleep(link: &AgentLink, spec: &SessionSpec) -> Result<(), HostError> {
    agent_op(link, AgentOp::Sleep, b"", SLEEP_READY, &format!("readying the VM of {} for sleep", spec.id))
        .await
        .map(|_| ())
}

/// 64 bytes from this computer's own random number generator, which a
/// woken guest adds to its pool. Only Linux and macOS hosts put VMs to
/// sleep, and both have `/dev/urandom`.
#[cfg(unix)]
pub(crate) fn host_randomness() -> Result<Vec<u8>, HostError> {
    let mut seed = vec![0u8; 64];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut seed)?;
    Ok(seed)
}

/// Tells a guest that was frozen for a sleep, or just woke from one, the
/// time, gives it fresh randomness and lets its processes run. The guest's
/// vsock comes back a moment after a load, so the first connections may
/// fail; it tries for `wait`. Returns what the agent said didn't take.
#[cfg(unix)]
pub(crate) async fn woke(link: &AgentLink, spec: &SessionSpec, wait: Duration) -> Result<String, HostError> {
    let seed = host_randomness()?;
    let deadline = Instant::now() + wait;
    loop {
        let unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let stream = match tokio::time::timeout(Duration::from_secs(2), link.connect()).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(e)) if Instant::now() > deadline => return Err(e),
            Err(_) if Instant::now() > deadline => {
                return Err(HostError::Timeout(format!("the guest agent of {} never answered after its wake", spec.id)))
            }
            _ => {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let op = AgentRequest::op(AgentOp::Woke { unix_ms });
        let r = tokio::time::timeout(
            Duration::from_secs(10),
            agent::run(stream, &op, &seed[..], &mut tokio::io::sink(), 1 << 16),
        )
        .await
        .map_err(|_| HostError::Timeout(format!("waking the processes of {}", spec.id)))??;
        let said = String::from_utf8_lossy(&r.stderr).trim().to_string();
        return if r.code == Some(0) {
            Ok(said)
        } else {
            Err(HostError::Command {
                command: format!("waking the processes of {}", spec.id),
                code: r.code,
                stderr: said,
            })
        };
    }
}

/// Makes a guest restored from a template the session's (see
/// [`AgentOp::Adopt`]): the host's clock and 64 bytes of its randomness,
/// the session's ID as the host name, its process limit, its workspace on
/// `/dev/vdb`, and with a tap device its address on the link. The guest's
/// vsock comes back a moment after a load, so the first connections may
/// fail; it tries for `wait`. Returns what the agent said didn't take.
#[cfg(target_os = "linux")]
pub(crate) async fn adopt(
    link: &AgentLink,
    spec: &SessionSpec,
    net: &SessionNet,
    with_tap: bool,
    wait: Duration,
) -> Result<String, HostError> {
    let adoption = agent::Adoption {
        unix_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        seed: workspace::hex(&host_randomness()?),
        hostname: spec.id.to_string(),
        workspace: "/dev/vdb".into(),
        pids: spec.limits.pids,
        network: with_tap.then_some(agent::GuestAddress { address: net.guest_ip, prefix: 30, gateway: net.host_ip }),
    };
    let body = serde_json::to_vec(&adoption).map_err(|e| HostError::Protocol(e.to_string()))?;
    let what = format!("adopting the restored guest for {}", spec.id);
    let stream = connect_until(link, wait, &what).await?;
    let op = AgentRequest::op(AgentOp::Adopt);
    let r = tokio::time::timeout(
        Duration::from_secs(10),
        agent::run(stream, &op, &body[..], &mut tokio::io::sink(), 1 << 16),
    )
    .await
    .map_err(|_| HostError::Timeout(what.clone()))??;
    let said = String::from_utf8_lossy(&r.stderr).trim().to_string();
    if r.code == Some(0) {
        Ok(said)
    } else {
        Err(HostError::Command { command: what, code: r.code, stderr: said })
    }
}

/// A connection to the agent, tried until `wait` runs out.
#[cfg(target_os = "linux")]
async fn connect_until(link: &AgentLink, wait: Duration, what: &str) -> Result<AgentStream, HostError> {
    let deadline = Instant::now() + wait;
    loop {
        match tokio::time::timeout(Duration::from_secs(2), link.connect()).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(e)) if Instant::now() > deadline => return Err(e),
            Err(_) if Instant::now() > deadline => {
                return Err(HostError::Timeout(format!("{what}: the guest agent never answered")))
            }
            _ => tokio::time::sleep(Duration::from_millis(5)).await,
        }
    }
}

/// Waits until a template's agent answers hello, which a guest that
/// booted with `ai6529.template=1` does with no workspace and no session
/// cgroup, and returns its answer.
#[cfg(target_os = "linux")]
pub(crate) async fn wait_for_hello<P: VmProcess>(
    link: &AgentLink,
    child: &mut P,
    timeout_ms: u64,
    log: &str,
) -> Result<AgentHello, HostError> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        let ask = async {
            let stream = link.connect().await?;
            let mut out = Vec::new();
            let r =
                agent::run_limited(stream, &AgentRequest::op(AgentOp::Hello), &b""[..], &mut out, 4096, 4096).await?;
            Ok::<_, HostError>((r.code, out))
        };
        match tokio::time::timeout(Duration::from_secs(5), ask).await {
            Ok(Ok((Some(0), out))) => return Ok(serde_json::from_slice(&out).unwrap_or_default()),
            // An agent from before hello: it can't be a template.
            Ok(Ok(_)) => return Ok(AgentHello::default()),
            _ => {}
        }
        if let Some(status) = child.ended()? {
            return Err(stopped(log, format!("the template's VM stopped ({status}) while it booted")));
        }
        if Instant::now() > deadline {
            return Err(HostError::Timeout(format!(
                "the template's agent never answered in {timeout_ms} ms; its console log is {log}"
            )));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The last lines of a VM's console log, read from its last 8 KiB.
pub(crate) fn console_tail(path: &str) -> String {
    let read = || -> std::io::Result<String> {
        let mut f = std::fs::File::open(path)?;
        let len = f.metadata()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(8192)))?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf)?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    };
    let text = read().unwrap_or_default();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(12)..].join("\n")
}

/// An error that carries the end of the VM's console log.
pub(crate) fn stopped(log: &str, what: String) -> HostError {
    HostError::Io(std::io::Error::other(format!("{what}; the end of its console log, {log}:\n{}", console_tail(log))))
}

/// Waits until the agent runs `true` as the session's user, which also
/// proves the init joined the session's cgroup and mounted the workspace.
pub(crate) async fn wait_for_agent<P: VmProcess>(
    link: &AgentLink,
    spec: &SessionSpec,
    net: &SessionNet,
    child: &mut P,
    timeout_ms: u64,
    log: &str,
) -> Result<(), HostError> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let probe = agent_request(spec, net, &ExecRequest::new(["true"]));
    loop {
        let attempt = async {
            let stream = link.connect().await?;
            agent::run(stream, &probe, &b""[..], &mut tokio::io::sink(), 4096).await
        };
        match tokio::time::timeout(Duration::from_secs(5), attempt).await {
            Ok(Ok(r)) if r.code == Some(0) => return Ok(()),
            // The agent answers, but can't run a command: waiting won't
            // change that.
            Ok(Ok(r)) => {
                return Err(HostError::Command {
                    command: format!("true, as user {}, in the VM of {}", probe.uid, spec.id),
                    code: r.code,
                    stderr: String::from_utf8_lossy(&r.stderr).into_owned(),
                })
            }
            _ => {}
        }
        if let Some(status) = child.ended()? {
            return Err(stopped(log, format!("the VM of {} stopped ({status}) while it booted", spec.id)));
        }
        if Instant::now() > deadline {
            return Err(HostError::Timeout(format!(
                "the guest agent of {} never answered in {timeout_ms} ms; its console log is {log}",
                spec.id
            )));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Asks the guest to power off, and kills the VM's process if it is still
/// there after the grace period.
pub(crate) async fn halt<P: VmProcess>(link: &AgentLink, child: &mut P, grace_ms: u64) -> Result<(), HostError> {
    if child.ended()?.is_some() {
        return Ok(());
    }
    // Half the grace period for the processes to end, the rest for the
    // guest to unmount the workspace and end the VM.
    let req = AgentRequest::op(AgentOp::Poweroff { grace_ms: grace_ms / 2 });
    let ask = async {
        let stream = link.connect().await?;
        agent::run(stream, &req, &b""[..], &mut tokio::io::sink(), 0).await
    };
    let _ = tokio::time::timeout(Duration::from_secs(5), ask).await;
    if tokio::time::timeout(Duration::from_millis(grace_ms), child.wait_end()).await.is_err() {
        child.kill().await?;
    }
    Ok(())
}

/// Runs one command through the agent. Dropping the connection on a time
/// limit makes the agent kill the command's process group.
pub(crate) async fn exec(
    link: &AgentLink,
    spec: &SessionSpec,
    net: &SessionNet,
    req: &ExecRequest,
) -> Result<ExecOutput, HostError> {
    let run = async {
        let stream = link.connect().await?;
        let mut stdout = Vec::new();
        let request = agent_request(spec, net, req);
        let limit = MAX_OUTPUT as u64;
        let r = agent::run_limited(stream, &request, &req.stdin[..], &mut stdout, limit, MAX_OUTPUT).await?;
        let mut stderr = r.stderr;
        if r.stdout_cut {
            stderr.extend_from_slice(cut_note("standard output").as_bytes());
        }
        Ok::<_, HostError>(ExecOutput { code: r.code, stdout, stderr })
    };
    match req.timeout {
        Some(t) => tokio::time::timeout(t, run).await.map_err(|_| HostError::Timeout(req.argv.join(" ")))?,
        None => run.await,
    }
}

/// The agent writes the tar inside the guest, so the host reads only a tar
/// stream, never the file system the session wrote.
pub(crate) async fn write_checkpoint(
    link: &AgentLink,
    spec: &SessionSpec,
    checkpoints: &Path,
) -> Result<Checkpoint, HostError> {
    tokio::fs::create_dir_all(checkpoints).await?;
    let tmp = checkpoints.join(format!(".tmp-{}-{}.tar", spec.id, std::process::id()));
    let written = async {
        let stream = link.connect().await?;
        let mut file = tokio::fs::File::create(&tmp).await?;
        let limit = workspace::max_checkpoint_bytes(spec.limits.disk_bytes);
        let op = AgentRequest::op(AgentOp::Checkpoint);
        let r = agent::run_limited(stream, &op, &b""[..], &mut file, limit, 1 << 16).await?;
        if r.stdout_cut {
            return Err(HostError::Protocol(format!(
                "the checkpoint from the VM of {} passed {limit} bytes, more than a tar of its {}-byte \
                 workspace can hold; nothing was kept",
                spec.id, spec.limits.disk_bytes
            )));
        }
        file.sync_all().await?;
        if r.code != Some(0) {
            return Err(HostError::Command {
                command: format!("the checkpoint of /workspace in the VM of {}", spec.id),
                code: r.code,
                stderr: String::from_utf8_lossy(&r.stderr).into_owned(),
            });
        }
        Ok(())
    };
    if let Err(e) = written.await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    let hashed = tmp.clone();
    let (sha256, bytes) = tokio::task::spawn_blocking(move || -> std::io::Result<(String, u64)> {
        let mut f = std::fs::File::open(&hashed)?;
        let mut h = Sha256::new();
        let n = std::io::copy(&mut f, &mut h)?;
        Ok((hex(&h.finalize()), n))
    })
    .await
    .map_err(|e| HostError::Io(std::io::Error::other(e)))??;
    let path: PathBuf = checkpoints.join(format!("{sha256}.tar"));
    if path.exists() {
        tokio::fs::remove_file(&tmp).await?;
    } else {
        tokio::fs::rename(&tmp, &path).await?;
    }
    Ok(Checkpoint { sha256, bytes, path })
}

/// Sends a checkpoint's tar to the agent, which unpacks it into the
/// workspace in the guest.
pub(crate) async fn restore(link: &AgentLink, spec: &SessionSpec, tar: &Path) -> Result<(), HostError> {
    let file = tokio::fs::File::open(tar).await?;
    let stream = link.connect().await?;
    let r = agent::run(stream, &AgentRequest::op(AgentOp::Restore), file, &mut tokio::io::sink(), 1 << 16).await?;
    if r.code == Some(0) {
        Ok(())
    } else {
        Err(HostError::Command {
            command: format!("the restore of {} into /workspace in the VM of {}", tar.display(), spec.id),
            code: r.code,
            stderr: String::from_utf8_lossy(&r.stderr).into_owned(),
        })
    }
}

/// Writes the proxy's authority for a session under TLS recording into the
/// guest, as root, where a gVisor session finds it read-only: the
/// authority and the bundle in `/etc/6529-ai`, and the bundle over each
/// system bundle the image has. The guest's root is an overlay in memory,
/// so this runs at each boot. A session that runs as root in its guest can
/// change the files; one that runs as its own user can't.
pub(crate) async fn install_trust(link: &AgentLink, spec: &SessionSpec) -> Result<(), HostError> {
    let Some(trust) = &spec.trust else { return Ok(()) };
    let system = crate::gvisor::SYSTEM_BUNDLES.join(" ");
    let steps = [
        (format!("mkdir -p {d} && chmod 755 {d} && cat > {f}", d = crate::gvisor::TRUST_DIR, f = crate::gvisor::TRUST_CA), &trust.ca_pem),
        (
            format!(
                "cat > {b} && chmod 644 {b} {c} && for f in {system}; do if [ -f \"$f\" ]; then cp {b} \"$f\"; fi; done",
                b = crate::gvisor::TRUST_BUNDLE,
                c = crate::gvisor::TRUST_CA
            ),
            &trust.bundle_pem,
        ),
    ];
    for (script, input) in steps {
        let req = AgentRequest {
            argv: vec!["sh".into(), "-c".into(), script.clone()],
            env: [("PATH".to_string(), "/usr/sbin:/usr/bin:/sbin:/bin".to_string())].into_iter().collect(),
            cwd: "/".into(),
            uid: 0,
            gid: 0,
            detach: false,
            main: false,
            op: None,
        };
        let stream = link.connect().await?;
        let r = agent::run(stream, &req, input.as_bytes(), &mut tokio::io::sink(), 1 << 16).await?;
        if r.code != Some(0) {
            return Err(HostError::Command {
                command: format!("installing the proxy's authority in the VM of {}", spec.id),
                code: r.code,
                stderr: String::from_utf8_lossy(&r.stderr).into_owned(),
            });
        }
    }
    Ok(())
}
