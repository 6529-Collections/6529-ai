//! Optional local check with the CPU engine and model from the pins.
//! The server reads the existing file in place and needs no network peer.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use ai_api::{serve_local, ApiState, Mode, Running};
use ai_engines::{Engines, Secret, SupervisorOptions};
use ai_store::{now_unix, random_base32, Store};
use ai_types::{Engine, Modality};
use serde_json::{json, Value};

const MODEL: &str = "qwen3-4b-gguf";

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn start_api(file: &Path, owner: &str, addr: &str, auth: &str) -> Running {
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    let slot = engines.add(MODEL, Modality::Chat, Engine::LlamaCpp, vec![]).unwrap();
    slot.attach(addr.to_owned(), Some(Secret::new(auth)));
    let store = Arc::new(Store::open(file).unwrap());
    let state = ApiState::new(engines, store, owner.to_owned(), Mode::Local).unwrap();
    serve_local(state, 0).await.unwrap()
}

#[tokio::test]
#[ignore = "needs LLAMA_SERVER and QWEN_GGUF, both from the project pins"]
async fn local_grant_stays_spent_across_a_restart_with_llama_cpp() {
    let bin = std::env::var_os("LLAMA_SERVER").expect("give LLAMA_SERVER");
    let model = std::env::var_os("QWEN_GGUF").expect("give QWEN_GGUF");
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let addr = format!("http://127.0.0.1:{port}");
    let auth = random_base32(32);
    let owner = random_base32(32);
    let mut cmd = Command::new(bin);
    cmd.env_clear();
    for name in ["SystemRoot", "TEMP", "TMP", "TMPDIR"] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    let mut server = Server(
        cmd.env("LLAMA_API_KEY", &auth)
            .args(["--host", "127.0.0.1", "--port", &port.to_string(), "--offline", "--no-webui"])
            .args(["-ngl", "0", "-t", "2", "-tb", "2", "-np", "1", "-c", "1024", "--no-warmup"])
            .args(["--alias", MODEL, "--reasoning", "off", "-m"])
            .arg(model)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(90))
        .build()
        .unwrap();
    let models = format!("{addr}/v1/models");
    let ready = async {
        loop {
            assert!(server.0.try_wait().unwrap().is_none(), "the engine stopped");
            if let Ok(reply) = client.get(&models).bearer_auth(&auth).send().await {
                if reply.status() == 200 {
                    let list: Value = reply.json().await.unwrap();
                    assert_eq!(list["data"][0]["id"], MODEL);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(120), ready).await.expect("engine readiness timed out");
    assert_eq!(client.get(&models).send().await.unwrap().status(), 401);

    let file = std::env::temp_dir().join(format!("chat-{}.sqlite", random_base32(12)));
    let running = start_api(&file, &owner, &addr, &auth).await;
    let endpoint = format!("http://127.0.0.1:{}", running.port);
    let path = format!("{endpoint}/ai/v1/chat-grants");
    let job = json!({"model":MODEL, "messages":[{"role":"user","content":"Give only the number. What is 2 + 2?"}], "max_tokens":16});
    let grant = json!({"request":job,"uses":1,"expiresAt":now_unix()+300});
    let minted = client.post(&path).bearer_auth(&owner).json(&grant).send().await.unwrap();
    assert_eq!(minted.status(), 201);
    let reply: Value = minted.json().await.unwrap();
    let key = reply["key"].as_str().unwrap();
    let submit = |port: u16, body: &Value| {
        client.post(format!("http://127.0.0.1:{port}/v1/chat/completions")).bearer_auth(key).json(body).send()
    };
    let mut altered = job.clone();
    altered["max_tokens"] = json!(17);
    assert_eq!(submit(running.port, &altered).await.unwrap().status(), 401);
    let (left, right) = tokio::join!(submit(running.port, &job), submit(running.port, &job));
    let mut replies = [left.unwrap(), right.unwrap()];
    replies.sort_by_key(reqwest::Response::status);
    let [admitted, denied] = replies;
    assert_eq!(denied.status(), 401);
    assert_eq!(admitted.status(), 200);
    let answer: Value = admitted.json().await.unwrap();
    assert_eq!(answer["model"], MODEL);
    let used = answer["usage"]["completion_tokens"].as_u64().unwrap();
    assert!((1..=16).contains(&used));
    let text = answer["choices"][0]["message"]["content"].as_str().unwrap();
    assert!(!text.trim().is_empty());
    println!("The pinned local model answered one request in {used} output tokens.");
    running.stop().await;

    let next = start_api(&file, &owner, &addr, &auth).await;
    assert_eq!(submit(next.port, &job).await.unwrap().status(), 401);
    let url = format!("http://127.0.0.1:{}/ai/v1/chat-grants", next.port);
    let list: Value = client.get(url).bearer_auth(&owner).send().await.unwrap().json().await.unwrap();
    assert_eq!(list["data"][0]["usesLeft"], 0);
    next.stop().await;
    std::fs::remove_file(file).unwrap();
}
