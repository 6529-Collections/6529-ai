//! OpenAI's chat format to Anthropic's Messages API and back, for the
//! closed models a person adds in the page ([`crate::upstreams`]).
//!
//! The request goes to `POST /v1/messages` with the key in `x-api-key` and
//! `anthropic-version` set. Text, images and tool calls go across: OpenAI's
//! `tools` become Anthropic's tools, an assistant's `tool_calls` become
//! `tool_use` blocks, and each `tool` message a `tool_result` block, the
//! results of one turn in one user message. The old `functions` and
//! `function_call` are refused before anything is sent. `temperature`,
//! `top_p` and `top_k` are left out: API version 2026-10-21 refuses them on
//! every model. The reply comes back in OpenAI's shape, whole or as
//! Server-Sent Events chunk by chunk, its `tool_use` blocks as `tool_calls`.
//!
//! OpenAI's shape has no place for the thinking blocks a reply with tool
//! calls holds, and Anthropic's API wants them back, unchanged, with the
//! calls' results. So [`Turns`] keeps the content of each such reply for a
//! while, by its calls' IDs, and the next request that carries those calls
//! sends that content back as it came.

use std::collections::VecDeque;
use std::sync::Mutex;

use bytes::Bytes;
use serde_json::{json, Map, Value};

/// The API version every request names.
pub const VERSION: &str = "2026-10-21";

/// The output limit when the request gives none and the model list gave
/// none either.
const FALLBACK_MAX_TOKENS: u64 = 8192;

/// Image types Anthropic's API reads.
const IMAGE_TYPES: [&str; 4] = ["image/jpeg", "image/png", "image/gif", "image/webp"];

/// The replies with tool calls kept to send back: the newest 256.
const TURNS_KEPT: usize = 256;

/// The content of recent replies that called tools, by their calls' IDs,
/// so the request with the calls' results sends each reply back whole,
/// thinking blocks and their signatures included.
#[derive(Default)]
pub struct Turns {
    kept: Mutex<VecDeque<(Vec<String>, Value)>>,
}

impl Turns {
    /// Keeps a reply's content when it holds a `tool_use` block.
    pub fn remember(&self, content: &Value) {
        let ids = tool_ids(content);
        if ids.is_empty() {
            return;
        }
        let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|(k, _)| *k != ids);
        if kept.len() >= TURNS_KEPT {
            kept.pop_front();
        }
        kept.push_back((ids, content.clone()));
    }

    /// The content of the reply whose calls are exactly `ids`, in order.
    pub fn recall(&self, ids: &[String]) -> Option<Value> {
        let kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        kept.iter().rev().find(|(k, _)| k == ids).map(|(_, c)| c.clone())
    }
}

/// The IDs of the `tool_use` blocks in a reply's content, in order.
fn tool_ids(content: &Value) -> Vec<String> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        .filter_map(|b| b.get("id").and_then(Value::as_str).map(str::to_string))
        .collect()
}

/// A request in Anthropic's shape, and how its answer goes back.
#[derive(Debug, PartialEq)]
pub struct Translated {
    pub body: Value,
    pub stream: bool,
    /// The client asked for usage at the end of the stream.
    pub include_usage: bool,
}

