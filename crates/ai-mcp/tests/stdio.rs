//! The client against servers that run as commands. The stand-in server
//! is this test program itself, started again with `AI_MCP_FAKE` set,
//! which makes `stand_in_server` speak MCP on standard input and output
//! in one of seven ways. Lines libtest prints around it aren't JSON-RPC,
//! and the client skips them.

use std::io::{BufRead, Write};
use std::time::Duration;

use ai_mcp::client::{Client, ClientError, ClientInfo, Endpoint};
use ai_mcp::{Era, MODERN_VERSION};
use serde_json::{json, Value};

const WAIT: Duration = Duration::from_secs(20);

fn send_line(line: &str) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{line}").unwrap();
    out.flush().unwrap();
}

fn send(v: Value) {
    send_line(&v.to_string());
}

fn answer(id: &Value, result: Value) {
    send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
}

fn tool(name: &str) -> Value {
    json!({"name": name, "description": format!("the {name} tool"), "inputSchema": {"type": "object"}})
}

/// The stand-in server, when `AI_MCP_FAKE` names a way to behave; else
/// a test that does nothing.
#[test]
fn stand_in_server() {
    let Ok(mode) = std::env::var("AI_MCP_FAKE") else { return };
    eprintln!("stand-in server starting as {mode}");
    // libtest has printed "test stand_in_server ... " with no newline;
    // ending that line keeps the first answer on a line of its own.
    send_line("");
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    while let Some(Ok(line)) = lines.next() {
        let Ok(m) = serde_json::from_str::<Value>(&line) else { continue };
        let id = m.get("id").cloned().unwrap_or(Value::Null);
        let method = m.get("method").and_then(Value::as_str).unwrap_or("").to_string();
        if mode == "dies" {
            eprintln!("boom: this server stops at its first message");
            std::process::exit(3);
        }
        if mode == "leaks" {
            let secret = std::env::var("FAKE_SECRET").unwrap_or_default();
            eprintln!("cannot sign in with {secret}");
            std::process::exit(3);
        }
        if mode == "floods" {
            // Over a megabyte on one line, then its end.
            let mut err = std::io::stderr().lock();
            err.write_all(&vec![b'x'; 2 << 20]).unwrap();
            err.write_all(b" END OF THE LINE").unwrap();
            err.flush().unwrap();
            std::process::exit(3);
        }
        if mode == "many" && method == "tools/list" {
            let bad: Vec<Value> = (0..5000)
                .map(|n| json!({"name": format!("bad name {n}"), "inputSchema": {"type": "object"}}))
                .collect();
            answer(&id, json!({"tools": bad}));
            continue;
        }
        let modern = mode == "modern";
        if modern && !method.starts_with("notifications/") {
            assert_eq!(
                m.pointer("/params/_meta/io.modelcontextprotocol~1protocolVersion"),
                Some(&json!(MODERN_VERSION))
            );
        }
        match method.as_str() {
            "server/discover" if modern => answer(
                &id,
                json!({"resultType": "complete", "supportedVersions": [MODERN_VERSION], "capabilities": {"tools": {}},
                    "_meta": {"io.modelcontextprotocol/serverInfo": {"name": "modern-stand-in", "version": "2"}},
                    "instructions": "Be brief."}),
            ),
            "server/discover" => {
                send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}}))
            }
            "initialize" => answer(
                &id,
                json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                    "serverInfo": {"name": "legacy-stand-in", "version": "1"}}),
            ),
            "tools/list" if m.pointer("/params/cursor").is_none() => answer(
                &id,
                json!({"tools": [tool("echo"), {"name": "no spaces allowed", "inputSchema": {"type": "object"}}], "nextCursor": "p2"}),
            ),
            "tools/list" => answer(&id, json!({"tools": [tool("slow"), tool("echo")]})),
            "tools/call" => {
                let name = m.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
                if name == "slow" {
                    continue;
                }
                // The server asks the client something first.
                send(json!({"jsonrpc": "2.0", "id": "srv-1", "method": "ping"}));
                send(
                    json!({"jsonrpc": "2.0", "method": "notifications/message", "params": {"level": "info", "data": "x"}}),
                );
                let reply: Value = loop {
                    let Some(Ok(l)) = lines.next() else { std::process::exit(4) };
                    if let Ok(v) = serde_json::from_str::<Value>(&l) {
                        if v.get("id") == Some(&json!("srv-1")) {
                            break v;
                        }
                    }
                };
                let pong = reply.get("result") == Some(&json!({}));
                let said = m.pointer("/params/arguments/text").and_then(Value::as_str).unwrap_or("");
                answer(
                    &id,
                    json!({"content": [{"type": "text", "text": format!("echo: {said}; ping answered: {pong}")}], "isError": modern}),
                );
            }
            _ if method.starts_with("notifications/") => {}
            _ => send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}})),
        }
    }
    std::process::exit(0);
}

