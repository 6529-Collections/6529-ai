//! Credential routes: a name, an HTTPS base URL and a secret, which the
//! proxy adds to each request that a session given the route sends to
//! `http://<proxy>/<name>/<path>`. The session gets the API's answer, and
//! the secret stays with the proxy, unless the API sends it back.
//!
//! The routes and their secrets live in one JSON file in the data folder,
//! written to a new file that is renamed over the old one. On Unix the file
//! is readable by its owner only. Nothing in this crate logs, and the API
//! sees a route as a [`Route`], which has no secret.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use hyper::header::{HeaderName, HeaderValue, AUTHORIZATION};
use hyper::Uri;
use serde::{Deserialize, Serialize};

use crate::policy::{normalize_host, Refusal};
use crate::records::sha256_hex;
use crate::{read, write};

/// A route's name, the first segment of the path a session calls. Lowercase
/// so that two names can't differ by case alone.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(type = "string"))]
#[serde(try_from = "String", into = "String")]
pub struct RouteName(String);

impl RouteName {
    pub fn new(name: &str) -> Result<RouteName, RouteError> {
        let ok = !name.is_empty()
            && name.len() <= 64
            && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
            && name.as_bytes()[0].is_ascii_alphanumeric();
        if ok {
            Ok(RouteName(name.to_string()))
        } else {
            Err(RouteError::Invalid(format!(
                "bad route name {name:?}: use 1 to 64 lowercase letters, digits, '-' or '_', starting with a letter or digit"
            )))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RouteName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for RouteName {
    type Error = RouteError;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        RouteName::new(&s)
    }
}

impl From<RouteName> for String {
    fn from(n: RouteName) -> String {
        n.0
    }
}

/// Where the proxy puts the secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Inject {
    /// `Authorization: Bearer <secret>`.
    Bearer,
    /// `<name>: <secret>`, a header the provider names.
    Header { name: String },
    /// `<name>=<secret>`, added to the query.
    Query { name: String },
}

/// A route as the API shows it: everything but the secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Route {
    pub name: RouteName,
    /// `https://host[:port][/path]`, without a trailing slash. A session's
    /// path goes after it.
    pub base: String,
    pub inject: Inject,
    /// When the route was added, Unix milliseconds.
    pub added_ms: u64,
}

/// A route's secret. Its `Debug` hides it, and it has neither `Display`
/// nor `Serialize`, so no log line or answer can carry it by accident.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(secret: impl Into<String>) -> Secret {
        Secret(secret.into())
    }

    fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(hidden)")
    }
}

/// What adding a route takes.
#[derive(Clone, Debug)]
pub struct NewRoute {
    pub name: String,
    pub base: String,
    pub inject: Inject,
    pub secret: Secret,
}

#[derive(Debug)]
pub enum RouteError {
    /// The route can't be used as given. The message never holds the
    /// secret.
    Invalid(String),
    Exists(RouteName),
    NotFound(RouteName),
    /// The file couldn't be written; nothing changed.
    Save(String),
}

impl fmt::Display for RouteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RouteError::Invalid(m) => f.write_str(m),
            RouteError::Exists(n) => write!(f, "a route named {n} exists; remove it first to change it"),
            RouteError::NotFound(n) => write!(f, "no route named {n}"),
            RouteError::Save(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for RouteError {}

/// A base URL taken apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Base {
    /// Normalized, without IPv6 brackets.
    pub(crate) host: String,
    pub(crate) port: u16,
    /// Empty, or `/a/b` without a trailing slash.
    pub(crate) path: String,
}

