//! The interim model registry: until the 6529 chain carries registry
//! entries, models are named, found and fetched by CID on IPFS.
//!
//! Each model has a manifest, canonical JSON of schema
//! `6529.ai.manifest.v2` (specification section 3.2), that lists its files
//! by path, role, size, SHA-256 and CID, with its license and how to run
//! it. An index, canonical JSON of schema `6529.ai.registry-index.v1`,
//! lists the models: each one's name, its folder's CID, its manifest's CID
//! and SHA-256, and what it reads and produces. A provider configures the
//! index's CID.
//!
//! The index and every manifest must each fit in one raw IPFS block of at
//! most 1 MiB, so its CID is the SHA-256 of its bytes. A reader then checks
//! the index against the CID it was given, each manifest against the index,
//! and each file against its manifest. The trust stops at whoever wrote the
//! index: it decides which models and files exist.

mod build;
pub mod canonical;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::str::FromStr;

use ai_types::{Engine, Modality, ModelDescriptor, ModelFile};
use cid::Cid;
use multihash::Multihash;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use build::{build, Built, BuiltManifest};
pub use canonical::{canonical, to_canonical};

use crate::catalog::{check_roles, folder_key, is_safe_file_name, is_safe_id, CatalogEntry, EXTRA_ROLE};
use crate::fetch::hex;

pub const MANIFEST_SCHEMA: &str = "6529.ai.manifest.v2";
pub const INDEX_SCHEMA: &str = "6529.ai.registry-index.v1";

/// The most bytes an index or a manifest may have: one raw IPFS block, as
/// Kubo makes one with 1 MiB chunks.
pub const MAX_DOC_BYTES: usize = 1 << 20;

/// The multicodec of a raw block.
const RAW: u64 = 0x55;
/// The multicodec of a dag-pb block, a UnixFS file or folder's root.
const DAG_PB: u64 = 0x70;
/// The multihash code of SHA2-256.
const SHA2_256: u64 = 0x12;

/// The names of the `inputs` bits, in bit order (section 3.2).
pub const INPUTS: &[&str] = &["text", "image", "audio", "video"];
/// The names of the `outputs` bits, in bit order.
pub const OUTPUTS: &[&str] = &[
    "text",
    "embedding",
    "relevance-score",
    "image",
    "speech",
    "audio",
    "video",
    "3d-object",
    "robot-actions",
    "labels",
];
/// The names of the `engines` bits, in bit order.
pub const ENGINES: &[&str] =
    &["llama.cpp", "mlx", "vllm", "sglang", "stable-diffusion.cpp", "whisper.cpp", "intref", "upstream", "pytorch"];
/// `licenseClass` 1 to 4, by name.
pub const LICENSE_CLASSES: &[&str] = &["permissive", "conditional", "non-commercial", "closed"];
/// `kind` 1 and 2, by name.
pub const KINDS: &[&str] = &["model", "agent-image"];
/// Registry models whose engine, in the build pins/engines.tsv names,
/// aborts as it starts them, with why: `serving` refuses them, so the page
/// says "Can't run here" instead of "Restarting" forever. Each was seen in a
/// log. A new engine pin looks at each again.
pub const ENGINE_ABORTS: &[(&str, &str)] = &[(
    "nemotron-3-nano-omni-30b",
    // A tester's Mac, 17 Nov 2026: GGML_ASSERT in ggml_view_3d, from
    // clip_graph_parakeet::build, as mtmd_get_memory_usage warms up the
    // projector, every start. The projector holds the audio encoder too.
    "its engine, llama.cpp b12110, stops with an error while it sets up the model's image and audio encoder, so it can't start in this release",
)];
/// Registry speech models that llama-server, in the build pins/engines.tsv
/// names, loads but can't speak through the service's speech route, with
/// why: `serving` refuses them. Each was tried on AWS on 5 December 2026.
pub const SPEECH_REFUSALS: &[(&str, &str)] = &[
    (
        "chatterbox",
        "its engine, llama.cpp b12110, answers each request for it with \"failed to process TTS prompt\": the \
         model needs a second sequence for its guidance, which llama-server doesn't run",
    ),
    (
        "qwen3-tts-1.7b-base",
        "it has no voice of its own: without a recording of a speaker, which the speech route doesn't take, it \
         speaks each request in a voice it picks at random",
    ),
];
/// What each file is for (`files[].role`).
pub const FILE_ROLES: &[&str] = &[
    "weights",
    "projector",
    "text-encoder",
    "vae",
    "tokenizer",
    "config",
    "chat-template",
    "license",
    "notice",
    "model-card",
    "conditions",
    "extra",
];
/// Each `conditions` bit in plain words, in bit order, as section 3.2's
/// table gives them.
pub const CONDITIONS: &[&str] = &[
    "Every copy carries the license and the model's notices",
    "Use restrictions travel with the model as binding terms on its users",
    "A name or \"Built with ...\" is shown in the product, always or above a limit",
    "A Model-as-a-Service business needs the publisher's license first, at any size",
    "A Model-as-a-Service business above a revenue limit needs an agreement or a review",
    "No rights, or no commercial rights, above a revenue limit",
    "No commercial rights above a funding limit",
    "A separate license above a number of monthly active users",
    "Territories where the license doesn't apply",
    "Commercial use needs a notice to the publisher, or its written authorization above a limit",
    "The base grant is non-commercial, and commercial use has terms of its own",
    "No use by anyone who offers a competing product",
    "Rights end if the model's safety guardrails are removed without a substitute",
    "A list of prohibited uses",
    "The publisher can change the terms later",
];
/// `license.conditions.appliesTo`, always.
pub const APPLIES_TO: &str = "each provider that serves or pins the model";
/// The `conditions` bit for territories where the license doesn't apply.
pub const TERRITORIES_BIT: u32 = 1 << 8;

/// The registry's list of models.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Index {
    pub schema: String,
    /// By name.
    pub models: Vec<IndexEntry>,
}

/// One model in the index: what a provider needs to choose it, and the
/// manifest's CID and SHA-256 to fetch and check the rest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IndexEntry {
    /// The registry's name for it, which `[[serve]]` and the API use.
    pub name: String,
    /// "model", or "agent-image" for a root filesystem for sessions.
    pub kind: String,
    /// The CIDv1 of the model's folder, which holds every file the
    /// manifest lists.
    pub files_cid: String,
    /// How the files' CIDs were made: 1 `unixfs-v1-2025`, 2 Kubo's
    /// defaults with 1 MiB chunks (section 3.2).
    pub cid_profile: u8,
    pub manifest_cid: String,
    /// SHA-256 of the manifest's bytes, lowercase hex.
    pub manifest_sha256: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub engines: Vec<String>,
    pub license_class: String,
    /// The `conditions` bitmask.
    pub conditions: u32,
    /// The files' sizes together.
    pub total_bytes: u64,
}

/// A model's manifest, `6529.ai.manifest.v2`. The fields left out are
/// optional in the schema, and the registry leaves out what its sources
/// don't say.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub schema: String,
    /// What the model is, as its publisher names it.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Parameters>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_length: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<String>,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub engines: Vec<String>,
    /// "GGUF", "safetensors" or "GGML".
    pub format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantization: Option<String>,
    /// In the order `filesRoot` uses.
    pub files: Vec<ManifestFile>,
    /// For files this project made from others, such as a GGUF converted
    /// from the safetensors files beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversion: Option<Conversion>,
    pub license: License,
    pub runtime: Runtime,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Parameters {
    pub total: u64,
    /// Differs from `total` for a mixture of experts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestFile {
    /// The file's name in the model's folder.
    pub path: String,
    /// One of [`FILE_ROLES`].
    pub role: String,
    pub bytes: u64,
    pub sha256: String,
    pub cid: String,
    /// The git blob SHA-1, where the host published no SHA-256.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<FileSource>,
}

/// Where a file came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileSource {
    /// Such as "huggingface.co".
    pub host: String,
    pub repo: String,
    /// The full commit.
    pub revision: String,
    pub path: String,
}

/// How this project made some of a model's files (section 3.2): the tool,
/// its commit and the command, and the inputs by SHA-256, so anyone can run
/// the same conversion on the same inputs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Conversion {
    /// The program, such as llama.cpp's `convert_hf_to_gguf.py`.
    pub tool: String,
    /// The full commit of the tool's source.
    pub tool_commit: String,
    pub command: String,
    /// The SHA-256 of each file the tool read, lowercase hex.
    pub inputs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct License {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spdx: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// One of [`LICENSE_CLASSES`].
    pub class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The license file's SHA-256 and CID, when the folder holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_cid: Option<String>,
    pub conditions: Conditions,
}

