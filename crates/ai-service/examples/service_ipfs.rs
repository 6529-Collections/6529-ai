//! A stand-in for Kubo's `ipfs` program, so the service's tests can start,
//! watch and stop the IPFS offer without Kubo installed. It knows
//! `version --number`, `init`, and a `daemon` whose RPC API answers `id`,
//! `version`, `pin/ls`, `repo/gc` and `shutdown`. The daemon returns HTTP
//! 403 unless it carries a credential the config's `API.Authorizations`
//! lists, when it lists any. Each daemon start appends a line to `starts`
//! in the repository. Each `repo/gc` appends a line to `collections`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

const PEER_ID: &str = "12D3KooWFakeIpfsForTheServiceTests";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let repo = PathBuf::from(std::env::var_os("IPFS_PATH").expect("IPFS_PATH is set"));
    match args.first().map(String::as_str) {
        Some("version") => println!("0.38.1"),
        Some("init") => init(&repo),
        Some("daemon") => daemon(&repo),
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
        "Addresses": { "API": "/ip4/127.0.0.1/tcp/5001", "Gateway": "/ip4/127.0.0.1/tcp/8080", "Swarm": [] }
    });
    std::fs::write(repo.join("config"), config.to_string()).unwrap();
}

fn daemon(repo: &Path) {
    let config: Value = serde_json::from_str(&std::fs::read_to_string(repo.join("config")).unwrap()).unwrap();
    let api = config["Addresses"]["API"].as_str().unwrap();
    let port: u16 = api.rsplit('/').next().unwrap().parse().unwrap();
    // `bearer:<token>` in API.Authorizations lets in `Bearer <token>`.
    let accepted: Vec<String> = match config.pointer("/API/Authorizations") {
        Some(Value::Object(auths)) => auths
            .values()
            .filter_map(|a| a["AuthSecret"].as_str()?.strip_prefix("bearer:").map(|t| format!("Bearer {t}")))
            .collect(),
        _ => vec![],
    };
    // A busy port can make the supervisor retry before the daemon ever listens.
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => listener,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => std::process::exit(2),
        Err(e) => panic!("could not bind the API port: {e}"),
    };
    let mut starts = std::fs::OpenOptions::new().create(true).append(true).open(repo.join("starts")).unwrap();
    writeln!(starts, "started").unwrap();
    for stream in listener.incoming().flatten() {
        let accepted = accepted.clone();
        let repo = repo.to_path_buf();
        std::thread::spawn(move || answer(stream, &accepted, &repo));
    }
}

fn answer(mut stream: TcpStream, accepted: &[String], repo: &Path) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut first = String::new();
    if reader.read_line(&mut first).is_err() {
        return;
    }
    let mut length = 0usize;
    let mut auth = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = v.trim().parse().unwrap_or(0);
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("authorization") {
                auth = value.trim().to_string();
            }
        }
    }
    let mut body = vec![0u8; length];
    let _ = reader.read_exact(&mut body);
    let path = first.split_whitespace().nth(1).unwrap_or("").split('?').next().unwrap_or("").to_string();
    if !accepted.is_empty() && !accepted.contains(&auth) {
        let reply = "Kubo RPC Access Denied\n";
        let head = format!(
            "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            reply.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(reply.as_bytes());
        let _ = stream.flush();
        return;
    }
    let reply = match path.as_str() {
        "/api/v0/id" => json!({ "ID": PEER_ID }),
        "/api/v0/version" => json!({ "Version": "0.38.1" }),
        "/api/v0/pin/ls" => json!({"Keys": {}}),
        "/api/v0/repo/gc" => {
            let mut log = std::fs::OpenOptions::new().create(true).append(true).open(repo.join("collections")).unwrap();
            writeln!(log, "collected").unwrap();
            json!({})
        }
        "/api/v0/shutdown" => json!({}),
        _ => json!({ "Message": "unknown command" }),
    }
    .to_string();
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(reply.as_bytes());
    let _ = stream.flush();
    if path == "/api/v0/shutdown" {
        std::process::exit(0);
    }
}
