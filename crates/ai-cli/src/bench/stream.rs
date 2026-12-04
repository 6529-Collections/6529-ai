//! Reads a streamed chat reply as it arrives: when the first chunk with
//! text came, the last, the usage, and an error the stream carried.

use std::time::Instant;

use serde_json::Value;

#[derive(Debug, Default)]
pub struct Reader {
    line: Vec<u8>,
    pub first: Option<Instant>,
    pub last: Option<Instant>,
    /// Chunks with text, reasoning or a tool call.
    pub chunks: u64,
    pub completion_tokens: Option<u64>,
    pub prompt_tokens: Option<u64>,
    /// The message of an error object the stream sent.
    pub error: Option<String>,
}

impl Reader {
    pub fn feed(&mut self, data: &[u8], now: Instant) {
        for part in data.split_inclusive(|b| *b == b'\n') {
            self.line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                let line = std::mem::take(&mut self.line);
                self.read_line(&line, now);
            }
        }
    }

    fn read_line(&mut self, line: &[u8], now: Instant) {
        let Some(payload) = line.trim_ascii().strip_prefix(b"data:") else { return };
        let payload = payload.trim_ascii();
        if payload == b"[DONE]" {
            return;
        }
        let Ok(v) = serde_json::from_slice::<Value>(payload) else { return };
        if let Some(e) = v.get("error") {
            let msg = e.get("message").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| e.to_string());
            self.error = Some(msg);
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            self.completion_tokens = u["completion_tokens"].as_u64().or(self.completion_tokens);
            self.prompt_tokens = u["prompt_tokens"].as_u64().or(self.prompt_tokens);
        }
        let text = |v: &Value| v.as_str().is_some_and(|s| !s.is_empty());
        let carries = v["choices"].as_array().is_some_and(|cs| {
            cs.iter().any(|c| {
                let d = &c["delta"];
                // llama.cpp streams reasoning as reasoning_content, vLLM
                // as reasoning.
                text(&d["content"])
                    || text(&d["reasoning_content"])
                    || text(&d["reasoning"])
                    || d["tool_calls"].as_array().is_some_and(|t| !t.is_empty())
                    || text(&c["text"])
            })
        });
        if carries {
            self.first.get_or_insert(now);
            self.last = Some(now);
            self.chunks += 1;
        }
    }

    /// Tokens after the first over the seconds from the first to the
    /// last: the usage's count when the stream gave one, else one a chunk.
    pub fn tokens_per_second(&self) -> Option<f64> {
        let tokens = self.completion_tokens.unwrap_or(self.chunks);
        let span = self.last?.saturating_duration_since(self.first?).as_secs_f64();
        (tokens >= 2 && span > 0.0).then(|| (tokens - 1) as f64 / span)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_stream_gives_its_times_and_usage() {
        let t0 = Instant::now();
        let mut r = Reader::default();
        r.feed(b"data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n", t0);
        assert_eq!(r.first, None, "a chunk with no text isn't the first token");
        r.feed(
            b"data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Hm\"}}]}\n\nda",
            t0 + Duration::from_millis(300),
        );
        r.feed(b"ta: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n", t0 + Duration::from_millis(800));
        r.feed(
            b"data: {\"choices\":[],\"usage\":{\"completion_tokens\":11,\"prompt_tokens\":42}}\n\ndata: [DONE]\n\n",
            t0 + Duration::from_millis(800),
        );
        assert_eq!(r.first, Some(t0 + Duration::from_millis(300)));
        assert_eq!(r.chunks, 2);
        assert_eq!((r.completion_tokens, r.prompt_tokens), (Some(11), Some(42)));
        // 10 tokens after the first in half a second.
        assert_eq!(r.tokens_per_second(), Some(20.0));
        assert_eq!(r.error, None);
    }

    #[test]
    fn vllms_reasoning_is_a_token_as_llama_cpps_is() {
        let t0 = Instant::now();
        let mut r = Reader::default();
        r.feed(b"data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n", t0);
        r.feed(b"data: {\"choices\":[{\"delta\":{\"reasoning\":\"Hm\"}}]}\n\n", t0 + Duration::from_millis(40));
        r.feed(b"data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n", t0 + Duration::from_millis(140));
        assert_eq!(r.first, Some(t0 + Duration::from_millis(40)));
        assert_eq!(r.chunks, 2);
        assert_eq!(r.tokens_per_second(), Some(10.0));
    }

    #[test]
    fn an_error_in_the_stream_is_kept() {
        let mut r = Reader::default();
        r.feed(b"data: {\"error\":{\"code\":500,\"message\":\"the context is full\"}}\n\n", Instant::now());
        assert_eq!(r.error.as_deref(), Some("the context is full"));
        assert_eq!(r.tokens_per_second(), None);
    }
}
