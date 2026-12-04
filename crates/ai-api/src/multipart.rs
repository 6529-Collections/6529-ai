//! Just enough multipart/form-data for OpenAI's transcription form: read the
//! client's parts, and write the form whisper-server or an upstream reads.

use bytes::Bytes;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub data: Bytes,
}

impl Part {
    pub fn text(name: &str, value: &str) -> Part {
        Part { name: name.into(), filename: None, content_type: None, data: Bytes::copy_from_slice(value.as_bytes()) }
    }

    /// The part's value as text, for form fields.
    pub fn as_text(&self) -> Option<&str> {
        std::str::from_utf8(&self.data).ok().map(str::trim)
    }
}

/// The boundary from a `multipart/form-data; boundary=...` content type.
pub fn boundary(content_type: &str) -> Option<String> {
    let mut pieces = content_type.split(';');
    if !pieces.next()?.trim().eq_ignore_ascii_case("multipart/form-data") {
        return None;
    }
    pieces
        .find_map(|p| {
            let (k, v) = p.split_once('=')?;
            k.trim().eq_ignore_ascii_case("boundary").then(|| v.trim().trim_matches('"').to_string())
        })
        .filter(|b| !b.is_empty() && b.len() <= 70)
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    let first = needle[0];
    let last_start = haystack.len() - needle.len();
    let mut i = from;
    while i <= last_start {
        match haystack[i..=last_start].iter().position(|&b| b == first) {
            None => return None,
            Some(off) => {
                let at = i + off;
                if &haystack[at..at + needle.len()] == needle {
                    return Some(at);
                }
                i = at + 1;
            }
        }
    }
    None
}

pub fn parse(body: &Bytes, boundary: &str) -> Result<Vec<Part>, String> {
    let delim = format!("--{boundary}");
    let delim = delim.as_bytes();
    let start = find(body, delim, 0).ok_or("the form has no parts")?;
    let mut pos = start + delim.len();
    let mut parts = Vec::new();
    loop {
        if body[pos..].starts_with(b"--") {
            return Ok(parts);
        }
        if !body[pos..].starts_with(b"\r\n") {
            return Err("the form is malformed".into());
        }
        pos += 2;
        let head_end = find(body, b"\r\n\r\n", pos).ok_or("a form part has no end to its headers")?;
        let head = std::str::from_utf8(&body[pos..head_end]).map_err(|_| "a form part's headers are not text")?;
        let mut name = None;
        let mut filename = None;
        let mut content_type = None;
        for line in head.split("\r\n") {
            let Some((key, value)) = line.split_once(':') else { continue };
            let key = key.trim();
            if key.eq_ignore_ascii_case("content-disposition") {
                for param in value.split(';').skip(1) {
                    let Some((k, v)) = param.split_once('=') else { continue };
                    let v = v.trim().trim_matches('"').to_string();
                    match k.trim().to_ascii_lowercase().as_str() {
                        "name" => name = Some(v),
                        "filename" => filename = Some(v),
                        _ => {}
                    }
                }
            } else if key.eq_ignore_ascii_case("content-type") {
                content_type = Some(value.trim().to_string());
            }
        }
        let data_start = head_end + 4;
        let mut end_delim = b"\r\n".to_vec();
        end_delim.extend_from_slice(delim);
        let data_end = find(body, &end_delim, data_start).ok_or("the form ends inside a part")?;
        parts.push(Part {
            name: name.ok_or("a form part has no name")?,
            filename,
            content_type,
            data: body.slice(data_start..data_end),
        });
        pos = data_end + end_delim.len();
    }
}

/// Writes a form; returns its content type and its bytes.
pub fn build(parts: &[Part]) -> (String, Vec<u8>) {
    let boundary = loop {
        let b = format!("6529ai-{}", ai_store::random_base32(15));
        // 120 random bits make a clash with the data all but impossible;
        // checking makes it impossible.
        if !parts.iter().any(|p| find(&p.data, b.as_bytes(), 0).is_some()) {
            break b;
        }
    };
    let clean = |s: &str| s.replace(['"', '\r', '\n'], "_");
    let mut out = Vec::new();
    for p in parts {
        out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        let mut disposition = format!("Content-Disposition: form-data; name=\"{}\"", clean(&p.name));
        if let Some(f) = &p.filename {
            disposition.push_str(&format!("; filename=\"{}\"", clean(f)));
        }
        out.extend_from_slice(disposition.as_bytes());
        out.extend_from_slice(b"\r\n");
        if let Some(ct) = &p.content_type {
            out.extend_from_slice(format!("Content-Type: {}\r\n", clean(ct)).as_bytes());
        }
        out.extend_from_slice(b"\r\n");
        out.extend_from_slice(&p.data);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_curl_style_form() {
        let body = Bytes::from_static(
            b"--XyZ\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nwhisper\r\n\
              --XyZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFF\r\n--XyY\r\n\
              --XyZ--\r\n",
        );
        let parts = parse(&body, "XyZ").unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].as_text(), Some("whisper"));
        assert_eq!(parts[1].filename.as_deref(), Some("a.wav"));
        assert_eq!(parts[1].content_type.as_deref(), Some("audio/wav"));
        // Data may hold line breaks and dashes; only the boundary ends it.
        assert_eq!(&parts[1].data[..], b"RIFF\r\n--XyY");
    }

    #[test]
    fn build_then_parse_round_trips() {
        let parts = vec![
            Part::text("model", "m"),
            Part {
                name: "file".into(),
                filename: Some("speech \"1\".wav".into()),
                content_type: Some("audio/wav".into()),
                data: Bytes::from(vec![0u8, 13, 10, 45, 45, 255]),
            },
        ];
        let (ct, body) = build(&parts);
        let b = boundary(&ct).unwrap();
        let back = parse(&Bytes::from(body), &b).unwrap();
        assert_eq!(back[0], parts[0]);
        assert_eq!(back[1].data, parts[1].data);
        assert_eq!(back[1].filename.as_deref(), Some("speech _1_.wav"));
    }

    #[test]
    fn boundaries_are_read_from_the_content_type() {
        assert_eq!(boundary("multipart/form-data; boundary=abc").as_deref(), Some("abc"));
        assert_eq!(boundary("Multipart/Form-Data; charset=x; boundary=\"q r\"").as_deref(), Some("q r"));
        assert_eq!(boundary("application/json"), None);
        assert_eq!(boundary("multipart/form-data"), None);
    }

    #[test]
    fn malformed_forms_are_errors() {
        assert!(parse(&Bytes::from_static(b"nothing here"), "b").is_err());
        assert!(parse(&Bytes::from_static(b"--b\r\nContent-Disposition: form-data; name=\"x\"\r\n\r\nno end"), "b")
            .is_err());
        assert!(parse(&Bytes::from_static(b"--b\r\nX: y\r\n\r\nv\r\n--b--"), "b").is_err(), "no name");
    }
}
