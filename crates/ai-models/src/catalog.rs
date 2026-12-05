//! The model catalog: a TOML file listing each model, its engine, what it
//! does, and either its pinned files or the upstream API that serves it.
//!
//! ```toml
//! [[model]]
//! id = "qwen3.8-27b"
//! engine = "llama-cpp"
//! modality = "chat"
//! license = "Apache-2.0"
//!
//! [[model.file]]
//! name = "Qwen3.8-27B-Q8_0.gguf"
//! role = "model"
//! url = "https://huggingface.co/.../Qwen3.8-27B-Q8_0.gguf"
//! sha256 = "6bc9e722..."
//! bytes = 28595763840
//!
//! [[model]]
//! id = "gpt-5.1"
//! engine = "upstream"
//! modality = "chat"
//! license = "LicenseRef-OpenAI-Terms"
//! [model.upstream]
//! base_url = "https://api.openai.com/v1"
//! model = "gpt-5.1"
//! key_env = "OPENAI_API_KEY"
//! ```
//!
//! An upstream's key is never in the catalog, only where to read it.
//!
//! A file may leave out its `url`. It must then be in the model's folder
//! already, with its SHA-256, as for a model its owner trained: the service
//! checks it and never downloads it.

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};

use ai_types::{Engine, Modality, ModelDescriptor, ModelFile};
use serde::Deserialize;

/// One model in the catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogEntry {
    pub model: ModelDescriptor,
    /// Engine flags that belong to the model rather than the machine, such as
    /// the step count a distilled image model needs.
    pub args: Vec<String>,
    /// Set when `model.engine` is `Engine::Upstream`.
    pub upstream: Option<UpstreamSpec>,
    /// What the model can do beyond its modality: "vision" for a chat model
    /// that reads images, "tools" for one known to call tools well. A local
    /// model with a "vision" file has vision without saying; an upstream
    /// model says it here.
    pub capabilities: Vec<String>,
}

impl CatalogEntry {
    /// Bytes of all the model's files.
    pub fn total_bytes(&self) -> u64 {
        self.model.files.iter().map(|f| f.bytes).sum()
    }

    /// The first file with this role.
    pub fn file(&self, role: &str) -> Option<&ModelFile> {
        self.model.files.iter().find(|f| f.role == role)
    }
}

/// An OpenAI-compatible API that serves the model instead of a local engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpstreamSpec {
    /// The URL the OpenAI SDKs call `base_url`, up to and including the
    /// version, such as `https://api.openai.com/v1` or
    /// `https://generativelanguage.googleapis.com/v1beta/openai`. Paths such as
    /// `/chat/completions` are appended to it. No trailing slash.
    pub base_url: String,
    /// The model's name at the upstream.
    pub model: String,
    pub key: KeySource,
}

/// Where an upstream's API key is read from when the service starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeySource {
    Env(String),
    File(PathBuf),
}

impl KeySource {
    /// Reads the key. The error names the source, never the key.
    pub fn read(&self) -> Result<String, String> {
        let key = match self {
            KeySource::Env(name) => {
                std::env::var(name).map_err(|_| format!("the environment variable {name} is not set"))?
            }
            KeySource::File(path) => std::fs::read_to_string(path)
                .map_err(|e| format!("cannot read the key file {}: {e}", path.display()))?,
        };
        let key = key.trim().to_string();
        if key.is_empty() {
            return Err(format!("the key in {self} is empty"));
        }
        if key.chars().any(|c| c.is_control() || c == ' ') {
            return Err(format!("the key in {self} has spaces or control characters"));
        }
        Ok(key)
    }
}

