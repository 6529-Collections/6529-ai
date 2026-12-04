//! LoRA files for image models: the check that a file is safetensors and
//! holds LoRA tensors, the base family it was trained for, and the family
//! of each image model the registry lists.
//!
//! A LoRA is data. stable-diffusion.cpp reads its tensors and runs nothing
//! from it. Only safetensors passes: an 8-byte length, a JSON header that
//! names each tensor's type, shape and place, then the tensors' bytes. A
//! pickle file (`.ckpt`, `.pt`, `.bin`), which Python's loader can make
//! run code, fails the check at its first 8 bytes.
//!
//! A file's family comes from its tensors first: the width of the U-Net's
//! cross-attention is 768 in Stable Diffusion 1.x, 1024 in 2.x and 2048 in
//! SDXL, whatever its metadata says. A trainer can write the wrong base
//! into the metadata: a public SDXL LoRA says `ss_base_model_version:
//! sd_1.5`. The metadata decides only for the other families.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::Deserialize;
use serde_json::Value;

/// The largest header the check reads. A LoRA's header lists its tensors,
/// about 150 bytes each, and the trainer's metadata, which can hold the
/// training set's tags: 250 KB for a public SDXL LoRA of 1,680 tensors.
/// safetensors itself allows 100 MB.
pub const MAX_HEADER_BYTES: u64 = 16 << 20;

/// A base model family that LoRAs are trained for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Family {
    /// The name the API uses, such as `sdxl`.
    pub id: &'static str,
    /// The name the page shows, such as "SDXL".
    pub name: &'static str,
}

/// Every family a LoRA can be marked with, in the order the page lists
/// them: the families of the registry's image models, and Stable Diffusion
/// 1.x, 2.x and 3 and FLUX.1, which many public LoRAs are for.
pub const FAMILIES: &[Family] = &[
    Family { id: "sdxl", name: "SDXL" },
    Family { id: "sd1", name: "Stable Diffusion 1.x" },
    Family { id: "sd2", name: "Stable Diffusion 2.x" },
    Family { id: "sd3", name: "Stable Diffusion 3" },
    Family { id: "flux1", name: "FLUX.1" },
    Family { id: "flux2-klein-4b", name: "FLUX.2 klein 4B" },
    Family { id: "z-image", name: "Z-Image" },
    Family { id: "qwen-image", name: "Qwen-Image" },
    Family { id: "ernie-image", name: "ERNIE-Image" },
    Family { id: "hidream-o1", name: "HiDream-O1-Image" },
    Family { id: "longcat-image", name: "LongCat-Image" },
    Family { id: "ming-image", name: "Ming-Image" },
    Family { id: "moss-image", name: "MOSS-Image" },
    Family { id: "ovis-image", name: "Ovis-Image" },
];

/// The family with this ID.
pub fn family(id: &str) -> Option<&'static Family> {
    FAMILIES.iter().find(|f| f.id == id)
}

/// The base family of each image model the registry lists, by the name the
/// API serves it under, and of the image models in the AWS test catalogs.
/// A LoRA works only on a model whose weights share its layout, so each
/// row comes from the model's weights file:
///
/// - `sdxl-base-1.0` is Stability AI's SDXL base itself.
/// - `illustrious-xl-v2.0` is a fine-tune of SDXL: its checkpoint holds
///   SDXL base's 2,515 tensors with the same names and shapes, SDXL's
///   second text encoder among them, as their headers showed on AWS on
///   25 November 2026. Its model card doesn't name the base.
/// - Each other model is its own architecture, and its family is the
///   model's: Z-Image Turbo and Z-Image share theirs, and so do HiDream-O1
///   and its dev version. FLUX.2 klein's 4B model has a family of its own,
///   since a LoRA for the 9B model doesn't fit it.
///
/// A model that isn't here, such as one from a catalog of your own, has no
/// known family: the page then lists every LoRA, with a warning.
pub const MODEL_FAMILIES: &[(&str, &str)] = &[
    ("sdxl-base-1.0", "sdxl"),
    ("illustrious-xl-v2.0", "sdxl"),
    ("flux2-klein-4b", "flux2-klein-4b"),
    ("z-image-turbo", "z-image"),
    ("z-image", "z-image"),
    // deploy/aws/cpu-catalog.toml's 4-bit Z-Image Turbo.
    ("z-image-turbo-q4", "z-image"),
    ("qwen-image-2512", "qwen-image"),
    ("ernie-image-turbo", "ernie-image"),
    ("hidream-o1-image", "hidream-o1"),
    ("hidream-o1-image-dev", "hidream-o1"),
    ("longcat-image", "longcat-image"),
    ("ming-image-0.1-design", "ming-image"),
    ("moss-image-sft", "moss-image"),
    ("ovis-image", "ovis-image"),
];

