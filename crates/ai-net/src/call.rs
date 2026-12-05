//! What a request on the network asks for beyond a chat stream: its route,
//! the file a transcription uploads, the tool calls in a streamed reply,
//! and a reply that comes back whole.
//!
//! | Route | Engine's model | Reply on the stream |
//! | --- | --- | --- |
//! | `chat/completions` | chat | `tokens` frames: text, reasoning text and tool-call deltas |
//! | `completions` | chat | `tokens` frames: text |
//! | `embeddings` | embeddings | `reply`, then `data` frames with the engine's JSON |
//! | `images/generations` | image | `reply`, then `data` frames with the engine's JSON |
//! | `audio/transcriptions` | speech-to-text | the requester's `data` frames with the audio after `accepted`; then `reply` and `data` |
//!
//! On any route, an engine's reply other than HTTP 2xx comes back whole,
//! with its status, so the requester can pass it on as it came.

use std::time::Duration;

use ai_keys::{keccak256, B32};
use base64::Engine as _;
use futures::io::{AsyncRead, AsyncWrite};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::frames::Frame;
use crate::signed::canonical;
use crate::wire::{read_frame, write_frame, WireError};

/// An OpenAI route the network carries, named by its path under `/v1/`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Route {
    #[default]
    #[serde(rename = "chat/completions")]
    Chat,
    #[serde(rename = "completions")]
    Completions,
    #[serde(rename = "embeddings")]
    Embeddings,
    #[serde(rename = "images/generations")]
    Images,
    #[serde(rename = "audio/transcriptions")]
    Transcriptions,
}

/// The models' modalities, as offers name them: the service's own names.
pub const MODALITIES: [&str; 4] = ["chat", "embeddings", "image", "speech-to-text"];

impl Route {
    pub const ALL: [Route; 5] =
        [Route::Chat, Route::Completions, Route::Embeddings, Route::Images, Route::Transcriptions];

    /// The path under `/v1/`, which is also its name on the wire.
    pub fn path(self) -> &'static str {
        match self {
            Route::Chat => "chat/completions",
            Route::Completions => "completions",
            Route::Embeddings => "embeddings",
            Route::Images => "images/generations",
            Route::Transcriptions => "audio/transcriptions",
        }
    }

    /// The modality of the models that answer it.
    pub fn modality(self) -> &'static str {
        match self {
            Route::Chat | Route::Completions => "chat",
            Route::Embeddings => "embeddings",
            Route::Images => "image",
            Route::Transcriptions => "speech-to-text",
        }
    }

    /// Whether the reply streams as `tokens` frames. The other routes'
    /// replies come whole.
    pub fn streams(self) -> bool {
        matches!(self, Route::Chat | Route::Completions)
    }
}

impl std::fmt::Display for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.path())
    }
}

/// The audio file of a transcription.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upload {
    /// The file's name, as the client's form gave it.
    pub name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// One request: the route, the request's JSON, and the file it uploads.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub route: Route,
    /// For a transcription, the form's fields other than the file, each a
    /// string, or an array of strings for a field the form repeats.
    pub request: Value,
    pub upload: Option<Upload>,
}

impl Call {
    /// A chat request.
    pub fn chat(request: Value) -> Call {
        Call { route: Route::Chat, request, upload: None }
    }
}

/// The largest file a transcription uploads: OpenAI's own limit.
pub const MAX_UPLOAD_BYTES: usize = 25 << 20;
/// The largest whole reply, such as a set of images.
pub const MAX_REPLY_BYTES: usize = 64 << 20;
/// The bytes in one `data` frame, before base64.
pub const DATA_CHUNK: usize = 128 << 10;
/// The most a requester holds of a streamed reply, over every provider that
/// serves part of it: its text, its reasoning text and its tool-call
/// deltas as JSON, together. A provider that sends more ends the request.
pub const MAX_STREAMED_BYTES: usize = 16 << 20;
/// The most `tokens` frames a streamed reply takes.
pub const MAX_STREAMED_FRAMES: usize = 1 << 20;
/// The most tool-call deltas a streamed reply takes.
pub const MAX_TOOL_DELTAS: usize = 1 << 16;
/// A `data` frame at most: a chunk in base64, and room for the rest.
pub const MAX_DATA_FRAME: usize = DATA_CHUNK * 4 / 3 + 1024;

/// The file a transcription's request names in `file`: what the `data`
/// frames after `accepted` carry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileMeta {
    pub name: String,
    pub content_type: String,
    pub bytes: u64,
    /// SHA-256 of the file, 64 lowercase hex digits.
    pub sha256: String,
}

/// SHA-256 of `bytes`, lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

