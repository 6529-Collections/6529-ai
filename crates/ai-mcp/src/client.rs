//! An MCP client: it connects to one server, over streamable HTTP or as a
//! command whose standard input and output carry the messages, lists the
//! server's tools and calls them.
//!
//! It speaks 2026-07-28 to a server that does, and falls back to a 2025
//! `initialize` otherwise, as the 2026-07-28 versioning rules say: over
//! HTTP, after any answer to `server/discover` that isn't a 2026-07-28
//! result or error; over stdio, after any error. A command gets the whole
//! timeout to answer `server/discover`, since one started through `npx`
//! can take that long to start.
//!
//! Everything a server says is untrusted: its tool names, descriptions,
//! schemas and annotations, and every result. The client checks their
//! shape and size, and the caller decides what to trust. It never follows
//! an instruction in them and never answers a server's request beyond
//! `ping`. Over HTTP the caller's client must not follow redirects, so a
//! token goes only to the address the person gave.
//!
//! A server can repeat the token or a command's environment values back,
//! in an error, its standard error or anything else it sends. The client
//! replaces each such value of [`MIN_SECRET`] characters or more with
//! `[redacted]` in everything it gives the caller, errors included, so it
//! reaches no log, saved state or page. A shorter value would match
//! ordinary words, and is left as it is.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::oneshot;

use crate::rpc::{self, Message, RpcError};
use crate::server::{META_CAPABILITIES, META_CLIENT, META_VERSION};
use crate::sse::SseReader;
use crate::{Era, LEGACY_VERSIONS, MODERN_VERSION};

/// The most tools kept from one server.
pub const MAX_TOOLS: usize = 200;
/// The most characters of a tool's description kept.
pub const MAX_DESCRIPTION: usize = 4000;
/// The most bytes of a tool's input schema, as JSON.
pub const MAX_SCHEMA: usize = 64 << 10;
/// The most bytes of one answer read.
pub const MAX_ANSWER: usize = 8 << 20;
/// The most characters of a call's text kept.
pub const MAX_RESULT: usize = 64 << 10;
/// The most tool entries read from one server's list, kept or left out.
pub const MAX_LISTED: usize = 2000;
/// The most reasons for left-out tools kept; the rest are counted.
pub const MAX_SKIPPED: usize = 20;
/// The last bytes of a command's standard error kept for its errors.
pub const STDERR_TAIL: usize = 1024;
/// The shortest token or environment value the client redacts.
pub const MIN_SECRET: usize = 8;

/// Who the client is, as the server reads it.
#[derive(Clone, Debug)]
pub struct ClientInfo {
    pub name: String,
    pub version: String,
}

/// Where the server is.
#[derive(Clone)]
pub enum Endpoint {
    /// Streamable HTTP at `url`, with `Authorization: Bearer <token>`
    /// when there is one.
    Http { url: String, token: Option<String>, client: reqwest::Client },
    /// A command this computer runs. Its environment holds only `env`
    /// and the few variables programs need to start (see `base_env`).
    Command { program: String, args: Vec<String>, env: Vec<(String, String)>, dir: Option<PathBuf> },
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Endpoint::Http { url, token, .. } => {
                f.debug_struct("Http").field("url", url).field("token", &token.as_ref().map(|_| "[redacted]")).finish()
            }
            Endpoint::Command { program, args, env, dir } => f
                .debug_struct("Command")
                .field("program", program)
                .field("args", args)
                .field("env", &env.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>())
                .field("dir", dir)
                .finish(),
        }
    }
}

/// Why a step failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientError {
    /// The server refused the token, or asked for one.
    Refused(String),
    /// No answer in time.
    Timeout(String),
    /// The server broke the protocol, or answered with an error.
    Protocol(String),
    /// The server can't be reached, or its command didn't start or ended.
    Unreachable(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::Refused(m)
            | ClientError::Timeout(m)
            | ClientError::Protocol(m)
            | ClientError::Unreachable(m) => f.write_str(m),
        }
    }
}

/// A tool a server lists, once its shape passed the checks.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteTool {
    pub name: String,
    pub title: Option<String>,
    pub description: String,
    pub input_schema: Value,
    /// The four hints, as the server gave them: shown, never trusted.
    pub read_only_hint: Option<bool>,
    pub destructive_hint: Option<bool>,
}

/// The tools a server lists, and those left out with the reason.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolList {
    pub tools: Vec<RemoteTool>,
    pub skipped: Vec<String>,
}

/// What a call gave: its content as text, and whether the tool said it
/// failed.
#[derive(Clone, Debug, PartialEq)]
pub struct CallOutcome {
    pub text: String,
    pub is_error: bool,
}

/// A connected server.
pub struct Client {
    transport: Transport,
    era: Era,
    version: String,
    info: ClientInfo,
    next: AtomicU64,
    /// The server's name and version, as it gave them, cut to 200
    /// characters.
    pub server: String,
    /// The server's instructions, cut to 4000 characters. Untrusted text.
    pub instructions: Option<String>,
    /// The token and environment values redacted from what the server says.
    secrets: Vec<String>,
}