/// Turns an OpenAI chat request into a Messages request for `model`, the
/// model's name at Anthropic. `max_output` is the model's own output limit
/// from Anthropic's model list, when it gave one. `turns`, when given,
/// supplies the replies with tool calls to send back whole.
///
/// # Errors
///
/// A message 6529 AI can't pass on: `functions`, a part other than text or
/// an image, a tool that isn't a function, arguments that aren't JSON, or
/// no message at all.
pub fn request(req: &Value, model: &str, max_output: Option<u64>, turns: Option<&Turns>) -> Result<Translated, String> {
    let obj = req.as_object().ok_or("the request is not a JSON object")?;
    for field in ["functions", "function_call"] {
        if obj.get(field).is_some_and(|v| !v.is_null()) {
            return Err(format!("6529 AI passes tools to Anthropic's API in `tools`; leave out the older {field}"));
        }
    }
    if obj.get("n").and_then(Value::as_u64).is_some_and(|n| n > 1) {
        return Err("Anthropic's API gives one answer per request; leave out n".into());
    }
    let messages = obj.get("messages").and_then(Value::as_array).ok_or("the request needs messages")?;
    let mut system = Vec::new();
    let mut out: Vec<Value> = Vec::new();
    for m in messages {
        let role = m.get("role").and_then(Value::as_str).unwrap_or("");
        let content = m.get("content").unwrap_or(&Value::Null);
        match role {
            "system" | "developer" => {
                let text = plain_text(content)?;
                if !text.is_empty() {
                    system.push(text);
                }
            }
            "assistant" if m.get("tool_calls").and_then(Value::as_array).is_some_and(|c| !c.is_empty()) => {
                let calls = m.get("tool_calls").and_then(Value::as_array).cloned().unwrap_or_default();
                out.push(json!({"role": "assistant", "content": assistant_calls(content, &calls, turns)?}));
            }
            "user" | "assistant" => {
                if let Some(c) = blocks(content)? {
                    push_message(&mut out, role, c);
                }
            }
            "tool" => {
                let id = m.get("tool_call_id").and_then(Value::as_str).ok_or("a tool message needs tool_call_id")?;
                let result = json!([{"type": "tool_result", "tool_use_id": id, "content": plain_text(content)?}]);
                push_message(&mut out, "user", result);
            }
            "function" => {
                return Err("6529 AI passes tool results to Anthropic's API as tool messages; the role function is the older form".into());
            }
            other => return Err(format!("a message has the role {other:?}; Anthropic's API takes user and assistant")),
        }
    }
    if out.is_empty() {
        return Err("the request has no user or assistant message with text or an image".into());
    }
    let stream = obj.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let asked = ["max_completion_tokens", "max_tokens"].iter().find_map(|f| obj.get(*f).and_then(Value::as_u64));
    let max_tokens = match asked {
        Some(n) if n > 0 => n,
        _ => {
            // A long answer streams; one read whole has to finish before
            // any client's time limit.
            let cap = if stream { 64_000 } else { 16_000 };
            max_output.map_or(FALLBACK_MAX_TOKENS, |m| m.min(cap))
        }
    };
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("max_tokens".into(), json!(max_tokens));
    body.insert("messages".into(), Value::Array(out));
    if !system.is_empty() {
        body.insert("system".into(), json!(system.join("\n\n")));
    }
    match obj.get("stop") {
        Some(Value::String(s)) if !s.is_empty() => {
            body.insert("stop_sequences".into(), json!([s]));
        }
        Some(Value::Array(list)) if !list.is_empty() => {
            let stops: Vec<&str> = list.iter().filter_map(Value::as_str).filter(|s| !s.is_empty()).collect();
            body.insert("stop_sequences".into(), json!(stops));
        }
        _ => {}
    }
    if stream {
        body.insert("stream".into(), json!(true));
    }
    if let Some(tools) = obj.get("tools").filter(|v| !v.is_null()) {
        let list = tools.as_array().ok_or("tools must be a list")?;
        if !list.is_empty() {
            body.insert("tools".into(), Value::Array(list.iter().map(tool).collect::<Result<_, _>>()?));
        }
    }
    let parallel = obj.get("parallel_tool_calls").and_then(Value::as_bool);
    if let Some(choice) = tool_choice(obj.get("tool_choice"), parallel)? {
        body.insert("tool_choice".into(), choice);
    }
    let include_usage =
        obj.get("stream_options").and_then(|o| o.get("include_usage")).and_then(Value::as_bool).unwrap_or(false);
    Ok(Translated { body: Value::Object(body), stream, include_usage })
}

/// Adds a message, or, when the last one has the same role, adds its
/// blocks to that one: the results of one turn's calls go back in one
/// user message, with any text the person wrote after them.
fn push_message(out: &mut Vec<Value>, role: &str, content: Value) {
    let as_blocks = |c: Value| match c {
        Value::String(s) => vec![json!({"type": "text", "text": s})],
        Value::Array(list) => list,
        other => vec![other],
    };
    if let Some(last) = out.last_mut() {
        if last.get("role").and_then(Value::as_str) == Some(role) {
            let mut merged = as_blocks(last["content"].take());
            merged.extend(as_blocks(content));
            last["content"] = Value::Array(merged);
            return;
        }
    }
    out.push(json!({"role": role, "content": content}));
}

/// An assistant message with tool calls: the reply as Anthropic sent it,
/// when `turns` kept it, else its text and a `tool_use` block for each
/// call.
fn assistant_calls(content: &Value, calls: &[Value], turns: Option<&Turns>) -> Result<Value, String> {
    let ids: Vec<String> =
        calls.iter().map(|c| c.get("id").and_then(Value::as_str).unwrap_or("").to_string()).collect();
    if let Some(kept) = turns.and_then(|t| t.recall(&ids)) {
        return Ok(kept);
    }
    let mut out = match blocks(content)? {
        Some(Value::String(s)) => vec![json!({"type": "text", "text": s})],
        Some(Value::Array(list)) => list,
        _ => vec![],
    };
    for (c, id) in calls.iter().zip(&ids) {
        let f = c.get("function").ok_or("a tool call has no function")?;
        let name = f.get("name").and_then(Value::as_str).ok_or("a tool call has no name")?;
        if id.is_empty() {
            return Err(format!("the call to {name} has no id"));
        }
        let args = f.get("arguments").and_then(Value::as_str).unwrap_or("");
        let input: Value = if args.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(args).map_err(|e| format!("the arguments of the call to {name} aren't JSON: {e}"))?
        };
        if !input.is_object() {
            return Err(format!("the arguments of the call to {name} must be a JSON object"));
        }
        out.push(json!({"type": "tool_use", "id": id, "name": name, "input": input}));
    }
    Ok(Value::Array(out))
}

