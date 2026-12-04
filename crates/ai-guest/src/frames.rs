//! The agent protocol's frames, read and written with blocking I/O: one
//! type byte, a big-endian u32 length, the payload. `ai_host::agent` is the
//! host's side and describes the frame types.

use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

use ai_host::agent::{AgentExit, EXIT, MAX_FRAME};

pub fn write_frame<W: Write>(w: &mut W, kind: u8, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len()).map_err(|_| io::Error::other("frame too long"))?;
    // One write per frame, so frames from two threads never interleave
    // even where the caller's lock is all that orders them.
    let mut frame = Vec::with_capacity(5 + payload.len());
    frame.push(kind);
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(payload);
    w.write_all(&frame)?;
    w.flush()
}

/// `None` at a clean end of stream between frames.
pub fn read_frame<R: Read>(r: &mut R) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; 5];
    match r.read(&mut head[..1]) {
        Ok(0) => return Ok(None),
        Ok(_) => {}
        Err(e) => return Err(e),
    }
    r.read_exact(&mut head[1..])?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("frame of {len} bytes")));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload)?;
    Ok(Some((head[0], payload)))
}

/// The write side of one connection, shared by the threads that copy a
/// command's output. Once the exit frame is sent, nothing more is: output
/// a background process writes after its command exits is dropped.
pub struct Sender<W: Write> {
    inner: Arc<Mutex<Option<W>>>,
}

impl<W: Write> Clone for Sender<W> {
    fn clone(&self) -> Self {
        Sender { inner: self.inner.clone() }
    }
}

impl<W: Write> Sender<W> {
    pub fn new(w: W) -> Sender<W> {
        Sender { inner: Arc::new(Mutex::new(Some(w))) }
    }

    pub fn send(&self, kind: u8, payload: &[u8]) -> io::Result<()> {
        let mut w = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match w.as_mut() {
            Some(w) => write_frame(w, kind, payload),
            None => Err(io::Error::new(io::ErrorKind::BrokenPipe, "the exit frame was sent")),
        }
    }

    /// Sends the exit frame, the last one.
    pub fn exit(&self, code: Option<i32>) -> io::Result<()> {
        let mut w = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let payload = serde_json::to_vec(&AgentExit { code }).map_err(io::Error::other)?;
        let result = match w.as_mut() {
            Some(w) => write_frame(w, EXIT, &payload),
            None => Ok(()),
        };
        *w = None;
        result
    }
}

/// Turns writes into frames of one type, 64 KiB at a time.
pub struct FrameWriter<W: Write> {
    sender: Sender<W>,
    kind: u8,
    buf: Vec<u8>,
}

const CHUNK: usize = 64 * 1024;

impl<W: Write> FrameWriter<W> {
    pub fn new(sender: Sender<W>, kind: u8) -> FrameWriter<W> {
        FrameWriter { sender, kind, buf: Vec::with_capacity(CHUNK) }
    }
}

impl<W: Write> Write for FrameWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = data.len().min(CHUNK - self.buf.len());
        self.buf.extend_from_slice(&data[..n]);
        if self.buf.len() == CHUNK {
            self.flush()?;
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.buf.is_empty() {
            self.sender.send(self.kind, &self.buf)?;
            self.buf.clear();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_and_a_huge_one_is_refused() {
        let mut buf = Vec::new();
        write_frame(&mut buf, 4, b"hello").unwrap();
        write_frame(&mut buf, 3, b"").unwrap();
        let mut r = &buf[..];
        assert_eq!(read_frame(&mut r).unwrap(), Some((4, b"hello".to_vec())));
        assert_eq!(read_frame(&mut r).unwrap(), Some((3, Vec::new())));
        assert_eq!(read_frame(&mut r).unwrap(), None);

        let huge = [4u8, 0xff, 0xff, 0xff, 0xff];
        assert_eq!(read_frame(&mut &huge[..]).unwrap_err().kind(), io::ErrorKind::InvalidData);
        // A stream cut inside a frame is an error, not a clean end.
        assert!(read_frame(&mut &buf[..7]).is_err());
    }

    #[test]
    fn nothing_follows_the_exit_frame() {
        let out = Sender::new(Vec::new());
        out.send(4, b"a").unwrap();
        out.exit(Some(0)).unwrap();
        assert_eq!(out.send(4, b"late").unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        out.exit(Some(1)).unwrap();
    }

    #[test]
    fn the_frame_writer_sends_whole_chunks() {
        let shared = Arc::new(Mutex::new(Vec::new()));
        struct Shared(Arc<Mutex<Vec<u8>>>);
        impl Write for Shared {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut w = FrameWriter::new(Sender::new(Shared(shared.clone())), 4);
        w.write_all(&vec![7u8; CHUNK + 10]).unwrap();
        w.flush().unwrap();
        let bytes = shared.lock().unwrap().clone();
        let mut r = &bytes[..];
        assert_eq!(read_frame(&mut r).unwrap().unwrap().1.len(), CHUNK);
        assert_eq!(read_frame(&mut r).unwrap().unwrap().1.len(), 10);
        assert_eq!(read_frame(&mut r).unwrap(), None);
    }
}