/// The values to redact for an endpoint, longest first, so a value that
/// holds another is replaced whole.
fn secrets_of(endpoint: &Endpoint) -> Vec<String> {
    let mut v: Vec<String> = match endpoint {
        Endpoint::Http { token, .. } => token.iter().cloned().collect(),
        Endpoint::Command { env, .. } => env.iter().map(|(_, v)| v.clone()).collect(),
    };
    v.retain(|s| s.chars().count() >= MIN_SECRET);
    v.sort_by_key(|s| std::cmp::Reverse(s.len()));
    v.dedup();
    v
}

/// `text` with every secret replaced by `[redacted]`.
pub fn redact(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for secret in secrets {
        if out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), "[redacted]");
        }
    }
    out
}

fn redact_error(e: ClientError, secrets: &[String]) -> ClientError {
    match e {
        ClientError::Refused(m) => ClientError::Refused(redact(&m, secrets)),
        ClientError::Timeout(m) => ClientError::Timeout(redact(&m, secrets)),
        ClientError::Protocol(m) => ClientError::Protocol(redact(&m, secrets)),
        ClientError::Unreachable(m) => ClientError::Unreachable(redact(&m, secrets)),
    }
}

/// Every string in `v`, keys included, with the secrets replaced.
fn redact_value(v: &mut Value, secrets: &[String]) {
    match v {
        Value::String(s) => {
            if secrets.iter().any(|x| s.contains(x.as_str())) {
                *s = redact(s, secrets);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| redact_value(x, secrets)),
        Value::Object(o) => {
            for (k, mut x) in std::mem::take(o) {
                redact_value(&mut x, secrets);
                o.insert(redact(&k, secrets), x);
            }
        }
        _ => {}
    }
}

enum Transport {
    Http(Http),
    Stdio(Box<Pipes>),
}

struct Http {
    url: String,
    token: Option<String>,
    client: reqwest::Client,
    /// The 2025 session the server gave at `initialize`, if it gave one.
    session: Mutex<Option<String>>,
}

/// An answer to a POST: its status, the session header, and the JSON-RPC
/// message for the request, when one came.
struct Answer {
    status: u16,
    session: Option<String>,
    message: Option<Value>,
}

fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max.saturating_sub(3)).collect();
    t.push_str("...");
    t
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Http {
    async fn post(
        &self,
        message: &Value,
        id: Option<u64>,
        version: Option<&str>,
        timeout: Duration,
    ) -> Result<Answer, ClientError> {
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let mut rb = self
            .client
            .post(&self.url)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-method", method)
            .body(message.to_string());
        if let Some(v) = version {
            rb = rb.header("mcp-protocol-version", v);
        }
        if method == "tools/call" {
            if let Some(name) = message.pointer("/params/name").and_then(Value::as_str) {
                rb = rb.header("mcp-name", name);
            }
        }
        if let Some(t) = &self.token {
            rb = rb.bearer_auth(t);
        }
        if let Some(s) = lock(&self.session).clone() {
            rb = rb.header("mcp-session-id", s);
        }
        let work = async {
            let resp =
                rb.send().await.map_err(|e| ClientError::Unreachable(format!("no answer from the server: {e}")))?;
            let status = resp.status().as_u16();
            let session = resp.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()).map(str::to_string);
            let kind =
                resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
            let message = if status == 202 {
                None
            } else if kind.starts_with("text/event-stream") {
                read_events(resp, id).await?
            } else {
                read_json(resp).await?
            };
            Ok(Answer { status, session, message })
        };
        tokio::time::timeout(timeout, work).await.map_err(|_| {
            ClientError::Timeout(format!("the server didn't answer {method} in {} seconds", timeout.as_secs()))
        })?
    }
}

async fn read_json(mut resp: reqwest::Response) -> Result<Option<Value>, ClientError> {
    let mut bytes = Vec::new();
    while let Some(chunk) =
        resp.chunk().await.map_err(|e| ClientError::Unreachable(format!("the answer broke off: {e}")))?
    {
        if bytes.len() + chunk.len() > MAX_ANSWER {
            return Err(ClientError::Protocol(format!("the server's answer is over {MAX_ANSWER} bytes")));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes).ok())
}

/// Reads a stream until the answer to request `id` comes. Notifications
/// and requests from the server on it are dropped. The whole stream counts
/// against [`MAX_ANSWER`], so a server can't send notifications forever
/// within the request's time.
async fn read_events(mut resp: reqwest::Response, id: Option<u64>) -> Result<Option<Value>, ClientError> {
    let mut reader = SseReader::default();
    let mut read = 0usize;
    let want = id.map(|i| json!(i));
    let mine = |data: &str| -> Option<Value> {
        let v: Value = serde_json::from_str(data).ok()?;
        let answer = v.get("result").is_some() || v.get("error").is_some();
        (answer && want.as_ref().is_none_or(|w| v.get("id") == Some(w))).then_some(v)
    };
    loop {
        let chunk = resp.chunk().await.map_err(|e| ClientError::Unreachable(format!("the stream broke off: {e}")))?;
        let Some(chunk) = chunk else {
            return Ok(reader.finish().and_then(|e| mine(&e.data)));
        };
        read += chunk.len();
        if read > MAX_ANSWER {
            return Err(ClientError::Protocol(format!(
                "the server's stream is over {MAX_ANSWER} bytes without the answer"
            )));
        }
        for e in reader.push(&chunk).map_err(ClientError::Protocol)? {
            if e.event.as_deref().is_none_or(|t| t == "message") {
                if let Some(v) = mine(&e.data) {
                    return Ok(Some(v));
                }
            }
        }
    }
}

