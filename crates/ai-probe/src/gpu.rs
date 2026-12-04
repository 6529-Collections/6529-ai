//! GPUs: NVIDIA through nvidia-smi, AMD through rocm-smi, and the GPU of an
//! Apple Silicon Mac, which shares the machine's memory.

use std::time::Instant;

use ai_types::{Gpu, GpuVendor};

use crate::cmd;

const MIB: u64 = 1 << 20;

pub(crate) fn nvidia(deadline: Instant) -> Vec<Gpu> {
    let args = ["--query-gpu=name,memory.total", "--format=csv,noheader,nounits"];
    let out = cmd::run("nvidia-smi", &args, deadline).or_else(|| {
        // Older Windows drivers install nvidia-smi here without adding it to PATH.
        if cfg!(windows) {
            cmd::run(r"C:\Program Files\NVIDIA Corporation\NVSMI\nvidia-smi.exe", &args, deadline)
        } else {
            None
        }
    });
    out.map(|s| parse_nvidia_smi(&s)).unwrap_or_default()
}

pub(crate) fn amd(deadline: Instant) -> Vec<Gpu> {
    cmd::run("rocm-smi", &["--showproductname", "--showmeminfo", "vram", "--json"], deadline)
        .map(|s| parse_rocm_smi(&s))
        .unwrap_or_default()
}

/// Lines such as `NVIDIA H200, 143771`: the name, then memory in MiB.
pub(crate) fn parse_nvidia_smi(out: &str) -> Vec<Gpu> {
    out.lines()
        .filter_map(|line| {
            // The name comes first because it is the field that could hold a comma.
            let (name, memory) = line.rsplit_once(',')?;
            let name = name.trim();
            let memory = memory.trim();
            let mib = match memory.parse::<u64>() {
                Ok(mib) => mib,
                // GPUs that share memory with the CPU, such as GB10, report no total.
                Err(_) if memory.contains("N/A") => 0,
                Err(_) => return None,
            };
            if name.is_empty() {
                return None;
            }
            Some(Gpu { vendor: GpuVendor::Nvidia, name: name.to_string(), memory_bytes: mib.saturating_mul(MIB) })
        })
        .collect()
}

/// rocm-smi's JSON: one object per `cardN`. Key names changed case between
/// ROCm releases ("Card series", "Card Series"), so keys are matched without case.
pub(crate) fn parse_rocm_smi(out: &str) -> Vec<Gpu> {
    // rocm-smi can print warnings before the JSON.
    let Some(start) = out.find('{') else { return Vec::new() };
    let Some(Ok(serde_json::Value::Object(cards))) =
        serde_json::Deserializer::from_str(&out[start..]).into_iter::<serde_json::Value>().next()
    else {
        return Vec::new();
    };
    let mut gpus = Vec::new();
    for (key, card) in &cards {
        if !key.starts_with("card") {
            continue;
        }
        let Some(fields) = card.as_object() else { continue };
        let field = |wanted: &str| {
            fields
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(wanted))
                .and_then(|(_, v)| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty() && *v != "N/A")
        };
        let memory_bytes = fields
            .iter()
            .find(|(k, _)| {
                let k = k.to_ascii_lowercase();
                k.starts_with("vram total memory") && !k.contains("used")
            })
            .and_then(|(_, v)| v.as_str()?.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let name = field("Card Series")
            .or_else(|| field("Device Name"))
            .or_else(|| field("Card Model"))
            .or_else(|| field("Card SKU"))
            .unwrap_or("AMD GPU");
        gpus.push(Gpu { vendor: GpuVendor::Amd, name: name.to_string(), memory_bytes });
    }
    gpus
}

/// The GPU of an Apple Silicon Mac. It has no memory of its own; this reports
/// the share of unified memory it may use.
pub(crate) fn apple_gpu(cpu_model: &str, memory_bytes: u64, wired_limit_mb: Option<u64>) -> Gpu {
    let share = match wired_limit_mb {
        // Someone raised the limit with `sysctl iogpu.wired_limit_mb`, so that is what Metal allows.
        Some(mb) if mb > 0 => mb.saturating_mul(MIB).min(memory_bytes),
        _ => metal_working_set(memory_bytes),
    };
    let name = if cpu_model.trim().is_empty() { "Apple GPU".to_string() } else { format!("{} GPU", cpu_model.trim()) };
    Gpu { vendor: GpuVendor::Apple, name, memory_bytes: share }
}

