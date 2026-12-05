//! `/ai/v1/registry`: the interim registry's models, fetching one, and
//! serving it here.

// Handlers return a response either way; see routes.rs.
#![allow(clippy::result_large_err)]

use std::sync::Arc;

use ai_models::registry::{IndexEntry, Manifest, KINDS, OUTPUTS};
use ai_types::Engine;
use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use serde::Deserialize;

use crate::offers::{IpfsOffer, Offers};
use crate::registry::{Lookup, Registry, ServeAsk, ServeRefused};
use crate::replies::{RegistryDetailReply, RegistryFileReply, RegistryModelReply, RegistryReply};
use crate::reply::{bad_request, error, json, not_found, Body, Reply};
use crate::routes::{read_body, Ctx};

/// `POST /ai/v1/registry/{name}/serve`.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub(crate) struct ServeBody {
    /// Serve it here, or stop.
    on: bool,
    /// Serve it even when it doesn't fit this computer's memory, and start
    /// it so at every start from then on. Without it, such a model is
    /// refused with HTTP 409 and `does_not_fit`.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    force: Option<bool>,
}

fn registry(ctx: &Ctx) -> Result<Arc<Registry>, Response<Body>> {
    ctx.state.offers.registry().ok_or_else(|| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "no_registry",
            "the config has no [registry]; add one with the index's CID and an IPFS gateway, then restart",
        )
    })
}

fn lookup_error(e: Lookup) -> Response<Body> {
    match e {
        Lookup::NotFound(_) => error(StatusCode::NOT_FOUND, "model_not_found", e.to_string()),
        Lookup::Unreadable(why) => error(StatusCode::BAD_GATEWAY, "registry_error", why),
    }
}

/// The query's value for `key`, if it has one.
fn param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v))
}

/// `GET /ai/v1/registry?kind=&output=&served=`.
pub(crate) async fn list(req: &Request<Incoming>, ctx: &Ctx) -> Reply {
    let reg = registry(ctx)?;
    let query = req.uri().query().unwrap_or("");
    let kind = param(query, "kind").filter(|k| !k.is_empty());
    let output = param(query, "output").filter(|o| !o.is_empty());
    let served = match param(query, "served") {
        None | Some("") => None,
        Some("true") => Some(true),
        Some("false") => Some(false),
        Some(other) => return Err(bad_request(format!("served is true or false, not {other:?}"))),
    };
    if let Some(k) = kind.filter(|k| !KINDS.contains(k)) {
        return Err(bad_request(format!("kind {k:?} is not one of {KINDS:?}")));
    }
    if let Some(o) = output.filter(|o| !OUTPUTS.contains(o)) {
        return Err(bad_request(format!("output {o:?} is not one of {OUTPUTS:?}")));
    }
    let ipfs = ctx.state.offers.ipfs();
    let index = reg.index(ipfs.as_deref()).await.map_err(|e| error(StatusCode::BAD_GATEWAY, "registry_error", e))?;
    let mut data = Vec::new();
    for entry in &index.models {
        if kind.is_some_and(|k| entry.kind != k) || output.is_some_and(|o| !entry.produces(o)) {
            continue;
        }
        let view = model_view(&reg, ctx, entry, None, ipfs.as_deref()).await;
        if served.is_some_and(|s| view.served != s) {
            continue;
        }
        data.push(view);
    }
    Ok(json(StatusCode::OK, &RegistryReply { object: "list", data, index: reg.index_name() }))
}

