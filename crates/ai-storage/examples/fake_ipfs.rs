//! A stand-in for Kubo's `ipfs` binary, so ai-storage's tests can start,
//! watch, restart and stop a daemon without Kubo installed. It is not
//! Kubo: it knows `version --number`, `init`, and a `daemon` whose RPC API
//! answers `id`, `version` and `shutdown`. Like Kubo, the daemon refuses a
//! call with HTTP 403 unless it carries a credential the config's
//! `API.Authorizations` lists, when it lists any.
//!
//! The tests steer it through files in the repository: `crash-once` makes
//! the next daemon exit with an error shortly after it starts,
//! `ignore-auth` makes it answer every call as a Kubo release without
//! `API.Authorizations` would, and each start appends a line to `starts`.

use std::convert::Infallible;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};

const PEER_ID: &str = "12D3KooWFakeIpfsBinaryForAiStorageTests";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let repo = PathBuf::from(std::env::var_os("IPFS_PATH").expect("IPFS_PATH is set"));
    match args.first().map(String::as_str) {
        Some("version") => println!("0.38.1"),
        Some("wait-for-eof") => {
            std::fs::write(repo.join("waiting"), "").unwrap();
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).unwrap();
        }
        Some("init") => init(&repo),
        Some("daemon") => daemon(&repo),
        Some("--offline")
            if args[1..] == ["pin", "ls", "--type=recursive", "--quiet"]
                || args[1..] == ["pin", "ls", "--type=direct", "--quiet"] =>
        {
            if repo.join("inventory-error").exists() {
                std::process::exit(1);
            }
            if repo.join("has-pins").exists() || (args[3] == "--type=direct" && repo.join("direct").exists()) {
                println!("held");
            } else if args[3] == "--type=recursive" {
                println!("QmUNLLsPACCz1vLxQVkXqqLX5R1X345qqfHbsf67hvA3Nn");
            }
        }
        Some("--offline") if args[1..] == ["repo", "stat", "--enc=json"] => {
            if repo.join("unknown").exists() {
                println!("{}", json!({}));
            } else {
                println!("{}", json!({"NumObjects": if repo.join("other-block").exists() { 2 } else { 1 }}));
            }
        }
        Some("--offline") if args[1..] == ["block", "get", "QmUNLLsPACCz1vLxQVkXqqLX5R1X345qqfHbsf67hvA3Nn"] => {
            if !repo.join("bad-directory").exists() {
                std::io::stdout().write_all(&[10, 2, 8, 1]).unwrap();
            }
        }
        other => {
            eprintln!("fake ipfs: unknown command {other:?}");
            std::process::exit(1);
        }
    }
}

fn init(repo: &Path) {
    let config = json!({
        "Identity": { "PeerID": PEER_ID, "PrivKey": "fake" },
        "Datastore": { "Spec": { "type": "mount", "mounts": [
            { "mountpoint": "/blocks", "type": "flatfs", "path": "blocks" },
            { "mountpoint": "/", "type": "levelds", "path": "datastore" }
        ] } },
        "Addresses": {
            "API": "/ip4/127.0.0.1/tcp/5001",
            "Gateway": "/ip4/127.0.0.1/tcp/8080",
            "Swarm": ["/ip4/0.0.0.0/tcp/4001", "/ip4/0.0.0.0/udp/4001/quic-v1"]
        }
    });
    std::fs::write(repo.join("config"), serde_json::to_string_pretty(&config).unwrap()).unwrap();
}

/// The `Authorization` headers the config's `API.Authorizations` lets in:
/// `bearer:<token>` becomes `Bearer <token>`.
fn accepted(config: &Value) -> Vec<String> {
    let Some(Value::Object(auths)) = config.pointer("/API/Authorizations") else { return vec![] };
    auths
        .values()
        .filter_map(|a| a["AuthSecret"].as_str())
        .filter_map(|s| s.strip_prefix("bearer:"))
        .map(|t| format!("Bearer {t}"))
        .collect()
}

fn daemon(repo: &Path) {
    let config: Value = serde_json::from_str(&std::fs::read_to_string(repo.join("config")).unwrap()).unwrap();
    let api = config["Addresses"]["API"].as_str().unwrap();
    let port: u16 = api.rsplit('/').next().unwrap().parse().unwrap();
    let mut starts = std::fs::OpenOptions::new().create(true).append(true).open(repo.join("starts")).unwrap();
    writeln!(starts, "started").unwrap();
    let crash = std::fs::remove_file(repo.join("crash-once")).is_ok();
    let accepted = Arc::new(if repo.join("ignore-auth").exists() { vec![] } else { accepted(&config) });

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        if crash {
            tokio::spawn(async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                std::process::exit(3);
            });
        }
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let accepted = accepted.clone();
            tokio::spawn(async move {
                let service = service_fn(move |req| handle(req, accepted.clone()));
                let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), service).await;
            });
        }
    });
}

async fn handle(req: Request<Incoming>, accepted: Arc<Vec<String>>) -> Result<Response<Full<Bytes>>, Infallible> {
    let auth = req.headers().get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
    if !accepted.is_empty() && !accepted.iter().any(|a| a == auth) {
        let mut r = Response::new(Full::new(Bytes::from("Kubo RPC Access Denied\n")));
        *r.status_mut() = StatusCode::FORBIDDEN;
        return Ok(r);
    }
    let body = match req.uri().path() {
        "/api/v0/id" => json!({ "ID": PEER_ID }),
        "/api/v0/version" => json!({ "Version": "0.38.1" }),
        "/api/v0/shutdown" => {
            tokio::spawn(async {
                tokio::time::sleep(Duration::from_millis(50)).await;
                std::process::exit(0);
            });
            json!({})
        }
        _ => json!({ "Message": "unknown command" }),
    };
    Ok(Response::new(Full::new(Bytes::from(body.to_string()))))
}
