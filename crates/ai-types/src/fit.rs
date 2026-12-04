//! How much memory this computer gives the models it serves: the rule the
//! service checks before it starts an engine, and the page's estimate of
//! what fits. It lives here alone, so the two can't disagree; the API sends
//! it to the page as `modelBudget` in `GET /ai/v1/offers`.

use serde::{Deserialize, Serialize};

use crate::{GpuVendor, MachineProfile};

/// The part of the GPU's memory, in percent, the models' files may take:
/// the rest is for the engines' working memory, a chat model's context or
/// an image model's activations. The page estimates what fits from the
/// files and this share. The service's fit check also counts each model's
/// working memory, against [`ModelBudget::room_bytes`]: 15% didn't cover
/// it on a 16 GB Mac, where an image model and a chat model fit by their
/// files, and the image model ran out of GPU memory beside the other.
pub const GPU_SHARE_PERCENT: u64 = 85;

/// The part of the memory, in percent, that models and their engines'
/// working memory may take on a computer without a GPU: the system and
/// its other programs keep the rest. An estimate.
pub const CPU_ROOM_PERCENT: u64 = 75;

/// The memory a Mac keeps for macOS, the browser and other apps, outside
/// any model: 5 GiB. It decides the budget only on Macs with little memory,
/// where the GPU's share would leave them less. A tester's 8 GB MacBook Air
/// froze in swap with a model served.
pub const MAC_RESERVE_BYTES: u64 = 5 << 30;

/// The largest model the page suggests without a GPU. A model runs on the
/// CPU slowly, and a bigger one more slowly; this caps what the page
/// suggests, never what the service starts.
pub const CPU_SUGGEST_BYTES: u64 = 5_500_000_000;

/// Where this computer runs models.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum RunsOn {
    /// NVIDIA or AMD GPUs with memory of their own.
    Gpu,
    /// A Mac's GPU, which shares the computer's memory.
    Shared,
    /// The CPU, in the computer's memory.
    Cpu,
}

/// How much memory this computer gives the models it serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ModelBudget {
    /// Bytes of model files that the models served at once may take
    /// together. Past it, an engine can't load, or the computer runs out
    /// of memory: on a Mac or without a GPU, the memory everything else
    /// runs in.
    pub bytes: u64,
    /// The largest model the page suggests: `bytes`, or less on the CPU,
    /// where a large model runs too slowly to be worth it.
    pub suggest_bytes: u64,
    /// Bytes the models served at once may take together with their
    /// engines' working memory: all of the GPUs' memory, all of a Mac
    /// GPU's share of the memory, or `CPU_ROOM_PERCENT` of the memory
    /// without a GPU. Past it a model's work fails: on a Mac, macOS
    /// refuses the GPU the memory for its next step ("Insufficient
    /// Memory"), and the engine must start again.
    pub room_bytes: u64,
    pub runs_on: RunsOn,
}

impl MachineProfile {
    /// How much memory this computer gives models, from the probe: its
    /// GPUs' memory, the GPU's share of a Mac's memory, or half the memory
    /// without a GPU. None when the probe read no memory, and nothing is
    /// checked then.
    ///
    /// A Mac's GPU may use what macOS gives it, two thirds of the memory
    /// up to 32 GB and three quarters above, as the probe says; past it
    /// macOS fails the engine's work. macOS, the browser and other apps
    /// keep `MAC_RESERVE_BYTES` whatever that share says. Memory another
    /// app holds, such as a model Ollama keeps loaded, is not in the
    /// budget. The engines split a model across GPUs, so every GPU counts.
    pub fn model_budget(&self) -> Option<ModelBudget> {
        let gpus: u64 = self
            .gpus
            .iter()
            .filter(|g| matches!(g.vendor, GpuVendor::Nvidia | GpuVendor::Amd))
            .map(|g| g.memory_bytes)
            .sum();
        // A GPU that reports no memory of its own, such as NVIDIA's GB10,
        // shares the computer's, and counts as no GPU here.
        if gpus > 0 {
            let bytes = share(gpus);
            return Some(ModelBudget { bytes, suggest_bytes: bytes, room_bytes: gpus, runs_on: RunsOn::Gpu });
        }
        if self.memory_bytes == 0 {
            return None;
        }
        let apple = self.gpus.iter().find(|g| g.vendor == GpuVendor::Apple);
        if let Some(apple) = apple.filter(|_| self.unified_memory) {
            let room = apple.memory_bytes.min(self.memory_bytes.saturating_sub(MAC_RESERVE_BYTES));
            let bytes = share(room);
            return Some(ModelBudget {
                bytes,
                suggest_bytes: bytes,
                room_bytes: apple.memory_bytes,
                runs_on: RunsOn::Shared,
            });
        }
        // Half the memory, so the system and the engine's working memory
        // keep the other half.
        let bytes = self.memory_bytes / 2;
        Some(ModelBudget {
            bytes,
            suggest_bytes: bytes.min(CPU_SUGGEST_BYTES),
            room_bytes: self.memory_bytes / 100 * CPU_ROOM_PERCENT,
            runs_on: RunsOn::Cpu,
        })
    }
}

