//! The command line each engine starts with: loopback and a port drawn per
//! run, the model's files placed by their roles, the flags its engine and
//! modality need, and the context, slots and extra arguments that the
//! catalog and the config give.

use std::fmt;
use std::path::{Path, PathBuf};

use ai_models::hf::{HfShape, KV_VALUE_BYTES};
use ai_models::{CatalogEntry, Shape};
use ai_types::{Engine, Modality};

/// Where the engine programs are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EngineBins {
    pub llama_server: Option<PathBuf>,
    pub whisper_server: Option<PathBuf>,
    pub sd_server: Option<PathBuf>,
    /// The `vllm` program of the Python environment `vllm-install.sh`
    /// makes.
    pub vllm: Option<PathBuf>,
    /// The MLX engine's folder, on a Mac: a Python runtime, `bin/python3`,
    /// with MLX and mlx-lm, and `serve.py`, which runs mlx-lm's server
    /// behind the service's checks (deploy/release/macos/mlx).
    pub mlx: Option<PathBuf>,
}

/// Every engine's CUDA counts GPUs in PCI bus order, as nvidia-smi does.
pub const CUDA_DEVICE_ORDER: (&str, &str) = ("CUDA_DEVICE_ORDER", "PCI_BUS_ID");

/// What the machine decides for a model: GPUs, context, slots.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServeOptions {
    /// `CUDA_VISIBLE_DEVICES`, such as "0,1": indices in PCI bus order,
    /// as nvidia-smi numbers the GPUs, or UUIDs.
    pub gpus: Option<String>,
    /// Context length in tokens (llama.cpp `-c`).
    pub context: Option<u32>,
    /// Parallel request slots (llama.cpp `-np`).
    pub parallel: Option<u32>,
    /// More flags, after the model's own.
    pub args: Vec<String>,
    /// The engine's working folder.
    pub work_dir: Option<PathBuf>,
    /// The computer's memory in bytes, when known. A Mac with little of it
    /// gives a chat model a smaller default context.
    pub memory_bytes: Option<u64>,
    /// The memory the GPU may use, when known: on a Mac, the share of the
    /// memory Metal gives it. A Mac runs an image model's text encoders on
    /// the CPU when the model is too big for that share.
    pub gpu_bytes: Option<u64>,
    /// Each NVIDIA GPU's memory in bytes, by its CUDA index, from the
    /// probe; empty without one. vLLM's tensor-parallel group and the
    /// memory it reserves come from the GPUs it runs on.
    pub nvidia_gpus: Vec<u64>,
    /// The memory one session of the VM offer may use, for a pytorch
    /// model, whose session takes all of it.
    pub session_bytes: Option<u64>,
    /// A small model that proposes tokens for a llama.cpp model to check
    /// (`--model-draft`).
    pub draft: Option<Draft>,
    /// The type of a llama.cpp model's KV cache, keys and values (`-ctk`,
    /// `-ctv`), such as `q8_0`; None leaves llama.cpp's 16-bit default.
    pub kv_cache: Option<String>,
    /// `--cache-reuse`: the shortest run of tokens llama-server moves
    /// within its cache to reuse it; None leaves it off.
    pub cache_reuse: Option<u32>,
    /// Slots the service sized from the room the fit check found
    /// ([`sized_slots_flags`]); None leaves llama-server's 4, or the
    /// config's `parallel`.
    pub slots: Option<u32>,
}

/// A draft model's files, as llama-server and the fit check need them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    /// Its catalog ID or registry name, for the log.
    pub name: String,
    /// Its `model` file, the first shard of a split one.
    pub model: PathBuf,
    /// The bytes of its files.
    pub bytes: u64,
    /// Its shape from its GGUF headers, once its files are here.
    pub shape: Option<ai_models::gguf::ModelShape>,
}

/// A program to run.
#[derive(Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<PathBuf>,
    /// The loopback port the program listens on.
    pub port: u16,
}

impl fmt::Debug for Launch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The environment can carry the engine's key, so it stays out of logs.
        let names: Vec<&str> = self.env.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("Launch")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("env", &names)
            .field("cwd", &self.cwd)
            .field("port", &self.port)
            .finish()
    }
}

impl fmt::Display for Launch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.program.display())?;
        for a in &self.args {
            write!(f, " {a}")?;
        }
        Ok(())
    }
}

/// The CPU threads an engine picks for itself when its command line
/// doesn't say.
pub fn default_threads(engine: Engine, physical_cores: u32, logical_cores: u32) -> u32 {
    let n = match engine {
        // whisper.cpp takes at most 4.
        Engine::WhisperCpp => logical_cores.min(4),
        // llama.cpp and stable-diffusion.cpp take the physical cores.
        _ => physical_cores,
    };
    n.max(1)
}

const THREAD_FLAGS: [&str; 2] = ["-t", "--threads"];

impl Launch {
    /// The thread count the command line sets; the last one given wins,
    /// as it does in each engine.
    pub fn threads(&self) -> Option<u32> {
        let mut found = None;
        let mut args = self.args.iter();
        while let Some(a) = args.next() {
            if THREAD_FLAGS.contains(&a.as_str()) {
                found = args.next().and_then(|v| v.parse().ok());
            } else if let Some(v) = a.strip_prefix("--threads=") {
                found = v.parse().ok();
            }
        }
        found
    }

    /// Sets the thread count, replacing any the command line gave. All
    /// three engines take `--threads`.
    pub fn set_threads(&mut self, n: u32) {
        let mut kept = Vec::with_capacity(self.args.len() + 2);
        let mut args = std::mem::take(&mut self.args).into_iter();
        while let Some(a) = args.next() {
            if THREAD_FLAGS.contains(&a.as_str()) {
                args.next();
            } else if !a.starts_with("--threads=") {
                kept.push(a);
            }
        }
        kept.extend(["--threads".to_string(), n.max(1).to_string()]);
        self.args = kept;
    }
}

/// The context, in tokens, a llama.cpp model that chats gets when the
/// config sets none.
pub const CHAT_CONTEXT: u32 = 16384;

/// The context llama-server gets when the config names none. Without `-c`,
/// llama.cpp takes the model's trained context, often 128K or 256K
/// tokens, and shrinks it only until it fits the GPU's free memory. On a
/// Mac the GPU's memory is the memory macOS and every app run in, so that
/// cache leaves them little and pushes the Mac into swap, where a model
/// writes a token a second. On a GPU of its own the cache takes what is
/// free when the engine starts: `qwen3-0.6b` took its 40,960 tokens, 5,372
/// MiB of an L4, while the fit check counted 4,096, and a vLLM model
/// started beside it then had too little for its KV cache. With a context
/// of its own the engine takes what the fit check counts. 16K tokens take
/// a few GB for a 30 GB model, which the fit estimate's 15% beside the
/// files covers.
///
/// The memory the cache goes in decides: on a Mac its memory
/// (`memory_bytes`); elsewhere the memory of the NVIDIA GPUs the model
/// runs on (`nvidia_gpus`, those `gpus` names), or, with none, the
/// computer's. At [`SMALL_MEMORY_BYTES`] or less a chat model gets
/// [`SMALL_MEMORY_CONTEXT`]. There a small model's 16K-token cache is
/// about as big as the model: a 2.5 GB model takes about 5 GB, which with
/// macOS and a browser fills an 8 GB Mac and freezes it in swap, as a
/// tester's did. Unknown memory counts as large.
fn default_context(modality: Modality, mac: bool, opts: &ServeOptions) -> Option<u32> {
    match modality {
        Modality::Embeddings => return None,
        Modality::TextToSpeech => return Some(SPEECH_CONTEXT),
        _ => {}
    }
    let memory =
        if mac || opts.nvidia_gpus.is_empty() { opts.memory_bytes } else { Some(visible_gpus(opts).iter().sum()) };
    let small = memory.is_some_and(|m| m > 0 && m <= SMALL_MEMORY_BYTES);
    Some(if small { SMALL_MEMORY_CONTEXT } else { CHAT_CONTEXT })
}

/// The memory at or below which a Mac, a GPU or a computer counts as
/// small: 12 GiB, so 8 GB Macs and GPUs, and not 16 GB ones.
pub const SMALL_MEMORY_BYTES: u64 = 12 << 30;

/// The context a chat model gets in small memory when the config sets
/// none.
pub const SMALL_MEMORY_CONTEXT: u32 = 4096;

/// The context a text-to-speech model gets when the config sets none. The
/// service sends it one piece of text at a time (`ai_api::speak`): at most
/// 250 characters and 1,000 audio frames, with the model's voice prompt, in
/// fewer tokens than this. Chatterbox Turbo was trained on 8,196.
pub const SPEECH_CONTEXT: u32 = 4096;

/// The slots a text-to-speech model gets when the config sets none: one,
/// so each request has the whole context, and a second waits for the first.
pub const SPEECH_PARALLEL: u32 = 1;

/// The part of the GPU's memory, in percent, a model's files may take,
/// from the rule the service's fit check and the page's estimate use
/// (`ai_types::ModelBudget`).
pub use ai_types::GPU_SHARE_PERCENT;

/// The file roles stable-diffusion.cpp's `te` module runs: its text
/// encoders.
const TEXT_ENCODER_ROLES: [&str; 4] = ["llm", "clip_l", "clip_g", "t5xxl"];

/// Whether stable-diffusion.cpp runs the model's text encoders on the CPU,
/// with `--backend te=cpu`: on a Mac, when the model's files are more than
/// the GPU's share for them, so it wouldn't fit otherwise.
///
/// On a Mac the GPU may use only part of the memory: two thirds on a Mac
/// with 32 GB or less, three quarters above. Every buffer it computes with
/// counts toward that share, and macOS fails a computation that would pass
/// it ("Insufficient Memory"), after which the engine must start again. A
/// text encoder on the CPU keeps its weights out of that share: 7.7 GB of
/// ERNIE-Image-Turbo's 24.1 GB. It runs once for each prompt, and the CPU
/// takes seconds longer at it than the GPU (an estimate: nobody has timed
/// it here). Elsewhere a GPU has memory of its own, and stable-diffusion.cpp
/// places the weights by itself.
fn text_encoders_on_cpu(entry: &CatalogEntry, unified_memory: bool, gpu_bytes: Option<u64>) -> bool {
    let Some(gpu) = gpu_bytes.filter(|&g| g > 0 && unified_memory) else { return false };
    let files = &entry.model.files;
    let weights: u64 =
        files.iter().filter(|f| ai_models::catalog::SD_ROLES.contains(&f.role.as_str())).map(|f| f.bytes).sum();
    let encoders = files.iter().any(|f| TEXT_ENCODER_ROLES.contains(&f.role.as_str()));
    encoders && weights > gpu / 100 * GPU_SHARE_PERCENT
}

/// The flags that make sd-server apply a LoRA as it computes, on a Mac.
///
/// For a model of 16-bit weights sd-server's default merges a LoRA into
/// the weights in place before it samples. On a Mac that add runs on
/// weights in Metal's buffers, and Metal can't run it there: sd-server
/// stops with "cannot run the operation (ADD)", as it did for SDXL with
/// an SDXL LoRA on an M1. Applied as it computes, the LoRA leaves the
/// weights alone. Elsewhere the default stands: on a GPU of its own the
/// merge works, and each step then runs at the model's own speed.
fn lora_apply_flags(mac: bool) -> &'static [&'static str] {
    if mac {
        &["--lora-apply-mode", "at_runtime"]
    } else {
        &[]
    }
}

/// What a model's engine holds beside its files while it serves, as the
/// fit check counts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Working {
    /// The bytes.
    pub bytes: u64,
    /// The tokens of context `bytes` counts for a llama.cpp model; None
    /// for another engine.
    pub context: Option<u32>,
}

/// The context counted for a llama.cpp model whose command line has no
/// `-c`, as an embeddings model's, or `-c 0`, the model's own: llama.cpp
/// then sizes it to the GPU's free memory, down to its `--fit-ctx`
/// default, 4096 tokens (common.h of the pinned commit).
pub const FIT_MIN_CONTEXT: u32 = 4096;