impl Base {
    pub(crate) fn parse(text: &str) -> Result<Base, RouteError> {
        let t = text.trim();
        let bad = |why: &str| RouteError::Invalid(format!("bad base URL {t:?}: {why}"));
        if t.len() > 2048 {
            return Err(RouteError::Invalid("the base URL is over 2048 characters".into()));
        }
        if t.contains(['?', '#']) {
            return Err(bad("it can't have a query or a fragment"));
        }
        let uri: Uri = t.parse().map_err(|_| bad("it is not a URL"))?;
        if uri.scheme_str() != Some("https") {
            return Err(bad("it must start with https://, so the secret is never sent in the clear"));
        }
        let auth = uri.authority().ok_or_else(|| bad("it has no host"))?;
        if auth.as_str().contains('@') {
            return Err(bad("it can't hold a user name or password; give the credential as the route's secret"));
        }
        let host = normalize_host(auth.host());
        if host.is_empty() {
            return Err(bad("it has no host"));
        }
        let port = auth.port_u16().unwrap_or(443);
        if port == 0 {
            return Err(bad("port 0"));
        }
        let path = uri.path().trim_end_matches('/').to_string();
        if !path_stays_under(&path) {
            return Err(bad("its path has an empty, '.' or '..' segment"));
        }
        Ok(Base { host, port, path })
    }

    /// The Host header: the host, in brackets for IPv6, and the port unless
    /// it is 443.
    pub(crate) fn authority(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        if self.port == 443 {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }

    fn url(&self) -> String {
        format!("https://{}{}", self.authority(), self.path)
    }
}

/// One route, with its secret, while the proxy runs.
#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) route: Route,
    pub(crate) base: Base,
    secret: Secret,
}

/// What the proxy sends for one request through a route.
#[derive(Debug)]
pub(crate) struct Outgoing {
    /// Path and query as sent, with the secret when it goes in the query.
    pub(crate) path: String,
    /// Path and query as recorded: without the secret.
    pub(crate) recorded: String,
    /// The header that carries the secret, when one does. The caller's
    /// own values of this header are dropped first.
    pub(crate) header: Option<(HeaderName, HeaderValue)>,
    /// SHA-256 of the header value, or of the `name=value` query pair, that
    /// carried the secret.
    pub(crate) credential_sha256: String,
}

impl Entry {
    fn new(new: NewRoute, added_ms: u64) -> Result<Entry, RouteError> {
        let name = RouteName::new(new.name.trim())?;
        let base = Base::parse(&new.base)?;
        let inject = check_inject(new.inject)?;
        check_secret(&new.secret)?;
        Ok(Entry { route: Route { name, base: base.url(), inject, added_ms }, base, secret: new.secret })
    }

    /// The path and query a session sent after the route's name, as they
    /// go to the API. A path that would leave the base is refused.
    pub(crate) fn outgoing(&self, rest: &str, query: Option<&str>) -> Result<Outgoing, Refusal> {
        if !path_stays_under(rest) {
            return Err(Refusal::RoutePath);
        }
        let mut path = format!("{}{rest}", self.base.path);
        if path.is_empty() {
            path.push('/');
        }
        let dropped = match &self.route.inject {
            Inject::Query { name } => Some(name.as_str()),
            _ => None,
        };
        let kept: Vec<&str> = query
            .unwrap_or("")
            .split('&')
            .filter(|pair| !pair.is_empty() && !dropped.is_some_and(|name| query_key_is(pair, name)))
            .collect();
        let recorded = if kept.is_empty() { path.clone() } else { format!("{path}?{}", kept.join("&")) };
        let secret = self.secret.expose();
        let header = |name: HeaderName, value: String| {
            let mut v = HeaderValue::from_str(&value).map_err(|_| Refusal::BadRequest)?;
            v.set_sensitive(true);
            Ok::<_, Refusal>(Outgoing {
                path: recorded.clone(),
                recorded: recorded.clone(),
                credential_sha256: sha256_hex(value.as_bytes()),
                header: Some((name, v)),
            })
        };
        match &self.route.inject {
            Inject::Bearer => header(AUTHORIZATION, format!("Bearer {secret}")),
            Inject::Header { name } => {
                header(HeaderName::from_bytes(name.as_bytes()).map_err(|_| Refusal::BadRequest)?, secret.to_string())
            }
            Inject::Query { name } => {
                let pair = format!("{name}={}", percent_encode(secret));
                let sep = if kept.is_empty() { '?' } else { '&' };
                Ok(Outgoing {
                    path: format!("{recorded}{sep}{pair}"),
                    credential_sha256: sha256_hex(pair.as_bytes()),
                    recorded,
                    header: None,
                })
            }
        }
    }

