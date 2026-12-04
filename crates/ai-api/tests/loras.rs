//! LoRAs through the API on loopback: adding one, the files refused, the
//! limits, renaming and deleting, and the request a stand-in sd-server
//! gets when an image asks for one.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ai_api::loras::MAX_LORA_BYTES;
use ai_api::{serve_gateway, serve_local, ApiState, Mode, Offers, Running};
use ai_engines::{Engines, SupervisorOptions};
use ai_store::{NewKey, Store};
use ai_types::{Engine, Modality};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const OWNER: &str = "owner-token-for-lora-tests";

type Seen = Arc<Mutex<Vec<Value>>>;

/// A stand-in sd-server: it keeps each image request's JSON and answers
/// with one image.
async fn fake_sd(seen: Seen) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { return };
            let seen = seen.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let seen = seen.clone();
                    async move {
                        let body = req.into_body().collect().await.unwrap().to_bytes();
                        seen.lock().unwrap().push(serde_json::from_slice(&body).unwrap_or(Value::Null));
                        let r = Response::builder()
                            .status(200)
                            .header("content-type", "application/json")
                            .body(Full::new(Bytes::from_static(b"{\"data\":[{\"b64_json\":\"aW1n\"}]}")))
                            .unwrap();
                        Ok::<_, std::convert::Infallible>(r)
                    }
                });
                let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), svc).await;
            });
        }
    });
    base
}