/// The family of the image model served as `model`, when known.
pub fn model_family(model: &str) -> Option<&'static Family> {
    MODEL_FAMILIES.iter().find(|(m, _)| *m == model).and_then(|(_, f)| family(f))
}

/// What the check found in a LoRA file.
#[derive(Clone, Debug, PartialEq)]
pub struct Checked {
    /// Tensors in the file.
    pub tensors: usize,
    /// The family its tensors or metadata name, when either does.
    pub family: Option<&'static Family>,
    /// The name its metadata gives, such as `modelspec.title` or the
    /// `name` a trainer wrote.
    pub title: Option<String>,
}

/// The header's length, from a safetensors file's first 8 bytes.
///
/// # Errors
///
/// Fewer than 8 bytes, or a length of 0 or over [`MAX_HEADER_BYTES`]: not
/// a safetensors file, or not one this check reads. A pickle file starts
/// with a zip header or the byte 0x80, which give a length far over it.
pub fn header_len(first: &[u8]) -> Result<u64, String> {
    let bytes: [u8; 8] = first
        .get(..8)
        .and_then(|b| b.try_into().ok())
        .ok_or("the file is shorter than a safetensors header's 8-byte length")?;
    let n = u64::from_le_bytes(bytes);
    if !(2..=MAX_HEADER_BYTES).contains(&n) {
        return Err(format!(
            "its first 8 bytes don't give a safetensors header length from 2 to {MAX_HEADER_BYTES} bytes, so it isn't a safetensors file; a .ckpt, .pt or .bin file is refused"
        ));
    }
    Ok(n)
}

/// Checks a safetensors header against the file's size: JSON, no key
/// twice, each tensor's type and shape matching its bytes, and the
/// tensors filling the rest of the file end to end. The file must hold at
/// least one LoRA tensor, so a checkpoint, a VAE or an upscaler sent as a
/// LoRA fails.
///
/// `header` is the bytes after the first 8, as long as [`header_len`]
/// gave. `file_bytes` is the whole file's size.
///
/// # Errors
///
/// What is wrong, in words for the person who sent the file.
pub fn check(header: &[u8], file_bytes: u64) -> Result<Checked, String> {
    let header_bytes = header.len() as u64;
    let data_bytes = file_bytes.checked_sub(8 + header_bytes).ok_or("the file ends inside its safetensors header")?;
    let text = std::str::from_utf8(header).map_err(|_| "its safetensors header is not UTF-8")?;
    // The format lets a header end in spaces, to align the data.
    let text = text.trim_end_matches(' ');
    if !text.starts_with('{') {
        return Err("its safetensors header is not a JSON object".into());
    }
    let mut de = serde_json::Deserializer::from_str(text);
    let entries = Entries::deserialize(&mut de).map_err(|e| format!("its safetensors header is not valid: {e}"))?;
    de.end().map_err(|e| format!("its safetensors header is not valid: {e}"))?;

    let mut metadata = BTreeMap::new();
    let mut spans: Vec<(u64, u64, &str)> = Vec::new();
    let mut names: Vec<&str> = Vec::new();
    let mut shapes: Vec<(&str, Vec<u64>)> = Vec::new();
    for (name, value) in &entries.0 {
        if name == "__metadata__" {
            let obj = value.as_object().ok_or("its __metadata__ is not a JSON object")?;
            for (k, v) in obj {
                let v = v.as_str().ok_or_else(|| format!("its metadata value {k} is not a string"))?;
                metadata.insert(k.clone(), v.to_string());
            }
            continue;
        }
        let (begin, end, shape) = tensor(name, value)?;
        spans.push((begin, end, name.as_str()));
        names.push(name.as_str());
        shapes.push((name.as_str(), shape));
    }
    if names.is_empty() {
        return Err("the file holds no tensors".into());
    }
    // The tensors fill the data from its first byte to its last, with no
    // gap and no overlap: the format's own rule, which its reference
    // reader enforces.
    spans.sort_unstable();
    let mut at = 0u64;
    for (begin, end, name) in &spans {
        if *begin != at {
            return Err(format!("tensor {name} starts at byte {begin} of the data, where {at} was expected"));
        }
        at = *end;
    }
    if at != data_bytes {
        return Err(format!("the tensors take {at} bytes, and the file holds {data_bytes} after its header"));
    }
    if !names.iter().any(|n| is_lora_tensor(n)) {
        return Err(
            "it holds no LoRA tensors, such as lora_down, lora_A, LoKr or LoHa weights: it may be a whole model, a VAE or an upscaler"
                .into(),
        );
    }
    let family = family_of_tensors(&shapes).or_else(|| family_of_metadata(&metadata));
    let title = ["modelspec.title", "ss_output_name", "name"]
        .iter()
        .find_map(|k| metadata.get(*k))
        .map(|t| t.trim().chars().take(80).collect::<String>())
        .filter(|t| !t.is_empty());
    Ok(Checked { tensors: names.len(), family, title })
}

