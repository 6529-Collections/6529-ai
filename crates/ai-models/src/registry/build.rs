//! Builds the registry's manifests and its index from a pins table and a
//! metadata file per model. `6529-ai-cli registry build` runs it.
//!
//! The table has the columns `model`, `file`, `cid`, `sha256` and `bytes`,
//! as `pins/ipfs.tsv` does, and a row with the file `(directory)` for each
//! model's folder CID. The metadata file, `<model>.toml`, gives what the
//! table lacks: what the model is, its license, where its files came from,
//! and how an engine runs it. It takes its files from the table's rows of
//! the same name, or of the folder its `folder` names, so that several
//! entries can share one folder: a model's 4-bit and 8-bit files, or its
//! GGUF and safetensors files, each listing only its own. Every file of a
//! folder that a metadata file names must be in at least one entry. A
//! model in the table that no metadata file names is left out of the
//! index, and the result names it.
//!
//! A metadata file's `[conversion]` names the files this project made from
//! others: the tool, its commit, the command and the inputs' SHA-256, each
//! of which must be a file in the table, so each input is pinned beside the
//! output or in a folder of its own.
//!
//! Every CID the build writes is one it checks or computes: a file's CID
//! comes from the table, checked as a CIDv1 hashed with SHA2-256, and for a
//! file of at most 1 MiB checked against its SHA-256. A manifest's CID and
//! the index's are their raw blocks', computed here.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Deserialize;

use super::{
    check_cid, check_sha256, conditions_summary, raw_cid, sha256_hex, Conditions, Conversion, Display, FileSource,
    Index, IndexEntry, License, Limit, Manifest, ManifestFile, Parameters, Runtime, RuntimeEngine, Territories,
    APPLIES_TO, INDEX_SCHEMA, MANIFEST_SCHEMA, MAX_DOC_BYTES,
};
use crate::catalog::is_safe_id;

/// One manifest the build made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltManifest {
    pub name: String,
    /// Canonical JSON, as it goes on IPFS.
    pub bytes: Vec<u8>,
    pub cid: String,
}

/// What a build makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Built {
    /// By name.
    pub manifests: Vec<BuiltManifest>,
    pub index: Index,
    /// The index as canonical JSON.
    pub index_bytes: Vec<u8>,
    pub index_cid: String,
    /// Models in the table that no metadata file names.
    pub skipped: Vec<String>,
}

/// A model's rows in the table.
#[derive(Default)]
struct Rows {
    folder: Option<String>,
    files: HashMap<String, Row>,
}

struct Row {
    cid: String,
    sha256: String,
    bytes: u64,
}

const HEADER: &str = "model\tfile\tcid\tsha256\tbytes";
const FOLDER_ROW: &str = "(directory)";

fn read_table(tsv: &str) -> Result<BTreeMap<String, Rows>, String> {
    let mut lines = tsv.lines().enumerate();
    match lines.next() {
        Some((_, head)) if head.trim_end() == HEADER => {}
        _ => return Err(format!("the table's first line must be the header {HEADER:?}")),
    }
    let mut models: BTreeMap<String, Rows> = BTreeMap::new();
    for (i, line) in lines {
        let at = |e: String| format!("line {}: {e}", i + 1);
        if line.trim().is_empty() {
            continue;
        }
        let col: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
        let [model, file, cid, sha256, bytes] = col[..] else {
            return Err(at(format!("{} columns, where the header has 5", col.len())));
        };
        let rows = models.entry(model.to_string()).or_default();
        check_cid(cid).map_err(at)?;
        if file == FOLDER_ROW {
            if rows.folder.replace(cid.to_string()).is_some() {
                return Err(at(format!("a second folder row for {model}")));
            }
            continue;
        }
        check_sha256(file, sha256).map_err(at)?;
        let bytes: u64 = bytes.parse().map_err(|_| at(format!("{bytes:?} is not a size in bytes")))?;
        if bytes == 0 {
            return Err(at(format!("the size of {file} is zero")));
        }
        if bytes <= MAX_DOC_BYTES as u64 && super::raw_cid_of_sha256(sha256)? != cid {
            return Err(at(format!(
                "{file} has at most 1 MiB, so its CID is its raw block's, {}, not {cid}",
                super::raw_cid_of_sha256(sha256)?
            )));
        }
        let row = Row { cid: cid.to_string(), sha256: sha256.to_string(), bytes };
        if rows.files.insert(file.to_string(), row).is_some() {
            return Err(at(format!("{model}/{file} is listed twice")));
        }
    }
    Ok(models)
}