/// llama.cpp's physical batch by default, n_ubatch: 512 tokens.
const UBATCH: u64 = 512;

/// The KV cache counted for each token of context when a model's header
/// can't be read yet, as before its download: 128 KiB, in 16-bit keys and
/// values. Dense models of 0.6B to 14B parameters keep 112 KiB to 160 KiB:
/// Qwen3-0.6B 112 KiB by its header, Llama 3.1 8B 128 KiB and Qwen3-14B
/// 160 KiB by their published shapes. An estimate.
pub const KV_PER_TOKEN_ESTIMATE: u64 = 128 << 10;

/// The vocabulary counted when a model's header can't be read yet:
/// Qwen3's, 151,936 tokens. An estimate.
const VOCAB_ESTIMATE: u64 = 151_936;

/// What stable-diffusion.cpp holds beside an image model's weights while
/// it makes an image: 2 GiB, the largest compute reserve its own planner
/// keeps for one part of a model (backend_fit.cpp of the pinned commit:
/// 2048 MiB for the diffusion model and for the text encoders, 1024 MiB
/// for the VAE). The service starts sd-server with no image size, and
/// each request names its own, so the check can't count by size. On an
/// M1 with 16 GB, sdxl-base-1.0 made a 1024 by 1024 image within its
/// files and this, served alone.
pub const IMAGE_WORKING_BYTES: u64 = 2 << 30;

/// What whisper.cpp holds beside a speech model: 1 GiB, an estimate for
/// its largest model's caches and buffers. Nobody has measured it here.
pub const SPEECH_WORKING_BYTES: u64 = 1 << 30;

/// What llama-server holds for a text-to-speech model's speech file while
/// it speaks, beside the KV cache and compute the model's own header gives:
/// the voice encoder's, the code predictor's and the vocoder's buffers. On
/// a c7i.4xlarge with 16 vCPUs, Chatterbox Turbo, 989 MiB of files, served
/// with `-c 4096 -np 1`, held 2,599 MiB resident once it had spoken 14.8
/// seconds. Its 24 layers 1,024 wide and 56,839 tokens give 539 MiB of KV
/// cache and compute at 4,096 tokens, which leaves 1,071 MiB. On Windows
/// its peak working set was 2,212 MiB.
pub const SPEECH_FILE_WORKING_BYTES: u64 = 1 << 30;

/// The memory a pytorch model's session may use when the VM offer's
/// limit isn't known: 2,048 MiB, the offer's default for one session.
pub const PYTORCH_SESSION_BYTES: u64 = 2048 << 20;

/// The bytes a cache type takes for each value, as numerator and
/// denominator, for llama.cpp's `-ctk` and `-ctv` names; None for one
/// this doesn't know, which counts as 16-bit.
fn cache_type_bytes(name: &str) -> Option<(u64, u64)> {
    Some(match name {
        "f32" => (4, 1),
        "f16" | "bf16" => (2, 1),
        "q8_0" => (34, 32),
        "q5_1" => (24, 32),
        "q5_0" => (22, 32),
        "q4_1" => (20, 32),
        "q4_0" | "iq4_nl" => (18, 32),
        _ => return None,
    })
}

/// The value the last of `flags` takes in `args`: as llama.cpp reads its
/// command line, a later flag wins.
fn last_value<'a>(args: impl Iterator<Item = &'a String>, flags: &[&str]) -> Option<&'a str> {
    let mut found = None;
    let mut it = args;
    while let Some(a) = it.next() {
        if flags.contains(&a.as_str()) {
            found = it.next().map(String::as_str);
        }
    }
    found
}

/// The context of one request to llama-server for `entry`: the config's,
/// else the service's default. None for one with none, as an embeddings
/// model.
fn request_context(entry: &CatalogEntry, opts: &ServeOptions, mac: bool) -> Option<u32> {
    opts.context.or_else(|| default_context(entry.model.modality, mac, opts))
}

/// The tokens llama-server's cache holds for `entry`, as [`launch_for`]
/// builds its command line: the last `-c` among the catalog's and the
/// config's flags, else the one the service passes, which with slots
/// sized from the room is the request's context for every 4 slots. None
/// when it gets none, or `-c 0`, the model's own.
fn llama_context(entry: &CatalogEntry, opts: &ServeOptions, mac: bool) -> Option<u32> {
    let c = match last_value(entry.args.iter().chain(opts.args.iter()), &["-c", "--ctx-size"]) {
        Some(v) => v.parse().ok(),
        None => request_context(entry, opts, mac).map(|c| pool_context(c, sized(opts))),
    };
    c.filter(|&c| c > 0)
}

/// The slots the service sized, unless the config's `parallel` sets the
/// slots itself.
fn sized(opts: &ServeOptions) -> Option<u32> {
    opts.slots.filter(|_| opts.parallel.is_none())
}

/// The cache's tokens for slots sized from the room: the request's
/// `context` for every 4 slots, so each slot keeps the share it has with
/// llama-server's own 4 slots, and any one request can still take
/// `context`.
fn pool_context(context: u32, slots: Option<u32>) -> u32 {
    match slots {
        Some(n) if n > 4 => context.saturating_mul(n) / 4,
        _ => context,
    }
}

/// The flags of slots sized from the room: `n` slots in one cache that
/// they share (`-kvu`), each request held to `context` tokens. With `-np`
/// given and no `-kvu`, llama-server would split the cache into `n`
/// equal parts, each a fraction of `context`.
pub fn sized_slots_flags(n: u32, context: u32) -> Vec<String> {
    vec!["-np".into(), n.to_string(), "-kvu".into(), "--kv-unified-per-slot".into(), context.to_string()]
}

/// The flags the service passes llama-server for speed, before the
/// catalog's and the config's own, so theirs win: the KV cache's type,
/// prompt reuse, and the draft model with the speculative decoding that
/// uses it. llama.cpp `b12110` loads a draft from `--model-draft` alone
/// and then frees it again: it decodes with a draft only when
/// `--spec-type draft-simple` names that kind.
pub fn speed_flags(opts: &ServeOptions) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(t) = &opts.kv_cache {
        args.extend(["-ctk".into(), t.clone(), "-ctv".into(), t.clone()]);
    }
    if let Some(n) = opts.cache_reuse {
        args.extend(["--cache-reuse".into(), n.to_string()]);
    }
    if let Some(d) = &opts.draft {
        args.extend(["--model-draft".into(), path_arg(&d.model), "--spec-type".into(), "draft-simple".into()]);
    }
    args
}

/// What a draft model holds while it drafts, as the fit check counts it:
/// llama-server gives the draft the model's context, slots and batch,
/// and its own KV cache, 16-bit unless `-ctkd` and `-ctvd` say, so its
/// KV cache counts the same tokens at the draft's width. Then its compute
/// buffers, by the rule [`working_on`] gives the model. Without its
/// headers, its files are counted a second time.
fn draft_working(draft: &Draft, tokens: u64, batch: u64, args: &[&String]) -> u64 {
    let Some(s) = &draft.shape else { return draft.bytes };
    let type_of = |flags: &[&str]| last_value(args.iter().copied(), flags).and_then(cache_type_bytes).unwrap_or((2, 1));
    let ((kn, kd), (vn, vd)) = (
        type_of(&["-ctkd", "--cache-type-k-draft", "--spec-draft-type-k"]),
        type_of(&["-ctvd", "--cache-type-v-draft", "--spec-draft-type-v"]),
    );
    let per_token = |(k, v): (u64, u64)| k * kn / kd + v * vn / vd;
    let window = s.window.map_or(tokens, |w| tokens.min(w + batch));
    let kv = tokens * per_token(s.full) + window * per_token(s.windowed);
    let vocab = if s.vocab > 0 { s.vocab } else { VOCAB_ESTIMATE };
    kv + batch * vocab * 4 * 14 / 10
}

/// The bytes of the draft model's files, which the fit check counts with
/// the model's.
pub fn draft_files(opts: &ServeOptions) -> u64 {
    opts.draft.as_ref().map_or(0, |d| d.bytes)
}

/// What `entry`'s engine holds beside its files while it serves, with the
/// flags the service passes on this computer. `shape` comes from a
/// llama.cpp model's GGUF headers, or a vLLM model's `config.json`, once
/// its files are here (`ai_models::model_shape`); without it, the
/// estimates above stand in.
///
/// llama.cpp: the KV cache, the context's tokens times what each takes in
/// the cache types `-ctk` and `-ctv` name, 16-bit by default, with a layer
/// that has a sliding window keeping the window and a batch. `-np` doesn't
/// change it: the slots share the context's tokens. Then the compute
/// buffers, which grow with the logits of a batch, its tokens (512, or
/// what `-ub` names) times the vocabulary times 4 bytes: Qwen3-0.6B's took
/// 1.4 times that on an M1 (393 MiB on the GPU and 24 MiB on the CPU, with
/// -c 16384), and the check counts 1.4 times for every model. A vision
/// projector's work isn't counted; a text-to-speech model's speech file
/// adds [`SPEECH_FILE_WORKING_BYTES`]. stable-diffusion.cpp: `IMAGE_WORKING_BYTES`. whisper.cpp:
/// `SPEECH_WORKING_BYTES`. vLLM: [`vllm_working`]. PyTorch: its session's
/// memory limit, the VM offer's most for one session (`session_bytes`,
/// else [`PYTORCH_SESSION_BYTES`]), beyond its files. An upstream holds
/// nothing here.
pub fn working(entry: &CatalogEntry, opts: &ServeOptions, shape: Option<&Shape>) -> Working {
    working_on(entry, opts, shape, cfg!(target_os = "macos"))
}

/// [`working`] on a Mac (`mac`) or on another computer, so a test can
/// replay either.
pub fn working_on(entry: &CatalogEntry, opts: &ServeOptions, shape: Option<&Shape>, mac: bool) -> Working {
    match entry.model.engine {
        Engine::LlamaCpp => {
            let shape = shape.and_then(Shape::gguf);
            let ctx = llama_context(entry, opts, mac).unwrap_or(FIT_MIN_CONTEXT);
            let speed = speed_flags(opts);
            let args = || speed.iter().chain(entry.args.iter()).chain(opts.args.iter());
            let type_of = |flags: &[&str]| last_value(args(), flags).and_then(cache_type_bytes).unwrap_or((2, 1));
            let ((kn, kd), (vn, vd)) = (type_of(&["-ctk", "--cache-type-k"]), type_of(&["-ctv", "--cache-type-v"]));
            let per_token = |(k, v): (u64, u64)| k * kn / kd + v * vn / vd;
            let tokens = u64::from(ctx);
            let batch = last_value(args(), &["-ub", "--ubatch-size"]).and_then(|v| v.parse().ok()).filter(|&b| b > 0);
            let batch = batch.unwrap_or(UBATCH);
            let (kv, vocab) = match shape {
                Some(s) => {
                    let window = s.window.map_or(tokens, |w| tokens.min(w + batch));
                    let kv = tokens * per_token(s.full) + window * per_token(s.windowed);
                    (kv, if s.vocab > 0 { s.vocab } else { VOCAB_ESTIMATE })
                }
                // The estimate is in 16-bit values: half keys, half values.
                None => (tokens * per_token((KV_PER_TOKEN_ESTIMATE / 4, KV_PER_TOKEN_ESTIMATE / 4)), VOCAB_ESTIMATE),
            };
            let compute = batch * vocab * 4 * 14 / 10;
            let speech =
                if entry.file(ai_models::catalog::SPEECH_ROLE).is_some() { SPEECH_FILE_WORKING_BYTES } else { 0 };
            let all: Vec<&String> = args().collect();
            let draft = opts.draft.as_ref().map_or(0, |d| draft_working(d, tokens, batch, &all));
            Working { bytes: kv + compute + speech + draft, context: Some(ctx) }
        }
        Engine::StableDiffusionCpp => Working { bytes: IMAGE_WORKING_BYTES, context: None },
        Engine::WhisperCpp => Working { bytes: SPEECH_WORKING_BYTES, context: None },
        Engine::Vllm => vllm_working(entry, opts, shape.and_then(Shape::hf)),
        Engine::Mlx => mlx_working(entry, opts, shape.and_then(Shape::hf)),
        Engine::PyTorch => {
            let session = opts.session_bytes.unwrap_or(PYTORCH_SESSION_BYTES);
            Working { bytes: session.saturating_sub(entry.total_bytes()), context: None }
        }
        Engine::Upstream => Working { bytes: 0, context: None },
    }
}

