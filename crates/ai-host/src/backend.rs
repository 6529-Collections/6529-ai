//! The `Backend` trait both sandboxes implement, and what they share.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::HostError;
use crate::net::SessionNet;
use crate::spec::{SessionId, SessionSpec};
use crate::workspace::Checkpoint;
use crate::BoxFuture;

/// Refuses a new session `id` when one of the sessions `known` has its ID,
/// or one that differs from it only in case: on the volumes Macs and
/// Windows use by default the two would share a folder, and setting up the
/// new session would clear the other's.
pub fn refuse_taken<'a>(id: &SessionId, known: impl IntoIterator<Item = &'a SessionId>) -> Result<(), HostError> {
    match known.into_iter().find(|k| k.same_folder(id)) {
        None => Ok(()),
        Some(k) if k == id => Err(HostError::Invalid(format!("a session {id} already runs"))),
        Some(k) => Err(HostError::Invalid(format!(
            "session {k} runs here, and {id} differs from it only in case; the two would share a folder"
        ))),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExecRequest {
    pub argv: Vec<String>,
    /// Added to the session's own environment.
    pub env: BTreeMap<String, String>,
    /// The session's working folder when `None`.
    pub cwd: Option<String>,
    pub stdin: Vec<u8>,
    pub timeout: Option<Duration>,
}

impl ExecRequest {
    pub fn new<I, S>(argv: I) -> ExecRequest
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        ExecRequest { argv: argv.into_iter().map(Into::into).collect(), ..ExecRequest::default() }
    }
}

pub use crate::runner::CommandOutput as ExecOutput;

/// What the backend sees of the session's main process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GuestStatus {
    Created,
    Running,
    Paused,
    /// The main process ended, with its exit code when the backend knows it.
    Exited(Option<i32>),
    /// The session sleeps: its memory and state are in files, and no
    /// process of its runs.
    Asleep,
}

/// What one sleep wrote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SleepInfo {
    /// The sleep's generation: 1 for the session's first sleep. Each
    /// generation wakes once.
    pub generation: u32,
    /// Unix milliseconds of the moment the VM stopped.
    pub slept_ms: u64,
    /// Bytes of this computer's disk the session holds while it sleeps:
    /// its memory, its VM state and its workspace, without the holes left
    /// where they hold zeros.
    pub disk_bytes: u64,
    /// The guest's memory, as large as the VM was given.
    pub memory_bytes: u64,
    /// Of that, the bytes the memory file still holds once its zeros are
    /// holes.
    pub memory_kept_bytes: u64,
    /// From the guest's freeze to the last file written.
    pub took_ms: u64,
}

/// What one wake did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct WakeInfo {
    pub generation: u32,
    /// From the call to the moment the session's processes ran again.
    pub took_ms: u64,
    /// What the guest said didn't take, such as a reseed its image has no
    /// tool for. Empty when everything did.
    #[serde(default)]
    pub notes: String,
}

/// A session asleep in a backend's folder, as the backend recorded it at
/// the sleep. The backend keeps it beside the files, so a run of the
/// service, or of the sandbox helper, after the one that put it to sleep
/// finds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleepRecord {
    /// 1 for this layout.
    pub format: u32,
    pub backend: String,
    /// What the session runs, without proxy credentials or an authority.
    pub spec: SessionSpec,
    /// The addresses its guest holds in memory, which it keeps.
    pub net: SessionNet,
    pub info: SleepInfo,
    /// Set when a wake of this generation began to run the guest. A
    /// generation then never wakes again, since the guest has written to
    /// its workspace since its memory was saved.
    #[serde(default)]
    pub woken_ms: Option<u64>,
    /// How the VM's saved state names its files: 0, as 0.1.0-rc.7 wrote
    /// it and every backend but Firecracker does, by their full paths; 1
    /// for a Firecracker VM that names them relative to its folder
    /// ([`crate::firecracker::RELATIVE_LAYOUT`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub layout: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// A sandbox that runs sessions. Linux only: on other systems both
/// backends answer every call with `NotSupported`.
pub trait Backend: Send + Sync {
    fn name(&self) -> &'static str;

