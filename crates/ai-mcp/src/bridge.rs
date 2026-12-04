//! The command line's stdio bridge. An MCP client that starts servers as
//! commands, such as Claude Desktop, runs `6529-ai-cli mcp`; the bridge
//! sends each line of its standard input to the service's `/mcp` as one
//! POST with an app key, and writes each JSON-RPC message that comes back
//! to standard output, one per line.
//!
//! It adds the headers a client over HTTP sends: `MCP-Protocol-Version`
//! from the message's `_meta`, or from the answer to `initialize` for a
//! 2025 client, and `Mcp-Method` and `Mcp-Name` from the message. Requests
//! run at once, each on its own, so a call waiting for the person's yes
//! doesn't hold up the others. Diagnostics go to standard error, and never
//! the key.

use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::rpc::{self, RpcError};
use crate::server::META_VERSION;
use crate::sse::SseReader;

/// The longest line read from standard input.
pub const MAX_LINE: usize = 16 << 20;

/// Where the bridge sends the messages.
#[derive(Clone)]
pub struct Target {
    /// The service's MCP endpoint, such as `http://127.0.0.1:8000/mcp`.
    pub url: String,
    /// An app key with the MCP scope.
    pub key: String,
    /// Sends to loopback: no proxy, no redirects.
    pub client: reqwest::Client,
}

/// Bridges until standard input ends and every request has its answer.
pub async fn run<R, W>(input: R, output: W, target: Target) -> Result<(), String>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (tx, mut rx) = mpsc::channel::<Value>(64);
    let writer = tokio::spawn(async move {
        let mut output = output;
        while let Some(v) = rx.recv().await {
            let mut line = v.to_string();
            line.push('\n');
            if output.write_all(line.as_bytes()).await.is_err() || output.flush().await.is_err() {
                return;
            }
        }
    });
    let version: Arc<Mutex<Option<String>>> = Arc::default();
    let mut tasks = Vec::new();
    let mut input = input;
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = (&mut input)
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|e| format!("cannot read standard input: {e}"))?;
        if n == 0 {
            break;
        }
        if line.len() > MAX_LINE {
            return Err(format!("a line on standard input is over {MAX_LINE} bytes"));
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(e) => {
                let e = RpcError::new(rpc::PARSE_ERROR, format!("the line is not JSON: {e}"));
                let _ = tx.send(rpc::error(&Value::Null, &e)).await;
                continue;
            }
        };
        let (tx, target, version) = (tx.clone(), target.clone(), version.clone());
        tasks.push(tokio::spawn(async move { forward(message, &target, &version, &tx).await }));
    }
    for t in tasks {
        let _ = t.await;
    }
    drop(tx);
    let _ = writer.await;
    Ok(())
}

/// Sends one message on, and its answers back.
async fn forward(message: Value, target: &Target, version: &Mutex<Option<String>>, tx: &mpsc::Sender<Value>) {
    let method = message.get("method").and_then(Value::as_str).unwrap_or("").to_string();
    let id = message.get("id").cloned().filter(|_| !method.is_empty());
    let header = message
        .pointer("/params/_meta")
        .and_then(|m| m.get(META_VERSION))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| if method == "initialize" { None } else { version.lock().ok().and_then(|v| v.clone()) });
    let mut rb = target
        .client
        .post(&target.url)
        .bearer_auth(&target.key)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .body(message.to_string());
    if let Some(v) = &header {
        rb = rb.header("mcp-protocol-version", v);
    }
    if !method.is_empty() {
        rb = rb.header("mcp-method", &method);
    }
    if method == "tools/call" {
        if let Some(name) = message.pointer("/params/name").and_then(Value::as_str) {
            rb = rb.header("mcp-name", name);
        }
    }
    let fail = |why: String| async {
        eprintln!("6529-ai-cli mcp: {method}: {why}");
        if let Some(id) = &id {
            let _ = tx.send(rpc::error(id, &RpcError::new(rpc::INTERNAL_ERROR, why))).await;
        }
    };
    let resp = match rb.send().await {
        Ok(r) => r,
        Err(e) => {
            return fail(format!("6529 AI didn't answer at {}: {e}; check that it is running", target.url)).await;
        }
    };
    let status = resp.status().as_u16();
    if status == 202 {
        return;
    }
    let kind = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let mut messages = Vec::new();
    if kind.starts_with("text/event-stream") {
        let mut reader = SseReader::default();
        let mut resp = resp;
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => match reader.push(&chunk) {
                    Ok(events) => {
                        for e in events {
                            if let Ok(v) = serde_json::from_str::<Value>(&e.data) {
                                if !send_on(v, &method, version, tx).await {
                                    return;
                                }
                            }
                        }
                    }
                    Err(e) => return fail(e).await,
                },
                Ok(None) => break,
                Err(e) => return fail(format!("the answer broke off: {e}")).await,
            }
        }
        if let Some(e) = reader.finish() {
            if let Ok(v) = serde_json::from_str::<Value>(&e.data) {
                send_on(v, &method, version, tx).await;
            }
        }
        return;
    }
    let body = match resp.bytes().await {
        Ok(b) => b,
        Err(e) => return fail(format!("the answer broke off: {e}")).await,
    };
    match serde_json::from_slice::<Value>(&body) {
        Ok(v) if is_jsonrpc(&v) => messages.push(v),
        Ok(v) => {
            let said = v.pointer("/error/message").and_then(Value::as_str).unwrap_or("no reason given");
            return fail(format!("6529 AI answered HTTP {status}: {said}")).await;
        }
        Err(_) => return fail(format!("6529 AI answered HTTP {status} with no JSON")).await,
    }
    for m in messages {
        send_on(m, &method, version, tx).await;
    }
}

/// Whether `v` is a JSON-RPC 2.0 message, the only thing the client gets.
fn is_jsonrpc(v: &Value) -> bool {
    v.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
}

/// Writes one JSON-RPC message out, and keeps the version an `initialize`
/// answer names. Anything else is dropped, with a line on standard error.
/// False once standard output is gone.
async fn send_on(v: Value, method: &str, version: &Mutex<Option<String>>, tx: &mpsc::Sender<Value>) -> bool {
    if !is_jsonrpc(&v) {
        eprintln!("6529-ai-cli mcp: {method}: dropped an event that isn't a JSON-RPC message");
        return true;
    }
    if method == "initialize" {
        if let Some(agreed) = v.pointer("/result/protocolVersion").and_then(Value::as_str) {
            if let Ok(mut held) = version.lock() {
                *held = Some(agreed.to_string());
            }
        }
    }
    tx.send(v).await.is_ok()
}
