//! HTTPS for the release check and its downloads, through Tor or direct
//! (`docs/updates.md`, sections 4.1 and 7.1).
//!
//! One request per connection: HTTP/1.1 over TLS, over either a Tor stream
//! from the service's own Arti client for updates, or a TCP connection.
//! Through Tor the exit relay resolves the name and connects, so 6529.io
//! never sees this computer's address; with no Tor connection the request
//! fails, and nothing goes direct. The server's certificate is checked by
//! the operating system (`ai_models::tls`). The User-Agent is a common
//! browser's, so the request says nothing of 6529 AI's version.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::body::Incoming;
use hyper::header::{HeaderValue, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, HOST, LOCATION, RANGE, USER_AGENT};
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};

/// The User-Agent every request sends: Tor Browser's, a Firefox ESR on
/// Windows, which many computers send.
pub const USER_AGENT_VALUE: &str = "Mozilla/5.0 (Windows NT 10.0; rv:128.0) Gecko/20100101 Firefox/128.0";

/// How long a connection, with TLS and the answer's head, may take.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);

/// How the requests leave this computer.
#[derive(Clone)]
pub enum Route {
    /// Through the service's Arti client for updates.
    Tor(ai_net::tor::Tor),
    /// From this computer's address.
    Direct,
    /// Plain http to 127.0.0.1, for the tests' stand-in server only.
    #[cfg(test)]
    LocalPlain,
}

impl Route {
    /// `tor` or `direct`, as the status says.
    pub fn name(&self) -> &'static str {
        match self {
            Route::Tor(_) => "tor",
            Route::Direct => "direct",
            #[cfg(test)]
            Route::LocalPlain => "direct",
        }
    }
}

/// An answer's head, with its body still to read.
pub struct Answer {
    pub status: u16,
    /// `X-Release-List-Pair`, the site's mark of one publish.
    pub pair: Option<String>,
    /// `Content-Range: bytes START-...`: the start.
    pub range_start: Option<u64>,
    /// `Content-Length`.
    pub length: Option<u64>,
    /// `Location`, for a redirect.
    pub location: Option<String>,
    pub body: Incoming,
}

