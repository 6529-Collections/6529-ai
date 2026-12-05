//! What the service passes llama-server so a chat model answers sooner:
//! a draft model, an 8-bit KV cache, prompt reuse, and more slots, with
//! the defaults the benchmark kept for each model and computer
//! (docs/benchmarks.md, "llama.cpp settings").
//!
//! A default holds only where a run of `6529-ai-cli bench` on that kind
//! of computer showed a gain, and, for a setting that changes the numbers
//! the model computes with, where the answers part showed the same
//! answers. The config turns each setting off for every model (`[speed]`)
//! or for one (`[[serve]]`).

/// Where a model's llama-server computes, as the defaults tell computers
/// apart: the benchmark ran on Linux on the CPU, x86-64 and arm64, and on
/// an NVIDIA GPU with CUDA.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    /// llama.cpp on the CPU alone, on Linux.
    Cpu,
    /// llama.cpp with CUDA, on NVIDIA GPUs, on Linux.
    Cuda,
    /// A Mac, which computes with Metal, and Windows, with Vulkan or on
    /// the CPU: no run of the benchmark, so no default applies.
    Other,
}

impl Device {
    /// The device of a computer: Linux with CUDA when the probe found an
    /// NVIDIA GPU, else Linux's CPU.
    pub fn of(mac: bool, windows: bool, nvidia_gpus: usize) -> Device {
        if mac || windows {
            Device::Other
        } else if nvidia_gpus > 0 {
            Device::Cuda
        } else {
            Device::Cpu
        }
    }
}

/// A model the benchmark measured, by the SHA-256 of its `model` file, so
/// a catalog entry and a registry entry with the same file share it, and
/// another file of the same name doesn't.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tested {
    /// Its registry name, for the log.
    pub name: &'static str,
    pub sha256: &'static str,
    pub cpu: Kept,
    pub cuda: Kept,
}

/// What the benchmark kept for one model on one device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    /// The draft model, by its registry name and the SHA-256 of its
    /// `model` file, which must match before it is used.
    pub draft: Option<(&'static str, &'static str)>,
    /// The type of the KV cache's keys and values, such as `q8_0`.
    pub kv_cache: Option<&'static str>,
}

/// The models the benchmark measured. Each value comes from the runs in
/// docs/benchmarks.md.
pub const TESTED: &[Tested] = &[
    // With CUDA on an L4, qwen3-0.6b as a draft made qwen3-vl-8b's Q8_0
    // weights answer at 38.6 tokens a second where they gave 29.7, and the
    // answers part gave the same 50 replies. The draft's cache leaves an
    // L4 room for 4 slots alone, where without it the model gets 8 and
    // 66% more tokens a second at 8 streams. On the CPU, the same draft
    // made qwen3-4b-gguf a third slower, so it has no CPU default.
    Tested {
        name: "qwen3-vl-8b",
        sha256: "0d264b3941185d00a74f75c4245521dae088ff1efc90ab8d1754e83f5844adb0",
        cpu: Kept { draft: None, kv_cache: None },
        cuda: Kept {
            draft: Some(("qwen3-0.6b", "9465e63a22add5354d9bb4b99e90117043c7124007664907259bd16d043bb031")),
            kv_cache: None,
        },
    },
];

/// The smallest run of tokens llama-server moves within its cache to
/// reuse it (`--cache-reuse`): 64 tokens, shorter than most replies the
/// chat page sends back.
pub const CACHE_REUSE_TOKENS: u32 = 64;

/// The defaults for every llama.cpp chat model on a device: prompt reuse,
/// and slots sized from the room the fit check finds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EngineDefaults {
    pub cache_reuse: bool,
    pub size_slots: bool,
}

