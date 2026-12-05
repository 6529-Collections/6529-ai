//! Text to speech: OpenAI's `/v1/audio/speech` request, checked and
//! translated for llama-server's `/tts`, and the engine's WAV replies
//! joined into one.
//!
//! llama-server stops a reply after `n_predict` audio frames, and a speech
//! model speaks a long text worse than a short one, so the service splits
//! the input into pieces at the ends of sentences, asks for each piece in
//! turn, and joins the audio with a short pause between pieces. Every piece
//! is spoken in the same voice. llama-server answers in 16-bit mono WAV at
//! the model's own rate, 24,000 samples a second for Chatterbox Turbo.

use serde_json::{json, Map, Value};

/// The most characters `input` may hold: OpenAI's own limit.
pub const MAX_INPUT_CHARS: usize = 4096;

/// The most characters of the input one engine request speaks. Chatterbox
/// Turbo spoke 250 characters of English in 14.3 seconds of audio, within
/// [`FRAMES_PER_PIECE`] frames at its 25 frames a second.
pub const PIECE_CHARS: usize = 250;

/// The most audio frames llama-server makes for one piece (`n_predict`):
/// 40 seconds at Chatterbox Turbo's 25 frames a second. A model stops by
/// itself at the end of the text; this stops one that doesn't.
pub const FRAMES_PER_PIECE: u32 = 1000;

/// The silence between two pieces, in milliseconds.
pub const PAUSE_MS: u32 = 200;

/// The most bytes of audio one reply holds: about 23 minutes at 24,000
/// samples a second, far more than 4,096 characters take to say.
pub const MAX_AUDIO_BYTES: usize = 64 << 20;

/// OpenAI's voice names. The models served here have voices of their own,
/// so each of these speaks with the model's first voice.
pub const OPENAI_VOICES: &[&str] =
    &["alloy", "ash", "ballad", "cedar", "coral", "echo", "fable", "marin", "nova", "onyx", "sage", "shimmer", "verse"];

/// What the reply holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// A WAV file: 16-bit mono samples after a 44-byte header.
    Wav,
    /// The same samples without the header, little-endian.
    Pcm,
}

/// A speech request as the client sent it.
#[derive(Clone, Debug, PartialEq)]
pub struct SpeechRequest {
    pub model: String,
    pub input: String,
    pub voice: Option<String>,
    pub response_format: Option<String>,
    pub speed: Option<f64>,
    pub instructions: Option<String>,
    pub stream_format: Option<String>,
}

impl SpeechRequest {
    /// Reads the JSON body. A field this route doesn't know is left alone,
    /// as OpenAI may add some.
    ///
    /// # Errors
    ///
    /// A body that isn't a JSON object, no model, an empty input or one of
    /// more than [`MAX_INPUT_CHARS`] characters, or a field of the wrong
    /// type: why, in words.
    pub fn parse(body: &[u8]) -> Result<SpeechRequest, String> {
        let value: Value = serde_json::from_slice(body).map_err(|e| format!("the body is not JSON: {e}"))?;
        let obj = value.as_object().ok_or("the body must be a JSON object")?;
        let text = |name: &str| -> Result<Option<String>, String> {
            match obj.get(name) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.clone())),
                Some(_) => Err(format!("{name} must be a string")),
            }
        };
        let model = text("model")?.ok_or("the request needs a model")?;
        let input = text("input")?.ok_or("the request needs an input, the text to speak")?;
        if input.trim().is_empty() {
            return Err("input is empty: give the text to speak".into());
        }
        let chars = input.chars().count();
        if chars > MAX_INPUT_CHARS {
            return Err(format!("input has {chars} characters, more than the {MAX_INPUT_CHARS} one request takes"));
        }
        let speed = match obj.get("speed") {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.as_f64().ok_or("speed must be a number")?),
        };
        Ok(SpeechRequest {
            model,
            input,
            voice: text("voice")?,
            response_format: text("response_format")?,
            speed,
            instructions: text("instructions")?,
            stream_format: text("stream_format")?,
        })
    }

    /// The format a llama.cpp model's reply takes. llama-server makes WAV,
    /// and its speed and style are the model's own.
    ///
    /// # Errors
    ///
    /// A format, a speed, instructions or a stream format that llama-server
    /// can't give: why, and what it takes instead.
    pub fn local_format(&self) -> Result<Format, String> {
        if let Some(s) = self.speed.filter(|&s| s != 1.0) {
            return Err(format!("speed {s} is not supported here: the model speaks at its own pace; leave speed out"));
        }
        if self.instructions.as_deref().is_some_and(|i| !i.trim().is_empty()) {
            return Err("instructions are not supported here: the model speaks in its own style".into());
        }
        match self.stream_format.as_deref() {
            None | Some("audio") => {}
            Some(other) => return Err(format!("stream_format {other} is not supported here; leave it out")),
        }
        match self.response_format.as_deref() {
            None | Some("wav") => Ok(Format::Wav),
            Some("pcm") => Ok(Format::Pcm),
            Some(other) => Err(format!("response_format {other} is not supported here; ask for wav or pcm")),
        }
    }

    /// The body for an upstream: the client's, without `x6529`, which
    /// OpenAI refuses, and with the upstream's own name for the model.
    pub fn upstream_body(body: &[u8], upstream_model: Option<&str>) -> Result<Vec<u8>, String> {
        let mut value: Map<String, Value> =
            serde_json::from_slice(body).map_err(|e| format!("the body is not a JSON object: {e}"))?;
        value.remove("x6529");
        if let Some(name) = upstream_model {
            value.insert("model".into(), Value::String(name.into()));
        }
        serde_json::to_vec(&value).map_err(|e| e.to_string())
    }
}