impl FileMeta {
    pub fn of(u: &Upload) -> FileMeta {
        FileMeta {
            name: u.name.clone(),
            content_type: u.content_type.clone(),
            bytes: u.bytes.len() as u64,
            sha256: sha256_hex(&u.bytes),
        }
    }
}

/// The file a request on `route` uploads, from its `file` field: a
/// transcription must name one, and no other route does.
///
/// # Errors
///
/// A missing or malformed `file`, or one over [`MAX_UPLOAD_BYTES`].
pub fn file_of(route: Route, request: &Value) -> Result<Option<FileMeta>, String> {
    if route != Route::Transcriptions {
        return Ok(None);
    }
    let meta: FileMeta = serde_json::from_value(request.get("file").cloned().unwrap_or(Value::Null)).map_err(|e| {
        format!("a transcription's request names its file as {{name, contentType, bytes, sha256}}: {e}")
    })?;
    if meta.bytes == 0 || meta.bytes > MAX_UPLOAD_BYTES as u64 {
        return Err(format!("the audio file has {} bytes; the network takes 1 to {MAX_UPLOAD_BYTES}", meta.bytes));
    }
    let hex = meta.sha256.len() == 64 && meta.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !hex {
        return Err("the file's sha256 must be 64 lowercase hex digits".into());
    }
    for (what, s) in [("name", &meta.name), ("contentType", &meta.content_type)] {
        if s.len() > 256 || s.chars().any(char::is_control) {
            return Err(format!("the file's {what} must be at most 256 characters without control characters"));
        }
    }
    Ok(Some(meta))
}

/// `keccak256(saltOut || text || 0x00 || reasoning)`, with
/// `|| 0x00 || JCS(tools)` added when the reply has tool-call deltas: the
/// commitment to a streamed reply, as the provider sent it.
pub fn reply_commit(salt: &B32, text: &str, reasoning: &str, tools: &[Value]) -> B32 {
    let mut b = salt.to_vec();
    b.extend_from_slice(&reply_bytes(text, reasoning, tools));
    keccak256(&b)
}

/// A streamed reply's bytes, as [`reply_commit`] and the typed receipt's
/// output commitment hash them: `text || 0x00 || reasoning`, with
/// `|| 0x00 || JCS(tools)` when the reply has tool-call deltas.
pub fn reply_bytes(text: &str, reasoning: &str, tools: &[Value]) -> Vec<u8> {
    let mut b = Vec::with_capacity(text.len() + reasoning.len() + 1);
    b.extend_from_slice(text.as_bytes());
    b.push(0);
    b.extend_from_slice(reasoning.as_bytes());
    if !tools.is_empty() {
        b.push(0);
        let v = Value::Array(tools.to_vec());
        b.extend_from_slice(&canonical(&v).unwrap_or_else(|_| v.to_string().into_bytes()));
    }
    b
}

/// A streamed reply's bytes as the typed receipt's output commitment hashes
/// them: [`reply_bytes`], with the tool-call deltas in the RFC 8785 form
/// that takes any number ([`crate::signed::canonical_any`]). The JSON
/// receipt keeps [`reply_bytes`], as 0.1.0-rc.9.1 peers check it.
pub fn typed_reply_bytes(text: &str, reasoning: &str, tools: &[Value]) -> Vec<u8> {
    let mut b = Vec::with_capacity(text.len() + reasoning.len() + 1);
    b.extend_from_slice(text.as_bytes());
    b.push(0);
    b.extend_from_slice(reasoning.as_bytes());
    if !tools.is_empty() {
        b.push(0);
        b.extend_from_slice(&crate::signed::canonical_any(&Value::Array(tools.to_vec())));
    }
    b
}

/// `keccak256(saltOut || 0xff || body)`: the commitment to a whole reply.
/// No UTF-8 text starts with the byte 0xff, so it never equals a streamed
/// reply's.
pub fn body_commit(salt: &B32, body: &[u8]) -> B32 {
    let mut b = Vec::with_capacity(salt.len() + 1 + body.len());
    b.extend_from_slice(salt);
    b.push(0xff);
    b.extend_from_slice(body);
    keccak256(&b)
}

/// A whole reply's bytes, as [`body_commit`] and the typed receipt's output
/// commitment hash them: `0xff || body`.
pub fn body_bytes(body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(1 + body.len());
    b.push(0xff);
    b.extend_from_slice(body);
    b
}

/// A whole reply's [`body_commit`], and `keccak256` of its
/// [`body_bytes`], which the typed receipt's output commitment takes, from
/// one copy of a reply of up to 64 MiB.
pub fn whole_hashes(salt: &B32, body: &[u8]) -> (B32, B32) {
    let mut b = Vec::with_capacity(salt.len() + 1 + body.len());
    b.extend_from_slice(salt);
    b.push(0xff);
    b.extend_from_slice(body);
    (keccak256(&b), keccak256(&b[salt.len()..]))
}