/// What the benchmark kept for every llama.cpp chat model on `device`.
/// Prompt reuse on the CPU, where it took the later turns' time to first
/// token from 2.65 s to 0.68 s on a c7g.2xlarge; on an L4 it saved 0.01
/// s. Slots sized from the room with CUDA, where 16 slots took an L4's
/// tokens a second at 32 streams from 254 to 598; on the CPU, 8 slots
/// added at most 6% there, and on a c8i.2xlarge took the total at 8
/// streams from 26.7 to 23.7.
pub fn engine_defaults(device: Device) -> EngineDefaults {
    match device {
        Device::Cpu => EngineDefaults { cache_reuse: true, size_slots: false },
        Device::Cuda => EngineDefaults { cache_reuse: false, size_slots: true },
        Device::Other => EngineDefaults::default(),
    }
}

/// The model the benchmark measured whose `model` file is `sha256`.
pub fn tested(sha256: &str) -> Option<&'static Tested> {
    TESTED.iter().find(|t| t.sha256.eq_ignore_ascii_case(sha256))
}

/// One switch's choice in the config: left to the default, turned off, or
/// set to a value of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Choice<T> {
    #[default]
    Default,
    Off,
    Set(T),
}

/// The config's switches for one model: `[speed]` for every model, then
/// its `[[serve]]` entry's own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Switches {
    pub draft: Choice<String>,
    pub kv_cache: Choice<String>,
    pub cache_reuse: Choice<u32>,
    /// Off when the config sets `parallel` or `[speed] slots = false`.
    pub size_slots: Choice<()>,
}

/// What the service passes llama-server for one model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Speed {
    /// The draft model: a catalog ID or a registry name.
    pub draft: Option<String>,
    /// The SHA-256 its `model` file must have, for a default draft.
    pub draft_sha256: Option<String>,
    pub kv_cache: Option<String>,
    pub cache_reuse: Option<u32>,
    pub size_slots: bool,
}

/// The settings for a llama.cpp chat model whose `model` file is
/// `sha256`, on `device`, with the config's `switches` over the defaults.
pub fn resolve(sha256: Option<&str>, device: Device, switches: &Switches) -> Speed {
    let kept = sha256.and_then(tested).map(|t| match device {
        Device::Cpu => t.cpu,
        Device::Cuda => t.cuda,
        Device::Other => Kept::default(),
    });
    let kept = kept.unwrap_or_default();
    let engine = engine_defaults(device);
    let (draft, draft_sha256) = match &switches.draft {
        Choice::Set(name) => (Some(name.clone()), None),
        Choice::Off => (None, None),
        Choice::Default => match kept.draft {
            Some((name, sha)) => (Some(name.to_string()), Some(sha.to_string())),
            None => (None, None),
        },
    };
    let kv_cache = match &switches.kv_cache {
        Choice::Set(t) => Some(t.clone()),
        Choice::Off => None,
        Choice::Default => kept.kv_cache.map(str::to_string),
    };
    let cache_reuse = match switches.cache_reuse {
        Choice::Set(n) => Some(n),
        Choice::Off => None,
        Choice::Default => engine.cache_reuse.then_some(CACHE_REUSE_TOKENS),
    };
    let size_slots = match switches.size_slots {
        Choice::Set(()) => true,
        Choice::Off => false,
        Choice::Default => engine.size_slots,
    };
    Speed { draft, draft_sha256, kv_cache, cache_reuse, size_slots }
}

/// The KV cache types llama-server takes for `-ctk` and `-ctv`.
pub const CACHE_TYPES: [&str; 9] = ["f32", "f16", "bf16", "q8_0", "q4_0", "q4_1", "iq4_nl", "q5_0", "q5_1"];

/// The slot counts the service tries, largest first, when it sizes them
/// from the room. Four is llama-server's own number when none is given.
pub const SLOT_STEPS: [u32; 4] = [32, 16, 8, 4];

