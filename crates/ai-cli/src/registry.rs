//! `6529-ai-cli registry`: building the interim registry's manifests and
//! index from a pins table, and listing, fetching and serving its models
//! through the running service.

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use crate::{s, table, Api};

/// `registry build`: reads the table and every `<model>.toml` in `meta`,
/// and writes `index.json` and `manifests/<model>.json` under `out`. It
/// needs no service and no network.
pub fn build(tsv: &Path, meta: &Path, out: &Path) -> Result<String, String> {
    let table = std::fs::read_to_string(tsv).map_err(|e| format!("cannot read {}: {e}", tsv.display()))?;
    let mut metas = Vec::new();
    let entries = std::fs::read_dir(meta).map_err(|e| format!("cannot read {}: {e}", meta.display()))?;
    for e in entries {
        let path = e.map_err(|e| format!("cannot read {}: {e}", meta.display()))?.path();
        if path.extension().is_some_and(|x| x == "toml") {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            metas.push((name, text));
        }
    }
    let built = ai_models::registry::build(&table, &metas)?;
    let manifests = out.join("manifests");
    std::fs::create_dir_all(&manifests).map_err(|e| format!("cannot create {}: {e}", manifests.display()))?;
    let mut text = String::new();
    for m in &built.manifests {
        let path = manifests.join(format!("{}.json", ai_models::folder_name(&m.name)));
        std::fs::write(&path, &m.bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        text.push_str(&format!("manifest  {}  {}\n", m.cid, m.name));
    }
    let path = out.join("index.json");
    std::fs::write(&path, &built.index_bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    text.push_str(&format!("index     {}  {} models\n", built.index_cid, built.index.models.len()));
    if !built.skipped.is_empty() {
        text.push_str(&format!("left out, with no metadata file: {}\n", built.skipped.join(", ")));
    }
    Ok(text)
}

/// The query for `registry list`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub kind: Option<String>,
    pub output: Option<String>,
    pub served: Option<bool>,
}

impl Filter {
    pub fn query(&self) -> String {
        let mut q = Vec::new();
        if let Some(k) = &self.kind {
            q.push(format!("kind={k}"));
        }
        if let Some(o) = &self.output {
            q.push(format!("output={o}"));
        }
        if let Some(s) = self.served {
            q.push(format!("served={s}"));
        }
        if q.is_empty() {
            String::new()
        } else {
            format!("?{}", q.join("&"))
        }
    }
}

fn gb(v: &Value) -> String {
    format!("{:.1} GB", v.as_u64().unwrap_or(0) as f64 / 1e9)
}

fn list_of(v: &Value) -> String {
    v.as_array().map(|a| a.iter().map(s).collect::<Vec<_>>().join(",")).unwrap_or_default()
}

/// What a model is doing here, in a few words.
fn here(m: &Value) -> String {
    let f = &m["fetch"];
    if f["state"] == "fetching" {
        let total = f["totalBytes"].as_u64().unwrap_or(0);
        let done = f["doneBytes"].as_u64().unwrap_or(0);
        return match total {
            0 => "fetching".into(),
            t => format!("fetching {}%", done * 100 / t),
        };
    }
    if m["served"] == json!(true) {
        if m["notStarted"].is_string() {
            return "served, not started: it doesn't fit".into();
        }
        return format!("served, {}", s(&m["engineState"]));
    }
    if m["onDisk"] == json!(true) {
        return "on disk".into();
    }
    if f["state"] == "failed" {
        return "fetch failed".into();
    }
    "-".into()
}

pub fn list_text(v: &Value) -> String {
    let rows: Vec<Vec<String>> = v["data"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|m| {
                    vec![
                        s(&m["name"]),
                        format!("{}>{}", list_of(&m["inputs"]), list_of(&m["outputs"])),
                        list_of(&m["engines"]),
                        s(&m["licenseClass"]),
                        gb(&m["totalBytes"]),
                        here(m),
                    ]
                })
                .collect()
        })
        .unwrap_or_default();
    let mut out = format!("index {}\n\n", s(&v["index"]));
    out.push_str(&table(&["NAME", "READS>MAKES", "ENGINES", "LICENSE", "SIZE", "HERE"], &rows));
    out
}

/// One line on a fetch under way.
fn progress_line(m: &Value) -> String {
    let f = &m["fetch"];
    let via = match f["via"].as_str() {
        Some("kubo") => " through Kubo",
        Some("gateway") => " through the gateways",
        _ => "",
    };
    match (f["file"].as_str(), f["detail"].as_str()) {
        (Some(file), _) => format!("{} of {}{via}: {file}", gb(&f["doneBytes"]), gb(&f["totalBytes"])),
        (None, Some(detail)) => detail.to_string(),
        (None, None) => format!("{} of {}{via}", gb(&f["doneBytes"]), gb(&f["totalBytes"])),
    }
}

