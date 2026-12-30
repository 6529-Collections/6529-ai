//! `web_search`: a web search with the person's own key, at Brave Search
//! or Tavily, through the tools' proxy.
//!
//! Both have a plain HTTPS API that takes the key in a header, so the key
//! never appears in an address or in the proxy's records, and both have a
//! free monthly allowance. Brave Search answers from an index of its own.
//! Tavily answers with text taken from each page, made for models.
//!
//! The key is kept as a closed model's is: `keys/search-<provider>.key` in
//! the data folder, 0600 on Unix and under the data folder's ACL on
//! Windows. Without a key there is no search tool.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ai_engines::Secret;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::quote;
use crate::upstreams::{message_of, redact};

/// The most results one search gives.
pub const MAX_RESULTS: u64 = 10;
/// Results when the call names no count.
pub const DEFAULT_RESULTS: u64 = 5;
/// The most bytes of a provider's answer read.
const MAX_ANSWER_BYTES: usize = 2 << 20;
/// How long a search may take.
pub const SEARCH_TIME: Duration = Duration::from_secs(20);

/// A search provider with a plain HTTP API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum SearchProvider {
    Brave,
    Tavily,
}

impl SearchProvider {
    pub fn name(self) -> &'static str {
        match self {
            SearchProvider::Brave => "Brave Search",
            SearchProvider::Tavily => "Tavily",
        }
    }

    fn id(self) -> &'static str {
        match self {
            SearchProvider::Brave => "brave",
            SearchProvider::Tavily => "tavily",
        }
    }

    /// The API's base address.
    pub fn base(self) -> &'static str {
        match self {
            SearchProvider::Brave => "https://api.search.brave.com/res/v1",
            SearchProvider::Tavily => "https://api.tavily.com",
        }
    }
}

/// `POST /ai/v1/tools/search/key`.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchKeyBody {
    pub provider: SearchProvider,
    pub key: String,
}

/// `POST /ai/v1/tools/search`.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchBody {
    pub query: String,
    /// 1 to 10; 5 when left out.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub count: Option<u64>,
}

/// One result.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    /// The provider's snippet, or the text it took from the page.
    pub text: String,
}

/// A search's results, with what the model gets.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SearchReply {
    pub provider: SearchProvider,
    pub query: String,
    pub results: Vec<SearchResult>,
    pub for_model: String,
}

/// Why a search failed.
#[derive(Debug, PartialEq, Eq)]
pub enum SearchError {
    Invalid(String),
    /// The provider refused the key.
    Refused(String),
    Timeout(String),
    Failed(String),
}

/// The key's file.
pub fn key_path(dir: &Path, provider: SearchProvider) -> PathBuf {
    dir.join("keys").join(format!("search-{}.key", provider.id()))
}

/// A key as a provider gives it: one line of printable characters, at
/// most 512 bytes.
pub fn check_key(key: &str) -> Result<Secret, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("paste the API key".into());
    }
    if key.len() > 512 || !key.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return Err("the key must be one line of letters, digits and signs, as the provider gives it".into());
    }
    Ok(Secret::new(key))
}

/// Reads the key kept for `provider`, if any.
pub fn read_key(dir: &Path, provider: SearchProvider) -> Option<Secret> {
    let text = std::fs::read_to_string(key_path(dir, provider)).ok()?;
    check_key(&text).ok()
}

/// Keeps the key, 0600 on Unix; on Windows the caller has made the data
/// folder the user's alone first.
pub fn save_key(dir: &Path, provider: SearchProvider, key: &Secret) -> Result<(), String> {
    write_key(dir, provider, key, false)
}

/// A provider switch must leave any file from an earlier attempt alone.
pub(super) fn save_new_key(dir: &Path, provider: SearchProvider, key: &Secret) -> Result<(), String> {
    write_key(dir, provider, key, true)
}

fn write_key(dir: &Path, provider: SearchProvider, key: &Secret, new_only: bool) -> Result<(), String> {
    let path = key_path(dir, provider);
    let mut bytes = key.expose().as_bytes().to_vec();
    bytes.push(b'\n');
    let written = if new_only {
        ai_keys::files::write_private_new(&path, &bytes)
    } else {
        ai_keys::files::write_private(&path, &bytes).map(|()| true)
    };
    if !written.map_err(|e| format!("cannot write {}: {e}; the key was not kept", path.display()))? {
        return Err(format!(
            "A file already exists at keys/search-{}.key in the data folder. Move it to a secure backup, then retry. Removing the active key leaves this file in place.",
            provider.id()
        ));
    }
    Ok(())
}

