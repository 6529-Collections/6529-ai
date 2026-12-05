//! `run_code`: code a model wrote, run in a session on this computer once
//! the page has the person's yes.
//!
//! Each chat gets one session, made at its first run from the image that
//! fits this system: `this-computer` where gVisor runs it, else the
//! guest image the VM offer copied in. The session reaches only the hosts
//! Settings lists, through the internet access proxy while that offer
//! runs, and none when the list is empty. The service stops a chat's
//! session after 15 minutes without a run, or when the page asks.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ai_egress::{ClientPolicy, HostPattern};
use ai_host::{ExecRequest, ImageSpec, ProcessSpec, SessionId, SessionKind};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use super::quote;
use crate::offers::{CreateSession, HostFail, HostOffer, Offers};

/// How long a run may take when the call names no limit.
pub const DEFAULT_RUN: Duration = Duration::from_secs(60);
/// The longest a run may take.
pub const MAX_RUN: Duration = Duration::from_secs(300);
/// The most bytes of code one run takes.
pub const MAX_CODE_BYTES: usize = 256 << 10;
/// The most bytes of each of standard output and standard error kept: the
/// first half and the last half of a longer one.
pub const MAX_OUTPUT_BYTES: usize = 32 << 10;
/// How long a chat's session waits for its next run before the service
/// stops it.
pub const IDLE_STOP: Duration = Duration::from_secs(15 * 60);

/// `POST /ai/v1/tools/run`.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunBody {
    /// The chat's ID, as the page keeps it: its session is this chat's.
    pub chat: String,
    /// `python` or `shell`.
    pub language: String,
    pub code: String,
    /// At most 300; 60 when left out.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub timeout_secs: Option<u64>,
}

/// `POST /ai/v1/tools/run/stop`.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunStopBody {
    pub chat: String,
}

/// What a run gave.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RunReply {
    /// The session it ran in.
    pub session: String,
    /// The image the session runs.
    pub image: String,
    /// The process's exit code, or null when it had none.
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// Whether either output was over 32 KiB, and its middle left out.
    pub cut: bool,
    pub millis: u64,
    pub for_model: String,
}

/// Why a run failed before the code ran, or while it did.
#[derive(Debug)]
pub enum RunError {
    Invalid(String),
    /// No session can run here now: the VM offer is off, or no image fits.
    Unavailable(String),
    Host(HostFail),
}

/// The language's command, and how the code reaches it: on standard
/// input, so no quoting can break.
fn command(language: &str) -> Result<Vec<String>, RunError> {
    match language {
        "python" => Ok(vec!["python3".into(), "-".into()]),
        "shell" => Ok(vec!["sh".into(), "-s".into()]),
        other => Err(RunError::Invalid(format!("run_code runs python or shell; {other:?} is neither"))),
    }
}

/// A session ID for a chat: `chat-` and the chat's ID in letters and
/// digits.
pub fn session_of(chat: &str) -> Result<SessionId, RunError> {
    let clean: String = chat.chars().filter(char::is_ascii_alphanumeric).take(40).collect();
    if clean.is_empty() || clean.len() != chat.len() {
        return Err(RunError::Invalid("a chat's ID is 1 to 40 letters and digits".into()));
    }
    SessionId::new(&format!("chat-{}", clean.to_ascii_lowercase())).map_err(|e| RunError::Invalid(e.to_string()))
}

/// Up to [`MAX_OUTPUT_BYTES`] of an output: the first half and the last
/// half of a longer one, and whether it was cut.
fn keep(bytes: &[u8]) -> (String, bool) {
    if bytes.len() <= MAX_OUTPUT_BYTES {
        return (String::from_utf8_lossy(bytes).into_owned(), false);
    }
    let half = MAX_OUTPUT_BYTES / 2;
    let left = bytes.len() - 2 * half;
    let text = format!(
        "{}\n[... {left} bytes left out ...]\n{}",
        String::from_utf8_lossy(&bytes[..half]),
        String::from_utf8_lossy(&bytes[bytes.len() - half..])
    );
    (text, true)
}

/// The hosts a run's session may reach, as Settings lists them.
pub fn check_hosts(hosts: &[String]) -> Result<Vec<HostPattern>, String> {
    if hosts.len() > 64 {
        return Err("list at most 64 hosts".into());
    }
    hosts
        .iter()
        .map(|h| h.trim())
        .filter(|h| !h.is_empty())
        .map(|h| HostPattern::parse(h).map_err(|e| format!("{h:?}: {e}")))
        .collect()
}

/// A chat's session, and when it last ran something.
struct Held {
    id: SessionId,
    image: String,
    last: Instant,
}

/// The chats' sessions.
pub struct Runs {
    held: Mutex<HashMap<String, Held>>,
    reaper: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    idle: std::sync::Mutex<Duration>,
}