/// The voices a llama-server lists in `GET /props`, in its order.
pub fn voices_of(props: &Value) -> Vec<String> {
    props
        .get("voices")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect()
}

/// The voice llama-server speaks with for `asked`, from the model's
/// `voices`: the voice of that name, or the model's first voice for no name
/// and for one of OpenAI's names. None when the model has no voices of its
/// own, and speaks with what it has.
///
/// # Errors
///
/// Any other name: the names the model takes.
pub fn voice_for(asked: Option<&str>, voices: &[String]) -> Result<Option<String>, String> {
    match asked {
        Some(v) if voices.iter().any(|x| x == v) => Ok(Some(v.to_string())),
        None => Ok(voices.first().cloned()),
        Some(v) if OPENAI_VOICES.contains(&v) => Ok(voices.first().cloned()),
        Some(v) => {
            let own = if voices.is_empty() { "none of its own".to_string() } else { voices.join(", ") };
            Err(format!(
                "voice {v} is not one this model speaks with: its voices are {own}, and OpenAI's names, such as alloy, \
                 speak with its first voice"
            ))
        }
    }
}

/// `text` in pieces of at most `most` characters, each ending at the end of
/// a sentence where one comes in time, else after a word, else wherever the
/// count runs out. Blank pieces are left out.
pub fn pieces(text: &str, most: usize) -> Vec<String> {
    let most = most.max(1);
    let mut out = Vec::new();
    let mut current = String::new();
    for sentence in sentences(text) {
        let n = current.chars().count();
        let add = sentence.chars().count() + usize::from(n > 0);
        if n > 0 && n + add > most {
            out.push(std::mem::take(&mut current));
        }
        if sentence.chars().count() > most {
            let mut rest = sentence.as_str();
            while rest.chars().count() > most {
                let cut = split_at_word(rest, most);
                out.push(rest[..cut].trim().to_string());
                rest = rest[cut..].trim_start();
            }
            current = rest.to_string();
        } else {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(&sentence);
        }
    }
    out.push(current);
    out.retain(|p| !p.trim().is_empty());
    out
}

/// The sentences of `text`, each trimmed and with its whitespace made
/// single spaces: a sentence ends after `.`, `!`, `?` or `…` and the
/// quotes and brackets that close it, before whitespace, and at a blank
/// line or a line break.
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            push_sentence(&mut out, &mut current);
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            if !current.is_empty() && !current.ends_with(' ') {
                current.push(' ');
            }
            i += 1;
            continue;
        }
        current.push(c);
        if matches!(c, '.' | '!' | '?' | '…') {
            while i + 1 < chars.len() && matches!(chars[i + 1], '"' | '\'' | ')' | ']' | '”' | '’' | '.' | '!' | '?')
            {
                i += 1;
                current.push(chars[i]);
            }
            if i + 1 >= chars.len() || chars[i + 1].is_whitespace() {
                push_sentence(&mut out, &mut current);
            }
        }
        i += 1;
    }
    push_sentence(&mut out, &mut current);
    out
}

fn push_sentence(out: &mut Vec<String>, current: &mut String) {
    let s = current.trim();
    if !s.is_empty() {
        out.push(s.to_string());
    }
    current.clear();
}