/// An OpenAI tool as Anthropic's: its name, description and schema.
fn tool(t: &Value) -> Result<Value, String> {
    if t.get("type").and_then(Value::as_str) != Some("function") {
        return Err("Anthropic's API takes function tools; a tool here has another type".into());
    }
    let f = t.get("function").ok_or("a tool has no function")?;
    let name = f.get("name").and_then(Value::as_str).ok_or("a tool has no name")?;
    let mut out = json!({
        "name": name,
        "input_schema": f.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object", "properties": {}})),
    });
    if let Some(d) = f.get("description").and_then(Value::as_str) {
        out["description"] = json!(d);
    }
    Ok(out)
}

/// OpenAI's `tool_choice` and `parallel_tool_calls` as Anthropic's
/// `tool_choice`. Some models refuse a forced choice; Anthropic's error
/// then says so.
fn tool_choice(choice: Option<&Value>, parallel: Option<bool>) -> Result<Option<Value>, String> {
    let mut out = match choice {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(match s.as_str() {
            "auto" => json!({"type": "auto"}),
            "none" => json!({"type": "none"}),
            "required" => json!({"type": "any"}),
            other => return Err(format!("tool_choice {other:?} is none of auto, none and required")),
        }),
        Some(v) => {
            let name = v.get("function").and_then(|f| f.get("name")).and_then(Value::as_str);
            match name {
                Some(n) => Some(json!({"type": "tool", "name": n})),
                None => return Err("tool_choice names no function".into()),
            }
        }
    };
    if parallel == Some(false) {
        let c = out.get_or_insert_with(|| json!({"type": "auto"}));
        if c["type"] != "none" {
            c["disable_parallel_tool_use"] = json!(true);
        }
    }
    Ok(out)
}

/// A system message's text: a string, or text parts joined.
fn plain_text(content: &Value) -> Result<String, String> {
    match content {
        Value::Null => Ok(String::new()),
        Value::String(s) => Ok(s.clone()),
        Value::Array(parts) => {
            let mut text = Vec::new();
            for p in parts {
                match p.get("type").and_then(Value::as_str) {
                    Some("text") => text.push(p.get("text").and_then(Value::as_str).unwrap_or("").to_string()),
                    other => {
                        return Err(format!("a system message has a {} part; it takes text", other.unwrap_or("?")))
                    }
                }
            }
            Ok(text.join("\n"))
        }
        _ => Err("a message's content is neither text nor a list of parts".into()),
    }
}

/// A user or assistant message's content in Anthropic's blocks, or None
/// when it holds nothing: Anthropic's API refuses an empty text block.
fn blocks(content: &Value) -> Result<Option<Value>, String> {
    match content {
        Value::Null => Ok(None),
        Value::String(s) if s.is_empty() => Ok(None),
        Value::String(s) => Ok(Some(json!(s))),
        Value::Array(parts) => {
            let mut out = Vec::new();
            for p in parts {
                match p.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        let text = p.get("text").and_then(Value::as_str).unwrap_or("");
                        if !text.is_empty() {
                            out.push(json!({"type": "text", "text": text}));
                        }
                    }
                    Some("image_url") => {
                        let url = match p.get("image_url") {
                            Some(Value::String(u)) => u.as_str(),
                            Some(v) => v.get("url").and_then(Value::as_str).unwrap_or(""),
                            None => "",
                        };
                        out.push(image(url)?);
                    }
                    other => {
                        return Err(format!(
                            "a message has a {} part; 6529 AI passes text and images to Anthropic's API",
                            other.unwrap_or("?")
                        ))
                    }
                }
            }
            Ok((!out.is_empty()).then_some(Value::Array(out)))
        }
        _ => Err("a message's content is neither text nor a list of parts".into()),
    }
}

/// An image part: a data URL becomes a base64 source, an HTTPS URL a URL
/// source that Anthropic fetches itself.
fn image(url: &str) -> Result<Value, String> {
    if let Some(rest) = url.strip_prefix("data:") {
        let (head, data) = rest.split_once(',').ok_or("an image's data URL has no comma")?;
        let media = head.strip_suffix(";base64").ok_or("an image's data URL must be base64")?;
        let media = media.to_ascii_lowercase();
        if !IMAGE_TYPES.contains(&media.as_str()) {
            return Err(format!("Anthropic's API reads JPEG, PNG, GIF and WebP images; this one is {media}"));
        }
        return Ok(json!({"type": "image", "source": {"type": "base64", "media_type": media, "data": data}}));
    }
    if url.starts_with("https://") {
        return Ok(json!({"type": "image", "source": {"type": "url", "url": url}}));
    }
    Err("an image must be a data URL or an HTTPS URL".into())
}

/// OpenAI's finish reason for Anthropic's stop reason.
fn finish_reason(stop: &str) -> &'static str {
    match stop {
        "max_tokens" | "model_context_window_exceeded" => "length",
        "tool_use" => "tool_calls",
        "refusal" => "content_filter",
        _ => "stop",
    }
}

/// The input tokens Anthropic counts in three parts.
fn input_tokens(usage: &Value) -> u64 {
    ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"]
        .iter()
        .filter_map(|f| usage.get(*f).and_then(Value::as_u64))
        .sum()
}

fn usage_json(prompt: u64, completion: u64) -> Value {
    json!({"prompt_tokens": prompt, "completion_tokens": completion, "total_tokens": prompt + completion})
}