    /// The header the caller's own values are dropped from, when the secret
    /// goes in a header.
    pub(crate) fn header_name(&self) -> Option<HeaderName> {
        match &self.route.inject {
            Inject::Bearer => Some(AUTHORIZATION),
            Inject::Header { name } => HeaderName::from_bytes(name.as_bytes()).ok(),
            Inject::Query { .. } => None,
        }
    }
}

/// Headers that carry the request itself or the proxy's own credentials.
/// A secret put in one would be dropped, or would break the request.
const NOT_INJECTABLE: &[&str] = &[
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "proxy-authorization",
    "proxy-authenticate",
    "proxy-connection",
    "te",
    "trailer",
    "upgrade",
    "expect",
];

fn check_inject(inject: Inject) -> Result<Inject, RouteError> {
    match inject {
        Inject::Bearer => Ok(Inject::Bearer),
        Inject::Header { name } => {
            let lower = name.trim().to_ascii_lowercase();
            if lower.is_empty() || HeaderName::from_bytes(lower.as_bytes()).is_err() {
                return Err(RouteError::Invalid(format!("{name:?} is not a header name")));
            }
            if NOT_INJECTABLE.contains(&lower.as_str()) {
                return Err(RouteError::Invalid(format!("the proxy manages the {lower} header itself; name another")));
            }
            Ok(Inject::Header { name: lower })
        }
        Inject::Query { name } => {
            let name = name.trim().to_string();
            let ok = !name.is_empty() && name.len() <= 128 && name.bytes().all(unreserved);
            if !ok {
                return Err(RouteError::Invalid(format!(
                    "bad query parameter name {name:?}: use 1 to 128 letters, digits, '-', '.', '_' or '~'"
                )));
            }
            Ok(Inject::Query { name })
        }
    }
}

/// The checks name what is wrong, never the secret.
fn check_secret(secret: &Secret) -> Result<(), RouteError> {
    let s = secret.expose();
    let bad = |why: &str| Err(RouteError::Invalid(format!("the secret {why}")));
    if s.is_empty() {
        return bad("is empty");
    }
    if s.len() > 8192 {
        return bad("is over 8192 bytes");
    }
    if s.trim() != s {
        return bad("starts or ends with a space or a line break; paste it without");
    }
    if s.bytes().any(|b| !(0x20..0x7f).contains(&b)) {
        return bad("has a character other than printable ASCII, which a header can't carry");
    }
    Ok(())
}

fn unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if unreserved(b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `None` for a `%` without two hex digits after it.
fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3)?;
            let hex = std::str::from_utf8(hex).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

/// Whether a `key=value` pair's key is `name`, read as a server would: with
/// escapes and `+` decoded, and in any case, since some servers ignore case.
fn query_key_is(pair: &str, name: &str) -> bool {
    let key = pair.split('=').next().unwrap_or("").replace('+', " ");
    percent_decode(&key).is_some_and(|k| k.eq_ignore_ascii_case(name.as_bytes()))
}

/// Whether `path`, empty or starting with `/`, stays under whatever it is
/// appended to. Refused: a `.` or `..` segment, raw or percent-encoded,
/// behind an encoded slash, or with a `;` parameter after it, as some
/// servers read `..;`; a backslash or a control character; an empty
/// segment anywhere but at the end; and a `%` that starts no escape.
pub(crate) fn path_stays_under(path: &str) -> bool {
    if path.is_empty() {
        return true;
    }
    let Some(rest) = path.strip_prefix('/') else { return false };
    let segments: Vec<&str> = rest.split('/').collect();
    let last = segments.len() - 1;
    for (i, seg) in segments.iter().enumerate() {
        if seg.is_empty() {
            if i == last {
                continue;
            }
            return false;
        }
        let Some(decoded) = percent_decode(seg) else { return false };
        if decoded.iter().any(|&b| b < 0x20 || b == 0x7f || b == b'\\') {
            return false;
        }
        for piece in decoded.split(|&b| b == b'/') {
            let piece = piece.split(|&b| b == b';').next().unwrap_or(piece);
            if piece == b"." || piece == b".." {
                return false;
            }
        }
    }
    true
}