impl fmt::Display for KeySource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeySource::Env(name) => write!(f, "environment variable {name}"),
            KeySource::File(path) => write!(f, "file {}", path.display()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalog {
    pub models: Vec<CatalogEntry>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CatalogError(pub String);

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CatalogError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCatalog {
    #[serde(default)]
    model: Vec<RawModel>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawModel {
    id: String,
    engine: Engine,
    modality: Modality,
    license: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    file: Vec<RawFile>,
    upstream: Option<RawUpstream>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    name: String,
    role: String,
    url: Option<String>,
    sha256: String,
    bytes: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawUpstream {
    base_url: String,
    model: String,
    key_env: Option<String>,
    key_file: Option<PathBuf>,
}

impl Catalog {
    /// Reads a catalog file. A relative `key_file` is read against the
    /// catalog's folder.
    pub fn load(path: &Path) -> Result<Catalog, CatalogError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| CatalogError(format!("cannot read the catalog {}: {e}", path.display())))?;
        let mut catalog = Catalog::parse(&text).map_err(|e| CatalogError(format!("{}: {e}", path.display())))?;
        if let Some(dir) = path.parent() {
            for entry in &mut catalog.models {
                if let Some(UpstreamSpec { key: KeySource::File(f), .. }) = &mut entry.upstream {
                    if f.is_relative() {
                        *f = dir.join(&*f);
                    }
                }
            }
        }
        Ok(catalog)
    }

    pub fn parse(text: &str) -> Result<Catalog, CatalogError> {
        let raw: RawCatalog = toml::from_str(text).map_err(|e| CatalogError(e.to_string()))?;
        let mut seen = HashSet::new();
        let mut models = Vec::with_capacity(raw.model.len());
        for m in raw.model {
            let entry = check_model(m)?;
            if !seen.insert(entry.model.id.clone()) {
                return Err(CatalogError(format!("the model {} is listed twice", entry.model.id)));
            }
            models.push(entry);
        }
        Ok(Catalog { models })
    }

    pub fn get(&self, id: &str) -> Option<&CatalogEntry> {
        self.models.iter().find(|m| m.model.id == id)
    }
}

fn check_model(m: RawModel) -> Result<CatalogEntry, CatalogError> {
    let id = m.id;
    let err = |msg: String| CatalogError(format!("model {id}: {msg}"));
    if !is_safe_id(&id) {
        return Err(CatalogError(format!(
            "{id:?} is not a usable model id: use letters, digits and . _ - : @, up to 128 characters"
        )));
    }
    if m.license.trim().is_empty() {
        return Err(err("the license is empty".into()));
    }
    let mut files = Vec::with_capacity(m.file.len());
    let mut names = HashSet::new();
    for f in m.file {
        if !is_safe_file_name(&f.name) {
            return Err(err(format!("{:?} is not a plain file name", f.name)));
        }
        if !names.insert(folder_key(&f.name)) {
            return Err(err(format!("the file {} is listed twice, in one case or another", f.name)));
        }
        let url = f.url.unwrap_or_default();
        if !url.is_empty() && !url.starts_with("https://") {
            return Err(err(format!("the URL of {} is not HTTPS", f.name)));
        }
        let sha256 = f.sha256.to_ascii_lowercase();
        if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(err(format!("the SHA-256 of {} is not 64 hex digits", f.name)));
        }
        if f.bytes == 0 {
            return Err(err(format!("the size of {} is zero", f.name)));
        }
        if f.role.trim().is_empty() {
            return Err(err(format!("the file {} has no role", f.name)));
        }
        files.push(ModelFile { name: f.name, url, mirrors: Vec::new(), sha256, bytes: f.bytes, role: f.role });
    }

    let upstream = match (m.engine, m.upstream) {
        (Engine::Upstream, Some(u)) => {
            if !files.is_empty() {
                return Err(err("an upstream model has no files".into()));
            }
            Some(check_upstream(u).map_err(err)?)
        }
        (Engine::Upstream, None) => return Err(err("an upstream model needs an [model.upstream] table".into())),
        (_, Some(_)) => return Err(err("only engine = \"upstream\" takes an [model.upstream] table".into())),
        (engine, None) => {
            check_roles(engine, m.modality, &files).map_err(err)?;
            None
        }
    };

    let mut capabilities = Vec::new();
    for c in m.capabilities {
        if !CAPABILITIES.contains(&c.as_str()) {
            return Err(err(format!("the capability {c:?} is not one of {CAPABILITIES:?}")));
        }
        if (c == "vision" || c == "tools") && m.modality != Modality::Chat {
            return Err(err(format!("only a chat model has {c}")));
        }
        if !capabilities.contains(&c) {
            capabilities.push(c);
        }
    }
    if files.iter().any(|f| f.role == "vision") && !capabilities.iter().any(|c| c == "vision") {
        capabilities.push("vision".into());
    }
    if m.engine == Engine::PyTorch {
        capabilities.push(UNCONDITIONAL.into());
    }
    let model = ModelDescriptor { id, engine: m.engine, modality: m.modality, license: m.license, files };
    Ok(CatalogEntry { model, args: m.args, upstream, capabilities })
}

fn check_upstream(u: RawUpstream) -> Result<UpstreamSpec, String> {
    let base_url = u.base_url.trim_end_matches('/').to_string();
    if !(base_url.starts_with("https://") || is_loopback_http(&base_url)) {
        return Err("the upstream base_url must be HTTPS (plain HTTP only to this machine's loopback)".into());
    }
    if u.model.trim().is_empty() {
        return Err("the upstream model name is empty".into());
    }
    let key = match (u.key_env, u.key_file) {
        (Some(name), None) if !name.trim().is_empty() => KeySource::Env(name),
        (None, Some(path)) => KeySource::File(path),
        _ => return Err("name exactly one of key_env or key_file, which hold the upstream's API key".into()),
    };
    Ok(UpstreamSpec { base_url, model: u.model, key })
}

/// Plain HTTP is allowed only to this machine: a local OpenAI-compatible
/// server, or a test's fake upstream. Anything else would send the key in the
/// clear.
pub fn is_loopback_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else { return false };
    let authority = rest.split('/').next().unwrap_or("");
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(host, "127.0.0.1" | "::1" | "localhost")
}

