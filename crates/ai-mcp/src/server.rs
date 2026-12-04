//! What an MCP server over streamable HTTP checks before it runs a
//! request, and the results it answers with. The HTTP server itself is
//! the caller's: this module reads a POST's headers and body, and says
//! which status and JSON-RPC error to refuse it with.
//!
//! The server keeps no sessions in either era. A 2026-07-28 request
//! carries its version and the client's capabilities in its own `_meta`,
//! and `server/discover` answers what an `initialize` used to. A 2025
//! client opens with `initialize`, and the server answers it without
//! minting an `Mcp-Session-Id`, which those versions allow.

use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::rpc::{self, Message, RpcError};
use crate::{Era, LEGACY_VERSIONS, MODERN_VERSION};

/// `_meta` keys of 2026-07-28.
pub const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
pub const META_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
pub const META_CLIENT: &str = "io.modelcontextprotocol/clientInfo";
pub const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";

/// The headers of a POST that matter here, as text.
#[derive(Clone, Debug, Default)]
pub struct Post<'a> {
    pub accept: Option<&'a str>,
    pub content_type: Option<&'a str>,
    pub protocol_version: Option<&'a str>,
    pub mcp_method: Option<&'a str>,
    pub mcp_name: Option<&'a str>,
    pub body: &'a [u8],
}

/// A POST that passed the checks.
#[derive(Clone, Debug, PartialEq)]
pub enum Accepted {
    /// A notification, or a response to nothing this server asked: the
    /// answer is HTTP 202 with no body.
    Notice { method: Option<String> },
    /// A request to run and answer.
    Request(Request),
}

/// A request to run.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub id: Value,
    pub method: String,
    pub params: Value,
    pub era: Era,
    /// The version the request speaks; for `initialize`, the one the
    /// answer names.
    pub version: String,
    /// `_meta.progressToken`, when the client wants progress.
    pub progress: Option<Value>,
    /// Whether the client takes `text/event-stream`.
    pub streams: bool,
}

impl Request {
    /// The tool a `tools/call` names.
    pub fn tool_name(&self) -> Option<&str> {
        self.params.get("name").and_then(Value::as_str)
    }

    /// A `tools/call`'s arguments: an object, or an empty one when left out.
    pub fn tool_arguments(&self) -> Result<Map<String, Value>, RpcError> {
        match self.params.get("arguments") {
            None | Some(Value::Null) => Ok(Map::new()),
            Some(Value::Object(o)) => Ok(o.clone()),
            Some(_) => Err(RpcError::new(rpc::INVALID_PARAMS, "arguments must be an object")),
        }
    }
}

/// A refusal: the HTTP status, and the JSON-RPC error body.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    pub status: u16,
    pub body: Value,
}

impl Refusal {
    fn new(status: u16, id: &Value, e: RpcError) -> Refusal {
        Refusal { status, body: rpc::error(id, &e) }
    }
}

/// Every version this server speaks, newest first.
pub fn supported_versions() -> Vec<&'static str> {
    let mut v = vec![MODERN_VERSION];
    v.extend(LEGACY_VERSIONS);
    v
}

/// The version an `initialize` answer names: the client's when this
/// server speaks it, else the newest 2025 one, which the client may then
/// refuse.
pub fn legacy_version_for(asked: Option<&str>) -> &'static str {
    LEGACY_VERSIONS.iter().find(|v| Some(**v) == asked).copied().unwrap_or(LEGACY_VERSIONS[0])
}

fn unsupported(id: &Value, asked: &str) -> Refusal {
    let e = RpcError::new(rpc::UNSUPPORTED_VERSION, "Unsupported protocol version")
        .with_data(json!({"supported": supported_versions(), "requested": asked}));
    Refusal::new(400, id, e)
}

fn mismatch(id: &Value, what: String) -> Refusal {
    Refusal::new(400, id, RpcError::new(rpc::HEADER_MISMATCH, what))
}