impl Default for Runs {
    fn default() -> Self {
        Runs { held: Mutex::default(), reaper: std::sync::Mutex::default(), idle: std::sync::Mutex::new(IDLE_STOP) }
    }
}

impl Drop for Runs {
    fn drop(&mut self) {
        if let Some(t) = self.reaper.lock().unwrap_or_else(|e| e.into_inner()).take() {
            t.abort();
        }
    }
}

/// The image a chat's session boots: this computer's programs where the
/// backend runs them, else the Debian guest, else the first one listed.
async fn pick_image(host: &HostOffer) -> Result<ai_host::helper::ImageInfo, RunError> {
    let images = host.images().await.map_err(RunError::Host)?;
    let best = images
        .iter()
        .find(|i| i.host)
        .or_else(|| images.iter().find(|i| i.name.starts_with("debian-13")))
        .or_else(|| images.first());
    best.cloned()
        .ok_or_else(|| RunError::Unavailable("the VM offer has no image to boot; its images folder is empty".into()))
}

impl Runs {
    /// Stops idle sessions after `d` in place of [`IDLE_STOP`]: the tests
    /// shorten it. The service never calls it.
    pub fn set_idle(&self, d: Duration) {
        *self.idle.lock().unwrap_or_else(|e| e.into_inner()) = d;
    }