/// Bytes each element of a dtype takes. Types below a byte, such as F4,
/// aren't in LoRAs and fail the check.
fn dtype_bytes(dtype: &str) -> Option<u64> {
    Some(match dtype {
        "BOOL" | "U8" | "I8" | "F8_E5M2" | "F8_E4M3" | "F8_E8M0" => 1,
        "I16" | "U16" | "F16" | "BF16" => 2,
        "I32" | "U32" | "F32" => 4,
        "I64" | "U64" | "F64" => 8,
        _ => return None,
    })
}

/// One tensor's entry: its span in the data and its shape.
fn tensor(name: &str, value: &Value) -> Result<(u64, u64, Vec<u64>), String> {
    let bad = |what: &str| format!("tensor {name}: {what}");
    let obj = value.as_object().ok_or_else(|| bad("its entry is not a JSON object"))?;
    if let Some(k) = obj.keys().find(|k| !["dtype", "shape", "data_offsets"].contains(&k.as_str())) {
        return Err(bad(&format!("its entry has a field {k:?} that safetensors doesn't")));
    }
    let dtype = obj.get("dtype").and_then(Value::as_str).ok_or_else(|| bad("no dtype"))?;
    let size = dtype_bytes(dtype).ok_or_else(|| bad(&format!("dtype {dtype:?} is not one this check knows")))?;
    let shape: Vec<u64> = obj
        .get("shape")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("no shape"))?
        .iter()
        .map(|d| d.as_u64().ok_or_else(|| bad("a dimension is not a whole number")))
        .collect::<Result<_, _>>()?;
    let offsets = obj.get("data_offsets").and_then(Value::as_array).ok_or_else(|| bad("no data_offsets"))?;
    let (begin, end) = match offsets.as_slice() {
        [b, e] => (
            b.as_u64().ok_or_else(|| bad("an offset is not a whole number"))?,
            e.as_u64().ok_or_else(|| bad("an offset is not a whole number"))?,
        ),
        _ => return Err(bad("data_offsets is not two numbers")),
    };
    let elements = shape.iter().try_fold(1u64, |n, &d| n.checked_mul(d)).ok_or_else(|| bad("its shape overflows"))?;
    let bytes = elements.checked_mul(size).ok_or_else(|| bad("its shape overflows"))?;
    if end < begin || end - begin != bytes {
        return Err(bad(&format!(
            "{dtype} of shape {shape:?} takes {bytes} bytes, and its offsets give {begin} to {end}"
        )));
    }
    Ok((begin, end, shape))
}

/// A tensor of a LoRA or one of its relatives that stable-diffusion.cpp
/// applies: kohya's `lora_down`/`lora_up`, PEFT's `lora_A`/`lora_B`,
/// LyCORIS's LoHa (`hada_`) and LoKr (`lokr_`), and a full difference
/// (`.diff`).
fn is_lora_tensor(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("lora") || lower.contains("hada_") || lower.contains("lokr_") || lower.ends_with(".diff")
}

/// The family a U-Net LoRA's cross-attention width shows: a `to_k` of a
/// U-Net's cross-attention (`attn2`) reads the text encoder's output, 768
/// wide in Stable Diffusion 1.x, 1024 in 2.x and 2048 in SDXL. Its down
/// (or A) matrix has that width as its second dimension.
fn family_of_tensors(shapes: &[(&str, Vec<u64>)]) -> Option<&'static Family> {
    let width = shapes.iter().find_map(|(name, shape)| {
        let n = name.to_ascii_lowercase();
        let down = n.contains("lora_down") || n.contains("lora_a.") || n.contains("lora.down");
        (n.contains("attn2") && n.contains("to_k") && down && shape.len() >= 2).then(|| shape[1])
    })?;
    family(match width {
        768 => "sd1",
        1024 => "sd2",
        2048 => "sdxl",
        _ => return None,
    })
}

