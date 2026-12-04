//! Server-Sent Events, read as they arrive: what an MCP server sends when
//! it answers a POST with `text/event-stream`.

/// Reads events from chunks of a stream. An event's `data` lines are
/// joined with newlines; comments, `id` and `retry` lines are dropped.
#[derive(Debug, Default)]
pub struct SseReader {
    buf: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
}

/// One event: its type, when it named one, and its data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub event: Option<String>,
    pub data: String,
}

/// The most bytes one event may hold before the stream counts as broken.
pub const MAX_EVENT: usize = 8 << 20;

impl SseReader {
    /// Takes the next chunk, and gives back the events it completed. An
    /// event over [`MAX_EVENT`] bytes is an error.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Event>, String> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(end) = self.buf.iter().position(|b| *b == b'\n') {
            let mut line: Vec<u8> = self.buf.drain(..=end).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line = String::from_utf8_lossy(&line).into_owned();
            if let Some(e) = self.line(&line) {
                out.push(e);
            }
        }
        let held = self.buf.len() + self.data.iter().map(String::len).sum::<usize>();
        if held > MAX_EVENT {
            return Err(format!("an event in the stream is over {MAX_EVENT} bytes"));
        }
        Ok(out)
    }

    /// The event left open when the stream ends, if it has data.
    pub fn finish(&mut self) -> Option<Event> {
        if !self.buf.is_empty() {
            let line = String::from_utf8_lossy(&std::mem::take(&mut self.buf)).into_owned();
            if let Some(e) = self.line(line.trim_end_matches('\r')) {
                return Some(e);
            }
        }
        self.dispatch()
    }

    fn line(&mut self, line: &str) -> Option<Event> {
        if line.is_empty() {
            return self.dispatch();
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "data" => self.data.push(value.to_string()),
            "event" => self.event = Some(value.to_string()),
            _ => {}
        }
        None
    }

    fn dispatch(&mut self) -> Option<Event> {
        let event = self.event.take();
        if self.data.is_empty() {
            return None;
        }
        let data = std::mem::take(&mut self.data).join("\n");
        Some(Event { event, data })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_read_across_chunks_and_line_endings() {
        let mut r = SseReader::default();
        assert!(r.push(b": ping\n\nid: 1\nda").unwrap().is_empty());
        let got = r.push(b"ta: {\"a\":1}\r\n\r\nevent: message\ndata: x\ndata: y\n\n").unwrap();
        assert_eq!(
            got,
            vec![
                Event { event: None, data: "{\"a\":1}".into() },
                Event { event: Some("message".into()), data: "x\ny".into() }
            ]
        );
        assert!(r.push(b"data: last").unwrap().is_empty());
        assert_eq!(r.finish(), Some(Event { event: None, data: "last".into() }));
        assert_eq!(r.finish(), None);
    }

    #[test]
    fn an_endless_event_is_an_error() {
        let mut r = SseReader::default();
        let big = vec![b'a'; MAX_EVENT + 1];
        assert!(r.push(&big).is_err());
    }
}
