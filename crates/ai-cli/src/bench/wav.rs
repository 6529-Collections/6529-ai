//! The bench's minute of audio: a PCM WAV file repeated, or cut, to
//! exactly `seconds`, so every run transcribes the same bytes whatever
//! the length of the recording it starts from.

/// The format chunk and the samples of a PCM WAV file.
#[derive(Debug, PartialEq, Eq)]
pub struct Wav {
    /// The `fmt ` chunk's body, kept as it was.
    fmt: Vec<u8>,
    data: Vec<u8>,
    byte_rate: u32,
    block_align: u16,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

impl Wav {
    /// Reads a RIFF WAVE file of integer PCM samples.
    pub fn parse(b: &[u8]) -> Result<Wav, String> {
        if b.get(0..4) != Some(b"RIFF") || b.get(8..12) != Some(b"WAVE") {
            return Err("not a WAV file: it doesn't start with RIFF and WAVE".into());
        }
        let (mut fmt, mut data) = (None, None);
        let mut at = 12;
        while at + 8 <= b.len() {
            let id = &b[at..at + 4];
            let len = u32_at(b, at + 4).ok_or("a chunk's length is cut off")? as usize;
            let body = b.get(at + 8..at + 8 + len).ok_or("a chunk runs past the end of the file")?;
            match id {
                b"fmt " => fmt = Some(body.to_vec()),
                b"data" => data = Some(body.to_vec()),
                _ => {}
            }
            // Chunks are padded to an even length.
            at += 8 + len + (len & 1);
        }
        let fmt = fmt.ok_or("the WAV file has no fmt chunk")?;
        let data = data.ok_or("the WAV file has no data chunk")?;
        if u16_at(&fmt, 0) != Some(1) {
            return Err("the WAV file isn't integer PCM; convert it to 16-bit PCM first".into());
        }
        let byte_rate = u32_at(&fmt, 8).ok_or("the fmt chunk is too short")?;
        let block_align = u16_at(&fmt, 12).ok_or("the fmt chunk is too short")?;
        if byte_rate == 0 || block_align == 0 || data.len() < block_align as usize {
            return Err("the WAV file holds no samples".into());
        }
        Ok(Wav { fmt, data, byte_rate, block_align })
    }

    /// Seconds of audio.
    pub fn seconds(&self) -> f64 {
        self.data.len() as f64 / self.byte_rate as f64
    }

    /// A WAV file of exactly `seconds`, whole sample frames, of this one's
    /// samples from the start, repeated as often as it takes.
    pub fn exactly(&self, seconds: u32) -> Vec<u8> {
        let want = self.byte_rate as usize * seconds as usize;
        let align = self.block_align as usize;
        let want = want - want % align;
        // The repeats start at a whole frame, so a channel never slips.
        let usable = self.data.len() - self.data.len() % align;
        let mut data = Vec::with_capacity(want);
        while data.len() < want {
            let take = (want - data.len()).min(usable);
            data.extend_from_slice(&self.data[..take]);
        }
        let mut out = Vec::with_capacity(44 + data.len());
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((4 + 8 + self.fmt.len() + 8 + data.len()) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&(self.fmt.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.fmt);
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mono 16-bit file at `rate` Hz of `frames` samples counting up.
    fn wav(rate: u32, frames: u16, extra_chunk: bool) -> Vec<u8> {
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&rate.to_le_bytes());
        fmt.extend_from_slice(&(rate * 2).to_le_bytes());
        fmt.extend_from_slice(&2u16.to_le_bytes());
        fmt.extend_from_slice(&16u16.to_le_bytes());
        let data: Vec<u8> = (0..frames).flat_map(|i| i.to_le_bytes()).collect();
        let mut out = b"RIFF\0\0\0\0WAVE".to_vec();
        if extra_chunk {
            out.extend_from_slice(b"LIST\x03\0\0\0abc\0");
        }
        out.extend_from_slice(b"fmt \x10\0\0\0");
        out.extend_from_slice(&fmt);
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn a_short_recording_repeats_to_the_minute() {
        let w = Wav::parse(&wav(100, 30, true)).unwrap();
        assert!((w.seconds() - 0.3).abs() < 1e-9);
        let minute = w.exactly(60);
        let back = Wav::parse(&minute).unwrap();
        assert_eq!(back.data.len(), 100 * 2 * 60);
        assert!((back.seconds() - 60.0).abs() < 1e-9);
        // The 31st sample is the first again.
        assert_eq!(&back.data[60..62], &0u16.to_le_bytes());
        assert_eq!(&back.data[58..60], &29u16.to_le_bytes());
        assert_eq!(back.fmt, w.fmt);
        assert_eq!(u32_at(&minute, 4).unwrap() as usize, minute.len() - 8);
    }

    #[test]
    fn a_long_recording_is_cut_to_the_minute() {
        let w = Wav::parse(&wav(10, 1000, false)).unwrap();
        let back = Wav::parse(&w.exactly(60)).unwrap();
        assert_eq!(back.data, w.data[..1200]);
    }

    #[test]
    fn other_files_are_refused_with_a_reason() {
        assert!(Wav::parse(b"ID3 not a wav").unwrap_err().contains("not a WAV"));
        let mut float = wav(100, 4, false);
        float[20] = 3;
        assert!(Wav::parse(&float).unwrap_err().contains("integer PCM"));
        let cut = wav(100, 4, false);
        assert!(Wav::parse(&cut[..cut.len() - 2]).unwrap_err().contains("past the end"));
    }
}