/// A whole Messages reply as an OpenAI chat completion. A reply with
/// tool calls is kept in `turns`, when given, to send back with their
/// results.
pub fn reply(resp: &Value, created: u64, turns: Option<&Turns>) -> Value {
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut calls = Vec::new();
    for b in resp.get("content").and_then(Value::as_array).into_iter().flatten() {
        match b.get("type").and_then(Value::as_str) {
            Some("text") => text.push_str(b.get("text").and_then(Value::as_str).unwrap_or("")),
            Some("thinking") => reasoning.push_str(b.get("thinking").and_then(Value::as_str).unwrap_or("")),
            Some("tool_use") => calls.push(json!({
                "id": b.get("id").cloned().unwrap_or(json!("")),
                "type": "function",
                "function": {
                    "name": b.get("name").cloned().unwrap_or(json!("")),
                    "arguments": b.get("input").cloned().unwrap_or(json!({})).to_string(),
                },
            })),
            _ => {}
        }
    }
    let mut message = json!({"role": "assistant", "content": text});
    if !reasoning.is_empty() {
        message["reasoning_content"] = json!(reasoning);
    }
    if !calls.is_empty() {
        message["tool_calls"] = Value::Array(calls);
        if let (Some(t), Some(c)) = (turns, resp.get("content")) {
            t.remember(c);
        }
    }
    let usage = resp.get("usage").cloned().unwrap_or(Value::Null);
    let completion = usage.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
    json!({
        "id": resp.get("id").cloned().unwrap_or(json!("")),
        "object": "chat.completion",
        "created": created,
        "model": resp.get("model").cloned().unwrap_or(json!("")),
        "choices": [{
            "index": 0,
            "message": message,
            "finish_reason": finish_reason(resp.get("stop_reason").and_then(Value::as_str).unwrap_or("")),
        }],
        "usage": usage_json(input_tokens(&usage), completion),
    })
}

/// Turns Anthropic's stream of events into OpenAI's chunks as the bytes
/// come. Feed it each piece with [`Stream::push`], then call
/// [`Stream::end`] once the connection ends.
pub struct Stream {
    buf: Vec<u8>,
    id: String,
    model: String,
    created: u64,
    include_usage: bool,
    prompt: u64,
    completion: u64,
    done: bool,
    /// Makes an error message from Anthropic safe to pass on: it takes out
    /// anything that looks like the key.
    redact: Box<dyn Fn(&str) -> String + Send>,
    /// The reply's blocks as they come, by Anthropic's index, to keep in
    /// `turns` when it calls tools. A `tool_use` block's input is kept as
    /// the JSON text so far until its block stops.
    blocks: Vec<Value>,
    /// Each `tool_use` block's place in OpenAI's `tool_calls`, by
    /// Anthropic's index.
    call_index: Vec<(u64, usize)>,
    turns: Option<std::sync::Arc<Turns>>,
}

impl Stream {
    pub fn new(created: u64, include_usage: bool, redact: impl Fn(&str) -> String + Send + 'static) -> Stream {
        Stream {
            buf: Vec::new(),
            id: String::new(),
            model: String::new(),
            created,
            include_usage,
            prompt: 0,
            completion: 0,
            done: false,
            redact: Box::new(redact),
            blocks: Vec::new(),
            call_index: Vec::new(),
            turns: None,
        }
    }

    /// Keeps the reply in `turns` when it calls tools.
    pub fn with_turns(mut self, turns: std::sync::Arc<Turns>) -> Stream {
        self.turns = Some(turns);
        self
    }

    fn block(&mut self, index: u64) -> Option<&mut Value> {
        self.blocks.get_mut(usize::try_from(index).ok()?)
    }

