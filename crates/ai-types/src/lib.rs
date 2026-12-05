//! Shared, pure data types for 6529 AI: the five offers, the machine
//! profile, models, and API errors. No I/O lives here, so every crate can
//! depend on it.
//!
//! Crates add their own types in their own crate. A type moves here only
//! when two crates need it.

use serde::{Deserialize, Serialize};

mod fit;
pub use fit::{ModelBudget, RunsOn, CPU_ROOM_PERCENT, CPU_SUGGEST_BYTES, GPU_SHARE_PERCENT, MAC_RESERVE_BYTES};

/// The five things a provider can offer. What a provider offers is its own
/// choice; `ai-probe` only suggests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum Offer {
    /// Running models for others: chat, embeddings, images, speech to text
    /// and text to speech.
    Inference,
    /// Work sessions for agents' harnesses, such as Codex, in gVisor.
    /// Firecracker sessions are not built.
    Vm,
    /// Long-running apps for agents: websites, APIs, bots, databases.
    Hosting,
    /// Pinning and serving content by CID.
    Ipfs,
    /// Outbound internet traffic for agents' sessions and apps.
    InternetAccess,
}

impl Offer {
    pub const ALL: [Offer; 5] = [Offer::Inference, Offer::Vm, Offer::Hosting, Offer::Ipfs, Offer::InternetAccess];
}

/// Where one offer stands on this machine, as the service reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum OfferState {
    /// Turned off, or never turned on.
    Off,
    /// Turned on, and what it needs is starting.
    Starting {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    Running {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Turned off, and what it ran is ending: sessions, Kubo, the proxy or
    /// the engines.
    Stopping {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Turned on, but it could not start or stopped working. The other
    /// offers carry on.
    Failed { reason: String },
}

impl OfferState {
    pub fn as_str(&self) -> &'static str {
        match self {
            OfferState::Off => "off",
            OfferState::Starting { .. } => "starting",
            OfferState::Running { .. } => "running",
            OfferState::Stopping { .. } => "stopping",
            OfferState::Failed { .. } => "failed",
        }
    }

    /// The detail or the reason, whichever the state carries.
    pub fn detail(&self) -> Option<&str> {
        match self {
            OfferState::Off => None,
            OfferState::Starting { detail } | OfferState::Running { detail } | OfferState::Stopping { detail } => {
                detail.as_deref()
            }
            OfferState::Failed { reason } => Some(reason),
        }
    }

    /// Whether it is starting or stopping, so its state will change on its
    /// own.
    pub fn is_changing(&self) -> bool {
        matches!(self, OfferState::Starting { .. } | OfferState::Stopping { .. })
    }
}

/// One offer and its state, as `GET /ai/v1/offers` lists them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct OfferStatus {
    pub offer: Offer,
    #[serde(flatten)]
    pub state: OfferState,
}

/// A suggestion for one offer on this machine, with the reason a person reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct OfferSuggestion {
    pub offer: Offer,
    pub suggested: bool,
    /// Plain words, for example "2 GPUs with 141 GB each".
    pub reason: String,
    /// Limits that apply if the person turns the offer on, for example
    /// "cache only: the local drives are erased when the instance stops".
    pub limits: Vec<String>,
}