/// A request's target split for a route: `/<name><rest>?<query>`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RouteCall<'a> {
    /// `None` when the first segment is no route name.
    pub(crate) name: Option<RouteName>,
    /// Empty, or from the `/` after the name.
    pub(crate) rest: &'a str,
    pub(crate) query: Option<&'a str>,
}

impl RouteCall<'_> {
    pub(crate) fn parse(target: &str) -> RouteCall<'_> {
        let (path, query) = match target.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (target, None),
        };
        let after = path.strip_prefix('/').unwrap_or("");
        let (name, rest) = match after.find('/') {
            Some(i) => (&after[..i], &after[i..]),
            None => (after, ""),
        };
        RouteCall { name: RouteName::new(name).ok(), rest, query }
    }
}

/// The routes' file, as written: each route with its secret.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoutesFile {
    routes: Vec<StoredRoute>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredRoute {
    name: String,
    base: String,
    inject: Inject,
    added_ms: u64,
    secret: String,
}

/// Every route, kept in its file when it has one.
#[derive(Debug)]
pub(crate) struct RouteStore {
    file: Option<PathBuf>,
    routes: RwLock<BTreeMap<RouteName, Arc<Entry>>>,
}

impl RouteStore {
    /// Reads the file, or starts empty when there is none. A file that
    /// can't be read is an error, so routes never vanish unnoticed.
    pub(crate) fn open(file: Option<PathBuf>) -> io::Result<RouteStore> {
        let mut routes = BTreeMap::new();
        if let Some(path) = &file {
            let fail = |why: String| {
                io::Error::other(format!("cannot read the credential routes in {}: {why}", path.display()))
            };
            match fs::read(path) {
                Ok(bytes) => {
                    keep_private(path);
                    // Where the fault is, never serde's own message: that
                    // can quote a value, and a value here can be a secret.
                    let stored: RoutesFile = serde_json::from_slice(&bytes).map_err(|e| {
                        fail(format!("not a routes file: a fault at line {}, column {}", e.line(), e.column()))
                    })?;
                    for s in stored.routes {
                        let new = NewRoute { name: s.name, base: s.base, inject: s.inject, secret: Secret(s.secret) };
                        let entry = Entry::new(new, s.added_ms).map_err(|e| fail(e.to_string()))?;
                        routes.insert(entry.route.name.clone(), Arc::new(entry));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(fail(e.to_string())),
            }
        }
        Ok(RouteStore { file, routes: RwLock::new(routes) })
    }

    pub(crate) fn list(&self) -> Vec<Route> {
        read(&self.routes).values().map(|e| e.route.clone()).collect()
    }

    pub(crate) fn get(&self, name: &RouteName) -> Option<Arc<Entry>> {
        read(&self.routes).get(name).cloned()
    }

    /// The route among `given` that serves an HTTPS request the proxy read
    /// under TLS recording: one whose base URL has the request's host and
    /// port, and a path the request's path is at or under, by whole
    /// segments. The longest such base wins. Returns the route, and the
    /// rest of the path and the query as [`Entry::outgoing`] takes them.
    pub(crate) fn for_https<'a>(
        &self,
        given: &[RouteName],
        host: &str,
        port: u16,
        target: &'a str,
    ) -> Option<(Arc<Entry>, &'a str, Option<&'a str>)> {
        let (path, query) = match target.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (target, None),
        };
        let routes = read(&self.routes);
        let best = given
            .iter()
            .filter_map(|name| routes.get(name))
            .filter(|e| e.base.host == host && e.base.port == port)
            .filter_map(|e| {
                let rest = path.strip_prefix(e.base.path.as_str())?;
                (rest.is_empty() || rest.starts_with('/')).then_some((e, rest))
            })
            .max_by_key(|(e, _)| e.base.path.len())?;
        Some((best.0.clone(), best.1, query))
    }

