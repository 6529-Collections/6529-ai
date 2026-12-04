//! The guest agent protocol: how the host runs commands inside a
//! Firecracker VM, which has no `exec` of its own.
//!
//! The agent listens on a vsock port inside the guest. Firecracker exposes
//! the guest's vsock as a Unix socket on the host: the host connects,
//! writes `CONNECT <port>\n`, reads `OK <n>\n`, and from then on talks to
//! the agent directly.
//!
//! Each connection runs one command, in frames of one type byte, a
//! big-endian u32 length and the payload:
//!
//! | Type | Direction | Payload |
//! | --- | --- | --- |
//! | 1 request | host to guest | JSON [`AgentRequest`] |
//! | 2 stdin | host to guest | bytes |
//! | 3 stdin end | host to guest | empty |
//! | 4 stdout | guest to host | bytes |
//! | 5 stderr | guest to host | bytes |
//! | 6 exit | guest to host | JSON [`AgentExit`]; the last frame |
//!
//! The agent is `ai6529-init`, a static binary in the guest image, built
//! from `crates/ai-guest`. It is the image's init too, and starts itself a
//! second time as the agent.

use std::collections::BTreeMap;
use std::io;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::HostError;

pub const REQUEST: u8 = 1;
pub const STDIN: u8 = 2;
pub const STDIN_END: u8 = 3;
pub const STDOUT: u8 = 4;
pub const STDERR: u8 = 5;
pub const EXIT: u8 = 6;

/// Large enough for throughput, small enough that a bad length can't make
/// either side allocate much.
pub const MAX_FRAME: usize = 1 << 20;

/// The vsock port the agent listens on.
pub const DEFAULT_PORT: u32 = 6529;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRequest {
    pub argv: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: String,
    pub uid: u32,
    pub gid: u32,
    /// Start the process and answer at once with an exit frame whose code
    /// is `None`, leaving it to run on its own.
    #[serde(default)]
    pub detach: bool,
    /// The session's main process: started as `detach` starts a process,
    /// with the agent keeping its exit code for [`AgentOp::Main`]. Its run
    /// then outlives every connection, a snapshot's reset of them included.
    /// An agent built before sleeping sessions ignores the field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub main: bool,
    /// Work the agent does itself, as root, in place of running `argv`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op: Option<AgentOp>,
}

impl AgentRequest {
    /// A request for one of the agent's own operations.
    pub fn op(op: AgentOp) -> AgentRequest {
        AgentRequest {
            argv: Vec::new(),
            env: BTreeMap::new(),
            cwd: "/".into(),
            uid: 0,
            gid: 0,
            detach: false,
            main: false,
            op: Some(op),
        }
    }
}

/// What the agent does itself, outside the session's processes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentOp {
    /// Freezes the session's processes, writes the tar that
    /// [`crate::workspace::checkpoint`] would write of `/workspace` as
    /// stdout, then thaws them. Exit 0 means the tar is whole.
    Checkpoint,
    /// Answers with exit 0 at once, then sends SIGTERM to every process
    /// but init and itself, SIGKILL to those left after `grace_ms`,
    /// unmounts the workspace and reboots or powers off, as the boot
    /// argument `ai6529.halt` says, which ends the VM.
    Poweroff { grace_ms: u64 },
    /// Reads a checkpoint's tar as stdin and unpacks it into `/workspace`
    /// with each file's owner, under the rules
    /// [`crate::workspace::restore_reader`] keeps. Exit 0 means every
    /// entry was unpacked. The host sends it before the session's first
    /// process starts, so the guest's kernel is the only one that writes
    /// the workspace from a tar someone else made.
    Restore,
    /// Writes [`AgentHello`] as stdout: what this agent can do. An agent
    /// built before sleeping sessions can't read the request and exits 2,
    /// which tells the host the same.
    Hello,
    /// Writes [`MainState`] as stdout: the session's main process, started
    /// with [`AgentRequest::main`], as the agent last saw it.
    Main,
    /// Readies the guest for a snapshot of its memory: freezes the
    /// session's processes, flushes the workspace to its disk and drops the
    /// clean page cache, so the memory file holds less. Exit 0 means the
    /// processes are frozen; they stay so until [`AgentOp::Woke`].
    Sleep,
    /// Sent after a snapshot loads: sets the guest's clock to `unix_ms`,
    /// adds the bytes of stdin to the kernel's random pool, asks the kernel
    /// to reseed its generator from it, and thaws the session's processes.
    /// Exit 0 means they run. Stderr says what didn't take, such as the
    /// reseed on an image without the tool that asks for it.
    Woke { unix_ms: u64 },
    /// Sent once to a guest restored from a template, a snapshot of a
    /// guest that booted with `ai6529.template=1` and so holds nothing of
    /// any session's: reads an [`Adoption`] as JSON from stdin and makes
    /// the guest the session's. Exit 0 means the workspace is mounted and
    /// commands run; stderr says what else didn't take. An agent refuses
    /// it outside a template, and a second time. Exit
    /// [`ADOPT_TEMPLATE_UNUSABLE`] says no guest of this template can be
    /// any session's.
    Adopt,
}