/// A server that runs as a command.
struct Pipes {
    stdin: Arc<tokio::sync::Mutex<ChildStdin>>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    alive: Arc<AtomicBool>,
    stderr: Arc<Mutex<Tail>>,
    /// True once the server's standard error has ended.
    stderr_done: tokio::sync::watch::Receiver<bool>,
    _child: Child,
}

/// The last [`STDERR_TAIL`] bytes of a command's standard error, and
/// whether earlier bytes were dropped.
#[derive(Default)]
struct Tail {
    bytes: Vec<u8>,
    cut: bool,
}

impl Tail {
    fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend_from_slice(chunk);
        if self.bytes.len() > STDERR_TAIL {
            let over = self.bytes.len() - STDERR_TAIL;
            self.bytes.drain(..over);
            self.cut = true;
        }
    }

    /// Its last 3 lines, each kept to its last 300 characters.
    fn lines(&self) -> Vec<String> {
        let text = String::from_utf8_lossy(&self.bytes);
        let lines: Vec<String> =
            text.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| last_chars(l, 300)).collect();
        lines[lines.len().saturating_sub(3)..].to_vec()
    }
}

/// The end of `s`, at most `max` characters, with "..." where the rest was.
fn last_chars(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let kept: String = s.chars().skip(n - (max - 3)).collect();
    format!("...{kept}")
}

/// The variables a command gets from the service's own environment: what
/// programs need to find themselves and start, and nothing else.
fn base_env() -> Vec<(String, String)> {
    let names: &[&str] = if cfg!(windows) {
        &[
            "PATH",
            "PATHEXT",
            "SystemRoot",
            "SystemDrive",
            "windir",
            "ComSpec",
            "TEMP",
            "TMP",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "ProgramData",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "HOMEDRIVE",
            "HOMEPATH",
            "USERNAME",
        ]
    } else {
        &["PATH", "HOME", "USER", "LANG", "LC_ALL", "TMPDIR", "SHELL"]
    };
    names.iter().filter_map(|n| std::env::var(n).ok().map(|v| (n.to_string(), v))).collect()
}

/// On Windows a program named without an extension, such as `npx`, is
/// often a `.cmd` file, which `CreateProcess` doesn't look for. This finds
/// it on `PATH` the way a shell does.
fn resolve_program(program: &str) -> String {
    if !cfg!(windows) || std::path::Path::new(program).extension().is_some() || program.contains(['/', '\\']) {
        return program.to_string();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        for ext in ["exe", "cmd", "bat", "com"] {
            let candidate = dir.join(format!("{program}.{ext}"));
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    program.to_string()
}

impl Pipes {
    fn spawn(
        program: &str,
        args: &[String],
        env: &[(String, String)],
        dir: Option<&PathBuf>,
    ) -> Result<Pipes, ClientError> {
        let mut cmd = tokio::process::Command::new(resolve_program(program));
        cmd.args(args)
            .env_clear()
            .envs(base_env())
            .envs(env.iter().cloned())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(d) = dir {
            cmd.current_dir(d);
        }
        let mut child = cmd.spawn().map_err(|e| ClientError::Unreachable(format!("cannot start {program}: {e}")))?;
        let stdin = child.stdin.take().ok_or_else(|| ClientError::Unreachable("no standard input".into()))?;
        let stdout = child.stdout.take().ok_or_else(|| ClientError::Unreachable("no standard output".into()))?;
        let stderr = child.stderr.take();
        let stdin = Arc::new(tokio::sync::Mutex::new(stdin));
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>> = Arc::default();
        let alive = Arc::new(AtomicBool::new(true));
        let tail: Arc<Mutex<Tail>> = Arc::default();
        let (done_tx, stderr_done) = tokio::sync::watch::channel(stderr.is_none());
        if let Some(mut err) = stderr {
            let tail = tail.clone();
            tokio::spawn(async move {
                // Read as it comes, so a line with no end can't grow past the tail.
                let mut buf = [0u8; 4096];
                while let Ok(n) = err.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    lock(&tail).push(&buf[..n]);
                }
                let _ = done_tx.send(true);
            });
        }
        tokio::spawn(read_stdout(stdout, stdin.clone(), pending.clone(), alive.clone()));
        Ok(Pipes { stdin, pending, alive, stderr: tail, stderr_done, _child: child })
    }

    /// Why the server can't answer: its process ended, with the last
    /// lines it wrote to standard error, once they are in.
    async fn ended(&self) -> ClientError {
        let mut done = self.stderr_done.clone();
        let _ = tokio::time::timeout(Duration::from_secs(1), done.wait_for(|d| *d)).await;
        let (lines, dropped) = {
            let t = lock(&self.stderr);
            (t.lines(), t.cut)
        };
        if lines.is_empty() {
            ClientError::Unreachable("the server's process ended".into())
        } else {
            let at_end = if dropped { " at the end" } else { "" };
            ClientError::Unreachable(format!("the server's process ended; it said{at_end}: {}", lines.join(" / ")))
        }
    }

    async fn send(&self, message: &Value) -> Result<(), ClientError> {
        let mut line = message.to_string();
        line.push('\n');
        let mut w = self.stdin.lock().await;
        let sent = match w.write_all(line.as_bytes()).await {
            Ok(()) => w.flush().await,
            Err(e) => Err(e),
        };
        drop(w);
        match sent {
            Ok(()) => Ok(()),
            Err(_) => Err(self.ended().await),
        }
    }

    async fn request(&self, message: &Value, id: u64, timeout: Duration) -> Result<Value, ClientError> {
        if !self.alive.load(Ordering::SeqCst) {
            return Err(self.ended().await);
        }
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id, tx);
        if let Err(e) = self.send(message).await {
            lock(&self.pending).remove(&id);
            return Err(e);
        }
        let method = message.get("method").and_then(Value::as_str).unwrap_or("").to_string();
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(_)) => Err(self.ended().await),
            Err(_) => {
                lock(&self.pending).remove(&id);
                let cancel = rpc::notification(
                    "notifications/cancelled",
                    json!({"requestId": id, "reason": "no answer in time"}),
                );
                let _ = self.send(&cancel).await;
                Err(ClientError::Timeout(format!("the server didn't answer {method} in {} seconds", timeout.as_secs())))
            }
        }
    }
}

