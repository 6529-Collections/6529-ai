//! Pulls of container images by digest, for sessions' images.
//!
//! Every request a pull makes goes through an `ai_egress` proxy of its
//! own, the code the tools' proxy runs ([`crate::tools::proxy`]), on
//! 127.0.0.1. So a pull refuses what the internet access offer's proxy
//! refuses, loopback, private and link-local addresses among them, after
//! DNS and at every redirect, and the proxy keeps a hash-chained record of
//! each request: method, host, path, status and the SHA-256 of each body.
//! The records are in `host/oci/egress/` in the data folder.
//!
//! The limits, each written in [`ai_host::oci`] or here:
//! - only `https`, and only anonymous pulls: a registry's `Bearer`
//!   challenge gets a token asked for without credentials;
//! - an index, a manifest or a token answer of at most 4 MiB;
//! - at most 128 layers, whose sizes the manifest gives, adding up to at
//!   most the largest workspace a running session offer allows;
//! - a blob that sends more bytes than its size, or another SHA-256 than
//!   its digest, fails the pull;
//! - 10 seconds to connect, 60 seconds of silence on a read, and one hour
//!   for the whole pull;
//! - one pull at a time.
//!
//! Blobs are kept in `host/oci/blobs/sha256/<hex>`, written there only once
//! their SHA-256 matched, so a layer two images share is fetched once. The
//! cache keeps at most [`CACHE_BYTES`]; past that, the blobs used longest
//! ago are deleted after each pull.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ai_host::oci::{self, Digest, Document, ImportLimits, Reference, Verified};
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncWriteExt;

use crate::tools::proxy::{ProxySetup, ToolProxy};

/// The one client of the pulls' proxy.
pub const CLIENT: &str = "image-pulls";

/// The most the blob cache keeps.
pub const CACHE_BYTES: u64 = 16 << 30;

/// The longest one pull may take.
pub const PULL_TIME: Duration = Duration::from_secs(3600);

/// How pulls are set up. The service uses the defaults; tests let a
/// stand-in registry on loopback answer over plain HTTP.
#[derive(Clone, Debug)]
pub struct PullSetup {
    pub proxy: ProxySetup,
    /// "https", or "http" for tests.
    pub scheme: &'static str,
    /// Whether an image's files must keep their owners, which needs root.
    /// Only tests turn it off.
    pub owners: oci::Owners,
}

impl Default for PullSetup {
    fn default() -> Self {
        PullSetup { proxy: ProxySetup::default(), scheme: "https", owners: oci::Owners::Required }
    }
}

/// What a pull fetched: the documents, checked, and the layers' files in
/// the cache.
pub struct Fetched {
    pub named: Vec<u8>,
    pub manifest: Option<Vec<u8>>,
    pub verified: Verified,
    pub layers: Vec<PathBuf>,
}

/// The pulls of one service: the cache folder, the proxy once a pull
/// starts it, and the lock that runs one pull at a time.
pub struct Puller {
    dir: PathBuf,
    setup: PullSetup,
    proxy: tokio::sync::OnceCell<ToolProxy>,
    one: tokio::sync::Mutex<()>,
    /// Held by an import running in this process, from its start to its
    /// end. A request cancelled meanwhile drops its pull lock, and the
    /// import goes on; the next pull waits for this.
    imports: std::sync::Arc<std::sync::Mutex<()>>,
}

impl Puller {
    /// Pulls keep their blobs and records in `dir`, `host/oci/`.
    pub fn new(dir: PathBuf, setup: PullSetup) -> Puller {
        Puller {
            dir,
            setup,
            proxy: tokio::sync::OnceCell::new(),
            one: tokio::sync::Mutex::new(()),
            imports: std::sync::Arc::new(std::sync::Mutex::new(())),
        }
    }

    pub fn blobs(&self) -> PathBuf {
        self.dir.join("blobs").join("sha256")
    }

    /// Whether an image made here must keep its files' owners.
    pub fn owners(&self) -> oci::Owners {
        self.setup.owners
    }