    pub(crate) fn add(&self, new: NewRoute, added_ms: u64) -> Result<Route, RouteError> {
        let entry = Entry::new(new, added_ms)?;
        let mut routes = write(&self.routes);
        if routes.contains_key(&entry.route.name) {
            return Err(RouteError::Exists(entry.route.name.clone()));
        }
        let route = entry.route.clone();
        let mut next = routes.clone();
        next.insert(route.name.clone(), Arc::new(entry));
        self.save(&next)?;
        *routes = next;
        Ok(route)
    }

    pub(crate) fn remove(&self, name: &RouteName) -> Result<Route, RouteError> {
        let mut routes = write(&self.routes);
        let mut next = routes.clone();
        let gone = next.remove(name).ok_or_else(|| RouteError::NotFound(name.clone()))?;
        self.save(&next)?;
        *routes = next;
        Ok(gone.route.clone())
    }

    fn save(&self, routes: &BTreeMap<RouteName, Arc<Entry>>) -> Result<(), RouteError> {
        let Some(path) = &self.file else { return Ok(()) };
        let file = RoutesFile {
            routes: routes
                .values()
                .map(|e| StoredRoute {
                    name: e.route.name.to_string(),
                    base: e.route.base.clone(),
                    inject: e.route.inject.clone(),
                    added_ms: e.route.added_ms,
                    secret: e.secret.expose().to_string(),
                })
                .collect(),
        };
        let mut bytes = serde_json::to_vec_pretty(&file).map_err(|e| RouteError::Save(e.to_string()))?;
        bytes.push(b'\n');
        write_private(path, &bytes)
            .map_err(|e| RouteError::Save(format!("cannot write {}: {e}; nothing changed", path.display())))
    }
}