    /// Whether the backend can run sessions here. `Err` says why not, for
    /// the Provider page; `Ok` carries what a person should know about how
    /// it runs them, such as Firecracker without its jailer.
    fn readiness(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    /// Why it runs no session for another computer, though it runs this
    /// computer's own: Firecracker without its jailer, unless the config
    /// allows that itself.
    fn network_refusal(&self) -> Option<String> {
        None
    }

    /// Prepares everything up to the first start: folders, the workspace
    /// image (from a checkpoint if given), the network and the sandbox's
    /// configuration. Starts nothing.
    fn create<'a>(
        &'a self,
        spec: &'a SessionSpec,
        net: &'a SessionNet,
        restore_from: Option<&'a Path>,
    ) -> BoxFuture<'a, Result<(), HostError>>;

    /// Starts the main process, the first time or after a stop.
    fn start<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>>;

    fn exec<'a>(&'a self, id: &'a SessionId, req: &'a ExecRequest) -> BoxFuture<'a, Result<ExecOutput, HostError>>;

    /// Writes a tar of the workspace into `checkpoints`, named by its hash.
    fn checkpoint<'a>(
        &'a self,
        id: &'a SessionId,
        checkpoints: &'a Path,
    ) -> BoxFuture<'a, Result<Checkpoint, HostError>>;

    fn status<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<GuestStatus, HostError>>;

    /// Stops the main process and everything else in the sandbox, asking
    /// first and killing after a grace period. The workspace stays.
    fn stop<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>>;

    /// Removes the sandbox, its network and its workspace. Checkpoints
    /// stay. Safe to call on a session that was only partly created, and
    /// on one asleep, whose files go too.
    fn destroy<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>>;

    /// Puts a running session to sleep: its guest's memory and VM state go
    /// to files beside its workspace, and its VM process ends, so it holds
    /// no CPU or RAM. Its network device goes too; its addresses wait for
    /// the wake. A sleep that fails leaves the session running when the
    /// backend can. Backends that can't sleep answer `NotSupported`.
    fn sleep<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<SleepInfo, HostError>> {
        Box::pin(async move {
            Err(HostError::NotSupported(format!("the {} backend can't put session {id} to sleep", self.name())))
        })
    }

    /// Runs generation `generation` of a sleeping session again from its
    /// files, with its processes where they stopped. A generation wakes
    /// once: the backend marks it woken before the guest runs, and refuses
    /// it from then on. A wake that fails before the guest ran leaves the
    /// session asleep. It finds a session that a run before put to sleep
    /// from its files.
    fn wake<'a>(&'a self, id: &'a SessionId, generation: u32) -> BoxFuture<'a, Result<WakeInfo, HostError>> {
        let _ = generation;
        Box::pin(
            async move { Err(HostError::NotSupported(format!("the {} backend can't wake session {id}", self.name()))) },
        )
    }

    /// The sessions asleep in this backend's folder, those of runs before
    /// included. Each becomes known to the backend, so `wake`, `status`
    /// and `destroy` reach it.
    fn asleep(&self) -> BoxFuture<'_, Result<Vec<SleepRecord>, HostError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// The CPU time, in microseconds, that the session's sandbox has used
    /// since it last started or woke, as the host counts it, so the
    /// session can't fake it. `None` where the backend can't tell.
    fn cpu_usage_us(&self, id: &SessionId) -> Option<u64> {
        let _ = id;
        None
    }

    /// Copies one host file into the guest, through `exec` so the file gets
    /// the session's owner. The whole file passes through memory;
    /// checkpoints are the way to move a lot of data.
    fn copy_in<'a>(
        &'a self,
        id: &'a SessionId,
        host: &'a Path,
        guest: &'a str,
    ) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            let data = tokio::fs::read(host).await?;
            let mut req = ExecRequest::new(["sh", "-c", "cat > \"$1\"", "sh", guest]);
            req.stdin = data;
            let out = self.exec(id, &req).await?;
            exec_ok(&req, out).map(|_| ())
        })
    }

    /// Copies one guest file to the host through `exec`. A command's output
    /// stops at [`crate::runner::MAX_OUTPUT`], so a larger file fails.
    fn copy_out<'a>(
        &'a self,
        id: &'a SessionId,
        guest: &'a str,
        host: &'a Path,
    ) -> BoxFuture<'a, Result<(), HostError>> {
        Box::pin(async move {
            let req = ExecRequest::new(["cat", guest]);
            let out = exec_ok(&req, self.exec(id, &req).await?)?;
            tokio::fs::write(host, &out.stdout).await?;
            Ok(())
        })
    }
}