fn is_json(content_type: Option<&str>) -> bool {
    content_type.is_none_or(|c| c.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/json"))
}

/// Checks a POST to the MCP endpoint and reads its message.
///
/// A request without `MCP-Protocol-Version` and without a 2026-07-28
/// `_meta` counts as 2025-03-26, as the 2026-07-28 transport allows for
/// older clients; an `initialize` needs no header in any version.
pub fn read_post(post: &Post<'_>) -> Result<Accepted, Refusal> {
    if !is_json(post.content_type) {
        return Err(Refusal::new(
            415,
            &Value::Null,
            RpcError::new(rpc::INVALID_REQUEST, "send the message as Content-Type: application/json"),
        ));
    }
    let message = rpc::parse(post.body).map_err(|e| Refusal::new(400, &Value::Null, e))?;
    let streams = post.accept.is_some_and(|a| a.to_ascii_lowercase().contains("text/event-stream"));
    let (id, method, params) = match message {
        Message::Notification { method, .. } => return Ok(Accepted::Notice { method: Some(method) }),
        Message::Response { .. } => return Ok(Accepted::Notice { method: None }),
        Message::Request { id, method, params } => (id, method, params),
    };
    let meta = params.get("_meta").cloned().unwrap_or(Value::Null);
    let progress = meta.get("progressToken").filter(|t| t.is_string() || t.is_i64() || t.is_u64()).cloned();
    let header = post.protocol_version.map(str::trim).filter(|h| !h.is_empty());
    let meta_version = meta.get(META_VERSION).and_then(Value::as_str);

    if method == "initialize" {
        let asked = params.get("protocolVersion").and_then(Value::as_str);
        let version = legacy_version_for(asked).to_string();
        return Ok(Accepted::Request(Request { id, method, params, era: Era::Legacy, version, progress, streams }));
    }

    let version = match (header, meta_version) {
        (None, None) => "2025-03-26".to_string(),
        (None, Some(m)) => {
            return Err(mismatch(&id, format!("MCP-Protocol-Version is missing; the body's _meta names {m}")))
        }
        (Some(h), _) if !supported_versions().contains(&h) => return Err(unsupported(&id, h)),
        (Some(h), _) => h.to_string(),
    };
    if version != MODERN_VERSION {
        return Ok(Accepted::Request(Request { id, method, params, era: Era::Legacy, version, progress, streams }));
    }

    // 2026-07-28: the headers repeat the body, and the body carries its
    // version and the client's capabilities.
    if meta_version != Some(MODERN_VERSION) {
        return Err(mismatch(
            &id,
            format!(
                "MCP-Protocol-Version is {version}, and the body's _meta names {}",
                meta_version.unwrap_or("no version")
            ),
        ));
    }
    match post.mcp_method {
        Some(m) if m == method => {}
        Some(m) => return Err(mismatch(&id, format!("Mcp-Method is {m}, and the body's method is {method}"))),
        None => return Err(mismatch(&id, "Mcp-Method is missing".into())),
    }
    if method == "tools/call" {
        let name = params.get("name").and_then(Value::as_str).unwrap_or("");
        if post.mcp_name != Some(name) {
            return Err(mismatch(
                &id,
                format!("Mcp-Name is {}, and the body names {name:?}", post.mcp_name.unwrap_or("missing")),
            ));
        }
    }
    if !meta.get(META_CAPABILITIES).is_some_and(Value::is_object) {
        return Err(Refusal::new(
            400,
            &id,
            RpcError::new(rpc::INVALID_PARAMS, format!("_meta needs {META_CAPABILITIES}, an object")),
        ));
    }
    Ok(Accepted::Request(Request { id, method, params, era: Era::Modern, version, progress, streams }))
}

/// Who the server is.
#[derive(Clone, Debug, Serialize)]
pub struct ServerInfo {
    pub name: String,
    pub title: String,
    pub version: String,
    pub description: String,
}

/// The answer to a 2025 `initialize`.
pub fn initialize_result(version: &str, info: &ServerInfo, instructions: &str) -> Value {
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {"listChanged": false}},
        "serverInfo": info,
        "instructions": instructions,
    })
}

/// The answer to a 2026-07-28 `server/discover`. It holds nothing about
/// the caller, but the tools behind it depend on the key, so caches keep
/// it per authorization.
pub fn discover_result(info: &ServerInfo, instructions: &str) -> Value {
    json!({
        "resultType": "complete",
        "supportedVersions": supported_versions(),
        "capabilities": {"tools": {}},
        "_meta": {META_SERVER: info},
        "instructions": instructions,
        "ttlMs": 0,
        "cacheScope": "private",
    })
}

/// What a tool's annotations say: hints a client may show, which it
/// trusts only as far as it trusts the server.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Annotations {
    pub read_only_hint: bool,
    pub destructive_hint: bool,
    pub idempotent_hint: bool,
    pub open_world_hint: bool,
}

