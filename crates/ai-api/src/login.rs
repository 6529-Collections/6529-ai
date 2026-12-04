//! The page's sign-in: `GET /login?token=...`, the session routes, the
//! session's header and the CSRF check, and the link file `run/login-url`.
//!
//! | Route | Answer |
//! | --- | --- |
//! | `GET /login?token=...` | A one-time link: back to `/#signin=<token>`, where the page uses it |
//! | `POST /ai/v1/session/login` | `{token}` from the page's own `Origin`: a session, `{session, csrf}` |
//! | `GET /ai/v1/session` | What this browser may do: `{authenticated, csrf}`; open to any caller |
//! | `POST /ai/v1/session/logout` | Ends the session |
//! | `POST /ai/v1/session/login-url` | The owner token, or a session with its CSRF token and `Origin`: a fresh one-time link, `{url}` |
//!
//! The page keeps its session in the browser's storage for its own origin,
//! which a page on another port can't read, and sends it in
//! `Authorization: Session <id>`. No cookie signs a browser in: a browser
//! sends a host's cookies to every port of it.
//!
//! The local surface only: the gateway has no `/login` and no `/ai/`.
//!
//! Copied from the 6529 validator (Apache-2.0) and changed for 6529 AI.
//! `crates/ai-keys/copied.tsv` names the source file and commit, and what
//! changed.

use std::path::{Path, PathBuf};
use std::time::Instant;

use hyper::header::{HeaderMap, HeaderValue, AUTHORIZATION, CACHE_CONTROL, LOCATION, ORIGIN, SET_COOKIE};
use hyper::{Request, Response, StatusCode};
use serde::Deserialize;

use crate::replies::{LoginUrlReply, SessionReply, SignInReply};
use crate::reply::{error, full, json, Body};
use crate::session::Redeem;
use crate::ApiState;

/// The cookie earlier releases signed the page in with, by port. Nothing
/// reads it now; the service tells the browser to drop it.
pub fn cookie_name(port: u16) -> String {
    format!("ai6529_session_{port}")
}

/// Tells the browser to drop the cookie earlier releases set: with the
/// page itself, the sign-in and the sign-out.
pub(crate) fn drop_old_cookie(r: &mut Response<Body>, port: u16) {
    let gone = format!("{}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0", cookie_name(port));
    if let Ok(v) = HeaderValue::from_str(&gone) {
        r.headers_mut().insert(SET_COOKIE, v);
    }
}

/// The origin the page is served from, as a browser names it: the address
/// it connected to.
fn origin_of(host: &str) -> String {
    format!("http://{host}")
}

/// The session in `Authorization: Session <id>`, if the request has one.
pub fn session_header(headers: &HeaderMap) -> Option<&str> {
    let v = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, id) = v.split_once(' ')?;
    scheme.eq_ignore_ascii_case("session").then(|| id.trim()).filter(|id| !id.is_empty())
}

/// A session a request carries: its id and its CSRF token.
#[derive(Clone, Debug)]
pub struct SessionRef {
    pub id: String,
    pub csrf: String,
}

/// The live session the request's `Authorization: Session` names, if any.
pub fn session_of(headers: &HeaderMap, state: &ApiState) -> Option<SessionRef> {
    let id = session_header(headers)?;
    state.sessions.session(id, Instant::now()).map(|live| SessionRef { id: id.to_string(), csrf: live.csrf })
}

/// The one-time login link for a service on `port`.
pub fn login_url(port: u16, token: &str) -> String {
    format!("http://127.0.0.1:{port}/login?token={token}")
}

/// A fresh one-time login link (each works once, for 24 hours).
pub fn new_login_url(state: &ApiState, port: u16) -> String {
    login_url(port, &state.sessions.mint_login(Instant::now()))
}

/// Writes a login link where only this machine's owner reads it,
/// `run/login-url` (0600 on Unix), so the link never goes to a log that
/// other users or log shippers read. Returns the file's path, to log
/// instead of the link.
///
/// # Errors
///
/// The data folder is not writable.
pub fn write_login_file(data_dir: &Path, url: &str) -> std::io::Result<PathBuf> {
    let path = data_dir.join("run").join("login-url");
    ai_keys::files::write_private(&path, format!("{url}\n").as_bytes())?;
    Ok(path)
}

