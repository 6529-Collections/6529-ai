//! One connection from the host: one request, then a command's output and
//! its exit, or one of the agent's own operations.
//!
//! The work that touches the system is behind [`Guest`], so the protocol
//! runs in tests on any OS.

use std::io::{self, Read, Write};
use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ai_host::agent::{
    Adoption, AgentHello, AgentOp, AgentRequest, MainState, ADOPT_TEMPLATE_UNUSABLE, REQUEST, STDERR, STDIN, STDIN_END,
    STDOUT,
};

use crate::frames::{read_frame, FrameWriter, Sender};

/// How long a command's output may keep coming after it exits. A
/// background process it left can hold the pipes open for good.
pub const PIPE_DRAIN: Duration = Duration::from_secs(2);

/// A connection the agent reads from on one thread and writes to on others.
pub trait Stream: Read + Write + Send + Sized + 'static {
    fn try_clone(&self) -> io::Result<Self>;
}

impl Stream for std::net::TcpStream {
    fn try_clone(&self) -> io::Result<Self> {
        std::net::TcpStream::try_clone(self)
    }
}

/// What the agent does to the system.
pub trait Guest: Send + Sync + 'static {
    /// Starts the request's command, with stdin, stdout and stderr piped,
    /// or all three at /dev/null when it is detached. It must lead a
    /// process group of its own.
    fn spawn(&self, req: &AgentRequest) -> io::Result<Child>;
    /// Kills the process group the command leads.
    fn kill_group(&self, pid: u32);
    /// Writes the workspace's tar to `out`.
    fn checkpoint(&self, out: &mut dyn Write) -> Result<(), String>;
    /// Unpacks the tar read from `tar` into the workspace.
    fn restore(&self, tar: &mut dyn Read) -> Result<(), String>;
    /// Stops every process, flushes the workspace and powers the VM off.
    /// Returns only if it fails.
    fn poweroff(&self, grace: Duration) -> String;
    /// Freezes the session's processes, flushes the workspace and drops
    /// the clean page cache, ready for a snapshot of memory. The
    /// processes stay frozen until [`Guest::woke`].
    fn sleep(&self) -> Result<(), String>;
    /// After a snapshot loads: sets the clock to `unix_ms`, adds `seed` to
    /// the kernel's random pool, asks for a reseed, and thaws the session's
    /// processes. An error means they may still be frozen. The `Ok` text
    /// says what didn't take, and is empty when everything did.
    fn woke(&self, unix_ms: u64, seed: &[u8]) -> Result<String, String>;
    /// Makes a guest restored from a template the session's: its
    /// randomness and a reseed, a new machine ID, its host name, its clock,
    /// its network, its workspace and its process limit. Refused outside a
    /// template, and a second time. The `Ok` text says what didn't take,
    /// which can only be the clock ([`crate::refresh::for_adoption`]).
    fn adopt(&self, adoption: &Adoption) -> Result<String, Refusal>;
}

/// Why a guest refused an adoption.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub why: String,
    /// The guest couldn't make its randomness and identity its own, which
    /// no guest of its template could then: the agent answers
    /// [`ai_host::agent::ADOPT_TEMPLATE_UNUSABLE`].
    pub template_unusable: bool,
}

impl From<String> for Refusal {
    fn from(why: String) -> Refusal {
        Refusal { why, template_unusable: false }
    }
}

impl From<&str> for Refusal {
    fn from(why: &str) -> Refusal {
        why.to_string().into()
    }
}

/// The session's main process, as the agent keeps it for the host.
#[derive(Default)]
struct MainRun {
    state: MainState,
}

/// The agent: what it does to the system, and the session's main process,
/// which outlives the connection that started it.
pub struct Agent {
    guest: Arc<dyn Guest>,
    main: Arc<Mutex<MainRun>>,
}

impl Agent {
    pub fn new(guest: Arc<dyn Guest>) -> Arc<Agent> {
        Arc::new(Agent { guest, main: Arc::new(Mutex::new(MainRun::default())) })
    }