/// A tool as `tools/list` gives it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    pub name: String,
    pub title: String,
    pub description: String,
    pub input_schema: Value,
    pub annotations: Annotations,
}

/// The answer to `tools/list`: every tool on one page.
pub fn tools_list_result(era: Era, tools: &[Tool]) -> Value {
    let mut v = json!({"tools": tools});
    if era == Era::Modern {
        v["resultType"] = json!("complete");
        v["ttlMs"] = json!(0);
        v["cacheScope"] = json!("private");
    }
    v
}

/// The answer to `tools/call`: text, and whether the tool failed. A
/// failure is a result the model reads, not a JSON-RPC error.
pub fn call_result(era: Era, text: &str, is_error: bool) -> Value {
    let mut v = json!({"content": [{"type": "text", "text": text}], "isError": is_error});
    if era == Era::Modern {
        v["resultType"] = json!("complete");
    }
    v
}

/// A `notifications/progress` for `token`.
pub fn progress(token: &Value, progress: u64, message: &str) -> Value {
    rpc::notification(
        "notifications/progress",
        json!({"progressToken": token, "progress": progress, "message": message}),
    )
}

/// One Server-Sent Event carrying a JSON-RPC message, with the default
/// event type, `message`.
pub fn sse_event(message: &Value) -> String {
    format!("data: {message}\n\n")
}

