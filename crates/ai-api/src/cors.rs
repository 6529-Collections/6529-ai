//! Cross-origin requests to the model API (`/v1`), for a web page on an
//! origin that an app key or API key lists.
//!
//! Before a page on another origin sends a key, its browser asks first,
//! with an `OPTIONS` request that carries no key. So the answer to that
//! check can't depend on which key follows: it is yes when some live key
//! lists the origin, for `GET` and `POST` with the `Authorization` and
//! `Content-Type` headers only. The request itself still needs a key that
//! lists the origin (`auth::origin_ok`), and its reply then names the
//! origin so the page can read it.
//!
//! The management API under `/ai/` never answers a cross-origin check.
//! No reply allows credentials, so a browser never sends the page's sign-in
//! cookie on a cross-origin request and lets the page read the answer.

use hyper::header::{
    HeaderMap, HeaderValue, ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    ACCESS_CONTROL_MAX_AGE, ACCESS_CONTROL_REQUEST_HEADERS, ACCESS_CONTROL_REQUEST_METHOD, ORIGIN, VARY,
};
use hyper::{Response, StatusCode};

use crate::reply::{error, full, Body};
use crate::ApiState;

const METHODS: [&str; 2] = ["GET", "POST"];
const HEADERS: [&str; 2] = ["authorization", "content-type"];
/// How long a browser may reuse a yes, in seconds.
const MAX_AGE: &str = "600";

/// Whether the path is the model API, the only part open to other origins.
pub(crate) fn is_model_api(path: &str) -> bool {
    path == "/v1" || path.starts_with("/v1/")
}

/// The request's Origin, when some live key lists it.
pub(crate) fn listed_origin(headers: &HeaderMap, state: &ApiState) -> Option<HeaderValue> {
    let value = headers.get(ORIGIN)?;
    let origin = value.to_str().ok()?;
    let now = ai_store::now_unix();
    let keys = state.store.list_keys().ok()?;
    keys.iter().any(|k| k.is_live(now) && k.allows_origin(origin)).then(|| value.clone())
}

/// The answer to a browser's cross-origin check (an `OPTIONS` request).
pub(crate) fn preflight(headers: &HeaderMap, path: &str, state: &ApiState) -> Response<Body> {
    let refuse = |why: &str| error(StatusCode::FORBIDDEN, "scope_denied", why.to_string());
    if !is_model_api(path) {
        return refuse("only the model API under /v1 answers other origins");
    }
    let Some(origin) = listed_origin(headers, state) else {
        return refuse("no live key lists this origin; list it on the key in Keys");
    };
    let method = headers.get(ACCESS_CONTROL_REQUEST_METHOD).and_then(|v| v.to_str().ok()).unwrap_or("");
    if !METHODS.contains(&method) {
        return refuse("other origins may use GET and POST only");
    }
    let asked = headers.get(ACCESS_CONTROL_REQUEST_HEADERS).and_then(|v| v.to_str().ok()).unwrap_or("");
    let unknown = asked
        .split(',')
        .map(|h| h.trim().to_ascii_lowercase())
        .find(|h| !h.is_empty() && !HEADERS.contains(&h.as_str()));
    if let Some(h) = unknown {
        return refuse(&format!("other origins may send Authorization and Content-Type only, not {h}"));
    }
    let mut r = Response::new(full(""));
    *r.status_mut() = StatusCode::NO_CONTENT;
    let h = r.headers_mut();
    h.insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    h.insert(ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST"));
    h.insert(ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("authorization, content-type"));
    h.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static(MAX_AGE));
    h.insert(VARY, HeaderValue::from_static("origin"));
    r
}

/// Names a listed origin on a model API reply, so the page that sent the
/// request can read it. Errors included: the page then sees why.
pub(crate) fn allow(response: &mut Response<Body>, origin: HeaderValue) {
    let h = response.headers_mut();
    h.insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    h.append(VARY, HeaderValue::from_static("origin"));
}