/// Makes the requests.
#[derive(Clone)]
pub struct Client {
    route: Route,
    tls: tokio_rustls::TlsConnector,
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// The host, port and path of an `https://` URL (or `http://` to 127.0.0.1
/// in the tests).
fn split(url: &str, route: &Route) -> Result<(String, u16, String, bool), String> {
    let (rest, tls, default_port) = if let Some(r) = url.strip_prefix("https://") {
        (r, true, 443)
    } else {
        #[cfg(test)]
        if let (Some(r), Route::LocalPlain) = (url.strip_prefix("http://127.0.0.1"), route) {
            let r = format!("127.0.0.1{r}");
            let (authority, path) = r.split_at(r.find('/').unwrap_or(r.len()));
            let port = authority.rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(80);
            return Ok(("127.0.0.1".into(), port, if path.is_empty() { "/".into() } else { path.into() }, false));
        }
        let _ = route;
        return Err(format!("{url} is not an https:// address"));
    };
    let (authority, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    if authority.is_empty() || authority.contains('@') {
        return Err(format!("{url} names no host"));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.contains(']') || h.ends_with(']') => {
            (h.to_string(), p.parse::<u16>().map_err(|_| format!("{url}: the port {p} is not a number"))?)
        }
        _ => (authority.to_string(), default_port),
    };
    let path = if path.is_empty() {
        "/".to_string()
    } else if path.starts_with('?') {
        format!("/{path}")
    } else {
        path.to_string()
    };
    Ok((host, port, path, tls))
}

impl Client {
    /// A client over `route`.
    ///
    /// # Errors
    ///
    /// The system's certificate check can't start.
    pub fn new(route: Route) -> Result<Client, String> {
        let config = ai_models::tls::client_config()?;
        Ok(Client { route, tls: tokio_rustls::TlsConnector::from(Arc::new(config)) })
    }

    /// The route.
    pub fn route(&self) -> &Route {
        &self.route
    }

    async fn stream(&self, host: &str, port: u16, fresh: bool) -> Result<Box<dyn Io>, String> {
        match &self.route {
            Route::Tor(tor) => {
                let s = tor.connect(host, port, fresh).await.map_err(|e| format!("Tor couldn't reach {host}: {e}"))?;
                Ok(Box::new(s))
            }
            Route::Direct => {
                let s = tokio::net::TcpStream::connect((host, port))
                    .await
                    .map_err(|e| format!("couldn't connect to {host}: {e}"))?;
                Ok(Box::new(s))
            }
            #[cfg(test)]
            Route::LocalPlain => {
                let s = tokio::net::TcpStream::connect((host, port))
                    .await
                    .map_err(|e| format!("couldn't connect to {host}: {e}"))?;
                Ok(Box::new(s))
            }
        }
    }

    /// GET `url`, from byte `from` (`Range: bytes=from-` when above 0).
    /// `fresh` asks past every cache (`Cache-Control: no-cache`) and, over
    /// Tor, takes a circuit of its own. Redirects are not followed here.
    ///
    /// # Errors
    ///
    /// No connection, TLS refused, no answer within [`CONNECT_TIMEOUT`].
    pub async fn get(&self, url: &str, from: u64, fresh: bool) -> Result<Answer, String> {
        tokio::time::timeout(CONNECT_TIMEOUT, self.get_inner(url, from, fresh))
            .await
            .map_err(|_| format!("no answer within {} seconds", CONNECT_TIMEOUT.as_secs()))?
    }

    async fn get_inner(&self, url: &str, from: u64, fresh: bool) -> Result<Answer, String> {
        let (host, port, path, tls) = split(url, &self.route)?;
        let stream = self.stream(&host, port, fresh).await?;
        let io: Box<dyn Io> = if tls {
            let name = rustls::pki_types::ServerName::try_from(host.clone())
                .map_err(|_| format!("{host} is not a host name"))?;
            Box::new(self.tls.connect(name, stream).await.map_err(|e| format!("TLS with {host} failed: {e}"))?)
        } else {
            stream
        };
        let (mut sender, conn) = hyper::client::conn::http1::handshake::<_, Empty<Bytes>>(TokioIo::new(io))
            .await
            .map_err(|e| format!("HTTP with {host} failed: {e}"))?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let host_header =
            if (tls && port == 443) || (!tls && port == 80) { host.clone() } else { format!("{host}:{port}") };
        let mut req = Request::get(path).header(HOST, host_header).header(USER_AGENT, USER_AGENT_VALUE);
        if from > 0 {
            req = req.header(RANGE, format!("bytes={from}-"));
        }
        if fresh {
            req = req.header(CACHE_CONTROL, "no-cache");
        }
        let req = req.body(Empty::new()).map_err(|e| e.to_string())?;
        let resp: Response<Incoming> =
            sender.send_request(req).await.map_err(|e| format!("{host} didn't answer: {e}"))?;
        let header =
            |name: &str| resp.headers().get(name).and_then(|v: &HeaderValue| v.to_str().ok()).map(str::to_string);
        let range_start = header(CONTENT_RANGE.as_str()).and_then(|v| {
            v.strip_prefix("bytes ").and_then(|r| r.split('-').next()).and_then(|s| s.trim().parse().ok())
        });
        let length = header(CONTENT_LENGTH.as_str()).and_then(|v| v.parse().ok());
        Ok(Answer {
            status: resp.status().as_u16(),
            pair: header("x-release-list-pair"),
            range_start,
            length,
            location: header(LOCATION.as_str()),
            body: resp.into_body(),
        })
    }

    /// GET a small file whole: at most `max` bytes, refused when larger.
    ///
    /// # Errors
    ///
    /// The request's, an answer other than 200, or a body over `max`.
    pub async fn get_small(&self, url: &str, max: usize, fresh: bool) -> Result<(Vec<u8>, Option<String>), String> {
        let mut a = self.get(url, 0, fresh).await?;
        let what = url.rsplit('/').next().unwrap_or(url).split('?').next().unwrap_or(url).to_string();
        if a.status != 200 {
            return Err(format!("{what}: HTTP {}", a.status));
        }
        if a.length.is_some_and(|n| n > max as u64) {
            return Err(format!("{what} is larger than {max} bytes"));
        }
        let mut out = Vec::new();
        let read = async {
            while let Some(frame) = a.body.frame().await {
                let frame = frame.map_err(|e| format!("{what} broke off: {e}"))?;
                if let Ok(data) = frame.into_data() {
                    if out.len() + data.len() > max {
                        return Err(format!("{what} is larger than {max} bytes"));
                    }
                    out.extend_from_slice(&data);
                }
            }
            Ok(())
        };
        tokio::time::timeout(CONNECT_TIMEOUT, read).await.map_err(|_| format!("{what}: no answer in time"))??;
        Ok((out, a.pair))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn urls_split_into_host_port_and_path() {
        let r = Route::Direct;
        assert_eq!(
            split("https://6529.io/ai/releases.json", &r).unwrap(),
            ("6529.io".into(), 443, "/ai/releases.json".into(), true)
        );
        assert_eq!(split("https://h:8443", &r).unwrap(), ("h".into(), 8443, "/".into(), true));
        assert_eq!(split("https://h?x=1", &r).unwrap(), ("h".into(), 443, "/?x=1".into(), true));
        assert!(split("http://6529.io/ai/releases.json", &r).is_err());
        assert!(split("http://127.0.0.1:9/x", &r).is_err(), "plain http only for the tests' stand-in");
        assert!(split("https://u@h/x", &r).is_err());
        assert_eq!(
            split("http://127.0.0.1:9/x", &Route::LocalPlain).unwrap(),
            ("127.0.0.1".into(), 9, "/x".into(), false)
        );
    }
}
