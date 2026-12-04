//! `read_page`: a web page's text, read through the tools' proxy.

use std::time::Duration;

use serde::Serialize;

use super::html;
use super::quote;

/// The most bytes of a page read. A page over it is read up to it, and
/// its text says it was cut.
pub const MAX_PAGE_BYTES: usize = 2 << 20;
/// The most characters of a page's text in one answer. A longer text
/// comes in parts: the answer says where the next one starts.
pub const PART_CHARS: usize = 12_000;
/// How long a read may take, redirects and the whole body included.
pub const READ_TIME: Duration = Duration::from_secs(30);

/// `POST /ai/v1/tools/read-page`.
#[derive(Debug, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadPageBody {
    pub url: String,
    /// Where in the page's text to start, in characters; 0 when left out.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub start: Option<u64>,
}

/// A page's text, or a part of it.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PageReply {
    /// The address asked for.
    pub url: String,
    /// The address the text came from, after any redirects.
    pub final_url: String,
    pub status: u16,
    pub content_type: String,
    pub title: Option<String>,
    /// This part of the page's text.
    pub text: String,
    pub start: u64,
    /// Where the next part starts, when there is one.
    pub next_start: Option<u64>,
    pub total_chars: u64,
    /// The page was over 2 MiB, and only that much was read.
    pub cut: bool,
    /// The text as the model gets it, quoted and tagged with its source.
    pub for_model: String,
}

/// Why a page couldn't be read.
#[derive(Debug, PartialEq, Eq)]
pub enum PageError {
    /// The address itself is wrong; nothing was sent.
    Invalid(String),
    /// The tools' proxy refused it, with the proxy's reason.
    Refused(String),
    Timeout(String),
    /// The site couldn't be reached, answered with an error, or sent
    /// something the reader doesn't read.
    Failed(String),
}

/// The address as the reader takes it: http or https, a host, no user name
/// or password, at most 2,048 characters.
pub fn check_url(url: &str) -> Result<reqwest::Url, PageError> {
    let url = url.trim();
    if url.is_empty() || url.len() > 2048 {
        return Err(PageError::Invalid("give the page's address, at most 2,048 characters".into()));
    }
    let parsed = reqwest::Url::parse(url).map_err(|e| PageError::Invalid(format!("{url:?} is not an address: {e}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(PageError::Invalid(format!(
            "read_page reads http and https pages; {url:?} is {}",
            parsed.scheme()
        )));
    }
    if parsed.host_str().unwrap_or("").is_empty() {
        return Err(PageError::Invalid(format!("{url:?} has no host")));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(PageError::Invalid("the address must not hold a user name or password".into()));
    }
    Ok(parsed)
}