    /// Holds the pull lock while the guard lives, once no import in this
    /// process runs, a cancelled pull's included.
    pub async fn lock(&self) -> tokio::sync::MutexGuard<'_, ()> {
        let guard = self.one.lock().await;
        let imports = self.imports.clone();
        let _ = tokio::task::spawn_blocking(move || drop(imports.lock())).await;
        guard
    }

    /// What an import running in this process holds while it runs.
    pub fn import_gate(&self) -> std::sync::Arc<std::sync::Mutex<()>> {
        self.imports.clone()
    }

    async fn client(&self) -> Result<&reqwest::Client, String> {
        let proxy = self
            .proxy
            .get_or_try_init(|| {
                ToolProxy::start_for(
                    self.dir.join("egress"),
                    CLIENT,
                    "the image pulls' proxy",
                    self.setup.proxy.clone(),
                    Some(Duration::from_secs(60)),
                )
            })
            .await?;
        Ok(proxy.client())
    }

    /// Fetches what `reference` names, checks every digest, and leaves the
    /// layers in the cache. The caller holds [`Puller::lock`].
    pub async fn fetch(&self, reference: &Reference, limits: &ImportLimits) -> Result<Fetched, String> {
        let since = now_ms();
        match tokio::time::timeout(PULL_TIME, self.fetch_now(reference, limits)).await {
            Ok(Ok(f)) => Ok(f),
            Ok(Err(e)) => Err(self.with_refusal(e, since)),
            Err(_) => Err(format!("the pull of {reference} took more than {} minutes", PULL_TIME.as_secs() / 60)),
        }
    }

    /// An HTTPS connection the proxy refuses ends before any answer, so
    /// the client sees only a failed tunnel; the proxy's record of this
    /// pull names the reason.
    fn with_refusal(&self, e: String, since: u64) -> String {
        if e.contains("the pulls' proxy refused") {
            return e;
        }
        let Some(proxy) = self.proxy.get() else { return e };
        match proxy.last(8).into_iter().rev().find(|r| r.time_ms >= since && r.refused.is_some()) {
            Some(r) => format!("the pulls' proxy refused {}:{}: {}", r.host, r.port, r.refused.unwrap_or_default()),
            None => e,
        }
    }

    async fn fetch_now(&self, reference: &Reference, limits: &ImportLimits) -> Result<Fetched, String> {
        let client = self.client().await?.clone();
        let mut session = Registry { client, scheme: self.setup.scheme, reference, token: None };
        let (named, content_type) = session.document(&reference.digest).await?;
        let manifest = match oci::parse_document(&named, content_type.as_deref())? {
            Document::Manifest(_) => None,
            Document::Index(list) => {
                let entry = oci::choose(&list, oci::host_architecture())?;
                let digest = Digest::parse(&entry.digest)?;
                if entry.size > oci::MAX_DOCUMENT_BYTES {
                    return Err(format!("the index lists a manifest of {} bytes; the most is 4 MiB", entry.size));
                }
                Some(session.document(&digest).await?.0)
            }
        };
        let verified = oci::verify(reference, &named, manifest.as_deref(), limits)?;
        let blobs = self.blobs();
        tokio::fs::create_dir_all(&blobs).await.map_err(|e| format!("{}: {e}", blobs.display()))?;
        #[cfg(unix)]
        {
            let mut need: u64 = 1 << 30;
            for layer in &verified.manifest.layers {
                let hex = Digest::parse(&layer.digest)?.hex().to_string();
                if tokio::fs::metadata(blobs.join(hex)).await.ok().map(|m| m.len()) != Some(layer.size) {
                    need = need.saturating_add(layer.size);
                }
            }
            oci::room_for(&blobs, need).map_err(|e| e.to_string())?;
        }
        let mut layers = Vec::new();
        for (i, layer) in verified.manifest.layers.iter().enumerate() {
            let digest = Digest::parse(&layer.digest)?;
            let path = blobs.join(digest.hex());
            let have = tokio::fs::metadata(&path).await.ok().map(|m| m.len());
            // A cached layer is hashed again before it is used: the cache
            // is a folder anyone with this service's rights can change.
            let kept = have == Some(layer.size) && hashes_to(&path, &digest).await;
            if kept {
                touch(&path);
            } else {
                let _ = tokio::fs::remove_file(&path).await;
                session
                    .blob(&digest, layer.size, &path)
                    .await
                    .map_err(|e| format!("layer {} of {}: {e}", i + 1, verified.manifest.layers.len()))?;
            }
            layers.push(path);
        }
        Ok(Fetched { named, manifest, verified, layers })
    }

    /// Deletes the blobs used longest ago until the cache holds at most
    /// [`CACHE_BYTES`], keeping those in `keep`.
    pub fn prune(&self, keep: &[PathBuf]) {
        let Ok(entries) = std::fs::read_dir(self.blobs()) else { return };
        let mut all: Vec<(SystemTime, u64, PathBuf)> = entries
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                Some((m.modified().ok()?, m.len(), e.path()))
            })
            .collect();
        let mut total: u64 = all.iter().map(|(_, n, _)| n).sum();
        all.sort();
        for (_, n, path) in all {
            if total <= CACHE_BYTES {
                break;
            }
            if keep.contains(&path) {
                continue;
            }
            if std::fs::remove_file(&path).is_ok() {
                total -= n;
            }
        }
    }
}