/// The roles each engine knows. The engine adapter turns them into flags.
/// Every engine also takes [`EXTRA_ROLE`].
pub(crate) fn check_roles(engine: Engine, modality: Modality, files: &[ModelFile]) -> Result<(), String> {
    if files.is_empty() {
        return Err("a local model needs at least one file".into());
    }
    let count = |role: &str| files.iter().filter(|f| f.role == role).count();
    let allowed: &[&str] = match engine {
        Engine::LlamaCpp => {
            if count("model") != 1 {
                return Err("a llama.cpp model needs exactly one file with role \"model\" (the first shard)".into());
            }
            if count("vision") > 1 {
                return Err("at most one \"vision\" file".into());
            }
            match modality {
                Modality::Chat | Modality::Embeddings if count(SPEECH_ROLE) > 0 => {
                    return Err("only a text-to-speech model has a \"speech\" file".into());
                }
                Modality::Chat | Modality::Embeddings => {}
                // llama-server makes speech with the --mmproj file, which
                // holds the voice encoder, the code predictor and the vocoder.
                Modality::TextToSpeech if count(SPEECH_ROLE) != 1 || count("vision") > 0 => {
                    return Err(
                        "a llama.cpp text-to-speech model needs exactly one \"speech\" file and no \"vision\" file"
                            .into(),
                    );
                }
                Modality::TextToSpeech => {}
                _ => return Err("llama.cpp serves chat, embeddings and text to speech".into()),
            }
            &["model", "shard", "vision", SPEECH_ROLE, EXTRA_ROLE]
        }
        Engine::WhisperCpp => {
            if count("model") != 1 || modality != Modality::SpeechToText {
                return Err("a whisper.cpp model is speech-to-text with one \"model\" file".into());
            }
            &["model", EXTRA_ROLE]
        }
        Engine::StableDiffusionCpp => {
            if count("model") + count("diffusion-model") != 1 || modality != Modality::Image {
                return Err(
                    "a stable-diffusion.cpp model is an image model with one \"model\" or \"diffusion-model\" file"
                        .into(),
                );
            }
            SD_ROLES_AND_EXTRA
        }
        Engine::Mlx => {
            check_mlx_files(modality, files)?;
            &["model", "shard", "config", "tokenizer", EXTRA_ROLE]
        }
        Engine::Vllm => {
            check_vllm_files(modality, files)?;
            VLLM_ROLES
        }
        Engine::Upstream => return Err("an upstream model has no files".into()),
        Engine::PyTorch => {
            if modality != Modality::Image {
                return Err("a pytorch model is an image model; no other kind is built".into());
            }
            let code: Vec<&ModelFile> = files.iter().filter(|f| f.role == "code").collect();
            if code.len() != 1 || !code[0].name.ends_with(".py") {
                return Err("a pytorch model needs exactly one file with role \"code\", a .py file".into());
            }
            &["code", "weights", EXTRA_ROLE]
        }
    };
    for f in files {
        if !allowed.contains(&f.role.as_str()) {
            return Err(format!("the role {:?} of {} is not one of {allowed:?}", f.role, f.name));
        }
    }
    Ok(())
}

/// vLLM's roles. vLLM reads the model's whole folder, as Hugging Face lays
/// it out, so a role passes no flag: "model" marks each weights file,
/// "config" `config.json` and the other JSON files beside it, "tokenizer"
/// the tokenizer's files and "chat-template" a template kept in a file of
/// its own.
pub const VLLM_ROLES: &[&str] = &["model", "config", "tokenizer", "chat-template", EXTRA_ROLE];