/// Writes through a new file renamed over the old, so a crash leaves the
/// old file or the new one, never half of one. On Unix the folder is 0700
/// and the file 0600 from the moment it exists.
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    make_private_dir(dir)?;
    let tmp = path.with_extension("json.new");
    let _ = fs::remove_file(&tmp);
    let written = (|| {
        let mut f = create_private(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()
    })();
    if let Err(e) = written.and_then(|_| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

#[cfg(unix)]
fn make_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    if dir.is_dir() {
        return Ok(());
    }
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

#[cfg(not(unix))]
fn make_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(unix)]
fn create_private(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new().write(true).create_new(true).open(path)
}

/// A file someone loosened by hand goes back to its owner only.
#[cfg(unix)]
fn keep_private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::metadata(path) {
        if meta.permissions().mode() & 0o077 != 0 {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
    }
}

#[cfg(not(unix))]
fn keep_private(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(name: &str, base: &str, inject: Inject, secret: &str) -> NewRoute {
        NewRoute { name: name.into(), base: base.into(), inject, secret: Secret::new(secret) }
    }

    fn entry(base: &str, inject: Inject) -> Entry {
        Entry::new(new("r", base, inject, "s3cret/+="), 1).unwrap()
    }

    #[test]
    fn names_are_lowercase_path_segments() {
        assert!(RouteName::new("code-host_2").is_ok());
        for bad in ["", "Code", "-x", "a.b", "a/b", "..", &"x".repeat(65)] {
            assert!(RouteName::new(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn base_urls_are_https_with_no_credentials_query_or_dot_segments() {
        let b = Base::parse("https://API.Example.com/v1/").unwrap();
        assert_eq!((b.host.as_str(), b.port, b.path.as_str()), ("api.example.com", 443, "/v1"));
        assert_eq!(b.url(), "https://api.example.com/v1");
        let b = Base::parse("https://[2001:db8::1]:8443").unwrap();
        assert_eq!((b.authority().as_str(), b.path.as_str()), ("[2001:db8::1]:8443", ""));
        for bad in [
            "http://api.example.com",
            "https://user:pw@api.example.com",
            "https://api.example.com/?key=1",
            "https://api.example.com/#x",
            "https://api.example.com/a/../b",
            "https://api.example.com//b",
            "https://api.example.com:0",
            "api.example.com",
        ] {
            assert!(Base::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn paths_that_climb_out_are_refused() {
        for ok in ["", "/", "/a", "/a/b/", "/a%2Fb", "/a.b", "/...", "/v1/x;y"] {
            assert!(path_stays_under(ok), "{ok:?}");
        }
        for bad in [
            "a",
            "/..",
            "/a/../b",
            "/%2e%2e/b",
            "/%2E./b",
            "/.%2e",
            "/a%2F..%2Fb",
            "/a%2f%2E%2E",
            "/..;/admin",
            "/.",
            "/a/./b",
            "//evil.example/x",
            "/a//b",
            "/a\\..\\b",
            "/a%5C..",
            "/%00",
            "/%zz",
            "/%2",
        ] {
            assert!(!path_stays_under(bad), "{bad:?}");
        }
    }

    #[test]
    fn calls_split_into_name_rest_and_query() {
        let c = RouteCall::parse("/gh/repos/x?per_page=1");
        assert_eq!((c.name.unwrap().as_str(), c.rest, c.query), ("gh", "/repos/x", Some("per_page=1")));
        let c = RouteCall::parse("/gh");
        assert_eq!((c.name.unwrap().as_str(), c.rest, c.query), ("gh", "", None));
        assert!(RouteCall::parse("/").name.is_none());
        assert!(RouteCall::parse("/Bad/x").name.is_none());
    }

    #[test]
    fn the_secret_goes_where_the_route_says_and_never_into_the_record() {
        let e = entry("https://api.example.com/v1", Inject::Bearer);
        let o = e.outgoing("/me", Some("a=1")).unwrap();
        assert_eq!((o.path.as_str(), o.recorded.as_str()), ("/v1/me?a=1", "/v1/me?a=1"));
        let (name, value) = o.header.unwrap();
        assert_eq!((name.as_str(), value.to_str().unwrap()), ("authorization", "Bearer s3cret/+="));
        assert!(value.is_sensitive());
        assert_eq!(o.credential_sha256, sha256_hex(b"Bearer s3cret/+="));

        let e = entry("https://api.example.com", Inject::Header { name: "X-Api-Key".into() });
        assert_eq!(e.route.inject, Inject::Header { name: "x-api-key".into() });
        let o = e.outgoing("", None).unwrap();
        assert_eq!(o.path, "/");
        assert_eq!(o.header.unwrap().1.to_str().unwrap(), "s3cret/+=");
        assert_eq!(e.header_name().unwrap().as_str(), "x-api-key");

        let e = entry("https://api.example.com", Inject::Query { name: "key".into() });
        let o = e.outgoing("/q", Some("KEY=mine&x=1&key=also&k%65y=too&keyring=2")).unwrap();
        assert_eq!(o.recorded, "/q?x=1&keyring=2");
        assert_eq!(o.path, "/q?x=1&keyring=2&key=s3cret%2F%2B%3D");
        assert_eq!(o.credential_sha256, sha256_hex(b"key=s3cret%2F%2B%3D"));
        assert!(o.header.is_none() && e.header_name().is_none());
        assert_eq!(e.outgoing("/q", None).unwrap().path, "/q?key=s3cret%2F%2B%3D");

        assert_eq!(e.outgoing("/a/../b", None).unwrap_err(), Refusal::RoutePath);
    }

    #[test]
    fn bad_injections_and_secrets_are_refused_without_naming_the_secret() {
        let base = "https://api.example.com";
        for inject in [
            Inject::Header { name: "Host".into() },
            Inject::Header { name: "proxy-authorization".into() },
            Inject::Header { name: "bad name".into() },
            Inject::Query { name: "a&b".into() },
            Inject::Query { name: "".into() },
        ] {
            assert!(Entry::new(new("r", base, inject.clone(), "fine"), 1).is_err(), "{inject:?}");
        }
        for secret in ["", " padded", "line\nbreak", "caf\u{e9}"] {
            let err = Entry::new(new("r", base, Inject::Bearer, secret), 1).unwrap_err().to_string();
            assert!(err.starts_with("the secret "), "{err}");
            if !secret.trim().is_empty() {
                assert!(!err.contains(secret.trim()), "{err}");
            }
        }
        assert_eq!(format!("{:?}", Secret::new("hunter2")), "Secret(hidden)");
    }

    #[test]
    fn an_https_request_takes_the_route_with_the_longest_base_at_or_above_its_path() {
        let store = RouteStore::open(None).unwrap();
        store.add(new("root", "https://api.example.com", Inject::Bearer, "a"), 1).unwrap();
        store.add(new("v1", "https://api.example.com/v1", Inject::Bearer, "b"), 1).unwrap();
        store.add(new("port", "https://api.example.com:8443/v1", Inject::Bearer, "c"), 1).unwrap();
        let all: Vec<RouteName> = ["root", "v1", "port"].iter().map(|n| RouteName::new(n).unwrap()).collect();
        let pick = |given: &[RouteName], port: u16, target: &'static str| {
            store
                .for_https(given, "api.example.com", port, target)
                .map(|(e, rest, query)| (e.route.name.to_string(), rest, query))
        };
        assert_eq!(pick(&all, 443, "/v1/user?x=1"), Some(("v1".into(), "/user", Some("x=1"))));
        assert_eq!(pick(&all, 443, "/v1"), Some(("v1".into(), "", None)));
        assert_eq!(pick(&all, 443, "/v10/user"), Some(("root".into(), "/v10/user", None)), "whole segments only");
        assert_eq!(pick(&all, 8443, "/v1/x"), Some(("port".into(), "/x", None)));
        assert_eq!(pick(&all, 8443, "/v2/x"), None);
        assert_eq!(pick(&all[1..2], 443, "/v2/x"), None, "only the routes the client was given");
        assert!(store.for_https(&all, "other.example.com", 443, "/v1/x").is_none());
    }

    #[test]
    fn the_store_keeps_routes_in_its_file_and_refuses_a_name_twice() {
        let dir = std::env::temp_dir().join(format!("ai-egress-routes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("secrets").join("egress-routes.json");
        let store = RouteStore::open(Some(path.clone())).unwrap();
        let route = store.add(new("gh", "https://api.example.com", Inject::Bearer, "tok-1"), 7).unwrap();
        assert_eq!(route.base, "https://api.example.com");
        assert!(matches!(
            store.add(new("gh", "https://api.example.org", Inject::Bearer, "tok-2"), 8),
            Err(RouteError::Exists(_))
        ));
        let again = RouteStore::open(Some(path.clone())).unwrap();
        assert_eq!(again.list(), vec![route.clone()]);
        assert!(fs::read_to_string(&path).unwrap().contains("tok-1"), "the file holds the secret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert_eq!(again.remove(&route.name).unwrap(), route);
        assert!(matches!(again.remove(&route.name), Err(RouteError::NotFound(_))));
        assert!(RouteStore::open(Some(path.clone())).unwrap().list().is_empty());
        assert!(!fs::read_to_string(&path).unwrap().contains("tok-1"));

        fs::write(&path, "{\"routes\": [{\"name\": \"x\"}]}").unwrap();
        let err = RouteStore::open(Some(path.clone())).unwrap_err().to_string();
        assert!(err.contains("cannot read the credential routes"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }
}
