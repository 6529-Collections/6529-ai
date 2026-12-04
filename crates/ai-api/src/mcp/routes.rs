//! `/ai/v1/mcp`: the person's side of MCP, for the page. Like every path
//! under `/ai/`, it answers the owner token and the page's session only.

use std::time::Duration;

use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use serde::{Deserialize, Serialize};

use super::approvals::{Answer, ApprovalView};
use super::serve::{catalogue, ASKING};
use super::servers::{AddServerBody, CallServerBody, ChangeServerBody, Failure};
use crate::reply::{bad_request, error, json, not_found, Body, Reply};
use crate::routes::{read_body, Ctx};

/// One tool the server offers, as the page shows it.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct McpToolView {
    pub name: String,
    pub title: String,
    /// Whether a call waits for the person's yes.
    pub asks: bool,
    /// Whether MCP clients get it now.
    pub ready: bool,
    pub why: Option<String>,
}

/// An app key with the `mcp` scope.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct McpKeyView {
    pub id: i64,
    pub name: String,
    pub expires_at: i64,
    pub live: bool,
    /// The tools its calls run without asking.
    pub always: Vec<String>,
}

/// `GET /ai/v1/mcp`.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct McpReply {
    /// Whether `/mcp` answers.
    pub on: bool,
    /// The endpoint, on this listener.
    pub path: String,
    /// The picked folders shared with MCP clients, by ID.
    pub folders: Vec<String>,
    /// Whether `ask_model` is offered.
    pub models: bool,
    pub tools: Vec<McpToolView>,
    pub keys: Vec<McpKeyView>,
    /// The calls waiting for the person.
    pub approvals: Vec<ApprovalView>,
    /// Counts each change to the waiting calls.
    pub version: u64,
}

/// `POST /ai/v1/mcp/settings`: each field left out stays as it is.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpSettingsBody {
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub on: Option<bool>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub folders: Option<Vec<String>>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub models: Option<bool>,
}

/// `POST /ai/v1/mcp/keys/{id}`.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpKeyBody {
    /// The tools this key's calls run without asking: of `write_file`,
    /// `delete_file` and `run_code`.
    pub always: Vec<String>,
}

/// `GET /ai/v1/mcp/approvals` and the answer to one.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ApprovalsReply {
    pub version: u64,
    pub approvals: Vec<ApprovalView>,
}

/// `POST /ai/v1/mcp/approvals/{id}`.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct AnswerBody {
    pub answer: Answer,
}

/// The longest a poll for waiting calls waits for a change.
const POLL_WAIT: Duration = Duration::from_secs(25);

fn reply(ctx: &Ctx) -> McpReply {
    let state = &ctx.state;
    let s = state.mcp.settings();
    let now = ai_store::now_unix();
    let keys = state
        .store
        .list_keys()
        .unwrap_or_default()
        .into_iter()
        .filter(|k| k.mcp && k.revoked_at.is_none())
        .map(|k| McpKeyView {
            always: s.always.get(&k.id).cloned().unwrap_or_default(),
            live: k.is_live(now),
            id: k.id,
            name: k.name,
            expires_at: k.expires_at,
        })
        .collect();
    let tools = catalogue(state, None)
        .into_iter()
        .map(|o| McpToolView { name: o.tool.name, title: o.tool.title, asks: o.asks, ready: o.ready, why: o.why })
        .collect();
    McpReply {
        on: s.server,
        path: "/mcp".into(),
        folders: s.folders,
        models: s.models,
        tools,
        keys,
        approvals: state.mcp.approvals.waiting(),
        version: state.mcp.approvals.version(),
    }
}

fn approvals(ctx: &Ctx) -> ApprovalsReply {
    ApprovalsReply { approvals: ctx.state.mcp.approvals.waiting(), version: ctx.state.mcp.approvals.version() }
}

async fn body<T: serde::de::DeserializeOwned>(
    req: Request<Incoming>,
    limit: usize,
    what: &str,
) -> Result<T, Response<Body>> {
    let bytes = read_body(req, limit).await?;
    serde_json::from_slice(&bytes).map_err(|e| bad_request(format!("bad {what}: {e}")))
}

fn failed(f: Failure) -> Response<Body> {
    error(f.0, f.1, f.2)
}

fn unavailable(m: String) -> Response<Body> {
    error(StatusCode::SERVICE_UNAVAILABLE, "tool_unavailable", m)
}

fn query_num(query: &str, name: &str) -> Option<u64> {
    query.split('&').find_map(|kv| kv.strip_prefix(name).and_then(|v| v.strip_prefix('='))).and_then(|v| v.parse().ok())
}