/// Why a vLLM model doesn't start on a computer without what vLLM needs.
pub const VLLM_HERE: &str = "its engine, vLLM, runs on Linux with an NVIDIA GPU, once vllm-install.sh has set it up \
     and [engines] vllm in the config names it";

/// The part of each GPU's memory vLLM may take, in thousandths, unless the
/// catalog's or the config's flags give `--gpu-memory-utilization`: 0.90,
/// vLLM's own default. vLLM keeps its weights, its working buffers and its
/// KV cache within it, and fills what the weights and buffers leave with
/// the cache. The rest is for other programs on the GPU, and for another
/// model the service serves beside it.
pub const VLLM_GPU_SHARE_MILLI: u64 = 900;

/// What vLLM holds on each GPU beside its weights and its KV cache, as the
/// fit check counts it: the activations of its largest batch, its CUDA
/// graphs, and CUDA's and NCCL's own buffers. An estimate; deploy/aws's
/// vLLM test logs the numbers vLLM measures at its start.
pub const VLLM_BUFFERS_PER_GPU: u64 = 2 << 30;

/// The context the fit check counts for a vLLM model whose context isn't
/// set: the service then starts it with `--max-model-len auto`, which
/// takes the longest context the KV cache holds, and vLLM refuses to start
/// below this.
pub const VLLM_MIN_CONTEXT: u32 = 4096;

/// The visible GPUs vLLM would run on, by CUDA index: those `gpus` names,
/// or every NVIDIA GPU. An index the probe didn't see counts no memory.
fn visible_gpus(opts: &ServeOptions) -> Vec<u64> {
    match &opts.gpus {
        Some(list) => list
            .split(',')
            .filter_map(|i| i.trim().parse::<usize>().ok())
            .map(|i| opts.nvidia_gpus.get(i).copied().unwrap_or(0))
            .collect(),
        None => opts.nvidia_gpus.clone(),
    }
}

/// The tensor-parallel size the service gives vLLM for `visible` GPUs:
/// the largest power of two of them that splits the model's heads
/// ([`HfShape::splits`]). vLLM needs a size that divides the heads, and a
/// machine's GPUs come in powers of two; on 6 GPUs a model runs on 4.
fn tensor_parallel(visible: usize, shape: Option<&HfShape>) -> u64 {
    let mut size = 1u64;
    while size * 2 <= visible as u64 && shape.is_none_or(|s| s.splits(size * 2)) {
        size *= 2;
    }
    size
}

/// The value one of `flags` takes last in `args`, given as `--flag value`
/// or `--flag=value`, as vLLM's argument parser reads its command line.
fn last_flag<'a>(args: impl Iterator<Item = &'a String>, flags: &[&str]) -> Option<&'a str> {
    let mut found = None;
    let mut it = args;
    while let Some(a) = it.next() {
        if flags.contains(&a.as_str()) {
            found = it.next().map(String::as_str);
        } else if let Some((flag, v)) = a.split_once('=') {
            if flags.contains(&flag) {
                found = Some(v);
            }
        }
    }
    found
}

/// How vLLM will run `entry` with `opts`: the GPUs its group takes, their
/// memory, and the context its command line names.
struct VllmPlan {
    /// GPUs in the tensor-parallel group, times pipeline stages.
    gpus: u64,
    /// Their memory, from the probe.
    gpu_bytes: u64,
    /// `--gpu-memory-utilization`, in thousandths.
    share_milli: u64,
    /// The context the command line names; None for `auto`.
    context: Option<u32>,
    tensor_parallel: u64,
}

fn vllm_plan(entry: &CatalogEntry, opts: &ServeOptions, shape: Option<&HfShape>) -> VllmPlan {
    let args = || entry.args.iter().chain(opts.args.iter());
    let visible = visible_gpus(opts);
    let number = |flags: &[&str]| last_flag(args(), flags).and_then(|v| v.parse::<u64>().ok()).filter(|&n| n > 0);
    let tp = number(&["--tensor-parallel-size", "-tp"]).unwrap_or_else(|| tensor_parallel(visible.len(), shape));
    let pp = number(&["--pipeline-parallel-size", "-pp"]).unwrap_or(1);
    let gpus = tp * pp;
    let gpu_bytes = visible.iter().take(gpus as usize).sum();
    let share_milli = last_flag(args(), &["--gpu-memory-utilization"])
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|f| *f > 0.0 && *f <= 1.0)
        .map_or(VLLM_GPU_SHARE_MILLI, |f| ((f * 1000.0).round() as u64).max(1));
    // `auto` and -1 name no number: vLLM then takes what fits.
    let context = match last_flag(args(), &["--max-model-len"]) {
        Some(v) => v.parse().ok(),
        None => opts.context,
    }
    .filter(|&c| c > 0);
    VllmPlan { gpus, gpu_bytes, share_milli, context, tensor_parallel: tp }
}

/// What vLLM holds beside a model's files, as the fit check counts it.
///
/// vLLM takes its share of each GPU in its group at start
/// (`--gpu-memory-utilization`, [`VLLM_GPU_SHARE_MILLI`] unless the flags
/// say), weights included, and keeps the KV cache in what the weights and
/// buffers leave. So beside its files it holds that share less the files.
/// It can start only when the files, [`VLLM_BUFFERS_PER_GPU`] on each GPU
/// and the KV cache of one request of the whole context fit in the share:
/// the context its command line names, or [`VLLM_MIN_CONTEXT`] with
/// `auto`. When they don't, it counts what the GPUs would need for that,
/// at the same share, which is more than they have, and the check refuses
/// the model with that number.
///
/// The KV cache takes each token's keys and values from `shape`, the
/// model's `config.json`, once it is here, in 16-bit values, or 8-bit with
/// `--kv-cache-dtype fp8`; without it, [`KV_PER_TOKEN_ESTIMATE`].
pub fn vllm_working(entry: &CatalogEntry, opts: &ServeOptions, shape: Option<&HfShape>) -> Working {
    let plan = vllm_plan(entry, opts, shape);
    let fp8 = last_flag(entry.args.iter().chain(opts.args.iter()), &["--kv-cache-dtype"])
        .is_some_and(|t| t.starts_with("fp8"));
    let value_bytes = if fp8 { 1 } else { KV_VALUE_BYTES };
    let tokens = u64::from(plan.context.unwrap_or(VLLM_MIN_CONTEXT));
    let kv = match shape {
        Some(s) => s.kv_bytes(tokens, value_bytes),
        None => tokens * KV_PER_TOKEN_ESTIMATE * value_bytes / KV_VALUE_BYTES,
    };
    let least = kv + VLLM_BUFFERS_PER_GPU * plan.gpus;
    let files = entry.total_bytes();
    let share = plan.gpu_bytes / 1000 * plan.share_milli;
    // The GPUs' memory the files and the least working memory need at
    // this share, rounded up.
    let needs = (files + least).div_ceil(plan.share_milli) * 1000;
    let total = if needs <= plan.gpu_bytes { share } else { needs };
    Working { bytes: total.saturating_sub(files).max(least), context: plan.context }
}

/// Why an MLX model doesn't start on a computer without what MLX needs.
pub const MLX_HERE: &str = "its engine, MLX, runs on a Mac with Apple silicon and macOS 14 or later";

/// The requests the MLX engine serves at once when the config sets no
/// `parallel`: 4, as many as llama-server's slots by default. They share
/// the context (deploy/release/macos/mlx/serve.py).
pub const MLX_PARALLEL: u32 = 4;

/// The tokens by which mlx-lm grows a request's KV cache: 256, the `step`
/// of its KVCache class at the pinned version.
const MLX_CACHE_STEP: u64 = 256;

/// What the MLX engine holds beside a model's files and its caches: Python,
/// MLX and mlx-lm with the libraries they load, the buffers MLX computes a
/// batch in, and the freed buffers it keeps, at most 512 MiB (serve.py).
/// Measured on an M1 with qwen3-4b-mlx-4bit; see [`mlx_working`].
pub const MLX_RUNTIME_BYTES: u64 = 1 << 30;

/// Why MLX can't run here, or None on a Mac with Apple silicon and macOS
/// 14 or later. MLX's build refuses an older macOS, and the wheels the
/// package carries need 14. A macOS whose version can't be read is let
/// through: the engine then fails at its start with its own words.
pub fn mlx_missing() -> Option<String> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Some(MLX_HERE.into());
    }
    let plist = std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").ok()?;
    match macos_major(&plist) {
        Some(v) if v < 14 => Some(format!("{MLX_HERE}, and this Mac has macOS {v}")),
        _ => None,
    }
}

/// The major version in a SystemVersion.plist's ProductVersion.
fn macos_major(plist: &str) -> Option<u32> {
    const KEY: &str = "<key>ProductVersion</key>";
    let after = &plist[plist.find(KEY)? + KEY.len()..];
    let value = after.trim_start().strip_prefix("<string>")?;
    value.split(['.', '<']).next()?.trim().parse().ok()
}

/// The context MLX serves `entry` with: the config's, else what a Mac's
/// memory gives a chat model ([`default_context`]).
fn mlx_context(entry: &CatalogEntry, opts: &ServeOptions) -> u32 {
    opts.context.or_else(|| default_context(entry.model.modality, true, opts)).unwrap_or(CHAT_CONTEXT)
}

/// The bytes the KV caches of the requests MLX serves at once may take:
/// `context` tokens, which they share (serve.py's budget), and each
/// request's cache grown to a whole step of [`MLX_CACHE_STEP`] tokens.
/// Each token takes its keys and values in 16-bit values from `shape`, the
/// model's `config.json`, once it is here; without it,
/// [`KV_PER_TOKEN_ESTIMATE`]. The service passes this as
/// `--prompt-cache-bytes` too.
fn mlx_cache_bytes(shape: Option<&HfShape>, context: u32, parallel: u32) -> u64 {
    let tokens = u64::from(context) + u64::from(parallel.max(1)) * MLX_CACHE_STEP;
    match shape {
        Some(s) => s.kv_bytes(tokens, KV_VALUE_BYTES),
        None => tokens * KV_PER_TOKEN_ESTIMATE,
    }
}

/// What the MLX engine holds beside a model's files: twice the caches of
/// the requests it serves at once (`mlx_cache_bytes`), and
/// [`MLX_RUNTIME_BYTES`].
///
/// One is the running requests' caches, which share the context. The other
/// is the caches mlx-lm keeps of earlier prompts, to use again:
/// `--prompt-cache-bytes`, the same size, bounds them, and serve.py has
/// mlx-lm trim them to what the running requests leave of it before each
/// request. On an M1, with qwen3-4b-mlx-4bit's 2.14 GB of weights and a
/// context of 16,384 tokens, a request of 15,708 tokens that had seen
/// 14,892 of them before peaked at 7.35 GB: one cache it kept and its own,
/// about 2.2 GB each, and 0.8 GB besides. The check counts 8.36 GB.
/// Before serve.py capped MLX's freed buffers, one of 14,908 tokens peaked
/// at 9.78 GB.
pub fn mlx_working(entry: &CatalogEntry, opts: &ServeOptions, shape: Option<&HfShape>) -> Working {
    let context = mlx_context(entry, opts);
    let cache = mlx_cache_bytes(shape, context, opts.parallel.unwrap_or(MLX_PARALLEL));
    Working { bytes: 2 * cache + MLX_RUNTIME_BYTES, context: Some(context) }
}

