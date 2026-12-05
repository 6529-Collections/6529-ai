//! The shape of a model in Hugging Face's layout, read from its
//! `config.json`: what one token of context takes in vLLM's KV cache, its
//! attention heads, which decide the tensor-parallel sizes vLLM accepts,
//! and the context it was trained for. The fit check and vLLM's command
//! line read it; nothing here runs the model's code.

use std::path::Path;

use ai_types::{Engine, ModelDescriptor};
use serde_json::Value;

/// The most bytes a `config.json` may have here. Real ones are a few KiB.
const MAX_CONFIG_BYTES: u64 = 1 << 20;

/// The bytes one value takes in vLLM's KV cache by default: the model's
/// own 16-bit type.
pub const KV_VALUE_BYTES: u64 = 2;

/// A model's shape, as its `config.json` gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HfShape {
    /// The values one token of context takes in the KV cache, summed over
    /// the layers that keep the whole context: keys and values, or for
    /// multi-head latent attention its one latent vector and the rotary
    /// part of its keys.
    pub full: u64,
    /// The same, summed over the layers that keep only `window` tokens.
    pub windowed: u64,
    /// The sliding window's tokens, when some layers have one.
    pub window: Option<u64>,
    /// The attention heads of each layer. vLLM splits them across the
    /// GPUs of a tensor-parallel group, so the group's size must divide
    /// them.
    pub heads: Option<u64>,
    /// The key and value heads. vLLM splits them too, or copies each to
    /// several GPUs when the group is bigger.
    pub kv_heads: Option<u64>,
    /// The context the model was trained for, `max_position_embeddings`.
    pub max_context: Option<u64>,
}

impl HfShape {
    /// The bytes `tokens` of context take in the KV cache, at
    /// `value_bytes` a value.
    pub fn kv_bytes(&self, tokens: u64, value_bytes: u64) -> u64 {
        let windowed = self.window.map_or(tokens, |w| tokens.min(w));
        (tokens * self.full + windowed * self.windowed) * value_bytes
    }

    /// Whether vLLM can split the model across a tensor-parallel group of
    /// `size` GPUs: the heads divide evenly, and the key and value heads
    /// either divide evenly or each go to a whole number of GPUs.
    pub fn splits(&self, size: u64) -> bool {
        if size <= 1 {
            return true;
        }
        let heads = self.heads.is_none_or(|h| h.is_multiple_of(size));
        let kv = self.kv_heads.is_none_or(|k| k > 0 && (k.is_multiple_of(size) || size.is_multiple_of(k)));
        heads && kv
    }
}

/// The shape of a vLLM or MLX model whose files are in `dir`, from its
/// `config.json`. None for another engine, before the file is here, or
/// when the file doesn't say enough.
pub fn model_shape(model: &ModelDescriptor, dir: &Path) -> Option<HfShape> {
    if !matches!(model.engine, Engine::Vllm | Engine::Mlx) {
        return None;
    }
    let prefix = crate::catalog::hf_prefix(&model.files)?;
    let path = dir.join(format!("{prefix}config.json"));
    if std::fs::metadata(&path).ok()?.len() > MAX_CONFIG_BYTES {
        return None;
    }
    shape_of(&std::fs::read(path).ok()?)
}