/// Searches with `client`, which goes through the tools' proxy, at `base`.
pub async fn search(
    client: &reqwest::Client,
    provider: SearchProvider,
    base: &str,
    key: &Secret,
    body: &SearchBody,
) -> Result<SearchReply, SearchError> {
    let query = body.query.trim();
    if query.is_empty() || query.chars().count() > 400 {
        return Err(SearchError::Invalid("give a search of 1 to 400 characters".into()));
    }
    let count = body.count.unwrap_or(DEFAULT_RESULTS).clamp(1, MAX_RESULTS);
    let rb = match provider {
        SearchProvider::Brave => {
            let mut url = reqwest::Url::parse(&format!("{base}/web/search"))
                .map_err(|e| SearchError::Failed(format!("the search address doesn't read: {e}")))?;
            url.query_pairs_mut().append_pair("q", query).append_pair("count", &count.to_string());
            client.get(url).header("accept", "application/json").header("x-subscription-token", key.expose())
        }
        SearchProvider::Tavily => {
            let body = json!({"query": query, "max_results": count, "search_depth": "basic"});
            client
                .post(format!("{base}/search"))
                .bearer_auth(key.expose())
                .header("content-type", "application/json")
                .body(body.to_string())
        }
    };
    let name = provider.name();
    let fetched = tokio::time::timeout(SEARCH_TIME, async {
        let mut resp = rb
            .send()
            .await
            .map_err(|e| SearchError::Failed(format!("cannot reach {name}: {}", redact(&why(&e), key))))?;
        let status = resp.status().as_u16();
        let mut bytes = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| SearchError::Failed(format!("{name}'s answer broke off: {}", redact(&why(&e), key))))?
        {
            if bytes.len() + chunk.len() > MAX_ANSWER_BYTES {
                return Err(SearchError::Failed(format!("{name}'s answer is over 2 MiB")));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((status, bytes))
    })
    .await;
    let (status, bytes) = match fetched {
        Ok(r) => r?,
        Err(_) => {
            return Err(SearchError::Timeout(format!("{name} did not answer within {} s", SEARCH_TIME.as_secs())))
        }
    };
    let said = || message_of(&bytes).map(|m| format!(": {}", redact(&m, key))).unwrap_or_default();
    match status {
        200..=299 => {}
        401 | 403 => {
            return Err(SearchError::Refused(format!(
                "{name} refused the key (HTTP {status}){}; in Settings, remove it and add the right one",
                said()
            )))
        }
        429 => {
            return Err(SearchError::Failed(format!(
                "{name} answered HTTP 429, too many searches or none left this month{}",
                said()
            )))
        }
        _ => return Err(SearchError::Failed(format!("{name} answered HTTP {status}{}", said()))),
    }
    let v: Value =
        serde_json::from_slice(&bytes).map_err(|e| SearchError::Failed(format!("{name}'s answer is not JSON: {e}")))?;
    let results = parse(provider, &v, count as usize);
    let mut text = String::new();
    for (i, r) in results.iter().enumerate() {
        text.push_str(&format!("{}. {}\n   {}\n", i + 1, r.title, r.url));
        if !r.text.is_empty() {
            text.push_str(&format!("   {}\n", r.text));
        }
    }
    if results.is_empty() {
        text.push_str("(No results.)");
    }
    let source = format!("{name}, for the search {query:?}");
    let mut for_model = quote::for_model("web_search", &source, text.trim_end());
    if !results.is_empty() {
        for_model.push_str("\nTo read one of these pages, call read_page with its address, if you have it.");
    }
    Ok(SearchReply { provider, query: query.to_string(), results, for_model })
}

/// The results in a provider's answer, at most `count`, each snippet at
/// most 1,000 characters.
fn parse(provider: SearchProvider, v: &Value, count: usize) -> Vec<SearchResult> {
    let list = match provider {
        SearchProvider::Brave => v.get("web").and_then(|w| w.get("results")),
        SearchProvider::Tavily => v.get("results"),
    };
    let text_field = match provider {
        SearchProvider::Brave => "description",
        SearchProvider::Tavily => "content",
    };
    let s = |r: &Value, f: &str| r.get(f).and_then(Value::as_str).unwrap_or("").to_string();
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let url = s(r, "url");
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return None;
            }
            let text = strip_tags(&s(r, text_field));
            Some(SearchResult { title: strip_tags(&s(r, "title")), url, text: text.chars().take(1000).collect() })
        })
        .take(count)
        .collect()
}

/// Brave marks the words that matched with `<strong>`; the model gets
/// plain text.
fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    super::html::decode(out.split_whitespace().collect::<Vec<_>>().join(" ").as_str())
}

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
    fn each_providers_answer_becomes_plain_results() {
        let brave = json!({"web": {"results": [
            {"title": "The <strong>6529</strong> page", "url": "https://6529.io/", "description": "About &amp; <strong>more</strong>"},
            {"title": "No address", "url": "javascript:x", "description": "dropped"},
            {"title": "Two", "url": "http://example.com/2", "description": ""},
        ]}});
        let r = parse(SearchProvider::Brave, &brave, 5);
        assert_eq!(r.len(), 2);
        assert_eq!(
            r[0],
            SearchResult { title: "The 6529 page".into(), url: "https://6529.io/".into(), text: "About & more".into() }
        );
        let tavily = json!({"results": [{"title": "T", "url": "https://t.example/", "content": "x".repeat(2000)}]});
        let r = parse(SearchProvider::Tavily, &tavily, 5);
        assert_eq!(r[0].text.len(), 1000);
        assert_eq!(parse(SearchProvider::Brave, &json!({}), 5), vec![]);
    }

    #[test]
    fn a_key_is_one_line() {
        assert!(check_key("  BSAkey123  ").is_ok());
        assert!(check_key("").is_err());
        assert!(check_key("two words").is_err());
        assert!(check_key(&"k".repeat(513)).is_err());
    }
}