/// What `ai-probe` finds out about the machine.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct MachineProfile {
    pub os: Os,
    /// The CPU architecture, as Rust names it: "x86_64", "aarch64".
    pub arch: String,
    pub cpu: Cpu,
    pub memory_bytes: u64,
    /// True on Apple Silicon, where the GPU uses the same memory as the CPU.
    pub unified_memory: bool,
    pub gpus: Vec<Gpu>,
    pub disks: Vec<Disk>,
    pub virtualization: Virtualization,
    pub cloud: Option<Cloud>,
    /// None when the machine has no battery.
    pub on_battery: Option<bool>,
    /// Whether the machine has an address reachable from the internet.
    /// None when it wasn't checked.
    pub public_address: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum Os {
    Linux,
    Macos,
    Windows,
    #[default]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Cpu {
    pub model: String,
    pub physical_cores: u32,
    pub logical_cores: u32,
    /// The instructions 6529 AI's engines are built for that this CPU
    /// lacks, by the names Linux gives them in /proc/cpuinfo: "asimddp",
    /// "fphp" and "asimdhp" on 64-bit ARM, "avx2", "fma", "f16c" and
    /// "bmi2" on x86-64. Empty when it has them all, and when the probe
    /// can't tell. While it isn't empty, the service starts no engine.
    #[serde(default)]
    pub missing_features: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Gpu {
    pub vendor: GpuVendor,
    pub name: String,
    /// Dedicated memory. On unified-memory Macs this is the share the GPU
    /// may use, not the whole memory.
    pub memory_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Apple,
    Intel,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Disk {
    pub mount: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    /// True for storage that is erased when the machine stops, such as a
    /// cloud instance's local NVMe drives.
    pub ephemeral: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Virtualization {
    /// Linux KVM is usable, which Firecracker needs.
    pub kvm: bool,
    /// macOS's Virtualization framework is available.
    pub apple_virtualization: bool,
    /// Windows Hyper-V is available.
    pub hyper_v: bool,
    /// Windows Hypervisor Platform is turned on, which OpenVMM runs each
    /// session's VM through.
    #[serde(default)]
    pub hypervisor_platform: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Cloud {
    pub provider: CloudProvider,
    pub instance_type: Option<String>,
    /// Whether the provider charges for outbound traffic, so the person sees
    /// that before offering IPFS or internet access.
    pub charges_egress: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum CloudProvider {
    Aws,
    Gcp,
    Azure,
    Other,
}

/// The engines 6529 AI runs as separate programs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum Engine {
    LlamaCpp,
    WhisperCpp,
    StableDiffusionCpp,
    /// Apple's MLX, through mlx-lm's server, for chat models in MLX's
    /// safetensors on a Mac with Apple silicon. The Mac app carries it with
    /// a Python runtime; elsewhere the service refuses to serve a model with
    /// this engine.
    Mlx,
    /// vLLM's OpenAI-compatible server, for chat models in safetensors on
    /// Linux with NVIDIA GPUs. It comes from a Python environment that
    /// `vllm-install.sh` sets up apart from the packages.
    Vllm,
    /// No local program: an OpenAI-compatible API elsewhere, such as a
    /// closed model provider's, that this machine passes requests through to.
    Upstream,
    /// The model's own Python code on PyTorch, run in a session of the VM
    /// offer that reaches no host. The service's catalog name is
    /// `pytorch`, as the registry's.
    #[serde(rename = "pytorch")]
    PyTorch,
}

/// What a model does, which decides the API routes it answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum Modality {
    /// `/v1/chat/completions` and `/v1/completions`; images as input when
    /// the model has a vision file.
    Chat,
    /// `/v1/embeddings`.
    Embeddings,
    /// `/v1/images/generations`.
    Image,
    /// `/v1/audio/transcriptions`.
    SpeechToText,
    /// `/v1/audio/speech`: text in, spoken audio out, from a llama.cpp
    /// model with a speech file.
    TextToSpeech,
}

/// One file of a model, pinned by hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFile {
    /// The file's name inside the model's folder.
    pub name: String,
    /// Empty for a catalog file that gives no URL: one that must already
    /// be in the model's folder, such as a model its owner trained.
    pub url: String,
    /// Other URLs that serve the same bytes, tried in order when `url`
    /// fails or sends wrong bytes: further IPFS gateways, for a registry
    /// model. A catalog gives none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrors: Vec<String>,
    /// Lowercase hex SHA-256 of the file.
    pub sha256: String,
    pub bytes: u64,
    /// What the engine uses the file for, for example "model", "vision",
    /// "text-encoder", "vae", "shard".
    pub role: String,
}

/// A model 6529 AI can serve.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelDescriptor {
    /// The name clients ask for, for example "qwen3.8-27b".
    pub id: String,
    pub engine: Engine,
    pub modality: Modality,
    /// SPDX identifier, for example "Apache-2.0".
    pub license: String,
    pub files: Vec<ModelFile>,
}

/// The error body every API returns, in OpenAI's shape.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ApiError {
    pub error: ApiErrorBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ApiErrorBody {
    pub message: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub code: String,
}

impl ApiError {
    pub fn new(code: &str, kind: &str, message: impl Into<String>) -> Self {
        ApiError { error: ApiErrorBody { message: message.into(), kind: kind.to_string(), code: code.to_string() } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_use_kebab_case_names() {
        let names: Vec<String> = Offer::ALL.iter().map(|o| serde_json::to_string(o).unwrap()).collect();
        assert_eq!(names, ["\"inference\"", "\"vm\"", "\"hosting\"", "\"ipfs\"", "\"internet-access\""]);
    }

    #[test]
    fn offer_states_read_and_write_flat() {
        let failed = OfferStatus { offer: Offer::Ipfs, state: OfferState::Failed { reason: "no Kubo".into() } };
        let v = serde_json::to_value(&failed).unwrap();
        assert_eq!(v, serde_json::json!({"offer": "ipfs", "state": "failed", "reason": "no Kubo"}));
        assert_eq!(serde_json::from_value::<OfferStatus>(v).unwrap(), failed);
        let off = serde_json::to_value(OfferStatus { offer: Offer::Vm, state: OfferState::Off }).unwrap();
        assert_eq!(off, serde_json::json!({"offer": "vm", "state": "off"}));
        let running = OfferState::Running { detail: Some("peer 12D3".into()) };
        assert_eq!((running.as_str(), running.detail()), ("running", Some("peer 12D3")));
        assert!(!running.is_changing());
        let stopping = OfferStatus { offer: Offer::Vm, state: OfferState::Stopping { detail: None } };
        assert_eq!(serde_json::to_value(&stopping).unwrap(), serde_json::json!({"offer": "vm", "state": "stopping"}));
        assert!(stopping.state.is_changing());
    }

    #[test]
    fn api_error_has_openai_shape() {
        let e = ApiError::new("model_not_found", "invalid_request_error", "no model named x");
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["error"]["code"], "model_not_found");
        assert_eq!(v["error"]["type"], "invalid_request_error");
    }
}
