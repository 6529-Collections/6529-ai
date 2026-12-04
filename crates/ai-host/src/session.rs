//! A session's life, whichever backend runs it, and the record of what it
//! used. The API returns the record when the session stops. Signed
//! receipts, which would carry it, are not built.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::backend::{Backend, ExecOutput, ExecRequest, GuestStatus, SleepInfo, WakeInfo};
use crate::error::HostError;
use crate::net::SessionNet;
use crate::spec::{Limits, SessionId, SessionKind, SessionSpec};
use crate::workspace::Checkpoint;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum SessionState {
    New,
    Created,
    Running,
    Stopped,
    /// Its memory, VM state and workspace are in files on this host, and
    /// none of its processes runs until it wakes.
    Asleep,
    /// A backend call failed part way. Only `destroy` is allowed, and it
    /// cleans up whatever was made.
    Failed,
    Destroyed,
}

/// Where a checkpoint's tar is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum CheckpointStore {
    /// In this host's checkpoints folder only.
    Local,
    /// In this host's checkpoints folder, and pinned in this host's Kubo.
    Ipfs,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CheckpointRecord {
    pub sha256: String,
    pub bytes: u64,
    pub time_ms: u64,
    pub stored: CheckpointStore,
    /// The tar's CID, when `stored` is `ipfs`.
    pub cid: Option<String>,
    /// Why a `local` checkpoint is not on IPFS, when the caller said.
    pub local_reason: Option<String>,
}

/// The head of the session's egress records when its access ended: how
/// many records, and the SHA-256 of the last line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct EgressCommitment {
    pub records: u64,
    pub sha256: String,
}

/// Another provider whose internet access proxy a session's connections
/// left through, over the network's egress tunnel, as that provider
/// reported it. This host's own proxy recorded each request first, in
/// `egress`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct EgressProvider {
    /// The provider's peer ID.
    pub peer: String,
    /// That proxy's ID for the session, which names its records file there.
    pub client: String,
    /// The head of that proxy's records for the session when its access
    /// ended, as that provider answered. Null when it didn't answer.
    pub records: Option<EgressCommitment>,
    /// Why the head is missing.
    pub error: Option<String>,
}

/// The checkpoint a session's workspace started from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RestoredFrom {
    /// The tar's SHA-256, which it matched before anything was unpacked.
    pub sha256: String,
    /// The CID this host fetched the tar through. Null when the tar was
    /// already in this host's checkpoints folder.
    pub cid: Option<String>,
    /// The suspended session this one resumes, when this host suspended
    /// it.
    pub suspended: Option<String>,
    /// The head of that session's egress records when it was suspended.
    pub egress: Option<EgressCommitment>,
}

/// The facts of one session, kept as it runs. Signed receipts, which would
/// carry them, are not built.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SessionRecord {
    pub session: String,
    pub kind: SessionKind,
    pub backend: String,
    /// The backend's isolation, numbered as the offer's `isolation` is
    /// (specification, section 3.4): 1 a microVM, 2 gVisor, 3 Apple's
    /// Virtualization framework.
    #[serde(default)]
    pub isolation: u8,
    pub image_digest: String,
    pub limits: Limits,
    /// Unix milliseconds of the first start.
    pub started_ms: Option<u64>,
    /// Unix milliseconds of the end: the destroy, or the last stop.
    pub ended_ms: Option<u64>,
    /// Time spent running, summed over every start and stop. Payment is
    /// not built, so nothing bills it.
    pub run_ms: u64,
    /// The checkpoint the workspace started from.
    pub restored_from: Option<RestoredFrom>,
    pub checkpoints: Vec<CheckpointRecord>,
    pub egress: Option<EgressCommitment>,
    /// The name this machine's proxy keeps the session's records under,
    /// which also names their file, `host/egress/sessions/<name>.jsonl`:
    /// the session's ID, a dot and a tag for this run. A later session
    /// under the same ID has records of its own; a wake, and a resume by
    /// whoever suspended the session, go on with these. Missing from a
    /// record that an earlier release wrote, whose session's records are
    /// under its ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub egress_log: Option<String>,
    /// The internet access provider the session's policy named, if it named
    /// one.
    #[serde(default)]
    pub egress_provider: Option<EgressProvider>,
    pub restarts: u32,
    /// How many times it slept, which is also the generation of its latest
    /// sleep.
    #[serde(default)]
    pub sleeps: u32,
    /// Time spent asleep, summed over every sleep that ended.
    #[serde(default)]
    pub asleep_ms: u64,
    /// Unix milliseconds of the start of the sleep it is in now.
    #[serde(default)]
    pub asleep_since_ms: Option<u64>,
    /// The GPU it holds while it runs, when it was granted one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub gpu: Option<crate::gpu::GpuGrant>,
}

pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

fn system_clock() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub struct Session {
    spec: SessionSpec,
    net: SessionNet,
    backend: Arc<dyn Backend>,
    checkpoints: PathBuf,
    state: SessionState,
    record: SessionRecord,
    running_since: Option<u64>,
    clock: Clock,
}

impl Session {
    /// `checkpoints` is where the session's checkpoints are written: the
    /// host's shared folder of checkpoints by hash, or a folder the host
    /// moves them from once it has decided to keep them.
    pub fn new(
        spec: SessionSpec,
        net: SessionNet,
        backend: Arc<dyn Backend>,
        checkpoints: PathBuf,
    ) -> Result<Session, HostError> {
        spec.validate()?;
        if spec.gpu.is_some() && backend.name() != "gvisor" {
            return Err(HostError::NotSupported(format!(
                "session {}: a GPU runs in gVisor sessions only, and this offer's backend is {}",
                spec.id,
                backend.name()
            )));
        }
        let record = SessionRecord {
            session: spec.id.to_string(),
            kind: spec.kind,
            backend: backend.name().to_string(),
            isolation: crate::isolation(backend.name()),
            image_digest: spec.image.digest.clone(),
            limits: spec.limits,
            started_ms: None,
            ended_ms: None,
            run_ms: 0,
            restored_from: None,
            checkpoints: Vec::new(),
            egress: None,
            egress_log: None,
            egress_provider: None,
            restarts: 0,
            sleeps: 0,
            asleep_ms: 0,
            asleep_since_ms: None,
            gpu: spec.gpu.clone(),
        };
        Ok(Session {
            spec,
            net,
            backend,
            checkpoints,
            state: SessionState::New,
            record,
            running_since: None,
            clock: Arc::new(system_clock),
        })
    }

    pub fn with_clock(mut self, clock: Clock) -> Session {
        self.clock = clock;
        self
    }

    /// A session asleep in `backend`, from its record as the sleep left
    /// it: after the service started again, or once the session's offer
    /// runs again. Only `wake`, `status` and `destroy` reach it.
    pub fn asleep(
        spec: SessionSpec,
        net: SessionNet,
        backend: Arc<dyn Backend>,
        checkpoints: PathBuf,
        record: SessionRecord,
    ) -> Result<Session, HostError> {
        let mut s = Session::new(spec, net, backend, checkpoints)?;
        if record.sleeps == 0 || record.asleep_since_ms.is_none() {
            return Err(HostError::Invalid(format!("session {}'s record shows no sleep it is in", record.session)));
        }
        s.record = record;
        s.state = SessionState::Asleep;
        Ok(s)
    }

    pub fn id(&self) -> &SessionId {
        &self.spec.id
    }

    pub fn spec(&self) -> &SessionSpec {
        &self.spec
    }

    pub fn net(&self) -> &SessionNet {
        &self.net
    }

    pub fn state(&self) -> SessionState {
        self.state
    }

    pub fn record(&self) -> &SessionRecord {
        &self.record
    }

    fn require(&self, op: &'static str, allowed: &[SessionState]) -> Result<(), HostError> {
        if allowed.contains(&self.state) {
            Ok(())
        } else {
            Err(HostError::WrongState { op, state: self.state })
        }
    }