/// `registry fetch NAME`: starts the fetch, then prints its progress every
/// 2 seconds until it ends.
pub async fn fetch(api: &Api, name: &str) -> Result<String, String> {
    let path = format!("/ai/v1/registry/{name}");
    api.call(reqwest::Method::POST, &format!("{path}/fetch"), None).await?;
    let mut last = String::new();
    loop {
        let m = api.call(reqwest::Method::GET, &path, None).await?;
        let f = &m["fetch"];
        match f["state"].as_str() {
            Some("fetched") => {
                let pinned = if f["pinned"] == json!(true) { ", pinned in Kubo" } else { "" };
                let files = match m["files"].as_array().map_or(0, Vec::len) {
                    1 => "1 file".to_string(),
                    n => format!("{n} files"),
                };
                return Ok(format!("fetched {name}: {files}, {}{pinned}\n", gb(&m["totalBytes"])));
            }
            Some("failed") => return Err(format!("{name}: {}", s(&f["detail"]))),
            _ => {
                let line = progress_line(&m);
                if line != last {
                    println!("{line}");
                    last = line;
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// `registry serve NAME [--off | --anyway]`.
pub async fn serve(api: &Api, name: &str, on: bool, anyway: bool) -> Result<String, String> {
    let path = format!("/ai/v1/registry/{name}/serve");
    let body = if anyway { json!({"on": on, "force": true}) } else { json!({"on": on}) };
    api.call(reqwest::Method::POST, &path, Some(body)).await.map_err(|e| {
        // The API's message names the field; here the flag does it.
        if e.contains("\"force\": true") {
            format!(
                "{e}\n6529-ai-cli registry serve {name} --anyway serves it anyway; it may slow this computer down or \
                 freeze it"
            )
        } else {
            e
        }
    })?;
    Ok(if on {
        format!(
            "{name} is served here from now on: its files are fetched and checked, then its engine starts. \
             6529-ai-cli status shows how it goes.\n"
        )
    } else {
        format!("{name} is no longer served here\n")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_make_a_query() {
        assert_eq!(Filter::default().query(), "");
        let f = Filter { kind: Some("model".into()), output: Some("image".into()), served: Some(false) };
        assert_eq!(f.query(), "?kind=model&output=image&served=false");
    }

    #[test]
    fn the_list_says_what_each_model_does_here() {
        let v = json!({"index": "bafkreiexample", "data": [
            {"name": "a", "inputs": ["text"], "outputs": ["text"], "engines": ["llama.cpp"], "licenseClass": "permissive",
             "totalBytes": 2_500_000_000u64, "served": true, "engineState": "ready", "onDisk": true, "fetch": null},
            {"name": "b", "inputs": ["audio"], "outputs": ["text"], "engines": ["whisper.cpp"], "licenseClass": "permissive",
             "totalBytes": 100, "served": false, "engineState": null, "onDisk": false,
             "fetch": {"state": "fetching", "doneBytes": 25, "totalBytes": 100}},
        ]});
        let t = list_text(&v);
        assert!(t.starts_with("index bafkreiexample\n"), "{t}");
        let lines: Vec<&str> = t.lines().collect();
        assert!(lines[3].starts_with("a ") && lines[3].contains("text>text") && lines[3].ends_with("served, ready"));
        assert!(lines[3].contains("2.5 GB"), "{t}");
        assert!(lines[4].ends_with("fetching 25%"), "{t}");
        let held = json!({"index": "i", "data": [
            {"name": "big", "inputs": ["text"], "outputs": ["text"], "engines": ["llama.cpp"], "licenseClass": "permissive",
             "totalBytes": 6_600_000_000u64, "served": true, "engineState": null, "onDisk": true, "fetch": null,
             "notStarted": "it needs about 6.6 GB, and this Mac gives models about 2.7 GB"},
        ]});
        assert!(list_text(&held).lines().nth(3).unwrap().ends_with("served, not started: it doesn't fit"));
    }

    #[test]
    fn progress_names_the_file_and_the_way() {
        let m = json!({"fetch": {"file": "x.gguf", "doneBytes": 1_000_000_000u64, "totalBytes": 2_000_000_000u64, "via": "kubo"}});
        assert_eq!(progress_line(&m), "1.0 GB of 2.0 GB through Kubo: x.gguf");
        let m = json!({"fetch": {"file": null, "detail": "reading the manifest"}});
        assert_eq!(progress_line(&m), "reading the manifest");
    }

    #[test]
    fn build_writes_the_index_and_manifests() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let out = std::env::temp_dir().join(format!("ai-cli-registry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out);
        let text = build(&root.join("pins/ipfs.tsv"), &root.join("pins/registry/meta"), &out).unwrap();
        assert!(text.contains("index     bafkrei"), "{text}");
        let committed = std::fs::read(root.join("pins/registry/index.json")).unwrap();
        assert_eq!(std::fs::read(out.join("index.json")).unwrap(), committed);
        assert!(out.join("manifests/qwen3-4b-gguf.json").exists());
        assert!(build(&root.join("pins/ipfs.tsv"), &out.join("missing"), &out).is_err());
        let _ = std::fs::remove_dir_all(&out);
    }
}