/// The exit code of an [`AgentOp::Adopt`] whose guest couldn't make its
/// randomness and identity its own: the host's random bytes, the kernel's
/// reseed, a new machine ID or the host name. Every guest of the template
/// would fail the same way, so the host starts no more sessions from it.
pub const ADOPT_TEMPLATE_UNUSABLE: i32 = 2;

/// What a guest restored from a template needs to become one session's:
/// its clock, fresh randomness, its name, its network and its workspace.
/// The proxy's address and the agent's port are the same for every
/// session of a host, so the template's boot gave them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adoption {
    /// The host's clock, in Unix milliseconds.
    pub unix_ms: u64,
    /// 64 bytes from the host's random number generator, as hex. The
    /// agent adds them to the kernel's pool and has it reseed before it
    /// makes the guest's machine ID or starts a command.
    pub seed: String,
    /// The guest's host name: the session's ID.
    pub hostname: String,
    /// The workspace's block device, mounted at `/workspace`.
    pub workspace: String,
    /// The most processes and threads the session's commands may hold.
    pub pids: u32,
    /// The guest's address on its link to the host, with a tap device.
    /// `None` for a VM with no network device.
    #[serde(default)]
    pub network: Option<GuestAddress>,
}

/// An address on `eth0` and the route through the host's end of the link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuestAddress {
    pub address: std::net::Ipv4Addr,
    pub prefix: u8,
    pub gateway: std::net::Ipv4Addr,
}

/// What an agent can do, its answer to [`AgentOp::Hello`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentHello {
    /// The agent protocol's version: 2 for the first with these ops, 3 with [`AgentOp::Adopt`].
    pub version: u32,
    /// It keeps the main process's exit ([`AgentRequest::main`]).
    #[serde(default)]
    pub main: bool,
    /// It answers [`AgentOp::Sleep`] and [`AgentOp::Woke`].
    #[serde(default)]
    pub sleep: bool,
    /// It boots as a template with `ai6529.template=1` and answers
    /// [`AgentOp::Adopt`].
    #[serde(default)]
    pub adopt: bool,
}

impl AgentHello {
    /// This build's agent.
    pub const CURRENT: AgentHello = AgentHello { version: 3, main: true, sleep: true, adopt: true };
}

/// The session's main process, as [`AgentOp::Main`] reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainState {
    /// How many main processes the agent has started since the VM booted;
    /// 0 for none.
    pub run: u64,
    /// Whether that process has ended.
    pub ended: bool,
    /// Its exit code once it ended, or 128 plus the signal that ended it.
    #[serde(default)]
    pub code: Option<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentExit {
    pub code: Option<i32>,
}