fn path_arg(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// The folder vLLM or MLX reads `entry` from, whose files are in
/// `model_dir`. Both find a model's files by their names in its repository:
/// `config.json`, the safetensors shards its index names, the
/// tokenizer's. When the model's `config.json` carries a prefix in the
/// flat folder ([`ai_models::hf_prefix`]), every file that shares it,
/// whatever its role, is linked into `work_dir/model` by its name without
/// it, and the engine reads that folder: together they are the
/// repository's folder, and its index can name a shard of no role, such as
/// Qwen3.8-27B's `model-mtp.safetensors`. Otherwise it reads `model_dir`
/// itself.
pub fn hf_folder(entry: &CatalogEntry, model_dir: &Path, work_dir: &Path) -> Result<PathBuf, String> {
    let files = &entry.model.files;
    let prefix = ai_models::hf_prefix(files).ok_or("the model has no config.json")?;
    if prefix.is_empty() {
        return Ok(model_dir.to_path_buf());
    }
    let view = work_dir.join("model");
    let err = |what: &str, e: std::io::Error| format!("cannot {what} {}: {e}", view.display());
    // A folder of links from an earlier run may name other files.
    if view.exists() {
        std::fs::remove_dir_all(&view).map_err(|e| err("clear", e))?;
    }
    std::fs::create_dir_all(&view).map_err(|e| err("make", e))?;
    for f in files {
        let Some(name) = f.name.strip_prefix(prefix) else { continue };
        link(&model_dir.join(&f.name), &view.join(name)).map_err(|e| err("fill", e))?;
    }
    Ok(view)
}

#[cfg(unix)]
fn link(target: &Path, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}

/// vLLM runs on Linux alone, and MLX on a Mac.
#[cfg(not(unix))]
fn link(_target: &Path, _at: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "vLLM runs on Linux, and MLX on a Mac"))
}

/// The environment every vLLM run gets. vLLM and the Hugging Face
/// libraries it loads would otherwise send usage reports, look models and
/// tokenizers up on the Hugging Face hub, and keep caches in the home
/// folder, which the Linux packages' service user doesn't have. Its caches
/// go in the engine's working folder instead, where a restart finds its
/// compiled graphs again.
///
/// At a model's first start FlashInfer builds kernels with the computer's
/// CUDA toolkit and with ninja, which vLLM's environment carries: its
/// `bin`, beside `program`, goes first on PATH, as when the environment is
/// active. Without a CUDA toolkit on the computer vLLM turns FlashInfer's
/// kernels off and serves with its own, as it did on an L40S with the
/// toolkit moved away. The wheels' own CUDA compiler can't stand in: its
/// release, 13.5, is newer than their CUDA headers', 13.0, and FlashInfer's
/// build stops on that.
fn vllm_env(work_dir: Option<&Path>, program: &Path) -> Vec<(String, String)> {
    let mut env = vec![("VLLM_NO_USAGE_STATS".to_string(), "1".to_string())];
    env.extend(python_env(work_dir));
    if let Some(bin) = program.parent().filter(|b| !b.as_os_str().is_empty()) {
        let path = std::env::var("PATH").unwrap_or_default();
        let path = if path.is_empty() { path_arg(bin) } else { format!("{}:{path}", path_arg(bin)) };
        env.push(("PATH".into(), path));
    }
    env
}