/// Reads the server's lines: answers go to the request waiting for them,
/// a `ping` gets its answer, and any other request from the server is
/// refused. A line over [`MAX_ANSWER`] bytes ends the connection.
async fn read_stdout(
    stdout: tokio::process::ChildStdout,
    stdin: Arc<tokio::sync::Mutex<ChildStdin>>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    alive: Arc<AtomicBool>,
) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        line.clear();
        let mut limited = (&mut reader).take(MAX_ANSWER as u64 + 1);
        match limited.read_until(b'\n', &mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) if line.len() > MAX_ANSWER => {
                log::warn!("mcp: a command server sent a line over {MAX_ANSWER} bytes; disconnecting it");
                break;
            }
            Ok(_) => {}
        }
        let Ok(message) = rpc::parse(&line) else { continue };
        match message {
            Message::Response { id, outcome } => {
                let Some(n) = id.as_u64() else { continue };
                if let Some(tx) = lock(&pending).remove(&n) {
                    let v = match outcome {
                        Ok(r) => rpc::result(&id, r),
                        Err(e) => rpc::error(&id, &e),
                    };
                    let _ = tx.send(v);
                }
            }
            Message::Request { id, method, .. } => {
                let answer = if method == "ping" {
                    rpc::result(&id, json!({}))
                } else {
                    rpc::error(
                        &id,
                        &RpcError::new(rpc::METHOD_NOT_FOUND, format!("this client doesn't answer {method}")),
                    )
                };
                let mut text = answer.to_string();
                text.push('\n');
                let mut w = stdin.lock().await;
                let _ = w.write_all(text.as_bytes()).await;
                let _ = w.flush().await;
            }
            Message::Notification { .. } => {}
        }
    }
    alive.store(false, Ordering::SeqCst);
    lock(&pending).clear();
}

/// The result of an answer, or the error it carries.
fn outcome(answer: Value, method: &str) -> Result<Value, ClientError> {
    match rpc::from_value(answer) {
        Ok(Message::Response { outcome: Ok(r), .. }) => Ok(r),
        Ok(Message::Response { outcome: Err(e), .. }) => {
            Err(ClientError::Protocol(format!("the server answered {method} with an error: {}", cut(&e.message, 500))))
        }
        _ => Err(ClientError::Protocol(format!("the server's answer to {method} is not a JSON-RPC answer"))),
    }
}

/// Whether a 400's body is an error only a 2026-07-28 server sends.
fn modern_error(body: Option<&Value>) -> bool {
    let code = body.and_then(|b| b.pointer("/error/code")).and_then(Value::as_i64);
    matches!(code, Some(rpc::HEADER_MISMATCH | rpc::MISSING_CAPABILITY | rpc::UNSUPPORTED_VERSION))
}

impl Client {
    /// Connects, with `timeout` for each step.
    pub async fn connect(endpoint: Endpoint, info: ClientInfo, timeout: Duration) -> Result<Client, ClientError> {
        let secrets = secrets_of(&endpoint);
        Self::connect_to(endpoint, info, timeout, secrets.clone()).await.map_err(|e| redact_error(e, &secrets))
    }