pub async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, kind: u8, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len()).map_err(|_| io::Error::other("frame too long"))?;
    let mut head = [0u8; 5];
    head[0] = kind;
    head[1..].copy_from_slice(&len.to_be_bytes());
    w.write_all(&head).await?;
    w.write_all(payload).await
}

/// `None` at a clean end of stream between frames.
pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; 5];
    match r.read_exact(&mut head[..1]).await {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    r.read_exact(&mut head[1..]).await?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("frame of {len} bytes")));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload).await?;
    Ok(Some((head[0], payload)))
}

/// Firecracker's handshake for reaching a guest vsock port through its
/// Unix socket. Reads byte by byte so nothing after the reply is consumed.
pub async fn vsock_connect<S: AsyncRead + AsyncWrite + Unpin>(s: &mut S, port: u32) -> Result<(), HostError> {
    s.write_all(format!("CONNECT {port}\n").as_bytes()).await?;
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while line.len() < 64 {
        if s.read(&mut byte).await? == 0 {
            break;
        }
        if byte[0] == b'\n' {
            return if line.starts_with(b"OK ") {
                Ok(())
            } else {
                Err(HostError::Protocol(format!("vsock answered {:?}", String::from_utf8_lossy(&line))))
            };
        }
        line.push(byte[0]);
    }
    Err(HostError::Protocol("vsock closed during the handshake".into()))
}

/// What a run returns when stdout went to a sink.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunResult {
    pub code: Option<i32>,
    pub stderr: Vec<u8>,
    /// The guest sent more stdout than the run's limit, so the run took the
    /// limit's worth, ended there and closed the connection, which makes the
    /// agent kill the command. `code` is then `None`.
    pub stdout_cut: bool,
}

/// Runs one command over an open connection, as [`run_limited`] does with
/// no limit on stdout.
pub async fn run<S, I, O>(
    stream: S,
    req: &AgentRequest,
    stdin: I,
    stdout: &mut O,
    stderr_limit: usize,
) -> Result<RunResult, HostError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    I: AsyncRead + Unpin,
    O: AsyncWrite + Unpin,
{
    run_limited(stream, req, stdin, stdout, u64::MAX, stderr_limit).await
}

