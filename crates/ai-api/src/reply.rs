//! Response bodies and OpenAI-shaped errors.

use ai_types::ApiError;
use bytes::Bytes;
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full};
use hyper::header::{HeaderValue, CONTENT_TYPE};
use hyper::{Response, StatusCode};
use serde::Serialize;

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;
/// Every response body: a buffered one, or an engine's reply as it streams.
pub type Body = UnsyncBoxBody<Bytes, BoxError>;
/// A handler's result. Both sides are responses; the error side is just the
/// early return.
pub type Reply = Result<Response<Body>, Response<Body>>;

pub fn full(bytes: impl Into<Bytes>) -> Body {
    Full::new(bytes.into()).map_err(|never| match never {}).boxed_unsync()
}

pub fn with_type(status: StatusCode, content_type: &str, bytes: impl Into<Bytes>) -> Response<Body> {
    let mut r = Response::new(full(bytes));
    *r.status_mut() = status;
    if let Ok(v) = HeaderValue::from_str(content_type) {
        r.headers_mut().insert(CONTENT_TYPE, v);
    }
    r
}

pub fn json<T: Serialize + ?Sized>(status: StatusCode, value: &T) -> Response<Body> {
    match serde_json::to_vec(value) {
        Ok(v) => with_type(status, "application/json", v),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", format!("cannot encode the reply: {e}")),
    }
}

/// An error in OpenAI's shape, `{"error": {"message", "type", "code"}}`.
/// The response also carries the code for `GET /metrics`, which counts
/// errors by it.
pub fn error(status: StatusCode, code: &str, message: impl Into<String>) -> Response<Body> {
    let mut r = json(status, &api_error(status, code, message));
    r.extensions_mut().insert(crate::metrics::ErrorCode(code.to_string()));
    r
}

/// The error [`error`] answers with, as bytes of JSON: for a provider on
/// the network, whose requester passes it on.
pub fn error_bytes(status: StatusCode, code: &str, message: impl Into<String>) -> Vec<u8> {
    serde_json::to_vec(&api_error(status, code, message)).unwrap_or_default()
}

fn api_error(status: StatusCode, code: &str, message: impl Into<String>) -> ApiError {
    let kind = match status.as_u16() {
        403 => "permission_error",
        429 => "rate_limit_error",
        s if s >= 500 => "server_error",
        _ => "invalid_request_error",
    };
    ApiError::new(code, kind, message)
}

pub fn bad_request(message: impl Into<String>) -> Response<Body> {
    error(StatusCode::BAD_REQUEST, "invalid_request", message)
}

pub fn not_found() -> Response<Body> {
    error(StatusCode::NOT_FOUND, "not_found", "no such path")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn errors_have_the_openai_shape() {
        let r = error(StatusCode::NOT_FOUND, "model_not_found", "no model named x");
        assert_eq!(r.status(), 404);
        assert_eq!(r.headers()[CONTENT_TYPE], "application/json");
        let body = r.into_body().collect().await.unwrap().to_bytes();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["error"]["code"], "model_not_found");
        assert_eq!(v["error"]["type"], "invalid_request_error");
        assert_eq!(v["error"]["message"], "no model named x");
    }

    #[tokio::test]
    async fn error_types_follow_the_status() {
        for (status, want) in [(401, "invalid_request_error"), (403, "permission_error"), (503, "server_error")] {
            let r = error(StatusCode::from_u16(status).unwrap(), "c", "m");
            let body = r.into_body().collect().await.unwrap().to_bytes();
            let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(v["error"]["type"], want, "{status}");
        }
    }
}