    /// A failed backend call leaves the session `Failed`, since the
    /// sandbox may be half made or half gone.
    fn settle<T>(&mut self, result: Result<T, HostError>, next: SessionState) -> Result<T, HostError> {
        self.state = if result.is_ok() { next } else { SessionState::Failed };
        result
    }

    fn mark_stopped(&mut self) {
        let now = (self.clock)();
        if let Some(since) = self.running_since.take() {
            self.record.run_ms += now.saturating_sub(since);
        }
        self.record.ended_ms = Some(now);
    }

    pub async fn create(&mut self, restore_from: Option<&Checkpoint>) -> Result<(), HostError> {
        self.require("create", &[SessionState::New])?;
        let path = restore_from.map(|c| c.path.as_path());
        let result = self.backend.create(&self.spec, &self.net, path).await;
        if result.is_ok() {
            self.record.restored_from = restore_from.map(|c| RestoredFrom {
                sha256: c.sha256.clone(),
                cid: None,
                suspended: None,
                egress: None,
            });
        }
        self.settle(result, SessionState::Created)
    }

    /// Replaces what the record says the workspace started from, with what
    /// the caller knows beyond the tar's hash: the CID it came through, and
    /// the suspended session it resumes.
    pub fn set_restored_from(&mut self, from: RestoredFrom) {
        self.record.restored_from = Some(from);
    }

    pub async fn start(&mut self) -> Result<(), HostError> {
        self.require("start", &[SessionState::Created, SessionState::Stopped])?;
        let result = self.backend.start(&self.spec.id).await;
        if result.is_ok() {
            let now = (self.clock)();
            self.record.started_ms.get_or_insert(now);
            self.record.ended_ms = None;
            self.running_since = Some(now);
        }
        self.settle(result, SessionState::Running)
    }

    pub async fn exec(&self, req: &ExecRequest) -> Result<ExecOutput, HostError> {
        self.require("exec", &[SessionState::Running])?;
        self.backend.exec(&self.spec.id, req).await
    }

    pub async fn copy_in(&self, host: &std::path::Path, guest: &str) -> Result<(), HostError> {
        self.require("copy into", &[SessionState::Running])?;
        self.backend.copy_in(&self.spec.id, host, guest).await
    }

    pub async fn copy_out(&self, guest: &str, host: &std::path::Path) -> Result<(), HostError> {
        self.require("copy out of", &[SessionState::Running])?;
        self.backend.copy_out(&self.spec.id, guest, host).await
    }

    pub async fn status(&self) -> Result<GuestStatus, HostError> {
        self.require(
            "ask about",
            &[SessionState::Created, SessionState::Running, SessionState::Stopped, SessionState::Asleep],
        )?;
        self.backend.status(&self.spec.id).await
    }

    /// The CPU time its sandbox used since it started or woke, as the host
    /// counts it, when the backend can tell.
    pub fn cpu_usage_us(&self) -> Option<u64> {
        if self.state == SessionState::Running {
            self.backend.cpu_usage_us(&self.spec.id)
        } else {
            None
        }
    }

    /// Puts the session to sleep. A sleep that fails leaves it running, as
    /// the backend left it: a later call says if its VM went.
    pub async fn sleep(&mut self) -> Result<SleepInfo, HostError> {
        self.require("put to sleep", &[SessionState::Running])?;
        let info = self.backend.sleep(&self.spec.id).await?;
        let now = (self.clock)();
        if let Some(since) = self.running_since.take() {
            self.record.run_ms += now.saturating_sub(since);
        }
        self.record.sleeps = info.generation;
        self.record.asleep_since_ms = Some(now);
        self.state = SessionState::Asleep;
        Ok(info)
    }