    async fn connect_to(
        endpoint: Endpoint,
        info: ClientInfo,
        timeout: Duration,
        secrets: Vec<String>,
    ) -> Result<Client, ClientError> {
        let transport = match &endpoint {
            Endpoint::Http { url, token, client } => Transport::Http(Http {
                url: url.clone(),
                token: token.clone(),
                client: client.clone(),
                session: Mutex::new(None),
            }),
            Endpoint::Command { program, args, env, dir } => {
                Transport::Stdio(Box::new(Pipes::spawn(program, args, env, dir.as_ref())?))
            }
        };
        let mut client = Client {
            transport,
            era: Era::Modern,
            version: MODERN_VERSION.into(),
            info,
            next: AtomicU64::new(1),
            server: String::new(),
            instructions: None,
            secrets,
        };
        match client.discover(timeout).await {
            Ok(r) => {
                client.take_info(r.pointer("/_meta/io.modelcontextprotocol~1serverInfo"), r.get("instructions"));
                return Ok(client);
            }
            Err(e @ ClientError::Refused(_)) => return Err(e),
            Err(e) => log::debug!(
                "mcp: server/discover didn't work ({}); trying initialize",
                redact_error(e, &client.secrets)
            ),
        }
        if let (Transport::Stdio(s), Endpoint::Command { program, args, env, dir }) = (&client.transport, &endpoint) {
            // A 2025 server may have ended at a request before `initialize`.
            if !s.alive.load(Ordering::SeqCst) {
                client.transport = Transport::Stdio(Box::new(Pipes::spawn(program, args, env, dir.as_ref())?));
            }
        }
        client.initialize(timeout).await?;
        Ok(client)
    }

    fn take_info(&mut self, info: Option<&Value>, instructions: Option<&Value>) {
        if let Some(i) = info {
            let name = i.get("name").and_then(Value::as_str).unwrap_or("");
            let version = i.get("version").and_then(Value::as_str).unwrap_or("");
            self.server = cut(&redact(format!("{name} {version}").trim(), &self.secrets), 200);
        }
        self.instructions = instructions.and_then(Value::as_str).map(|s| cut(&redact(s, &self.secrets), 4000));
    }

    /// The era and version the connection speaks.
    pub fn version(&self) -> (Era, &str) {
        (self.era, &self.version)
    }

    /// Whether the server can still answer: a command's process still runs.
    pub fn is_alive(&self) -> bool {
        match &self.transport {
            Transport::Http(_) => true,
            Transport::Stdio(s) => s.alive.load(Ordering::SeqCst),
        }
    }

    fn meta(&self) -> Value {
        json!({
            META_VERSION: MODERN_VERSION,
            META_CAPABILITIES: {},
            META_CLIENT: {"name": self.info.name, "version": self.info.version},
        })
    }