/// The rules for a vLLM model's files. vLLM here serves chat models from
/// safetensors weights alone: the service starts it with `--load-format
/// safetensors`, which reads no pickle file, and without
/// `--trust-remote-code`. A registry manifest's `args` can't change
/// either (`REGISTRY_ARGS` in `registry.rs`); the person's own catalog
/// and config `args` are not checked, and can.
fn check_vllm_files(modality: Modality, files: &[ModelFile]) -> Result<(), String> {
    if modality != Modality::Chat {
        return Err("vLLM serves chat models here".into());
    }
    let weights: Vec<&ModelFile> = files.iter().filter(|f| f.role == "model").collect();
    if weights.is_empty() {
        return Err("a vLLM model needs at least one weights file with role \"model\"".into());
    }
    if let Some(f) = weights.iter().find(|f| !f.name.ends_with(".safetensors")) {
        return Err(format!("{} has role \"model\", and vLLM here loads safetensors weights alone", f.name));
    }
    if hf_prefix(files).is_none() {
        return Err("a vLLM model needs its config.json, with role \"config\"".into());
    }
    Ok(())
}

/// The rules for an MLX model's files. mlx-lm loads a chat model from the
/// safetensors files of its folder whose names start with `model`, and
/// reads its `config.json` and its tokenizer's files; the service starts
/// it without `--trust-remote-code`.
fn check_mlx_files(modality: Modality, files: &[ModelFile]) -> Result<(), String> {
    if modality != Modality::Chat {
        return Err("MLX serves chat models here".into());
    }
    let weights: Vec<&ModelFile> = files.iter().filter(|f| f.role == "model" || f.role == "shard").collect();
    if weights.is_empty() {
        return Err("an MLX model needs at least one weights file with role \"model\"".into());
    }
    let prefix = hf_prefix(files).ok_or("an MLX model needs its config.json, with role \"config\"")?;
    let loads = |f: &&ModelFile| {
        f.name.strip_prefix(prefix).is_some_and(|n| n.starts_with("model") && n.ends_with(".safetensors"))
    };
    if let Some(f) = weights.iter().find(|f| !loads(f)) {
        return Err(format!(
            "{} has role \"{}\", and mlx-lm loads safetensors weights named model*.safetensors beside config.json",
            f.name, f.role
        ));
    }
    Ok(())
}

/// The prefix of the `config.json` of a model in Hugging Face's layout,
/// vLLM's or MLX's, in its flat folder: "" for `config.json`,
/// `safetensors__` for `safetensors__config.json`. The registry's files
/// carry such a prefix, `__` for each `/` of a path, when they come from a
/// subfolder of their repository, or when a folder holds a model in two
/// formats. The engine reads the files that share it, by their names
/// without it.
pub fn hf_prefix(files: &[ModelFile]) -> Option<&str> {
    files
        .iter()
        .filter(|f| f.role == "config")
        .find_map(|f| f.name.strip_suffix("config.json").filter(|p| p.is_empty() || p.ends_with("__")))
}

/// The role of a llama.cpp text-to-speech model's speech file, which
/// llama-server loads with `--mmproj`.
pub const SPEECH_ROLE: &str = "speech";

/// The capabilities a catalog may name.
pub const CAPABILITIES: &[&str] = &["vision", "tools"];

/// The capability every pytorch image model has without naming it: it
/// takes a seed and a step count, and no prompt.
pub const UNCONDITIONAL: &str = "unconditional";

/// stable-diffusion.cpp's model flags, as roles: role "x" becomes `--x`.
pub const SD_ROLES: &[&str] =
    &["model", "diffusion-model", "vae", "llm", "clip_l", "clip_g", "t5xxl", "clip_vision", "taesd", "control-net"];

const SD_ROLES_AND_EXTRA: &[&str] = &[
    "model",
    "diffusion-model",
    "vae",
    "llm",
    "clip_l",
    "clip_g",
    "t5xxl",
    "clip_vision",
    "taesd",
    "control-net",
    EXTRA_ROLE,
];

/// The role of a file kept in the model's folder and passed to no engine,
/// such as its license.
pub const EXTRA_ROLE: &str = "extra";

pub(crate) fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-:@".contains(&b))
        && !id.starts_with('.')
}

/// The endings of the files the fetcher keeps beside a model's files while
/// it downloads and checks them (fetch.rs): a partial file, its segments'
/// sidecar and that sidecar's temporary copy, and the mark of a checked
/// file.
pub const BOOKKEEPING_SUFFIXES: [&str; 4] = [".part", ".segments", ".segments.tmp", ".verified"];