    /// Wakes the generation it sleeps as. Any other generation is refused
    /// before the backend hears of it. A wake that fails before the guest
    /// ran leaves the session asleep; one that fails after can't be
    /// undone, and leaves it `Failed`.
    pub async fn wake(&mut self, generation: u32) -> Result<WakeInfo, HostError> {
        self.require("wake", &[SessionState::Asleep])?;
        if generation != self.record.sleeps {
            return Err(HostError::Invalid(format!(
                "session {} sleeps as generation {}, not {generation}",
                self.spec.id, self.record.sleeps
            )));
        }
        match self.backend.wake(&self.spec.id, generation).await {
            Ok(info) => {
                let now = (self.clock)();
                if let Some(since) = self.record.asleep_since_ms.take() {
                    self.record.asleep_ms += now.saturating_sub(since);
                }
                self.record.ended_ms = None;
                self.running_since = Some(now);
                self.state = SessionState::Running;
                Ok(info)
            }
            Err(e) => {
                if !matches!(self.backend.status(&self.spec.id).await, Ok(GuestStatus::Asleep)) {
                    self.state = SessionState::Failed;
                }
                Err(e)
            }
        }
    }

    /// A checkpoint that fails leaves the session as it was: the sandbox is
    /// untouched apart from a pause that is always undone.
    pub async fn checkpoint(&mut self) -> Result<Checkpoint, HostError> {
        self.require("checkpoint", &[SessionState::Running, SessionState::Stopped])?;
        let cp = self.backend.checkpoint(&self.spec.id, &self.checkpoints).await?;
        self.record.checkpoints.push(CheckpointRecord {
            sha256: cp.sha256.clone(),
            bytes: cp.bytes,
            time_ms: (self.clock)(),
            stored: CheckpointStore::Local,
            cid: None,
            local_reason: None,
        });
        Ok(cp)
    }

    /// Drops the latest record of a checkpoint with this hash, for one the
    /// host took and then didn't keep.
    pub fn forget_checkpoint(&mut self, sha256: &str) {
        if let Some(i) = self.record.checkpoints.iter().rposition(|c| c.sha256 == sha256) {
            self.record.checkpoints.remove(i);
        }
    }

    /// Records where the latest checkpoint with this hash went: to IPFS
    /// under `cid`, or nowhere beyond this host, for `local_reason`.
    pub fn set_checkpoint_store(&mut self, sha256: &str, cid: Option<String>, local_reason: Option<String>) {
        if let Some(c) = self.record.checkpoints.iter_mut().rev().find(|c| c.sha256 == sha256) {
            c.stored = if cid.is_some() { CheckpointStore::Ipfs } else { CheckpointStore::Local };
            c.local_reason = if cid.is_some() { None } else { local_reason };
            c.cid = cid;
        }
    }

    pub async fn stop(&mut self) -> Result<(), HostError> {
        self.require("stop", &[SessionState::Running])?;
        let result = self.backend.stop(&self.spec.id).await;
        self.mark_stopped();
        self.settle(result, SessionState::Stopped)
    }

    /// Stop and start again, for a service's restart policy.
    pub async fn restart(&mut self) -> Result<(), HostError> {
        self.require("restart", &[SessionState::Running, SessionState::Stopped])?;
        if self.state == SessionState::Running {
            self.stop().await?;
        }
        self.start().await?;
        self.record.restarts += 1;
        Ok(())
    }

    /// Ends the session from any state. A running session is stopped
    /// first; its workspace goes with it, so checkpoint before if it should
    /// outlive the session.
    pub async fn destroy(&mut self) -> Result<(), HostError> {
        if self.state == SessionState::Destroyed {
            return Err(HostError::WrongState { op: "destroy", state: self.state });
        }
        if self.state == SessionState::Running {
            let _ = self.backend.stop(&self.spec.id).await;
        }
        if self.state != SessionState::New {
            match self.backend.destroy(&self.spec.id).await {
                // The backend holds no such session, as after the sandbox
                // helper started again and ended it: nothing is left to
                // remove, so it counts as destroyed.
                Ok(()) | Err(HostError::UnknownSession(_)) => {}
                Err(e) => {
                    self.state = SessionState::Failed;
                    return Err(e);
                }
            }
        }
        if self.record.started_ms.is_some() {
            self.mark_stopped();
        }
        if let Some(since) = self.record.asleep_since_ms.take() {
            self.record.asleep_ms += (self.clock)().saturating_sub(since);
        }
        self.state = SessionState::Destroyed;
        Ok(())
    }

