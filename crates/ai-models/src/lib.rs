//! Fetches model files from pinned URLs and checks each file's size and SHA-256.
//!
//! `catalog` reads the list of models this machine can serve; `registry`
//! reads and builds the interim registry on IPFS, whose models need no
//! catalog; `fetch` puts their files on disk under a disk budget; `gguf`
//! checks a llama.cpp model's tensor layout against the pinned llama.cpp's
//! type sizes; `hf` reads a vLLM model's shape from its `config.json`;
//! `lora` checks a LoRA file and names the base family of it and of each
//! image model; `territory` compares a license's territories with the
//! provider's.

pub mod catalog;
pub mod fetch;
pub mod gguf;
pub mod hf;
pub mod lora;
pub mod registry;
pub mod territory;
pub mod tls;

pub use catalog::{
    hf_prefix, is_loopback_http, Catalog, CatalogEntry, CatalogError, KeySource, UpstreamSpec, EXTRA_ROLE, SD_ROLES,
    VLLM_ROLES,
};
pub use fetch::{
    folder_name, gb, hex, url_allowed, BoxFuture, ByteStream, FetchError, Fetcher, Progress, StreamSource,
    DEFAULT_CONNECTIONS, SEGMENT_MIN_BYTES,
};

/// What a model's files say about the memory its engine holds beside
/// them: a llama.cpp model's GGUF headers, or a vLLM model's
/// `config.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    Gguf(gguf::ModelShape),
    Hf(hf::HfShape),
}

impl Shape {
    pub fn gguf(&self) -> Option<&gguf::ModelShape> {
        match self {
            Shape::Gguf(s) => Some(s),
            Shape::Hf(_) => None,
        }
    }

    pub fn hf(&self) -> Option<&hf::HfShape> {
        match self {
            Shape::Hf(s) => Some(s),
            Shape::Gguf(_) => None,
        }
    }
}

/// The shape of `model` from its files in `dir`, for the engines that
/// have one: None until the files are here, and for every other engine.
pub fn model_shape(model: &ai_types::ModelDescriptor, dir: &std::path::Path) -> Option<Shape> {
    match model.engine {
        ai_types::Engine::LlamaCpp => gguf::model_shape(model, dir).map(Shape::Gguf),
        ai_types::Engine::Vllm | ai_types::Engine::Mlx => hf::model_shape(model, dir).map(Shape::Hf),
        _ => None,
    }
}