/// `/ai/v1/mcp` and what follows it, as `rest`.
pub(crate) async fn route(req: Request<Incoming>, ctx: &Ctx, rest: &str) -> Reply {
    let state = &ctx.state;
    let mcp = &state.mcp;
    let method = req.method().clone();
    let query = req.uri().query().unwrap_or("").to_string();
    match (&method, rest.trim_end_matches('/')) {
        (&Method::GET, "") => Ok(json(StatusCode::OK, &reply(ctx))),
        (&Method::POST, "/settings") => {
            let b: McpSettingsBody = body(req, 64 << 10, "MCP settings").await?;
            if let Some(folders) = &b.folders {
                let picked = state.tools.picked_folders();
                if let Some(f) = folders.iter().find(|f| !picked.iter().any(|p| &p.id == *f)) {
                    return Err(bad_request(format!("no folder {f} is picked; pick it in Chat first")));
                }
            }
            let before = mcp.settings();
            mcp.change(|s| {
                if let Some(on) = b.on {
                    s.server = on;
                }
                if let Some(f) = b.folders {
                    s.folders = f;
                }
                if let Some(m) = b.models {
                    s.models = m;
                }
            })
            .map_err(unavailable)?;
            let after = mcp.settings();
            let word = |on: bool| if on { "on" } else { "off" };
            if before.server != after.server {
                log::info!("mcp: the MCP server is {}", word(after.server));
            }
            if before.folders != after.folders {
                log::info!("mcp: {} folders are shared with MCP clients", after.folders.len());
            }
            if before.models != after.models {
                log::info!("mcp: asking models over MCP is {}", word(after.models));
            }
            Ok(json(StatusCode::OK, &reply(ctx)))
        }
        (&Method::POST, p) if p.starts_with("/keys/") => {
            let id: i64 = p["/keys/".len()..].parse().map_err(|_| bad_request("a key id is a number"))?;
            let b: McpKeyBody = body(req, 64 << 10, "key's tools").await?;
            if let Some(t) = b.always.iter().find(|t| !ASKING.contains(&t.as_str())) {
                return Err(bad_request(format!("{t} never asks; only {} do", ASKING.join(", "))));
            }
            let keys = state.store.list_keys().unwrap_or_default();
            if !keys.iter().any(|k| k.id == id && k.mcp && k.revoked_at.is_none()) {
                return Err(error(StatusCode::NOT_FOUND, "not_found", format!("no key {id} may use MCP")));
            }
            let mut always = b.always;
            always.sort();
            always.dedup();
            let n = always.len();
            mcp.approvals.forget_refusals(id, &always);
            mcp.change(|s| {
                if always.is_empty() {
                    s.always.remove(&id);
                } else {
                    s.always.insert(id, always);
                }
            })
            .map_err(unavailable)?;
            log::info!("mcp: key {id} runs {n} tools without asking");
            Ok(json(StatusCode::OK, &reply(ctx)))
        }
        (&Method::GET, "/approvals") => {
            if let Some(after) = query_num(&query, "after") {
                if mcp.approvals.version() <= after {
                    let wait = Duration::from_secs(query_num(&query, "wait").unwrap_or(0)).min(POLL_WAIT);
                    mcp.approvals.changed_after(after, wait).await;
                }
            }
            Ok(json(StatusCode::OK, &approvals(ctx)))
        }
        (&Method::POST, p) if p.starts_with("/approvals/") => {
            let id = p["/approvals/".len()..].to_string();
            let b: AnswerBody = body(req, 4 << 10, "answer").await?;
            let view = mcp.approvals.answer(&id, b.answer).ok_or_else(|| {
                error(StatusCode::NOT_FOUND, "not_found", "no call waits under that ID; it was answered, or it went")
            })?;
            if b.answer == Answer::Always {
                let (key, tool) = (view.key_id, view.tool.clone());
                mcp.change(|s| {
                    let list = s.always.entry(key).or_default();
                    if !list.contains(&tool) {
                        list.push(tool);
                        list.sort();
                    }
                })
                .map_err(unavailable)?;
                mcp.approvals.forget_refusals(view.key_id, std::slice::from_ref(&view.tool));
            }
            log::info!("mcp: the person answered key {}'s {} call: {:?}", view.key_id, view.tool, b.answer);
            Ok(json(StatusCode::OK, &approvals(ctx)))
        }
        (&Method::GET, "/servers") => {
            mcp.servers.connect_waiting(&state.tools).await;
            Ok(json(StatusCode::OK, &mcp.servers.views()))
        }
        (&Method::POST, "/servers") => {
            let b: AddServerBody = body(req, 256 << 10, "MCP server").await?;
            let view = mcp.servers.add(b, &state.tools).await.map_err(failed)?;
            Ok(json(StatusCode::CREATED, &view))
        }
        (&Method::POST, p) if p.starts_with("/servers/") => match p["/servers/".len()..].split_once('/') {
            None => {
                let id = p["/servers/".len()..].to_string();
                let b: ChangeServerBody = body(req, 64 << 10, "change").await?;
                Ok(json(StatusCode::OK, &mcp.servers.change(&id, b).map_err(failed)?))
            }
            Some((id, "refresh")) => {
                Ok(json(StatusCode::OK, &mcp.servers.refresh(id, &state.tools).await.map_err(failed)?))
            }
            Some((id, "call")) => {
                let id = id.to_string();
                let b: CallServerBody = body(req, super::servers::MAX_ARGUMENTS * 2 + (64 << 10), "call").await?;
                Ok(json(StatusCode::OK, &mcp.servers.call(&id, b, &state.tools).await.map_err(failed)?))
            }
            _ => Err(not_found()),
        },
        (&Method::DELETE, p) if p.starts_with("/servers/") => {
            Ok(json(StatusCode::OK, &mcp.servers.remove(&p["/servers/".len()..]).map_err(failed)?))
        }
        _ => Err(not_found()),
    }
}