    fn idle(&self) -> Duration {
        *self.idle.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `body`'s code in its chat's session, making the session first
    /// when the chat has none. `hosts` are the hosts it may reach.
    pub async fn run(
        self: &Arc<Self>,
        offers: &Arc<Offers>,
        body: RunBody,
        hosts: &[String],
    ) -> Result<RunReply, RunError> {
        let argv = command(&body.language)?;
        if body.code.trim().is_empty() {
            return Err(RunError::Invalid("the code is empty".into()));
        }
        if body.code.len() > MAX_CODE_BYTES {
            return Err(RunError::Invalid(format!(
                "the code is {} bytes; run_code takes at most 256 KiB",
                body.code.len()
            )));
        }
        let timeout =
            body.timeout_secs.map(Duration::from_secs).unwrap_or(DEFAULT_RUN).clamp(Duration::from_secs(1), MAX_RUN);
        let host = offers.host().ok_or_else(|| {
            RunError::Unavailable("run_code needs the VM offer; turn on VMs in the page's Provider screen".into())
        })?;
        let id = session_of(&body.chat)?;
        let (session, image) = self.session(offers, &host, &body.chat, &id, hosts).await?;
        let exec = ExecRequest {
            argv,
            env: Default::default(),
            cwd: None,
            stdin: body.code.into_bytes(),
            timeout: Some(timeout),
        };
        let started = Instant::now();
        let out = match host.exec(&session, exec.clone()).await {
            // Stopped elsewhere, as from the Provider screen: start again once.
            Err(HostFail::Host(ai_host::HostError::UnknownSession(_))) => {
                self.held.lock().await.remove(&body.chat);
                let (session, _) = self.session(offers, &host, &body.chat, &id, hosts).await?;
                host.exec(&session, exec).await
            }
            other => other,
        }
        .map_err(RunError::Host)?;
        if let Some(h) = self.held.lock().await.get_mut(&body.chat) {
            h.last = Instant::now();
        }
        let millis = started.elapsed().as_millis() as u64;
        let (stdout, cut_out) = keep(&out.stdout);
        let (stderr, cut_err) = keep(&out.stderr);
        let code = out.code.map_or("none".to_string(), |c| c.to_string());
        let quoted = format!(
            "Exit code: {code}\nStandard output:\n{}\nStandard error:\n{}",
            if stdout.is_empty() { "(none)" } else { &stdout },
            if stderr.is_empty() { "(none)" } else { &stderr }
        );
        let source = format!("session {session} on this computer, image {image}");
        Ok(RunReply {
            session: session.to_string(),
            image,
            exit_code: out.code,
            stdout,
            stderr,
            cut: cut_out || cut_err,
            millis,
            for_model: quote::for_model("run_code", &source, &quoted),
        })
    }

    /// The chat's session, made now when it has none.
    async fn session(
        self: &Arc<Self>,
        offers: &Arc<Offers>,
        host: &Arc<HostOffer>,
        chat: &str,
        id: &SessionId,
        hosts: &[String],
    ) -> Result<(SessionId, String), RunError> {
        let mut held = self.held.lock().await;
        if let Some(h) = held.get_mut(chat) {
            // A run starting now isn't idle, however long it takes.
            h.last = Instant::now();
            return Ok((h.id.clone(), h.image.clone()));
        }
        let image = pick_image(host).await?;
        let allow = check_hosts(hosts).map_err(RunError::Invalid)?;
        let create = CreateSession {
            id: Some(id.clone()),
            kind: SessionKind::Work,
            image: ImageSpec { digest: image.digest.clone(), path: image.name.clone(), oci: None },
            process: ProcessSpec {
                argv: vec!["sleep".into(), "2147483647".into()],
                env: Default::default(),
                cwd: ai_host::WORKSPACE.to_string(),
                uid: 1000,
                gid: 1000,
            },
            limits: None,
            policy: ClientPolicy { allow: Some(allow), ..ClientPolicy::default() },
            restore_from: None,
            routes: vec![],
            time_limit_secs: None,
            sleep: None,
            gpu: None,
        };
        let egress = offers.egress();
        let ipfs = offers.ipfs();
        let view = match host.create_local(create.clone(), egress.as_deref(), ipfs.as_deref(), None, None).await {
            Ok(v) => v,
            // A session left from before, under the same ID: end it, and start afresh.
            Err(HostFail::Host(ai_host::HostError::WrongState { .. })) | Err(HostFail::Invalid(_))
                if host.has(id.as_str()) =>
            {
                let _ = host.stop(id, egress.as_deref()).await;
                host.create_local(create, egress.as_deref(), ipfs.as_deref(), None, None)
                    .await
                    .map_err(RunError::Host)?
            }
            Err(e) => return Err(RunError::Host(e)),
        };
        log::info!("tools: session {} started for a chat's runs, image {}", view.id, image.name);
        held.insert(chat.to_string(), Held { id: view.id.clone(), image: image.name.clone(), last: Instant::now() });
        drop(held);
        self.reap(offers.clone());
        Ok((view.id, image.name))
    }

    /// Ends a chat's session, when it has one. Whether it had one.
    pub async fn stop(&self, offers: &Offers, chat: &str) -> bool {
        let Some(h) = self.held.lock().await.remove(chat) else { return false };
        if let Some(host) = offers.host() {
            let egress = offers.egress();
            if let Err(e) = host.stop(&h.id, egress.as_deref()).await {
                log::warn!("tools: session {}: could not end it: {}", h.id, crate::offers::describe(&e));
            }
        }
        log::info!("tools: session {} ended", h.id);
        true
    }

    /// The sessions held now, by chat.
    pub async fn sessions(&self) -> Vec<(String, String)> {
        self.held.lock().await.iter().map(|(c, h)| (c.clone(), h.id.to_string())).collect()
    }

    /// Starts, once, the task that stops sessions idle for
    /// [`IDLE_STOP`]. It looks once a minute, or four times as often as
    /// the idle time when that is shorter.
    fn reap(self: &Arc<Self>, offers: Arc<Offers>) {
        let mut reaper = self.reaper.lock().unwrap_or_else(|e| e.into_inner());
        if reaper.as_ref().is_some_and(|t| !t.is_finished()) {
            return;
        }
        let me = Arc::downgrade(self);
        *reaper = Some(tokio::spawn(async move {
            loop {
                let every = match me.upgrade() {
                    Some(runs) => (runs.idle() / 4).min(Duration::from_secs(60)),
                    None => return,
                };
                tokio::time::sleep(every).await;
                let Some(runs) = me.upgrade() else { return };
                let limit = runs.idle();
                let idle: Vec<String> = runs
                    .held
                    .lock()
                    .await
                    .iter()
                    .filter(|(_, h)| h.last.elapsed() >= limit)
                    .map(|(c, _)| c.clone())
                    .collect();
                for chat in idle {
                    log::info!("tools: a chat's session ran nothing for {} s; ending it", limit.as_secs());
                    runs.stop(&offers, &chat).await;
                }
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_and_shell_read_the_code_on_standard_input() {
        assert_eq!(command("python").unwrap(), ["python3", "-"]);
        assert_eq!(command("shell").unwrap(), ["sh", "-s"]);
        assert!(matches!(command("ruby"), Err(RunError::Invalid(m)) if m.contains("python or shell")));
    }

    #[test]
    fn a_chat_maps_to_one_session_id() {
        assert_eq!(session_of("abc123XYZ").unwrap().as_str(), "chat-abc123xyz");
        assert!(session_of("").is_err());
        assert!(session_of("../x").is_err());
        assert!(session_of(&"a".repeat(41)).is_err());
    }

    #[test]
    fn a_long_output_keeps_its_start_and_its_end() {
        assert_eq!(keep(b"short"), ("short".to_string(), false));
        let mut long = vec![b'a'; MAX_OUTPUT_BYTES];
        long.extend(vec![b'z'; 100]);
        let (text, cut) = keep(&long);
        assert!(cut);
        assert!(text.starts_with(&"a".repeat(100)));
        assert!(text.ends_with(&"z".repeat(100)));
        assert!(text.contains("[... 100 bytes left out ...]"));
    }

    #[test]
    fn hosts_are_patterns_the_proxy_reads() {
        assert_eq!(check_hosts(&["example.com".into(), "*.pypi.org".into()]).unwrap().len(), 2);
        assert!(check_hosts(&["*.*".into()]).is_err());
        assert!(check_hosts(&vec!["a.example".to_string(); 65]).is_err());
    }
}