/// Hands a session's connection to the internet access proxy, for a VM
/// with no network device whose guest's connections arrive over vsock.
/// The backend that carried a connection knows which session's VM it came
/// from, and says so with `net`.
pub trait EgressSink: Send + Sync {
    /// One connection the guest of the session on `net` opened to its
    /// proxy address. Dropping `stream` closes it, as a proxy that isn't
    /// listening would.
    fn connection(&self, net: &SessionNet, stream: Box<dyn crate::helper::Duplex>);
}

/// A sink that closes every connection: a session then has no way out.
pub struct NoEgress;

impl EgressSink for NoEgress {
    fn connection(&self, _: &SessionNet, _: Box<dyn crate::helper::Duplex>) {}
}

pub fn exec_ok(req: &ExecRequest, out: ExecOutput) -> Result<ExecOutput, HostError> {
    if out.success() {
        Ok(out)
    } else {
        Err(HostError::Command {
            command: req.argv.join(" "),
            code: out.code,
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

/// Where a session's files live on the host. Paths are Linux paths and are
/// joined with '/', since the backends run only there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPaths {
    pub dir: String,
    pub workspace_image: String,
    /// gVisor mounts the image here and binds it into the sandbox.
    pub workspace_mount: String,
    /// Where a checkpoint is unpacked before the image is built from it.
    pub staging: String,
    pub bundle: String,
    pub api_socket: String,
    pub vsock: String,
    pub log: String,
}

impl SessionPaths {
    pub fn new(sessions_dir: &str, id: &SessionId) -> SessionPaths {
        let dir = format!("{}/{id}", sessions_dir.trim_end_matches('/'));
        SessionPaths {
            workspace_image: format!("{dir}/workspace.ext4"),
            workspace_mount: format!("{dir}/workspace"),
            staging: format!("{dir}/staging"),
            bundle: format!("{dir}/bundle"),
            api_socket: format!("{dir}/firecracker.sock"),
            vsock: format!("{dir}/vsock.sock"),
            log: format!("{dir}/console.log"),
            dir,
        }
    }
}

/// The environment every process in a session starts with. The proxy
/// variables are the only way out, so they are always set; tools that
/// ignore them fail at once on the firewall.
pub fn guest_env(spec: &SessionSpec, net: &SessionNet) -> BTreeMap<String, String> {
    let proxy = net.proxy_url(spec.egress.username.as_deref(), spec.egress.password.as_deref());
    let mut env = BTreeMap::new();
    env.insert("PATH".into(), "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".into());
    env.insert("HOME".into(), crate::WORKSPACE.into());
    for key in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"] {
        env.insert(key.into(), proxy.clone());
    }
    for key in ["NO_PROXY", "no_proxy"] {
        env.insert(key.into(), "localhost,127.0.0.1,::1".into());
    }
    for (k, v) in &spec.process.env {
        env.insert(k.clone(), v.clone());
    }
    env
}

#[cfg(test)]
pub(crate) mod fake {
    use std::sync::Mutex;

    use super::*;

    /// Records each call by name and fails the ones it is told to.
    #[derive(Default)]
    pub struct FakeBackend {
        calls: Mutex<Vec<String>>,
        failing: Mutex<Vec<&'static str>>,
        pub status: Mutex<Option<GuestStatus>>,
        /// Each sleep's generation, and whether it woke.
        generations: Mutex<Vec<bool>>,
        /// Whether it holds no session any more, as a sandbox helper that
        /// started again: a stop or a destroy then finds none.
        forgot: Mutex<bool>,
    }

    impl FakeBackend {
        pub fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        pub fn fail(&self, op: &'static str) {
            self.failing.lock().unwrap().push(op);
        }

        pub fn forget(&self) {
            *self.forgot.lock().unwrap() = true;
        }

        fn known(&self, id: &SessionId) -> Result<(), HostError> {
            if *self.forgot.lock().unwrap() {
                return Err(HostError::UnknownSession(id.to_string()));
            }
            Ok(())
        }

        fn call(&self, op: &'static str, detail: &str) -> Result<(), HostError> {
            let name = if detail.is_empty() { op.to_string() } else { format!("{op} {detail}") };
            self.calls.lock().unwrap().push(name);
            if self.failing.lock().unwrap().contains(&op) {
                Err(HostError::Protocol(format!("{op} failed on purpose")))
            } else {
                Ok(())
            }
        }
    }

    impl Backend for FakeBackend {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn create<'a>(
            &'a self,
            _: &'a SessionSpec,
            _: &'a SessionNet,
            _: Option<&'a Path>,
        ) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move { self.call("create", "") })
        }
        fn start<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move { self.call("start", "") })
        }
        fn exec<'a>(&'a self, _: &'a SessionId, req: &'a ExecRequest) -> BoxFuture<'a, Result<ExecOutput, HostError>> {
            Box::pin(async move {
                self.call("exec", &req.argv.join(" "))?;
                Ok(ExecOutput { code: Some(0), stdout: req.stdin.clone(), stderr: Vec::new() })
            })
        }
        fn checkpoint<'a>(&'a self, _: &'a SessionId, dir: &'a Path) -> BoxFuture<'a, Result<Checkpoint, HostError>> {
            Box::pin(async move {
                self.call("checkpoint", "")?;
                let n = self.calls.lock().unwrap().len();
                let sha256 = format!("{n:064x}");
                Ok(Checkpoint { path: dir.join(format!("{sha256}.tar")), sha256, bytes: n as u64 })
            })
        }
        fn status<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<GuestStatus, HostError>> {
            Box::pin(async move {
                self.call("status", "")?;
                Ok(self.status.lock().unwrap().unwrap_or(GuestStatus::Running))
            })
        }
        fn stop<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move {
                self.call("stop", "")?;
                self.known(id)
            })
        }
        fn destroy<'a>(&'a self, id: &'a SessionId) -> BoxFuture<'a, Result<(), HostError>> {
            Box::pin(async move {
                self.call("destroy", "")?;
                self.known(id)
            })
        }
        fn sleep<'a>(&'a self, _: &'a SessionId) -> BoxFuture<'a, Result<SleepInfo, HostError>> {
            Box::pin(async move {
                self.call("sleep", "")?;
                let mut gens = self.generations.lock().unwrap();
                gens.push(false);
                *self.status.lock().unwrap() = Some(GuestStatus::Asleep);
                Ok(SleepInfo {
                    generation: gens.len() as u32,
                    slept_ms: 0,
                    disk_bytes: 300,
                    memory_bytes: 200,
                    memory_kept_bytes: 100,
                    took_ms: 1,
                })
            })
        }
        fn wake<'a>(&'a self, _: &'a SessionId, generation: u32) -> BoxFuture<'a, Result<WakeInfo, HostError>> {
            Box::pin(async move {
                self.call("wake", &generation.to_string())?;
                let mut gens = self.generations.lock().unwrap();
                match gens.get_mut(generation.wrapping_sub(1) as usize) {
                    Some(woken) if !*woken => *woken = true,
                    _ => return Err(HostError::Invalid(format!("generation {generation} doesn't wake"))),
                }
                *self.status.lock().unwrap() = Some(GuestStatus::Running);
                Ok(WakeInfo { generation, took_ms: 1, notes: String::new() })
            })
        }
    }

    #[tokio::test]
    async fn copies_go_through_exec() {
        let fake = FakeBackend::default();
        let id = SessionId::new("s").unwrap();
        let dir = std::env::temp_dir().join(format!("ai-host-copy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("in.txt"), "data").unwrap();
        fake.copy_in(&id, &dir.join("in.txt"), "/workspace/in.txt").await.unwrap();
        fake.copy_out(&id, "/workspace/out.txt", &dir.join("out.txt")).await.unwrap();
        assert_eq!(fake.calls(), ["exec sh -c cat > \"$1\" sh /workspace/in.txt", "exec cat /workspace/out.txt"]);
        // The fake echoes stdin as stdout; copy_out wrote what came back.
        assert_eq!(std::fs::read(dir.join("out.txt")).unwrap(), b"");
    }
}