/// The byte index to cut `s` at so the first part has at most `most`
/// characters: after the last space within them, or after the `most`th
/// character when there is none.
fn split_at_word(s: &str, most: usize) -> usize {
    let end = s.char_indices().nth(most).map_or(s.len(), |(i, _)| i);
    match s[..end].rfind(' ') {
        Some(i) if i > 0 => i,
        _ => end,
    }
}

/// The body llama-server's `/tts` takes for one piece.
pub fn engine_body(piece: &str, voice: Option<&str>) -> Vec<u8> {
    let mut body = json!({"input": piece, "response_format": "wav", "n_predict": FRAMES_PER_PIECE});
    if let Some(v) = voice {
        body["voice"] = Value::String(v.to_string());
    }
    serde_json::to_vec(&body).unwrap_or_default()
}

/// The sample rates the service takes from an engine, in samples a
/// second: telephone speech to studio audio.
pub const RATES: std::ops::RangeInclusive<u32> = 8_000..=192_000;

/// The sample rate and the 16-bit samples of a WAV file as llama-server
/// writes it: PCM, one channel, 16 bits, at a rate in [`RATES`]. The data
/// chunk ends where the file does when its size says more.
///
/// # Errors
///
/// A file that isn't such a WAV file: what is wrong with it.
pub fn read_wav(bytes: &[u8]) -> Result<(u32, &[u8]), String> {
    let (rate, data) = wav_data(bytes)?;
    Ok((rate, &bytes[data]))
}

/// [`read_wav`]'s rate, and where its samples are in `bytes`.
///
/// # Errors
///
/// As [`read_wav`].
pub fn wav_data(bytes: &[u8]) -> Result<(u32, std::ops::Range<usize>), String> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("the engine's reply is not a WAV file".into());
    }
    let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let mut rate = None;
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32_at(at + 4) as usize;
        let body = at + 8;
        if id == b"fmt " {
            if size < 16 || body + 16 > bytes.len() {
                return Err("the engine's WAV file has a short fmt chunk".into());
            }
            let (format, channels, bits) = (u16_at(body), u16_at(body + 2), u16_at(body + 14));
            if format != 1 || channels != 1 || bits != 16 {
                return Err(format!(
                    "the engine's WAV file holds format {format}, {channels} channels of {bits} bits; the service \
                     joins 16-bit PCM in one channel"
                ));
            }
            let r = u32_at(body + 4);
            if !RATES.contains(&r) {
                return Err(format!("the engine's WAV file says {r} samples a second, outside {RATES:?}"));
            }
            rate = Some(r);
        } else if id == b"data" {
            let rate = rate.ok_or("the engine's WAV file has its data before its fmt chunk")?;
            let end = body.saturating_add(size).min(bytes.len());
            return Ok((rate, body..body + ((end - body) & !1)));
        }
        at = body.saturating_add(size).saturating_add(size & 1);
    }
    Err("the engine's WAV file has no data chunk".into())
}

/// The audio of several pieces as one: their samples in order, with
/// [`PAUSE_MS`] of silence between two pieces.
///
/// # Errors
///
/// Pieces at different rates, or more than [`MAX_AUDIO_BYTES`].
pub fn join(pieces: &[(u32, Vec<u8>)]) -> Result<(u32, Vec<u8>), String> {
    let Some(&(rate, _)) = pieces.first() else { return Err("the engine made no audio".into()) };
    if let Some((other, _)) = pieces.iter().find(|(r, _)| *r != rate) {
        return Err(format!("the engine answered at {rate} and at {other} samples a second"));
    }
    let pause = (rate as usize * PAUSE_MS as usize / 1000) * 2;
    let total: usize = pieces.iter().map(|(_, d)| d.len()).sum::<usize>() + pause * pieces.len().saturating_sub(1);
    if total > MAX_AUDIO_BYTES {
        return Err(format!("the audio comes to {total} bytes, more than the {MAX_AUDIO_BYTES} one reply holds"));
    }
    let mut out = Vec::with_capacity(total);
    for (i, (_, data)) in pieces.iter().enumerate() {
        if i > 0 {
            out.resize(out.len() + pause, 0);
        }
        out.extend_from_slice(data);
    }
    Ok((rate, out))
}

/// The reply's content type and bytes: a WAV file, or the bare samples.
pub fn reply(format: Format, rate: u32, samples: Vec<u8>) -> (String, Vec<u8>) {
    match format {
        Format::Pcm => (format!("audio/pcm;rate={rate};encoding=signed-int;bits=16;channels=1"), samples),
        Format::Wav => ("audio/wav".to_string(), wav(rate, &samples)),
    }
}

