//! Who is calling, and whether the request may come from where it does.

use ai_store::AppKey;
use hyper::header::{HeaderMap, AUTHORIZATION, HOST, ORIGIN};

#[derive(Clone, Debug)]
pub enum Caller {
    /// Whoever holds the owner token from `run/api.json`, such as the
    /// command line.
    Owner,
    /// An app key (local) or an API key (gateway).
    Key(AppKey),
}

impl Caller {
    pub fn allows_model(&self, model: &str) -> bool {
        match self {
            Caller::Owner => true,
            Caller::Key(k) => k.allows_model(model),
        }
    }

    /// The models the caller's key names, or None for a caller that uses
    /// every model.
    pub fn models(&self) -> Option<&[String]> {
        match self {
            Caller::Owner => None,
            Caller::Key(k) => k.models.as_deref(),
        }
    }

    pub fn is_owner(&self) -> bool {
        matches!(self, Caller::Owner)
    }

    /// Whether the caller may start and use VM and hosting sessions: the
    /// owner, or an app key made for them.
    pub fn may_use_sessions(&self) -> bool {
        match self {
            Caller::Owner => true,
            Caller::Key(k) => k.sessions,
        }
    }

    /// The app key a session call comes from, which reaches only the
    /// sessions it started; `None` for the owner, who reaches all.
    pub fn session_key(&self) -> Option<i64> {
        match self {
            Caller::Owner => None,
            Caller::Key(k) => Some(k.id),
        }
    }
}

/// The token after `Bearer `.
pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    let v = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = v.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim()).filter(|t| !t.is_empty())
}

/// Compares secrets in time that depends only on their lengths.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Spec 2.1: locally the Host header must be `127.0.0.1:<port>` or
/// `[::1]:<port>`. A page on another site that rebinds its name to 127.0.0.1
/// sends its own name here, and is refused.
pub fn host_ok(headers: &HeaderMap, port: u16) -> bool {
    let Some(host) = headers.get(HOST).and_then(|h| h.to_str().ok()) else { return false };
    host == format!("127.0.0.1:{port}") || host == format!("[::1]:{port}")
}

/// A request from a browser page carries an Origin. The chat page this
/// service serves is the same origin and may call; another page may only
/// with a key that lists its origin. Programs send no Origin.
pub fn origin_ok(headers: &HeaderMap, caller: &Caller) -> bool {
    let Some(origin) = headers.get(ORIGIN) else { return true };
    let Ok(origin) = origin.to_str() else { return false };
    let host = headers.get(HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let same = !host.is_empty()
        && (origin.eq_ignore_ascii_case(&format!("http://{host}"))
            || origin.eq_ignore_ascii_case(&format!("https://{host}")));
    same || matches!(caller, Caller::Key(k) if k.allows_origin(origin))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::header::HeaderValue;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    fn key(origins: &[&str]) -> Caller {
        Caller::Key(AppKey {
            id: 1,
            name: "k".into(),
            models: Some(vec!["a".into()]),
            origins: origins.iter().map(|s| s.to_string()).collect(),
            created_at: 0,
            expires_at: 1,
            revoked_at: None,
            sessions: false,
            mcp: false,
            metrics: false,
        })
    }

    #[test]
    fn bearer_tokens_are_read() {
        assert_eq!(bearer(&headers(&[("authorization", "Bearer abc")])), Some("abc"));
        assert_eq!(bearer(&headers(&[("authorization", "bearer  abc ")])), Some("abc"));
        assert_eq!(bearer(&headers(&[("authorization", "Basic abc")])), None);
        assert_eq!(bearer(&headers(&[("authorization", "Bearer ")])), None);
        assert_eq!(bearer(&headers(&[])), None);
    }

    #[test]
    fn hosts_must_be_loopback_addresses_with_the_port() {
        assert!(host_ok(&headers(&[("host", "127.0.0.1:4000")]), 4000));
        assert!(host_ok(&headers(&[("host", "[::1]:4000")]), 4000));
        assert!(!host_ok(&headers(&[("host", "localhost:4000")]), 4000));
        assert!(!host_ok(&headers(&[("host", "127.0.0.1:4001")]), 4000));
        assert!(!host_ok(&headers(&[("host", "evil.example:4000")]), 4000));
        assert!(!host_ok(&headers(&[]), 4000));
    }

    #[test]
    fn origins_are_same_site_or_listed() {
        let host = ("host", "127.0.0.1:4000");
        assert!(origin_ok(&headers(&[host]), &Caller::Owner));
        assert!(origin_ok(&headers(&[host, ("origin", "http://127.0.0.1:4000")]), &Caller::Owner));
        assert!(!origin_ok(&headers(&[host, ("origin", "https://evil.example")]), &Caller::Owner));
        assert!(!origin_ok(&headers(&[host, ("origin", "null")]), &key(&[])));
        assert!(origin_ok(&headers(&[host, ("origin", "https://app.example")]), &key(&["https://app.example"])));
    }

    #[test]
    fn scopes_limit_models() {
        assert!(Caller::Owner.allows_model("anything"));
        assert!(key(&[]).allows_model("a"));
        assert!(!key(&[]).allows_model("b"));
    }

    #[test]
    fn constant_time_eq_compares() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
