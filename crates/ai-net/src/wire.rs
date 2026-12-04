//! Frames on a stream: a 4-byte big-endian length, then that many bytes of
//! JSON. A frame longer than its protocol allows is refused before any of
//! it is read.

use futures::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use serde::de::DeserializeOwned;
use serde::Serialize;

/// Why a frame couldn't be read or written.
#[derive(Debug)]
pub enum WireError {
    /// The stream ended cleanly before a frame began.
    Closed,
    /// The frame's length is over the limit.
    TooLong(usize, usize),
    /// The bytes aren't the JSON of the frame expected.
    Bad(String),
    Io(std::io::Error),
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WireError::Closed => f.write_str("the stream ended"),
            WireError::TooLong(n, max) => write!(f, "a frame of {n} bytes, over the limit of {max}"),
            WireError::Bad(e) => write!(f, "a frame that isn't valid: {e}"),
            WireError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for WireError {}

/// Writes `frame` and flushes it.
///
/// # Errors
///
/// The stream failed, or the frame is over `max` bytes.
pub async fn write_frame<W: AsyncWrite + Unpin, T: Serialize>(
    w: &mut W,
    frame: &T,
    max: usize,
) -> Result<(), WireError> {
    let bytes = serde_json::to_vec(frame).map_err(|e| WireError::Bad(e.to_string()))?;
    if bytes.len() > max {
        return Err(WireError::TooLong(bytes.len(), max));
    }
    let len = u32::try_from(bytes.len()).map_err(|_| WireError::TooLong(bytes.len(), max))?;
    w.write_all(&len.to_be_bytes()).await.map_err(WireError::Io)?;
    w.write_all(&bytes).await.map_err(WireError::Io)?;
    w.flush().await.map_err(WireError::Io)
}

/// Reads one frame of at most `max` bytes.
///
/// # Errors
///
/// [`WireError::Closed`] when the stream ends before a frame starts; the
/// other variants for a broken or bad frame.
pub async fn read_frame<R: AsyncRead + Unpin, T: DeserializeOwned>(r: &mut R, max: usize) -> Result<T, WireError> {
    let mut len = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        let n = r.read(&mut len[got..]).await.map_err(WireError::Io)?;
        if n == 0 {
            return Err(if got == 0 {
                WireError::Closed
            } else {
                WireError::Io(std::io::ErrorKind::UnexpectedEof.into())
            });
        }
        got += n;
    }
    let len = u32::from_be_bytes(len) as usize;
    if len > max {
        return Err(WireError::TooLong(len, max));
    }
    // The buffer grows as bytes arrive, so a peer that announces a long
    // frame and sends little holds little memory.
    let mut buf = Vec::with_capacity(len.min(64 << 10));
    let got = (&mut *r).take(len as u64).read_to_end(&mut buf).await.map_err(WireError::Io)?;
    if got < len {
        return Err(WireError::Io(std::io::ErrorKind::UnexpectedEof.into()));
    }
    serde_json::from_slice(&buf).map_err(|e| WireError::Bad(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::io::Cursor;

    #[test]
    fn frames_round_trip_and_long_ones_are_refused() {
        futures::executor::block_on(async {
            let mut buf = Cursor::new(Vec::new());
            write_frame(&mut buf, &serde_json::json!({"a": 1}), 100).await.unwrap();
            write_frame(&mut buf, &"x".repeat(50), 100).await.unwrap();
            assert!(matches!(write_frame(&mut buf, &"x".repeat(200), 100).await, Err(WireError::TooLong(..))));
            let mut r = Cursor::new(buf.into_inner());
            let a: serde_json::Value = read_frame(&mut r, 100).await.unwrap();
            assert_eq!(a["a"], 1);
            assert!(matches!(read_frame::<_, String>(&mut r, 10).await, Err(WireError::TooLong(52, 10))));
            let mut r = Cursor::new(Vec::new());
            assert!(matches!(read_frame::<_, String>(&mut r, 10).await, Err(WireError::Closed)));
            let mut r = Cursor::new(vec![0, 0, 0, 3, b'{']);
            assert!(matches!(read_frame::<_, String>(&mut r, 10).await, Err(WireError::Io(_))));
        });
    }
}
