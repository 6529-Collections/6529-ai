//! JSON-RPC 2.0, as MCP uses it: one message per HTTP request or stdio
//! line, an ID that is a string or an integer and never null, and no
//! batches.

use serde_json::{json, Map, Value};

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
/// 2026-07-28: a standard header that is missing or disagrees with the body.
pub const HEADER_MISMATCH: i64 = -32020;
/// 2026-07-28: a request that needs a capability the client didn't declare.
pub const MISSING_CAPABILITY: i64 = -32021;
/// 2026-07-28: a protocol version the server doesn't speak.
pub const UNSUPPORTED_VERSION: i64 = -32022;

/// A JSON-RPC error object.
#[derive(Clone, Debug, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> RpcError {
        RpcError { code, message: message.into(), data: None }
    }

    pub fn with_data(mut self, data: Value) -> RpcError {
        self.data = Some(data);
        self
    }

    pub fn to_json(&self) -> Value {
        let mut e = json!({"code": self.code, "message": self.message});
        if let Some(d) = &self.data {
            e["data"] = d.clone();
        }
        e
    }

    /// Reads an error object; None when it isn't one.
    pub fn from_json(v: &Value) -> Option<RpcError> {
        let code = v.get("code")?.as_i64()?;
        let message = v.get("message").and_then(Value::as_str).unwrap_or("").to_string();
        Some(RpcError { code, message, data: v.get("data").cloned() })
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (JSON-RPC error {})", self.message, self.code)
    }
}

/// One message.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// Expects an answer. `id` is kept as it came, a string or a number.
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    Response {
        id: Value,
        outcome: Result<Value, RpcError>,
    },
}

impl Message {
    pub fn method(&self) -> Option<&str> {
        match self {
            Message::Request { method, .. } | Message::Notification { method, .. } => Some(method),
            Message::Response { .. } => None,
        }
    }
}

/// Whether `v` can be a request's ID: a string, or a number with no
/// fraction.
fn is_id(v: &Value) -> bool {
    v.is_string() || v.is_i64() || v.is_u64()
}

/// Reads one message from its JSON text. The error carries the code to
/// answer with: a parse error, or an invalid request.
pub fn parse(bytes: &[u8]) -> Result<Message, RpcError> {
    let v: Value =
        serde_json::from_slice(bytes).map_err(|e| RpcError::new(PARSE_ERROR, format!("the body is not JSON: {e}")))?;
    from_value(v)
}

/// Reads one message from parsed JSON.
pub fn from_value(v: Value) -> Result<Message, RpcError> {
    let Value::Object(mut o) = v else {
        return Err(if v.is_array() {
            RpcError::new(INVALID_REQUEST, "batches aren't supported: send one JSON-RPC message at a time")
        } else {
            RpcError::new(INVALID_REQUEST, "a JSON-RPC message is an object")
        });
    };
    if o.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(RpcError::new(INVALID_REQUEST, "jsonrpc must be \"2.0\""));
    }
    let id = o.remove("id");
    if let Some(method) = o.get("method") {
        let method = method
            .as_str()
            .filter(|m| !m.is_empty())
            .ok_or_else(|| RpcError::new(INVALID_REQUEST, "method must be a string"))?
            .to_string();
        let params = o.remove("params").unwrap_or(Value::Null);
        if !(params.is_null() || params.is_object()) {
            return Err(RpcError::new(INVALID_REQUEST, "params must be an object"));
        }
        let params = if params.is_null() { Value::Object(Map::new()) } else { params };
        return match id {
            None => Ok(Message::Notification { method, params }),
            Some(id) if is_id(&id) => Ok(Message::Request { id, method, params }),
            Some(_) => Err(RpcError::new(INVALID_REQUEST, "id must be a string or an integer, never null")),
        };
    }
    let id = id.ok_or_else(|| RpcError::new(INVALID_REQUEST, "a message needs a method, or an id with a result"))?;
    if let Some(result) = o.remove("result") {
        return Ok(Message::Response { id, outcome: Ok(result) });
    }
    if let Some(e) = o.get("error").and_then(RpcError::from_json) {
        return Ok(Message::Response { id, outcome: Err(e) });
    }
    Err(RpcError::new(INVALID_REQUEST, "a response needs a result or an error"))
}

/// A request's JSON.
pub fn request(id: &Value, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

/// A notification's JSON.
pub fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

/// The answer to request `id`.
pub fn result(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// An error answer. `id` is null when the request's ID couldn't be read.
pub fn error(id: &Value, e: &RpcError) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": e.to_json()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_notifications_and_responses_are_told_apart() {
        let m = parse(br#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#).unwrap();
        assert_eq!(m, Message::Request { id: json!(7), method: "tools/list".into(), params: json!({}) });
        let m = parse(br#"{"jsonrpc":"2.0","id":"a","method":"x","params":{"k":1}}"#).unwrap();
        assert_eq!(m, Message::Request { id: json!("a"), method: "x".into(), params: json!({"k": 1}) });
        let m = parse(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).unwrap();
        assert_eq!(m.method(), Some("notifications/initialized"));
        assert!(matches!(m, Message::Notification { .. }));
        let m = parse(br#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#).unwrap();
        assert_eq!(m, Message::Response { id: json!(1), outcome: Ok(json!({"ok": true})) });
        let m = parse(br#"{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"no"}}"#).unwrap();
        assert_eq!(m, Message::Response { id: json!(1), outcome: Err(RpcError::new(METHOD_NOT_FOUND, "no")) });
    }

    #[test]
    fn bad_messages_get_the_right_code() {
        assert_eq!(parse(b"{nope").unwrap_err().code, PARSE_ERROR);
        assert_eq!(parse(br#"[{"jsonrpc":"2.0","id":1,"method":"a"}]"#).unwrap_err().code, INVALID_REQUEST);
        assert_eq!(parse(br#"{"id":1,"method":"a"}"#).unwrap_err().code, INVALID_REQUEST);
        assert_eq!(parse(br#"{"jsonrpc":"2.0","id":null,"method":"a"}"#).unwrap_err().code, INVALID_REQUEST);
        assert_eq!(parse(br#"{"jsonrpc":"2.0","id":1.5,"method":"a"}"#).unwrap_err().code, INVALID_REQUEST);
        assert_eq!(parse(br#"{"jsonrpc":"2.0","id":1,"method":"a","params":[1]}"#).unwrap_err().code, INVALID_REQUEST);
        assert_eq!(parse(br#"{"jsonrpc":"2.0","id":1,"method":7}"#).unwrap_err().code, INVALID_REQUEST);
        assert_eq!(parse(br#""text""#).unwrap_err().code, INVALID_REQUEST);
        assert_eq!(parse(br#"{"jsonrpc":"2.0","id":1}"#).unwrap_err().code, INVALID_REQUEST);
    }

    #[test]
    fn answers_echo_the_id_as_it_came() {
        assert_eq!(result(&json!("x-1"), json!({})), json!({"jsonrpc":"2.0","id":"x-1","result":{}}));
        let e = RpcError::new(UNSUPPORTED_VERSION, "Unsupported protocol version")
            .with_data(json!({"supported": ["2026-07-28"], "requested": "1900-01-01"}));
        let v = error(&json!(1), &e);
        assert_eq!(v["error"]["code"], -32022);
        assert_eq!(v["error"]["data"]["requested"], "1900-01-01");
        assert_eq!(RpcError::from_json(&v["error"]), Some(e));
    }
}