    async fn discover(&self, timeout: Duration) -> Result<Value, ClientError> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let message = rpc::request(&json!(id), "server/discover", json!({"_meta": self.meta()}));
        let supported = |r: &Value| {
            r.get("supportedVersions")
                .and_then(Value::as_array)
                .is_some_and(|v| v.iter().any(|x| x.as_str() == Some(MODERN_VERSION)))
        };
        match &self.transport {
            Transport::Http(h) => {
                let a = h.post(&message, Some(id), Some(MODERN_VERSION), timeout).await?;
                if a.status == 401 || a.status == 403 {
                    return Err(ClientError::Refused(format!("the server refused the token (HTTP {})", a.status)));
                }
                if a.status == 400 && modern_error(a.message.as_ref()) {
                    return Err(ClientError::Protocol("the server speaks 2026-07-28 and refused the request".into()));
                }
                let r =
                    a.message.ok_or_else(|| ClientError::Protocol(format!("HTTP {} to server/discover", a.status)))?;
                let r = outcome(r, "server/discover")?;
                if supported(&r) {
                    Ok(r)
                } else {
                    Err(ClientError::Protocol("the server doesn't list 2026-07-28".into()))
                }
            }
            Transport::Stdio(s) => {
                let r = outcome(s.request(&message, id, timeout).await?, "server/discover")?;
                if supported(&r) {
                    Ok(r)
                } else {
                    Err(ClientError::Protocol("the server doesn't list 2026-07-28".into()))
                }
            }
        }
    }

    async fn initialize(&mut self, timeout: Duration) -> Result<(), ClientError> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let message = rpc::request(
            &json!(id),
            "initialize",
            json!({
                "protocolVersion": LEGACY_VERSIONS[0],
                "capabilities": {},
                "clientInfo": {"name": self.info.name, "version": self.info.version},
            }),
        );
        let answer = match &self.transport {
            Transport::Http(h) => {
                *lock(&h.session) = None;
                let a = h.post(&message, Some(id), None, timeout).await?;
                if a.status == 401 || a.status == 403 {
                    return Err(ClientError::Refused(format!("the server refused the token (HTTP {})", a.status)));
                }
                if !(200..300).contains(&a.status) {
                    return Err(ClientError::Protocol(format!(
                        "the server answered initialize with HTTP {}",
                        a.status
                    )));
                }
                *lock(&h.session) = a.session;
                a.message.ok_or_else(|| ClientError::Protocol("the server sent no answer to initialize".into()))?
            }
            Transport::Stdio(s) => s.request(&message, id, timeout).await?,
        };
        let r = outcome(answer, "initialize")?;
        let version = r.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
        if !LEGACY_VERSIONS.contains(&version) {
            return Err(ClientError::Protocol(format!(
                "the server speaks MCP {version:?}, and 6529 AI speaks {MODERN_VERSION} and {}",
                LEGACY_VERSIONS.join(", ")
            )));
        }
        self.era = Era::Legacy;
        self.version = version.to_string();
        self.take_info(r.get("serverInfo"), r.get("instructions"));
        let done = rpc::notification("notifications/initialized", json!({}));
        match &self.transport {
            Transport::Http(h) => {
                let a = h.post(&done, None, Some(&self.version), timeout).await?;
                if !(200..300).contains(&a.status) {
                    return Err(ClientError::Protocol(format!(
                        "the server answered notifications/initialized with HTTP {}",
                        a.status
                    )));
                }
            }
            Transport::Stdio(s) => s.send(&done).await?,
        }
        Ok(())
    }

    /// Sends one request and gives its result, with the secrets redacted
    /// from it or from its error.
    pub async fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, ClientError> {
        match self.request_raw(method, params, timeout).await {
            Ok(mut v) => {
                redact_value(&mut v, &self.secrets);
                Ok(v)
            }
            Err(e) => Err(redact_error(e, &self.secrets)),
        }
    }

    async fn request_raw(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, ClientError> {
        let mut params = if params.is_object() { params } else { json!({}) };
        if self.era == Era::Modern {
            params["_meta"] = self.meta();
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let message = rpc::request(&json!(id), method, params);
        let answer = match &self.transport {
            Transport::Http(h) => {
                let a = h.post(&message, Some(id), Some(&self.version), timeout).await?;
                if a.status == 401 || a.status == 403 {
                    return Err(ClientError::Refused(format!("the server refused the token (HTTP {})", a.status)));
                }
                if a.status == 404 && self.era == Era::Legacy && lock(&h.session).is_some() {
                    return Err(ClientError::Unreachable("the server ended the session; connect again".into()));
                }
                match a.message {
                    Some(m) => m,
                    None => {
                        return Err(ClientError::Protocol(format!(
                            "HTTP {} with no JSON-RPC answer to {method}",
                            a.status
                        )))
                    }
                }
            }
            Transport::Stdio(s) => s.request(&message, id, timeout).await?,
        };
        outcome(answer, method)
    }

    /// Every tool the server lists, page by page, up to [`MAX_TOOLS`] kept
    /// of [`MAX_LISTED`] read. At most [`MAX_SKIPPED`] reasons for the tools
    /// left out are kept, and a last line counts the rest.
    pub async fn list_tools(&self, timeout: Duration) -> Result<ToolList, ClientError> {
        let mut list = ToolList::default();
        let mut skipped = Skipped::default();
        let mut names = HashSet::new();
        let mut cursor: Option<String> = None;
        let mut read = 0usize;
        let mut pages = 0;
        loop {
            if pages == 20 {
                skipped.note("the server's list goes on past 20 pages; the rest are left out".into());
                break;
            }
            pages += 1;
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let r = self.request("tools/list", params, timeout).await?;
            let tools = r
                .get("tools")
                .and_then(Value::as_array)
                .ok_or_else(|| ClientError::Protocol("the server's tools/list answer has no list of tools".into()))?;
            for t in tools {
                if list.tools.len() >= MAX_TOOLS {
                    skipped.note(format!("the server lists more than {MAX_TOOLS} tools; the rest are left out"));
                    list.skipped = skipped.finish();
                    return Ok(list);
                }
                if read == MAX_LISTED {
                    skipped.note(format!("the server lists more than {MAX_LISTED} entries; the rest aren't read"));
                    list.skipped = skipped.finish();
                    return Ok(list);
                }
                read += 1;
                match check_tool(t) {
                    Ok(tool) if names.insert(tool.name.clone()) => list.tools.push(tool),
                    Ok(tool) => skipped.note(format!("{}: listed twice", tool.name)),
                    Err(why) => skipped.note(why),
                }
            }
            cursor = r.get("nextCursor").and_then(Value::as_str).filter(|c| !c.is_empty()).map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        list.skipped = skipped.finish();
        Ok(list)
    }

    /// Calls a tool, and gives its content as text.
    pub async fn call_tool(&self, name: &str, arguments: Value, timeout: Duration) -> Result<CallOutcome, ClientError> {
        let r = self.request("tools/call", json!({"name": name, "arguments": arguments}), timeout).await?;
        read_call(&r)
    }
}

/// The reasons tools were left out: the first [`MAX_SKIPPED`], each cut
/// to 300 characters, and a count of the rest.
#[derive(Default)]
struct Skipped {
    kept: Vec<String>,
    more: usize,
}

impl Skipped {
    fn note(&mut self, why: String) {
        if self.kept.len() < MAX_SKIPPED {
            self.kept.push(cut(&why, 300));
        } else {
            self.more += 1;
        }
    }

    fn finish(mut self) -> Vec<String> {
        if self.more > 0 {
            self.kept.push(format!("{} more left out", self.more));
        }
        self.kept
    }
}

/// A tool's name as MCP asks for it: 1 to 128 of `A-Z a-z 0-9 _ - .`.
pub fn name_ok(name: &str) -> bool {
    (1..=128).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}

/// Checks one tool from `tools/list`, or says why it is left out.
fn check_tool(t: &Value) -> Result<RemoteTool, String> {
    let name = t.get("name").and_then(Value::as_str).unwrap_or("");
    if !name_ok(name) {
        return Err(format!("{:?}: a tool's name is 1 to 128 letters, digits, _, - and .", cut(name, 60)));
    }
    let schema = t.get("inputSchema").cloned().unwrap_or(Value::Null);
    if schema.get("type").and_then(Value::as_str) != Some("object") {
        return Err(format!("{name}: its inputSchema isn't a JSON Schema of type object"));
    }
    if schema.to_string().len() > MAX_SCHEMA {
        return Err(format!("{name}: its inputSchema is over {MAX_SCHEMA} bytes"));
    }
    let hint = |k: &str| t.get("annotations").and_then(|a| a.get(k)).and_then(Value::as_bool);
    let title = t
        .get("title")
        .or_else(|| t.get("annotations").and_then(|a| a.get("title")))
        .and_then(Value::as_str)
        .map(|s| cut(s, 200));
    Ok(RemoteTool {
        name: name.to_string(),
        title,
        description: cut(t.get("description").and_then(Value::as_str).unwrap_or(""), MAX_DESCRIPTION),
        input_schema: schema,
        read_only_hint: hint("readOnlyHint"),
        destructive_hint: hint("destructiveHint"),
    })
}

/// A call's result as text: text blocks as they are, other content named
/// and left out, and the structured result when nothing else came.
pub fn read_call(r: &Value) -> Result<CallOutcome, ClientError> {
    match r.get("resultType").and_then(Value::as_str) {
        None | Some("complete") => {}
        Some("input_required") => {
            return Err(ClientError::Protocol("the tool asked for more input, which 6529 AI can't give it".into()))
        }
        Some(other) => return Err(ClientError::Protocol(format!("the server's result type {other:?} is unknown"))),
    }
    let is_error = r.get("isError").and_then(Value::as_bool).unwrap_or(false);
    let mut parts: Vec<String> = Vec::new();
    for c in r.get("content").and_then(Value::as_array).into_iter().flatten() {
        let kind = c.get("type").and_then(Value::as_str).unwrap_or("");
        let s = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("");
        match kind {
            "text" => parts.push(s("text").to_string()),
            "image" | "audio" => parts.push(format!("[{kind} of type {}, left out]", cut(s("mimeType"), 80))),
            "resource_link" => parts.push(format!("[a link to {} ({})]", cut(s("uri"), 300), cut(s("name"), 100))),
            "resource" => {
                let res = c.get("resource").cloned().unwrap_or(Value::Null);
                let uri = res.get("uri").and_then(Value::as_str).unwrap_or("");
                match res.get("text").and_then(Value::as_str) {
                    Some(text) => parts.push(format!("{}:\n{text}", cut(uri, 300))),
                    None => parts.push(format!("[the contents of {}, not text, left out]", cut(uri, 300))),
                }
            }
            other => parts.push(format!("[content of type {:?}, left out]", cut(other, 40))),
        }
    }
    if parts.is_empty() {
        if let Some(s) = r.get("structuredContent") {
            parts.push(serde_json::to_string_pretty(s).unwrap_or_default());
        }
    }
    let text = parts.join("\n\n");
    let text = if text.chars().count() > MAX_RESULT {
        format!(
            "{}\n[... the rest, past {MAX_RESULT} characters, is left out]",
            text.chars().take(MAX_RESULT).collect::<String>()
        )
    } else {
        text
    };
    Ok(CallOutcome { text, is_error })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_with_bad_names_or_schemas_are_left_out_with_the_reason() {
        let ok = json!({"name": "get_weather", "description": "d", "inputSchema": {"type": "object"},
            "annotations": {"readOnlyHint": true, "title": "Weather"}});
        let t = check_tool(&ok).unwrap();
        assert_eq!(
            (t.name.as_str(), t.title.as_deref(), t.read_only_hint),
            ("get_weather", Some("Weather"), Some(true))
        );
        assert!(check_tool(&json!({"name": "bad name", "inputSchema": {"type": "object"}}))
            .unwrap_err()
            .contains("bad name"));
        assert!(check_tool(&json!({"name": "", "inputSchema": {"type": "object"}})).is_err());
        assert!(check_tool(&json!({"name": "x".repeat(129), "inputSchema": {"type": "object"}})).is_err());
        assert!(check_tool(&json!({"name": "a", "inputSchema": {"type": "string"}})).unwrap_err().contains("object"));
        assert!(check_tool(&json!({"name": "a"})).is_err());
        let huge = json!({"name": "a", "inputSchema": {"type": "object", "description": "x".repeat(MAX_SCHEMA)}});
        assert!(check_tool(&huge).unwrap_err().contains("over"));
        let long = json!({"name": "a", "description": "y".repeat(10_000), "inputSchema": {"type": "object"}});
        assert_eq!(check_tool(&long).unwrap().description.chars().count(), MAX_DESCRIPTION);
    }

    #[test]
    fn call_results_become_text() {
        let r = json!({"content": [
            {"type": "text", "text": "hello"},
            {"type": "image", "data": "AAAA", "mimeType": "image/png"},
            {"type": "resource_link", "uri": "file:///x", "name": "x"},
            {"type": "resource", "resource": {"uri": "file:///y", "text": "why"}},
            {"type": "resource", "resource": {"uri": "file:///z", "blob": "AAAA"}}
        ], "isError": true});
        let o = read_call(&r).unwrap();
        assert!(o.is_error);
        assert!(o.text.starts_with("hello\n\n[image of type image/png, left out]"), "{}", o.text);
        assert!(o.text.contains("file:///y:\nwhy"));
        assert!(o.text.contains("[the contents of file:///z, not text, left out]"));
        let s = read_call(&json!({"resultType": "complete", "content": [], "structuredContent": {"t": 21}})).unwrap();
        assert!(s.text.contains("\"t\": 21") && !s.is_error);
        assert!(read_call(&json!({"resultType": "input_required"})).is_err());
        let big = read_call(&json!({"content": [{"type": "text", "text": "z".repeat(MAX_RESULT + 10)}]})).unwrap();
        assert!(big.text.ends_with("is left out]"));
    }

    #[test]
    fn a_token_never_shows_in_debug_output() {
        let e = Endpoint::Http {
            url: "https://example.com/mcp".into(),
            token: Some("secret-token-123".into()),
            client: reqwest::Client::new(),
        };
        assert!(!format!("{e:?}").contains("secret-token-123"));
        let c = Endpoint::Command {
            program: "x".into(),
            args: vec![],
            env: vec![("API_KEY".into(), "secret-env-456".into())],
            dir: None,
        };
        let shown = format!("{c:?}");
        assert!(shown.contains("API_KEY") && !shown.contains("secret-env-456"), "{shown}");
    }

    #[test]
    fn secrets_are_redacted_from_text_errors_and_json() {
        let e = Endpoint::Command {
            program: "x".into(),
            args: vec![],
            env: vec![
                ("SHORT".into(), "abc".into()),
                ("KEY".into(), "sk-live-123456".into()),
                ("LONG".into(), "sk-live-1234567890".into()),
            ],
            dir: None,
        };
        let s = secrets_of(&e);
        assert_eq!(s, ["sk-live-1234567890", "sk-live-123456"], "longest first, short values left");
        assert_eq!(redact("key sk-live-1234567890 and sk-live-123456, abc", &s), "key [redacted] and [redacted], abc");
        let err = redact_error(ClientError::Protocol("echo: sk-live-123456".into()), &s);
        assert_eq!(err, ClientError::Protocol("echo: [redacted]".into()));
        let mut v = json!({"a": ["sk-live-123456"], "sk-live-123456": {"b": "x sk-live-123456"}, "n": 1});
        redact_value(&mut v, &s);
        assert_eq!(v, json!({"a": ["[redacted]"], "[redacted]": {"b": "x [redacted]"}, "n": 1}));
        let none = Endpoint::Http { url: "https://a.example/".into(), token: None, client: reqwest::Client::new() };
        assert!(secrets_of(&none).is_empty());
    }

    #[test]
    fn only_the_tail_of_standard_error_is_kept() {
        let mut t = Tail::default();
        t.push(b"first line\n");
        assert_eq!((t.lines(), t.cut), (vec!["first line".to_string()], false));
        t.push(&vec![b'x'; 5000]);
        t.push(b"\nlast words");
        assert!(t.bytes.len() <= STDERR_TAIL && t.cut);
        let lines = t.lines();
        assert_eq!(lines.last().map(String::as_str), Some("last words"));
        assert!(lines.iter().all(|l| l.chars().count() <= 300), "{lines:?}");
    }

    #[test]
    fn left_out_tools_keep_a_sample_and_a_count() {
        let mut s = Skipped::default();
        for n in 0..(MAX_SKIPPED + 5) {
            s.note(format!("tool {n}: {}", "y".repeat(1000)));
        }
        let kept = s.finish();
        assert_eq!(kept.len(), MAX_SKIPPED + 1);
        assert!(kept[0].chars().count() <= 300);
        assert_eq!(kept.last().unwrap(), "5 more left out");
    }

    #[test]
    fn modern_errors_are_told_from_others() {
        assert!(modern_error(Some(&json!({"error": {"code": -32022}}))));
        assert!(!modern_error(Some(&json!({"error": {"code": -32600}}))));
        assert!(!modern_error(None));
    }
}