/// A path segment with its `%XX` escapes undone, as the page's
/// `encodeURIComponent` makes them for a name with `:` or `@`.
fn unescape(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `/ai/v1/registry/{name}`, `.../fetch` and `.../serve`.
pub(crate) async fn one(req: Request<Incoming>, ctx: &Ctx, rest: &str) -> Reply {
    let (name, action) = match rest.split_once('/') {
        Some((name, action)) => (name, Some(action)),
        None => (rest, None),
    };
    let name = &unescape(name).ok_or_else(|| bad_request(format!("{name:?} is not a model name")))?;
    let reg = registry(ctx)?;
    let ipfs = ctx.state.offers.ipfs();
    match (req.method(), action) {
        (&Method::GET, None) => {
            let (entry, manifest) = reg.manifest(name, ipfs.as_deref()).await.map_err(lookup_error)?;
            let model = model_view(&reg, ctx, &entry, Some(&manifest), ipfs.as_deref()).await;
            Ok(json(StatusCode::OK, &detail(model, &manifest)))
        }
        (&Method::POST, Some("fetch")) => {
            // An unknown name answers at once, before anything starts.
            let (entry, manifest) = reg.manifest(name, ipfs.as_deref()).await.map_err(lookup_error)?;
            if reg.begin_fetch(name) {
                let (r, n, i) = (reg.clone(), name.to_string(), ipfs.clone());
                tokio::spawn(async move {
                    let _ = r.fetch(&n, i, &|_| {}).await;
                });
            }
            let model = model_view(&reg, ctx, &entry, Some(&manifest), ipfs.as_deref()).await;
            Ok(json(StatusCode::ACCEPTED, &model))
        }
        (&Method::POST, Some("serve")) => {
            let bytes = read_body(req, 1 << 16).await?;
            let body: ServeBody = serde_json::from_slice(&bytes).map_err(|e| bad_request(format!("bad body: {e}")))?;
            let (entry, manifest) = reg.manifest(name, ipfs.as_deref()).await.map_err(lookup_error)?;
            if body.on {
                if let Err(why) = serve_check(&entry, &ctx.state.offers) {
                    return Err(error(
                        StatusCode::CONFLICT,
                        "cannot_serve",
                        format!("{name} can't be served here: {why}"),
                    ));
                }
            }
            let switch = reg.serve_switch().ok_or_else(|| {
                error(StatusCode::SERVICE_UNAVAILABLE, "offer_unavailable", "the service is still starting its offers")
            })?;
            let ask = ServeAsk { on: body.on, force: body.force.unwrap_or(false), bytes: entry.total_bytes };
            switch.serve(name, ask).await.map_err(|e| match e {
                ServeRefused::DoesNotFit(why) => error(
                    StatusCode::CONFLICT,
                    "does_not_fit",
                    format!(
                        "{name} needs more memory than this computer gives models: {why}; to serve it anyway, \
                         send \"force\": true"
                    ),
                ),
                ServeRefused::Other(why) => error(StatusCode::CONFLICT, "wrong_state", why),
            })?;
            let model = model_view(&reg, ctx, &entry, Some(&manifest), ipfs.as_deref()).await;
            Ok(json(StatusCode::OK, &model))
        }
        (_, None | Some("fetch") | Some("serve")) => Err(error(
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            "use GET for a model, POST for fetch and serve",
        )),
        _ => Err(not_found()),
    }
}

/// The engine, by the registry's name, that this service starts for
/// `entry`, or why it serves none: the model itself, a processor without
/// the instructions the engines are built for, or an engine whose program
/// the config doesn't name. A check the service hasn't given its part of
/// is skipped.
fn serve_check(entry: &IndexEntry, offers: &Offers) -> Result<String, String> {
    let (engine, _) = entry.serving()?;
    let (name, key) = match engine {
        Engine::LlamaCpp => ("llama.cpp", "llama_server"),
        Engine::WhisperCpp => ("whisper.cpp", "whisper_server"),
        Engine::StableDiffusionCpp => ("stable-diffusion.cpp", "sd_server"),
        Engine::Vllm => ("vllm", "vllm"),
        Engine::Mlx => ("mlx", "mlx"),
        Engine::Upstream | Engine::PyTorch => {
            return Err(format!("this service doesn't start {engine:?} for a registry model"))
        }
    };
    if let Some(why) = offers.engines_refused() {
        return Err(why);
    }
    if offers.engines().is_some_and(|list| !list.contains(&engine)) {
        if engine == Engine::Vllm {
            return Err(ai_engines::launch::VLLM_HERE.into());
        }
        if engine == Engine::Mlx {
            return Err(ai_engines::launch::mlx_missing().unwrap_or_else(|| {
                "this install has no MLX engine; it needs [engines] mlx in the config".to_string()
            }));
        }
        return Err(format!("this install has no {name} program; it needs [engines] {key} in the config"));
    }
    Ok(name.to_string())
}

/// How `entry` stands here: served, on disk, fetching, and what its
/// license's territories mean here. The manifest is read for a model whose
/// folder exists, to check its files' markers; one read before comes from
/// memory.
async fn model_view(
    reg: &Registry,
    ctx: &Ctx,
    entry: &IndexEntry,
    manifest: Option<&Arc<Manifest>>,
    ipfs: Option<&IpfsOffer>,
) -> RegistryModelReply {
    let engine = ctx.state.engines.find(&entry.name).map(|h| h.status());
    let manifest = match manifest.cloned().or_else(|| reg.cached_manifest(entry)) {
        Some(m) => Some(m),
        None if reg.model_dir(&entry.name).is_dir() => reg.manifest(&entry.name, ipfs).await.ok().map(|(_, m)| m),
        None => None,
    };
    let check = serve_check(entry, &ctx.state.offers);
    let not_started = ctx.state.offers.not_started(&entry.name);
    RegistryModelReply {
        name: entry.name.clone(),
        kind: entry.kind.clone(),
        inputs: entry.inputs.clone(),
        outputs: entry.outputs.clone(),
        engines: entry.engines.clone(),
        license_class: entry.license_class.clone(),
        conditions: entry.conditions,
        total_bytes: entry.total_bytes,
        files_cid: entry.files_cid.clone(),
        manifest_cid: entry.manifest_cid.clone(),
        served: engine.is_some() || not_started.is_some(),
        engine_state: engine.as_ref().map(|s| s.state),
        engine_detail: engine.as_ref().and_then(|s| s.detail.clone()),
        engine_since: engine.as_ref().map(|s| s.since),
        engine_fault: engine.as_ref().and_then(|s| s.fault),
        territory: manifest.as_ref().and_then(|m| reg.territory_note(m)),
        on_disk: manifest.is_some_and(|m| reg.on_disk(&entry.name, &m)),
        fetch: reg.status(&entry.name),
        engine: check.as_ref().ok().cloned(),
        cannot_serve: check.err(),
        not_started,
    }
}

fn detail(model: RegistryModelReply, m: &Manifest) -> RegistryDetailReply {
    RegistryDetailReply {
        model,
        title: m.name.clone(),
        publisher: m.publisher.clone(),
        format: m.format.clone(),
        quantization: m.quantization.clone(),
        license: m.license.spdx.clone().or_else(|| m.license.name.clone()).unwrap_or_default(),
        license_summary: m.license.conditions.summary.clone(),
        files: m
            .files
            .iter()
            .map(|f| RegistryFileReply {
                path: f.path.clone(),
                role: f.role.clone(),
                bytes: f.bytes,
                sha256: f.sha256.clone(),
                cid: f.cid.clone(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::{param, serve_check, unescape};
    use crate::offers::Offers;
    use ai_models::registry::IndexEntry;
    use ai_types::Engine;

    fn entry(engines: &str) -> IndexEntry {
        serde_json::from_value(serde_json::json!({
            "name": "qwen3-4b-mlx-4bit", "kind": "model", "filesCid": "b", "cidProfile": 2,
            "manifestCid": "b", "manifestSha256": "0".repeat(64), "inputs": ["text"], "outputs": ["text"],
            "engines": [engines], "licenseClass": "permissive", "conditions": 1, "totalBytes": 1,
        }))
        .unwrap()
    }

    /// An MLX model serves where the service runs MLX: a Mac with Apple
    /// silicon and macOS 14 or later, which names it among its engines.
    /// Anywhere else the check refuses it, and the serve route answers
    /// HTTP 409 with these words.
    #[test]
    fn an_mlx_model_serves_only_where_the_service_runs_mlx() {
        let offers = Offers::new();
        offers.set_engines(vec![Engine::LlamaCpp, Engine::Mlx]);
        assert_eq!(serve_check(&entry("mlx"), &offers).as_deref(), Ok("mlx"));
        offers.set_engines(vec![Engine::LlamaCpp]);
        let why = serve_check(&entry("mlx"), &offers).unwrap_err();
        match ai_engines::launch::mlx_missing() {
            Some(here) => assert_eq!(why, here),
            None => assert_eq!(why, "this install has no MLX engine; it needs [engines] mlx in the config"),
        }
        assert_eq!(serve_check(&entry("llama.cpp"), &offers).as_deref(), Ok("llama.cpp"));
    }

    #[test]
    fn names_are_unescaped() {
        assert_eq!(unescape("qwen3-4b").as_deref(), Some("qwen3-4b"));
        assert_eq!(unescape("a%3Ab%40c").as_deref(), Some("a:b@c"));
        assert_eq!(unescape("a%3"), None);
        assert_eq!(unescape("%ff"), None, "not UTF-8");
    }

    #[test]
    fn query_params_are_found_by_key() {
        assert_eq!(param("kind=model&output=text", "output"), Some("text"));
        assert_eq!(param("kind=model&outputs=text", "output"), None);
        assert_eq!(param("", "kind"), None);
    }
}