struct Env {
    api: String,
    gateway: String,
    port: u16,
    client: reqwest::Client,
    state: Arc<ApiState>,
    store: Arc<Store>,
    seen: Seen,
    data: PathBuf,
    _running: (Running, Running),
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

async fn setup(tag: &str) -> Env {
    let data = std::env::temp_dir().join(format!("ai-api-loras-it-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).unwrap();
    let seen: Seen = Arc::default();
    let sd = fake_sd(seen.clone()).await;
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    for id in ["sdxl-base-1.0", "flux2-klein-4b", "my-own-model"] {
        engines.add(id, Modality::Image, Engine::StableDiffusionCpp, vec![]).unwrap().attach(sd.clone(), None);
    }
    let store = Arc::new(Store::open_in_memory().unwrap());
    let state =
        ApiState::with_offers(engines, store.clone(), OWNER.into(), Mode::Local, Offers::new(), Some(data.clone()))
            .unwrap();
    let local = serve_local(state.clone(), 0).await.unwrap();
    let gateway = serve_gateway(state.clone(), "127.0.0.1:0".parse().unwrap()).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    Env {
        api: format!("http://127.0.0.1:{}", local.port),
        gateway: format!("http://{}", gateway.addrs[0]),
        port: local.port,
        client,
        state,
        store,
        seen,
        data,
        _running: (local, gateway),
    }
}

/// A safetensors LoRA for SDXL: its cross-attention `to_k` down matrix is
/// 2048 wide. `salt` changes its bytes, and so its SHA-256.
fn sdxl_lora(salt: u8, meta: Value) -> Vec<u8> {
    let header = json!({
        "__metadata__": meta,
        "lora_unet_down_blocks_1_attentions_0_transformer_blocks_1_attn2_to_k.lora_down.weight":
            {"dtype": "F16", "shape": [4, 2048], "data_offsets": [0, 16384]},
        "lora_unet_down_blocks_1_attentions_0_transformer_blocks_1_attn2_to_k.lora_up.weight":
            {"dtype": "F16", "shape": [640, 4], "data_offsets": [16384, 21504]},
    })
    .to_string();
    let mut out = (header.len() as u64).to_le_bytes().to_vec();
    out.extend_from_slice(header.as_bytes());
    out.extend((0..21504u32).map(|i| (i as u8).wrapping_add(salt)));
    out
}

/// A LoRA whose tensors and metadata name no family.
fn plain_lora() -> Vec<u8> {
    let header = json!({"t.lora_down.weight": {"dtype": "F32", "shape": [2], "data_offsets": [0, 8]}}).to_string();
    let mut out = (header.len() as u64).to_le_bytes().to_vec();
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(&[1; 8]);
    out
}

impl Env {
    async fn upload(&self, query: &str, bytes: Vec<u8>, key: &str) -> reqwest::Response {
        self.client
            .post(format!("{}/ai/v1/loras{query}", self.api))
            .bearer_auth(key)
            .header("content-type", "application/octet-stream")
            .body(bytes)
            .send()
            .await
            .unwrap()
    }

    async fn list(&self) -> Value {
        self.client
            .get(format!("{}/ai/v1/loras", self.api))
            .bearer_auth(OWNER)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn image(&self, base: &str, key: &str, body: Value) -> reqwest::Response {
        self.client.post(format!("{base}/v1/images/generations")).bearer_auth(key).json(&body).send().await.unwrap()
    }

    fn files(&self) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(self.data.join("loras"))
            .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect())
            .unwrap_or_default();
        out.sort();
        out
    }

    fn app_key(&self) -> String {
        let now = ai_store::now_unix();
        let new = NewKey {
            name: "app".into(),
            models: None,
            origins: vec![],
            expires_at: now + 3600,
            sessions: false,
            mcp: false,
        };
        self.store.create_key(new, now).unwrap().key
    }

    /// Sends raw HTTP and returns the status line's code.
    async fn raw(&self, head: &str) -> u16 {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        s.write_all(head.as_bytes()).await.unwrap();
        let mut out = vec![0u8; 512];
        let n = s.read(&mut out).await.unwrap();
        let line = String::from_utf8_lossy(&out[..n]).to_string();
        line.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
    }
}

async fn code(r: reqwest::Response) -> (u16, String) {
    let status = r.status().as_u16();
    let v: Value = r.json().await.unwrap();
    (status, v["error"]["code"].as_str().unwrap_or("").to_string())
}

#[tokio::test]
async fn a_lora_is_added_listed_renamed_and_deleted() {
    let env = setup("crud").await;
    let r = env.upload("?name=Water%20color", sdxl_lora(0, json!({"ss_base_model_version": "sd_1.5"})), OWNER).await;
    assert_eq!(r.status(), 201);
    let added: Value = r.json().await.unwrap();
    // The tensors decide over metadata that names another base.
    assert_eq!((added["name"].as_str(), added["family"].as_str()), (Some("Water color"), Some("sdxl")));
    assert_eq!((added["familyName"].as_str(), added["familyFromFile"].as_bool()), (Some("SDXL"), Some(true)));
    let id = added["id"].as_str().unwrap().to_string();
    assert_eq!(id.len(), 64);
    assert_eq!(env.files(), vec![format!("{id}.safetensors"), "loras.json".to_string()]);

    let list = env.list().await;
    assert_eq!(list["loras"][0]["id"], id.as_str());
    assert_eq!(list["maxBytes"], MAX_LORA_BYTES);
    let models = list["models"].as_array().unwrap();
    assert!(models.contains(&json!({"id": "sdxl-base-1.0", "family": "sdxl"})));
    assert!(models.contains(&json!({"id": "my-own-model", "family": null})));
    assert!(list["families"].as_array().unwrap().iter().any(|f| f["id"] == "flux2-klein-4b"));

    // The same file again is refused; the name comes from metadata when
    // the request gives none.
    let r = env.upload("", sdxl_lora(0, json!({"ss_base_model_version": "sd_1.5"})), OWNER).await;
    assert_eq!(code(r).await, (409, "lora_exists".into()));
    let r = env.upload("?family=unknown", sdxl_lora(1, json!({"name": "embroidery_v1"})), OWNER).await;
    let second: Value = r.json().await.unwrap();
    assert_eq!((second["name"].as_str(), second["family"].as_str()), (Some("embroidery_v1"), None));
    // A title that isn't one line can't be a name.
    let r = env
        .upload(
            "",
            sdxl_lora(
                2,
                json!({"name": "two
lines"}),
            ),
            OWNER,
        )
        .await;
    let fourth: Value = r.json().await.unwrap();
    assert!(fourth["name"].as_str().unwrap().starts_with("LoRA "), "{fourth}");
    let r = env.upload("?family=flux1", plain_lora(), OWNER).await;
    let third: Value = r.json().await.unwrap();
    assert_eq!((third["name"].as_str().unwrap().starts_with("LoRA "), third["family"].as_str()), (true, Some("flux1")));

    // Rename and set the family; then delete.
    let r = env
        .client
        .post(format!("{}/ai/v1/loras/{id}", env.api))
        .bearer_auth(OWNER)
        .json(&json!({"name": "Watercolor", "family": "sdxl"}))
        .send()
        .await
        .unwrap();
    let changed: Value = r.json().await.unwrap();
    assert_eq!((changed["name"].as_str(), changed["familyFromFile"].as_bool()), (Some("Watercolor"), Some(true)));
    let r = env
        .client
        .post(format!("{}/ai/v1/loras/{id}", env.api))
        .bearer_auth(OWNER)
        .json(&json!({"name": "", "family": null}))
        .send()
        .await
        .unwrap();
    assert_eq!(code(r).await, (400, "invalid_request".into()));
    let r = env.client.delete(format!("{}/ai/v1/loras/{id}", env.api)).bearer_auth(OWNER).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert!(!env.files().contains(&format!("{id}.safetensors")));
    let r = env.client.delete(format!("{}/ai/v1/loras/{id}", env.api)).bearer_auth(OWNER).send().await.unwrap();
    assert_eq!(code(r).await, (404, "lora_not_found".into()));
    assert_eq!(env.list().await["loras"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn files_that_are_not_safetensors_loras_are_refused_and_not_kept() {
    let env = setup("refused").await;
    // A PyTorch checkpoint is a zip archive with a pickle inside.
    let mut pickle = b"PK\x03\x04\x14\x00\x00\x00\x08\x00".to_vec();
    pickle.extend_from_slice(b"archive/data.pkl\x80\x02}q\x00(X");
    pickle.resize(4096, 7);
    // A header that isn't JSON, one whose offsets run past the file, and a
    // whole model's tensor with no LoRA in it.
    let mut not_json = 9u64.to_le_bytes().to_vec();
    not_json.extend_from_slice(b"{not json");
    let mut short = sdxl_lora(0, json!({}));
    short.truncate(short.len() - 100);
    let model = {
        let h = json!({"model.diffusion_model.out.2.weight": {"dtype": "F16", "shape": [4], "data_offsets": [0, 8]}})
            .to_string();
        let mut out = (h.len() as u64).to_le_bytes().to_vec();
        out.extend_from_slice(h.as_bytes());
        out.extend_from_slice(&[0; 8]);
        out
    };
    for (bytes, want) in [
        (pickle, "isn't a safetensors file"),
        (not_json, "not valid"),
        (short, "the file holds"),
        (model, "no LoRA tensors"),
        (b"1234".to_vec(), "shorter"),
    ] {
        let r = env.upload("?name=x", bytes, OWNER).await;
        assert_eq!(r.status(), 400);
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["error"]["code"], "not_safetensors", "{v}");
        assert!(v["error"]["message"].as_str().unwrap().contains(want), "{want}: {v}");
    }
    assert!(env.files().is_empty(), "nothing kept: {:?}", env.files());
    assert_eq!(env.list().await["loras"], json!([]));
}

#[tokio::test]
async fn the_upload_has_limits() {
    let env = setup("limits").await;
    // Over 1 GiB, refused from its Content-Length before any byte is read.
    let head = format!(
        "POST /ai/v1/loras HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {OWNER}\r\nContent-Length: {}\r\n\r\n",
        env.port,
        MAX_LORA_BYTES + 1
    );
    assert_eq!(env.raw(&head).await, 413);
    // No Content-Length: a chunked body is refused.
    let head = format!(
        "POST /ai/v1/loras HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {OWNER}\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nabcd\r\n0\r\n\r\n",
        env.port
    );
    assert_eq!(env.raw(&head).await, 411);
    // A name too long, and a family nobody knows.
    let r = env.upload(&format!("?name={}", "x".repeat(81)), sdxl_lora(0, json!({})), OWNER).await;
    assert_eq!(code(r).await, (400, "invalid_request".into()));
    let r = env.upload("?family=sdxl2", sdxl_lora(0, json!({})), OWNER).await;
    assert_eq!(code(r).await, (400, "invalid_request".into()));
    // The disk reserve: a LoRA counts against it.
    env.state.loras.set_disk_reserve(u64::MAX / 2);
    let r = env.upload("?name=x", sdxl_lora(0, json!({})), OWNER).await;
    assert_eq!(code(r).await, (507, "disk_reserve".into()));
    env.state.loras.set_disk_reserve(0);
    // Only the owner adds or lists them: an app key can't, nor can the
    // gateway, which has no management API.
    let key = env.app_key();
    let r = env.upload("?name=x", sdxl_lora(0, json!({})), &key).await;
    assert_eq!(code(r).await, (403, "scope_denied".into()));
    let r = env.client.get(format!("{}/ai/v1/loras", env.gateway)).bearer_auth(&key).send().await.unwrap();
    assert_eq!(r.status(), 404);
    assert!(env.files().iter().all(|f| f == "loras.json"), "{:?}", env.files());
}

#[tokio::test]
async fn an_image_request_carries_its_lora_to_the_engine() {
    let env = setup("use").await;
    let sdxl: Value = env.upload("?name=Watercolor", sdxl_lora(0, json!({})), OWNER).await.json().await.unwrap();
    let id = sdxl["id"].as_str().unwrap().to_string();
    let path = env.data.join("loras").join(format!("{id}.safetensors"));

    let ask = |model: &str, strength: Value| {
        json!({"model": model, "prompt": "a lighthouse", "size": "512x512",
            "x6529": {"lora": [{"id": id, "strength": strength}]}})
    };
    let r = env.image(&env.api, OWNER, ask("sdxl-base-1.0", json!(0.8))).await;
    assert_eq!(r.status(), 200);
    let sent = env.seen.lock().unwrap().last().cloned().unwrap();
    assert!(sent.get("x6529").is_none(), "{sent}");
    assert_eq!(sent["size"], "512x512");
    let prompt = sent["prompt"].as_str().unwrap();
    let block =
        prompt.strip_prefix("a lighthouse <sd_cpp_extra_args>").unwrap().strip_suffix("</sd_cpp_extra_args>").unwrap();
    let block: Value = serde_json::from_str(block).unwrap();
    assert_eq!(block["lora"][0]["multiplier"], 0.8);
    assert_eq!(PathBuf::from(block["lora"][0]["path"].as_str().unwrap()), std::path::absolute(&path).unwrap());

    // An app key on this computer may use it too.
    let key = env.app_key();
    assert_eq!(env.image(&env.api, &key, ask("sdxl-base-1.0", json!(1))).await.status(), 200);
    // A model whose family is unknown takes any LoRA.
    assert_eq!(env.image(&env.api, OWNER, ask("my-own-model", json!(1))).await.status(), 200);
    let engine_calls = env.seen.lock().unwrap().len();
    assert_eq!(engine_calls, 3);

    // Refused, and nothing reaches the engine: another family, a strength
    // out of range, an unknown LoRA, the gateway, a prompt that names a
    // file itself.
    let r = env.image(&env.api, OWNER, ask("flux2-klein-4b", json!(1))).await;
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"]["code"], "lora_mismatch");
    assert!(
        v["error"]["message"].as_str().unwrap().contains("is for SDXL, and flux2-klein-4b is FLUX.2 klein 4B"),
        "{v}"
    );
    let r = env.image(&env.api, OWNER, ask("sdxl-base-1.0", json!(2.5))).await;
    assert_eq!(code(r).await, (400, "invalid_request".into()));
    let mut unknown = ask("sdxl-base-1.0", json!(1));
    unknown["x6529"]["lora"][0]["id"] = json!("f".repeat(64));
    assert_eq!(code(env.image(&env.api, OWNER, unknown).await).await, (404, "lora_not_found".into()));
    let gateway_key = env.app_key();
    let r = env.image(&env.gateway, &gateway_key, ask("sdxl-base-1.0", json!(1))).await;
    assert_eq!(code(r).await, (400, "lora_not_local".into()));
    let path_text = path.to_string_lossy().replace('\\', "\\\\");
    let named = format!(
        "a cat <sd_cpp_extra_args>{{\"lora\":[{{\"path\":\"{path_text}\",\"multiplier\":1}}]}}</sd_cpp_extra_args>"
    );
    for base in [&env.api, &env.gateway] {
        let r = env.image(base, &gateway_key, json!({"model": "sdxl-base-1.0", "prompt": named})).await;
        assert_eq!(code(r).await, (400, "invalid_request".into()));
    }
    assert_eq!(env.seen.lock().unwrap().len(), engine_calls);

    // Without a LoRA the request goes on, its settings block kept.
    let plain = "a cat <sd_cpp_extra_args>{\"seed\":7}</sd_cpp_extra_args>";
    let r = env.image(&env.gateway, &gateway_key, json!({"model": "sdxl-base-1.0", "prompt": plain})).await;
    assert_eq!(r.status(), 200);
    assert_eq!(env.seen.lock().unwrap().last().unwrap()["prompt"], plain);

    // Once deleted, it applies no more.
    env.client.delete(format!("{}/ai/v1/loras/{id}", env.api)).bearer_auth(OWNER).send().await.unwrap();
    let r = env.image(&env.api, OWNER, ask("sdxl-base-1.0", json!(1))).await;
    assert_eq!(code(r).await, (404, "lora_not_found".into()));
}