/// A WAV file of 16-bit mono `samples` at `rate`.
pub fn wav(rate: u32, samples: &[u8]) -> Vec<u8> {
    let data = u32::try_from(samples.len()).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(44 + samples.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&data.saturating_add(36).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&rate.saturating_mul(2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    out.extend_from_slice(samples);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(body: Value) -> Result<SpeechRequest, String> {
        SpeechRequest::parse(&serde_json::to_vec(&body).unwrap())
    }

    #[test]
    fn a_request_needs_a_model_and_text_of_at_most_4096_characters() {
        let r = request(json!({"model": "m", "input": "Hello.", "voice": "alloy"})).unwrap();
        assert_eq!((r.model.as_str(), r.input.as_str(), r.voice.as_deref()), ("m", "Hello.", Some("alloy")));
        assert_eq!(r.local_format(), Ok(Format::Wav));
        assert!(request(json!({"input": "Hello."})).unwrap_err().contains("needs a model"));
        assert!(request(json!({"model": "m"})).unwrap_err().contains("needs an input"));
        assert!(request(json!({"model": "m", "input": " \n"})).unwrap_err().contains("input is empty"));
        assert!(request(json!({"model": "m", "input": 7})).unwrap_err().contains("input must be a string"));
        assert!(request(json!({"model": "m", "input": "a", "speed": "fast"})).unwrap_err().contains("number"));
        assert!(SpeechRequest::parse(b"[1]").unwrap_err().contains("JSON object"));
        assert!(SpeechRequest::parse(b"{").unwrap_err().contains("not JSON"));
        // Characters count, not bytes: 4096 of a two-byte letter pass.
        assert!(request(json!({"model": "m", "input": "é".repeat(4096)})).is_ok());
        let e = request(json!({"model": "m", "input": "a".repeat(4097)})).unwrap_err();
        assert_eq!(e, "input has 4097 characters, more than the 4096 one request takes");
    }

    #[test]
    fn llama_server_makes_wav_or_pcm_at_its_own_pace() {
        let format = |extra: Value| {
            let mut body = json!({"model": "m", "input": "Hi."});
            body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            request(body).unwrap().local_format()
        };
        assert_eq!(format(json!({"response_format": "wav"})), Ok(Format::Wav));
        assert_eq!(format(json!({"response_format": "pcm"})), Ok(Format::Pcm));
        assert_eq!(format(json!({"speed": 1.0, "stream_format": "audio", "instructions": ""})), Ok(Format::Wav));
        for f in ["mp3", "opus", "aac", "flac"] {
            let e = format(json!({ "response_format": f })).unwrap_err();
            assert_eq!(e, format!("response_format {f} is not supported here; ask for wav or pcm"));
        }
        assert!(format(json!({"speed": 1.5})).unwrap_err().starts_with("speed 1.5 is not supported here"));
        assert!(format(json!({"instructions": "Whisper."})).unwrap_err().starts_with("instructions are not"));
        assert!(format(json!({"stream_format": "sse"})).unwrap_err().starts_with("stream_format sse is not"));
    }

    #[test]
    fn an_upstream_gets_the_body_with_its_own_model_name() {
        let body = br#"{"model":"mine","input":"Hi.","response_format":"mp3","x6529":{"tier":"local"}}"#;
        let out: Value = serde_json::from_slice(&SpeechRequest::upstream_body(body, Some("tts-1")).unwrap()).unwrap();
        assert_eq!(out, json!({"model": "tts-1", "input": "Hi.", "response_format": "mp3"}));
    }

    #[test]
    fn openai_voice_names_speak_with_the_models_first_voice() {
        let props = json!({"voices": ["default", "second"]});
        let voices = voices_of(&props);
        assert_eq!(voices, ["default", "second"]);
        assert_eq!(voice_for(None, &voices), Ok(Some("default".into())));
        assert_eq!(voice_for(Some("alloy"), &voices), Ok(Some("default".into())));
        assert_eq!(voice_for(Some("second"), &voices), Ok(Some("second".into())));
        let e = voice_for(Some("Brian"), &voices).unwrap_err();
        assert!(e.starts_with("voice Brian is not one this model speaks with: its voices are default, second"), "{e}");
        // A model with no voices of its own takes OpenAI's names, and no other.
        assert_eq!(voice_for(Some("nova"), &[]), Ok(None));
        assert_eq!(voice_for(None, &voices_of(&json!({}))), Ok(None));
        assert!(voice_for(Some("Brian"), &[]).unwrap_err().contains("its voices are none of its own"));
    }

    #[test]
    fn text_is_cut_at_the_ends_of_sentences() {
        let text = "One two. Three four!  Five six?\n\nSeven \"eight.\" Nine";
        assert_eq!(sentences(text), ["One two.", "Three four!", "Five six?", "Seven \"eight.\"", "Nine"]);
        assert_eq!(pieces(text, 25), ["One two. Three four!", "Five six? Seven \"eight.\"", "Nine"]);
        assert_eq!(pieces(text, 1000), ["One two. Three four! Five six? Seven \"eight.\" Nine"]);
        // A full stop inside a number ends nothing.
        assert_eq!(sentences("Version 1.5 works. Next"), ["Version 1.5 works.", "Next"]);
        // A sentence longer than a piece is cut after a word, and a word
        // longer than a piece wherever the count runs out.
        assert_eq!(pieces("aaa bbb ccc ddd", 8), ["aaa bbb", "ccc ddd"]);
        assert_eq!(pieces("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(pieces("ééééé", 2), ["éé", "éé", "é"]);
        assert!(pieces(" \n \n", 10).is_empty());
        for p in pieces(&"word ".repeat(2000), PIECE_CHARS) {
            assert!(p.chars().count() <= PIECE_CHARS && !p.is_empty(), "{p:?}");
        }
    }

    #[test]
    fn the_engine_gets_one_piece_with_the_voice_and_the_frame_limit() {
        let body: Value = serde_json::from_slice(&engine_body("Hi.", Some("default"))).unwrap();
        assert_eq!(body, json!({"input": "Hi.", "response_format": "wav", "n_predict": 1000, "voice": "default"}));
        let body: Value = serde_json::from_slice(&engine_body("Hi.", None)).unwrap();
        assert!(body.get("voice").is_none());
    }

    #[test]
    fn wav_files_are_read_and_joined_with_a_pause() {
        let a = wav(24_000, &[1, 0, 2, 0]);
        assert_eq!(a.len(), 48);
        assert_eq!(read_wav(&a), Ok((24_000, &[1u8, 0, 2, 0][..])));
        // A streamed header's unknown size: the data ends with the file.
        let mut open = a.clone();
        open[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(read_wav(&open), Ok((24_000, &[1u8, 0, 2, 0][..])));
        // A chunk before the data is skipped.
        let mut listed = a[..36].to_vec();
        listed.extend_from_slice(b"LIST\x03\x00\x00\x00abc\x00");
        listed.extend_from_slice(&a[36..]);
        assert_eq!(read_wav(&listed), Ok((24_000, &[1u8, 0, 2, 0][..])));
        assert!(read_wav(b"{\"error\":1}").unwrap_err().contains("not a WAV file"));
        let mut stereo = a.clone();
        stereo[22] = 2;
        assert!(read_wav(&stereo).unwrap_err().contains("2 channels"));
        for bad in [0u32, 7_999, 192_001, u32::MAX] {
            let mut odd = a.clone();
            odd[24..28].copy_from_slice(&bad.to_le_bytes());
            assert!(read_wav(&odd).unwrap_err().contains(&format!("says {bad} samples a second")), "{bad}");
        }
        assert_eq!(wav_data(&a), Ok((24_000, 44..48)));
        assert!(read_wav(&a[..36]).unwrap_err().contains("no data chunk"));

        let (rate, joined) = join(&[(1000, vec![1, 0]), (1000, vec![2, 0])]).unwrap();
        assert_eq!(rate, 1000);
        // 200 ms at 1,000 samples a second: 200 samples of 2 bytes.
        assert_eq!(joined.len(), 2 + 400 + 2);
        assert_eq!((&joined[..2], &joined[402..]), (&[1u8, 0][..], &[2u8, 0][..]));
        assert!(joined[2..402].iter().all(|&b| b == 0));
        assert!(join(&[(1000, vec![]), (2000, vec![])]).unwrap_err().contains("at 1000 and at 2000"));
        assert!(join(&[]).is_err());

        let (ct, body) = reply(Format::Pcm, 24_000, vec![1, 0]);
        assert_eq!((ct.as_str(), body), ("audio/pcm;rate=24000;encoding=signed-int;bits=16;channels=1", vec![1, 0]));
        let (ct, body) = reply(Format::Wav, 24_000, vec![1, 0]);
        assert_eq!((ct.as_str(), read_wav(&body)), ("audio/wav", Ok((24_000, &[1u8, 0][..]))));
    }
}
