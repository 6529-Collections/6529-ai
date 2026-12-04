//! An image model whose GPU runs out of memory, through the API. A
//! stand-in for sd-server runs as the supervisor's child process, as the
//! real one does: this test binary, started again with the stand-in
//! selected.
//!
//! On a tester's Mac, ERNIE-Image-Turbo answered HTTP 500 for every image
//! after the GPU ran out of memory once. ggml's Metal backend stays broken
//! until its process ends, and nothing ended it.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ai_api::{serve_local, ApiState, Mode};
use ai_engines::{EngineState, Engines, GpuFault, Launch, SupervisorOptions};
use ai_store::Store;
use ai_types::{Engine, Modality};
use serde_json::{json, Value};

const OWNER: &str = "owner-token-for-tests";

/// What sd-server printed on the tester's Mac before it answered HTTP 500.
const METAL_OUT_OF_MEMORY: [&str; 6] = [
    "[E] ggml: error: Insufficient Memory (00000008:kIOGPUCommandBufferCallbackErrorOutOfMemory)",
    "[E] ggml: ggml_metal_synchronize: error: command buffer 0 failed with status 5",
    "[E] ggml: ggml_metal_graph_compute: backend is in error state from a previous command buffer failure - recreate the backend to recover",
    "[E] ministral3.3b compute failed: GGML status: error (operation failed) --- ggml_runner.cpp:841",
    "[E] LLM prompt encoding failed --- conditioner.hpp:2340",
    "[E] failed to encode prompt --- image.cpp:545",
];

/// What it printed for each image after that.
const ERROR_STATE: [&str; 2] = [
    "[E] ggml: ggml_metal_graph_compute: backend is in error state from a previous command buffer failure - recreate the backend to recover",
    "[E] failed to encode prompt --- image.cpp:545",
];

/// What sd-server printed on an M1 with 16 GB, with qwen3-0.6b served
/// beside sdxl-base-1.0, as its last step ran out of memory. It then
/// answered HTTP 200 with a black picture.
const METAL_LAST_STEP: [&str; 4] = [
    "[E] ggml: ggml_metal_synchronize: error: command buffer 0 failed with status 5",
    "[E] ggml: error: Insufficient Memory (00000008:kIOGPUCommandBufferCallbackErrorOutOfMemory)",
    "[E] ggml: ggml_metal_synchronize: error: command buffer 0 failed with status 5",
    "[E] ggml: error: Insufficient Memory (00000008:kIOGPUCommandBufferCallbackErrorOutOfMemory)",
];

/// sd-server's answer to an image it couldn't make.
const NO_RESULTS: &str = r#"{"error":"generate_image returned no results"}"#;

/// Reads one HTTP request whole, so the answer never races the client's
/// last bytes. Returns its request line.
fn read_request(s: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        let n = s.read(&mut chunk).unwrap_or(0);
        if n == 0 {
            return String::new();
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let length = head
        .lines()
        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().to_string()))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    while buf.len() < head_end + length {
        let n = s.read(&mut chunk).unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    head.lines().next().unwrap_or("").to_string()
}