/// Writes `bytes` as `data` frames of [`DATA_CHUNK`] bytes each.
///
/// # Errors
///
/// The stream failed.
pub(crate) async fn write_data<W: AsyncWrite + Unpin>(w: &mut W, bytes: &[u8]) -> Result<(), WireError> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let mut from = 0usize;
    for chunk in bytes.chunks(DATA_CHUNK) {
        let f = Frame::Data { from: from as u64, data: b64.encode(chunk) };
        write_frame(w, &f, MAX_DATA_FRAME).await?;
        from += chunk.len();
    }
    Ok(())
}

/// Reads `total` bytes of `data` frames, in order, each within `gap` of
/// the one before.
///
/// # Errors
///
/// A frame out of order or of another kind, bad base64, more bytes than
/// announced, a broken stream, or a gap longer than `gap`.
pub(crate) async fn read_data<R: AsyncRead + Unpin>(r: &mut R, total: u64, gap: Duration) -> Result<Vec<u8>, String> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let mut out = Vec::with_capacity((total as usize).min(1 << 20));
    while (out.len() as u64) < total {
        let f = match tokio::time::timeout(gap, read_frame::<_, Frame>(r, MAX_DATA_FRAME)).await {
            Ok(Ok(f)) => f,
            Ok(Err(e)) => return Err(format!("the stream broke after {} of {total} bytes: {e}", out.len())),
            Err(_) => return Err(format!("nothing for {} s after {} of {total} bytes", gap.as_secs_f32(), out.len())),
        };
        let Frame::Data { from, data } = f else {
            return Err(format!("a frame other than data after {} of {total} bytes", out.len()));
        };
        if from != out.len() as u64 {
            return Err(format!("data from byte {from} after {}", out.len()));
        }
        let chunk = b64.decode(data.as_bytes()).map_err(|e| format!("data that isn't base64: {e}"))?;
        if chunk.is_empty() || chunk.len() > DATA_CHUNK || out.len() as u64 + chunk.len() as u64 > total {
            return Err(format!("a data frame of {} bytes, after {} of {total}", chunk.len(), out.len()));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// The engine's request for `route`: `model` is the provider's own name,
/// `x6529` goes, a streamed route streams with its usage, and a whole
/// route doesn't stream. A transcription's `file` goes, since the upload
/// carries it.
pub(crate) fn engine_request(route: Route, request: &Value, model: &str) -> Value {
    let mut r = request.clone();
    if let Some(obj) = r.as_object_mut() {
        obj.insert("model".into(), Value::String(model.to_string()));
        obj.remove("x6529");
        if route.streams() {
            obj.insert("stream".into(), Value::Bool(true));
            obj.insert("stream_options".into(), json!({"include_usage": true}));
        } else {
            obj.remove("stream");
            obj.remove("stream_options");
        }
        if route == Route::Transcriptions {
            obj.remove("file");
        }
    }
    r
}

/// Tool-call deltas put together into whole tool calls, as a reply that
/// doesn't stream holds them: by `index`, the `id` of the first delta that
/// has one, the `type` the deltas give (`function` unless they say), and
/// `function.name` and `function.arguments` joined in order.
pub fn assemble_tool_calls(deltas: &[Value]) -> Vec<Value> {
    // Each delta finds its call by index in a map, and appends to its
    // strings in place, so the work grows with the deltas' length alone.
    #[derive(Default)]
    struct Whole {
        id: String,
        kind: String,
        name: String,
        arguments: String,
    }
    let mut calls: std::collections::BTreeMap<u64, Whole> = std::collections::BTreeMap::new();
    for (n, d) in deltas.iter().enumerate() {
        let index = d.get("index").and_then(Value::as_u64).unwrap_or(n as u64);
        let call = calls.entry(index).or_default();
        if let Some(v) = d.get("id").and_then(Value::as_str).filter(|v| !v.is_empty()) {
            if call.id.is_empty() {
                call.id = v.to_string();
            }
        }
        if let Some(v) = d.get("type").and_then(Value::as_str).filter(|v| !v.is_empty()) {
            call.kind = v.to_string();
        }
        if let Some(v) = d.pointer("/function/name").and_then(Value::as_str) {
            call.name.push_str(v);
        }
        if let Some(v) = d.pointer("/function/arguments").and_then(Value::as_str) {
            call.arguments.push_str(v);
        }
    }
    calls
        .into_values()
        .map(|c| {
            let kind = if c.kind.is_empty() { "function".to_string() } else { c.kind };
            json!({"id": c.id, "type": kind, "function": {"name": c.name, "arguments": c.arguments}})
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::io::Cursor;

    /// The hash that names a transcription's audio, against Python's hashlib.
    #[test]
    fn an_audio_hash_is_the_known_answer() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            sha256_hex(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn routes_have_their_paths_and_modalities() {
        for r in Route::ALL {
            let text = serde_json::to_string(&r).unwrap();
            assert_eq!(text, format!("\"{}\"", r.path()));
            assert_eq!(serde_json::from_str::<Route>(&text).unwrap(), r);
            assert!(MODALITIES.contains(&r.modality()));
        }
        assert!(Route::Chat.streams() && Route::Completions.streams() && !Route::Images.streams());
        assert_eq!(Route::default(), Route::Chat);
    }

    #[tokio::test]
    async fn data_frames_round_trip_and_bad_ones_are_refused() {
        let body: Vec<u8> = (0..DATA_CHUNK * 2 + 77).map(|i| (i % 251) as u8).collect();
        let mut buf = Cursor::new(Vec::new());
        write_data(&mut buf, &body).await.unwrap();
        let bytes = buf.into_inner();
        let back = read_data(&mut Cursor::new(bytes.clone()), body.len() as u64, Duration::from_secs(1)).await;
        assert_eq!(back.unwrap(), body);
        // Fewer bytes than announced: the stream ends first.
        let short = read_data(&mut Cursor::new(bytes), body.len() as u64 + 1, Duration::from_secs(1)).await;
        assert!(short.is_err());
        let mut buf = Cursor::new(Vec::new());
        write_frame(&mut buf, &Frame::Data { from: 5, data: "AAAA".into() }, 1024).await.unwrap();
        let e = read_data(&mut Cursor::new(buf.into_inner()), 3, Duration::from_secs(1)).await.unwrap_err();
        assert!(e.contains("from byte 5"), "{e}");
    }

    #[test]
    fn a_transcription_names_its_file() {
        let meta = FileMeta::of(&Upload { name: "a.wav".into(), content_type: "audio/wav".into(), bytes: vec![1, 2] });
        let req = json!({"model": "w", "file": meta});
        assert_eq!(file_of(Route::Transcriptions, &req).unwrap(), Some(meta.clone()));
        assert_eq!(file_of(Route::Chat, &req).unwrap(), None);
        assert!(file_of(Route::Transcriptions, &json!({"model": "w"})).is_err());
        let mut big = meta.clone();
        big.bytes = MAX_UPLOAD_BYTES as u64 + 1;
        assert!(file_of(Route::Transcriptions, &json!({"file": big})).is_err());
        let mut upper = meta;
        upper.sha256 = upper.sha256.to_uppercase();
        assert!(file_of(Route::Transcriptions, &json!({"file": upper})).is_err());
    }

    #[test]
    fn commitments_keep_replies_apart() {
        let s = [7u8; 32];
        assert_eq!(reply_commit(&s, "a", "b", &[]), crate::frames::output_commit(&s, "a", "b"));
        let tools = vec![json!({"index": 0, "function": {"name": "f"}})];
        assert_ne!(reply_commit(&s, "a", "b", &tools), reply_commit(&s, "a", "b", &[]));
        assert_ne!(body_commit(&s, b"a\0b"), reply_commit(&s, "a", "b", &[]));
    }

    #[test]
    fn engine_requests_carry_the_providers_name() {
        let r = engine_request(Route::Chat, &json!({"model": "x@1", "x6529": {}, "messages": []}), "x");
        assert_eq!((r["model"].as_str(), r["stream"].as_bool()), (Some("x"), Some(true)));
        assert!(r.get("x6529").is_none());
        let r = engine_request(Route::Images, &json!({"model": "i", "stream": true, "prompt": "p"}), "img");
        assert!(r.get("stream").is_none());
        let r = engine_request(Route::Transcriptions, &json!({"model": "w", "file": {}}), "w");
        assert!(r.get("file").is_none());
    }

    #[test]
    fn tool_call_deltas_join_by_index() {
        let deltas = vec![
            json!({"index": 0, "id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": ""}}),
            json!({"index": 0, "function": {"arguments": "{\"city\":"}}),
            json!({"index": 1, "id": "call_2", "type": "function", "function": {"name": "now", "arguments": "{}"}}),
            json!({"index": 0, "function": {"arguments": "\"Oslo\"}"}}),
        ];
        let calls = assemble_tool_calls(&deltas);
        assert_eq!(
            calls,
            vec![
                json!({"id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":\"Oslo\"}"}}),
                json!({"id": "call_2", "type": "function", "function": {"name": "now", "arguments": "{}"}}),
            ]
        );
    }
}