fn stand_in(mode: &str) -> Endpoint {
    with_env(mode, &[])
}

fn with_env(mode: &str, more: &[(&str, &str)]) -> Endpoint {
    let mut env = vec![("AI_MCP_FAKE".to_string(), mode.to_string())];
    env.extend(more.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    Endpoint::Command {
        program: std::env::current_exe().unwrap().to_string_lossy().into_owned(),
        args: vec!["--exact".into(), "stand_in_server".into(), "--nocapture".into(), "--test-threads=1".into()],
        env,
        dir: None,
    }
}

fn info() -> ClientInfo {
    ClientInfo { name: "ai-mcp-tests".into(), version: "0".into() }
}

#[tokio::test]
async fn a_2025_server_is_initialized_after_discover_fails_and_its_tools_are_listed_and_called() {
    let c = Client::connect(stand_in("legacy"), info(), WAIT).await.unwrap();
    assert_eq!(c.version(), (Era::Legacy, "2025-06-18"));
    assert_eq!(c.server, "legacy-stand-in 1");
    let list = c.list_tools(WAIT).await.unwrap();
    let names: Vec<&str> = list.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["echo", "slow"]);
    assert_eq!(list.skipped.len(), 2, "{:?}", list.skipped);
    assert!(list.skipped.iter().any(|s| s.contains("no spaces allowed")));
    assert!(list.skipped.iter().any(|s| s.contains("listed twice")));
    let out = c.call_tool("echo", json!({"text": "hi"}), WAIT).await.unwrap();
    assert_eq!(out.text, "echo: hi; ping answered: true");
    assert!(!out.is_error);
}

#[tokio::test]
async fn a_2026_server_is_found_by_discover_and_every_request_carries_its_meta() {
    let c = Client::connect(stand_in("modern"), info(), WAIT).await.unwrap();
    assert_eq!(c.version(), (Era::Modern, MODERN_VERSION));
    assert_eq!(c.server, "modern-stand-in 2");
    assert_eq!(c.instructions.as_deref(), Some("Be brief."));
    assert_eq!(c.list_tools(WAIT).await.unwrap().tools.len(), 2);
    let out = c.call_tool("echo", json!({"text": "x"}), WAIT).await.unwrap();
    assert!(out.is_error, "the stand-in marks its 2026 answers as errors");
}

#[tokio::test]
async fn a_server_that_ends_says_why_and_a_silent_call_times_out() {
    match Client::connect(stand_in("dies"), info(), WAIT).await {
        Err(ClientError::Unreachable(m)) => assert!(m.contains("boom"), "{m}"),
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("connected to a server that died"),
    }
    let c = Client::connect(stand_in("legacy"), info(), WAIT).await.unwrap();
    match c.call_tool("slow", json!({}), Duration::from_secs(1)).await {
        Err(ClientError::Timeout(m)) => assert!(m.contains("tools/call"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert!(c.is_alive());
    let out = c.call_tool("echo", json!({"text": "after"}), WAIT).await.unwrap();
    assert!(out.text.starts_with("echo: after"));
}

#[tokio::test]
async fn an_environment_value_the_server_repeats_is_redacted_from_its_error() {
    let secret = "sk-test-secret-0123456789";
    match Client::connect(with_env("leaks", &[("FAKE_SECRET", secret)]), info(), WAIT).await {
        Err(ClientError::Unreachable(m)) => {
            assert!(m.contains("cannot sign in with [redacted]"), "{m}");
            assert!(!m.contains(secret), "{m}");
        }
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("connected to a server that died"),
    }
}

#[tokio::test]
async fn a_flood_on_standard_error_keeps_only_its_end() {
    match Client::connect(stand_in("floods"), info(), WAIT).await {
        Err(ClientError::Unreachable(m)) => {
            assert!(m.ends_with("END OF THE LINE"), "{}", &m[m.len().saturating_sub(80)..]);
            assert!(m.len() < 1000, "the error holds {} bytes", m.len());
            assert!(m.contains("it said at the end"), "{}", &m[..80]);
        }
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("connected to a server that died"),
    }
}

#[tokio::test]
async fn a_list_of_thousands_of_bad_tools_keeps_a_sample_of_the_reasons() {
    let c = Client::connect(stand_in("many"), info(), WAIT).await.unwrap();
    let list = c.list_tools(WAIT).await.unwrap();
    assert!(list.tools.is_empty());
    assert_eq!(list.skipped.len(), ai_mcp::client::MAX_SKIPPED + 1, "{:?}", list.skipped.last());
    assert_eq!(list.skipped.last().unwrap(), "1981 more left out");
}

#[tokio::test]
async fn a_command_that_isnt_there_is_unreachable() {
    let e = Endpoint::Command { program: "no-such-program-6529".into(), args: vec![], env: vec![], dir: None };
    assert!(matches!(Client::connect(e, info(), WAIT).await, Err(ClientError::Unreachable(_))));
}