/// The HTTP status a JSON-RPC error answer goes with: 404 for an unknown
/// method in 2026-07-28, which says so, and 200 otherwise, the way 2025
/// clients read errors.
pub fn error_status(era: Era, code: i64) -> u16 {
    if era == Era::Modern && code == rpc::METHOD_NOT_FOUND {
        404
    } else {
        200
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modern_body(method: &str, params: Value) -> Vec<u8> {
        let mut p = params;
        p["_meta"] =
            json!({META_VERSION: MODERN_VERSION, META_CAPABILITIES: {}, META_CLIENT: {"name": "t", "version": "1"}});
        serde_json::to_vec(&rpc::request(&json!(1), method, p)).unwrap()
    }

    fn post<'a>(body: &'a [u8], version: Option<&'a str>, method: Option<&'a str>, name: Option<&'a str>) -> Post<'a> {
        Post {
            accept: Some("application/json, text/event-stream"),
            content_type: Some("application/json"),
            protocol_version: version,
            mcp_method: method,
            mcp_name: name,
            body,
        }
    }

    fn request(r: Result<Accepted, Refusal>) -> Request {
        match r {
            Ok(Accepted::Request(r)) => r,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_2026_request_needs_matching_headers_and_meta() {
        let body =
            modern_body("tools/call", json!({"name": "read_page", "arguments": {"url": "https://example.com/"}}));
        let r = request(read_post(&post(&body, Some(MODERN_VERSION), Some("tools/call"), Some("read_page"))));
        assert_eq!((r.era, r.version.as_str(), r.tool_name()), (Era::Modern, MODERN_VERSION, Some("read_page")));
        assert!(r.streams);

        let refused = |p: Post<'_>| read_post(&p).unwrap_err();
        let e = refused(post(&body, Some(MODERN_VERSION), Some("tools/call"), Some("write_file")));
        assert_eq!((e.status, e.body["error"]["code"].as_i64()), (400, Some(rpc::HEADER_MISMATCH)));
        let e = refused(post(&body, Some(MODERN_VERSION), None, Some("read_page")));
        assert_eq!(e.body["error"]["code"], rpc::HEADER_MISMATCH);
        let e = refused(post(&body, Some(MODERN_VERSION), Some("tools/list"), Some("read_page")));
        assert_eq!(e.body["error"]["code"], rpc::HEADER_MISMATCH);
        let e = refused(post(&body, None, Some("tools/call"), Some("read_page")));
        assert_eq!(e.body["error"]["code"], rpc::HEADER_MISMATCH);
        assert_eq!(e.body["id"], 1);

        let no_caps = serde_json::to_vec(&rpc::request(
            &json!(2),
            "tools/list",
            json!({"_meta": {META_VERSION: MODERN_VERSION}}),
        ))
        .unwrap();
        let e = refused(post(&no_caps, Some(MODERN_VERSION), Some("tools/list"), None));
        assert_eq!((e.status, e.body["error"]["code"].as_i64()), (400, Some(rpc::INVALID_PARAMS)));
    }

    #[test]
    fn an_unknown_version_is_refused_with_the_supported_ones() {
        let body = modern_body("tools/list", json!({}));
        let e = read_post(&post(&body, Some("1900-01-01"), Some("tools/list"), None)).unwrap_err();
        assert_eq!(e.status, 400);
        assert_eq!(e.body["error"]["code"], rpc::UNSUPPORTED_VERSION);
        assert_eq!(e.body["error"]["data"]["requested"], "1900-01-01");
        assert_eq!(e.body["error"]["data"]["supported"][0], MODERN_VERSION);
    }

    #[test]
    fn a_2025_client_initializes_and_then_speaks_its_version() {
        let body = serde_json::to_vec(&rpc::request(
            &json!(0),
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "c", "version": "1"}}),
        ))
        .unwrap();
        let r = request(read_post(&post(&body, None, None, None)));
        assert_eq!((r.era, r.version.as_str()), (Era::Legacy, "2025-06-18"));
        assert_eq!(legacy_version_for(Some("2024-11-05")), "2025-11-25");
        assert_eq!(legacy_version_for(None), "2025-11-25");

        let list = serde_json::to_vec(&rpc::request(&json!(1), "tools/list", json!({}))).unwrap();
        let r = request(read_post(&post(&list, Some("2025-11-25"), None, None)));
        assert_eq!((r.era, r.version.as_str()), (Era::Legacy, "2025-11-25"));
        let r = request(read_post(&post(&list, None, None, None)));
        assert_eq!(r.version, "2025-03-26");
    }

    #[test]
    fn notifications_and_stray_responses_are_accepted_without_a_body() {
        let n = serde_json::to_vec(&rpc::notification("notifications/initialized", json!({}))).unwrap();
        assert_eq!(
            read_post(&post(&n, None, None, None)),
            Ok(Accepted::Notice { method: Some("notifications/initialized".into()) })
        );
        let r = br#"{"jsonrpc":"2.0","id":9,"result":{}}"#;
        assert_eq!(read_post(&post(r, None, None, None)), Ok(Accepted::Notice { method: None }));
    }

    #[test]
    fn bad_bodies_are_refused_before_anything_runs() {
        let e = read_post(&post(b"{", None, None, None)).unwrap_err();
        assert_eq!(
            (e.status, e.body["error"]["code"].as_i64(), e.body["id"].clone()),
            (400, Some(rpc::PARSE_ERROR), Value::Null)
        );
        let mut p = post(b"{}", None, None, None);
        p.content_type = Some("text/plain");
        assert_eq!(read_post(&p).unwrap_err().status, 415);
    }

    #[test]
    fn results_carry_what_each_era_expects() {
        let info = ServerInfo { name: "n".into(), title: "T".into(), version: "1".into(), description: "d".into() };
        let d = discover_result(&info, "use it");
        assert_eq!(d["resultType"], "complete");
        assert_eq!(d["_meta"][META_SERVER]["name"], "n");
        assert_eq!(d["cacheScope"], "private");
        let i = initialize_result("2025-06-18", &info, "use it");
        assert_eq!(i["protocolVersion"], "2025-06-18");
        assert_eq!(i["serverInfo"]["title"], "T");
        let tool = Tool {
            name: "read_page".into(),
            title: "Read a page".into(),
            description: "x".into(),
            input_schema: json!({"type": "object"}),
            annotations: Annotations { read_only_hint: true, open_world_hint: true, ..Annotations::default() },
        };
        let l = tools_list_result(Era::Legacy, std::slice::from_ref(&tool));
        assert_eq!(l["tools"][0]["inputSchema"]["type"], "object");
        assert_eq!(l["tools"][0]["annotations"]["readOnlyHint"], true);
        assert!(l.get("resultType").is_none());
        assert_eq!(tools_list_result(Era::Modern, &[tool])["resultType"], "complete");
        let c = call_result(Era::Modern, "hi", true);
        assert_eq!((c["isError"].as_bool(), c["content"][0]["text"].as_str()), (Some(true), Some("hi")));
        assert_eq!(sse_event(&json!({"a": 1})), "data: {\"a\":1}\n\n");
        assert_eq!(error_status(Era::Modern, rpc::METHOD_NOT_FOUND), 404);
        assert_eq!(error_status(Era::Legacy, rpc::METHOD_NOT_FOUND), 200);
        assert_eq!(progress(&json!("t"), 3, "waiting")["params"]["progress"], 3);
    }
}