fn see_other(location: &str) -> Response<Body> {
    let mut r = Response::new(full(""));
    *r.status_mut() = StatusCode::SEE_OTHER;
    if let Ok(v) = HeaderValue::from_str(location) {
        r.headers_mut().insert(LOCATION, v);
    }
    r
}

/// Whether a login token has the form [`crate::session::random_token`]
/// gives it, so it can go into a URL as it is.
fn token_shaped(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `GET /login?token=...`: back to the page, with the token after `#`,
/// which the browser never sends to a server. The page sends it to
/// `POST /ai/v1/session/login` and keeps the session it gets. The token
/// isn't used here, so the page that holds the session is the one that
/// uses it.
pub(crate) fn login<B>(req: &Request<B>, state: &ApiState, port: u16) -> Response<Body> {
    // A link followed from another site is never tried: the owner opens it
    // from the terminal or the address bar (`none`), never from a page.
    // Browsers send Sec-Fetch-Site on every navigation; a client that sends
    // none (curl) is not a web page.
    let cross = req
        .headers()
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("cross-site"));
    if cross {
        return see_other("/?login=elsewhere");
    }
    let token = req.uri().query().unwrap_or("").split('&').find_map(|kv| kv.strip_prefix("token=")).unwrap_or_default();
    let mut r = if token_shaped(token) && state.sessions.login_usable(token, Instant::now()) {
        see_other(&format!("/#signin={token}"))
    } else {
        see_other("/?login=refused")
    };
    drop_old_cookie(&mut r, port);
    no_store(r)
}

/// An answer no cache keeps.
fn no_store(mut r: Response<Body>) -> Response<Body> {
    r.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// `POST /ai/v1/session/login`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SignInBody {
    pub token: String,
}