/// What the license asks of a provider.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Conditions {
    /// The bitmask; [`CONDITIONS`] names each bit.
    pub bits: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<Limit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub territories: Option<Territories>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<Display>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<Notify>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_restrictions_sha256: Option<String>,
    /// Always [`APPLIES_TO`].
    pub applies_to: String,
    /// The conditions in plain words, for a person deciding whether to
    /// serve the model.
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Limit {
    /// "revenue", "funding" or "monthlyActiveUsers".
    pub kind: String,
    pub amount: u64,
    /// "USD" or "users".
    pub unit: String,
    pub period: String,
    pub scope: String,
    pub consequence: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Territories {
    /// ISO 3166-1 alpha-2 codes, and "EU" for the European Union.
    pub excluded: Vec<String>,
    /// "serve", "pin" or both.
    pub applies_to: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Display {
    /// The exact words, such as "Built with MiniMax M3".
    pub text: String,
    pub when: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Notify {
    /// Where the notice goes.
    pub to: String,
    pub subject: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Runtime {
    pub engines: Vec<RuntimeEngine>,
    pub requires_model_code: bool,
}

/// One engine that runs the model, and how.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeEngine {
    /// One of [`ENGINES`].
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_version: Option<String>,
    /// Flags that belong to the model, such as the steps a distilled
    /// image model needs.
    #[serde(default)]
    pub args: Vec<String>,
    /// The engine's role for each file it loads, by path, such as "model"
    /// for the first shard llama.cpp opens. A file left out is kept in the
    /// folder and passed to no engine.
    pub file_roles: BTreeMap<String, String>,
}

/// The links a dag-pb node holds under `cidProfile` (section 3.2): 1,024
/// for 1 `unixfs-v1-2025`, 174 for 2, Kubo's defaults. Both profiles also
/// take CIDv1, raw leaves, SHA2-256 and 1 MiB chunks, so for a file this
/// is all that differs between them. `None` for a profile the
/// specification doesn't define.
pub fn file_max_links(cid_profile: u8) -> Option<u32> {
    match cid_profile {
        1 => Some(1024),
        2 => Some(174),
        _ => None,
    }
}

/// SHA-256 of `bytes`, lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// The CIDv1 of `bytes` as one raw block hashed with SHA2-256: the CID
/// Kubo gives a file of at most 1 MiB that it adds with raw leaves.
pub fn raw_cid(bytes: &[u8]) -> String {
    raw_cid_of(&Sha256::digest(bytes)).expect("a SHA-256 digest has 32 bytes")
}

/// The raw-block CID for a SHA-256 given as 64 hex digits.
pub fn raw_cid_of_sha256(sha256: &str) -> Result<String, String> {
    let digest = unhex32(sha256).ok_or_else(|| format!("{sha256:?} is not 64 hex digits"))?;
    raw_cid_of(&digest)
}

fn raw_cid_of(digest: &[u8]) -> Result<String, String> {
    let mh = Multihash::<64>::wrap(SHA2_256, digest).map_err(|e| e.to_string())?;
    Ok(Cid::new_v1(RAW, mh).to_string())
}

fn unhex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, pair) in text.as_bytes().chunks(2).enumerate() {
        let s = std::str::from_utf8(pair).ok()?;
        if !s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
            return None;
        }
        out[i] = u8::from_str_radix(s, 16).ok()?;
    }
    Some(out)
}

/// Checks that `text` is a CIDv1 of a raw or dag-pb block hashed with
/// SHA2-256, in its usual base32 form, and returns it parsed.
pub fn check_cid(text: &str) -> Result<Cid, String> {
    let cid = Cid::from_str(text).map_err(|e| format!("{text:?} is not a CID: {e}"))?;
    if cid.version() != cid::Version::V1 || cid.to_string() != text {
        return Err(format!("{text} is not a CIDv1 in base32"));
    }
    if cid.hash().code() != SHA2_256 || cid.hash().size() != 32 {
        return Err(format!("{text} is not hashed with SHA2-256"));
    }
    if cid.codec() != RAW && cid.codec() != DAG_PB {
        return Err(format!("{text} is neither a raw nor a dag-pb block"));
    }
    Ok(cid)
}

/// Whether `bytes` are the one raw block `cid` names.
fn is_raw_block_of(cid: &str, bytes: &[u8]) -> bool {
    raw_cid(bytes) == cid
}

fn check_sha256(what: &str, text: &str) -> Result<(), String> {
    unhex32(text).map(|_| ()).ok_or_else(|| format!("{what}: {text:?} is not a SHA-256 in 64 lowercase hex digits"))
}

/// Checks each name against `table`, refusing repeats.
fn check_names(what: &str, names: &[String], table: &[&str]) -> Result<(), String> {
    let mut seen = HashSet::new();
    for n in names {
        if !table.contains(&n.as_str()) {
            return Err(format!("{what}: {n:?} is not one of {table:?}"));
        }
        if !seen.insert(n) {
            return Err(format!("{what}: {n} is listed twice"));
        }
    }
    Ok(())
}

/// The bitmask of `names`, each of which is in `table`.
pub fn mask(names: &[String], table: &[&str]) -> u32 {
    names.iter().filter_map(|n| table.iter().position(|t| t == n)).fold(0, |m, i| m | (1 << i))
}

/// The plain-words summary of a `conditions` bitmask: each bit's sentence.
pub fn conditions_summary(bits: u32) -> String {
    let sentences: Vec<String> =
        CONDITIONS.iter().enumerate().filter(|(i, _)| bits & (1 << i) != 0).map(|(_, s)| format!("{s}.")).collect();
    if sentences.is_empty() {
        "The license sets no conditions.".into()
    } else {
        sentences.join(" ")
    }
}

impl Index {
    /// Reads an index from its bytes. With `cid`, the bytes must be the one
    /// raw block that CID names; without one, the caller vouches for them,
    /// as for a file the config names.
    pub fn parse(bytes: &[u8], cid: Option<&str>) -> Result<Index, String> {
        if bytes.len() > MAX_DOC_BYTES {
            return Err(format!("the index has {} bytes, more than the {MAX_DOC_BYTES} one block holds", bytes.len()));
        }
        if let Some(cid) = cid {
            if !is_raw_block_of(cid, bytes) {
                return Err(format!("the bytes that came for the index {cid} do not hash to that CID"));
            }
        }
        let index: Index = serde_json::from_slice(bytes).map_err(|e| format!("the index is not readable: {e}"))?;
        if index.schema != INDEX_SCHEMA {
            return Err(format!("the index's schema is {:?}, not {INDEX_SCHEMA}", index.schema));
        }
        index.check()?;
        Ok(index)
    }

    /// Checks every entry, that no name is listed twice, and that names
    /// for one manifest say the same of it.
    pub fn check(&self) -> Result<(), String> {
        let mut seen = HashSet::new();
        let mut by_manifest: HashMap<&str, &IndexEntry> = HashMap::new();
        for e in &self.models {
            e.check()?;
            if !seen.insert(e.name.as_str()) {
                return Err(format!("the index lists {} twice", e.name));
            }
            match by_manifest.get(e.manifest_cid.as_str()) {
                Some(first) => {
                    if let Some(what) = first.differs_from(e) {
                        return Err(format!(
                            "{} and {} name one manifest, and the index says different {what} for them",
                            first.name, e.name
                        ));
                    }
                }
                None => {
                    by_manifest.insert(&e.manifest_cid, e);
                }
            }
        }
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&IndexEntry> {
        self.models.iter().find(|m| m.name == name)
    }

    /// The index as canonical JSON.
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        Ok(to_canonical(self)?.into_bytes())
    }
}

impl IndexEntry {
    pub fn check(&self) -> Result<(), String> {
        let name = &self.name;
        if !is_safe_id(name) {
            return Err(format!(
                "{name:?} is not a usable model name: use letters, digits and . _ - : @, up to 128 characters"
            ));
        }
        let err = |e: String| format!("{name}: {e}");
        if !KINDS.contains(&self.kind.as_str()) {
            return Err(err(format!("the kind {:?} is not one of {KINDS:?}", self.kind)));
        }
        check_cid(&self.files_cid).map_err(err)?;
        check_cid(&self.manifest_cid).map_err(err)?;
        check_sha256("the manifest's SHA-256", &self.manifest_sha256).map_err(err)?;
        if raw_cid_of_sha256(&self.manifest_sha256).ok().as_deref() != Some(self.manifest_cid.as_str()) {
            return Err(err("the manifest's CID is not the raw block of its SHA-256".into()));
        }
        if !(1..=2).contains(&self.cid_profile) {
            return Err(err(format!("cidProfile {} is not 1 or 2", self.cid_profile)));
        }
        check_names("inputs", &self.inputs, INPUTS).map_err(err)?;
        check_names("outputs", &self.outputs, OUTPUTS).map_err(err)?;
        check_names("engines", &self.engines, ENGINES).map_err(err)?;
        if !LICENSE_CLASSES.contains(&self.license_class.as_str()) {
            return Err(err(format!("the license class {:?} is not one of {LICENSE_CLASSES:?}", self.license_class)));
        }
        if self.conditions >> CONDITIONS.len() != 0 {
            return Err(err(format!("conditions {:#x} sets a reserved bit", self.conditions)));
        }
        Ok(())
    }