/// Runs one command over an open connection. Stdin is copied in while
/// output is read, so a command that reads and writes a lot at once can't
/// stall on full buffers. Stdout goes to `stdout`, up to `stdout_limit`
/// bytes; past it the run ends with [`RunResult::stdout_cut`]. A session
/// with root in its guest can send the host anything on this connection,
/// so the limit is what bounds the memory or disk the host spends on it.
/// Stderr is kept up to `stderr_limit` bytes.
pub async fn run_limited<S, I, O>(
    stream: S,
    req: &AgentRequest,
    mut stdin: I,
    stdout: &mut O,
    stdout_limit: u64,
    stderr_limit: usize,
) -> Result<RunResult, HostError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    I: AsyncRead + Unpin,
    O: AsyncWrite + Unpin,
{
    let (mut r, mut w) = tokio::io::split(stream);
    let request = serde_json::to_vec(req).map_err(|e| HostError::Protocol(e.to_string()))?;
    write_frame(&mut w, REQUEST, &request).await?;

    let writer = async {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = stdin.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            write_frame(&mut w, STDIN, &buf[..n]).await?;
        }
        write_frame(&mut w, STDIN_END, &[]).await?;
        w.flush().await
    };
    let reader = async {
        let mut stderr = Vec::new();
        let mut written = 0u64;
        loop {
            match read_frame(&mut r).await? {
                Some((STDOUT, data)) => {
                    let room = stdout_limit.saturating_sub(written);
                    let take = usize::try_from(room).unwrap_or(usize::MAX).min(data.len());
                    stdout.write_all(&data[..take]).await?;
                    written += take as u64;
                    if take < data.len() {
                        stdout.flush().await?;
                        return Ok(RunResult { code: None, stderr, stdout_cut: true });
                    }
                }
                Some((STDERR, data)) => {
                    let room = stderr_limit.saturating_sub(stderr.len());
                    stderr.extend_from_slice(&data[..data.len().min(room)]);
                }
                Some((EXIT, data)) => {
                    let exit: AgentExit =
                        serde_json::from_slice(&data).map_err(|e| HostError::Protocol(format!("exit frame: {e}")))?;
                    stdout.flush().await?;
                    return Ok(RunResult { code: exit.code, stderr, stdout_cut: false });
                }
                Some((kind, _)) => return Err(HostError::Protocol(format!("unexpected frame type {kind}"))),
                None => return Err(HostError::Protocol("agent closed before the exit frame".into())),
            }
        }
    };
    tokio::pin!(writer, reader);
    let mut writing = true;
    loop {
        tokio::select! {
            // A command that exits without reading its stdin closes the
            // stream under the writer; the exit frame still decides.
            done = &mut writer, if writing => {
                let _ = done;
                writing = false;
            }
            result = &mut reader => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for the guest agent: `cat` echoes stdin, `fail` exits 3
    /// with a message, `detach` answers at once.
    async fn fake_agent<S: AsyncRead + AsyncWrite + Unpin>(stream: S) {
        let (mut r, mut w) = tokio::io::split(stream);
        let (kind, payload) = read_frame(&mut r).await.unwrap().unwrap();
        assert_eq!(kind, REQUEST);
        let req: AgentRequest = serde_json::from_slice(&payload).unwrap();
        let exit = |code| serde_json::to_vec(&AgentExit { code }).unwrap();
        match req.argv[0].as_str() {
            "cat" => {
                while let Some((kind, data)) = read_frame(&mut r).await.unwrap() {
                    match kind {
                        STDIN => write_frame(&mut w, STDOUT, &data).await.unwrap(),
                        STDIN_END => break,
                        other => panic!("frame {other}"),
                    }
                }
                write_frame(&mut w, EXIT, &exit(Some(0))).await.unwrap();
            }
            "fail" => {
                write_frame(&mut w, STDERR, b"it broke").await.unwrap();
                write_frame(&mut w, EXIT, &exit(Some(3))).await.unwrap();
            }
            "detach" => write_frame(&mut w, EXIT, &exit(None)).await.unwrap(),
            other => panic!("command {other}"),
        }
    }

    fn req(argv: &str) -> AgentRequest {
        AgentRequest {
            argv: vec![argv.into()],
            env: BTreeMap::new(),
            cwd: "/workspace".into(),
            uid: 1000,
            gid: 1000,
            detach: false,
            main: false,
            op: None,
        }
    }

    #[test]
    fn requests_carry_an_op_only_when_they_have_one() {
        let plain = serde_json::to_value(req("ls")).unwrap();
        assert!(plain.get("op").is_none(), "{plain}");
        let cp = serde_json::to_value(AgentRequest::op(AgentOp::Checkpoint)).unwrap();
        assert_eq!(cp["op"], "checkpoint");
        let off = serde_json::to_value(AgentRequest::op(AgentOp::Poweroff { grace_ms: 5000 })).unwrap();
        assert_eq!(off["op"], serde_json::json!({ "poweroff": { "grace_ms": 5000 } }));
        let restore = serde_json::to_value(AgentRequest::op(AgentOp::Restore)).unwrap();
        assert_eq!(restore["op"], "restore");
        assert!(restore.get("main").is_none(), "{restore}");
        let woke = serde_json::to_value(AgentRequest::op(AgentOp::Woke { unix_ms: 7 })).unwrap();
        assert_eq!(woke["op"], serde_json::json!({ "woke": { "unix_ms": 7 } }));
        for (op, name) in [(AgentOp::Hello, "hello"), (AgentOp::Main, "main"), (AgentOp::Sleep, "sleep")] {
            assert_eq!(serde_json::to_value(AgentRequest::op(op)).unwrap()["op"], name);
        }
        let main = serde_json::to_value(AgentRequest { main: true, detach: true, ..req("sleep") }).unwrap();
        assert_eq!((main["main"].as_bool(), main["detach"].as_bool()), (Some(true), Some(true)));
        // A request without the field runs its command.
        let bare: AgentRequest =
            serde_json::from_str(r#"{"argv":["true"],"env":{},"cwd":"/","uid":0,"gid":0}"#).unwrap();
        assert_eq!(bare.op, None);
    }

    #[tokio::test]
    async fn stdin_streams_through_and_out() {
        let (host, guest) = tokio::io::duplex(1024);
        tokio::spawn(fake_agent(guest));
        let input = vec![9u8; 300_000];
        let mut out = Vec::new();
        let res = run(host, &req("cat"), &input[..], &mut out, 1024).await.unwrap();
        assert_eq!(res.code, Some(0));
        assert_eq!(out, input);
    }

    #[tokio::test]
    async fn exit_codes_and_stderr_come_back() {
        let (host, guest) = tokio::io::duplex(1024);
        tokio::spawn(fake_agent(guest));
        let mut out = Vec::new();
        let res = run(host, &req("fail"), &b"ignored"[..], &mut out, 4).await.unwrap();
        assert_eq!(res, RunResult { code: Some(3), stderr: b"it b".to_vec(), stdout_cut: false });

        let (host, guest) = tokio::io::duplex(1024);
        tokio::spawn(fake_agent(guest));
        let res = run(host, &req("detach"), &b""[..], &mut out, 4).await.unwrap();
        assert_eq!(res.code, None);
    }

    #[tokio::test]
    async fn a_guest_that_sends_stdout_without_end_is_cut_at_the_limit() {
        // A guest whose root replaced the agent can send frames for ever.
        let (host, guest) = tokio::io::duplex(1 << 16);
        let flood = tokio::spawn(async move {
            let (mut r, mut w) = tokio::io::split(guest);
            let _ = read_frame(&mut r).await;
            let chunk = vec![1u8; MAX_FRAME];
            while write_frame(&mut w, STDOUT, &chunk).await.is_ok() {}
        });
        let mut out = Vec::new();
        let res = run_limited(host, &req("cat"), &b""[..], &mut out, 3 * MAX_FRAME as u64 + 5, 0).await.unwrap();
        assert!(res.stdout_cut);
        assert_eq!(res.code, None);
        assert_eq!(out.len(), 3 * MAX_FRAME + 5);
        // The host closed the connection, so the flood ends.
        tokio::time::timeout(std::time::Duration::from_secs(10), flood).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_closed_agent_or_a_huge_frame_is_an_error() {
        let (host, guest) = tokio::io::duplex(1024);
        drop(guest);
        assert!(run(host, &req("cat"), &b""[..], &mut Vec::new(), 0).await.is_err());

        let (mut a, mut b) = tokio::io::duplex(64);
        b.write_all(&[STDOUT, 0xff, 0xff, 0xff, 0xff]).await.unwrap();
        assert_eq!(read_frame(&mut a).await.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn the_vsock_handshake() {
        let (mut host, mut guest) = tokio::io::duplex(64);
        let fc = tokio::spawn(async move {
            let mut buf = [0u8; 13];
            guest.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"CONNECT 6529\n");
            guest.write_all(b"OK 1073741824\nrest").await.unwrap();
            guest
        });
        vsock_connect(&mut host, DEFAULT_PORT).await.unwrap();
        let mut rest = [0u8; 4];
        host.read_exact(&mut rest).await.unwrap();
        assert_eq!(&rest, b"rest");
        drop(fc.await.unwrap());

        let (mut host, mut guest) = tokio::io::duplex(64);
        guest.write_all(b"FAILURE\n").await.unwrap();
        assert!(vsock_connect(&mut host, DEFAULT_PORT).await.is_err());
    }
}