/// `POST /ai/v1/session/login`: uses a link's token, from the page's own
/// origin, and answers with the session it opens. A token works once.
#[allow(clippy::result_large_err)]
pub(crate) fn sign_in(
    headers: &HeaderMap,
    body: &[u8],
    state: &ApiState,
    port: u16,
) -> Result<Response<Body>, Response<Body>> {
    let host = headers.get(hyper::header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    if headers.get(ORIGIN).and_then(|o| o.to_str().ok()) != Some(origin_of(host).as_str()) {
        return Err(error(StatusCode::FORBIDDEN, "csrf", "the request must come from this page"));
    }
    let body: SignInBody = serde_json::from_slice(body).map_err(|e| {
        error(StatusCode::BAD_REQUEST, "invalid_request", format!("the body must be {{\"token\": \"...\"}}: {e}"))
    })?;
    let Redeem::Session(id) = state.sessions.redeem(&body.token, Instant::now()) else {
        return Err(error(
            StatusCode::FORBIDDEN,
            "login_refused",
            "that sign-in link was used already, or is more than 24 hours old; run 6529-ai-cli open for a new one",
        ));
    };
    let Some(live) = state.sessions.session(&id, Instant::now()) else {
        return Err(error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", "the new session ended at once"));
    };
    let mut r = json(StatusCode::OK, &SignInReply { session: id, csrf: live.csrf });
    drop_old_cookie(&mut r, port);
    Ok(no_store(r))
}

/// The 401's words: where the link that signs a browser in comes from.
pub const SIGN_IN_FIRST: &str =
    "sign in first: run 6529-ai-cli open, or open the link in run/login-url in the service's data folder";

/// Checks a request that changes something: the owner token, or a session
/// with its CSRF token in `X-CSRF-Token` and the page's own `Origin`.
#[allow(clippy::result_large_err)]
pub(crate) fn admin_check(
    headers: &HeaderMap,
    session: Option<&SessionRef>,
    bearer_owner: bool,
) -> Result<(), Response<Body>> {
    if bearer_owner {
        return Ok(());
    }
    let Some(s) = session else {
        return Err(error(StatusCode::UNAUTHORIZED, "invalid_api_key", SIGN_IN_FIRST));
    };
    let given = headers.get("x-csrf-token").and_then(|v| v.to_str().ok()).unwrap_or("");
    if !crate::session::same(given, &s.csrf) {
        return Err(error(StatusCode::FORBIDDEN, "csrf", "This page's session ended. Reload the page."));
    }
    let host = headers.get(hyper::header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    if headers.get(ORIGIN).and_then(|o| o.to_str().ok()) != Some(origin_of(host).as_str()) {
        return Err(error(StatusCode::FORBIDDEN, "csrf", "the request must come from this page"));
    }
    Ok(())
}

/// `GET /ai/v1/session`.
pub(crate) fn session_info(session: Option<&SessionRef>, bearer_owner: bool, network: bool) -> Response<Body> {
    json(
        StatusCode::OK,
        &SessionReply {
            authenticated: session.is_some() || bearer_owner,
            csrf: session.map(|s| s.csrf.clone()),
            network,
        },
    )
}

/// `POST /ai/v1/session/logout`.
pub(crate) fn logout(state: &ApiState, session: Option<&SessionRef>, port: u16) -> Response<Body> {
    if let Some(s) = session {
        state.sessions.logout(&s.id);
    }
    let mut r = json(StatusCode::OK, &serde_json::json!({ "ok": true }));
    drop_old_cookie(&mut r, port);
    r
}

/// `POST /ai/v1/session/login-url`: a fresh link for another browser on
/// this computer. A link gives no more than the session or token that
/// asks for it.
pub(crate) fn login_url_reply(state: &ApiState, port: u16) -> Response<Body> {
    json(StatusCode::OK, &LoginUrlReply { url: new_login_url(state, port) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn the_session_comes_from_its_header_alone() {
        assert_eq!(session_header(&headers(&[("authorization", "Session abc")])), Some("abc"));
        assert_eq!(session_header(&headers(&[("authorization", "session  abc ")])), Some("abc"));
        let refused: [&[(&'static str, &str)]; 4] = [
            &[("authorization", "Bearer abc")],
            &[("authorization", "Session ")],
            &[],
            &[("cookie", "ai6529_session_4000=abc")],
        ];
        for no in refused {
            assert_eq!(session_header(&headers(no)), None, "{no:?}");
        }
        assert_eq!(cookie_name(4000), "ai6529_session_4000");
    }

    #[test]
    fn only_a_token_of_the_minted_form_goes_into_the_redirect() {
        assert!(token_shaped(&"a1".repeat(32)));
        for bad in ["", "ab", &"g".repeat(64), &format!("{}#x", "a".repeat(63)), &"a".repeat(65)] {
            assert!(!token_shaped(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_change_needs_the_csrf_token_and_the_pages_origin() {
        let s = SessionRef { id: "i".into(), csrf: "c".repeat(64) };
        let host = ("host", "127.0.0.1:4000");
        let ok = headers(&[host, ("x-csrf-token", &"c".repeat(64)), ("origin", "http://127.0.0.1:4000")]);
        assert!(admin_check(&ok, Some(&s), false).is_ok());
        let no_token = headers(&[host, ("origin", "http://127.0.0.1:4000")]);
        assert_eq!(admin_check(&no_token, Some(&s), false).unwrap_err().status(), 403);
        let wrong = headers(&[host, ("x-csrf-token", &"d".repeat(64)), ("origin", "http://127.0.0.1:4000")]);
        assert_eq!(admin_check(&wrong, Some(&s), false).unwrap_err().status(), 403);
        let elsewhere = headers(&[host, ("x-csrf-token", &"c".repeat(64)), ("origin", "https://evil.example")]);
        assert_eq!(admin_check(&elsewhere, Some(&s), false).unwrap_err().status(), 403);
        let no_origin = headers(&[host, ("x-csrf-token", &"c".repeat(64))]);
        assert_eq!(admin_check(&no_origin, Some(&s), false).unwrap_err().status(), 403);
        assert_eq!(admin_check(&ok, None, false).unwrap_err().status(), 401);
        assert!(admin_check(&headers(&[]), None, true).is_ok(), "the owner token needs neither");
    }

    #[test]
    fn the_login_file_is_the_users_alone() {
        let dir = std::env::temp_dir().join(format!("ai-api-login-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let f = write_login_file(&dir, "http://127.0.0.1:27183/login?token=ab").unwrap();
        assert_eq!(f, dir.join("run").join("login-url"));
        assert_eq!(std::fs::read_to_string(&f).unwrap().trim(), "http://127.0.0.1:27183/login?token=ab");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_loopback_url() {
        assert_eq!(login_url(27183, "ab"), "http://127.0.0.1:27183/login?token=ab");
    }
}