    /// What `other`, an entry for the same manifest, says differently of
    /// it, if anything: everything but the name must match.
    fn differs_from(&self, other: &IndexEntry) -> Option<&'static str> {
        [
            (self.kind != other.kind, "kinds"),
            (self.files_cid != other.files_cid, "files' CIDs"),
            (self.cid_profile != other.cid_profile, "CID profiles"),
            (self.manifest_sha256 != other.manifest_sha256, "manifest SHA-256s"),
            (self.inputs != other.inputs, "inputs"),
            (self.outputs != other.outputs, "outputs"),
            (self.engines != other.engines, "engines"),
            (self.license_class != other.license_class, "license classes"),
            (self.conditions != other.conditions, "conditions"),
            (self.total_bytes != other.total_bytes, "total sizes"),
        ]
        .into_iter()
        .find_map(|(differs, what)| differs.then_some(what))
    }

    /// Whether the model produces `output`.
    pub fn produces(&self, output: &str) -> bool {
        self.outputs.iter().any(|o| o == output)
    }

    /// The engine and the API route this service would serve the model
    /// with, read from the index alone, or why it serves none. The
    /// manifest has the last word on the files and their roles, so a model
    /// this passes can still fail once its manifest is read.
    pub fn serving(&self) -> Result<(Engine, Modality), String> {
        if let Some((_, why)) = ENGINE_ABORTS.iter().chain(SPEECH_REFUSALS).find(|(name, _)| *name == self.name) {
            return Err((*why).to_string());
        }
        let engine = prefer_not_mlx(self.engines.iter().filter_map(|e| engine_of(e)))
            .ok_or_else(|| format!("it runs on {}, which this service doesn't run", self.engines.join(", ")))?;
        let modality = modality_of(&self.inputs, &self.outputs).ok_or_else(|| match self.outputs.as_slice() {
            [] => "this service has no route for what it makes".to_string(),
            [one] => format!("this service has no route for {one}"),
            [rest @ .., last] => format!("this service has no route for {} and {last}", rest.join(", ")),
        })?;
        Ok((engine, modality))
    }
}

impl Manifest {
    /// Reads `entry`'s manifest from its bytes, which must be the raw
    /// block of `entry.manifest_cid`, hash to `entry.manifest_sha256`, be
    /// canonical JSON, and agree with the entry.
    pub fn parse(bytes: &[u8], entry: &IndexEntry) -> Result<Manifest, String> {
        let name = &entry.name;
        if bytes.len() > MAX_DOC_BYTES {
            return Err(format!("{name}: the manifest has {} bytes, more than one block holds", bytes.len()));
        }
        let sha = sha256_hex(bytes);
        if sha != entry.manifest_sha256 {
            return Err(format!(
                "{name}: the manifest that came has SHA-256 {sha}, and the index says {}",
                entry.manifest_sha256
            ));
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("{name}: the manifest is not JSON: {e}"))?;
        if canonical(&value)?.as_bytes() != bytes {
            return Err(format!("{name}: the manifest is not canonical JSON (RFC 8785)"));
        }
        let manifest: Manifest =
            serde_json::from_value(value).map_err(|e| format!("{name}: the manifest is not readable: {e}"))?;
        manifest.check().map_err(|e| format!("{name}: {e}"))?;
        manifest.agrees_with(entry).map_err(|e| format!("{name}: {e}"))?;
        Ok(manifest)
    }

    /// The manifest as canonical JSON.
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        Ok(to_canonical(self)?.into_bytes())
    }

    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.bytes).sum()
    }

    /// Checks the manifest on its own.
    pub fn check(&self) -> Result<(), String> {
        if self.schema != MANIFEST_SCHEMA {
            return Err(format!("the manifest's schema is {:?}, not {MANIFEST_SCHEMA}", self.schema));
        }
        if self.name.trim().is_empty() {
            return Err("the manifest has no name".into());
        }
        check_names("inputs", &self.inputs, INPUTS)?;
        check_names("outputs", &self.outputs, OUTPUTS)?;
        check_names("engines", &self.engines, ENGINES)?;
        if self.files.is_empty() {
            return Err("the manifest lists no file".into());
        }
        let mut paths = HashSet::new();
        let mut keys = HashSet::new();
        for f in &self.files {
            if !is_safe_file_name(&f.path) {
                return Err(format!("{:?} is not a plain file name", f.path));
            }
            paths.insert(f.path.as_str());
            if !keys.insert(folder_key(&f.path)) {
                return Err(format!("the file {} is listed twice, in one case or another", f.path));
            }
            if !FILE_ROLES.contains(&f.role.as_str()) {
                return Err(format!("the role {:?} of {} is not one of {FILE_ROLES:?}", f.role, f.path));
            }
            if f.bytes == 0 {
                return Err(format!("the size of {} is zero", f.path));
            }
            check_sha256(&f.path, &f.sha256)?;
            check_cid(&f.cid).map_err(|e| format!("{}: {e}", f.path))?;
            if f.bytes <= MAX_DOC_BYTES as u64 && raw_cid_of_sha256(&f.sha256)? != f.cid {
                return Err(format!("{}: a file of at most 1 MiB has the CID of its raw block, not {}", f.path, f.cid));
            }
        }
        if let Some(c) = &self.conversion {
            if c.tool.trim().is_empty() || c.command.trim().is_empty() {
                return Err("conversion needs a tool and a command".into());
            }
            if c.tool_commit.len() != 40 || !c.tool_commit.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(format!("conversion.toolCommit {:?} is not a full commit of 40 hex digits", c.tool_commit));
            }
            if c.inputs.is_empty() {
                return Err("conversion lists no input".into());
            }
            for i in &c.inputs {
                check_sha256("conversion.inputs", i)?;
            }
        }
        let l = &self.license;
        if l.spdx.is_none() && l.name.is_none() {
            return Err("the license has neither an SPDX identifier nor a name".into());
        }
        if !LICENSE_CLASSES.contains(&l.class.as_str()) {
            return Err(format!("the license class {:?} is not one of {LICENSE_CLASSES:?}", l.class));
        }
        if l.conditions.bits >> CONDITIONS.len() != 0 {
            return Err(format!("conditions {:#x} sets a reserved bit", l.conditions.bits));
        }
        if l.conditions.applies_to != APPLIES_TO {
            return Err(format!("license.conditions.appliesTo must be {APPLIES_TO:?}"));
        }
        // Bit 8 says the license has territories, and `territories` lists
        // them; a provider checks the list before it pins or serves.
        let bit = l.conditions.bits & TERRITORIES_BIT != 0;
        match &l.conditions.territories {
            Some(t) if bit => crate::territory::check_territories(t)?,
            None if !bit => {}
            Some(_) => return Err("license.conditions.territories needs conditions bit 8".into()),
            None => return Err("conditions bit 8 needs license.conditions.territories".into()),
        }
        if l.conditions.summary.trim().is_empty() {
            return Err("license.conditions.summary is empty".into());
        }
        if self.runtime.engines.is_empty() {
            return Err("runtime.engines lists no engine".into());
        }
        for r in &self.runtime.engines {
            if !self.engines.contains(&r.engine) {
                return Err(format!("runtime.engines names {}, which engines does not list", r.engine));
            }
            for path in r.file_roles.keys() {
                if !paths.contains(path.as_str()) {
                    return Err(format!("{}'s fileRoles names {path}, which files does not list", r.engine));
                }
            }
        }
        Ok(())
    }

    /// Checks that the index entry says what the manifest says.
    pub fn agrees_with(&self, entry: &IndexEntry) -> Result<(), String> {
        let differ = |what: &str| Err(format!("the index and the manifest differ on {what}"));
        if self.inputs != entry.inputs {
            return differ("inputs");
        }
        if self.outputs != entry.outputs {
            return differ("outputs");
        }
        if self.engines != entry.engines {
            return differ("engines");
        }
        if self.license.class != entry.license_class {
            return differ("the license class");
        }
        if self.license.conditions.bits != entry.conditions {
            return differ("the conditions");
        }
        if self.total_bytes() != entry.total_bytes {
            return differ("the total size");
        }
        Ok(())
    }

    /// The catalog entry the service serves the model from: the first
    /// engine in `runtime.engines` that the service knows, the files with
    /// that engine's roles, and `urls` for each file's CID. `name` becomes
    /// the model's ID.
    pub fn to_catalog_entry(&self, name: &str, urls: impl Fn(&str) -> Vec<String>) -> Result<CatalogEntry, String> {
        let known = self.runtime.engines.iter().filter_map(|r| engine_of(&r.engine).map(|e| (r, e)));
        let (runtime, engine) =
            known.clone().find(|(_, e)| *e != Engine::Mlx).or_else(|| known.clone().next()).ok_or_else(|| {
                format!("{name} runs on {}, and this service runs none of them", self.engines.join(", "))
            })?;
        let modality = self.modality().ok_or_else(|| {
            format!(
                "{name} reads {} and produces {}, which no route of this service serves",
                self.inputs.join(", "),
                self.outputs.join(", ")
            )
        })?;
        let mut files = Vec::with_capacity(self.files.len());
        for f in &self.files {
            let mut found = urls(&f.cid).into_iter();
            let url = found.next().unwrap_or_default();
            // A llama.cpp text-to-speech model's projector holds its voice
            // encoder, code predictor and vocoder: llama-server's --mmproj.
            // The manifests made before speech was served name no engine
            // role for it.
            let speech = engine == Engine::LlamaCpp && modality == Modality::TextToSpeech && f.role == "projector";
            let role = match runtime.file_roles.get(&f.path) {
                Some(r) => r.clone(),
                None if speech => crate::catalog::SPEECH_ROLE.to_string(),
                None => EXTRA_ROLE.to_string(),
            };
            files.push(ModelFile {
                name: f.path.clone(),
                url,
                mirrors: found.collect(),
                sha256: f.sha256.clone(),
                bytes: f.bytes,
                role,
            });
        }
        check_roles(engine, modality, &files).map_err(|e| format!("{name}: {e}"))?;
        check_args(engine, &runtime.args).map_err(|e| format!("{name}: {e}"))?;
        if matches!(engine, Engine::Vllm | Engine::Mlx) && self.runtime.requires_model_code {
            return Err(format!(
                "{name} needs code from its own folder to run, and the service never starts {} with \
                 --trust-remote-code",
                engine_name(engine)
            ));
        }
        // llama.cpp's projector role also carries audio encoders, so only a
        // model that reads images gets the vision capability. vLLM reads
        // images through the model's own weights.
        let mut capabilities = Vec::new();
        let images = self.inputs.iter().any(|i| i == "image");
        if images && (engine == Engine::Vllm || files.iter().any(|f| f.role == "vision")) {
            capabilities.push("vision".to_string());
        }
        let license = self.license.spdx.clone().or_else(|| self.license.name.clone()).unwrap_or_default();
        let model = ModelDescriptor { id: name.to_string(), engine, modality, license, files };
        Ok(CatalogEntry { model, args: runtime.args.clone(), upstream: None, capabilities })
    }

    /// The API routes the model answers: what it produces decides.
    fn modality(&self) -> Option<Modality> {
        modality_of(&self.inputs, &self.outputs)
    }
}