/// Whether the file at `path` hashes to `digest`.
async fn hashes_to(path: &Path, digest: &Digest) -> bool {
    let (path, want) = (path.to_path_buf(), digest.hex().to_string());
    tokio::task::spawn_blocking(move || {
        std::fs::File::open(&path)
            .and_then(|mut f| {
                let mut h = Sha256::new();
                std::io::copy(&mut f, &mut HashWrite(&mut h))?;
                Ok(ai_host::workspace::hex(&h.finalize()) == want)
            })
            .unwrap_or(false)
    })
    .await
    .unwrap_or(false)
}

/// A writer that feeds a hasher, for `io::copy`.
struct HashWrite<'a>(&'a mut Sha256);

impl std::io::Write for HashWrite<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.update(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Marks a blob as used now, for the cache's order.
fn touch(path: &Path) {
    if let Ok(f) = std::fs::File::options().append(true).open(path) {
        let _ = f.set_modified(SystemTime::now());
    }
}

/// One pull's talk with a registry, with the token its challenge gave.
struct Registry<'a> {
    client: reqwest::Client,
    scheme: &'static str,
    reference: &'a Reference,
    token: Option<String>,
}

impl Registry<'_> {
    fn url(&self, kind: &str, digest: &Digest) -> String {
        format!("{}://{}/v2/{}/{kind}/{digest}", self.scheme, self.reference.api_host(), self.reference.repository)
    }

    /// A GET, once more with a token when the registry asks for one.
    async fn get(&mut self, url: &str, accept: &str) -> Result<reqwest::Response, String> {
        for attempt in 0..2 {
            let mut req = self.client.get(url).header(reqwest::header::ACCEPT, accept);
            if let Some(t) = &self.token {
                req = req.bearer_auth(t);
            }
            let resp = req.send().await.map_err(|e| format!("{}: {}", self.reference.registry, plain(&e)))?;
            refused(&resp, url)?;
            if resp.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                let challenge = resp
                    .headers()
                    .get(reqwest::header::WWW_AUTHENTICATE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                self.token = Some(self.token_for(&challenge).await?);
                continue;
            }
            if !resp.status().is_success() {
                let status = resp.status();
                return Err(match status.as_u16() {
                    401 | 403 => format!(
                        "{} refused an anonymous pull of {} (HTTP {status}); only public images are pulled",
                        self.reference.registry, self.reference.repository
                    ),
                    404 => format!(
                        "{} has no {} at {} (HTTP 404)",
                        self.reference.registry,
                        self.reference.repository,
                        url.rsplit('/').next().unwrap_or("")
                    ),
                    _ => format!("{} answered HTTP {status} for {url}", self.reference.registry),
                });
            }
            return Ok(resp);
        }
        Err(format!("{} refused the token it gave", self.reference.registry))
    }

    /// Asks a `Bearer` challenge's realm for a pull token, with no
    /// credentials. Only a realm with this pull's scheme is asked.
    async fn token_for(&self, challenge: &str) -> Result<String, String> {
        let Some(params) =
            challenge.trim().strip_prefix("Bearer ").or_else(|| challenge.trim().strip_prefix("bearer "))
        else {
            return Err(format!(
                "{} asked for {:?} credentials; only anonymous pulls with a Bearer token are made",
                self.reference.registry,
                challenge.split_whitespace().next().unwrap_or("no")
            ));
        };
        let params = challenge_params(params);
        let get = |k: &str| params.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.clone());
        let realm = get("realm").ok_or_else(|| format!("{}'s challenge names no realm", self.reference.registry))?;
        let mut url = reqwest::Url::parse(&realm).map_err(|e| format!("the token realm {realm:?}: {e}"))?;
        if url.scheme() != self.scheme {
            return Err(format!("the token realm {realm:?} isn't {}", self.scheme));
        }
        {
            let mut q = url.query_pairs_mut();
            if let Some(service) = get("service") {
                q.append_pair("service", &service);
            }
            q.append_pair("scope", &format!("repository:{}:pull", self.reference.repository));
        }
        let resp = self
            .client
            .get(url.clone())
            .send()
            .await
            .map_err(|e| format!("{}: {}", url.host_str().unwrap_or(""), plain(&e)))?;
        refused(&resp, url.as_str())?;
        if !resp.status().is_success() {
            return Err(format!("the token realm {realm:?} answered HTTP {}", resp.status()));
        }
        let body = capped(resp, oci::MAX_DOCUMENT_BYTES).await?;
        let v: serde_json::Value =
            serde_json::from_slice(&body).map_err(|e| format!("the token realm's answer is not JSON: {e}"))?;
        v.get("token")
            .or_else(|| v.get("access_token"))
            .and_then(|t| t.as_str())
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .ok_or_else(|| "the token realm's answer holds no token".to_string())
    }

    /// The index or manifest `digest` names, checked against it, and the
    /// `Content-Type` it came with.
    async fn document(&mut self, digest: &Digest) -> Result<(Vec<u8>, Option<String>), String> {
        let url = self.url("manifests", digest);
        let resp = self.get(&url, oci::ACCEPT).await?;
        let content_type =
            resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(str::to_string);
        let body = capped(resp, oci::MAX_DOCUMENT_BYTES).await?;
        let got = oci::sha256(&body);
        if &got != digest {
            return Err(format!("{} sent a manifest for {digest} whose SHA-256 is {got}", self.reference.registry));
        }
        Ok((body, content_type))
    }

    /// A layer's bytes into `to`, renamed there only once all `size` bytes
    /// came and their SHA-256 is `digest`.
    async fn blob(&mut self, digest: &Digest, size: u64, to: &Path) -> Result<(), String> {
        let url = self.url("blobs", digest);
        let mut resp = self.get(&url, "*/*").await?;
        if resp.content_length().is_some_and(|n| n != size) {
            return Err(format!(
                "{} sent {} bytes for a layer of {size}",
                self.reference.registry,
                resp.content_length().unwrap_or(0)
            ));
        }
        let part = to.with_extension(format!("part-{}", std::process::id()));
        let result = async {
            let mut out = tokio::fs::File::create(&part).await.map_err(|e| format!("{}: {e}", part.display()))?;
            let mut hasher = Sha256::new();
            let mut got: u64 = 0;
            while let Some(chunk) = resp.chunk().await.map_err(|e| format!("the layer broke off: {}", plain(&e)))? {
                got += chunk.len() as u64;
                if got > size {
                    return Err(format!("{} sent more than the layer's {size} bytes", self.reference.registry));
                }
                hasher.update(&chunk);
                out.write_all(&chunk).await.map_err(|e| format!("{}: {e}", part.display()))?;
            }
            out.flush().await.map_err(|e| e.to_string())?;
            if got != size {
                return Err(format!("{} sent {got} of the layer's {size} bytes", self.reference.registry));
            }
            let hash = ai_host::workspace::hex(&hasher.finalize());
            if hash != digest.hex() {
                return Err(format!("the layer that came has the SHA-256 {hash}, not its digest's"));
            }
            tokio::fs::rename(&part, to).await.map_err(|e| format!("{}: {e}", to.display()))
        }
        .await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&part).await;
        }
        result
    }
}

