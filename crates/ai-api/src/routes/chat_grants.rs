//! Local agents can repeat the exact text request the owner approved.

use super::*;
use serde::Serialize;
use sha2::{Digest, Sha256};

const LIMIT: usize = 1 << 20;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Grant {
    request: Chat,
    uses: u16,
    expires_at: i64,
}

// Serialize this closed set of fields in declaration order both times.
// The engine gets exactly the bytes whose digest the store checks.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Chat {
    model: String,
    messages: Vec<Message>,
    max_tokens: u16,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Message {
    role: String,
    content: String,
}

impl Chat {
    fn encode(&self, family: &[u8]) -> Result<(Bytes, [u8; 32]), Response<Body>> {
        if self.max_tokens == 0
            || self.messages.is_empty()
            || self.messages.iter().any(|m| !matches!(m.role.as_str(), "user" | "system" | "assistant"))
        {
            return Err(bad_request("give text messages and a positive max_tokens"));
        }
        let body = serde_json::to_vec(self).map_err(|_| bad_request("cannot encode the chat request"))?;
        // Bind the engine family even if another engine serves the same model ID.
        let hash =
            Sha256::new().chain_update(b"6529-ai/local-chat/v2\0").chain_update(family).chain_update(&body).finalize();
        Ok((body.into(), hash.into()))
    }
}

struct LocalChat {
    handle: EngineHandle,
    status: EngineStatus,
    family: &'static [u8],
}

// Operators can attach a server by hand. Check the address and engine key
// at issue and at use. Send to the very same snapshot that passed the check.
fn engine(ctx: &Ctx, model: &str) -> Option<LocalChat> {
    use ai_types::Engine;
    let handle = ctx.state.engines.find(model).filter(|h| h.modality == Modality::Chat)?;
    let family: &[u8] = match handle.engine {
        Engine::LlamaCpp => b"llama.cpp\0",
        Engine::Mlx => b"mlx\0",
        Engine::Vllm => b"vllm\0",
        _ => return None,
    };
    let status = handle.status();
    if status.auth.as_ref()?.expose().trim().is_empty()
        || status.base_url.as_ref().is_some_and(|base| !is_loopback(&format!("{base}/v1/chat/completions")))
    {
        return None;
    }
    Some(LocalChat { handle, status, family })
}

pub(super) fn list(ctx: &Ctx) -> Reply {
    let grants = ctx.state.store.chat_grants().map_err(store_error)?;
    Ok(json(StatusCode::OK, &List::new(grants)))
}

fn show_once(status: StatusCode, id: i64, key: String) -> Reply {
    let mut r = json(status, &json!({"id": id, "key": key}));
    r.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(r)
}

pub(super) async fn create(req: Request<Incoming>, ctx: &Ctx) -> Reply {
    let body = read_body(req, LIMIT).await?;
    let g: Grant = serde_json::from_slice(&body).map_err(|_| bad_request("give a chat request, uses and expiresAt"))?;
    let local =
        engine(ctx, &g.request.model).ok_or_else(|| bad_request("choose a local chat engine with an API key"))?;
    let (_, hash) = g.request.encode(local.family)?;
    let (id, key) =
        ctx.state.store.create_chat_grant(&g.request.model, &hash, g.uses, g.expires_at).map_err(store_error)?;
    show_once(StatusCode::CREATED, id, key)
}

pub(super) fn change(ctx: &Ctx, method: &Method, path: &str) -> Reply {
    let (id, rotate) = match (method, path.strip_suffix("/rotate")) {
        (&Method::POST, Some(id)) => (id, true),
        (&Method::DELETE, None) => (path, false),
        _ => return Err(not_found()),
    };
    let id: i64 = id.parse().map_err(|_| bad_request("a grant id is a number"))?;
    if rotate {
        let key = ctx.state.store.rotate_chat_grant(id).map_err(store_error)?;
        show_once(StatusCode::OK, id, key)
    } else {
        ctx.state.store.revoke_chat_grant(id).map_err(store_error)?;
        Ok(json(StatusCode::OK, &json!({"id": id})))
    }
}

pub(super) async fn run(req: Request<Incoming>, ctx: &Ctx, tag: &crate::metrics::Tag, key: Secret) -> Reply {
    let body = read_body(req, LIMIT).await?;
    let chat: Chat = serde_json::from_slice(&body).map_err(|_| bad_request("give model, messages and max_tokens"))?;
    let denied = || error(StatusCode::UNAUTHORIZED, "invalid_api_key", "no live grant for this request");
    let LocalChat { handle, status, family } = engine(ctx, &chat.model).ok_or_else(denied)?;
    let (body, hash) = chat.encode(family)?;
    let base =
        status.base_url.as_deref().filter(|_| status.state.accepts_requests()).ok_or_else(|| {
            error(StatusCode::SERVICE_UNAVAILABLE, "no_provider", "the local chat model is unavailable")
        })?;
    // Loading costs no use. Commit before dispatch because a lost reply
    // cannot tell us whether the engine ran the request.
    if !ctx.state.store.take_chat_use(key.expose(), &hash).map_err(store_error)? {
        return Err(denied());
    }
    tag.model(&chat.model);
    let url = format!("{base}/v1/chat/completions");
    let reply = send(ctx, &handle, &url, status.auth.as_ref(), "application/json", body).await;
    Ok(stream_back(unless_gpu_fault(&handle, status.gpu_faults, reply, false).await?))
}

fn is_loopback(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else { return false };
    url.scheme() == "http"
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/v1/chat/completions"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.host_str().is_some_and(|host| {
            host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
        })
}

#[cfg(test)]
mod tests {
    use super::is_loopback;

    #[test]
    fn only_a_loopback_chat_endpoint_can_receive_the_job() {
        for addr in ["127.0.0.1:9999", "[::1]:9999"] {
            assert!(is_loopback(&format!("http://{addr}/v1/chat/completions")));
        }
        for addr in ["192.0.2.5:9999", "localhost", "127.0.0.1@remote.example", "127.0.0.1:9999/other"] {
            assert!(!is_loopback(&format!("http://{addr}/v1/chat/completions")));
        }
    }
}