/// The API route that serves a model which reads `inputs` and makes
/// `outputs`, or None when no route does.
fn modality_of(inputs: &[String], outputs: &[String]) -> Option<Modality> {
    let reads = |x: &str| inputs.iter().any(|i| i == x);
    let makes = |x: &str| outputs.iter().any(|o| o == x);
    if makes("embedding") {
        Some(Modality::Embeddings)
    } else if makes("image") {
        Some(Modality::Image)
    } else if makes("text") && reads("audio") && !reads("text") {
        Some(Modality::SpeechToText)
    } else if makes("text") && reads("text") {
        Some(Modality::Chat)
    } else if makes("speech") && reads("text") {
        Some(Modality::TextToSpeech)
    } else {
        None
    }
}

/// The engine an entry runs on when it names several: the first that isn't
/// MLX, which runs on a Mac alone and was no faster there for one chat
/// (docs/benchmarks.md), else MLX.
fn prefer_not_mlx(engines: impl Iterator<Item = Engine> + Clone) -> Option<Engine> {
    engines.clone().find(|e| *e != Engine::Mlx).or_else(|| engines.clone().next())
}

/// The service's engine for a registry engine name. MLX runs on a Mac
/// alone; elsewhere the service refuses to start it, and its models list
/// and fetch but don't serve.
fn engine_of(name: &str) -> Option<Engine> {
    match name {
        "llama.cpp" => Some(Engine::LlamaCpp),
        "whisper.cpp" => Some(Engine::WhisperCpp),
        "stable-diffusion.cpp" => Some(Engine::StableDiffusionCpp),
        "mlx" => Some(Engine::Mlx),
        "vllm" => Some(Engine::Vllm),
        _ => None,
    }
}

/// What follows a flag a registry manifest may pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArgValue {
    /// Nothing: the flag stands alone.
    Bare,
    /// A whole number of at most 9 digits, such as `9` or `1024`, for a
    /// count or a size.
    Count,
    /// A number of at most 16 characters: digits, or digits, a point and
    /// digits, such as `1` or `0.95`.
    Number,
    /// A name of at most 64 characters: ASCII letters, digits, `_`, `-` and
    /// `.`, starting with a letter or digit, such as `qwen3_coder`.
    Name,
}

/// The flags a registry manifest's `args` may pass each engine, the
/// specification's section 3.2 list. The service sets the address, port,
/// key, model files and load format itself, and a manifest can't change
/// them or let an engine run code from the model's folder, so every other
/// flag is refused. The person's own catalog and config `args` are not
/// checked.
const REGISTRY_ARGS: &[(Engine, &[(&str, ArgValue)])] = &[
    (
        Engine::LlamaCpp,
        &[
            ("--temp", ArgValue::Number),
            ("--top-k", ArgValue::Count),
            ("--top-p", ArgValue::Number),
            ("--min-p", ArgValue::Number),
            ("--repeat-penalty", ArgValue::Number),
        ],
    ),
    (
        Engine::StableDiffusionCpp,
        &[
            ("--steps", ArgValue::Count),
            ("--cfg-scale", ArgValue::Number),
            ("-W", ArgValue::Count),
            ("-H", ArgValue::Count),
            ("--sampling-method", ArgValue::Name),
            ("--scheduler", ArgValue::Name),
        ],
    ),
    (
        Engine::Vllm,
        &[
            ("--enable-auto-tool-choice", ArgValue::Bare),
            ("--tool-call-parser", ArgValue::Name),
            ("--reasoning-parser", ArgValue::Name),
        ],
    ),
];

/// The engine's name in messages.
fn engine_name(engine: Engine) -> &'static str {
    match engine {
        Engine::LlamaCpp => "llama.cpp",
        Engine::WhisperCpp => "whisper.cpp",
        Engine::StableDiffusionCpp => "stable-diffusion.cpp",
        Engine::Mlx => "MLX",
        Engine::Vllm => "vLLM",
        Engine::Upstream => "an upstream",
        Engine::PyTorch => "PyTorch",
    }
}