/// The family a trainer's metadata names: `modelspec.architecture`, as in
/// `stable-diffusion-xl-v1-base/lora`, else kohya's
/// `ss_base_model_version`, as in `sdxl_base_v1-0`.
fn family_of_metadata(metadata: &BTreeMap<String, String>) -> Option<&'static Family> {
    const ARCHITECTURES: &[(&str, &str)] = &[
        ("stable-diffusion-xl", "sdxl"),
        ("stable-diffusion-v1", "sd1"),
        ("stable-diffusion-v2", "sd2"),
        ("stable-diffusion-v3", "sd3"),
        ("stable-diffusion-3", "sd3"),
        ("flux-1", "flux1"),
        ("flux.1", "flux1"),
        ("flux1", "flux1"),
    ];
    const KOHYA_BASES: &[(&str, &str)] = &[
        ("sdxl", "sdxl"),
        ("sd_v1", "sd1"),
        ("sd_1", "sd1"),
        ("sd_v2", "sd2"),
        ("sd_2", "sd2"),
        ("sd3", "sd3"),
        ("flux1", "flux1"),
        ("flux.1", "flux1"),
    ];
    let lookup = |key: &str, table: &[(&str, &'static str)]| {
        let value = metadata.get(key)?.to_ascii_lowercase();
        table.iter().find(|(prefix, _)| value.starts_with(prefix)).and_then(|(_, id)| family(id))
    };
    lookup("modelspec.architecture", ARCHITECTURES).or_else(|| lookup("ss_base_model_version", KOHYA_BASES))
}