/// The memory macOS lets the GPU use by default, Metal's
/// `recommendedMaxWorkingSetSize`: two thirds of the memory on a Mac with
/// 32 GiB or less, three quarters on a larger one, rounded up to whole
/// 16 KiB pages. Only a running Metal program can ask for the figure, which
/// the probe doesn't start, so this follows the rule.
///
/// On a Mac mini M1 with 16 GiB and macOS 15.8, Metal reported
/// 11,453,251,584 bytes, which this gives to the byte. Larger Macs weren't
/// measured here: the line between 32 and 36 GiB is an estimate from the
/// start-up lines llama.cpp prints on such Macs, 22,906,503,168 bytes on 32
/// GiB and 28,991,029,248 on 36 GiB.
pub(crate) fn metal_working_set(memory_bytes: u64) -> u64 {
    const PAGE: u64 = 16 * 1024;
    let share = if memory_bytes > 32 << 30 { memory_bytes / 4 * 3 } else { memory_bytes / 3 * 2 };
    share.next_multiple_of(PAGE).min(memory_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    #[test]
    fn nvidia_smi_eight_h200() {
        let out = "NVIDIA H200, 143771\n".repeat(8);
        let gpus = parse_nvidia_smi(&out);
        assert_eq!(gpus.len(), 8);
        assert_eq!(gpus[0].name, "NVIDIA H200");
        assert_eq!(gpus[0].memory_bytes, 143_771 * MIB);
        assert_eq!(gpus[0].vendor, GpuVendor::Nvidia);
    }

    #[test]
    fn nvidia_smi_mixed_cards_and_windows_line_ends() {
        let out = "NVIDIA GeForce RTX 4090, 24564\r\nNVIDIA GeForce RTX 3060, 12288\r\n";
        let gpus = parse_nvidia_smi(out);
        assert_eq!(gpus.len(), 2);
        assert_eq!(gpus[1].name, "NVIDIA GeForce RTX 3060");
        assert_eq!(gpus[1].memory_bytes, 12 * GIB);
    }

    #[test]
    fn nvidia_smi_unified_memory_part_reports_no_total() {
        let gpus = parse_nvidia_smi("NVIDIA GB10, [N/A]\n");
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].memory_bytes, 0);
    }

    #[test]
    fn nvidia_smi_error_text_gives_no_gpus() {
        let out = "NVIDIA-SMI has failed because it couldn't communicate with the NVIDIA driver, sorry.\n";
        assert!(parse_nvidia_smi(out).is_empty());
        assert!(parse_nvidia_smi("").is_empty());
    }

    #[test]
    fn rocm_smi_json_with_a_warning_first() {
        let out = r#"WARNING: AMD GPU device(s) is/are in a low-power state. Check power control/runtime_status

{"card0": {"VRAM Total Memory (B)": "68702699520", "VRAM Total Used Memory (B)": "10960896",
  "Card Series": "AMD Instinct MI210", "Card Model": "0x740f",
  "Card Vendor": "Advanced Micro Devices, Inc. [AMD/ATI]", "Card SKU": "D67301V"},
 "card1": {"VRAM Total Memory (B)": "25753026560", "VRAM Total Used Memory (B)": "0",
  "Card series": "Navi 31 [Radeon RX 7900 XTX]", "Card model": "0x744c"},
 "system": {"Driver version": "6.8.5"}}"#;
        let gpus = parse_rocm_smi(out);
        assert_eq!(gpus.len(), 2);
        assert_eq!(gpus[0].name, "AMD Instinct MI210");
        assert_eq!(gpus[0].memory_bytes, 68_702_699_520);
        assert_eq!(gpus[0].vendor, GpuVendor::Amd);
        assert_eq!(gpus[1].name, "Navi 31 [Radeon RX 7900 XTX]");
        assert_eq!(gpus[1].memory_bytes, 25_753_026_560);
    }

    #[test]
    fn rocm_smi_garbage_gives_no_gpus() {
        assert!(parse_rocm_smi("ERROR: No AMD GPUs specified").is_empty());
        assert!(parse_rocm_smi("{not json").is_empty());
    }

    #[test]
    fn apple_gpu_gets_metals_share_unless_the_limit_was_raised() {
        let gpu = apple_gpu("Apple M3 Ultra", 512 * GIB, None);
        assert_eq!(gpu.memory_bytes, 384 * GIB);
        assert_eq!(gpu.name, "Apple M3 Ultra GPU");
        assert_eq!(gpu.vendor, GpuVendor::Apple);
        assert_eq!(apple_gpu("Apple M3 Ultra", 512 * GIB, Some(0)).memory_bytes, 384 * GIB);
        assert_eq!(apple_gpu("", 512 * GIB, Some(480 * 1024)).memory_bytes, 480 * GIB);
        assert_eq!(apple_gpu("", 64 * GIB, Some(1 << 30)).memory_bytes, 64 * GIB);
        assert_eq!(apple_gpu("", 64 * GIB, None).name, "Apple GPU");
    }

    /// A tester's Mac ran ERNIE-Image-Turbo out of GPU memory. The probe
    /// gave every Mac three quarters of its memory for the GPU, where macOS
    /// gives Macs of 32 GB and less two thirds: 2 GiB too much on a 24 GB
    /// Mac and 2.7 GiB on a 32 GB one.
    #[test]
    fn a_macs_gpu_gets_two_thirds_up_to_32_gb_and_three_quarters_above() {
        // What Metal reported on a Mac mini M1 with 16 GiB, macOS 15.8.
        assert_eq!(metal_working_set(16 * GIB), 11_453_251_584);
        assert_eq!(metal_working_set(8 * GIB), 5_726_633_984);
        assert_eq!(metal_working_set(24 * GIB), 16 * GIB);
        assert_eq!(metal_working_set(32 * GIB), 22_906_503_168);
        assert_eq!(metal_working_set(36 * GIB), 27 * GIB);
        assert_eq!(metal_working_set(64 * GIB), 48 * GIB);
        assert_eq!(apple_gpu("Apple M4 Pro", 24 * GIB, None).memory_bytes, 16 * GIB);
        assert_eq!(apple_gpu("Apple M3 Max", 36 * GIB, Some(0)).memory_bytes, 27 * GIB);
        assert_eq!(metal_working_set(0), 0);
    }
}
