//! OpenAI's transcription form as the engines take it: whisper-server's own
//! form for `/inference`, or the client's form for an upstream under its
//! model name. The local route and requests from the network both use it,
//! so a provider answers a requester's transcription as it would answer
//! its own.
//!
//! On the network a transcription travels as JSON, the form's fields, with
//! the audio file beside it; [`call_of`] and [`parts_of`] go between the
//! two.

use bytes::Bytes;
use serde_json::{json, Map, Value};

use crate::multipart::Part;

/// The format whisper-server answers in, for the client's
/// `response_format`: JSON for `json` and `text`, which the service turns
/// into OpenAI's reply, and the client's own for the rest.
///
/// # Errors
///
/// A format whisper-server doesn't answer in.
pub fn whisper_format(format: &str) -> Result<&str, String> {
    match format {
        "json" | "text" => Ok("json"),
        "srt" | "vtt" | "verbose_json" => Ok(format),
        other => Err(format!("response_format {other} is not supported")),
    }
}

/// whisper-server's form from the client's: the file, the format it
/// answers in, and the language, prompt and temperature when given.
/// Returns the client's `response_format` too.
///
/// # Errors
///
/// No file, or a format whisper-server doesn't answer in.
pub fn whisper_form(parts: &[Part]) -> Result<(String, Vec<Part>), String> {
    let field = |name: &str| parts.iter().find(|p| p.name == name);
    let file = field("file").ok_or("the form needs a file")?;
    let format = field("response_format").and_then(Part::as_text).unwrap_or("json").to_string();
    let mut out =
        vec![Part { name: "file".into(), ..file.clone() }, Part::text("response_format", whisper_format(&format)?)];
    for name in ["language", "prompt", "temperature"] {
        if let Some(p) = field(name) {
            out.push(p.clone());
        }
    }
    Ok((format, out))
}

/// The client's reply from whisper-server's JSON, for `json` and `text`:
/// the transcript, trimmed, as `{"text"}` or as plain text. Returns its
/// content type and bytes.
///
/// # Errors
///
/// The engine answered with an error or without a transcript: why, in
/// words.
pub fn whisper_answer(format: &str, ok: bool, bytes: &[u8]) -> Result<(&'static str, Vec<u8>), String> {
    let parsed: Option<Value> = serde_json::from_slice(bytes).ok();
    let transcript = parsed.as_ref().and_then(|v| v.get("text")).and_then(Value::as_str);
    match (ok, transcript) {
        (true, Some(t)) if format == "text" => Ok(("text/plain; charset=utf-8", t.trim().as_bytes().to_vec())),
        (true, Some(t)) => Ok(("application/json", serde_json::to_vec(&json!({"text": t.trim()})).unwrap_or_default())),
        _ => {
            let why = parsed
                .as_ref()
                .and_then(|v| v.get("error"))
                .map(|e| e.to_string())
                .unwrap_or_else(|| String::from_utf8_lossy(&bytes[..bytes.len().min(300)]).into_owned());
            Err(format!("the speech engine refused: {why}"))
        }
    }
}

/// The client's form for an upstream: every part as it came, with the
/// upstream's own name for the model in `model`.
pub fn upstream_form(parts: &[Part], upstream_model: Option<&str>) -> Vec<Part> {
    parts
        .iter()
        .map(|p| match (upstream_model, p.name.as_str()) {
            (Some(name), "model") => Part::text("model", name),
            _ => p.clone(),
        })
        .collect()
}

/// A transcription form as the network carries it: the fields other than
/// the file as JSON, each a string, or an array of strings for a field the
/// form repeats; and the file.
///
/// # Errors
///
/// No file, or a field that isn't text.
pub fn call_of(parts: &[Part]) -> Result<(Value, ai_net::Upload), String> {
    let mut fields = Map::new();
    let mut file = None;
    for p in parts {
        if p.name == "file" {
            file = Some(ai_net::Upload {
                name: p.filename.clone().unwrap_or_else(|| "audio".into()),
                content_type: p.content_type.clone().unwrap_or_else(|| "application/octet-stream".into()),
                bytes: p.data.to_vec(),
            });
            continue;
        }
        let text = Value::String(p.as_text().ok_or_else(|| format!("the form's {} is not text", p.name))?.to_string());
        match fields.get_mut(&p.name) {
            Some(Value::Array(a)) => a.push(text),
            Some(one) => *one = Value::Array(vec![one.clone(), text]),
            None => {
                fields.insert(p.name.clone(), text);
            }
        }
    }
    Ok((Value::Object(fields), file.ok_or("the form needs a file")?))
}

/// The form back from the network's JSON and file, as [`call_of`] made
/// them. A field that is neither a string nor an array of strings is left
/// out.
pub fn parts_of(request: &Value, upload: &ai_net::Upload) -> Vec<Part> {
    let mut parts = Vec::new();
    if let Some(fields) = request.as_object() {
        for (name, v) in fields {
            let values: Vec<&str> = match v {
                Value::String(s) => vec![s],
                Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
                _ => vec![],
            };
            parts.extend(values.into_iter().map(|s| Part::text(name, s)));
        }
    }
    parts.push(Part {
        name: "file".into(),
        filename: Some(upload.name.clone()),
        content_type: Some(upload.content_type.clone()),
        data: Bytes::copy_from_slice(&upload.bytes),
    });
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form() -> Vec<Part> {
        vec![
            Part::text("model", "whisper"),
            Part::text("response_format", "text"),
            Part::text("timestamp_granularities[]", "word"),
            Part::text("timestamp_granularities[]", "segment"),
            Part {
                name: "file".into(),
                filename: Some("a.wav".into()),
                content_type: Some("audio/wav".into()),
                data: Bytes::from_static(b"RIFF"),
            },
        ]
    }

    #[test]
    fn a_form_crosses_the_network_and_back() {
        let (request, upload) = call_of(&form()).unwrap();
        assert_eq!(
            request,
            json!({"model": "whisper", "response_format": "text", "timestamp_granularities[]": ["word", "segment"]})
        );
        assert_eq!((upload.name.as_str(), upload.bytes.as_slice()), ("a.wav", &b"RIFF"[..]));
        let back = parts_of(&request, &upload);
        let names: Vec<&str> = back.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            ["model", "response_format", "timestamp_granularities[]", "timestamp_granularities[]", "file"]
        );
        assert!(call_of(&form()[..4]).is_err(), "no file");
    }

    #[test]
    fn whisper_gets_its_own_form_and_answers_in_the_clients() {
        let (format, parts) = whisper_form(&form()).unwrap();
        assert_eq!(format, "text");
        assert_eq!(parts[1].as_text(), Some("json"));
        assert!(whisper_form(&[Part::text("response_format", "json")]).is_err(), "no file");
        let (ct, body) = whisper_answer("text", true, br#"{"text": " hello "}"#).unwrap();
        assert_eq!((ct, body.as_slice()), ("text/plain; charset=utf-8", &b"hello"[..]));
        let (_, body) = whisper_answer("json", true, br#"{"text": "hi"}"#).unwrap();
        assert_eq!(body, br#"{"text":"hi"}"#);
        assert!(whisper_answer("json", true, br#"{"error": "bad audio"}"#).unwrap_err().contains("bad audio"));
        assert!(whisper_format("mp3").is_err());
        let up = upstream_form(&form(), Some("whisper-1"));
        assert_eq!(up[0].as_text(), Some("whisper-1"));
    }
}