/// The pulls' proxy's refusal, which names its reason in a header: an
/// address that isn't public, for one.
fn refused(resp: &reqwest::Response, url: &str) -> Result<(), String> {
    match resp.headers().get("x-6529-egress-refused").and_then(|v| v.to_str().ok()) {
        Some(why) => Err(format!("the pulls' proxy refused {url}: {why}")),
        None => Ok(()),
    }
}

/// A body of at most `most` bytes.
async fn capped(mut resp: reqwest::Response, most: u64) -> Result<Vec<u8>, String> {
    if resp.content_length().is_some_and(|n| n > most) {
        return Err(format!("an answer of {} bytes; the most taken is {most}", resp.content_length().unwrap_or(0)));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("the answer broke off: {}", plain(&e)))? {
        if (body.len() + chunk.len()) as u64 > most {
            return Err(format!("an answer of more than {most} bytes"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// A request error with its cause, which reqwest keeps apart.
fn plain(e: &reqwest::Error) -> String {
    use std::error::Error as _;
    let mut s = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        s.push_str(": ");
        s.push_str(&c.to_string());
        cause = c.source();
    }
    s
}

/// The `key="value"` pairs of a challenge, values quoted or not.
fn challenge_params(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = s.trim();
    while !rest.is_empty() {
        let Some((key, after)) = rest.split_once('=') else { break };
        let key = key.trim().trim_start_matches(',').trim().to_string();
        let after = after.trim_start();
        let (value, next) = if let Some(q) = after.strip_prefix('"') {
            match q.find('"') {
                Some(end) => (q[..end].to_string(), &q[end + 1..]),
                None => (q.to_string(), ""),
            }
        } else {
            match after.find(',') {
                Some(end) => (after[..end].trim().to_string(), &after[end..]),
                None => (after.trim().to_string(), ""),
            }
        };
        out.push((key, value));
        rest = next.trim_start().trim_start_matches(',').trim_start();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenges_give_their_realm_service_and_scope() {
        let p = challenge_params(
            r#"realm="https://auth.docker.io/token",service="registry.docker.io",scope="repository:library/alpine:pull""#,
        );
        assert_eq!(
            p,
            vec![
                ("realm".into(), "https://auth.docker.io/token".into()),
                ("service".into(), "registry.docker.io".into()),
                ("scope".into(), "repository:library/alpine:pull".into()),
            ]
        );
        let p = challenge_params(r#"realm=https://ghcr.io/token, service=ghcr.io"#);
        assert_eq!(p, vec![("realm".into(), "https://ghcr.io/token".into()), ("service".into(), "ghcr.io".into())]);
        assert!(challenge_params("").is_empty());
    }
}