/// The shape a `config.json` gives. A model that also reads images or
/// sound keeps its language model's numbers under `text_config` (or
/// `llm_config`, `language_config`), which count here.
pub fn shape_of(config: &[u8]) -> Option<HfShape> {
    let root: Value = serde_json::from_slice(config).ok()?;
    let c = if root.get("num_hidden_layers").is_some() {
        &root
    } else {
        ["text_config", "llm_config", "language_config"].iter().find_map(|k| root.get(*k))?
    };
    let num = |k: &str| c.get(k).and_then(Value::as_u64);
    let layers = num("num_hidden_layers")?;
    let heads = num("num_attention_heads");
    let kv_heads = num("num_key_value_heads").or(heads);
    let head_dim = num("head_dim").or_else(|| Some(num("hidden_size")? / heads.filter(|&h| h > 0)?));
    // Multi-head latent attention, DeepSeek's: each layer keeps one latent
    // vector and the rotary part of its keys, for keys and values both.
    let per_layer = match (num("kv_lora_rank"), num("qk_rope_head_dim")) {
        (Some(rank), Some(rope)) => rank + rope,
        _ => 2 * kv_heads? * head_dim?,
    };
    // `layer_types` names each layer's attention. A sliding layer keeps its
    // window; a linear-attention or state-space layer keeps a state of a
    // fixed size, which no token adds to.
    let (full, windowed, window) = match c.get("layer_types").and_then(Value::as_array) {
        Some(types) => {
            let count =
                |want: &[&str]| types.iter().filter(|t| t.as_str().is_some_and(|t| want.contains(&t))).count() as u64;
            let (full, sliding) = (count(&["full_attention", "attention"]), count(&["sliding_attention"]));
            match num("sliding_window").filter(|_| sliding > 0) {
                Some(w) => (full, sliding, Some(w)),
                // A sliding layer with no window named keeps everything.
                None => (full + sliding, 0, None),
            }
        }
        None => (layers, 0, None),
    };
    Some(HfShape {
        full: full * per_layer,
        windowed: windowed * per_layer,
        window,
        heads,
        kv_heads,
        max_context: num("max_position_embeddings"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Qwen3-8B's config.json, the numbers that count here.
    const QWEN3_8B: &str = r#"{"architectures":["Qwen3ForCausalLM"],"head_dim":128,"hidden_size":4096,
        "max_position_embeddings":40960,"num_attention_heads":32,"num_hidden_layers":36,
        "num_key_value_heads":8,"torch_dtype":"bfloat16"}"#;

    #[test]
    fn a_dense_model_keeps_keys_and_values_for_every_layer() {
        let s = shape_of(QWEN3_8B.as_bytes()).unwrap();
        // 36 layers of 8 key and 8 value heads of 128: 144 KiB a token in
        // 16-bit values.
        assert_eq!(s.full, 36 * 2 * 8 * 128);
        assert_eq!(s.kv_bytes(1, KV_VALUE_BYTES), 144 << 10);
        assert_eq!((s.heads, s.kv_heads, s.max_context), (Some(32), Some(8), Some(40960)));
        assert!(s.splits(1) && s.splits(2) && s.splits(8));
        // 16 GPUs: 32 heads split, and each of 8 KV heads goes to 2.
        assert!(s.splits(16));
        assert!(!s.splits(3));
    }

    #[test]
    fn a_head_dim_left_out_comes_from_the_hidden_size() {
        // Llama 3.1 8B: 4096 / 32 = 128.
        let s = shape_of(
            br#"{"hidden_size":4096,"num_attention_heads":32,"num_hidden_layers":32,"num_key_value_heads":8}"#,
        )
        .unwrap();
        assert_eq!(s.full, 32 * 2 * 8 * 128);
    }

    #[test]
    fn sliding_layers_keep_their_window() {
        // gpt-oss-20b: 24 layers, every second with a 128-token window, 8
        // KV heads of 64.
        let mut types = Vec::new();
        for i in 0..24 {
            types.push(if i % 2 == 0 { "\"sliding_attention\"" } else { "\"full_attention\"" });
        }
        let cfg = format!(
            r#"{{"head_dim":64,"num_attention_heads":64,"num_hidden_layers":24,"num_key_value_heads":8,
            "sliding_window":128,"layer_types":[{}],"max_position_embeddings":131072}}"#,
            types.join(",")
        );
        let s = shape_of(cfg.as_bytes()).unwrap();
        assert_eq!((s.full, s.windowed, s.window), (12 * 1024, 12 * 1024, Some(128)));
        assert_eq!(s.kv_bytes(4096, 2), (4096 * 12 * 1024 + 128 * 12 * 1024) * 2);
    }

    #[test]
    fn latent_attention_keeps_one_vector_a_layer() {
        // DeepSeek V3's shape: 61 layers, a latent of 512 and 64 rotary.
        let s = shape_of(
            br#"{"num_hidden_layers":61,"num_attention_heads":128,"num_key_value_heads":128,
            "kv_lora_rank":512,"qk_rope_head_dim":64,"hidden_size":7168}"#,
        )
        .unwrap();
        assert_eq!(s.full, 61 * 576);
    }

    #[test]
    fn linear_attention_layers_add_nothing_a_token() {
        // Qwen3-Next's pattern: three linear layers, then one full.
        let s = shape_of(
            br#"{"num_hidden_layers":4,"num_attention_heads":16,"num_key_value_heads":2,"head_dim":256,
            "layer_types":["linear_attention","linear_attention","linear_attention","full_attention"]}"#,
        )
        .unwrap();
        assert_eq!((s.full, s.windowed), (2 * 2 * 256, 0));
    }

    #[test]
    fn a_model_that_reads_images_counts_its_language_model() {
        let s = shape_of(
            br#"{"architectures":["Qwen3VLForConditionalGeneration"],
            "text_config":{"num_hidden_layers":36,"num_attention_heads":32,"num_key_value_heads":8,"head_dim":128,
            "max_position_embeddings":262144}}"#,
        )
        .unwrap();
        assert_eq!((s.full, s.max_context), (36 * 2 * 8 * 128, Some(262_144)));
    }

    #[test]
    fn too_little_is_none() {
        assert_eq!(shape_of(b"{}"), None);
        assert_eq!(shape_of(b"not json"), None);
        assert_eq!(shape_of(br#"{"num_hidden_layers":4}"#), None);
    }
}