    /// Whether the stream reached its end, or an error.
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// The chunks for the events `bytes` completes.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Bytes> {
        self.buf.extend(bytes.iter().filter(|b| **b != b'\r'));
        let mut out = Vec::new();
        while let Some(end) = self.buf.windows(2).position(|w| w == b"\n\n") {
            let event: Vec<u8> = self.buf.drain(..end + 2).collect();
            if !self.done {
                self.event(&event[..end], &mut out);
            }
        }
        out
    }

    /// The last chunks once the connection ended. A stream cut off before
    /// Anthropic's `message_stop` ends in an error the client sees.
    pub fn end(&mut self) -> Vec<Bytes> {
        if self.done {
            return Vec::new();
        }
        self.done = true;
        vec![
            sse(
                &json!({"error": {"message": "Anthropic's stream ended before the reply was complete", "type": "server_error"}}),
            ),
            Bytes::from_static(b"data: [DONE]\n\n"),
        ]
    }

    fn event(&mut self, raw: &[u8], out: &mut Vec<Bytes>) {
        let text = String::from_utf8_lossy(raw);
        let data: Vec<&str> =
            text.lines().filter_map(|l| l.strip_prefix("data:")).map(|d| d.strip_prefix(' ').unwrap_or(d)).collect();
        if data.is_empty() {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(&data.join("\n")) else { return };
        match v.get("type").and_then(Value::as_str).unwrap_or("") {
            "message_start" => {
                let m = v.get("message").cloned().unwrap_or(Value::Null);
                self.id = m.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                self.model = m.get("model").and_then(Value::as_str).unwrap_or("").to_string();
                self.prompt = input_tokens(m.get("usage").unwrap_or(&Value::Null));
                out.push(self.chunk(json!({"role": "assistant", "content": ""}), None));
            }
            "content_block_start" => {
                let b = v.get("content_block").cloned().unwrap_or(Value::Null);
                let index = v.get("index").and_then(Value::as_u64).unwrap_or(self.blocks.len() as u64);
                let mut kept = b.clone();
                match b.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        let t = b.get("text").and_then(Value::as_str).unwrap_or("");
                        if !t.is_empty() {
                            out.push(self.chunk(json!({"content": t}), None));
                        }
                    }
                    Some("tool_use") => {
                        let n = self.call_index.len();
                        self.call_index.push((index, n));
                        kept["input"] = json!("");
                        let call = json!({
                            "index": n,
                            "id": b.get("id").cloned().unwrap_or(json!("")),
                            "type": "function",
                            "function": {"name": b.get("name").cloned().unwrap_or(json!("")), "arguments": ""},
                        });
                        out.push(self.chunk(json!({"tool_calls": [call]}), None));
                    }
                    _ => {}
                }
                if let Ok(i) = usize::try_from(index) {
                    if self.blocks.len() <= i {
                        self.blocks.resize(i + 1, Value::Null);
                    }
                    self.blocks[i] = kept;
                }
            }
            "content_block_delta" => {
                let d = v.get("delta").cloned().unwrap_or(Value::Null);
                let index = v.get("index").and_then(Value::as_u64).unwrap_or(0);
                let s = |f: &str| d.get(f).and_then(Value::as_str).unwrap_or("").to_string();
                match d.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        let t = s("text");
                        append(self.block(index), "text", &t);
                        out.push(self.chunk(json!({"content": t}), None));
                    }
                    Some("thinking_delta") => {
                        let t = s("thinking");
                        append(self.block(index), "thinking", &t);
                        if !t.is_empty() {
                            out.push(self.chunk(json!({"reasoning_content": t}), None));
                        }
                    }
                    Some("signature_delta") => append(self.block(index), "signature", &s("signature")),
                    Some("input_json_delta") => {
                        let part = s("partial_json");
                        append(self.block(index), "input", &part);
                        if let Some(&(_, n)) = self.call_index.iter().find(|(i, _)| *i == index) {
                            let call = json!({"index": n, "function": {"arguments": part}});
                            out.push(self.chunk(json!({"tool_calls": [call]}), None));
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let index = v.get("index").and_then(Value::as_u64).unwrap_or(0);
                if let Some(b) = self.block(index) {
                    if b.get("type").and_then(Value::as_str) == Some("tool_use") {
                        let text = b.get("input").and_then(Value::as_str).unwrap_or("").to_string();
                        b["input"] = if text.trim().is_empty() {
                            json!({})
                        } else {
                            serde_json::from_str(&text).unwrap_or_else(|_| json!({}))
                        };
                    }
                }
            }
            "message_delta" => {
                if let Some(n) = v.get("usage").and_then(|u| u.get("output_tokens")).and_then(Value::as_u64) {
                    self.completion = n;
                }
                if let Some(stop) = v.get("delta").and_then(|d| d.get("stop_reason")).and_then(Value::as_str) {
                    out.push(self.chunk(json!({}), Some(finish_reason(stop))));
                }
            }
            "message_stop" => {
                if let Some(t) = &self.turns {
                    let blocks: Vec<Value> = self.blocks.iter().filter(|b| !b.is_null()).cloned().collect();
                    t.remember(&Value::Array(blocks));
                }
                if self.include_usage {
                    let mut c = self.base();
                    c["choices"] = json!([]);
                    c["usage"] = usage_json(self.prompt, self.completion);
                    out.push(sse(&c));
                }
                out.push(Bytes::from_static(b"data: [DONE]\n\n"));
                self.done = true;
            }
            "error" => {
                let e = v.get("error").cloned().unwrap_or(Value::Null);
                let message =
                    e.get("message").and_then(Value::as_str).unwrap_or("Anthropic's API stopped with an error");
                let kind = e.get("type").and_then(Value::as_str).unwrap_or("server_error");
                let message = format!("Anthropic: {}", (self.redact)(message));
                out.push(sse(&json!({"error": {"message": message, "type": kind}})));
                out.push(Bytes::from_static(b"data: [DONE]\n\n"));
                self.done = true;
            }
            // ping, and blocks this translation leaves out.
            _ => {}
        }
    }

    fn base(&self) -> Value {
        json!({"id": self.id, "object": "chat.completion.chunk", "created": self.created, "model": self.model})
    }

    fn chunk(&self, delta: Value, finish: Option<&str>) -> Bytes {
        let mut c = self.base();
        c["choices"] = json!([{"index": 0, "delta": delta, "finish_reason": finish}]);
        sse(&c)
    }
}