    fn main_state(&self) -> MainState {
        self.main.lock().unwrap_or_else(|e| e.into_inner()).state
    }

    /// Starts the main process detached and keeps its exit for
    /// [`AgentOp::Main`]. A wait on a thread of its own reaps it.
    fn start_main(&self, mut req: AgentRequest) -> io::Result<()> {
        req.detach = true;
        let mut child = self.guest.spawn(&req)?;
        let run = {
            let mut m = self.main.lock().unwrap_or_else(|e| e.into_inner());
            m.state = MainState { run: m.state.run + 1, ended: false, code: None };
            m.state.run
        };
        let main = self.main.clone();
        thread::spawn(move || {
            let code = child.wait().ok().and_then(exit_code);
            let mut m = main.lock().unwrap_or_else(|e| e.into_inner());
            if m.state.run == run {
                m.state.ended = true;
                m.state.code = code;
            }
        });
        Ok(())
    }
}

/// The most stdin a woke request takes: the host sends 64 bytes.
const MAX_SEED: usize = 4096;
/// The most stdin an adopt request takes: the host sends a few hundred
/// bytes of JSON.
const MAX_ADOPTION: usize = 16 * 1024;

/// The exit code the host sees: the process's own, or 128 plus the signal
/// that ended it, as a shell reports it.
pub fn exit_code(status: ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.code().or_else(|| status.signal().map(|s| 128 + s))
    }
    #[cfg(not(unix))]
    {
        status.code()
    }
}