/// A file name the models folder can hold without leaving it, and that
/// names no file the fetcher keeps for its own work, in any case. Windows
/// drops a name's final dots and spaces, so those are refused too.
pub fn is_safe_file_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.ends_with(['.', ' '])
        && !name.contains(['/', '\\', ':', '\0', '<', '>', '"', '|', '?', '*'])
        && !BOOKKEEPING_SUFFIXES.iter().any(|s| lower.ends_with(s))
        && name.chars().all(|c| !c.is_control())
}

/// What two names of one model's files may not share: their lowercase
/// form, since the folders of a Mac and of Windows treat names that differ
/// only in case as one file. Names that differ only in their Unicode
/// normalization, which a Mac also treats as one, aren't caught.
pub fn folder_key(name: &str) -> String {
    name.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "6bc9e7220d8400574fd62df25f04a961cb5cbb0d766cf0118c21c36c0059c35a";

    fn llama(files: &str) -> String {
        format!("[[model]]\nid = \"m\"\nengine = \"llama-cpp\"\nmodality = \"chat\"\nlicense = \"MIT\"\n{files}")
    }

    fn file(name: &str, role: &str) -> String {
        format!(
            "[[model.file]]\nname = \"{name}\"\nrole = \"{role}\"\nurl = \"https://example.org/{name}\"\nsha256 = \"{SHA}\"\nbytes = 10\n"
        )
    }

    #[test]
    fn parses_a_local_and_an_upstream_model() {
        let text = format!(
            "{}{}{}\n[[model]]\nid = \"gpt\"\nengine = \"upstream\"\nmodality = \"chat\"\nlicense = \"LicenseRef-OpenAI\"\n\
             [model.upstream]\nbase_url = \"https://api.openai.com/v1/\"\nmodel = \"gpt-5.1\"\nkey_env = \"OPENAI_API_KEY\"\n",
            llama(""),
            file("a.gguf", "model"),
            file("v.gguf", "vision")
        );
        let c = Catalog::parse(&text).unwrap();
        assert_eq!(c.models.len(), 2);
        let m = c.get("m").unwrap();
        assert_eq!(m.model.engine, Engine::LlamaCpp);
        assert_eq!(m.capabilities, ["vision"], "a vision file gives vision");
        assert!(c.get("gpt").unwrap().capabilities.is_empty());
        assert_eq!(m.file("vision").unwrap().name, "v.gguf");
        assert_eq!(m.total_bytes(), 20);
        let u = c.get("gpt").unwrap().upstream.as_ref().unwrap();
        assert_eq!(u.base_url, "https://api.openai.com/v1", "the trailing slash goes");
        assert_eq!(u.key, KeySource::Env("OPENAI_API_KEY".into()));
    }

    #[test]
    fn refuses_bad_files() {
        let bad = [
            file("a.gguf", "model").replace("https://", "http://"),
            file("a.gguf", "model").replace(SHA, "abc"),
            file("../a.gguf", "model"),
            file("a.gguf", "model").replace("bytes = 10", "bytes = 0"),
            file("a.gguf", "nonsense"),
            format!("{}{}", file("a.gguf", "model"), file("a.gguf", "shard")),
            format!("{}{}", file("a.gguf", "model"), file("b.gguf", "model")),
            String::new(),
        ];
        for files in bad {
            assert!(Catalog::parse(&llama(&files)).is_err(), "accepted: {files}");
        }
    }

    #[test]
    fn a_llama_cpp_text_to_speech_model_has_one_speech_file() {
        let speech = |files: &str| llama(files).replace("modality = \"chat\"", "modality = \"text-to-speech\"");
        let c = Catalog::parse(&speech(&format!("{}{}", file("t.gguf", "model"), file("p.gguf", "speech")))).unwrap();
        let m = c.get("m").unwrap();
        assert_eq!(m.model.modality, Modality::TextToSpeech);
        assert_eq!(m.file(SPEECH_ROLE).unwrap().name, "p.gguf");
        assert!(m.capabilities.is_empty(), "a speech file gives no vision");
        let refused = |text: String| Catalog::parse(&text).unwrap_err().to_string();
        let e = refused(speech(&file("t.gguf", "model")));
        assert!(e.contains("needs exactly one \"speech\" file and no \"vision\" file"), "{e}");
        let e = refused(speech(&format!("{}{}", file("t.gguf", "model"), file("p.gguf", "vision"))));
        assert!(e.contains("needs exactly one \"speech\" file"), "{e}");
        let two = format!("{}{}{}", file("t.gguf", "model"), file("p.gguf", "speech"), file("q.gguf", "speech"));
        assert!(refused(speech(&two)).contains("needs exactly one \"speech\" file"));
        // Only a text-to-speech model takes one, and whisper.cpp serves none.
        let e = refused(llama(&format!("{}{}", file("a.gguf", "model"), file("p.gguf", "speech"))));
        assert!(e.contains("only a text-to-speech model has a \"speech\" file"), "{e}");
        let whisper = speech(&file("w.bin", "model")).replace("llama-cpp", "whisper-cpp");
        assert!(refused(whisper).contains("a whisper.cpp model is speech-to-text"));
        let image = llama(&file("a.gguf", "model")).replace("modality = \"chat\"", "modality = \"image\"");
        assert!(refused(image).contains("llama.cpp serves chat, embeddings and text to speech"));
    }

    /// The fetcher keeps a partial file, a segments sidecar, its temporary
    /// copy and a checked mark beside each file. A model's own file of one
    /// of those names, in any case, would be read or replaced as the
    /// fetcher's own, and two names in different cases are one file on a
    /// Mac or Windows.
    #[test]
    fn names_the_fetcher_keeps_for_its_work_and_case_aliases_are_refused() {
        for name in [
            "a.gguf.part",
            "a.gguf.segments",
            "a.gguf.segments.tmp",
            "a.gguf.verified",
            "a.gguf.PART",
            "a.gguf.Segments",
            "a.gguf.VERIFIED",
            "a.gguf.",
            "a.gguf ",
            "a?.gguf",
        ] {
            assert!(!is_safe_file_name(name), "{name}");
        }
        for name in ["a.gguf", "model-00001-of-00002.gguf", "LICENSE", "segments.txt", "a.partial"] {
            assert!(is_safe_file_name(name), "{name}");
        }
        let two = format!("{}{}", file("a.gguf", "model"), file("a.gguf.segments", "extra"));
        assert!(Catalog::parse(&llama(&two)).is_err());
        let cases = format!("{}{}", file("a.gguf", "model"), file("A.GGUF", "extra"));
        let e = Catalog::parse(&llama(&cases)).unwrap_err();
        assert!(e.to_string().contains("in one case or another"), "{e}");
    }

    fn vllm(modality: &str, files: &str) -> String {
        format!("[[model]]\nid = \"v\"\nengine = \"vllm\"\nmodality = \"{modality}\"\nlicense = \"MIT\"\n{files}")
    }

    fn mlx(modality: &str, files: &str) -> String {
        format!("[[model]]\nid = \"x\"\nengine = \"mlx\"\nmodality = \"{modality}\"\nlicense = \"MIT\"\n{files}")
    }

    /// mlx-lm loads the safetensors files whose names start with `model`
    /// beside `config.json`.
    #[test]
    fn an_mlx_model_is_a_chat_model_of_model_safetensors_with_its_config_json() {
        let files = [
            file("model.safetensors", "model"),
            file("model.safetensors.index.json", "config"),
            file("config.json", "config"),
            file("tokenizer.json", "tokenizer"),
            file("LICENSE", "extra"),
        ]
        .concat();
        let c = Catalog::parse(&mlx("chat", &files)).unwrap();
        assert_eq!(c.get("x").unwrap().model.engine, Engine::Mlx);
        let shards = [
            file("model-00001-of-00002.safetensors", "model"),
            file("model-00002-of-00002.safetensors", "shard"),
            file("config.json", "config"),
        ]
        .concat();
        assert!(Catalog::parse(&mlx("chat", &shards)).is_ok());
        let prefixed = [file("mlx__model.safetensors", "model"), file("mlx__config.json", "config")].concat();
        assert!(Catalog::parse(&mlx("chat", &prefixed)).is_ok());
        let refused = [
            // mlx-lm wouldn't load these weights.
            mlx("chat", &[file("weights.safetensors", "model"), file("config.json", "config")].concat()),
            mlx("chat", &[file("model.gguf", "model"), file("config.json", "config")].concat()),
            // Weights beside another prefix's config.json.
            mlx("chat", &[file("model.safetensors", "model"), file("mlx__config.json", "config")].concat()),
            // No config.json, no weights.
            mlx("chat", &file("model.safetensors", "model")),
            mlx("chat", &file("config.json", "config")),
            // MLX serves chat here.
            mlx("embeddings", &[file("model.safetensors", "model"), file("config.json", "config")].concat()),
            // A role mlx-lm has no use for.
            mlx(
                "chat",
                &[file("model.safetensors", "model"), file("config.json", "config"), file("p.gguf", "vision")].concat(),
            ),
        ];
        for text in refused {
            assert!(Catalog::parse(&text).is_err(), "accepted: {text}");
        }
    }

    #[test]
    fn a_vllm_model_is_a_chat_model_of_safetensors_weights_with_its_config_json() {
        let files = [
            file("model-00001-of-00002.safetensors", "model"),
            file("model-00002-of-00002.safetensors", "model"),
            file("config.json", "config"),
            file("generation_config.json", "config"),
            file("tokenizer.json", "tokenizer"),
            file("chat_template.jinja", "chat-template"),
            file("LICENSE", "extra"),
        ]
        .concat();
        let c = Catalog::parse(&vllm("chat", &files)).unwrap();
        let m = c.get("v").unwrap();
        assert_eq!(m.model.engine, Engine::Vllm);
        assert_eq!(m.total_bytes(), 70);
        assert_eq!(hf_prefix(&m.model.files), Some(""));
        // A folder that also holds the model's GGUF prefixes the
        // safetensors files' names, as Qwen3.8-27B-Uncensored-Cyber's does.
        let prefixed = [
            file("safetensors__model.safetensors", "model"),
            file("safetensors__generation_config.json", "config"),
            file("safetensors__config.json", "config"),
        ]
        .concat();
        let c = Catalog::parse(&vllm("chat", &prefixed)).unwrap();
        assert_eq!(hf_prefix(&c.get("v").unwrap().model.files), Some("safetensors__"));
        let refused = [
            // Pickle weights: vLLM starts with --load-format safetensors.
            vllm("chat", &[file("pytorch_model.bin", "model"), file("config.json", "config")].concat()),
            // No config.json.
            vllm("chat", &[file("model.safetensors", "model"), file("params.json", "config")].concat()),
            // No weights.
            vllm("chat", &file("config.json", "config")),
            // A llama.cpp role.
            vllm(
                "chat",
                &[file("model.safetensors", "model"), file("config.json", "config"), file("p.gguf", "vision")].concat(),
            ),
            // vLLM serves chat here.
            vllm("embeddings", &[file("model.safetensors", "model"), file("config.json", "config")].concat()),
        ];
        for text in refused {
            assert!(Catalog::parse(&text).is_err(), "accepted: {text}");
        }
    }

    #[test]
    fn a_pytorch_model_has_one_code_file_and_takes_no_prompt() {
        let pytorch = |modality: &str, files: &[(&str, &str)]| {
            let mut text = format!(
                "[[model]]
id = \"p\"
engine = \"pytorch\"
modality = \"{modality}\"
license = \"MIT\"
"
            );
            for (name, role) in files {
                // No url: the files are in the model's folder already.
                text.push_str(&file(name, role).replace(
                    &format!(
                        "url = \"https://example.org/{name}\"
"
                    ),
                    "",
                ));
            }
            text
        };
        let c = Catalog::parse(&pytorch(
            "image",
            &[("sample.py", "code"), ("unet.pt", "weights"), ("vae.pt", "weights"), ("LICENSE", "extra")],
        ))
        .unwrap();
        let p = c.get("p").unwrap();
        assert_eq!(p.model.engine, Engine::PyTorch);
        assert_eq!(p.capabilities, [UNCONDITIONAL]);
        assert_eq!(p.file("code").unwrap().name, "sample.py");
        assert!(p.model.files.iter().all(|f| f.url.is_empty()), "a file without a URL has an empty one");
        let refused = [
            pytorch("image", &[("unet.pt", "weights")]),
            pytorch("image", &[("a.py", "code"), ("b.py", "code")]),
            pytorch("image", &[("sample.txt", "code")]),
            pytorch("image", &[("sample.py", "code"), ("unet.pt", "model")]),
            pytorch("chat", &[("sample.py", "code")]),
        ];
        for text in refused {
            assert!(Catalog::parse(&text).is_err(), "accepted: {text}");
        }
    }

    #[test]
    fn a_file_may_leave_out_its_url_but_a_url_is_https() {
        let without = file("a.gguf", "model").replace(
            "url = \"https://example.org/a.gguf\"
",
            "",
        );
        let c = Catalog::parse(&llama(&without)).unwrap();
        assert_eq!(c.get("m").unwrap().model.files[0].url, "");
        assert!(Catalog::parse(&llama(&file("a.gguf", "model").replace("https://", "http://"))).is_err());
    }

    #[test]
    fn refuses_bad_upstreams() {
        let up = |table: &str| {
            format!("[[model]]\nid = \"u\"\nengine = \"upstream\"\nmodality = \"chat\"\nlicense = \"x\"\n{table}")
        };
        let cases = [
            up(""),
            up("[model.upstream]\nbase_url = \"http://api.example.com/v1\"\nmodel = \"x\"\nkey_env = \"K\""),
            up("[model.upstream]\nbase_url = \"https://a/v1\"\nmodel = \"x\""),
            up("[model.upstream]\nbase_url = \"https://a/v1\"\nmodel = \"x\"\nkey_env = \"K\"\nkey_file = \"f\""),
            up("[model.upstream]\nbase_url = \"https://a/v1\"\nmodel = \"x\"\nkey = \"sk-123\""),
        ];
        for text in cases {
            assert!(Catalog::parse(&text).is_err(), "accepted: {text}");
        }
        let ok = up("[model.upstream]\nbase_url = \"http://127.0.0.1:9999/v1\"\nmodel = \"x\"\nkey_file = \"k.txt\"");
        assert!(Catalog::parse(&ok).is_ok());
    }

    #[test]
    fn a_chat_model_may_be_marked_as_calling_tools() {
        let up = |modality: &str, caps: &str| {
            format!(
                "[[model]]
id = \"u\"
engine = \"upstream\"
modality = \"{modality}\"
license = \"x\"
capabilities = {caps}
                 [model.upstream]
base_url = \"https://a/v1\"
model = \"x\"
key_env = \"K\""
            )
        };
        let c = Catalog::parse(&up("chat", "[\"tools\", \"vision\"]")).unwrap();
        assert_eq!(c.get("u").unwrap().capabilities, ["tools", "vision"]);
        assert!(Catalog::parse(&up("embeddings", "[\"tools\"]")).is_err(), "only a chat model calls tools");
        assert!(Catalog::parse(&up("chat", "[\"telepathy\"]")).is_err());
    }

    #[test]
    fn refuses_duplicates_and_bad_ids() {
        let one = format!("{}{}", llama(""), file("a.gguf", "model"));
        assert!(Catalog::parse(&format!("{one}\n{one}")).is_err());
        assert!(Catalog::parse(&one.replace("id = \"m\"", "id = \"a/b\"")).is_err());
    }

    #[test]
    fn loopback_http_is_only_loopback() {
        assert!(is_loopback_http("http://127.0.0.1:8000/v1"));
        assert!(is_loopback_http("http://[::1]:8000/v1"));
        assert!(is_loopback_http("http://localhost/v1"));
        assert!(!is_loopback_http("http://127.0.0.1.example.com/v1"));
        assert!(!is_loopback_http("https://127.0.0.1/v1"));
    }

    #[test]
    fn a_key_file_is_read_and_trimmed_and_never_echoed() {
        let dir = std::env::temp_dir().join(format!("ai-models-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("key.txt");
        std::fs::write(&path, "sk-secret-value\n").unwrap();
        assert_eq!(KeySource::File(path.clone()).read().unwrap(), "sk-secret-value");
        std::fs::write(&path, "sk-secret value").unwrap();
        let e = KeySource::File(path).read().unwrap_err();
        assert!(!e.contains("secret"), "{e}");
        let e = KeySource::Env("AI_MODELS_TEST_SURELY_UNSET".into()).read().unwrap_err();
        assert!(e.contains("AI_MODELS_TEST_SURELY_UNSET"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The shipped demo catalog must pin exactly what demo-models.tsv pins.
    #[test]
    fn the_demo_catalog_matches_demo_models_tsv() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/aws");
        let catalog = Catalog::load(&root.join("demo-catalog.toml")).unwrap();
        let tsv = std::fs::read_to_string(root.join("demo-models.tsv")).unwrap();
        let mut rows = 0;
        for line in tsv.lines().skip(1).filter(|l| !l.trim().is_empty()) {
            let col: Vec<&str> = line.split('\t').collect();
            let (model, file, license, url, sha, bytes) = (col[0], col[1], col[2], col[4], col[5], col[6]);
            let entry = catalog.get(model).unwrap_or_else(|| panic!("{model} is missing"));
            assert_eq!(entry.model.license, license, "{model}");
            let name = file.rsplit('/').next().unwrap();
            let f = entry.model.files.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("{model}/{name}"));
            assert_eq!(f.url, url);
            assert_eq!(f.sha256, sha);
            assert_eq!(f.bytes.to_string(), bytes);
            rows += 1;
        }
        let local_files: usize =
            catalog.models.iter().filter(|m| m.upstream.is_none()).map(|m| m.model.files.len()).sum();
        assert_eq!(rows, local_files, "the catalog has files the TSV lacks");
    }
}