/// A model's metadata file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Meta {
    /// What the model is, as its publisher names it.
    name: String,
    publisher: Option<String>,
    family: Option<String>,
    version: Option<String>,
    release_date: Option<String>,
    architecture: Option<String>,
    parameters: Option<Parameters>,
    context_length: Option<u64>,
    #[serde(default)]
    languages: Vec<String>,
    #[serde(default = "model_kind")]
    kind: String,
    /// The table's model whose rows this entry takes its files from; left
    /// out, the metadata file's own name.
    folder: Option<String>,
    cid_profile: u8,
    inputs: Vec<String>,
    outputs: Vec<String>,
    format: String,
    quantization: Option<String>,
    license: MetaLicense,
    source: Option<MetaSource>,
    runtime: MetaRuntime,
    conversion: Option<MetaConversion>,
    file: Vec<MetaFile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MetaConversion {
    tool: String,
    tool_commit: String,
    command: String,
    /// The SHA-256 of each input, each a file in the table.
    inputs: Vec<String>,
}

fn model_kind() -> String {
    "model".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MetaLicense {
    spdx: Option<String>,
    name: Option<String>,
    class: String,
    url: Option<String>,
    /// The bits that are set.
    conditions: Vec<u32>,
    /// Plain words; left out, each set bit's sentence.
    summary: Option<String>,
    #[serde(default)]
    limits: Vec<MetaLimit>,
    territories: Option<MetaTerritories>,
    display: Option<MetaDisplay>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MetaDisplay {
    text: String,
    when: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MetaLimit {
    kind: String,
    amount: u64,
    unit: String,
    period: String,
    scope: String,
    consequence: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MetaTerritories {
    excluded: Vec<String>,
    applies_to: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MetaSource {
    host: String,
    repo: String,
    revision: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MetaRuntime {
    engine: String,
    min_version: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    requires_model_code: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MetaFile {
    path: String,
    role: String,
    /// The engine's role for it; left out, no engine loads it.
    engine_role: Option<String>,
    /// Its path at the source, when that differs from `path`.
    source_path: Option<String>,
    /// The repository and revision it came from, both given, when they
    /// differ from the model's `[source]`; the host is the same.
    source_repo: Option<String>,
    source_revision: Option<String>,
    /// It came from no repository at a revision, such as a license text
    /// from the license's own site, so the manifest gives it no source.
    #[serde(default)]
    no_source: bool,
    git_sha1: Option<String>,
}

/// Builds the manifests and the index from `tsv` and `metas`, each a
/// metadata file's name (`<model>.toml`) and text.
pub fn build(tsv: &str, metas: &[(String, String)]) -> Result<Built, String> {
    let table = read_table(tsv)?;
    // Every file's SHA-256, of every folder: a conversion's inputs.
    let pinned: HashSet<&str> = table.values().flat_map(|r| r.files.values().map(|f| f.sha256.as_str())).collect();
    let mut manifests = Vec::new();
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    // Each folder's files that some entry lists.
    let mut used: BTreeMap<&str, HashSet<String>> = BTreeMap::new();
    let mut metas: Vec<&(String, String)> = metas.iter().collect();
    metas.sort_by(|a, b| a.0.cmp(&b.0));
    for (file_name, text) in metas {
        let name = file_name
            .strip_suffix(".toml")
            .ok_or_else(|| format!("{file_name}: a metadata file is named <model>.toml"))?;
        if !is_safe_id(name) || !seen.insert(name.to_string()) {
            return Err(format!("{file_name}: {name:?} is not a usable model name, or is there twice"));
        }
        let meta: Meta = toml::from_str(text).map_err(|e| format!("{file_name}: {e}"))?;
        let folder_name = meta.folder.as_deref().unwrap_or(name);
        let (folder_name, rows) = table
            .get_key_value(folder_name)
            .ok_or_else(|| format!("{file_name}: the table has no rows for {folder_name}"))?;
        let (kind, cid_profile) = (meta.kind.clone(), meta.cid_profile);
        let (manifest, folder) =
            manifest_for(folder_name, meta, rows, &pinned).map_err(|e| format!("{file_name}: {e}"))?;
        used.entry(folder_name).or_default().extend(manifest.files.iter().map(|f| f.path.clone()));
        let bytes = manifest.to_bytes()?;
        if bytes.len() > MAX_DOC_BYTES {
            return Err(format!("{file_name}: the manifest has {} bytes, more than one 1 MiB block", bytes.len()));
        }
        let cid = raw_cid(&bytes);
        entries.push(IndexEntry {
            name: name.to_string(),
            kind,
            files_cid: folder,
            cid_profile,
            manifest_cid: cid.clone(),
            manifest_sha256: sha256_hex(&bytes),
            inputs: manifest.inputs.clone(),
            outputs: manifest.outputs.clone(),
            engines: manifest.engines.clone(),
            license_class: manifest.license.class.clone(),
            conditions: manifest.license.conditions.bits,
            total_bytes: manifest.total_bytes(),
        });
        manifests.push(BuiltManifest { name: name.to_string(), bytes, cid });
    }
    for (folder, paths) in &used {
        if let Some(left) = table[*folder].files.keys().filter(|p| !paths.contains(*p)).min() {
            return Err(format!("the table lists {folder}/{left}, which no metadata file does"));
        }
    }
    let index = Index { schema: INDEX_SCHEMA.into(), models: entries };
    index.check()?;
    let index_bytes = index.to_bytes()?;
    if index_bytes.len() > MAX_DOC_BYTES {
        return Err(format!("the index has {} bytes, more than one 1 MiB block", index_bytes.len()));
    }
    let index_cid = raw_cid(&index_bytes);
    let skipped = table.keys().filter(|m| !used.contains_key(m.as_str())).cloned().collect();
    Ok(Built { manifests, index, index_bytes, index_cid, skipped })
}

/// The manifest for one model whose files are in the table's folder
/// `folder_name`, and that folder's CID. `pinned` holds the SHA-256 of
/// every file in the table.
fn manifest_for(
    folder_name: &str,
    meta: Meta,
    rows: &Rows,
    pinned: &HashSet<&str>,
) -> Result<(Manifest, String), String> {
    let folder = rows.folder.clone().ok_or_else(|| format!("the table has no {FOLDER_ROW} row for {folder_name}"))?;
    if !super::KINDS.contains(&meta.kind.as_str()) {
        return Err(format!("the kind {:?} is not one of {:?}", meta.kind, super::KINDS));
    }
    if !(1..=2).contains(&meta.cid_profile) {
        return Err(format!("cid_profile {} is not 1 or 2", meta.cid_profile));
    }
    let mut files = Vec::with_capacity(meta.file.len());
    let mut file_roles = BTreeMap::new();
    for f in &meta.file {
        let row =
            rows.files.get(&f.path).ok_or_else(|| format!("the table has no row for {folder_name}/{}", f.path))?;
        if let Some(role) = &f.engine_role {
            file_roles.insert(f.path.clone(), role.clone());
        }
        files.push(ManifestFile {
            path: f.path.clone(),
            role: f.role.clone(),
            bytes: row.bytes,
            sha256: row.sha256.clone(),
            cid: row.cid.clone(),
            git_sha1: f.git_sha1.clone(),
            source: file_source(f, meta.source.as_ref())?,
        });
    }
    let conversion = match meta.conversion {
        Some(c) => {
            for sha in &c.inputs {
                if !pinned.contains(sha.as_str()) {
                    return Err(format!("conversion.inputs names {sha}, which is the SHA-256 of no file in the table"));
                }
            }
            Some(Conversion { tool: c.tool, tool_commit: c.tool_commit, command: c.command, inputs: c.inputs })
        }
        None => None,
    };
    let mut bits = 0u32;
    for b in &meta.license.conditions {
        if *b as usize >= super::CONDITIONS.len() {
            return Err(format!("conditions bit {b} is reserved"));
        }
        bits |= 1 << b;
    }
    let text = files.iter().find(|f| f.role == "license");
    let l = meta.license;
    let license = License {
        spdx: l.spdx,
        name: l.name,
        class: l.class,
        url: l.url,
        text_sha256: text.map(|f| f.sha256.clone()),
        text_cid: text.map(|f| f.cid.clone()),
        conditions: Conditions {
            bits,
            limits: l
                .limits
                .into_iter()
                .map(|m| Limit {
                    kind: m.kind,
                    amount: m.amount,
                    unit: m.unit,
                    period: m.period,
                    scope: m.scope,
                    consequence: m.consequence,
                })
                .collect(),
            territories: l.territories.map(|t| Territories { excluded: t.excluded, applies_to: t.applies_to }),
            display: l.display.map(|d| Display { text: d.text, when: d.when }),
            notify: None,
            use_restrictions_sha256: None,
            applies_to: APPLIES_TO.into(),
            summary: l.summary.unwrap_or_else(|| conditions_summary(bits)),
        },
    };
    let runtime = Runtime {
        engines: vec![RuntimeEngine {
            engine: meta.runtime.engine.clone(),
            min_version: meta.runtime.min_version,
            args: meta.runtime.args,
            file_roles,
        }],
        requires_model_code: meta.runtime.requires_model_code,
    };
    let manifest = Manifest {
        schema: MANIFEST_SCHEMA.into(),
        name: meta.name,
        publisher: meta.publisher,
        family: meta.family,
        version: meta.version,
        release_date: meta.release_date,
        architecture: meta.architecture,
        parameters: meta.parameters,
        context_length: meta.context_length,
        languages: meta.languages,
        inputs: meta.inputs,
        outputs: meta.outputs,
        engines: vec![meta.runtime.engine],
        format: meta.format,
        quantization: meta.quantization,
        files,
        conversion,
        license,
        runtime,
    };
    manifest.check()?;
    Ok((manifest, folder))
}

/// Where `f` came from: the model's `[source]`, the repository and
/// revision the file names on the same host, or nowhere.
fn file_source(f: &MetaFile, model: Option<&MetaSource>) -> Result<Option<FileSource>, String> {
    let path = f.source_path.clone().unwrap_or_else(|| f.path.clone());
    let named = f.source_repo.is_some() || f.source_revision.is_some() || f.source_path.is_some();
    if f.no_source {
        return match named {
            true => Err(format!("{} has no_source, and names a source too", f.path)),
            false => Ok(None),
        };
    }
    let Some(s) = model else {
        return match named {
            true => Err(format!("{} names a source, and the model has no [source] to name its host", f.path)),
            false => Ok(None),
        };
    };
    let (repo, revision) = match (&f.source_repo, &f.source_revision) {
        (None, None) => (s.repo.clone(), s.revision.clone()),
        (Some(repo), Some(revision)) => (repo.clone(), revision.clone()),
        _ => return Err(format!("{} gives one of source_repo and source_revision without the other", f.path)),
    };
    Ok(Some(FileSource { host: s.host.clone(), repo, revision, path }))
}