/// Serves one connection to its end.
pub fn serve<S: Stream>(stream: S, agent: Arc<Agent>) -> io::Result<()> {
    let guest = agent.guest.clone();
    let mut reader = stream.try_clone()?;
    let out = Sender::new(stream);
    let req = match read_frame(&mut reader)? {
        Some((REQUEST, payload)) => serde_json::from_slice::<AgentRequest>(&payload)
            .map_err(|e| format!("ai6529-init: the request doesn't parse: {e}\n")),
        Some((kind, _)) => Err(format!("ai6529-init: the first frame is of type {kind}, not a request\n")),
        None => return Ok(()),
    };
    let req = match req {
        Ok(req) => req,
        Err(why) => {
            let _ = out.send(STDERR, why.as_bytes());
            return out.exit(Some(2));
        }
    };
    let reads_stdin = match req.op {
        Some(AgentOp::Restore | AgentOp::Woke { .. } | AgentOp::Adopt) => true,
        Some(_) => false,
        None => !req.detach && !req.main && !req.argv.is_empty(),
    };
    if !reads_stdin {
        // Read to the end of stdin first: closing a connection with input
        // unread can reset it before the host reads the answer.
        drain_stdin(&mut reader);
    }
    if req.main && req.op.is_none() {
        if req.argv.is_empty() {
            let _ = out.send(STDERR, b"ai6529-init: the request names no command\n");
            return out.exit(Some(2));
        }
        let argv0 = req.argv[0].clone();
        return match agent.start_main(req) {
            Ok(()) => out.exit(None),
            Err(e) => {
                let _ = out.send(STDERR, format!("ai6529-init: cannot start {argv0}: {e}\n").as_bytes());
                out.exit(Some(127))
            }
        };
    }
    match req.op {
        Some(AgentOp::Hello) => {
            let hello = serde_json::to_vec(&AgentHello::CURRENT).map_err(io::Error::other)?;
            out.send(STDOUT, &hello)?;
            out.exit(Some(0))
        }
        Some(AgentOp::Main) => {
            let state = serde_json::to_vec(&agent.main_state()).map_err(io::Error::other)?;
            out.send(STDOUT, &state)?;
            out.exit(Some(0))
        }
        Some(AgentOp::Sleep) => match guest.sleep() {
            Ok(()) => out.exit(Some(0)),
            Err(why) => {
                let _ = out.send(STDERR, format!("ai6529-init: sleep: {why}\n").as_bytes());
                out.exit(Some(1))
            }
        },
        Some(AgentOp::Woke { unix_ms }) => {
            let mut stdin = StdinReader { frames: reader, buf: Vec::new(), at: 0, done: false };
            let mut seed = Vec::new();
            let read = (&mut stdin).take(MAX_SEED as u64).read_to_end(&mut seed);
            if !stdin.done {
                drain_stdin(&mut stdin.frames);
            }
            if let Err(e) = read {
                // The processes still thaw: a guest left frozen helps no one.
                let _ = out.send(STDERR, format!("ai6529-init: woke: reading the host's randomness: {e}\n").as_bytes());
            }
            match guest.woke(unix_ms, &seed) {
                Ok(notes) => {
                    if !notes.is_empty() {
                        let _ = out.send(STDERR, format!("{notes}\n").as_bytes());
                    }
                    out.exit(Some(0))
                }
                Err(why) => {
                    let _ = out.send(STDERR, format!("ai6529-init: woke: {why}\n").as_bytes());
                    out.exit(Some(1))
                }
            }
        }
        Some(AgentOp::Adopt) => {
            let mut stdin = StdinReader { frames: reader, buf: Vec::new(), at: 0, done: false };
            let mut body = Vec::new();
            let read = (&mut stdin).take(MAX_ADOPTION as u64 + 1).read_to_end(&mut body);
            if !stdin.done {
                drain_stdin(&mut stdin.frames);
            }
            let adoption = match read {
                Err(e) => Err(format!("reading the adoption: {e}")),
                Ok(_) if body.len() > MAX_ADOPTION => Err(format!("the adoption is over {MAX_ADOPTION} bytes")),
                Ok(_) => {
                    serde_json::from_slice::<Adoption>(&body).map_err(|e| format!("the adoption doesn't parse: {e}"))
                }
            };
            match adoption.map_err(Refusal::from).and_then(|a| guest.adopt(&a)) {
                Ok(notes) => {
                    if !notes.is_empty() {
                        let _ = out.send(
                            STDERR,
                            format!(
                                "{notes}
"
                            )
                            .as_bytes(),
                        );
                    }
                    out.exit(Some(0))
                }
                Err(refusal) => {
                    let _ = out.send(
                        STDERR,
                        format!(
                            "ai6529-init: adopt: {}
",
                            refusal.why
                        )
                        .as_bytes(),
                    );
                    out.exit(Some(if refusal.template_unusable { ADOPT_TEMPLATE_UNUSABLE } else { 1 }))
                }
            }
        }
        _ => serve_op(req, reader, out, guest),
    }
}

/// The operations from before sleeping sessions, and commands.
fn serve_op<S: Stream>(req: AgentRequest, reader: S, out: Sender<S>, guest: Arc<dyn Guest>) -> io::Result<()> {
    match req.op {
        Some(AgentOp::Checkpoint) => {
            let mut w = FrameWriter::new(out.clone(), STDOUT);
            let written = guest.checkpoint(&mut w).and_then(|()| w.flush().map_err(|e| e.to_string()));
            match written {
                Ok(()) => out.exit(Some(0)),
                Err(why) => {
                    let _ = out.send(STDERR, format!("ai6529-init: checkpoint: {why}\n").as_bytes());
                    out.exit(Some(1))
                }
            }
        }
        Some(AgentOp::Restore) => {
            let mut tar = StdinReader { frames: reader, buf: Vec::new(), at: 0, done: false };
            let result = guest.restore(&mut tar);
            // What the restore didn't read, after a refused entry, is read
            // to its end before the answer, as for every other request.
            if !tar.done {
                drain_stdin(&mut tar.frames);
            }
            match result {
                Ok(()) => out.exit(Some(0)),
                Err(why) => {
                    let _ = out.send(
                        STDERR,
                        format!(
                            "ai6529-init: restore: {why}
"
                        )
                        .as_bytes(),
                    );
                    out.exit(Some(1))
                }
            }
        }
        Some(AgentOp::Poweroff { grace_ms }) => {
            // The answer goes first: the VM ends before any later one could.
            out.exit(Some(0))?;
            drop(out);
            Err(io::Error::other(guest.poweroff(Duration::from_millis(grace_ms))))
        }
        None => run(req, reader, out, guest),
        // `serve` answered these before it called here.
        Some(AgentOp::Hello | AgentOp::Main | AgentOp::Sleep | AgentOp::Woke { .. } | AgentOp::Adopt) => {
            out.exit(Some(2))
        }
    }
}