/// The part of the room left after a model with 4 slots that more slots
/// may take, in percent: half, so a second model still finds room.
pub const SLOT_ROOM_PERCENT: u64 = 50;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mac_and_windows_get_no_default_and_linux_tells_cuda_from_the_cpu() {
        assert_eq!(Device::of(true, false, 0), Device::Other);
        assert_eq!(Device::of(false, true, 1), Device::Other);
        assert_eq!(Device::of(false, true, 0), Device::Other, "no run on Windows's CPU either");
        assert_eq!(Device::of(false, false, 2), Device::Cuda);
        assert_eq!(Device::of(false, false, 0), Device::Cpu);
    }

    #[test]
    fn the_config_sets_or_turns_off_each_setting_over_the_defaults() {
        let s = Switches {
            draft: Choice::Set("small".into()),
            kv_cache: Choice::Set("q8_0".into()),
            cache_reuse: Choice::Set(128),
            size_slots: Choice::Set(()),
        };
        let got = resolve(None, Device::Other, &s);
        assert_eq!(got.draft.as_deref(), Some("small"));
        assert_eq!(got.draft_sha256, None, "a draft the config names has no hash to match");
        assert_eq!(got.kv_cache.as_deref(), Some("q8_0"));
        assert_eq!((got.cache_reuse, got.size_slots), (Some(128), true));
        let off =
            Switches { draft: Choice::Off, kv_cache: Choice::Off, cache_reuse: Choice::Off, size_slots: Choice::Off };
        assert_eq!(resolve(None, Device::Cpu, &off), Speed::default());
    }

    #[test]
    fn an_untested_model_gets_only_the_engines_defaults() {
        let got = resolve(Some(&"0".repeat(64)), Device::Cpu, &Switches::default());
        assert_eq!((got.draft, got.kv_cache), (None, None));
        let e = engine_defaults(Device::Cpu);
        assert_eq!(got.cache_reuse, e.cache_reuse.then_some(CACHE_REUSE_TOKENS));
        assert_eq!(got.size_slots, e.size_slots);
        assert_eq!(resolve(None, Device::Other, &Switches::default()), Speed::default());
    }

    #[test]
    fn qwen3_vl_8b_drafts_with_qwen3_0_6b_with_cuda_alone_and_the_engines_defaults_follow_the_device() {
        let vl = "0d264b3941185d00a74f75c4245521dae088ff1efc90ab8d1754e83f5844adb0";
        let cuda = resolve(Some(vl), Device::Cuda, &Switches::default());
        assert_eq!(cuda.draft.as_deref(), Some("qwen3-0.6b"));
        assert_eq!(cuda.draft_sha256.as_deref(), Some(tested(vl).unwrap().cuda.draft.unwrap().1));
        assert_eq!((cuda.kv_cache, cuda.cache_reuse, cuda.size_slots), (None, None, true));
        let cpu = resolve(Some(&vl.to_uppercase()), Device::Cpu, &Switches::default());
        assert_eq!((cpu.draft, cpu.cache_reuse, cpu.size_slots), (None, Some(CACHE_REUSE_TOKENS), false));
        assert_eq!(resolve(Some(vl), Device::Other, &Switches::default()), Speed::default());
        let off = Switches { draft: Choice::Off, ..Switches::default() };
        assert_eq!(resolve(Some(vl), Device::Cuda, &off).draft, None);
    }

    #[test]
    fn each_tested_model_is_listed_once_with_a_hash_and_drafts_that_are_tested_too() {
        for (i, t) in TESTED.iter().enumerate() {
            assert_eq!(t.sha256.len(), 64, "{}", t.name);
            assert!(t.sha256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()), "{}", t.name);
            assert!(TESTED[..i].iter().all(|o| o.sha256 != t.sha256 && o.name != t.name), "{}", t.name);
            for kept in [t.cpu, t.cuda] {
                if let Some(k) = kept.kv_cache {
                    assert!(CACHE_TYPES.contains(&k), "{}: {k}", t.name);
                }
                if let Some((name, sha)) = kept.draft {
                    assert_eq!(sha.len(), 64, "{}'s draft {name}", t.name);
                    assert_ne!(sha, t.sha256, "{} can't draft for itself", t.name);
                }
            }
        }
    }
}