/// The header's top-level entries in order, refusing a key given twice:
/// the format forbids it, and two readers could each take another copy.
struct Entries(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for Entries {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Entries;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entries, A::Error> {
                let mut out: Vec<(String, Value)> = Vec::new();
                let mut seen = std::collections::HashSet::new();
                while let Some((k, v)) = map.next_entry::<String, Value>()? {
                    if !seen.insert(k.clone()) {
                        return Err(de::Error::custom(format!("{k:?} is given twice")));
                    }
                    out.push((k, v));
                }
                Ok(Entries(out))
            }
        }
        d.deserialize_map(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A safetensors file: the length, the header, and zero bytes for the
    /// tensors.
    fn file(header: &Value) -> Vec<u8> {
        let text = header.to_string();
        let data = header
            .as_object()
            .unwrap()
            .iter()
            .filter(|(k, _)| *k != "__metadata__")
            .map(|(_, v)| v["data_offsets"][1].as_u64().unwrap())
            .max()
            .unwrap_or(0);
        let mut out = (text.len() as u64).to_le_bytes().to_vec();
        out.extend_from_slice(text.as_bytes());
        out.resize(out.len() + data as usize, 0);
        out
    }

    fn checked(bytes: &[u8]) -> Result<Checked, String> {
        let n = header_len(bytes)? as usize;
        check(&bytes[8..8 + n], bytes.len() as u64)
    }

    /// A kohya-style SDXL LoRA, its cross-attention `to_k` down matrix
    /// 2048 wide.
    fn sdxl(meta: Value) -> Value {
        json!({
            "__metadata__": meta,
            "lora_unet_down_blocks_1_attentions_0_transformer_blocks_1_attn2_to_k.alpha":
                {"dtype": "F16", "shape": [], "data_offsets": [0, 2]},
            "lora_unet_down_blocks_1_attentions_0_transformer_blocks_1_attn2_to_k.lora_down.weight":
                {"dtype": "F16", "shape": [4, 2048], "data_offsets": [2, 16386]},
            "lora_unet_down_blocks_1_attentions_0_transformer_blocks_1_attn2_to_k.lora_up.weight":
                {"dtype": "F16", "shape": [640, 4], "data_offsets": [16386, 21506]},
        })
    }

    #[test]
    fn a_lora_passes_and_its_tensors_name_its_family() {
        let c = checked(&file(&sdxl(json!({"name": "watercolor_v1_sdxl"})))).unwrap();
        assert_eq!(c.tensors, 3);
        assert_eq!(c.family, family("sdxl"));
        assert_eq!(c.title.as_deref(), Some("watercolor_v1_sdxl"));
    }

    #[test]
    fn the_tensors_win_over_metadata_that_names_another_base() {
        // As in a public SDXL LoRA whose trainer wrote sd_1.5.
        let c = checked(&file(&sdxl(json!({"ss_base_model_version": "sd_1.5"})))).unwrap();
        assert_eq!(c.family.map(|f| f.id), Some("sdxl"));
    }

    #[test]
    fn the_cross_attention_width_tells_sd1_sd2_and_sdxl_apart() {
        for (width, id) in [(768, "sd1"), (1024, "sd2"), (2048, "sdxl")] {
            let bytes = 4 * width * 2;
            let h = json!({
                "unet.down_blocks.0.attentions.0.transformer_blocks.0.attn2.to_k.lora_A.weight":
                    {"dtype": "F16", "shape": [4, width], "data_offsets": [0, bytes]},
            });
            assert_eq!(checked(&file(&h)).unwrap().family.map(|f| f.id), Some(id), "{width}");
        }
    }

    #[test]
    fn metadata_names_the_family_when_the_tensors_dont() {
        let flux = |meta: Value| {
            json!({
                "__metadata__": meta,
                "lora_unet_double_blocks_0_img_attn_qkv.lora_down.weight":
                    {"dtype": "BF16", "shape": [16, 3072], "data_offsets": [0, 98304]},
            })
        };
        let id = |meta| checked(&file(&flux(meta))).unwrap().family.map(|f| f.id);
        assert_eq!(id(json!({"modelspec.architecture": "flux-1-dev/lora"})), Some("flux1"));
        assert_eq!(id(json!({"ss_base_model_version": "flux1"})), Some("flux1"));
        assert_eq!(id(json!({"modelspec.architecture": "stable-diffusion-xl-v1-base/lora"})), Some("sdxl"));
        assert_eq!(id(json!({"ss_base_model_version": "sdxl_base_v1-0"})), Some("sdxl"));
        assert_eq!(id(json!({"ss_base_model_version": "sd_v1"})), Some("sd1"));
        assert_eq!(id(json!({"modelspec.architecture": "something-new/lora"})), None);
        assert_eq!(id(json!({})), None);
    }

    #[test]
    fn a_pickle_or_a_short_file_fails_at_its_length() {
        // A PyTorch .ckpt or .pt is a zip archive; an older one starts
        // with pickle's protocol byte.
        for start in [&b"PK\x03\x04\x14\x00\x00\x00"[..], b"\x80\x02}q\x00(X\x05", b"\x00\x00\x00\x00\x00\x00\x00\x00"]
        {
            let err = header_len(start).unwrap_err();
            assert!(err.contains("isn't a safetensors file"), "{err}");
        }
        assert!(header_len(b"1234").unwrap_err().contains("shorter"));
        let huge = (MAX_HEADER_BYTES + 1).to_le_bytes();
        assert!(header_len(&huge).is_err());
    }

    #[test]
    fn a_malformed_header_fails() {
        let cases: Vec<(Vec<u8>, &str)> = vec![
            (b"[1, 2]".to_vec(), "not a JSON object"),
            (b"{\"a\": ".to_vec(), "not valid"),
            (b"\xff\xfe{}".to_vec(), "not UTF-8"),
            (b"{}".to_vec(), "no tensors"),
            (br#"{"x": 1}"#.to_vec(), "not a JSON object"),
            (br#"{"__metadata__": {"a": 1}}"#.to_vec(), "is not a string"),
            (br#"{"t": {"dtype": "F16", "shape": [2], "data_offsets": [0, 4]}} trailing"#.to_vec(), "not valid"),
        ];
        for (header, want) in cases {
            let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
            bytes.extend_from_slice(&header);
            let err = checked(&bytes).unwrap_err();
            assert!(err.contains(want), "{want}: {err}");
        }
    }

    #[test]
    fn a_key_given_twice_fails() {
        let header = br#"{"t.lora_down.weight": {"dtype": "F16", "shape": [1], "data_offsets": [0, 2]}, "t.lora_down.weight": {"dtype": "F16", "shape": [1], "data_offsets": [0, 2]}}"#;
        let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
        bytes.extend_from_slice(header);
        bytes.extend_from_slice(&[0, 0]);
        assert!(checked(&bytes).unwrap_err().contains("given twice"));
    }

    #[test]
    fn tensors_must_fill_the_data_end_to_end() {
        let t = |b: u64, e: u64, shape: Value| json!({"dtype": "F32", "shape": shape, "data_offsets": [b, e]});
        // A gap between two tensors.
        let gap = json!({"a.lora_down.weight": t(0, 4, json!([1])), "b.lora_up.weight": t(8, 12, json!([1]))});
        assert!(checked(&file(&gap)).unwrap_err().contains("where 4 was expected"));
        // Two that overlap.
        let overlap = json!({"a.lora_down.weight": t(0, 8, json!([2])), "b.lora_up.weight": t(4, 12, json!([2]))});
        assert!(checked(&file(&overlap)).is_err());
        // A shape that doesn't match its bytes.
        let wrong = json!({"a.lora_down.weight": t(0, 8, json!([3]))});
        assert!(checked(&file(&wrong)).unwrap_err().contains("takes 12 bytes"));
        // Bytes after the last tensor.
        let mut extra = file(&json!({"a.lora_down.weight": t(0, 4, json!([1]))}));
        extra.extend_from_slice(&[0; 4]);
        assert!(checked(&extra).unwrap_err().contains("the file holds 8"));
        // A file cut short.
        let mut short = file(&json!({"a.lora_down.weight": t(0, 4, json!([1]))}));
        short.truncate(short.len() - 2);
        assert!(checked(&short).is_err());
        // A type the check doesn't know, and an overflowing shape.
        let odd = json!({"a.lora_down.weight": {"dtype": "F4", "shape": [2], "data_offsets": [0, 1]}});
        assert!(checked(&file(&odd)).unwrap_err().contains("F4"));
        let big = json!({"a.lora_down.weight": t(0, 4, json!([u64::MAX, 2]))});
        assert!(checked(&file(&big)).unwrap_err().contains("overflows"));
    }

    #[test]
    fn a_file_without_lora_tensors_fails() {
        let model =
            json!({"model.diffusion_model.out.2.weight": {"dtype": "F16", "shape": [4], "data_offsets": [0, 8]}});
        assert!(checked(&file(&model)).unwrap_err().contains("no LoRA tensors"));
        for name in ["x.hada_w1_a", "x.lokr_w1", "x.diff", "transformer.a.lora_B.weight"] {
            let h = json!({ name: {"dtype": "F16", "shape": [1], "data_offsets": [0, 2]} });
            assert!(checked(&file(&h)).is_ok(), "{name}");
        }
    }

    #[test]
    fn a_header_may_end_in_spaces() {
        let mut text = sdxl(json!({})).to_string();
        text.push_str("    ");
        let mut bytes = (text.len() as u64).to_le_bytes().to_vec();
        bytes.extend_from_slice(text.as_bytes());
        bytes.resize(bytes.len() + 21506, 0);
        assert!(checked(&bytes).is_ok());
    }

    #[test]
    fn every_family_id_is_unique_and_every_model_names_one() {
        let mut ids: Vec<&str> = FAMILIES.iter().map(|f| f.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), FAMILIES.len());
        for (model, f) in MODEL_FAMILIES {
            assert!(family(f).is_some(), "{model} names {f}, which FAMILIES lacks");
        }
        assert_eq!(model_family("sdxl-base-1.0").map(|f| f.name), Some("SDXL"));
        assert_eq!(model_family("illustrious-xl-v2.0").map(|f| f.id), Some("sdxl"));
        assert_eq!(model_family("my-own-model"), None);
    }

    /// Each registry entry that stable-diffusion.cpp serves as an image
    /// model has a row, so a new one gets a decision.
    #[test]
    fn every_registry_image_model_has_a_family() {
        let meta = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pins/registry/meta");
        let mut checked = 0;
        for entry in std::fs::read_dir(&meta).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            let v: toml::Value = toml::from_str(&text).unwrap();
            let makes_images = v
                .get("outputs")
                .and_then(|o| o.as_array())
                .is_some_and(|o| o.iter().any(|x| x.as_str() == Some("image")));
            let sd =
                v.get("runtime").and_then(|r| r.get("engine")).and_then(|e| e.as_str()) == Some("stable-diffusion.cpp");
            if makes_images && sd {
                let name = path.file_stem().unwrap().to_string_lossy().to_string();
                assert!(model_family(&name).is_some(), "{name} has no row in MODEL_FAMILIES");
                checked += 1;
            }
        }
        assert!(checked >= 12, "only {checked} image models found under {}", meta.display());
    }
}