/// Refuses a manifest's `args` for `engine` unless each flag is on
/// [`REGISTRY_ARGS`]' list for it, with a value of the kind the list
/// gives. The words name the first flag or value refused.
fn check_args(engine: Engine, args: &[String]) -> Result<(), String> {
    let allowed: &[(&str, ArgValue)] =
        REGISTRY_ARGS.iter().find(|(e, _)| *e == engine).map(|(_, flags)| *flags).unwrap_or(&[]);
    let engine = engine_name(engine);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if !arg.starts_with('-') {
            return Err(format!("its args pass {arg:?} to {engine} with no flag before it"));
        }
        let (flag, joined) = match arg.split_once('=') {
            Some((flag, _)) => (flag, true),
            None => (arg.as_str(), false),
        };
        let Some(&(_, kind)) = allowed.iter().find(|(f, _)| *f == flag) else {
            let list: Vec<&str> = allowed.iter().map(|(f, _)| *f).collect();
            return Err(if list.is_empty() {
                format!("a registry entry can't pass {flag} to {engine}, or any other flag")
            } else {
                format!("a registry entry can't pass {flag} to {engine}; it can pass only {}", list.join(", "))
            });
        };
        if joined {
            return Err(format!("its args join {flag} and its value with \"=\"; give them as two args"));
        }
        if kind == ArgValue::Bare {
            continue;
        }
        let Some(value) = args.next() else {
            return Err(format!("its args end with {flag}, which needs a value"));
        };
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let fits = match kind {
            ArgValue::Count => value.len() <= 9 && digits(value),
            ArgValue::Number => {
                value.len() <= 16
                    && match value.split_once('.') {
                        Some((whole, part)) => digits(whole) && digits(part),
                        None => digits(value),
                    }
            }
            ArgValue::Name => {
                value.len() <= 64
                    && value.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            }
            ArgValue::Bare => true,
        };
        if !fits {
            let kind = match kind {
                ArgValue::Count => "a whole number",
                ArgValue::Number => "a number",
                _ => "a name",
            };
            return Err(format!("its args give {flag} {value:?}, and {flag} takes {kind} there"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// Every file of at most 1 MiB in pins/ipfs.tsv has the CID of its raw
    /// block, so the CID this module computes is the one 6529's origin
    /// gave the same bytes.
    #[test]
    fn small_files_in_ipfs_tsv_have_their_raw_block_cid() {
        let tsv = std::fs::read_to_string(root().join("pins/ipfs.tsv")).unwrap();
        let mut checked = 0;
        for line in tsv.lines().skip(1) {
            let col: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
            let Ok(bytes) = col[4].parse::<u64>() else { continue };
            if bytes <= MAX_DOC_BYTES as u64 {
                assert_eq!(raw_cid_of_sha256(col[3]).unwrap(), col[2], "{line}");
                checked += 1;
            }
        }
        assert_eq!(checked, 1124);
    }

    #[test]
    fn each_cid_profile_names_its_links_a_node() {
        assert_eq!(file_max_links(1), Some(1024));
        assert_eq!(file_max_links(2), Some(174));
        assert_eq!(file_max_links(0), None);
        assert_eq!(file_max_links(3), None);
    }

    #[test]
    fn raw_cids_and_checks() {
        assert_eq!(raw_cid(b""), "bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku");
        assert_eq!(raw_cid_of_sha256(&sha256_hex(b"abc")).unwrap(), raw_cid(b"abc"));
        assert!(raw_cid_of_sha256("ABC").is_err());
        assert!(check_cid("bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku").is_ok());
        // CIDv0, an identity hash, and a dag-cbor block.
        for bad in [
            "QmbWqxBEKC3P8tqsKc98xmWNzrzDtRLMiMPL8wBuTGsMnR",
            "bafkqaaa",
            "bafyreigbtj4x7ip5legnfznufuopl4sg4knzc2cof6duas4b3q2fy6swua",
            "not a cid",
        ] {
            assert!(check_cid(bad).is_err(), "{bad}");
        }
    }

    fn metas() -> Vec<(String, String)> {
        let dir = root().join("pins/registry/meta");
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            out.push((name, std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n")));
        }
        out
    }

    fn built() -> Built {
        let tsv = std::fs::read_to_string(root().join("pins/ipfs.tsv")).unwrap();
        build(&tsv, &metas()).unwrap()
    }

    /// The index and manifests under pins/registry are what the build
    /// makes from pins/ipfs.tsv and the metadata files.
    #[test]
    fn the_committed_registry_is_what_the_build_makes() {
        let b = built();
        let dir = root().join("pins/registry");
        let again =
            "run `6529-ai-cli registry build --tsv pins/ipfs.tsv --meta pins/registry/meta --out pins/registry`";
        let committed = std::fs::read(dir.join("index.json")).unwrap_or_default();
        assert!(committed == b.index_bytes, "pins/registry/index.json differs from the build; {again}");
        for m in &b.manifests {
            let committed = std::fs::read(dir.join("manifests").join(format!("{}.json", m.name))).unwrap_or_default();
            assert!(committed == m.bytes, "pins/registry/manifests/{}.json differs from the build; {again}", m.name);
        }
        let mut names: Vec<String> = std::fs::read_dir(dir.join("manifests"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let built: Vec<String> = b.manifests.iter().map(|m| format!("{}.json", m.name)).collect();
        assert_eq!(names, built, "pins/registry/manifests holds a file the build does not make; {again}");
        // A model is left out while its folder is incomplete, since the
        // table gives a model its (directory) row once every file is pinned,
        // or when pins/registry/left-out.tsv names it with the reason.
        let tsv = std::fs::read_to_string(root().join("pins/ipfs.tsv")).unwrap();
        let complete: HashSet<&str> = tsv
            .lines()
            .filter(|l| l.split('\t').nth(1) == Some("(directory)"))
            .filter_map(|l| l.split('\t').next())
            .collect();
        let left_out = left_out();
        let without: Vec<&String> =
            b.skipped.iter().filter(|m| complete.contains(m.as_str()) && !left_out.contains(m.as_str())).collect();
        assert!(without.is_empty(), "no metadata for the complete models {without:?}");
        for m in &left_out {
            assert!(
                complete.contains(m.as_str()) && b.skipped.contains(m),
                "left-out.tsv names {m}, which has no (directory) row or has a metadata file"
            );
        }
        assert_eq!(b.index.models.len(), INDEX_MODELS);
    }

    /// The models pins/registry/left-out.tsv keeps out of the index, each
    /// with a reason.
    fn left_out() -> HashSet<String> {
        let text = std::fs::read_to_string(root().join("pins/registry/left-out.tsv")).unwrap();
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("model\treason"));
        lines
            .map(|l| {
                let (model, reason) = l.split_once('\t').unwrap_or((l, ""));
                assert!(!reason.trim().is_empty(), "left-out.tsv gives {model} no reason");
                model.to_string()
            })
            .collect()
    }

    /// The number of models in pins/registry/index.json.
    const INDEX_MODELS: usize = 297;

    #[test]
    fn a_built_index_and_its_manifests_read_back_and_check() {
        let b = built();
        let index = Index::parse(&b.index_bytes, Some(&b.index_cid)).unwrap();
        assert_eq!(index, b.index);
        for m in &b.manifests {
            let entry = index.get(&m.name).unwrap();
            assert_eq!(entry.manifest_cid, m.cid);
            let manifest = Manifest::parse(&m.bytes, entry).unwrap();
            assert_eq!(manifest.to_bytes().unwrap(), m.bytes);
        }
        let q = index.get("qwen3-4b-gguf").unwrap();
        assert_eq!(q.total_bytes, 2_497_280_256 + 11_544);
        assert_eq!((q.license_class.as_str(), q.conditions, q.cid_profile), ("permissive", 1, 2));
        assert_eq!(q.files_cid, "bafybeigiyp3ywgu7r4d7hhh6wz6a3y2vhi33djfbvmlvw2cgdu2rordkte");
    }

    #[test]
    fn bytes_that_differ_from_their_hashes_are_refused() {
        let b = built();
        let mut wrong = b.index_bytes.clone();
        let at = wrong.len() - 3;
        wrong[at] = b'9';
        let e = Index::parse(&wrong, Some(&b.index_cid)).unwrap_err();
        assert!(e.contains("do not hash to that CID"), "{e}");
        // Without a CID, as from a file the config names, the content is
        // still checked.
        assert!(Index::parse(b"{\"schema\":\"other\",\"models\":[]}", None).is_err());

        let m = &b.manifests[0];
        let entry = b.index.get(&m.name).unwrap();
        let mut bytes = m.bytes.clone();
        bytes[10] ^= 1;
        assert!(Manifest::parse(&bytes, entry).unwrap_err().contains("the index says"));
        // The same manifest, pretty-printed, hashes to something else; and
        // given that hash, it is still refused for not being canonical.
        let value: serde_json::Value = serde_json::from_slice(&m.bytes).unwrap();
        let pretty = serde_json::to_vec_pretty(&value).unwrap();
        let mut entry2 = entry.clone();
        entry2.manifest_sha256 = sha256_hex(&pretty);
        assert!(Manifest::parse(&pretty, &entry2).unwrap_err().contains("not canonical"));
        // An entry that says another size than the manifest.
        let mut entry3 = entry.clone();
        entry3.total_bytes += 1;
        assert!(Manifest::parse(&m.bytes, &entry3).unwrap_err().contains("total size"));
    }

    /// Two names for one manifest are fine while they say the same of it.
    /// A service that read the manifest for one name keeps it by its CID,
    /// so a second name that said another license or size would be shown
    /// with the first one's checked bytes.
    #[test]
    fn names_for_one_manifest_must_say_the_same_of_it() {
        let b = built();
        let mut index = b.index.clone();
        let mut alias = index.models[0].clone();
        alias.name = format!("{}-alias", alias.name);
        index.models.push(alias.clone());
        index.check().unwrap();
        for change in [
            (|e: &mut IndexEntry| e.total_bytes += 1) as fn(&mut IndexEntry),
            |e| e.license_class = if e.license_class == "closed" { "permissive".into() } else { "closed".into() },
            |e| e.conditions ^= 1,
            |e| e.outputs = if e.outputs == ["text"] { vec!["embedding".into()] } else { vec!["text".into()] },
            |e| e.cid_profile = 3 - e.cid_profile,
        ] {
            let mut differs = index.clone();
            change(differs.models.last_mut().unwrap());
            assert_ne!(differs.models.last(), Some(&alias));
            let e = differs.check().unwrap_err();
            assert!(e.contains("name one manifest"), "{e}");
        }
        let mut differs = index.clone();
        differs.models.last_mut().unwrap().total_bytes += 1;
        let bytes = differs.to_bytes().unwrap();
        assert!(Index::parse(&bytes, None).unwrap_err().contains(&alias.name));
    }

    #[test]
    fn territories_go_with_bit_8_and_name_real_codes() {
        let b = built();
        let read = |name: &str| {
            let m = b.manifests.iter().find(|m| m.name == name).unwrap();
            Manifest::parse(&m.bytes, b.index.get(name).unwrap()).unwrap()
        };
        let hunyuan = read("hunyuanocr");
        let t = hunyuan.license.conditions.territories.clone().unwrap();
        assert_eq!(
            (t.excluded, t.applies_to),
            (vec!["EU".into(), "GB".into(), "KR".into()], vec!["serve".into(), "pin".into()])
        );
        let mut no_bit = hunyuan.clone();
        no_bit.license.conditions.bits &= !TERRITORIES_BIT;
        assert!(no_bit.check().unwrap_err().contains("needs conditions bit 8"));
        let mut no_list = hunyuan.clone();
        no_list.license.conditions.territories = None;
        assert!(no_list.check().unwrap_err().contains("needs license.conditions.territories"));
        let mut uk = hunyuan.clone();
        uk.license.conditions.territories.as_mut().unwrap().excluded.push("UK".into());
        assert!(uk.check().unwrap_err().contains("\"UK\""));
        let qwen = read("qwen3-4b-gguf");
        assert!(qwen.license.conditions.territories.is_none() && qwen.license.conditions.bits & TERRITORIES_BIT == 0);
    }

    fn catalog_entry(name: &str) -> CatalogEntry {
        let b = built();
        let m = b.manifests.iter().find(|m| m.name == name).unwrap();
        let manifest = Manifest::parse(&m.bytes, b.index.get(name).unwrap()).unwrap();
        let urls = |cid: &str| vec![format!("https://a.example/ipfs/{cid}"), format!("https://b.example/ipfs/{cid}")];
        manifest.to_catalog_entry(name, urls).unwrap()
    }

    #[test]
    fn manifests_become_catalog_entries_with_engine_roles() {
        let q = catalog_entry("qwen3.8-27b");
        assert_eq!((q.model.engine, q.model.modality), (Engine::LlamaCpp, Modality::Chat));
        assert_eq!(q.capabilities, ["vision"]);
        let roles: Vec<&str> = q.model.files.iter().map(|f| f.role.as_str()).collect();
        assert_eq!(roles, ["model", "vision"]);
        let f = &q.model.files[0];
        assert!(f.url.starts_with("https://a.example/ipfs/bafy"), "{}", f.url);
        assert_eq!(f.mirrors.len(), 1);

        let z = catalog_entry("z-image-turbo");
        assert_eq!((z.model.engine, z.model.modality), (Engine::StableDiffusionCpp, Modality::Image));
        let roles: Vec<&str> = z.model.files.iter().map(|f| f.role.as_str()).collect();
        assert_eq!(roles, ["diffusion-model", "llm", "vae"]);
        assert_eq!(z.args[..2], ["--steps", "9"]);

        let w = catalog_entry("whisper-ggml");
        assert_eq!((w.model.engine, w.model.modality), (Engine::WhisperCpp, Modality::SpeechToText));
        // A text-to-speech model's projector is its speech file, and gives
        // no vision.
        let t = catalog_entry("chatterbox-turbo");
        assert_eq!((t.model.engine, t.model.modality), (Engine::LlamaCpp, Modality::TextToSpeech));
        let roles: Vec<&str> = t.model.files.iter().map(|f| f.role.as_str()).collect();
        assert_eq!(roles, ["model", "speech", EXTRA_ROLE]);
        assert!(t.capabilities.is_empty());
        // A license file is fetched with the model and passed to no engine.
        let g = catalog_entry("qwen3-4b-gguf");
        assert_eq!(g.model.files[1].role, EXTRA_ROLE);
        assert_eq!(g.model.license, "Apache-2.0");
        // An MLX model reads as one, its weights and config as mlx-lm
        // finds them.
        let x = catalog_entry("qwen3-4b-mlx-4bit");
        assert_eq!((x.model.engine, x.model.modality), (Engine::Mlx, Modality::Chat));
        let role = |n: &str| x.model.files.iter().find(|f| f.name == n).map(|f| f.role.as_str());
        assert_eq!(role("model.safetensors"), Some("model"));
        assert_eq!(role("config.json"), Some("config"));
        assert_eq!(role("LICENSE"), Some(EXTRA_ROLE));

        // A converted file: whisper.cpp's model from the safetensors beside
        // it, with the conversion's inputs among the folder's files.
        let t = catalog_entry("whisper-tiny-f16");
        assert_eq!((t.model.engine, t.model.modality), (Engine::WhisperCpp, Modality::SpeechToText));
        let b = built();
        let m = b.manifests.iter().find(|m| m.name == "whisper-tiny-f16").unwrap();
        let manifest = Manifest::parse(&m.bytes, b.index.get("whisper-tiny-f16").unwrap()).unwrap();
        let c = manifest.conversion.unwrap();
        assert!(c.tool.contains("whisper.cpp") && c.tool_commit.len() == 40, "{c:?}");
        let safetensors = b.manifests.iter().find(|m| m.name == "whisper-tiny-safetensors").unwrap();
        let weights = Manifest::parse(&safetensors.bytes, b.index.get("whisper-tiny-safetensors").unwrap()).unwrap();
        let model = weights.files.iter().find(|f| f.path == "model.safetensors").unwrap();
        assert!(c.inputs.contains(&model.sha256));
    }

    #[test]
    fn a_vllm_entry_serves_its_safetensors_folder_and_never_its_own_code() {
        let b = built();
        let name = "foundation-sec-8b-reasoning-safetensors";
        assert_eq!(b.index.get(name).unwrap().serving(), Ok((Engine::Vllm, Modality::Chat)));
        let f = catalog_entry(name);
        assert_eq!((f.model.engine, f.model.modality), (Engine::Vllm, Modality::Chat));
        let role = |path: &str| f.model.files.iter().find(|x| x.name == path).unwrap().role.clone();
        assert_eq!(role("model-00001-of-00004.safetensors"), "model");
        assert_eq!(role("config.json"), "config");
        assert_eq!(role("tokenizer.json"), "tokenizer");
        assert_eq!(role("LICENSE_LLAMA31.md"), EXTRA_ROLE);
        assert!(f.capabilities.is_empty(), "it reads text alone");
        // Its 8-bit GGUF in the same folder is llama.cpp's entry.
        assert_eq!(catalog_entry("foundation-sec-8b-reasoning-q8_0").model.engine, Engine::LlamaCpp);

        let m = b.manifests.iter().find(|m| m.name == name).unwrap();
        let mut manifest = Manifest::parse(&m.bytes, b.index.get(name).unwrap()).unwrap();
        manifest.runtime.requires_model_code = true;
        let e = manifest.to_catalog_entry(name, |_| vec![]).unwrap_err();
        assert!(e.ends_with("never starts vLLM with --trust-remote-code"), "{e}");
        // A model that reads images gets the vision capability from vLLM.
        manifest.runtime.requires_model_code = false;
        manifest.inputs.push("image".into());
        assert_eq!(manifest.to_catalog_entry(name, |_| vec![]).unwrap().capabilities, ["vision"]);
    }

    /// Flags that set what the service sets itself, or load code, files or
    /// pickle: each refused for every engine, alone, with a value and
    /// joined to one.
    const NEVER: &[&str] = &[
        "--host",
        "--port",
        "--listen-ip",
        "--listen-port",
        "--api-key",
        "--trust-remote-code",
        "--load-format",
        "--tool-parser-plugin",
        "--reasoning-parser-plugin",
        "--tokenizer",
        "--hf-overrides",
        "--chat-template",
        "--config",
        "-m",
        "--model",
    ];

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| a.to_string()).collect()
    }

    /// Checks `NEVER` against `engine`, and that `own` passes.
    fn refuses_all_but(engine: Engine, own: &[&str]) {
        for flag in NEVER {
            for given in [args(&[flag]), args(&[flag, "0.0.0.0"]), vec![format!("{flag}=0.0.0.0")]] {
                let e = check_args(engine, &given).unwrap_err();
                assert!(e.starts_with(&format!("a registry entry can't pass {flag} to ")), "{engine:?} {given:?}: {e}");
            }
            // After the allowed flags too.
            let mut after = args(own);
            after.push(flag.to_string());
            let e = check_args(engine, &after).unwrap_err();
            assert!(e.starts_with(&format!("a registry entry can't pass {flag} to ")), "{engine:?}: {e}");
        }
        assert_eq!(check_args(engine, &args(own)), Ok(()), "{engine:?}");
        assert_eq!(check_args(engine, &[]), Ok(()), "{engine:?}");
        // A stray word, which an engine could read as a model's path.
        let e = check_args(engine, &args(&["model.gguf"])).unwrap_err();
        assert_eq!(e, format!("its args pass \"model.gguf\" to {} with no flag before it", engine_name(engine)));
    }

    #[test]
    fn llama_cpp_takes_only_sampling_defaults_from_the_registry() {
        let own = ["--temp", "0.6", "--top-k", "20", "--top-p", "0.95", "--min-p", "0", "--repeat-penalty", "1.05"];
        refuses_all_but(Engine::LlamaCpp, &own);
        for (given, says) in [
            (args(&["--temp", "-1"]), "its args give --temp \"-1\", and --temp takes a number there"),
            (args(&["--temp", "hot"]), "its args give --temp \"hot\", and --temp takes a number there"),
            (args(&["--top-p", "0.9.5"]), "its args give --top-p \"0.9.5\", and --top-p takes a number there"),
            (args(&["--temp", "1."]), "its args give --temp \"1.\", and --temp takes a number there"),
            (args(&["--temp", ".5"]), "its args give --temp \".5\", and --temp takes a number there"),
            (args(&["--top-k", "20.5"]), "its args give --top-k \"20.5\", and --top-k takes a whole number there"),
            (args(&["--temp=0.6"]), "its args join --temp and its value with \"=\"; give them as two args"),
            (args(&["--top-k"]), "its args end with --top-k, which needs a value"),
            (args(&["--jinja"]), "a registry entry can't pass --jinja to llama.cpp; it can pass only --temp, --top-k, --top-p, --min-p, --repeat-penalty"),
        ] {
            assert_eq!(check_args(Engine::LlamaCpp, &given).unwrap_err(), says);
        }
    }

    #[test]
    fn stable_diffusion_cpp_takes_only_image_defaults_from_the_registry() {
        let own = [
            "--steps",
            "9",
            "--cfg-scale",
            "1.0",
            "-W",
            "1024",
            "-H",
            "1024",
            "--sampling-method",
            "euler",
            "--scheduler",
            "simple",
        ];
        refuses_all_but(Engine::StableDiffusionCpp, &own);
        // sd-server's other flags that name files or turn on more.
        for flag in ["--lora-model-dir", "--embd-dir", "--backend", "--lora-apply-mode", "--taesd", "--upscale-model"] {
            let e = check_args(Engine::StableDiffusionCpp, &args(&[flag, "x"])).unwrap_err();
            assert!(e.starts_with(&format!("a registry entry can't pass {flag} ")), "{e}");
        }
        let e = check_args(Engine::StableDiffusionCpp, &args(&["--scheduler", "../x"])).unwrap_err();
        assert_eq!(e, "its args give --scheduler \"../x\", and --scheduler takes a name there");
        // Steps and sizes are whole numbers; the guidance scale needn't be.
        for (flag, value) in
            [("-W", "64.5"), ("-H", "1."), ("-W", ".5"), ("--steps", "9.0"), ("-H", "1e3"), ("-W", "1234567890")]
        {
            let e = check_args(Engine::StableDiffusionCpp, &args(&[flag, value])).unwrap_err();
            assert_eq!(e, format!("its args give {flag} {value:?}, and {flag} takes a whole number there"));
        }
        assert_eq!(check_args(Engine::StableDiffusionCpp, &args(&["--cfg-scale", "4.5", "-W", "512"])), Ok(()));
        // The pinned Z-Image Turbo entry's own.
        assert_eq!(
            catalog_entry("z-image-turbo").args,
            ["--steps", "9", "--cfg-scale", "1.0", "-W", "1024", "-H", "1024"]
        );
    }

    #[test]
    fn whisper_cpp_and_mlx_take_no_flag_from_the_registry() {
        refuses_all_but(Engine::WhisperCpp, &[]);
        refuses_all_but(Engine::Mlx, &[]);
        let e = check_args(Engine::WhisperCpp, &args(&["--language", "en"])).unwrap_err();
        assert_eq!(e, "a registry entry can't pass --language to whisper.cpp, or any other flag");
    }

    #[test]
    fn vllm_takes_only_its_parsers_from_the_registry() {
        let own = ["--reasoning-parser", "qwen3", "--enable-auto-tool-choice", "--tool-call-parser", "qwen3_coder"];
        refuses_all_but(Engine::Vllm, &own);
        for (given, says) in [
            // argparse reads both of these as --trust-remote-code.
            (args(&["--trust_remote_code"]), "a registry entry can't pass --trust_remote_code to vLLM; it can pass only --enable-auto-tool-choice, --tool-call-parser, --reasoning-parser"),
            (args(&["--trust-remote"]), "a registry entry can't pass --trust-remote to vLLM; it can pass only --enable-auto-tool-choice, --tool-call-parser, --reasoning-parser"),
            (args(&["--reasoning-parser", "--trust-remote-code"]), "its args give --reasoning-parser \"--trust-remote-code\", and --reasoning-parser takes a name there"),
            (args(&["--tool-call-parser", "/tmp/parser.py"]), "its args give --tool-call-parser \"/tmp/parser.py\", and --tool-call-parser takes a name there"),
            (args(&["--enable-auto-tool-choice", "pt"]), "its args pass \"pt\" to vLLM with no flag before it"),
            (args(&["--enable-auto-tool-choice=1"]), "its args join --enable-auto-tool-choice and its value with \"=\"; give them as two args"),
        ] {
            assert_eq!(check_args(Engine::Vllm, &given).unwrap_err(), says);
        }
    }

    /// A manifest can't name a file the fetcher keeps for its own work, or
    /// two files whose names differ only in case.
    #[test]
    fn a_manifest_with_a_bookkeeping_name_or_a_case_alias_is_refused() {
        let b = built();
        let m = b.manifests.iter().find(|m| m.name == "qwen3-4b-gguf").unwrap();
        let manifest = Manifest::parse(&m.bytes, b.index.get("qwen3-4b-gguf").unwrap()).unwrap();
        let first = manifest.files[0].path.clone();
        let alias = if first.to_uppercase() != first { first.to_uppercase() } else { first.to_lowercase() };
        assert_ne!(alias, first);
        for extra in [format!("{first}.segments"), format!("{first}.segments.tmp"), alias] {
            let mut bad = manifest.clone();
            let mut f = bad.files[0].clone();
            f.path = extra.clone();
            bad.files.push(f);
            assert!(bad.check().is_err(), "{extra}");
        }
    }

    /// The check runs where a manifest becomes a catalog entry, for each
    /// engine, before any file is fetched.
    #[test]
    fn a_manifest_with_a_refused_flag_does_not_serve() {
        let b = built();
        for (name, engine) in [
            ("qwen3-4b-gguf", "llama.cpp"),
            ("z-image-turbo", "stable-diffusion.cpp"),
            ("whisper-ggml", "whisper.cpp"),
            ("foundation-sec-8b-reasoning-safetensors", "vLLM"),
        ] {
            let m = b.manifests.iter().find(|m| m.name == name).unwrap();
            let mut manifest = Manifest::parse(&m.bytes, b.index.get(name).unwrap()).unwrap();
            assert!(manifest.to_catalog_entry(name, |_| vec![]).is_ok(), "{name}");
            for r in &mut manifest.runtime.engines {
                r.args.extend(args(&["--host", "0.0.0.0"]));
            }
            let e = manifest.to_catalog_entry(name, |_| vec![]).unwrap_err();
            assert!(e.starts_with(&format!("{name}: a registry entry can't pass --host to {engine}")), "{e}");
        }
    }

    #[test]
    fn a_conversion_names_inputs_the_table_pins() {
        let tsv = std::fs::read_to_string(root().join("pins/ipfs.tsv")).unwrap();
        let meta = metas().into_iter().find(|(n, _)| n == "qwen3-4b-gguf.toml").unwrap().1;
        let sha_of = |prefix: &str| tsv.lines().find(|l| l.starts_with(prefix)).unwrap().split('\t').nth(3).unwrap();
        let license = sha_of("qwen3-4b-gguf\tLICENSE");
        let with = |commit: &str, input: &str| {
            let text = meta.replace(
                "[runtime]",
                &format!(
                    "[conversion]\ntool = \"t\"\ntool_commit = \"{commit}\"\ncommand = \"t in out\"\n\
                     inputs = [\"{input}\"]\n\n[runtime]"
                ),
            );
            build(&tsv, &[("qwen3-4b-gguf.toml".to_string(), text)])
        };
        let b = with(&"c".repeat(40), license).unwrap();
        let m = Manifest::parse(&b.manifests[0].bytes, &b.index.models[0]).unwrap();
        assert_eq!(m.conversion.unwrap().inputs, [license]);
        // An input pinned in a folder of its own, as DeepSeek's engram table.
        let engram = sha_of("deepseek-v4.1-flash-engram-input\t");
        let b = with(&"c".repeat(40), engram).unwrap();
        let m = Manifest::parse(&b.manifests[0].bytes, &b.index.models[0]).unwrap();
        assert_eq!(m.conversion.unwrap().inputs, [engram]);
        let e = with(&"c".repeat(40), &"e".repeat(64)).unwrap_err();
        assert!(e.contains("the SHA-256 of no file in the table"), "{e}");
        assert!(with("b12110", license).unwrap_err().contains("40 hex digits"));
        assert!(with(&"c".repeat(40), "LICENSE").unwrap_err().contains("conversion.inputs"));
    }

    #[test]
    fn an_entry_on_mlx_and_another_engine_runs_on_the_other() {
        let both = [Engine::Mlx, Engine::LlamaCpp];
        assert_eq!(prefer_not_mlx(both.into_iter()), Some(Engine::LlamaCpp));
        assert_eq!(prefer_not_mlx([Engine::Mlx].into_iter()), Some(Engine::Mlx));
        assert_eq!(prefer_not_mlx([].into_iter()), None);
        let b = built();
        let mut entry = b.index.get("qwen3-4b-mlx-4bit").unwrap().clone();
        entry.engines = vec!["mlx".into(), "llama.cpp".into()];
        assert_eq!(entry.serving(), Ok((Engine::LlamaCpp, Modality::Chat)));
    }

    #[test]
    fn the_index_alone_says_which_engine_would_serve_a_model() {
        let b = built();
        let serving = |name: &str| b.index.get(name).unwrap().serving();
        assert_eq!(serving("qwen3-4b-gguf"), Ok((Engine::LlamaCpp, Modality::Chat)));
        assert_eq!(serving("whisper-ggml"), Ok((Engine::WhisperCpp, Modality::SpeechToText)));
        assert_eq!(serving("z-image-turbo"), Ok((Engine::StableDiffusionCpp, Modality::Image)));
        assert_eq!(serving("nomic-embed-text-v1.5"), Ok((Engine::LlamaCpp, Modality::Embeddings)));
        assert_eq!(
            serving("acestep-5hz-lm-4b-safetensors").unwrap_err(),
            "it runs on pytorch, which this service doesn't run"
        );
        assert_eq!(serving("acestep-5hz-lm-4b-q8_0"), Ok((Engine::LlamaCpp, Modality::Chat)));
        // The index alone can't tell this computer: the API's check refuses
        // an MLX model off a Mac.
        assert_eq!(serving("qwen3-4b-mlx-4bit"), Ok((Engine::Mlx, Modality::Chat)));
        assert_eq!(serving("chatterbox-turbo"), Ok((Engine::LlamaCpp, Modality::TextToSpeech)));
        assert!(serving("chatterbox").unwrap_err().contains("\"failed to process TTS prompt\": the model needs"));
        assert!(serving("qwen3-tts-1.7b-base").unwrap_err().starts_with("it has no voice of its own"));
        for (name, why) in SPEECH_REFUSALS.iter().chain(ENGINE_ABORTS) {
            assert!(!why.contains("  "), "{name}'s reason has a run of spaces: {why}");
        }
        assert_eq!(
            serving("vibevoice-realtime-0.5b").unwrap_err(),
            "it runs on pytorch, which this service doesn't run"
        );
        assert_eq!(serving("ast-audioset").unwrap_err(), "it runs on pytorch, which this service doesn't run");
        assert_eq!(serving("yolos-tiny").unwrap_err(), "it runs on pytorch, which this service doesn't run");
        // A model the pinned engine aborts on says why, not "Restarting".
        assert!(serving("nemotron-3-nano-omni-30b").unwrap_err().starts_with("its engine, llama.cpp b12110, stops"));
        for (name, _) in ENGINE_ABORTS.iter().chain(SPEECH_REFUSALS) {
            assert!(b.index.get(name).is_some(), "the refusals name {name}, which the registry lacks");
        }
        let llama = std::fs::read_to_string(root().join("pins/engines.tsv")).unwrap();
        assert!(
            llama.lines().any(|l| l.starts_with("llama.cpp\t") && l.contains("\tb12110\t")),
            "the llama.cpp pin moved: check each ENGINE_ABORTS entry again with the new build"
        );
        // Every entry the index alone passes also passes with its manifest.
        for m in &b.manifests {
            let entry = b.index.get(&m.name).unwrap();
            if let Ok((engine, modality)) = entry.serving() {
                let manifest = Manifest::parse(&m.bytes, entry).unwrap();
                let c = manifest.to_catalog_entry(&m.name, |_| vec![]).unwrap();
                assert_eq!((c.model.engine, c.model.modality), (engine, modality), "{}", m.name);
            }
        }
    }

    #[test]
    fn the_build_refuses_tables_and_metadata_that_disagree() {
        let tsv = std::fs::read_to_string(root().join("pins/ipfs.tsv")).unwrap();
        let metas = metas();
        let one: Vec<(String, String)> = metas.iter().filter(|(n, _)| n == "qwen3-4b-gguf.toml").cloned().collect();
        let b = build(&tsv, &one).unwrap();
        assert_eq!(b.index.models.len(), 1);
        let models: HashSet<&str> = tsv.lines().skip(1).filter_map(|l| l.split('\t').next()).collect();
        assert_eq!(b.skipped.len(), models.len() - 1, "{:?}", b.skipped);
        assert!(!b.skipped.iter().any(|m| m == "qwen3-4b-gguf"));

        let no_folder: String =
            tsv.lines().filter(|l| !l.starts_with("qwen3-4b-gguf\t(directory)")).map(|l| format!("{l}\n")).collect();
        assert!(build(&no_folder, &one).unwrap_err().contains("(directory)"));
        let no_license: String =
            tsv.lines().filter(|l| !l.starts_with("qwen3-4b-gguf\tLICENSE")).map(|l| format!("{l}\n")).collect();
        assert!(build(&no_license, &one).unwrap_err().contains("no row for qwen3-4b-gguf/LICENSE"));
        let extra = format!("{tsv}qwen3-4b-gguf\tREADME.md\t{}\t{}\t3\n", raw_cid(b"abc"), sha256_hex(b"abc"));
        assert!(build(&extra, &one).unwrap_err().contains("qwen3-4b-gguf/README.md, which no metadata file does"));
        let wrong_cid = format!("{tsv}qwen3-4b-gguf\tREADME.md\t{}\t{}\t3\n", raw_cid(b"abd"), sha256_hex(b"abc"));
        assert!(build(&wrong_cid, &one).unwrap_err().contains("raw block"));
        let bad_meta =
            vec![("qwen3-4b-gguf.toml".to_string(), one[0].1.replace("class = \"permissive\"", "class = \"free\""))];
        assert!(build(&tsv, &bad_meta).is_err());
        assert!(build("model\tfile\n", &one).is_err());
    }

    /// A folder with two quantizations: each entry lists its own weights
    /// and the license they share, and names the same folder.
    #[test]
    fn entries_share_a_folder_and_name_each_files_source() {
        // Two dag-pb CIDs of large files, from pins/ipfs.tsv.
        let (q4, q8) = (
            "bafybeieme6h3jwc5xo4pb3ebwkjbfitqlhppj4y4bswwexvwz7m2e6aqne",
            "bafybeihcvue4lerl2tdgulndbxarxtypf42gemieijezx4tazcthghazoi",
        );
        let folder = "bafybeigiyp3ywgu7r4d7hhh6wz6a3y2vhi33djfbvmlvw2cgdu2rordkte";
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        let tsv = format!(
            "model\tfile\tcid\tsha256\tbytes\n\
             m\tm-Q4_K_M.gguf\t{q4}\t{a}\t2000000000\n\
             m\tm-Q8_0.gguf\t{q8}\t{b}\t3000000000\n\
             m\tLICENSE-Apache-2.0.txt\t{}\t{}\t3\n\
             m\tSHA256SUMS\t{}\t{}\t4\n\
             m\t(directory)\t{folder}\t\t\n",
            raw_cid(b"abc"),
            sha256_hex(b"abc"),
            raw_cid(b"abcd"),
            sha256_hex(b"abcd"),
        );
        let meta = |quant: &str, weights: &str, more: &str| {
            format!(
                "name = \"M\"\nfolder = \"m\"\ncid_profile = 2\ninputs = [\"text\"]\noutputs = [\"text\"]\n\
                 format = \"GGUF\"\nquantization = \"{quant}\"\n\
                 [license]\nname = \"Some License\"\nclass = \"conditional\"\nconditions = [0, 2]\n\
                 [license.display]\ntext = \"Built with M\"\nwhen = \"always\"\n\
                 [source]\nhost = \"huggingface.co\"\nrepo = \"org/M-GGUF\"\nrevision = \"{}\"\n\
                 [runtime]\nengine = \"llama.cpp\"\n\
                 [[file]]\npath = \"{weights}\"\nrole = \"weights\"\nengine_role = \"model\"\nsource_path = \"q/{weights}\"\n\
                 [[file]]\npath = \"LICENSE-Apache-2.0.txt\"\nrole = \"license\"\nno_source = true\n{more}",
                "1".repeat(40)
            )
        };
        let sums = format!(
            "[[file]]\npath = \"SHA256SUMS\"\nrole = \"extra\"\nsource_repo = \"org/M\"\nsource_revision = \"{}\"\n",
            "2".repeat(40)
        );
        let metas = vec![
            ("m-q4_k_m.toml".to_string(), meta("Q4_K_M", "m-Q4_K_M.gguf", &sums)),
            ("m-q8_0.toml".to_string(), meta("Q8_0", "m-Q8_0.gguf", "")),
        ];
        let b = build(&tsv, &metas).unwrap();
        assert!(b.skipped.is_empty());
        let names: Vec<&str> = b.index.models.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["m-q4_k_m", "m-q8_0"]);
        assert!(b.index.models.iter().all(|m| m.files_cid == folder));
        assert_eq!(b.index.get("m-q8_0").unwrap().total_bytes, 3_000_000_003);
        let q4m = Manifest::parse(&b.manifests[0].bytes, b.index.get("m-q4_k_m").unwrap()).unwrap();
        let src = |i: usize| q4m.files[i].source.clone();
        assert_eq!(src(0).unwrap().path, "q/m-Q4_K_M.gguf");
        assert_eq!(src(0).unwrap().repo, "org/M-GGUF");
        assert_eq!(src(1), None, "the license text came from no repository");
        assert_eq!((src(2).unwrap().repo.as_str(), src(2).unwrap().path.as_str()), ("org/M", "SHA256SUMS"));
        assert_eq!(q4m.license.conditions.display.as_ref().unwrap().text, "Built with M");
        assert_eq!(q4m.license.text_sha256.as_deref(), Some(sha256_hex(b"abc").as_str()));
        assert_eq!(q4m.files[2].role, "extra");

        // Files of the folder in no entry: the error names the first.
        let without = vec![metas[1].clone()];
        assert!(build(&tsv, &without).unwrap_err().contains("m/SHA256SUMS, which no metadata file does"));
        // A folder that is not in the table, and sources that contradict.
        let elsewhere = vec![("x.toml".to_string(), metas[1].1.replace("folder = \"m\"", "folder = \"n\""))];
        assert!(build(&tsv, &elsewhere).unwrap_err().contains("no rows for n"));
        let both = metas[1].1.replace("no_source = true", "no_source = true\nsource_path = \"LICENSE\"");
        assert!(build(&tsv, &[metas[0].clone(), ("m-q8_0.toml".into(), both)]).unwrap_err().contains("no_source"));
        let half = metas[0].1.replace(&format!("source_revision = \"{}\"\n", "2".repeat(40)), "");
        assert!(build(&tsv, &[("m-q4_k_m.toml".into(), half), metas[1].clone()])
            .unwrap_err()
            .contains("without the other"));
    }

    #[test]
    fn masks_and_summaries() {
        let names = vec!["text".to_string(), "image".to_string()];
        assert_eq!(mask(&names, INPUTS), 0b11);
        assert_eq!(mask(&["speech".to_string()], OUTPUTS), 1 << 4);
        assert_eq!(conditions_summary(1), "Every copy carries the license and the model's notices.");
        assert_eq!(conditions_summary(0), "The license sets no conditions.");
        assert!(conditions_summary(1 | 1 << 13).ends_with("A list of prohibited uses."));
    }
}