fn share(bytes: u64) -> u64 {
    bytes / 100 * GPU_SHARE_PERCENT
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Gpu, Os};

    const GIB: u64 = 1 << 30;

    fn gpu(vendor: GpuVendor, memory_bytes: u64) -> Gpu {
        Gpu { vendor, name: "GPU".into(), memory_bytes }
    }

    /// A Mac with `gib` GiB, its GPU's share as the probe gives it.
    fn mac(gib: u64, gpu_share: u64) -> MachineProfile {
        MachineProfile {
            os: Os::Macos,
            arch: "aarch64".into(),
            memory_bytes: gib * GIB,
            unified_memory: true,
            gpus: vec![gpu(GpuVendor::Apple, gpu_share)],
            ..MachineProfile::default()
        }
    }

    fn pc(memory_bytes: u64, gpus: Vec<Gpu>) -> MachineProfile {
        MachineProfile { os: Os::Windows, arch: "x86_64".into(), memory_bytes, gpus, ..MachineProfile::default() }
    }

    #[test]
    fn a_gpu_gives_models_its_share_and_several_gpus_add_up() {
        let one = pc(64 * GIB, vec![gpu(GpuVendor::Nvidia, 24_000_000_000)]).model_budget().unwrap();
        assert_eq!(
            one,
            ModelBudget {
                bytes: 20_400_000_000,
                suggest_bytes: 20_400_000_000,
                room_bytes: 24_000_000_000,
                runs_on: RunsOn::Gpu
            }
        );
        let two = pc(64 * GIB, vec![gpu(GpuVendor::Nvidia, 80_000_000_000), gpu(GpuVendor::Amd, 80_000_000_000)]);
        assert_eq!(two.model_budget().unwrap().bytes, 136_000_000_000);
        assert_eq!(two.model_budget().unwrap().room_bytes, 160_000_000_000);
        // An Intel GPU runs no engine here, and a GB10 reports no memory.
        let cpu = pc(64 * GIB, vec![gpu(GpuVendor::Intel, 8 * GIB), gpu(GpuVendor::Nvidia, 0)]);
        assert_eq!(cpu.model_budget().unwrap().runs_on, RunsOn::Cpu);
    }

    #[test]
    fn a_mac_keeps_5_gib_for_macos_and_gives_models_the_gpus_share_of_the_rest() {
        // The GPU's shares are what the probe gives (metal_working_set):
        // two thirds of the memory on a Mac of 32 GB or less.
        let air = mac(8, 5_726_633_984).model_budget().unwrap();
        assert_eq!(air.bytes, 3 * GIB / 100 * 85);
        assert_eq!(air.runs_on, RunsOn::Shared);
        assert_eq!(format!("{:.1}", air.bytes as f64 / 1e9), "2.7");
        // With their working memory, models may take all of the GPU's share.
        assert_eq!(air.room_bytes, 5_726_633_984);
        let sixteen = mac(16, 11_453_251_584).model_budget().unwrap();
        assert_eq!(sixteen.bytes, 11_453_251_584 / 100 * 85, "a 16 GB Mac keeps the GPU's share");
        assert_eq!(format!("{:.1}", sixteen.bytes as f64 / 1e9), "9.7");
        assert_eq!(format!("{:.1}", sixteen.room_bytes as f64 / 1e9), "11.5");
        let twenty_four = mac(24, 16 * GIB).model_budget().unwrap();
        assert_eq!(format!("{:.1}", twenty_four.bytes as f64 / 1e9), "14.6");
        assert_eq!(twenty_four.suggest_bytes, twenty_four.bytes);
        let thirty_six = mac(36, 28_991_029_248).model_budget().unwrap();
        assert_eq!(format!("{:.1}", thirty_six.bytes as f64 / 1e9), "24.6");
        // A Mac with less than the reserve gives models nothing.
        assert_eq!(mac(4, 2_863_316_992).model_budget().unwrap().bytes, 0);
    }

    #[test]
    fn without_a_gpu_models_get_half_the_memory_and_the_page_suggests_small_ones() {
        let big = pc(64 * GIB, vec![]).model_budget().unwrap();
        assert_eq!((big.bytes, big.suggest_bytes, big.runs_on), (32 * GIB, CPU_SUGGEST_BYTES, RunsOn::Cpu));
        assert_eq!(big.room_bytes, 64 * GIB / 100 * 75);
        let small = pc(8_000_000_000, vec![]).model_budget().unwrap();
        assert_eq!((small.bytes, small.suggest_bytes), (4_000_000_000, 4_000_000_000));
        // An Intel Mac has no unified memory.
        let intel_mac = MachineProfile { os: Os::Macos, ..pc(16 * GIB, vec![gpu(GpuVendor::Apple, 0)]) };
        assert_eq!(intel_mac.model_budget().unwrap().bytes, 8 * GIB);
        assert_eq!(pc(0, vec![]).model_budget(), None, "no memory read, nothing checked");
    }

    #[test]
    fn the_page_reads_it_as_the_api_sends_it() {
        let b = mac(8, 5_726_633_984).model_budget().unwrap();
        let v = serde_json::to_value(b).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "bytes": 2_738_041_590u64,
                "suggest_bytes": 2_738_041_590u64,
                "room_bytes": 5_726_633_984u64,
                "runs_on": "shared"
            })
        );
    }
}