    /// The head of the session's egress records, from the proxy, once its
    /// network is down.
    pub fn set_egress(&mut self, records: u64, sha256: String) {
        self.record.egress = Some(EgressCommitment { records, sha256 });
    }

    /// The name the proxy keeps this run's records under.
    pub fn set_egress_log(&mut self, name: String) {
        self.record.egress_log = Some(name);
    }

    /// The internet access provider the session's connections leave
    /// through, and later the head of its records.
    pub fn set_egress_provider(&mut self, provider: EgressProvider) {
        self.record.egress_provider = Some(provider);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::backend::fake::FakeBackend;
    use crate::net::{SessionRange, DEFAULT_PROXY};

    fn spec() -> SessionSpec {
        crate::fixtures::spec()
    }

    fn session(backend: Arc<FakeBackend>) -> (Session, Arc<AtomicU64>) {
        let now = Arc::new(AtomicU64::new(1_000));
        let clock = now.clone();
        let s = Session::new(
            spec(),
            SessionNet::for_index(SessionRange::DEFAULT, 0, DEFAULT_PROXY),
            backend,
            PathBuf::from("/cp"),
        )
        .unwrap()
        .with_clock(Arc::new(move || clock.load(Ordering::SeqCst)));
        (s, now)
    }

    #[tokio::test]
    async fn a_work_session_from_start_to_end() {
        let fake = Arc::new(FakeBackend::default());
        let (mut s, now) = session(fake.clone());
        let restore = Checkpoint { sha256: "aa".repeat(32), bytes: 10, path: PathBuf::from("/cp/aa.tar") };
        s.create(Some(&restore)).await.unwrap();
        s.start().await.unwrap();
        now.store(5_000, Ordering::SeqCst);
        assert_eq!(s.exec(&ExecRequest::new(["true"])).await.unwrap().code, Some(0));
        let first = s.checkpoint().await.unwrap();
        s.stop().await.unwrap();
        now.store(9_000, Ordering::SeqCst);
        s.start().await.unwrap();
        now.store(10_000, Ordering::SeqCst);
        let second = s.checkpoint().await.unwrap();
        s.set_egress(7, "bb".repeat(32));
        s.destroy().await.unwrap();

        assert_eq!(s.state(), SessionState::Destroyed);
        assert_eq!(
            fake.calls(),
            ["create", "start", "exec true", "checkpoint", "stop", "start", "checkpoint", "stop", "destroy"]
        );
        let r = s.record();
        assert_eq!((r.backend.as_str(), r.isolation), ("fake", 0));
        assert_eq!(r.image_digest, spec().image.digest);
        let from = r.restored_from.as_ref().unwrap();
        assert_eq!((from.sha256.as_str(), &from.cid, &from.egress), (restore.sha256.as_str(), &None, &None));
        assert_eq!(r.started_ms, Some(1_000));
        assert_eq!(r.ended_ms, Some(10_000));
        assert_eq!(r.run_ms, 4_000 + 1_000);
        let hashes: Vec<&str> = r.checkpoints.iter().map(|c| c.sha256.as_str()).collect();
        assert_eq!(hashes, [first.sha256.as_str(), second.sha256.as_str()]);
        assert_eq!(r.checkpoints[1].time_ms, 10_000);
        assert_eq!(r.egress, Some(EgressCommitment { records: 7, sha256: "bb".repeat(32) }));
        assert_eq!(r.limits, spec().limits);
    }

    #[tokio::test]
    async fn a_checkpoint_is_local_until_the_caller_says_where_it_went() {
        let fake = Arc::new(FakeBackend::default());
        let (mut s, _) = session(fake);
        s.create(None).await.unwrap();
        s.start().await.unwrap();
        let first = s.checkpoint().await.unwrap();
        let second = s.checkpoint().await.unwrap();
        let r = s.record();
        assert!(r.checkpoints.iter().all(|c| c.stored == CheckpointStore::Local && c.cid.is_none()));

        s.set_checkpoint_store(&first.sha256, Some("bafkfirst".into()), Some("ignored".into()));
        s.set_checkpoint_store(&second.sha256, None, Some("the IPFS offer is off".into()));
        let r = s.record();
        assert_eq!(
            (r.checkpoints[0].stored, r.checkpoints[0].cid.as_deref(), r.checkpoints[0].local_reason.as_deref()),
            (CheckpointStore::Ipfs, Some("bafkfirst"), None)
        );
        assert_eq!(
            (r.checkpoints[1].stored, r.checkpoints[1].cid.as_deref(), r.checkpoints[1].local_reason.as_deref()),
            (CheckpointStore::Local, None, Some("the IPFS offer is off"))
        );
        let json = serde_json::to_value(&r.checkpoints[0]).unwrap();
        assert_eq!(json["stored"], "ipfs");
    }

    #[tokio::test]
    async fn operations_need_the_right_state() {
        let fake = Arc::new(FakeBackend::default());
        let (mut s, _) = session(fake.clone());
        let wrong = |r: Result<(), HostError>| matches!(r, Err(HostError::WrongState { .. }));
        assert!(wrong(s.start().await));
        assert!(matches!(s.exec(&ExecRequest::new(["x"])).await, Err(HostError::WrongState { .. })));
        assert!(matches!(s.checkpoint().await, Err(HostError::WrongState { .. })));
        s.create(None).await.unwrap();
        assert!(wrong(s.create(None).await));
        assert!(wrong(s.stop().await));
        s.start().await.unwrap();
        assert!(wrong(s.start().await));
        s.destroy().await.unwrap();
        assert!(wrong(s.destroy().await));
        assert!(wrong(s.start().await));
        // Nothing reached the backend for a refused operation.
        assert_eq!(fake.calls(), ["create", "start", "stop", "destroy"]);
    }

    /// A sandbox helper that started on its own ended its sessions. Its
    /// answer to a destroy, "no such session", leaves nothing to remove,
    /// so the session ends and its record closes; it used to stay failed,
    /// and the service kept listing it with its address and GPU.
    #[tokio::test]
    async fn a_session_the_backend_no_longer_holds_is_destroyed() {
        let fake = Arc::new(FakeBackend::default());
        let (mut s, now) = session(fake.clone());
        s.create(None).await.unwrap();
        s.start().await.unwrap();
        fake.forget();
        now.store(4_000, Ordering::SeqCst);
        s.destroy().await.unwrap();
        assert_eq!(s.state(), SessionState::Destroyed);
        assert_eq!(s.record().ended_ms, Some(4_000));
        assert_eq!(fake.calls(), ["create", "start", "stop", "destroy"]);

        // Any other failure still leaves it failed, for a destroy again.
        let fake = Arc::new(FakeBackend::default());
        fake.fail("destroy");
        let (mut s, _) = session(fake.clone());
        s.create(None).await.unwrap();
        assert!(s.destroy().await.is_err());
        assert_eq!(s.state(), SessionState::Failed);
    }

    #[tokio::test]
    async fn a_failed_start_can_only_be_destroyed() {
        let fake = Arc::new(FakeBackend::default());
        fake.fail("start");
        let (mut s, _) = session(fake.clone());
        s.create(None).await.unwrap();
        assert!(s.start().await.is_err());
        assert_eq!(s.state(), SessionState::Failed);
        assert!(matches!(s.start().await, Err(HostError::WrongState { .. })));
        s.destroy().await.unwrap();
        assert_eq!(s.state(), SessionState::Destroyed);
        assert_eq!(s.record().started_ms, None);
    }

    #[tokio::test]
    async fn restart_counts_and_a_new_session_destroys_without_the_backend() {
        let fake = Arc::new(FakeBackend::default());
        let (mut s, _) = session(fake.clone());
        s.create(None).await.unwrap();
        s.start().await.unwrap();
        s.restart().await.unwrap();
        s.restart().await.unwrap();
        assert_eq!(s.record().restarts, 2);
        assert_eq!(fake.calls(), ["create", "start", "stop", "start", "stop", "start"]);

        let (mut fresh, _) = session(Arc::new(FakeBackend::default()));
        fresh.destroy().await.unwrap();
        assert_eq!(fresh.state(), SessionState::Destroyed);
    }

    #[tokio::test]
    async fn each_sleep_is_a_generation_that_wakes_once() {
        let fake = Arc::new(FakeBackend::default());
        let (mut s, now) = session(fake.clone());
        s.create(None).await.unwrap();
        s.start().await.unwrap();
        now.store(3_000, Ordering::SeqCst);
        assert_eq!(s.sleep().await.unwrap().generation, 1);
        assert_eq!(s.state(), SessionState::Asleep);
        assert!(matches!(s.exec(&ExecRequest::new(["true"])).await, Err(HostError::WrongState { .. })));
        assert!(matches!(s.checkpoint().await, Err(HostError::WrongState { .. })));
        assert!(matches!(s.sleep().await, Err(HostError::WrongState { .. })));
        assert_eq!(s.record().asleep_since_ms, Some(3_000));

        now.store(10_000, Ordering::SeqCst);
        assert!(matches!(s.wake(2).await, Err(HostError::Invalid(_))), "no generation 2 yet");
        s.wake(1).await.unwrap();
        assert_eq!(s.state(), SessionState::Running);
        // A second wake of generation 1: the session runs, so it is refused.
        assert!(matches!(s.wake(1).await, Err(HostError::WrongState { .. })));

        now.store(12_000, Ordering::SeqCst);
        assert_eq!(s.sleep().await.unwrap().generation, 2);
        assert!(matches!(s.wake(1).await, Err(HostError::Invalid(_))), "generation 1 woke already");
        now.store(15_000, Ordering::SeqCst);
        s.wake(2).await.unwrap();
        now.store(16_000, Ordering::SeqCst);
        s.sleep().await.unwrap();
        now.store(20_000, Ordering::SeqCst);
        s.destroy().await.unwrap();

        let r = s.record();
        assert_eq!(r.sleeps, 3);
        assert_eq!(r.asleep_ms, 7_000 + 3_000 + 4_000);
        assert_eq!(r.run_ms, 2_000 + 2_000 + 1_000);
        assert_eq!(r.asleep_since_ms, None);
        assert_eq!(
            fake.calls(),
            ["create", "start", "sleep", "wake 1", "sleep", "wake 2", "sleep", "destroy"],
            "refused calls never reached the backend"
        );
    }

    #[tokio::test]
    async fn a_failed_wake_keeps_the_session_asleep_while_the_backend_says_so() {
        let fake = Arc::new(FakeBackend::default());
        let (mut s, _) = session(fake.clone());
        s.create(None).await.unwrap();
        s.start().await.unwrap();
        s.sleep().await.unwrap();
        fake.fail("wake");
        assert!(s.wake(1).await.is_err());
        assert_eq!(s.state(), SessionState::Asleep);
        // A record from before a restart takes it up again.
        let record = s.record().clone();
        let again = Session::asleep(
            spec(),
            SessionNet::for_index(SessionRange::DEFAULT, 0, DEFAULT_PROXY),
            fake.clone(),
            PathBuf::from("/cp"),
            record.clone(),
        )
        .unwrap();
        assert_eq!((again.state(), again.record().sleeps), (SessionState::Asleep, 1));
        let never = SessionRecord { sleeps: 0, asleep_since_ms: None, ..record };
        let net = SessionNet::for_index(SessionRange::DEFAULT, 0, DEFAULT_PROXY);
        assert!(Session::asleep(spec(), net, fake, PathBuf::from("/cp"), never).is_err());
    }

    #[tokio::test]
    async fn invalid_specs_are_refused_before_the_backend() {
        let mut bad = spec();
        bad.image.digest = "latest".into();
        let r = Session::new(
            bad,
            SessionNet::for_index(SessionRange::DEFAULT, 0, DEFAULT_PROXY),
            Arc::new(FakeBackend::default()),
            PathBuf::new(),
        );
        assert!(matches!(r, Err(HostError::Invalid(_))));
    }
}