/// What kind of text a content type is, or None for one the reader
/// doesn't read.
fn kind_of(content_type: &str) -> Option<TextKind> {
    let mime = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match mime.as_str() {
        "text/html" | "application/xhtml+xml" => Some(TextKind::Html),
        ""
        | "text/plain"
        | "text/markdown"
        | "text/csv"
        | "text/xml"
        | "application/xml"
        | "application/json"
        | "application/rss+xml"
        | "application/atom+xml" => Some(TextKind::Plain),
        m if m.starts_with("text/") || m.ends_with("+json") || m.ends_with("+xml") => Some(TextKind::Plain),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextKind {
    Html,
    Plain,
}

/// The body as text: UTF-8, or Latin-1 when the content type says so.
fn decode(bytes: &[u8], content_type: &str) -> String {
    let lower = content_type.to_ascii_lowercase();
    let latin1 = ["iso-8859-1", "latin1", "windows-1252", "us-ascii"].iter().any(|c| lower.contains(c));
    if latin1 && std::str::from_utf8(bytes).is_err() {
        return bytes.iter().map(|&b| char::from(b)).collect();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// Reads `url` with `client`, which goes through the tools' proxy, and
/// gives the part of its text from `start`.
pub async fn read(client: &reqwest::Client, url: &str, start: u64) -> Result<PageReply, PageError> {
    let parsed = check_url(url)?;
    let fetched = tokio::time::timeout(READ_TIME, fetch(client, parsed.clone())).await;
    let (final_url, status, content_type, bytes, cut) = match fetched {
        Ok(r) => r?,
        Err(_) => return Err(PageError::Timeout(format!("{url} took over {} s to read", READ_TIME.as_secs()))),
    };
    if !(200..300).contains(&status) {
        return Err(PageError::Failed(format!("{final_url} answered HTTP {status}")));
    }
    let kind = kind_of(&content_type).ok_or_else(|| {
        PageError::Failed(format!(
            "{final_url} is {content_type}, which read_page doesn't read; it reads text and HTML"
        ))
    })?;
    let body = decode(&bytes, &content_type);
    let (title, text) = match kind {
        TextKind::Html => {
            let base = reqwest::Url::parse(&final_url).ok();
            let page = html::to_text(&body, base.as_ref());
            (page.title, page.text)
        }
        TextKind::Plain => (None, body.trim().to_string()),
    };
    let total = text.chars().count() as u64;
    let start = start.min(total);
    let part: String = text.chars().skip(start as usize).take(PART_CHARS).collect();
    let end = start + part.chars().count() as u64;
    let next_start = (end < total).then_some(end);
    let mut quoted = String::new();
    if let Some(t) = &title {
        quoted.push_str(&format!("Title: {t}\n"));
    }
    if start > 0 || next_start.is_some() {
        quoted.push_str(&format!("Characters {start} to {end} of {total}.\n"));
    }
    if cut {
        quoted.push_str("The page is over 2 MiB; its text stops where the reading stopped.\n");
    }
    if !quoted.is_empty() {
        quoted.push('\n');
    }
    quoted.push_str(if part.is_empty() { "(The page has no text.)" } else { &part });
    let mut for_model = quote::for_model("read_page", &final_url, &quoted);
    if let Some(n) = next_start {
        for_model.push_str(&format!("\nThe page goes on: call read_page with start {n} for the next part."));
    }
    Ok(PageReply {
        url: url.trim().to_string(),
        final_url,
        status,
        content_type,
        title,
        text: part,
        start,
        next_start,
        total_chars: total,
        cut,
        for_model,
    })
}

type Fetched = (String, u16, String, Vec<u8>, bool);

async fn fetch(client: &reqwest::Client, url: reqwest::Url) -> Result<Fetched, PageError> {
    let mut resp = client
        .get(url.clone())
        .header("accept", "text/html,application/xhtml+xml,text/plain;q=0.9,*/*;q=0.5")
        .send()
        .await
        .map_err(|e| PageError::Failed(format!("cannot read {url}: {}", why(&e))))?;
    let status = resp.status().as_u16();
    let final_url = resp.url().to_string();
    let content_type =
        resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").trim().to_string();
    let mut bytes = Vec::new();
    let mut cut = false;
    if (200..300).contains(&status) {
        while let Some(chunk) =
            resp.chunk().await.map_err(|e| PageError::Failed(format!("{final_url} broke off: {}", why(&e))))?
        {
            let room = MAX_PAGE_BYTES - bytes.len();
            if chunk.len() >= room {
                bytes.extend_from_slice(&chunk[..room]);
                cut = true;
                break;
            }
            bytes.extend_from_slice(&chunk);
        }
    }
    Ok((final_url, status, content_type, bytes, cut))
}

/// reqwest's error and its causes, which say what failed.
fn why(e: &reqwest::Error) -> String {
    let mut out = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        out.push_str(&format!(": {s}"));
        source = s.source();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_http_and_https_addresses_with_a_host_are_read() {
        assert!(check_url("https://example.com/a?b=1").is_ok());
        assert!(check_url(" http://example.com ").is_ok());
        for (bad, words) in [
            ("", "give the page's address"),
            ("file:///etc/passwd", "reads http and https"),
            ("ftp://example.com/x", "reads http and https"),
            ("https://user:pw@example.com/", "user name or password"),
            ("example.com", "not an address"),
            ("javascript:alert(1)", "reads http and https"),
        ] {
            match check_url(bad) {
                Err(PageError::Invalid(m)) => assert!(m.contains(words), "{bad}: {m}"),
                other => panic!("{bad}: {other:?}"),
            }
        }
        assert!(check_url(&format!("https://example.com/{}", "a".repeat(2100))).is_err());
    }

    #[test]
    fn text_and_html_are_read_and_other_types_are_not() {
        assert_eq!(kind_of("text/html; charset=utf-8"), Some(TextKind::Html));
        assert_eq!(kind_of("application/json"), Some(TextKind::Plain));
        assert_eq!(kind_of("application/ld+json"), Some(TextKind::Plain));
        assert_eq!(kind_of(""), Some(TextKind::Plain));
        assert_eq!(kind_of("application/pdf"), None);
        assert_eq!(kind_of("image/png"), None);
        assert_eq!(decode(&[0x63, 0x61, 0x66, 0xe9], "text/plain; charset=ISO-8859-1"), "café");
        assert_eq!(decode("café".as_bytes(), "text/plain; charset=iso-8859-1"), "café");
    }
}