/// The request's stdin frames as one stream of bytes, up to the stdin-end
/// frame.
struct StdinReader<R: Read> {
    frames: R,
    buf: Vec<u8>,
    at: usize,
    done: bool,
}

impl<R: Read> Read for StdinReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.at == self.buf.len() {
            if self.done {
                return Ok(0);
            }
            match read_frame(&mut self.frames)? {
                Some((STDIN, data)) => {
                    self.buf = data;
                    self.at = 0;
                }
                Some((STDIN_END, _)) | None => self.done = true,
                Some(_) => {}
            }
        }
        let n = out.len().min(self.buf.len() - self.at);
        out[..n].copy_from_slice(&self.buf[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// Reads frames up to the end of stdin, or of the connection.
fn drain_stdin<R: Read>(r: &mut R) {
    while let Ok(Some((kind, _))) = read_frame(r) {
        if kind == STDIN_END {
            break;
        }
    }
}

fn run<S: Stream>(req: AgentRequest, mut reader: S, out: Sender<S>, guest: Arc<dyn Guest>) -> io::Result<()> {
    if req.argv.is_empty() {
        let _ = out.send(STDERR, b"ai6529-init: the request names no command\n");
        return out.exit(Some(2));
    }
    let mut child = match guest.spawn(&req) {
        Ok(child) => child,
        Err(e) => {
            drain_stdin(&mut reader);
            let _ = out.send(STDERR, format!("ai6529-init: cannot start {}: {e}\n", req.argv[0]).as_bytes());
            return out.exit(Some(127));
        }
    };
    if req.detach {
        out.exit(None)?;
        // Waited for here, so it never lingers as the agent's zombie.
        thread::spawn(move || child.wait());
        return Ok(());
    }
    let pid = child.id();
    let done = Arc::new(AtomicBool::new(false));

    // Stdin, then a watch on the connection: a host that hangs up before
    // the command ends, as on a timeout, gets the command killed.
    let mut stdin = child.stdin.take();
    {
        let (done, guest) = (done.clone(), guest.clone());
        thread::spawn(move || {
            loop {
                match read_frame(&mut reader) {
                    Ok(Some((STDIN, data))) => {
                        if stdin.as_mut().is_some_and(|s| s.write_all(&data).is_err()) {
                            stdin = None;
                        }
                    }
                    Ok(Some((STDIN_END, _))) => stdin = None,
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => break,
                }
            }
            drop(stdin);
            if !done.load(Ordering::SeqCst) {
                guest.kill_group(pid);
            }
        });
    }

    let (tx, rx) = mpsc::channel();
    let mut pumps = 0;
    let pipes: [(Option<Box<dyn Read + Send>>, u8); 2] = [
        (child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>), STDOUT),
        (child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>), STDERR),
    ];
    for (pipe, kind) in pipes {
        let Some(mut pipe) = pipe else { continue };
        let (out, tx) = (out.clone(), tx.clone());
        pumps += 1;
        thread::spawn(move || {
            let mut buf = vec![0u8; 32 * 1024];
            loop {
                match pipe.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if out.send(kind, &buf[..n]).is_err() {
                            break;
                        }
                    }
                }
            }
            let _ = tx.send(());
        });
    }
    drop(tx);
    let status = child.wait();
    let deadline = Instant::now() + PIPE_DRAIN;
    for _ in 0..pumps {
        if rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_err() {
            break;
        }
    }
    done.store(true, Ordering::SeqCst);
    match status {
        Ok(status) => out.exit(exit_code(status)),
        Err(e) => {
            let _ = out.send(STDERR, format!("ai6529-init: waiting for {}: {e}\n", req.argv[0]).as_bytes());
            out.exit(Some(1))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::net::{TcpListener, TcpStream};
    use std::process::{Command, Stdio};
    use std::sync::Mutex;

    use ai_host::agent::{self, AgentOp};

    use super::*;

    /// Runs commands with this test's own tools, and records what it was
    /// asked to do to the system.
    #[derive(Default)]
    struct FakeGuest {
        killed: Mutex<Vec<u32>>,
        powered_off: Mutex<Option<Duration>>,
        restored: Mutex<Vec<u8>>,
        /// Whether the session's processes are frozen for a sleep.
        frozen: Mutex<bool>,
        /// The clock and the randomness each woke brought.
        woke: Mutex<Vec<(u64, Vec<u8>)>>,
        /// Each adoption, in order.
        adopted: Mutex<Vec<Adoption>>,
    }

    impl Guest for FakeGuest {
        fn spawn(&self, req: &AgentRequest) -> io::Result<Child> {
            let mut cmd = Command::new(&req.argv[0]);
            cmd.args(&req.argv[1..]).env_clear().envs(&req.env);
            if req.detach {
                cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            } else {
                cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
            }
            cmd.spawn()
        }
        fn kill_group(&self, pid: u32) {
            self.killed.lock().unwrap().push(pid);
        }
        fn checkpoint(&self, out: &mut dyn Write) -> Result<(), String> {
            out.write_all(&vec![1u8; 100_000]).map_err(|e| e.to_string())?;
            Err("the disk went away".into())
        }
        fn restore(&self, tar: &mut dyn Read) -> Result<(), String> {
            // Reads 1000 bytes, then refuses what follows, as a bad entry
            // part way would be.
            let mut head = vec![0u8; 1000];
            tar.read_exact(&mut head).map_err(|e| e.to_string())?;
            self.restored.lock().unwrap().extend_from_slice(&head);
            let mut rest = Vec::new();
            tar.read_to_end(&mut rest).map_err(|e| e.to_string())?;
            if rest.is_empty() {
                Ok(())
            } else {
                Err(format!("{} bytes past the first 1000", rest.len()))
            }
        }
        fn poweroff(&self, grace: Duration) -> String {
            *self.powered_off.lock().unwrap() = Some(grace);
            "no VM here".into()
        }
        fn sleep(&self) -> Result<(), String> {
            let mut frozen = self.frozen.lock().unwrap();
            if *frozen {
                return Err("frozen already".into());
            }
            *frozen = true;
            Ok(())
        }
        fn woke(&self, unix_ms: u64, seed: &[u8]) -> Result<String, String> {
            *self.frozen.lock().unwrap() = false;
            self.woke.lock().unwrap().push((unix_ms, seed.to_vec()));
            Ok(if seed.len() < 64 { "too little randomness".into() } else { String::new() })
        }
        fn adopt(&self, adoption: &Adoption) -> Result<String, Refusal> {
            if adoption.hostname == "unrefreshed" {
                let why = "the reseed failed".to_string();
                return Err(Refusal { why, template_unusable: true });
            }
            let mut adopted = self.adopted.lock().unwrap();
            if !adopted.is_empty() {
                return Err("this guest already belongs to a session".into());
            }
            adopted.push(adoption.clone());
            Ok(String::new())
        }
    }

    /// A guest agent on loopback TCP, which stands in for vsock here.
    fn agent_on_loopback(guest: Arc<FakeGuest>) -> std::net::SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let agent = Agent::new(guest);
        thread::spawn(move || {
            for conn in l.incoming() {
                let agent = agent.clone();
                thread::spawn(move || serve(conn.unwrap(), agent));
            }
        });
        addr
    }

    fn request(argv: &[&str]) -> AgentRequest {
        AgentRequest {
            argv: argv.iter().map(|s| s.to_string()).collect(),
            env: BTreeMap::new(),
            cwd: ".".into(),
            uid: 1000,
            gid: 1000,
            detach: false,
            main: false,
            op: None,
        }
    }

    async fn main_state(addr: std::net::SocketAddr) -> MainState {
        let (r, out) = host_run(addr, &AgentRequest::op(AgentOp::Main), b"").await;
        assert_eq!(r.code, Some(0));
        serde_json::from_slice(&out).unwrap()
    }

    #[test]
    #[ignore = "a main process for the main process test: it exits 3 after 300 ms"]
    fn helper_that_exits_3() {
        std::thread::sleep(Duration::from_millis(300));
        std::process::exit(3);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_main_process_outlives_its_connection_and_keeps_its_exit() {
        let guest = Arc::new(FakeGuest::default());
        let addr = agent_on_loopback(guest.clone());
        let (r, out) = host_run(addr, &AgentRequest::op(AgentOp::Hello), b"").await;
        assert_eq!(r.code, Some(0));
        assert_eq!(serde_json::from_slice::<AgentHello>(&out).unwrap(), AgentHello::CURRENT);
        assert_eq!(main_state(addr).await, MainState::default(), "no main process yet");

        let main = AgentRequest {
            main: true,
            ..request(&[&me(), "--ignored", "--exact", "serve::tests::helper_that_exits_3"])
        };
        let (r, out) = host_run(addr, &main, b"").await;
        assert_eq!((r.code, out.len()), (None, 0), "{}", String::from_utf8_lossy(&r.stderr));
        // Its connection has closed, and nothing killed it.
        assert_eq!(main_state(addr).await, MainState { run: 1, ended: false, code: None });
        assert!(guest.killed.lock().unwrap().is_empty());
        let started = Instant::now();
        loop {
            let state = main_state(addr).await;
            if state.ended {
                assert_eq!(state, MainState { run: 1, ended: true, code: Some(3) });
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "the main process never ended");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let missing = AgentRequest { main: true, ..request(&["no-such-program-6529"]) };
        let (r, _) = host_run(addr, &missing, b"").await;
        assert_eq!(r.code, Some(127));
        assert_eq!(main_state(addr).await.run, 1, "a main process that didn't start isn't counted");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sleep_freezes_and_woke_brings_the_clock_and_randomness() {
        let guest = Arc::new(FakeGuest::default());
        let addr = agent_on_loopback(guest.clone());
        let (r, _) = host_run(addr, &AgentRequest::op(AgentOp::Sleep), b"").await;
        assert_eq!(r.code, Some(0));
        assert!(*guest.frozen.lock().unwrap());
        let (r, _) = host_run(addr, &AgentRequest::op(AgentOp::Sleep), b"").await;
        assert_eq!(r.code, Some(1));
        assert!(String::from_utf8_lossy(&r.stderr).contains("frozen already"));

        let seed: Vec<u8> = (0..64).collect();
        let (r, _) = host_run(addr, &AgentRequest::op(AgentOp::Woke { unix_ms: 1_795_000_000_000 }), &seed).await;
        assert_eq!(r.code, Some(0), "{}", String::from_utf8_lossy(&r.stderr));
        assert!(r.stderr.is_empty());
        assert!(!*guest.frozen.lock().unwrap());
        assert_eq!(guest.woke.lock().unwrap().last().unwrap(), &(1_795_000_000_000, seed));

        // Too little randomness still thaws, and says so.
        let (r, _) = host_run(addr, &AgentRequest::op(AgentOp::Woke { unix_ms: 5 }), &[1, 2, 3]).await;
        assert_eq!(r.code, Some(0));
        assert!(String::from_utf8_lossy(&r.stderr).contains("too little randomness"));
        // More than the agent takes is read to its end, then cut.
        let (r, _) = host_run(addr, &AgentRequest::op(AgentOp::Woke { unix_ms: 6 }), &vec![9u8; 100_000]).await;
        assert_eq!(r.code, Some(0));
        assert_eq!(guest.woke.lock().unwrap().last().unwrap().1.len(), MAX_SEED);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn adopt_reads_its_json_once() {
        let guest = Arc::new(FakeGuest::default());
        let addr = agent_on_loopback(guest.clone());
        let adoption = Adoption {
            unix_ms: 1_795_000_000_000,
            seed: "ab".repeat(64),
            hostname: "work-1".into(),
            workspace: "/dev/vdb".into(),
            pids: 128,
            network: Some(ai_host::agent::GuestAddress {
                address: "10.65.0.14".parse().unwrap(),
                prefix: 30,
                gateway: "10.65.0.13".parse().unwrap(),
            }),
        };
        let body = serde_json::to_vec(&adoption).unwrap();
        let (r, _) = host_run(addr, &AgentRequest::op(AgentOp::Adopt), &body).await;
        assert_eq!(r.code, Some(0), "{}", String::from_utf8_lossy(&r.stderr));
        assert_eq!(guest.adopted.lock().unwrap().as_slice(), &[adoption]);
        // A second adoption is the guest's to refuse, and says why.
        let (r, _) = host_run(addr, &AgentRequest::op(AgentOp::Adopt), &body).await;
        assert_eq!(r.code, Some(1));
        assert!(String::from_utf8_lossy(&r.stderr).contains("already belongs"));
        // Garbage and too much are refused before the guest hears of them.
        let (r, _) = host_run(addr, &AgentRequest::op(AgentOp::Adopt), b"{not json").await;
        assert_eq!(r.code, Some(1));
        assert!(String::from_utf8_lossy(&r.stderr).contains("doesn't parse"));
        let (r, _) = host_run(addr, &AgentRequest::op(AgentOp::Adopt), &vec![b' '; MAX_ADOPTION + 10]).await;
        assert_eq!(r.code, Some(1));
        assert!(String::from_utf8_lossy(&r.stderr).contains("is over"));
        assert_eq!(guest.adopted.lock().unwrap().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guest_that_cant_refresh_says_its_template_is_unusable() {
        let guest = Arc::new(FakeGuest::default());
        let addr = agent_on_loopback(guest.clone());
        let adoption = Adoption {
            unix_ms: 1_795_000_000_000,
            seed: "ab".repeat(64),
            hostname: "unrefreshed".into(),
            workspace: "/dev/vdb".into(),
            pids: 128,
            network: None,
        };
        let body = serde_json::to_vec(&adoption).unwrap();
        let (r, _) = host_run(addr, &AgentRequest::op(AgentOp::Adopt), &body).await;
        assert_eq!(r.code, Some(ADOPT_TEMPLATE_UNUSABLE));
        assert!(String::from_utf8_lossy(&r.stderr).contains("the reseed failed"));
        assert!(guest.adopted.lock().unwrap().is_empty(), "the guest isn't the session's");
    }

    /// The test's own executable, which every OS can run: with an unknown
    /// test name it lists nothing and exits 0.
    fn me() -> String {
        std::env::current_exe().unwrap().to_string_lossy().into_owned()
    }

    async fn host_run(addr: std::net::SocketAddr, req: &AgentRequest, stdin: &[u8]) -> (agent::RunResult, Vec<u8>) {
        let stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut out = Vec::new();
        let r = agent::run(stream, req, stdin, &mut out, 1 << 16).await.unwrap();
        (r, out)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_hosts_client_runs_a_command_through_the_agent() {
        let guest = Arc::new(FakeGuest::default());
        let addr = agent_on_loopback(guest.clone());
        let (r, out) = host_run(addr, &request(&[&me(), "--list", "no-such-test"]), b"").await;
        assert_eq!(r.code, Some(0), "{}", String::from_utf8_lossy(&r.stderr));
        assert!(String::from_utf8_lossy(&out).contains("0 tests"), "{}", String::from_utf8_lossy(&out));
        assert!(guest.killed.lock().unwrap().is_empty(), "a command that ended is never killed");

        let (r, _) = host_run(addr, &request(&["no-such-program-6529"]), b"").await;
        assert_eq!(r.code, Some(127));
        assert!(String::from_utf8_lossy(&r.stderr).contains("cannot start no-such-program-6529"));

        let (r, _) = host_run(addr, &request(&[]), b"").await;
        assert_eq!(r.code, Some(2));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_detached_command_answers_at_once() {
        let addr = agent_on_loopback(Arc::new(FakeGuest::default()));
        let req = AgentRequest { detach: true, ..request(&[&me(), "--list", "no-such-test"]) };
        let (r, out) = host_run(addr, &req, b"").await;
        assert_eq!(r.code, None);
        assert!(out.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_checkpoint_says_why_and_exits_1() {
        let addr = agent_on_loopback(Arc::new(FakeGuest::default()));
        let (r, out) = host_run(addr, &AgentRequest::op(AgentOp::Checkpoint), b"").await;
        assert_eq!(r.code, Some(1));
        // Whole frames of what was written came through; the host throws
        // them away.
        assert!(out.len() <= 100_000);
        assert!(String::from_utf8_lossy(&r.stderr).contains("the disk went away"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_restore_reads_stdin_across_frames() {
        let guest = Arc::new(FakeGuest::default());
        let addr = agent_on_loopback(guest.clone());
        let tar: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        let (r, _) = host_run(addr, &AgentRequest::op(AgentOp::Restore), &tar).await;
        assert_eq!(r.code, Some(0), "{}", String::from_utf8_lossy(&r.stderr));
        assert_eq!(*guest.restored.lock().unwrap(), tar);

        // More than the guest takes: it says why and exits 1, and the
        // answer still comes after the whole stdin, 300 kB of it here.
        let (r, _) = host_run(addr, &AgentRequest::op(AgentOp::Restore), &vec![7u8; 300_000]).await;
        assert_eq!(r.code, Some(1));
        assert!(
            String::from_utf8_lossy(&r.stderr).contains("299000 bytes past"),
            "{}",
            String::from_utf8_lossy(&r.stderr)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn poweroff_answers_before_it_acts() {
        let guest = Arc::new(FakeGuest::default());
        let addr = agent_on_loopback(guest.clone());
        let (r, _) = host_run(addr, &AgentRequest::op(AgentOp::Poweroff { grace_ms: 4000 }), b"").await;
        assert_eq!(r.code, Some(0));
        for _ in 0..100 {
            if guest.powered_off.lock().unwrap().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(*guest.powered_off.lock().unwrap(), Some(Duration::from_secs(4)));
    }

    #[test]
    #[ignore = "a command for the hang-up test to run: it sleeps 5 s"]
    fn helper_that_sleeps() {
        std::thread::sleep(Duration::from_secs(5));
    }

    #[test]
    fn a_host_that_hangs_up_gets_the_command_killed() {
        let guest = Arc::new(FakeGuest::default());
        let addr = agent_on_loopback(guest.clone());
        let mut host = TcpStream::connect(addr).unwrap();
        let sleeper = request(&[&me(), "--ignored", "--exact", "serve::tests::helper_that_sleeps"]);
        crate::frames::write_frame(&mut host, REQUEST, &serde_json::to_vec(&sleeper).unwrap()).unwrap();
        drop(host);
        let start = Instant::now();
        while guest.killed.lock().unwrap().is_empty() {
            assert!(start.elapsed() < Duration::from_secs(4), "the hang-up was never seen");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_garbled_request_gets_an_error() {
        let addr = agent_on_loopback(Arc::new(FakeGuest::default()));
        let mut host = TcpStream::connect(addr).unwrap();
        crate::frames::write_frame(&mut host, REQUEST, b"{not json").unwrap();
        let (kind, msg) = read_frame(&mut host).unwrap().unwrap();
        assert_eq!(kind, STDERR);
        assert!(String::from_utf8_lossy(&msg).contains("doesn't parse"));
        let (kind, exit) = read_frame(&mut host).unwrap().unwrap();
        assert_eq!(kind, ai_host::agent::EXIT);
        assert_eq!(exit, br#"{"code":2}"#);
    }
}