/// Not a test: the test below runs this binary again with this test
/// selected, and it then plays sd-server. Any GET answers 200, which is
/// the supervisor's health check. The first process, which finds no file
/// at `AI_STAND_IN_MARKER`, makes it and fails every image as a broken
/// engine does: Metal's out-of-memory lines the first time, the error
/// state's after, each followed by HTTP 500. With `AI_STAND_IN_BLACK` set,
/// it prints the M1's lines for the last step instead, and answers 200
/// with a picture, as sd-server did. A later process makes images.
#[test]
#[ignore = "run as a child process by the GPU fault test"]
fn stand_in_sd_server() {
    let (Ok(port), Some(marker)) = (std::env::var("AI_STAND_IN_PORT"), std::env::var_os("AI_STAND_IN_MARKER")) else {
        return;
    };
    let marker = PathBuf::from(marker);
    let black = std::env::var_os("AI_STAND_IN_BLACK").is_some();
    let broken = !marker.exists();
    if broken {
        std::fs::write(&marker, b"").unwrap();
    }
    let listener = TcpListener::bind(("127.0.0.1", port.parse::<u16>().unwrap())).unwrap();
    let mut failed_before = false;
    for stream in listener.incoming() {
        let Ok(mut s) = stream else { continue };
        let line = read_request(&mut s);
        let (status, body) = if !line.starts_with("POST /v1/images/generations ") {
            ("200 OK", "{}")
        } else if broken && black {
            for l in METAL_LAST_STEP {
                eprintln!("{l}");
            }
            ("200 OK", r#"{"created":1,"data":[{"b64_json":"YmxhY2s="}],"output_format":"png"}"#)
        } else if broken {
            let lines: &[&str] = if failed_before { &ERROR_STATE } else { &METAL_OUT_OF_MEMORY };
            failed_before = true;
            for l in lines {
                eprintln!("{l}");
            }
            ("500 Internal Server Error", NO_RESULTS)
        } else {
            ("200 OK", r#"{"created":1,"data":[{"b64_json":"aW1n"}],"output_format":"png"}"#)
        };
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = s.write_all(reply.as_bytes());
    }
}

fn stand_in(marker: PathBuf, black: bool) -> impl FnMut(u16) -> Result<Launch, String> + Send + 'static {
    move |port| {
        let mut env = vec![
            ("AI_STAND_IN_PORT".to_string(), port.to_string()),
            ("AI_STAND_IN_MARKER".to_string(), marker.display().to_string()),
        ];
        if black {
            env.push(("AI_STAND_IN_BLACK".to_string(), "1".to_string()));
        }
        Ok(Launch {
            program: std::env::current_exe().map_err(|e| e.to_string())?,
            args: ["stand_in_sd_server", "--exact", "--ignored", "--nocapture"].map(String::from).to_vec(),
            env,
            cwd: None,
            port,
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_image_model_out_of_gpu_memory_answers_clearly_and_serves_again_after_a_restart() {
    let dir = std::env::temp_dir().join(format!("ai-api-gpu-fault-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let opts = SupervisorOptions {
        initial_backoff: Duration::from_millis(100),
        max_backoff: Duration::from_millis(400),
        start_poll: Duration::from_millis(50),
        ready_poll: Duration::from_millis(100),
        stop_timeout: Duration::from_secs(5),
        fault_grace: Duration::from_millis(300),
        ..SupervisorOptions::default()
    };
    let engines = Engines::new(opts).unwrap();
    let slot = engines.add("ernie-image-turbo", Modality::Image, Engine::StableDiffusionCpp, vec![]).unwrap();
    let handle = slot.handle();
    slot.run_process(stand_in(dir.join("broken-once"), false));
    let first = handle.wait_for(Duration::from_secs(30), |s| s.state == EngineState::Ready).await;
    assert_eq!(first.state, EngineState::Ready, "{first:?}");

    let state =
        ApiState::new(engines.clone(), Arc::new(Store::open_in_memory().unwrap()), OWNER.into(), Mode::Local).unwrap();
    let running = serve_local(state, 0).await.unwrap();
    let url = format!("http://127.0.0.1:{}/v1/images/generations", running.port);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let body = json!({"model": "ernie-image-turbo", "prompt": "a lovely cat", "size": "512x512", "n": 1,
        "response_format": "b64_json"});
    let ask = || client.post(&url).bearer_auth(OWNER).json(&body).send();

    // The request that hit the fault gets what happened, where the engine
    // said only HTTP 500.
    let r = ask().await.unwrap();
    assert_eq!(r.status(), 503);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"]["code"], "out_of_memory", "{v}");
    assert_eq!(v["error"]["type"], "server_error");
    let words = "The image model ran out of GPU memory. Stop other models, or try a smaller image.";
    assert_eq!(v["error"]["message"], words);

    // The engine takes no more requests, and its status, which the page
    // shows, says why until it serves again.
    let s = handle.status();
    assert_eq!((s.state, s.fault), (EngineState::Restarting, Some(GpuFault::OutOfMemory)), "{s:?}");
    assert_eq!(s.detail.as_deref(), Some(words));

    // It starts again by itself, and the next image works.
    let again = handle.wait_for(Duration::from_secs(30), |s| s.state == EngineState::Ready && s.restarts >= 1).await;
    assert_eq!((again.state, again.restarts, again.fault), (EngineState::Ready, 1, None), "{again:?}");
    // The restart count says a new process runs. Its pid needn't differ:
    // macOS on CI gave the new process the number the old one had freed.
    assert!(again.pid.is_some() && first.pid.is_some(), "{again:?}");
    let r = ask().await.unwrap();
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["data"][0]["b64_json"], "aW1n", "{v}");

    running.stop().await;
    engines.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// An image that came back while the engine's GPU ran out of memory is a
/// black picture: refused with the out-of-memory error, as a failed one is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_image_made_while_the_gpu_ran_out_of_memory_is_refused_not_returned_black() {
    let dir = std::env::temp_dir().join(format!("ai-api-gpu-black-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let opts = SupervisorOptions {
        initial_backoff: Duration::from_millis(100),
        max_backoff: Duration::from_millis(400),
        start_poll: Duration::from_millis(50),
        ready_poll: Duration::from_millis(100),
        stop_timeout: Duration::from_secs(5),
        fault_grace: Duration::from_millis(300),
        ..SupervisorOptions::default()
    };
    let engines = Engines::new(opts).unwrap();
    let slot = engines.add("sdxl-base-1.0", Modality::Image, Engine::StableDiffusionCpp, vec![]).unwrap();
    let handle = slot.handle();
    slot.run_process(stand_in(dir.join("black-once"), true));
    let first = handle.wait_for(Duration::from_secs(30), |s| s.state == EngineState::Ready).await;
    assert_eq!(first.state, EngineState::Ready, "{first:?}");
    let state =
        ApiState::new(engines.clone(), Arc::new(Store::open_in_memory().unwrap()), OWNER.into(), Mode::Local).unwrap();
    let running = serve_local(state, 0).await.unwrap();
    let url = format!("http://127.0.0.1:{}/v1/images/generations", running.port);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let body = json!({"model": "sdxl-base-1.0", "prompt": "a lighthouse", "size": "512x512", "n": 1});
    let ask = || client.post(&url).bearer_auth(OWNER).json(&body).send();

    let r = ask().await.unwrap();
    assert_eq!(r.status(), 503);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["error"]["code"], "out_of_memory", "{v}");
    assert_eq!(
        v["error"]["message"],
        "The image model ran out of GPU memory. Stop other models, or try a smaller image."
    );
    assert!(v.get("data").is_none(), "no picture: {v}");

    // It starts again, and an image made without a fault comes back.
    let again = handle.wait_for(Duration::from_secs(30), |s| s.state == EngineState::Ready && s.restarts >= 1).await;
    assert_eq!((again.state, again.restarts), (EngineState::Ready, 1), "{again:?}");
    let r = ask().await.unwrap();
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["data"][0]["b64_json"], "aW1n", "{v}");

    running.stop().await;
    engines.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// An engine error that isn't a GPU fault still passes through as the
/// engine sent it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_engine_error_without_a_gpu_fault_passes_through() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        loop {
            let Ok((mut s, _)) = listener.accept().await else { return };
            let mut buf = vec![0u8; 8192];
            let _ = s.read(&mut buf).await;
            let reply = format!(
                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{NO_RESULTS}",
                NO_RESULTS.len()
            );
            let _ = s.write_all(reply.as_bytes()).await;
        }
    });
    let engines = Engines::new(SupervisorOptions::default()).unwrap();
    engines.add("sd", Modality::Image, Engine::StableDiffusionCpp, vec![]).unwrap().attach(base, None);
    let state = ApiState::new(engines, Arc::new(Store::open_in_memory().unwrap()), OWNER.into(), Mode::Local).unwrap();
    let running = serve_local(state, 0).await.unwrap();
    let r = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("http://127.0.0.1:{}/v1/images/generations", running.port))
        .bearer_auth(OWNER)
        .json(&json!({"model": "sd", "prompt": "a cat"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 500);
    assert_eq!(r.text().await.unwrap(), NO_RESULTS);
    running.stop().await;
}