/// Adds `text` to a kept block's string field.
fn append(block: Option<&mut Value>, field: &str, text: &str) {
    if let Some(b) = block {
        let mut now = b.get(field).and_then(Value::as_str).unwrap_or("").to_string();
        now.push_str(text);
        b[field] = json!(now);
    }
}

fn sse(v: &Value) -> Bytes {
    Bytes::from(format!("data: {v}\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(chunks: &[Bytes]) -> Vec<Value> {
        chunks
            .iter()
            .map(|b| {
                let s = std::str::from_utf8(b).unwrap();
                let d = s.strip_prefix("data: ").unwrap().trim_end();
                if d == "[DONE]" {
                    json!("[DONE]")
                } else {
                    serde_json::from_str(d).unwrap()
                }
            })
            .collect()
    }

    #[test]
    fn a_chat_request_becomes_a_messages_request() {
        let req = json!({
            "model": "anthropic/claude-x",
            "messages": [
                {"role": "system", "content": "Be brief."},
                {"role": "user", "content": [
                    {"type": "text", "text": "What is this?"},
                    {"type": "image_url", "image_url": {"url": "data:image/PNG;base64,iVBORw0KGgo="}},
                ]},
                {"role": "assistant", "content": ""},
                {"role": "assistant", "content": "A logo."},
                {"role": "user", "content": "Thanks"},
            ],
            "stream": true,
            "stream_options": {"include_usage": true},
            "temperature": 0.2,
            "stop": "END",
            "x6529": {"class": "any"},
        });
        let t = request(&req, "claude-x", Some(128_000), None).unwrap();
        assert!(t.stream && t.include_usage);
        assert_eq!(
            t.body,
            json!({
                "model": "claude-x",
                "max_tokens": 64000,
                "system": "Be brief.",
                "stop_sequences": ["END"],
                "stream": true,
                "messages": [
                    {"role": "user", "content": [
                        {"type": "text", "text": "What is this?"},
                        {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}},
                    ]},
                    {"role": "assistant", "content": "A logo."},
                    {"role": "user", "content": "Thanks"},
                ],
            })
        );
        // Asked for, the limit goes as given; whole, the default is lower.
        let whole = json!({"messages": [{"role": "user", "content": "hi"}], "max_tokens": 50});
        assert_eq!(request(&whole, "m", Some(128_000), None).unwrap().body["max_tokens"], 50);
        let whole = json!({"messages": [{"role": "user", "content": "hi"}]});
        assert_eq!(request(&whole, "m", Some(128_000), None).unwrap().body["max_tokens"], 16000);
        assert_eq!(request(&whole, "m", Some(4096), None).unwrap().body["max_tokens"], 4096);
        assert_eq!(request(&whole, "m", None, None).unwrap().body["max_tokens"], 8192);
        let https = json!({"messages": [{"role": "user", "content": [
            {"type": "image_url", "image_url": {"url": "https://example.com/a.jpg"}}]}]});
        assert_eq!(
            request(&https, "m", None, None).unwrap().body["messages"][0]["content"][0]["source"],
            json!({"type": "url", "url": "https://example.com/a.jpg"})
        );
    }

    #[test]
    fn what_cannot_go_across_is_refused_before_anything_is_sent() {
        let refused = |req: Value, words: &str| {
            let e = request(&req, "m", None, None).unwrap_err();
            assert!(e.contains(words), "{e}");
        };
        let hi = json!([{"role": "user", "content": "hi"}]);
        refused(json!({"messages": hi, "functions": [{"name": "f"}]}), "older functions");
        refused(json!({"messages": hi, "function_call": "auto"}), "older function_call");
        refused(json!({"messages": [{"role": "function", "content": "42"}]}), "older form");
        refused(json!({"messages": [{"role": "tool", "content": "42"}]}), "needs tool_call_id");
        refused(json!({"messages": hi, "tools": [{"type": "retrieval"}]}), "function tools");
        refused(json!({"messages": hi, "tool_choice": "sometimes"}), "none of auto");
        refused(
            json!({"messages": [{"role": "assistant", "content": null, "tool_calls": [
                {"id": "c1", "type": "function", "function": {"name": "f", "arguments": "{oops"}}]}]}),
            "aren't JSON",
        );
        refused(json!({"messages": hi, "n": 2}), "one answer");
        refused(json!({"messages": [{"role": "user", "content": [{"type": "input_audio"}]}]}), "input_audio part");
        refused(
            json!({"messages": [{"role": "user", "content": [
                {"type": "image_url", "image_url": {"url": "data:image/bmp;base64,AA=="}}]}]}),
            "image/bmp",
        );
        refused(
            json!({"messages": [{"role": "user", "content": [
                {"type": "image_url", "image_url": {"url": "http://example.com/a.png"}}]}]}),
            "HTTPS URL",
        );
        refused(json!({"messages": [{"role": "system", "content": "only this"}]}), "no user or assistant");
        refused(json!({"model": "m"}), "needs messages");
    }

    #[test]
    fn a_whole_reply_comes_back_in_openais_shape() {
        let resp = json!({
            "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-x",
            "content": [{"type": "thinking", "thinking": ""}, {"type": "text", "text": "Paris."}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 10, "cache_read_input_tokens": 5, "output_tokens": 3},
        });
        let r = reply(&resp, 7, None);
        assert_eq!(r["object"], "chat.completion");
        assert_eq!(r["model"], "claude-x");
        assert_eq!(r["choices"][0]["message"], json!({"role": "assistant", "content": "Paris."}));
        assert_eq!(r["choices"][0]["finish_reason"], "stop");
        assert_eq!(r["usage"], json!({"prompt_tokens": 15, "completion_tokens": 3, "total_tokens": 18}));
        let cut = json!({"content": [{"type": "text", "text": "Par"}], "stop_reason": "max_tokens"});
        assert_eq!(reply(&cut, 7, None)["choices"][0]["finish_reason"], "length");
    }

    const EVENTS: &str = "event: message_start\r\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-x\",\"usage\":{\"input_tokens\":12}}}\r\n\r\n\
        event: ping\ndata: {\"type\":\"ping\"}\n\n\
        event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n\
        event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Hmm.\"}}\n\n\
        event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
        event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hel\"}}\n\n\
        event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"lo\"}}\n\n\
        event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}\n\n\
        event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

    #[test]
    fn a_stream_comes_back_chunk_by_chunk_whatever_the_pieces() {
        // One byte at a time: an event may arrive in any number of pieces.
        let mut s = Stream::new(9, true, str::to_string);
        let mut chunks = Vec::new();
        for b in EVENTS.as_bytes() {
            chunks.extend(s.push(std::slice::from_ref(b)));
        }
        assert!(s.is_done());
        assert!(s.end().is_empty());
        let e = events(&chunks);
        assert_eq!(e[0]["choices"][0]["delta"], json!({"role": "assistant", "content": ""}));
        assert_eq!(e[0]["object"], "chat.completion.chunk");
        assert_eq!(e[0]["id"], "msg_1");
        assert_eq!(e[1]["choices"][0]["delta"], json!({"reasoning_content": "Hmm."}));
        assert_eq!(e[2]["choices"][0]["delta"], json!({"content": "Hel"}));
        assert_eq!(e[3]["choices"][0]["delta"], json!({"content": "lo"}));
        assert_eq!(e[4]["choices"][0]["finish_reason"], "stop");
        assert_eq!(e[5]["usage"], json!({"prompt_tokens": 12, "completion_tokens": 4, "total_tokens": 16}));
        assert_eq!(e[6], json!("[DONE]"));
        assert_eq!(e.len(), 7);

        // Without include_usage there is no usage chunk.
        let mut s = Stream::new(9, false, str::to_string);
        let e = events(&s.push(EVENTS.as_bytes()));
        assert!(e.iter().all(|c| c.get("usage").is_none()));
        assert_eq!(e.last().unwrap(), &json!("[DONE]"));
    }

    #[test]
    fn an_error_or_a_cut_off_stream_ends_in_an_error_the_client_sees() {
        let mut s = Stream::new(1, false, |m: &str| m.replace("sk-ant-secret", "[key]"));
        let err = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded for sk-ant-secret\"}}\n\n";
        let e = events(&s.push(err.as_bytes()));
        assert_eq!(e[0]["error"]["message"], "Anthropic: Overloaded for [key]");
        assert_eq!(e[0]["error"]["type"], "overloaded_error");
        assert_eq!(e[1], json!("[DONE]"));
        assert!(s.push(b"data: {\"type\":\"message_stop\"}\n\n").is_empty(), "nothing after the end");

        let mut s = Stream::new(1, false, str::to_string);
        s.push(&EVENTS.as_bytes()[..200]);
        let e = events(&s.end());
        assert!(e[0]["error"]["message"].as_str().unwrap().contains("ended before the reply was complete"));
        assert_eq!(e[1], json!("[DONE]"));
    }

    #[test]
    fn tools_calls_and_results_go_across_in_anthropics_shape() {
        let req = json!({
            "messages": [
                {"role": "system", "content": "Use tools."},
                {"role": "user", "content": "Weather in Paris and Rome?"},
                {"role": "assistant", "content": "Looking.", "tool_calls": [
                    {"id": "toolu_1", "type": "function", "function": {"name": "weather", "arguments": "{\"city\":\"Paris\"}"}},
                    {"id": "toolu_2", "type": "function", "function": {"name": "weather", "arguments": ""}},
                ]},
                {"role": "tool", "tool_call_id": "toolu_1", "content": "Sunny"},
                {"role": "tool", "tool_call_id": "toolu_2", "content": [{"type": "text", "text": "Rain"}]},
                {"role": "user", "content": "And tomorrow?"},
            ],
            "tools": [{"type": "function", "function": {"name": "weather", "description": "The weather.", "parameters": {"type": "object", "properties": {"city": {"type": "string"}}}}},
                      {"type": "function", "function": {"name": "clock"}}],
            "tool_choice": "required",
            "parallel_tool_calls": false,
        });
        let t = request(&req, "m", None, None).unwrap();
        assert_eq!(
            t.body["tools"],
            json!([
                {"name": "weather", "description": "The weather.", "input_schema": {"type": "object", "properties": {"city": {"type": "string"}}}},
                {"name": "clock", "input_schema": {"type": "object", "properties": {}}},
            ])
        );
        assert_eq!(t.body["tool_choice"], json!({"type": "any", "disable_parallel_tool_use": true}));
        assert_eq!(
            t.body["messages"],
            json!([
                {"role": "user", "content": "Weather in Paris and Rome?"},
                {"role": "assistant", "content": [
                    {"type": "text", "text": "Looking."},
                    {"type": "tool_use", "id": "toolu_1", "name": "weather", "input": {"city": "Paris"}},
                    {"type": "tool_use", "id": "toolu_2", "name": "weather", "input": {}},
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "toolu_1", "content": "Sunny"},
                    {"type": "tool_result", "tool_use_id": "toolu_2", "content": "Rain"},
                    {"type": "text", "text": "And tomorrow?"},
                ]},
            ])
        );
        let choice = |c: Value| {
            request(&json!({"messages": [{"role": "user", "content": "x"}], "tool_choice": c}), "m", None, None)
                .unwrap()
                .body["tool_choice"]
                .clone()
        };
        assert_eq!(choice(json!("auto")), json!({"type": "auto"}));
        assert_eq!(choice(json!("none")), json!({"type": "none"}));
        assert_eq!(
            choice(json!({"type": "function", "function": {"name": "clock"}})),
            json!({"type": "tool", "name": "clock"})
        );
        assert_eq!(choice(Value::Null), Value::Null);
    }

    #[test]
    fn a_reply_with_tool_calls_comes_back_as_tool_calls_and_goes_back_whole() {
        let turns = Turns::default();
        let content = json!([
            {"type": "thinking", "thinking": "", "signature": "sig-abc"},
            {"type": "text", "text": "Checking."},
            {"type": "tool_use", "id": "toolu_9", "name": "weather", "input": {"city": "Oslo"}},
        ]);
        let resp =
            json!({"id": "msg_2", "model": "claude-x", "content": content, "stop_reason": "tool_use", "usage": {}});
        let r = reply(&resp, 7, Some(&turns));
        assert_eq!(r["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(r["choices"][0]["message"]["content"], "Checking.");
        assert_eq!(
            r["choices"][0]["message"]["tool_calls"],
            json!([{"id": "toolu_9", "type": "function", "function": {"name": "weather", "arguments": "{\"city\":\"Oslo\"}"}}])
        );
        // The next request carries the call: the reply goes back whole, thinking and signature included.
        let next = json!({"messages": [
            {"role": "user", "content": "Oslo?"},
            {"role": "assistant", "content": "Checking.", "tool_calls": r["choices"][0]["message"]["tool_calls"]},
            {"role": "tool", "tool_call_id": "toolu_9", "content": "Snow"},
        ]});
        let t = request(&next, "m", None, Some(&turns)).unwrap();
        assert_eq!(t.body["messages"][1]["content"], content);
        // Without the kept reply, the calls are rebuilt from OpenAI's shape.
        let t = request(&next, "m", None, Some(&Turns::default())).unwrap();
        assert_eq!(
            t.body["messages"][1]["content"][1],
            json!({"type": "tool_use", "id": "toolu_9", "name": "weather", "input": {"city": "Oslo"}})
        );
    }

    const TOOL_EVENTS: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_3\",\"model\":\"claude-x\",\"usage\":{\"input_tokens\":5}}}\n\n\
        event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n\
        event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig-xyz\"}}\n\n\
        event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
        event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_5\",\"name\":\"read_page\",\"input\":{}}}\n\n\
        event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"url\\\": \\\"https://\"}}\n\n\
        event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"example.com/\\\"}\"}}\n\n\
        event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n\
        event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":9}}\n\n\
        event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

    #[test]
    fn a_streamed_tool_call_comes_as_openais_tool_call_deltas_and_is_kept() {
        let turns = std::sync::Arc::new(Turns::default());
        let mut s = Stream::new(9, false, str::to_string).with_turns(turns.clone());
        let mut chunks = Vec::new();
        for b in TOOL_EVENTS.as_bytes() {
            chunks.extend(s.push(std::slice::from_ref(b)));
        }
        let e = events(&chunks);
        assert_eq!(
            e[1]["choices"][0]["delta"],
            json!({"tool_calls": [{"index": 0, "id": "toolu_5", "type": "function", "function": {"name": "read_page", "arguments": ""}}]})
        );
        let args: String = e
            .iter()
            .filter_map(|c| c["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"].as_str())
            .collect();
        assert_eq!(args, "{\"url\": \"https://example.com/\"}");
        assert!(e.iter().any(|c| c["choices"][0]["finish_reason"] == "tool_calls"));
        assert_eq!(e.last().unwrap(), &json!("[DONE]"));
        assert_eq!(
            turns.recall(&["toolu_5".to_string()]).unwrap(),
            json!([
                {"type": "thinking", "thinking": "", "signature": "sig-xyz"},
                {"type": "tool_use", "id": "toolu_5", "name": "read_page", "input": {"url": "https://example.com/"}},
            ])
        );
        assert!(turns.recall(&["other".to_string()]).is_none());
    }
}