/// The environment of an engine in Python, vLLM's and MLX's: no usage
/// reports, no look at the Hugging Face hub, no package from the user's own
/// site folder, and the home and cache folders in the engine's working
/// folder.
fn python_env(work_dir: Option<&Path>) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = [
        ("DO_NOT_TRACK", "1"),
        ("HF_HUB_OFFLINE", "1"),
        ("TRANSFORMERS_OFFLINE", "1"),
        ("HF_HUB_DISABLE_TELEMETRY", "1"),
        ("PYTHONNOUSERSITE", "1"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    if let Some(dir) = work_dir {
        env.push(("HOME".into(), path_arg(dir)));
        env.push(("XDG_CACHE_HOME".into(), path_arg(&dir.join(".cache"))));
        env.push(("XDG_CONFIG_HOME".into(), path_arg(&dir.join(".config"))));
    }
    env
}

/// The command that serves `entry` from the files in `model_dir` on
/// 127.0.0.1:`port`.
pub fn launch_for(
    entry: &CatalogEntry,
    model_dir: &Path,
    opts: &ServeOptions,
    bins: &EngineBins,
    port: u16,
) -> Result<Launch, String> {
    let id = &entry.model.id;
    let file = |role: &str| entry.file(role).map(|f| path_arg(&model_dir.join(&f.name)));
    let need_bin = |bin: &Option<PathBuf>, name: &str| {
        bin.clone().ok_or_else(|| format!("model {id} needs {name}, and the config does not say where it is"))
    };
    let port_arg = port.to_string();
    let (program, mut args) = match entry.model.engine {
        Engine::LlamaCpp => {
            let model = file("model").ok_or_else(|| format!("model {id} has no \"model\" file"))?;
            let mut args: Vec<String> = vec!["--host".into(), "127.0.0.1".into(), "--port".into(), port_arg];
            args.extend(["--alias".into(), id.clone(), "-m".into(), model]);
            if let Some(projector) = file("vision").or_else(|| file(ai_models::catalog::SPEECH_ROLE)) {
                args.extend(["--mmproj".into(), projector]);
            }
            args.extend(["--flash-attn".into(), "auto".into()]);
            match entry.model.modality {
                Modality::Embeddings => args.push("--embeddings".into()),
                _ => args.push("--jinja".into()),
            }
            let context = request_context(entry, opts, cfg!(target_os = "macos"));
            if let Some(c) = context {
                args.extend(["-c".into(), pool_context(c, sized(opts)).to_string()]);
            }
            let speech = (entry.model.modality == Modality::TextToSpeech).then_some(SPEECH_PARALLEL);
            match (opts.parallel.or(speech), sized(opts), context) {
                (Some(n), _, _) => args.extend(["-np".into(), n.to_string()]),
                (None, Some(n), Some(c)) if n > 4 => args.extend(sized_slots_flags(n, c)),
                _ => {}
            }
            args.extend(speed_flags(opts));
            (need_bin(&bins.llama_server, "llama-server")?, args)
        }
        Engine::WhisperCpp => {
            let model = file("model").ok_or_else(|| format!("model {id} has no \"model\" file"))?;
            let mut args: Vec<String> =
                vec!["--host".into(), "127.0.0.1".into(), "--port".into(), port_arg, "-m".into(), model];
            // Browsers record WebM/Opus or MP4; --convert has whisper-server
            // turn them into WAV with ffmpeg, which must be installed.
            args.push("--convert".into());
            (need_bin(&bins.whisper_server, "whisper-server")?, args)
        }
        Engine::StableDiffusionCpp => {
            let mut args: Vec<String> =
                vec!["--listen-ip".into(), "127.0.0.1".into(), "--listen-port".into(), port_arg];
            // Only the roles that name a flag: a license kept beside the
            // weights is no flag.
            for f in entry.model.files.iter().filter(|f| ai_models::catalog::SD_ROLES.contains(&f.role.as_str())) {
                let flag = if f.role == "model" { "-m".to_string() } else { format!("--{}", f.role) };
                args.extend([flag, path_arg(&model_dir.join(&f.name))]);
            }
            // Before the catalog's and the config's flags: sd-server joins
            // repeated --backend values, and a later te= among them wins.
            if text_encoders_on_cpu(entry, cfg!(target_os = "macos"), opts.gpu_bytes) {
                args.extend(["--backend".into(), "te=cpu".into()]);
            }
            // Before the catalog's and the config's flags, so either can
            // set another mode: sd-server takes the last one given.
            args.extend(lora_apply_flags(cfg!(target_os = "macos")).iter().map(|a| a.to_string()));
            (need_bin(&bins.sd_server, "sd-server")?, args)
        }
        Engine::Vllm => {
            let shape = ai_models::hf::model_shape(&entry.model, model_dir);
            let plan = vllm_plan(entry, opts, shape.as_ref());
            let share = format!("{}.{:03}", plan.share_milli / 1000, plan.share_milli % 1000);
            let context = plan.context.map_or_else(|| "auto".to_string(), |c| c.to_string());
            let mut args: Vec<String> = vec!["serve".into(), path_arg(model_dir)];
            args.extend(["--host".into(), "127.0.0.1".into(), "--port".into(), port_arg]);
            args.extend(["--served-model-name".into(), id.clone()]);
            args.extend(["--tensor-parallel-size".into(), plan.tensor_parallel.to_string()]);
            args.extend(["--gpu-memory-utilization".into(), share, "--max-model-len".into(), context]);
            // Prefix caching is vLLM's default; the flag keeps it on
            // whatever a later default says. Safetensors alone: no pickle.
            args.extend(["--enable-prefix-caching".into(), "--load-format".into(), "safetensors".into()]);
            // The service logs each request itself.
            args.push("--disable-uvicorn-access-log".into());
            if let Some(n) = opts.parallel {
                args.extend(["--max-num-seqs".into(), n.to_string()]);
            }
            (need_bin(&bins.vllm, "vllm")?, args)
        }
        Engine::Mlx => {
            if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
                return Err(format!("model {id}: {MLX_HERE}"));
            }
            let root = need_bin(&bins.mlx, "the MLX engine")?;
            let context = mlx_context(entry, opts);
            let parallel = opts.parallel.unwrap_or(MLX_PARALLEL).max(1);
            let shape = ai_models::hf::model_shape(&entry.model, model_dir);
            let cache = mlx_cache_bytes(shape.as_ref(), context, parallel);
            // -I: no PYTHON* variable, user site or script folder on the
            // path. -B: no .pyc written into the app, whose signature
            // covers every file in it.
            let mut args: Vec<String> = vec!["-I".into(), "-B".into(), path_arg(&root.join("serve.py"))];
            args.extend(["--model".into(), path_arg(model_dir), "--served-model-name".into(), id.clone()]);
            args.extend(["--host".into(), "127.0.0.1".into(), "--port".into(), port_arg]);
            args.extend(["--context".into(), context.to_string(), "--parallel".into(), parallel.to_string()]);
            args.extend(["--prompt-cache-bytes".into(), cache.to_string()]);
            (root.join("bin").join("python3"), args)
        }
        Engine::Upstream => return Err(format!("model {id} is served upstream and starts no program")),
        Engine::PyTorch => return Err(format!("model {id} runs in a session of the VM offer and starts no program")),
    };
    args.extend(entry.args.iter().cloned());
    args.extend(opts.args.iter().cloned());
    // CUDA numbers GPUs fastest first unless told otherwise, and nvidia-smi
    // by PCI bus. In PCI order an index in `gpus` names the GPU that
    // nvidia-smi, the probe and the GPU grants give that index, on a
    // computer with GPUs of different models too.
    let mut env = vec![(CUDA_DEVICE_ORDER.0.to_string(), CUDA_DEVICE_ORDER.1.to_string())];
    match entry.model.engine {
        Engine::Vllm => env.extend(vllm_env(opts.work_dir.as_deref(), &program)),
        Engine::Mlx => env.extend(python_env(opts.work_dir.as_deref())),
        _ => {}
    }
    if let Some(gpus) = &opts.gpus {
        env.push(("CUDA_VISIBLE_DEVICES".to_string(), gpus.clone()));
    }
    Ok(Launch { program, args, env, cwd: opts.work_dir.clone(), port })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_models::Catalog;
    use std::collections::HashMap;

    fn catalog() -> Catalog {
        let file = |name: &str, role: &str| {
            format!(
                "[[model.file]]\nname = \"{name}\"\nrole = \"{role}\"\nurl = \"https://x/{name}\"\nsha256 = \"{}\"\nbytes = 1\n",
                "a".repeat(64)
            )
        };
        let model = |id: &str, engine: &str, modality: &str| {
            format!("[[model]]\nid = \"{id}\"\nengine = \"{engine}\"\nmodality = \"{modality}\"\nlicense = \"MIT\"\n")
        };
        let text = [
            model("qwen", "llama-cpp", "chat"),
            file("q-00001-of-00002.gguf", "model"),
            file("q-00002-of-00002.gguf", "shard"),
            file("mmproj.gguf", "vision"),
            model("embed", "llama-cpp", "embeddings"),
            file("e.gguf", "model"),
            model("whisper", "whisper-cpp", "speech-to-text"),
            file("w.bin", "model"),
            model("voice", "llama-cpp", "text-to-speech"),
            file("t.gguf", "model"),
            file("mmproj-t.gguf", "speech"),
            model("zimage", "stable-diffusion-cpp", "image"),
            "args = [\"--steps\", \"9\"]\n".into(),
            file("z.safetensors", "diffusion-model"),
            file("qwen_3_4b.safetensors", "llm"),
            file("ae.safetensors", "vae"),
            // Kept beside the weights; no engine flag takes it.
            file("LICENSE", "extra"),
            model("gpt", "upstream", "chat"),
            "[model.upstream]\nbase_url = \"https://api.openai.com/v1\"\nmodel = \"g\"\nkey_env = \"K\"\n".into(),
        ]
        .concat();
        Catalog::parse(&text).unwrap()
    }

    fn bins() -> EngineBins {
        EngineBins {
            llama_server: Some("/bin/llama-server".into()),
            whisper_server: Some("/bin/whisper-server".into()),
            sd_server: Some("/bin/sd-server".into()),
            vllm: Some("/venv/bin/vllm".into()),
            mlx: Some("/app/engines/mlx".into()),
        }
    }

    fn p(dir: &str, name: &str) -> String {
        path_arg(&Path::new(dir).join(name))
    }

    #[test]
    fn llama_chat_flags_in_order() {
        let c = catalog();
        let opts = ServeOptions {
            gpus: Some("7".into()),
            context: Some(65536),
            parallel: Some(4),
            args: vec!["--threads".into(), "8".into()],
            work_dir: Some("/run/qwen".into()),
            memory_bytes: None,
            gpu_bytes: None,
            nvidia_gpus: vec![],
            session_bytes: None,
            draft: None,
            kv_cache: None,
            cache_reuse: None,
            slots: None,
        };
        let l = launch_for(c.get("qwen").unwrap(), Path::new("/m/qwen"), &opts, &bins(), 40123).unwrap();
        assert_eq!(l.program, PathBuf::from("/bin/llama-server"));
        let want: Vec<String> = [
            "--host",
            "127.0.0.1",
            "--port",
            "40123",
            "--alias",
            "qwen",
            "-m",
            &p("/m/qwen", "q-00001-of-00002.gguf"),
            "--mmproj",
            &p("/m/qwen", "mmproj.gguf"),
            "--flash-attn",
            "auto",
            "--jinja",
            "-c",
            "65536",
            "-np",
            "4",
            "--threads",
            "8",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(l.args, want);
        assert_eq!(
            l.env,
            vec![
                ("CUDA_DEVICE_ORDER".to_string(), "PCI_BUS_ID".to_string()),
                ("CUDA_VISIBLE_DEVICES".to_string(), "7".to_string())
            ]
        );
        assert_eq!(l.cwd, Some(PathBuf::from("/run/qwen")));
    }

    /// A tester's Mac with 51.5 GB of memory ran a 29.5 GB model at 0.9
    /// tokens a second: llama.cpp's own context fills the GPU's share of
    /// memory, which on a Mac is everyone's memory.
    #[test]
    fn a_mac_gives_a_chat_model_16k_tokens_of_context_unless_the_config_says() {
        let mem = |m: Option<u64>| ServeOptions { memory_bytes: m, ..ServeOptions::default() };
        assert_eq!(default_context(Modality::Chat, true, &mem(None)), Some(16384));
        assert_eq!(default_context(Modality::Chat, true, &mem(Some(16 << 30))), Some(16384), "a 16 GB Mac");
        assert_eq!(default_context(Modality::Embeddings, true, &mem(None)), None);
        // A tester's 8 GB MacBook Air froze in swap with a model served:
        // a small Mac gets 4K tokens.
        assert_eq!(default_context(Modality::Chat, true, &mem(Some(8 << 30))), Some(4096));
        assert_eq!(default_context(Modality::Chat, true, &mem(Some(0))), Some(16384), "memory unknown");
        let c = catalog();
        let l = launch_for(c.get("qwen").unwrap(), Path::new("/m"), &ServeOptions::default(), &bins(), 1).unwrap();
        let ctx = l.args.iter().position(|a| a == "-c").map(|i| l.args[i + 1].as_str());
        assert_eq!(ctx, Some("16384"), "every computer passes a context");
        let set = ServeOptions { context: Some(65536), ..ServeOptions::default() };
        let l = launch_for(c.get("qwen").unwrap(), Path::new("/m"), &set, &bins(), 1).unwrap();
        assert_eq!(l.args.iter().filter(|a| *a == "-c").count(), 1);
        assert!(l.args.windows(2).any(|w| w[0] == "-c" && w[1] == "65536"), "the config's context wins");
    }

    #[test]
    fn a_text_to_speech_model_loads_its_speech_file_with_one_slot_and_4k_tokens() {
        let c = catalog();
        let v = c.get("voice").unwrap();
        let l = launch_for(v, Path::new("/m"), &ServeOptions::default(), &bins(), 9).unwrap();
        let want = [
            "--host",
            "127.0.0.1",
            "--port",
            "9",
            "--alias",
            "voice",
            "-m",
            &p("/m", "t.gguf"),
            "--mmproj",
            &p("/m", "mmproj-t.gguf"),
            "--flash-attn",
            "auto",
            "--jinja",
            "-c",
            "4096",
            "-np",
            "1",
        ];
        assert_eq!(l.args, want);
        // The config's context and slots win.
        let set = ServeOptions { context: Some(8192), parallel: Some(2), ..ServeOptions::default() };
        let l = launch_for(v, Path::new("/m"), &set, &bins(), 9).unwrap();
        assert!(l.args.windows(4).any(|w| w == ["-c", "8192", "-np", "2"]), "{:?}", l.args);
        // A small Mac gives it the same 4K tokens as a large one.
        let small = ServeOptions { memory_bytes: Some(8 << 30), ..ServeOptions::default() };
        assert_eq!(default_context(Modality::TextToSpeech, true, &small), Some(SPEECH_CONTEXT));

        // The fit check counts the speech file's buffers beside the
        // model's own KV cache and compute.
        let shape = Shape::Gguf(ai_models::gguf::ModelShape {
            full: (24 * 1024, 24 * 1024),
            windowed: (0, 0),
            window: None,
            vocab: 50_000,
        });
        let w = working_on(v, &ServeOptions::default(), Some(&shape), false);
        let kv = 4096 * (24 * 1024 * 2) * 2;
        let compute = 512 * 50_000 * 4 * 14 / 10;
        assert_eq!(w, Working { bytes: kv + compute + SPEECH_FILE_WORKING_BYTES, context: Some(4096) });
        let chat = working_on(c.get("qwen").unwrap(), &ServeOptions::default(), Some(&shape), false);
        assert_eq!(chat.bytes, 16384 * (24 * 1024 * 2) * 2 + compute, "a vision file adds nothing");
    }

    #[test]
    fn embeddings_turn_on_the_embeddings_endpoint() {
        let c = catalog();
        let l = launch_for(c.get("embed").unwrap(), Path::new("/m"), &ServeOptions::default(), &bins(), 1).unwrap();
        assert!(l.args.contains(&"--embeddings".to_string()));
        assert!(!l.args.contains(&"--jinja".to_string()));
        // Without gpus the engine sees every GPU, still counted in PCI order.
        assert_eq!(l.env, vec![("CUDA_DEVICE_ORDER".to_string(), "PCI_BUS_ID".to_string())]);
    }

    #[test]
    fn whisper_and_stable_diffusion_flags() {
        let c = catalog();
        let opts = ServeOptions::default();
        let w = launch_for(c.get("whisper").unwrap(), Path::new("/m"), &opts, &bins(), 9).unwrap();
        assert_eq!(w.args, ["--host", "127.0.0.1", "--port", "9", "-m", &p("/m", "w.bin"), "--convert"]);
        let s = launch_for(c.get("zimage").unwrap(), Path::new("/m"), &opts, &bins(), 9).unwrap();
        let mut want = vec![
            "--listen-ip".to_string(),
            "127.0.0.1".into(),
            "--listen-port".into(),
            "9".into(),
            "--diffusion-model".into(),
            p("/m", "z.safetensors"),
            "--llm".into(),
            p("/m", "qwen_3_4b.safetensors"),
            "--vae".into(),
            p("/m", "ae.safetensors"),
        ];
        want.extend(lora_apply_flags(cfg!(target_os = "macos")).iter().map(|a| a.to_string()));
        want.extend(["--steps".to_string(), "9".into()]);
        assert_eq!(s.args, want);
    }

    #[test]
    fn a_mac_applies_loras_as_it_computes() {
        assert_eq!(lora_apply_flags(true), ["--lora-apply-mode", "at_runtime"]);
        assert!(lora_apply_flags(false).is_empty());
        // The config's own mode comes later, and sd-server takes the last.
        let c = catalog();
        let opts =
            ServeOptions { args: vec!["--lora-apply-mode".into(), "immediately".into()], ..ServeOptions::default() };
        let s = launch_for(c.get("zimage").unwrap(), Path::new("/m"), &opts, &bins(), 9).unwrap();
        assert_eq!(s.args[s.args.len() - 2..], ["--lora-apply-mode", "immediately"]);
    }

    /// ERNIE-Image-Turbo's files, by their sizes in pins/ipfs.tsv.
    fn ernie() -> Catalog {
        let file = |name: &str, role: &str, bytes: u64| {
            format!(
                "[[model.file]]\nname = \"{name}\"\nrole = \"{role}\"\nurl = \"https://x/{name}\"\nsha256 = \"{}\"\nbytes = {bytes}\n",
                "a".repeat(64)
            )
        };
        let text = [
            "[[model]]\nid = \"ernie-image-turbo\"\nengine = \"stable-diffusion-cpp\"\nmodality = \"image\"\nlicense = \"Apache-2.0\"\n".into(),
            file("ernie-image-turbo.safetensors", "diffusion-model", 16_067_025_480),
            file("ministral-3-3b.safetensors", "llm", 7_717_637_511),
            file("flux2-vae.safetensors", "vae", 336_213_556),
            file("LICENSE", "extra", 11_366),
            "[[model]]\nid = \"sdxl\"\nengine = \"stable-diffusion-cpp\"\nmodality = \"image\"\nlicense = \"MIT\"\n".into(),
            file("sdxl.safetensors", "model", 6_938_040_682),
        ]
        .concat();
        Catalog::parse(&text).unwrap()
    }

    /// The GPU's share of a Mac's memory, as `ai_probe` gives it for Macs
    /// of 24, 32 and 36 GB: two thirds up to 32 GB, three quarters above.
    const MAC_24: u64 = 17_179_869_184;
    const MAC_32: u64 = 22_906_503_168;
    const MAC_36: u64 = 28_991_029_248;

    /// A tester's Mac answered HTTP 500 for every ERNIE-Image-Turbo image:
    /// its 24.1 GB of files and the working memory were more than the GPU
    /// may use. On a Mac where the model is over the GPU's share, its 7.7 GB
    /// text encoder runs on the CPU.
    #[test]
    fn a_mac_runs_an_image_models_text_encoder_on_the_cpu_when_the_model_is_too_big_for_the_gpu() {
        let c = ernie();
        let e = c.get("ernie-image-turbo").unwrap();
        assert!(text_encoders_on_cpu(e, true, Some(MAC_24)), "24 GB: 24.1 GB of files, 14.6 GB for them");
        assert!(text_encoders_on_cpu(e, true, Some(MAC_32)), "32 GB: 19.5 GB for them");
        assert!(!text_encoders_on_cpu(e, true, Some(MAC_36)), "36 GB: 24.6 GB for them, so it fits");
        assert!(!text_encoders_on_cpu(e, false, Some(MAC_24)), "a GPU with its own memory: the engine places them");
        assert!(!text_encoders_on_cpu(e, true, None), "the GPU's share unknown");
        assert!(!text_encoders_on_cpu(c.get("sdxl").unwrap(), true, Some(1 << 30)), "no text encoder file of its own");

        let opts = ServeOptions { gpu_bytes: Some(MAC_32), ..ServeOptions::default() };
        let l = launch_for(e, Path::new("/m"), &opts, &bins(), 9).unwrap();
        let on_cpu = l.args.windows(2).any(|w| w[0] == "--backend" && w[1] == "te=cpu");
        assert_eq!(on_cpu, cfg!(target_os = "macos"), "{:?}", l.args);
        assert!(!l.args.iter().any(|a| a.contains("LICENSE")), "{:?}", l.args);
        let roomy = ServeOptions { gpu_bytes: Some(MAC_36), ..ServeOptions::default() };
        let l = launch_for(e, Path::new("/m"), &roomy, &bins(), 9).unwrap();
        assert!(!l.args.contains(&"--backend".to_string()), "{:?}", l.args);
    }

    /// Qwen3-4B for MLX in 4 bits: its files as the registry lists them.
    fn mlx_catalog() -> Catalog {
        let file = |name: &str, role: &str, bytes: u64| {
            format!(
                "[[model.file]]\nname = \"{name}\"\nrole = \"{role}\"\nurl = \"https://x/{name}\"\nsha256 = \"{}\"\nbytes = {bytes}\n",
                "a".repeat(64)
            )
        };
        let text = [
            "[[model]]\nid = \"qwen3-4b-mlx-4bit\"\nengine = \"mlx\"\nmodality = \"chat\"\nlicense = \"Apache-2.0\"\n"
                .into(),
            file("model.safetensors", "model", 2_137_326_367),
            file("model.safetensors.index.json", "config", 63_924),
            file("config.json", "config", 988),
            file("tokenizer.json", "tokenizer", 11_422_654),
            file("LICENSE", "extra", 11_343),
        ]
        .concat();
        Catalog::parse(&text).unwrap()
    }

    /// Qwen3-4B's shape, as its config.json gives it: 36 layers of 8 key
    /// and value heads of 128 values, 144 KiB a token in 16 bits.
    fn qwen3_4b() -> HfShape {
        ai_models::hf::shape_of(
            br#"{"head_dim":128,"hidden_size":2560,"max_position_embeddings":40960,"num_attention_heads":32,
            "num_hidden_layers":36,"num_key_value_heads":8}"#,
        )
        .unwrap()
    }

    #[test]
    fn mlx_serves_the_folder_behind_serve_py_with_the_context_its_requests_share() {
        let c = mlx_catalog();
        let e = c.get("qwen3-4b-mlx-4bit").unwrap();
        let opts = ServeOptions {
            memory_bytes: Some(16 * GIB),
            work_dir: Some("/run/qwen3-4b-mlx-4bit".into()),
            args: vec!["--chat-template-args".into(), "{}".into()],
            ..ServeOptions::default()
        };
        let launched = launch_for(e, Path::new("/m/q"), &opts, &bins(), 40123);
        if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            let err = launched.unwrap_err();
            assert!(err.ends_with(MLX_HERE), "{err}");
            return;
        }
        let l = launched.unwrap();
        let root = Path::new("/app/engines/mlx");
        assert_eq!(l.program, root.join("bin").join("python3"));
        // No config.json is here yet, so the estimate stands in for the
        // cache's size.
        let cache = (16_384 + 4 * 256) * KV_PER_TOKEN_ESTIMATE;
        let want: Vec<String> = [
            "-I",
            "-B",
            &path_arg(&root.join("serve.py")),
            "--model",
            &path_arg(Path::new("/m/q")),
            "--served-model-name",
            "qwen3-4b-mlx-4bit",
            "--host",
            "127.0.0.1",
            "--port",
            "40123",
            "--context",
            "16384",
            "--parallel",
            "4",
            "--prompt-cache-bytes",
            &cache.to_string(),
            "--chat-template-args",
            "{}",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(l.args, want);
        let env: HashMap<&str, &str> = l.env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        for (k, v) in [("HF_HUB_OFFLINE", "1"), ("TRANSFORMERS_OFFLINE", "1"), ("DO_NOT_TRACK", "1")] {
            assert_eq!(env.get(k), Some(&v), "{k}");
        }
        assert_eq!(env.get("HOME").copied(), Some("/run/qwen3-4b-mlx-4bit"));
        // Its key goes in MLX_API_KEY when it starts (lib.rs), never here.
        assert!(!env.contains_key("MLX_API_KEY"));
        assert!(!env.contains_key("VLLM_NO_USAGE_STATS"));
        // The config's context and parallel requests.
        let set = ServeOptions { context: Some(32_768), parallel: Some(8), ..opts };
        let l = launch_for(e, Path::new("/m/q"), &set, &bins(), 1).unwrap();
        let at = |flag: &str| l.args.iter().position(|a| a == flag).map(|i| l.args[i + 1].as_str());
        assert_eq!((at("--context"), at("--parallel")), (Some("32768"), Some("8")));
        let none = launch_for(e, Path::new("/m"), &ServeOptions::default(), &EngineBins::default(), 1).unwrap_err();
        assert!(none.contains("the MLX engine"), "{none}");
    }

    #[test]
    fn mlx_holds_twice_its_shared_cache_and_its_runtime_beside_the_files() {
        let c = mlx_catalog();
        let e = c.get("qwen3-4b-mlx-4bit").unwrap();
        let shape = Shape::Hf(qwen3_4b());
        // A 16 GB Mac: 16,384 tokens shared by 4 requests, each grown to a
        // step of 256 tokens, at 144 KiB a token.
        let mac16 = ServeOptions { memory_bytes: Some(16 * GIB), ..ServeOptions::default() };
        let w = working_on(e, &mac16, Some(&shape), true);
        let cache = (16_384 + 4 * 256) * (144 << 10);
        assert_eq!(w, Working { bytes: 2 * cache + MLX_RUNTIME_BYTES, context: Some(16_384) });
        // An 8 GB Mac gives it 4,096 tokens, as it gives llama.cpp.
        let mac8 = ServeOptions { memory_bytes: Some(8 * GIB), ..ServeOptions::default() };
        let w = working_on(e, &mac8, Some(&shape), true);
        assert_eq!(w.context, Some(4096));
        assert_eq!(w.bytes, 2 * (4096 + 4 * 256) * (144 << 10) + MLX_RUNTIME_BYTES);
        // One request at a time grows one cache past the context.
        let one = ServeOptions { parallel: Some(1), context: Some(8192), ..mac16 };
        assert_eq!(working_on(e, &one, Some(&shape), true).bytes, 2 * (8192 + 256) * (144 << 10) + MLX_RUNTIME_BYTES);
        // Before its config.json is here, 128 KiB a token.
        assert_eq!(
            working_on(e, &ServeOptions::default(), None, true).bytes,
            2 * (16_384 + 4 * 256) * KV_PER_TOKEN_ESTIMATE + MLX_RUNTIME_BYTES
        );
    }

    #[test]
    fn mlx_needs_macos_14_by_the_systems_own_version_file() {
        let plist = |v: &str| {
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n\t<key>BuildID</key>\n\t<string>x</string>\n\t<key>ProductVersion</key>\n\t<string>{v}</string>\n</dict>\n</plist>\n"
            )
        };
        assert_eq!(macos_major(&plist("15.8.3")), Some(15));
        assert_eq!(macos_major(&plist("14.0")), Some(14));
        assert_eq!(macos_major(&plist("13.3.1")), Some(13));
        assert_eq!(macos_major(&plist("26")), Some(26));
        assert_eq!(macos_major(&plist("x")), None);
        assert_eq!(macos_major("<dict></dict>"), None);
        if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            assert_eq!(mlx_missing().as_deref(), Some(MLX_HERE));
        }
    }

    #[test]
    fn upstreams_and_missing_programs_are_errors() {
        let c = catalog();
        let opts = ServeOptions::default();
        assert!(launch_for(c.get("gpt").unwrap(), Path::new("/m"), &opts, &bins(), 9).is_err());
        let e = launch_for(c.get("qwen").unwrap(), Path::new("/m"), &opts, &EngineBins::default(), 9).unwrap_err();
        assert!(e.contains("llama-server"), "{e}");
    }

    #[test]
    fn thread_counts_are_read_and_replaced() {
        let mut l = Launch {
            program: "x".into(),
            args: ["-m", "a.gguf", "-t", "16", "--threads=12", "-np", "2"].map(String::from).to_vec(),
            env: vec![],
            cwd: None,
            port: 1,
        };
        assert_eq!(l.threads(), Some(12));
        l.set_threads(6);
        assert_eq!(l.args, ["-m", "a.gguf", "-np", "2", "--threads", "6"]);
        assert_eq!(l.threads(), Some(6));
        assert_eq!(default_threads(Engine::WhisperCpp, 16, 32), 4);
        assert_eq!(default_threads(Engine::LlamaCpp, 16, 32), 16);
        assert_eq!(default_threads(Engine::StableDiffusionCpp, 0, 0), 1);
    }

    #[test]
    fn debug_hides_environment_values() {
        let l = Launch {
            program: "x".into(),
            args: vec![],
            env: vec![("LLAMA_API_KEY".into(), "secret-value".into())],
            cwd: None,
            port: 1,
        };
        let s = format!("{l:?}");
        assert!(s.contains("LLAMA_API_KEY") && !s.contains("secret-value"), "{s}");
    }

    const GIB: u64 = 1 << 30;
    const MIB: u64 = 1 << 20;

    /// Qwen3-0.6B's shape, as its GGUF header gives it: 28 layers, keys
    /// and values 1024 wide in each, a vocabulary of 151,936 tokens.
    fn qwen3_0_6b() -> Shape {
        Shape::Gguf(ai_models::gguf::ModelShape {
            full: (28 * 1024, 28 * 1024),
            windowed: (0, 0),
            window: None,
            vocab: 151_936,
        })
    }

    /// The compute buffers counted for a vocabulary of Qwen3's size:
    /// 1.4 times 512 tokens' logits, 415 MiB.
    const QWEN_COMPUTE: u64 = 512 * 151_936 * 4 * 14 / 10;

    #[test]
    fn qwen3_0_6b_on_a_16_gb_mac_holds_its_16k_context_and_compute_beside_its_file() {
        let c = catalog();
        let qwen = c.get("qwen").unwrap();
        let mac16 = ServeOptions { memory_bytes: Some(16 * GIB), ..ServeOptions::default() };
        let w = working_on(qwen, &mac16, Some(&qwen3_0_6b()), true);
        // As llama-server logged it on an M1 with -c 16384: a KV cache of
        // 1792 MiB, and compute buffers of 393 MiB and 24 MiB.
        assert_eq!(w.context, Some(16_384));
        assert_eq!(w.bytes, 1792 * MIB + QWEN_COMPUTE);
        assert_eq!(QWEN_COMPUTE / MIB, 415, "within 2 MiB of the 417 MiB measured");
        // An 8 GB Mac gives it 4096 tokens.
        let mac8 = ServeOptions { memory_bytes: Some(8 * GIB), ..ServeOptions::default() };
        assert_eq!(working_on(qwen, &mac8, Some(&qwen3_0_6b()), true).bytes, 448 * MIB + QWEN_COMPUTE);
    }

    /// On an L4 with no -c, llama-server gave qwen3-0.6b its 40,960
    /// tokens, 5,372 MiB, while the fit check counted 4,096, so a vLLM
    /// model beside it failed for want of KV cache. A GPU of its own now
    /// gets a context from the service, sized by that GPU's memory, and the
    /// check counts that context.
    #[test]
    fn a_gpu_of_its_own_gets_a_context_by_its_memory_and_the_check_counts_it() {
        let c = catalog();
        let qwen = c.get("qwen").unwrap();
        let l4 = ServeOptions { nvidia_gpus: vec![23_034 * MIB], ..ServeOptions::default() };
        assert_eq!(default_context(Modality::Chat, false, &l4), Some(CHAT_CONTEXT));
        let w = working_on(qwen, &l4, Some(&qwen3_0_6b()), false);
        assert_eq!((w.context, w.bytes), (Some(16_384), 1792 * MIB + QWEN_COMPUTE));
        let ctx = |o: &ServeOptions| {
            let l = launch_for(qwen, Path::new("/m"), o, &bins(), 1).unwrap();
            l.args.iter().position(|a| a == "-c").map(|i| l.args[i + 1].clone())
        };
        if !cfg!(target_os = "macos") {
            assert_eq!(ctx(&l4).as_deref(), Some("16384"), "what launches is what the check counted");
        }
        // An 8 GB GPU gets 4K tokens, whatever the computer's memory.
        let small =
            ServeOptions { nvidia_gpus: vec![8 << 30], memory_bytes: Some(64 << 30), ..ServeOptions::default() };
        assert_eq!(default_context(Modality::Chat, false, &small), Some(SMALL_MEMORY_CONTEXT));
        let w = working_on(qwen, &small, Some(&qwen3_0_6b()), false);
        assert_eq!((w.context, w.bytes), (Some(4096), 448 * MIB + QWEN_COMPUTE));
        // The GPUs `gpus` names count, not the others.
        let two =
            ServeOptions { nvidia_gpus: vec![80 << 30, 8 << 30], gpus: Some("1".into()), ..ServeOptions::default() };
        assert_eq!(default_context(Modality::Chat, false, &two), Some(SMALL_MEMORY_CONTEXT));
        // Without an NVIDIA GPU, the computer's memory: an 8 GB computer
        // gets 4K tokens, a larger one 16K.
        let pc8 = ServeOptions { memory_bytes: Some(8 << 30), ..ServeOptions::default() };
        assert_eq!(working_on(qwen, &pc8, Some(&qwen3_0_6b()), false).context, Some(4096));
        let pc32 = ServeOptions { memory_bytes: Some(32 << 30), ..ServeOptions::default() };
        assert_eq!(working_on(qwen, &pc32, Some(&qwen3_0_6b()), false).context, Some(16_384));
        // The config's context still wins.
        let set = ServeOptions { context: Some(40_960), ..l4 };
        assert_eq!(working_on(qwen, &set, Some(&qwen3_0_6b()), false).context, Some(40_960));
    }

    #[test]
    fn the_context_and_cache_types_are_the_ones_the_command_line_ends_with() {
        let c = catalog();
        let qwen = c.get("qwen").unwrap();
        // The config's -c comes after the service's and wins, as it does
        // for llama-server.
        let long =
            ServeOptions { context: Some(8192), args: vec!["-c".into(), "65536".into()], ..ServeOptions::default() };
        assert_eq!(working_on(qwen, &long, Some(&qwen3_0_6b()), true).bytes, 7 * GIB + QWEN_COMPUTE);
        // 8-bit keys and values take 34 bytes for each 32 values.
        let q8 = ServeOptions {
            context: Some(16_384),
            args: ["-ctk", "q8_0", "--cache-type-v", "q8_0"].map(String::from).to_vec(),
            ..ServeOptions::default()
        };
        assert_eq!(working_on(qwen, &q8, Some(&qwen3_0_6b()), true).bytes, 1792 * MIB / 2 * 34 / 32 + QWEN_COMPUTE);
        // A physical batch of 2048 tokens takes 4 times the compute buffers.
        let ub =
            ServeOptions { context: Some(16_384), args: vec!["-ub".into(), "2048".into()], ..ServeOptions::default() };
        assert_eq!(working_on(qwen, &ub, Some(&qwen3_0_6b()), true).bytes, 1792 * MIB + 4 * QWEN_COMPUTE);
        // -c 0 asks for the model's own context, which isn't known here.
        let own = ServeOptions { args: vec!["-c".into(), "0".into()], ..ServeOptions::default() };
        assert_eq!(working_on(qwen, &own, Some(&qwen3_0_6b()), false).context, Some(FIT_MIN_CONTEXT));
    }

    #[test]
    fn without_a_header_the_estimates_stand_in_and_a_window_keeps_short_layers_short() {
        let c = catalog();
        let qwen = c.get("qwen").unwrap();
        let mac16 = ServeOptions { memory_bytes: Some(16 * GIB), ..ServeOptions::default() };
        assert_eq!(working_on(qwen, &mac16, None, true).bytes, 16_384 * KV_PER_TOKEN_ESTIMATE + QWEN_COMPUTE);
        // gpt-oss-20b keeps a 128-token window in every second layer.
        let oss = Shape::Gguf(ai_models::gguf::ModelShape {
            full: (6144, 6144),
            windowed: (6144, 6144),
            window: Some(128),
            vocab: 201_088,
        });
        let w = working_on(qwen, &mac16, Some(&oss), true);
        assert_eq!(w.bytes, 16_384 * 24_576 + 640 * 24_576 + 512 * 201_088 * 4 * 14 / 10);
    }

    #[test]
    fn an_image_model_holds_stable_diffusion_cpps_reserve_and_an_upstream_nothing() {
        let c = catalog();
        let opts = ServeOptions::default();
        assert_eq!(working_on(c.get("zimage").unwrap(), &opts, None, true), Working { bytes: 2 * GIB, context: None });
        assert_eq!(working_on(c.get("whisper").unwrap(), &opts, None, true).bytes, GIB);
        assert_eq!(working_on(c.get("gpt").unwrap(), &opts, None, true).bytes, 0);
    }

    /// A vLLM chat model of two safetensors shards, 16 GB, as Qwen3-8B's
    /// folder holds them, with the tool-call parser its catalog entry
    /// names.
    fn vllm_catalog() -> Catalog {
        let file = |name: &str, role: &str, bytes: u64| {
            format!(
                "[[model.file]]\nname = \"{name}\"\nrole = \"{role}\"\nurl = \"https://x/{name}\"\nsha256 = \"{}\"\nbytes = {bytes}\n",
                "a".repeat(64)
            )
        };
        let text = [
            "[[model]]\nid = \"qwen3-8b\"\nengine = \"vllm\"\nmodality = \"chat\"\nlicense = \"Apache-2.0\"\n".into(),
            "args = [\"--enable-auto-tool-choice\", \"--tool-call-parser\", \"hermes\"]\n".into(),
            file("model-00001-of-00002.safetensors", "model", 9_000_000_000),
            file("model-00002-of-00002.safetensors", "model", 7_000_000_000),
            file("config.json", "config", 728),
            file("tokenizer.json", "tokenizer", 11_422_654),
            file("LICENSE", "extra", 11_343),
        ]
        .concat();
        Catalog::parse(&text).unwrap()
    }

    const L40S: u64 = 48 * GIB;

    fn vllm_shape() -> HfShape {
        ai_models::hf::shape_of(
            br#"{"head_dim":128,"hidden_size":4096,"max_position_embeddings":40960,"num_attention_heads":32,
            "num_hidden_layers":36,"num_key_value_heads":8}"#,
        )
        .unwrap()
    }

    #[test]
    fn vllm_serves_the_folder_on_loopback_with_its_name_its_share_and_prefix_caching() {
        let c = vllm_catalog();
        let opts = ServeOptions {
            nvidia_gpus: vec![L40S],
            work_dir: Some("/run/qwen3-8b".into()),
            parallel: Some(64),
            ..ServeOptions::default()
        };
        let l = launch_for(c.get("qwen3-8b").unwrap(), Path::new("/m/qwen3-8b"), &opts, &bins(), 40123).unwrap();
        assert_eq!(l.program, PathBuf::from("/venv/bin/vllm"));
        let want: Vec<String> = [
            "serve",
            &path_arg(Path::new("/m/qwen3-8b")),
            "--host",
            "127.0.0.1",
            "--port",
            "40123",
            "--served-model-name",
            "qwen3-8b",
            "--tensor-parallel-size",
            "1",
            "--gpu-memory-utilization",
            "0.900",
            "--max-model-len",
            "auto",
            "--enable-prefix-caching",
            "--load-format",
            "safetensors",
            "--disable-uvicorn-access-log",
            "--max-num-seqs",
            "64",
            "--enable-auto-tool-choice",
            "--tool-call-parser",
            "hermes",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(l.args, want);
        let env: HashMap<&str, &str> = l.env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        for (k, v) in [("VLLM_NO_USAGE_STATS", "1"), ("DO_NOT_TRACK", "1"), ("HF_HUB_OFFLINE", "1")] {
            assert_eq!(env.get(k), Some(&v), "{k}");
        }
        assert_eq!(env.get("HOME").copied(), Some(path_arg(Path::new("/run/qwen3-8b")).as_str()));
        assert!(!env.contains_key("CUDA_VISIBLE_DEVICES"));
        // vLLM counts GPUs in PCI order too, so `gpus` means what
        // nvidia-smi and the GPU grants mean by an index.
        assert_eq!(env.get("CUDA_DEVICE_ORDER").copied(), Some("PCI_BUS_ID"));
        // The environment's bin goes first on PATH, as when it is active.
        let bin = path_arg(Path::new("/venv/bin"));
        assert!(env.get("PATH").is_some_and(|p| p.starts_with(&bin)), "{:?}", env.get("PATH"));
        // The computer's own CUDA toolkit, if any, builds FlashInfer's kernels.
        assert!(!env.contains_key("CUDA_HOME"));
        assert!(!l.args.iter().any(|a| a.contains("trust-remote-code")), "{:?}", l.args);
        // Its key goes in VLLM_API_KEY when it starts, never on the
        // command line (lib.rs).
        assert!(!env.contains_key("VLLM_API_KEY"));
    }

    #[test]
    fn vllm_takes_the_configs_context_and_gpus_and_a_later_flag_wins() {
        let c = vllm_catalog();
        let e = c.get("qwen3-8b").unwrap();
        let opts = ServeOptions {
            nvidia_gpus: vec![L40S; 4],
            gpus: Some("2,3".into()),
            context: Some(32768),
            ..ServeOptions::default()
        };
        let l = launch_for(e, Path::new("/m"), &opts, &bins(), 1).unwrap();
        let at = |flag: &str| l.args.iter().position(|a| a == flag).map(|i| l.args[i + 1].as_str());
        assert_eq!(at("--max-model-len"), Some("32768"));
        assert_eq!(at("--tensor-parallel-size"), Some("2"), "the two GPUs gpus names");
        assert_eq!(l.env.iter().find(|(k, _)| k == "CUDA_VISIBLE_DEVICES").map(|(_, v)| v.as_str()), Some("2,3"));
        // The config's own flags come last, and vLLM takes the last.
        let own = ServeOptions {
            args: ["--max-model-len=8192", "--gpu-memory-utilization", "0.8"].map(String::from).to_vec(),
            ..opts
        };
        let w = vllm_working(e, &own, Some(&vllm_shape()));
        assert_eq!(w.context, Some(8192));
        // 80% of two GPUs, less the files.
        assert_eq!(w.bytes, 2 * L40S / 1000 * 800 - e.total_bytes());
    }

    #[test]
    fn vllm_splits_a_model_over_the_largest_power_of_two_of_gpus_its_heads_allow() {
        assert_eq!(tensor_parallel(0, None), 1);
        assert_eq!(tensor_parallel(1, None), 1);
        assert_eq!(tensor_parallel(6, None), 4);
        assert_eq!(tensor_parallel(8, Some(&vllm_shape())), 8);
        // 20 heads split over 4 GPUs, not 8.
        let shape = ai_models::hf::shape_of(
            br#"{"num_hidden_layers":48,"num_attention_heads":20,"num_key_value_heads":4,"head_dim":128}"#,
        )
        .unwrap();
        assert_eq!(tensor_parallel(8, Some(&shape)), 4);
    }

    #[test]
    fn vllm_holds_its_share_of_the_gpu_less_its_files() {
        let c = vllm_catalog();
        let e = c.get("qwen3-8b").unwrap();
        let files = e.total_bytes();
        let one = ServeOptions { nvidia_gpus: vec![L40S], ..ServeOptions::default() };
        let w = vllm_working(e, &one, Some(&vllm_shape()));
        // 90% of 48 GiB, 43.2 GiB, of which the files are 16 GB.
        assert_eq!(w, Working { bytes: L40S / 1000 * 900 - files, context: None });
        assert_eq!(working_on(e, &one, Some(&Shape::Hf(vllm_shape())), false), w);
        // Files and working memory together: what vLLM takes of the GPU.
        assert_eq!(files + w.bytes, L40S / 1000 * 900);
    }

    #[test]
    fn vllm_needs_more_than_the_gpu_when_its_files_and_one_context_dont_fit_its_share() {
        let c = vllm_catalog();
        let e = c.get("qwen3-8b").unwrap();
        let files = e.total_bytes();
        // A 24 GB GPU: 16 GB of files, 2 GiB of buffers and 40,960 tokens
        // of 144 KiB, 5.6 GiB, are more than its 90%.
        let small = ServeOptions { nvidia_gpus: vec![24_000_000_000], context: Some(40960), ..Default::default() };
        let w = vllm_working(e, &small, Some(&vllm_shape()));
        let least = 40960 * (144 << 10) + VLLM_BUFFERS_PER_GPU;
        assert_eq!(files + w.bytes, (files + least).div_ceil(900) * 1000);
        assert!(files + w.bytes > 24_000_000_000);
        // With auto it counts 4,096 tokens, and fits.
        let auto = ServeOptions { context: None, ..small.clone() };
        let w = vllm_working(e, &auto, Some(&vllm_shape()));
        assert_eq!(files + w.bytes, 24_000_000_000 / 1000 * 900);
        // Before its config.json is here, the estimate stands in: 128 KiB
        // a token.
        let w = vllm_working(e, &auto, None);
        assert_eq!(files + w.bytes, 24_000_000_000 / 1000 * 900);
        // 8-bit keys and values take half, and fit.
        let fp8 = ServeOptions { args: vec!["--kv-cache-dtype".into(), "fp8".into()], ..small };
        assert!(files + 40960 * (72 << 10) + VLLM_BUFFERS_PER_GPU <= 24_000_000_000 / 1000 * 900);
        assert_eq!(files + vllm_working(e, &fp8, Some(&vllm_shape())).bytes, 24_000_000_000 / 1000 * 900);
    }

    /// A folder that holds a model's safetensors and its GGUF, whose
    /// safetensors files' names start with `safetensors__`: vLLM reads a
    /// folder of links that gives them their own names.
    #[cfg(unix)]
    #[test]
    fn vllm_reads_a_prefixed_model_through_a_folder_of_links() {
        let file = |name: &str, role: &str| {
            format!(
                "[[model.file]]\nname = \"{name}\"\nrole = \"{role}\"\nurl = \"https://x/{name}\"\nsha256 = \"{}\"\nbytes = 1\n",
                "a".repeat(64)
            )
        };
        let text = [
            "[[model]]\nid = \"q\"\nengine = \"vllm\"\nmodality = \"chat\"\nlicense = \"Apache-2.0\"\n".into(),
            file("safetensors__model-00001-of-00001.safetensors", "model"),
            file("safetensors__config.json", "config"),
            file("safetensors__tokenizer.json", "tokenizer"),
            file("safetensors__LICENSE", "extra"),
            file("README.md", "extra"),
        ]
        .concat();
        let c = Catalog::parse(&text).unwrap();
        let e = c.get("q").unwrap();
        let tmp = std::env::temp_dir().join(format!("ai-engines-vllm-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let (models, work) = (tmp.join("models"), tmp.join("work"));
        std::fs::create_dir_all(&models).unwrap();
        for f in &e.model.files {
            std::fs::write(models.join(&f.name), &f.name).unwrap();
        }
        // A link left by an earlier run goes.
        std::fs::create_dir_all(work.join("model")).unwrap();
        std::fs::write(work.join("model").join("stale.json"), "").unwrap();
        let view = hf_folder(e, &models, &work).unwrap();
        assert_eq!(view, work.join("model"));
        let mut names: Vec<String> =
            std::fs::read_dir(&view).unwrap().map(|d| d.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        // The license comes too, as in the repository; the folder's
        // README.md, of no prefix, stays out.
        assert_eq!(names, ["LICENSE", "config.json", "model-00001-of-00001.safetensors", "tokenizer.json"]);
        assert_eq!(std::fs::read_to_string(view.join("config.json")).unwrap(), "safetensors__config.json");
        // A model whose config.json has no prefix is read where it is.
        let plain = vllm_catalog();
        assert_eq!(hf_folder(plain.get("qwen3-8b").unwrap(), &models, &work).unwrap(), models);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn vllm_without_its_program_is_an_error() {
        let c = vllm_catalog();
        let opts = ServeOptions::default();
        let e = launch_for(c.get("qwen3-8b").unwrap(), Path::new("/m"), &opts, &EngineBins::default(), 9).unwrap_err();
        assert!(e.contains("vllm"), "{e}");
    }

    #[test]
    fn a_pytorch_model_holds_its_whole_session_and_starts_no_program() {
        let text = format!(
            "[[model]]\nid = \"p\"\nengine = \"pytorch\"\nmodality = \"image\"\nlicense = \"MIT\"\n\
             [[model.file]]\nname = \"sample.py\"\nrole = \"code\"\nsha256 = \"{0}\"\nbytes = {GIB}\n",
            "a".repeat(64)
        );
        let c = Catalog::parse(&text).unwrap();
        let p = c.get("p").unwrap();
        let four = ServeOptions { session_bytes: Some(4 * GIB), ..ServeOptions::default() };
        assert_eq!(working_on(p, &four, None, false).bytes, 3 * GIB, "the session's memory beyond the files");
        assert_eq!(working_on(p, &ServeOptions::default(), None, false).bytes, PYTORCH_SESSION_BYTES - GIB);
        let tiny = ServeOptions { session_bytes: Some(GIB / 2), ..ServeOptions::default() };
        assert_eq!(working_on(p, &tiny, None, false).bytes, 0, "files larger than the session count alone");
        let Err(err) = launch_for(p, Path::new("/m"), &ServeOptions::default(), &EngineBins::default(), 1) else {
            panic!("a pytorch model got a command line")
        };
        assert!(err.contains("starts no program"), "{err}");
    }

    fn draft() -> Draft {
        let Shape::Gguf(shape) = qwen3_0_6b() else { unreachable!() };
        let model = Path::new("/m/d").join("qwen3-0.6b.gguf");
        Draft { name: "qwen3-0.6b".into(), model, bytes: 639 * MIB, shape: Some(shape) }
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter().position(|a| a == flag).map(|i| args[i + 1].as_str())
    }

    /// llama.cpp b12110 loads a draft from --model-draft alone and frees it
    /// again: only --spec-type draft-simple makes it draft.
    #[test]
    fn a_draft_comes_with_its_kind_and_the_cache_type_and_reuse_before_the_configs_flags() {
        let c = catalog();
        let opts = ServeOptions {
            draft: Some(draft()),
            kv_cache: Some("q8_0".into()),
            cache_reuse: Some(64),
            args: vec!["-ctk".into(), "f16".into()],
            ..ServeOptions::default()
        };
        let l = launch_for(c.get("qwen").unwrap(), Path::new("/m"), &opts, &bins(), 1).unwrap();
        assert_eq!(after(&l.args, "--model-draft"), Some(p("/m/d", "qwen3-0.6b.gguf").as_str()));
        assert_eq!(after(&l.args, "--spec-type"), Some("draft-simple"));
        assert_eq!(after(&l.args, "-ctv"), Some("q8_0"));
        assert_eq!(after(&l.args, "--cache-reuse"), Some("64"));
        // The config's -ctk comes later, and llama-server takes the last.
        let ctk: Vec<&str> = l.args.windows(2).filter(|w| w[0] == "-ctk").map(|w| w[1].as_str()).collect();
        assert_eq!(ctk, ["q8_0", "f16"]);
        let none = launch_for(c.get("qwen").unwrap(), Path::new("/m"), &ServeOptions::default(), &bins(), 1).unwrap();
        for flag in ["--model-draft", "--spec-type", "-ctk", "-ctv", "--cache-reuse", "-np", "-kvu"] {
            assert!(!none.args.iter().any(|a| a == flag), "{flag} in {:?}", none.args);
        }
    }

    #[test]
    fn sized_slots_share_one_cache_of_the_context_for_every_4_and_the_config_parallel_wins() {
        let c = catalog();
        let qwen = c.get("qwen").unwrap();
        let eight = ServeOptions { slots: Some(8), context: Some(16_384), ..ServeOptions::default() };
        let l = launch_for(qwen, Path::new("/m"), &eight, &bins(), 1).unwrap();
        assert_eq!(after(&l.args, "-c"), Some("32768"));
        assert_eq!(after(&l.args, "-np"), Some("8"));
        assert!(l.args.contains(&"-kvu".to_string()), "{:?}", l.args);
        assert_eq!(after(&l.args, "--kv-unified-per-slot"), Some("16384"), "a request still gets 16K tokens");
        let w = working_on(qwen, &eight, Some(&qwen3_0_6b()), false);
        assert_eq!(w.context, Some(32_768));
        assert_eq!(w.bytes, 2 * 1792 * MIB + QWEN_COMPUTE, "twice the cache of 4 slots");
        // The config's parallel is its own: -np as given, no shared cache.
        let set = ServeOptions { parallel: Some(2), ..eight.clone() };
        let l = launch_for(qwen, Path::new("/m"), &set, &bins(), 1).unwrap();
        assert_eq!(after(&l.args, "-np"), Some("2"));
        assert_eq!(after(&l.args, "-c"), Some("16384"));
        assert!(!l.args.contains(&"-kvu".to_string()));
        // Four slots are llama-server's own: no flag.
        let four = ServeOptions { slots: Some(4), ..eight };
        let l = launch_for(qwen, Path::new("/m"), &four, &bins(), 1).unwrap();
        assert_eq!(after(&l.args, "-c"), Some("16384"));
        assert!(!l.args.contains(&"-np".to_string()));
    }

    #[test]
    fn the_check_counts_a_drafts_cache_at_the_models_context_and_an_8_bit_cache_at_17_of_32() {
        let c = catalog();
        let qwen = c.get("qwen").unwrap();
        let base = ServeOptions { context: Some(16_384), ..ServeOptions::default() };
        let alone = working_on(qwen, &base, Some(&qwen3_0_6b()), false).bytes;
        assert_eq!(alone, 1792 * MIB + QWEN_COMPUTE);
        let with = ServeOptions { draft: Some(draft()), ..base.clone() };
        assert_eq!(working_on(qwen, &with, Some(&qwen3_0_6b()), false).bytes, 2 * alone, "the same shape again");
        assert_eq!(draft_files(&with), 639 * MIB);
        assert_eq!(draft_files(&base), 0);
        // A draft whose headers aren't here yet counts its files again.
        let unread = ServeOptions { draft: Some(Draft { shape: None, ..draft() }), ..base.clone() };
        assert_eq!(working_on(qwen, &unread, Some(&qwen3_0_6b()), false).bytes, alone + 639 * MIB);
        // q8_0 keeps 34 bytes for every 32 values.
        let q8 = ServeOptions { kv_cache: Some("q8_0".into()), ..base };
        assert_eq!(working_on(qwen, &q8, Some(&qwen3_0_6b()), false).bytes, 1792 * MIB * 17 / 32 + QWEN_COMPUTE);
    }
}
