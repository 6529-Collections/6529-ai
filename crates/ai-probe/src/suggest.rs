//! Turns a machine profile into advice for each of the five offers.
//! `suggested` is our advice and the person decides. The limits say what
//! an offer exposes and what it costs the machine, including what the
//! service does not do for it: nothing pauses an offer on battery or while
//! someone uses the computer.

use ai_types::{Cloud, CloudProvider, Gpu, GpuVendor, MachineProfile, Offer, OfferSuggestion, Os};

/// Sizes are in binary units and shown as "GB", the way operating systems show them.
const GIB: u64 = 1 << 30;
/// Cards sold as 16 GB report a little under 16 GiB (an RTX 4080 shows
/// 16376 MiB), so the bar sits just below.
const MIN_GPU_MEMORY: u64 = 15 * GIB + GIB / 2;
/// Macs sold with 32 GB report exactly 32 GiB; the slack only guards rounding.
const MIN_MAC_MEMORY: u64 = 31 * GIB + GIB / 2;
const MIN_IPFS_FREE: u64 = 100 * GIB;

/// The memory, in GiB, that each class of model needs with 4-bit weights and
/// room for a modest context. A 70B model at 4 bits is about 40 GiB of
/// weights, for example.
const MODEL_CLASSES: [(u64, &str); 9] = [
    (6, "8B"),
    (11, "14B"),
    (22, "32B"),
    (46, "70B"),
    (70, "120B"),
    (150, "235B"),
    (300, "480B"),
    (420, "670B"),
    (640, "1T"),
];

/// Nothing in the service acts on the battery.
const ON_BATTERY_TOO: &str = "keeps running on battery: nothing pauses it when the laptop is unplugged";
const GATEWAY_ADDRESS: &str = "local mode answers on this machine alone; gateway mode serves others on this machine's own address, at home your home's address";

/// What the advice depends on beyond the hardware.
struct Setting<'a> {
    /// Has a battery. A battery is the only sign of a laptop the profile carries.
    laptop: bool,
    on_battery_now: bool,
    /// A computer someone sits at: a laptop, or a Mac or Windows machine not on a cloud.
    personal: bool,
    cloud: Option<&'a Cloud>,
}

impl<'a> Setting<'a> {
    fn of(p: &'a MachineProfile) -> Self {
        let laptop = p.on_battery.is_some();
        let cloud = p.cloud.as_ref();
        Setting {
            laptop,
            on_battery_now: p.on_battery == Some(true),
            personal: laptop || (cloud.is_none() && matches!(p.os, Os::Macos | Os::Windows)),
            cloud,
        }
    }
}

pub(crate) fn suggest(p: &MachineProfile) -> Vec<OfferSuggestion> {
    let s = Setting::of(p);
    Offer::ALL
        .iter()
        .map(|&offer| match offer {
            Offer::Inference => inference(p, &s),
            Offer::Vm | Offer::Hosting => sessions(p, &s, offer),
            Offer::Ipfs => ipfs(p, &s),
            Offer::InternetAccess => internet_access(p, &s),
        })
        .collect()
}

fn inference(p: &MachineProfile, s: &Setting) -> OfferSuggestion {
    if let Some(why) = crate::cpu::engines_cant_run(p) {
        return OfferSuggestion {
            offer: Offer::Inference,
            suggested: false,
            reason: why,
            limits: vec!["if turned on anyway, no engine starts here".to_string()],
        };
    }
    let gpus: Vec<&Gpu> = p.gpus.iter().filter(|g| matches!(g.vendor, GpuVendor::Nvidia | GpuVendor::Amd)).collect();
    let largest = gpus.iter().map(|g| g.memory_bytes).max().unwrap_or(0);
    let mut limits = Vec::new();
    let reason = if largest >= MIN_GPU_MEMORY {
        // The engines split a model across GPUs, so all of them count.
        let total = gpus.iter().map(|g| g.memory_bytes).sum();
        if gpus.len() > 1 {
            limits.push("a model larger than one GPU is split across GPUs, which runs slower than on one".to_string());
        }
        format!("{}: fits models up to about {} parameters at 4-bit", describe_gpus(&gpus), model_class(total))
    } else if p.unified_memory && p.memory_bytes >= MIN_MAC_MEMORY {
        let share = p
            .gpus
            .iter()
            .find(|g| g.vendor == GpuVendor::Apple)
            .map(|g| g.memory_bytes)
            .unwrap_or_else(|| crate::gpu::metal_working_set(p.memory_bytes));
        limits.push("the GPU's share of memory is an estimate; macOS sets the real limit".to_string());
        format!(
            "{} of unified memory, about {} of it for the GPU: fits models up to about {} parameters at 4-bit",
            gb(p.memory_bytes),
            gb(share),
            model_class(share)
        )
    } else {
        let reason = if largest > 0 {
            format!("the largest GPU has {}, under the 16 GB useful models need", gb(largest))
        } else if p.unified_memory {
            format!("{} of unified memory, under the 32 GB useful models need", gb(p.memory_bytes))
        } else if !p.gpus.is_empty() {
            "no NVIDIA, AMD or Apple GPU".to_string()
        } else {
            "no GPU".to_string()
        };
        return OfferSuggestion {
            offer: Offer::Inference,
            suggested: false,
            reason: format!("{reason}: this machine does better using inference from others"),
            limits: vec!["if turned on anyway, only small models run, and slowly".to_string()],
        };
    };
    limits.push("sizes assume 4-bit weights and a modest context; longer contexts need more memory".to_string());
    if s.personal {
        limits.push(
            "the engines take the GPU whenever a request comes, even while someone uses this computer".to_string(),
        );
    }
    if s.laptop {
        limits.push(ON_BATTERY_TOO.to_string());
    }
    if s.cloud.is_none() {
        limits.push(GATEWAY_ADDRESS.to_string());
    }
    OfferSuggestion { offer: Offer::Inference, suggested: true, reason, limits }
}

/// VMs (agents' work sessions) and hosting (agents' long-running apps) run on
/// the same sandbox, so they share one rule.
fn sessions(p: &MachineProfile, s: &Setting, offer: Offer) -> OfferSuggestion {
    let (what, who) = if offer == Offer::Vm { ("agents' work sessions", "sessions") } else { ("agents' apps", "apps") };
    // gVisor and Firecracker run on Linux, Apple's Virtualization framework
    // on a Mac, and OpenVMM on Windows Hypervisor Platform on Windows.
    let elsewhere = match p.os {
        Os::Linux => None,
        Os::Macos if p.virtualization.apple_virtualization => None,
        Os::Macos => {
            Some(format!("{what} run in Linux VMs on Apple's Virtualization framework, which this Mac doesn't offer"))
        }
        Os::Windows if p.virtualization.hypervisor_platform => None,
        Os::Windows => Some(format!(
            "{what} need Windows Hypervisor Platform, which is off; the installer's choice to turn it on, or Windows \
             Features, turns it on, and Windows restarts to finish"
        )),
        Os::Other => Some(format!("{what} run only on Linux, macOS and Windows")),
    };
    if let Some(reason) = elsewhere {
        return OfferSuggestion { offer, suggested: false, reason, limits: Vec::new() };
    }
    let (reason, mut limits) = if p.os == Os::Windows {
        (
            format!("{what} run in Linux VMs through OpenVMM on Windows Hypervisor Platform, one VM each"),
            vec![
                "a session gets whole cores, its limit rounded down, and at least one".to_string(),
                "OpenVMM runs as you, so a flaw in it or in the hypervisor gives a session your rights here"
                    .to_string(),
            ],
        )
    } else if p.os == Os::Macos {
        (
            format!("{what} run in Linux VMs on Apple's Virtualization framework, one VM each"),
            vec![
                "a session gets whole cores, its limit rounded down, and at least one".to_string(),
                "the VM runner runs as you, so a flaw in the Virtualization framework gives a session your rights here"
                    .to_string(),
            ],
        )
    } else if p.virtualization.kvm {
        (
            format!("{what} run in Firecracker microVMs, on this machine's KVM"),
            vec![
                "Firecracker needs the guest kernel and image that deploy/guest/build.sh builds".to_string(),
                "Firecracker runs without its jailer, so a flaw in it or in KVM gives a session the service's rights here"
                    .to_string(),
            ],
        )
    } else {
        (
            format!("{what} run under gVisor, which needs no hardware virtualization"),
            vec!["gVisor is not a VM: it isolates less strongly than KVM and runs system-call-heavy work slower"
                .to_string()],
        )
    };
    if offer == Offer::Hosting {
        limits.push("nothing outside this machine reaches an app: inbound ports are not built".to_string());
        if s.personal {
            limits.push("apps run around the clock, so this computer has to stay on".to_string());
        }
    }
    if s.cloud.is_none() {
        limits.push(format!(
            "{who} reach the internet only through this machine's own internet access offer, so their traffic leaves from this machine's address, at home your home's address"
        ));
    }
    if s.personal {
        limits.push(format!(
            "each session is held to the offer's CPU and memory limits, and nothing pauses {who} while someone uses this computer"
        ));
    }
    if s.laptop {
        limits.push(ON_BATTERY_TOO.to_string());
    }
    if s.on_battery_now {
        return OfferSuggestion {
            offer,
            suggested: false,
            reason: format!("{reason}, but this laptop runs on battery now"),
            limits,
        };
    }
    OfferSuggestion { offer, suggested: true, reason, limits }
}

fn ipfs(p: &MachineProfile, s: &Setting) -> OfferSuggestion {
    let roomiest = |ephemeral: bool| {
        p.disks
            .iter()
            .filter(|d| d.ephemeral == ephemeral && d.free_bytes >= MIN_IPFS_FREE)
            .max_by_key(|d| d.free_bytes)
    };
    let mut limits = Vec::new();
    let reason = if let Some(disk) = roomiest(false) {
        if s.cloud.is_none() {
            limits.push(
                "IPFS peers this node connects to see this machine's address, at home your home's address".to_string(),
            );
            limits.push(
                "announcing, off unless the config turns it on, publishes that address beside the CIDs this node pins"
                    .to_string(),
            );
        }
        if s.personal {
            limits.push("disk use capped at the offer's storage_gb; upload is not capped".to_string());
        }
        if s.laptop {
            limits.push("serves only while the laptop is awake, and keeps serving on battery".to_string());
        }
        format!("{} free on {}", gb(disk.free_bytes), disk.mount)
    } else if let Some(disk) = roomiest(true) {
        limits.push("cache only: the local drives are erased when the instance stops".to_string());
        format!("{} free on {}, a local drive of this instance", gb(disk.free_bytes), disk.mount)
    } else {
        let reason = match p.disks.iter().max_by_key(|d| d.free_bytes) {
            Some(d) => format!("{} free on {}, under the 100 GB storage needs", gb(d.free_bytes), d.mount),
            None => "no disk found".to_string(),
        };
        return OfferSuggestion { offer: Offer::Ipfs, suggested: false, reason, limits };
    };
    if let Some(cloud) = s.cloud.filter(|c| c.charges_egress) {
        limits.push(format!("{} charges for outbound traffic, so serving content costs money", provider_name(cloud)));
    }
    OfferSuggestion { offer: Offer::Ipfs, suggested: true, reason, limits }
}

fn internet_access(p: &MachineProfile, s: &Setting) -> OfferSuggestion {
    let offer = Offer::InternetAccess;
    if let Some(cloud) = s.cloud {
        let mut limits =
            vec!["others' traffic leaves from this instance's address, so complaints about it come to this account"
                .to_string()];
        if cloud.charges_egress {
            limits.insert(
                0,
                format!(
                    "{} charges for outbound traffic: every byte agents send out is billed to this account",
                    provider_name(cloud)
                ),
            );
        }
        let mut reason = match cloud.provider {
            CloudProvider::Other => "a cloud instance".to_string(),
            _ => format!("a cloud instance on {}", provider_name(cloud)),
        };
        if let Some(t) = &cloud.instance_type {
            reason.push_str(&format!(", {t}"));
        }
        return OfferSuggestion { offer, suggested: true, reason, limits };
    }
    let mut limits = vec![
        "others' traffic leaves from this machine's address, at home your home's address: sites they visit see it, and complaints and blocks come back to it"
            .to_string(),
    ];
    match p.public_address {
        Some(true) => {
            if s.personal {
                limits
                    .push("upload is not capped as a whole; each client's policy can cap its bytes a day".to_string());
            }
            if s.laptop {
                limits.push(ON_BATTERY_TOO.to_string());
            }
            OfferSuggestion { offer, suggested: true, reason: "this machine has a public address".to_string(), limits }
        }
        Some(false) => OfferSuggestion {
            offer,
            suggested: false,
            reason: "no public address, and not a cloud instance".to_string(),
            limits,
        },
        None => OfferSuggestion {
            offer,
            suggested: false,
            reason: "not a cloud instance, and the public address was not checked".to_string(),
            limits,
        },
    }
}

fn model_class(memory_bytes: u64) -> &'static str {
    MODEL_CLASSES.iter().rev().find(|(gib, _)| memory_bytes >= gib * GIB).map(|(_, class)| *class).unwrap_or("3B")
}

/// "8 NVIDIA H200 GPUs with 140 GB each", or "NVIDIA GeForce RTX 4090 with 24 GB".
fn describe_gpus(gpus: &[&Gpu]) -> String {
    let mut groups: Vec<(&str, u64, usize)> = Vec::new();
    for g in gpus {
        match groups.iter_mut().find(|(name, memory, _)| *name == g.name && *memory == g.memory_bytes) {
            Some(group) => group.2 += 1,
            None => groups.push((&g.name, g.memory_bytes, 1)),
        }
    }
    groups
        .iter()
        .map(|&(name, memory, count)| match count {
            1 => format!("{name} with {}", gb(memory)),
            n => format!("{n} {name} GPUs with {} each", gb(memory)),
        })
        .collect::<Vec<_>>()
        .join(" and ")
}

fn gb(bytes: u64) -> String {
    let gib = bytes as f64 / GIB as f64;
    if gib >= 10_240.0 {
        format!("{:.0} TB", gib / 1024.0)
    } else if gib >= 1024.0 {
        format!("{:.1} TB", gib / 1024.0)
    } else {
        format!("{gib:.0} GB")
    }
}

fn provider_name(cloud: &Cloud) -> &'static str {
    match cloud.provider {
        CloudProvider::Aws => "AWS",
        CloudProvider::Gcp => "Google Cloud",
        CloudProvider::Azure => "Azure",
        CloudProvider::Other => "the cloud",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_types::{Cpu, Disk, Virtualization};

    const MIB: u64 = 1 << 20;

    fn disk(mount: &str, free_gib: u64, ephemeral: bool) -> Disk {
        Disk { mount: mount.into(), total_bytes: free_gib * 2 * GIB, free_bytes: free_gib * GIB, ephemeral }
    }

    fn get(list: &[OfferSuggestion], offer: Offer) -> &OfferSuggestion {
        list.iter().find(|s| s.offer == offer).unwrap()
    }

    fn has_limit(s: &OfferSuggestion, words: &str) -> bool {
        s.limits.iter().any(|l| l.contains(words))
    }

    fn macbook_air_16gb_on_battery() -> MachineProfile {
        MachineProfile {
            os: Os::Macos,
            arch: "aarch64".into(),
            cpu: Cpu { model: "Apple M2".into(), physical_cores: 8, logical_cores: 8, ..Cpu::default() },
            memory_bytes: 16 * GIB,
            unified_memory: true,
            gpus: vec![Gpu { vendor: GpuVendor::Apple, name: "Apple M2 GPU".into(), memory_bytes: 12 * GIB }],
            disks: vec![disk("/", 300, false), disk("/System/Volumes/Data", 300, false)],
            virtualization: Virtualization { apple_virtualization: true, ..Default::default() },
            cloud: None,
            on_battery: Some(true),
            public_address: None,
        }
    }

    fn mac_studio_512gb() -> MachineProfile {
        MachineProfile {
            os: Os::Macos,
            arch: "aarch64".into(),
            cpu: Cpu { model: "Apple M3 Ultra".into(), physical_cores: 32, logical_cores: 32, ..Cpu::default() },
            memory_bytes: 512 * GIB,
            unified_memory: true,
            gpus: vec![Gpu { vendor: GpuVendor::Apple, name: "Apple M3 Ultra GPU".into(), memory_bytes: 384 * GIB }],
            disks: vec![disk("/System/Volumes/Data", 3000, false)],
            virtualization: Virtualization { apple_virtualization: true, ..Default::default() },
            cloud: None,
            on_battery: None,
            public_address: None,
        }
    }

    fn linux_laptop_on_battery() -> MachineProfile {
        MachineProfile {
            os: Os::Linux,
            arch: "x86_64".into(),
            cpu: Cpu {
                model: "Intel(R) Core(TM) Ultra 7 155H".into(),
                physical_cores: 16,
                logical_cores: 22,
                ..Cpu::default()
            },
            memory_bytes: 32 * GIB,
            unified_memory: false,
            gpus: vec![],
            disks: vec![disk("/", 400, false)],
            virtualization: Virtualization { kvm: true, ..Default::default() },
            cloud: None,
            on_battery: Some(true),
            public_address: None,
        }
    }

    fn linux_server_kvm_no_gpu() -> MachineProfile {
        MachineProfile {
            os: Os::Linux,
            arch: "x86_64".into(),
            cpu: Cpu {
                model: "AMD EPYC 9654 96-Core Processor".into(),
                physical_cores: 96,
                logical_cores: 192,
                ..Cpu::default()
            },
            memory_bytes: 768 * GIB,
            unified_memory: false,
            gpus: vec![],
            disks: vec![disk("/", 80, false), disk("/srv", 7000, false)],
            virtualization: Virtualization { kvm: true, ..Default::default() },
            cloud: None,
            on_battery: None,
            public_address: Some(true),
        }
    }

    fn aws_8x_h200_no_kvm() -> MachineProfile {
        MachineProfile {
            os: Os::Linux,
            arch: "x86_64".into(),
            cpu: Cpu {
                model: "Intel(R) Xeon(R) Platinum 8488C".into(),
                physical_cores: 96,
                logical_cores: 192,
                ..Cpu::default()
            },
            memory_bytes: 2048 * GIB,
            unified_memory: false,
            gpus: vec![Gpu { vendor: GpuVendor::Nvidia, name: "NVIDIA H200".into(), memory_bytes: 143_771 * MIB }; 8],
            disks: vec![disk("/", 60, false), disk("/opt/dlami/nvme", 28_000, true)],
            virtualization: Virtualization::default(),
            cloud: Some(Cloud {
                provider: CloudProvider::Aws,
                instance_type: Some("p5en.48xlarge".into()),
                charges_egress: true,
            }),
            on_battery: None,
            public_address: None,
        }
    }

    #[test]
    fn one_suggestion_per_offer_in_order() {
        for p in [macbook_air_16gb_on_battery(), mac_studio_512gb(), MachineProfile::default()] {
            let offers: Vec<Offer> = suggest(&p).iter().map(|s| s.offer).collect();
            assert_eq!(offers, Offer::ALL);
        }
    }

    #[test]
    fn laptop_16gb_on_battery() {
        let list = suggest(&macbook_air_16gb_on_battery());
        let inference = get(&list, Offer::Inference);
        assert!(!inference.suggested);
        assert!(inference.reason.contains("16 GB of unified memory"), "{}", inference.reason);
        assert!(inference.reason.contains("using inference from others"));
        for offer in [Offer::Vm, Offer::Hosting] {
            let s = get(&list, offer);
            assert!(!s.suggested, "{offer:?}: the laptop runs on battery now");
            assert!(s.reason.contains("Linux VMs on Apple's Virtualization framework"), "{}", s.reason);
            assert!(s.reason.ends_with("but this laptop runs on battery now"), "{}", s.reason);
            assert!(has_limit(s, "whole cores"), "{:?}", s.limits);
        }
        let mut no_vz = macbook_air_16gb_on_battery();
        no_vz.virtualization.apple_virtualization = false;
        let s = get(&suggest(&no_vz), Offer::Vm).clone();
        assert!(!s.suggested && s.reason.contains("which this Mac doesn't offer"), "{}", s.reason);
        let ipfs = get(&list, Offer::Ipfs);
        assert!(ipfs.suggested);
        assert!(has_limit(ipfs, "keeps serving on battery"));
        assert!(has_limit(ipfs, "peers this node connects to see this machine's address"));
        assert!(has_limit(ipfs, "announcing, off unless the config turns it on"));
        assert!(has_limit(ipfs, "upload is not capped"));
        let net = get(&list, Offer::InternetAccess);
        assert!(!net.suggested);
        assert!(has_limit(net, "your home's address"));
    }

    #[test]
    fn linux_laptop_on_battery_then_on_mains() {
        let list = suggest(&linux_laptop_on_battery());
        for offer in [Offer::Vm, Offer::Hosting] {
            let s = get(&list, offer);
            assert!(!s.suggested, "{offer:?}");
            assert!(s.reason.contains("runs on battery now"), "{}", s.reason);
            assert!(has_limit(s, "keeps running on battery"));
        }

        let p = MachineProfile { on_battery: Some(false), ..linux_laptop_on_battery() };
        let list = suggest(&p);
        let vm = get(&list, Offer::Vm);
        assert!(vm.suggested);
        assert!(has_limit(vm, "keeps running on battery"));
        assert!(has_limit(vm, "nothing pauses sessions while someone uses this computer"));
        assert!(has_limit(vm, "only through this machine's own internet access offer"));
        assert!(vm.reason.contains("Firecracker microVMs"), "{}", vm.reason);
        let hosting = get(&list, Offer::Hosting);
        assert!(hosting.suggested);
        assert!(has_limit(hosting, "inbound ports are not built"));
        assert!(has_limit(hosting, "has to stay on"));
    }

    #[test]
    fn a_processor_without_the_engines_instructions_is_not_suggested_for_inference() {
        // A Raspberry Pi 4 with 8 GB and a 1 TB disk: IPFS still fits.
        let pi = MachineProfile {
            os: Os::Linux,
            arch: "aarch64".into(),
            cpu: Cpu {
                physical_cores: 4,
                logical_cores: 4,
                missing_features: vec!["asimddp".into(), "fphp".into(), "asimdhp".into()],
                ..Cpu::default()
            },
            memory_bytes: 8 * GIB,
            disks: vec![disk("/", 900, false)],
            ..MachineProfile::default()
        };
        let list = suggest(&pi);
        let inference = get(&list, Offer::Inference);
        assert!(!inference.suggested);
        assert!(inference.reason.starts_with("this processor can't run 6529 AI's engines"), "{}", inference.reason);
        assert!(inference.reason.ends_with("it lacks asimddp, fphp and asimdhp"), "{}", inference.reason);
        assert!(has_limit(inference, "no engine starts here"));
        assert!(get(&list, Offer::Ipfs).suggested);
    }

    #[test]
    fn mac_studio_with_512gb() {
        let list = suggest(&mac_studio_512gb());
        let inference = get(&list, Offer::Inference);
        assert!(inference.suggested);
        assert!(inference.reason.contains("512 GB of unified memory"), "{}", inference.reason);
        assert!(inference.reason.contains("about 384 GB of it for the GPU"));
        assert!(inference.reason.contains("about 480B parameters"));
        assert!(has_limit(inference, "estimate"));
        assert!(has_limit(inference, "gateway mode serves others on this machine's own address"));
        assert!(has_limit(inference, "even while someone uses this computer"));
        assert!(!has_limit(inference, "battery"));
        assert!(get(&list, Offer::Vm).suggested, "a Mac on mains power runs sessions");
        assert!(get(&list, Offer::Vm).reason.contains("Linux VMs on Apple's Virtualization framework"));
        assert!(get(&list, Offer::Hosting).suggested);
        assert!(get(&list, Offer::Ipfs).suggested);
        assert_eq!(get(&list, Offer::Ipfs).reason, "2.9 TB free on /System/Volumes/Data");
        let net = get(&list, Offer::InternetAccess);
        assert!(!net.suggested);
        assert!(net.reason.contains("not checked"));
    }

    #[test]
    fn linux_server_with_kvm_and_no_gpu() {
        let list = suggest(&linux_server_kvm_no_gpu());
        let inference = get(&list, Offer::Inference);
        assert!(!inference.suggested);
        assert_eq!(inference.reason, "no GPU: this machine does better using inference from others");
        let vm = get(&list, Offer::Vm);
        assert!(vm.suggested);
        assert!(vm.reason.contains("Firecracker microVMs, on this machine's KVM"), "{}", vm.reason);
        assert!(has_limit(vm, "deploy/guest/build.sh"));
        assert!(has_limit(vm, "without its jailer"));
        assert!(!has_limit(vm, "gVisor"));
        assert!(!has_limit(vm, "while someone uses this computer"));
        assert!(get(&list, Offer::Hosting).suggested);
        let ipfs = get(&list, Offer::Ipfs);
        assert!(ipfs.suggested);
        assert_eq!(ipfs.reason, "6.8 TB free on /srv");
        assert!(!has_limit(ipfs, "cache only"));
        let net = get(&list, Offer::InternetAccess);
        assert!(net.suggested);
        assert_eq!(net.reason, "this machine has a public address");
        assert!(has_limit(net, "complaints and blocks"));
    }

    #[test]
    fn aws_gpu_instance_with_ephemeral_nvme_and_no_kvm() {
        let list = suggest(&aws_8x_h200_no_kvm());
        let inference = get(&list, Offer::Inference);
        assert!(inference.suggested);
        assert!(inference.reason.starts_with("8 NVIDIA H200 GPUs with 140 GB each"), "{}", inference.reason);
        assert!(inference.reason.contains("about 1T parameters"));
        assert!(has_limit(inference, "split across GPUs"));
        assert!(!has_limit(inference, "gateway mode"));
        for offer in [Offer::Vm, Offer::Hosting] {
            let s = get(&list, offer);
            assert!(s.suggested);
            assert!(s.reason.contains("gVisor"));
            assert!(has_limit(s, "isolates less strongly"));
            assert!(!has_limit(s, "Firecracker"));
            assert!(!has_limit(s, "your home's address"));
        }
        let ipfs = get(&list, Offer::Ipfs);
        assert!(ipfs.suggested);
        assert!(ipfs.reason.contains("/opt/dlami/nvme"), "{}", ipfs.reason);
        assert!(has_limit(ipfs, "cache only: the local drives are erased when the instance stops"));
        assert!(has_limit(ipfs, "AWS charges for outbound traffic"));
        let net = get(&list, Offer::InternetAccess);
        assert!(net.suggested);
        assert_eq!(net.reason, "a cloud instance on AWS, p5en.48xlarge");
        assert!(has_limit(net, "AWS charges for outbound traffic"));
    }

    #[test]
    fn a_16gb_card_counts_and_an_8gb_card_does_not() {
        let card = |mib: u64| MachineProfile {
            os: Os::Windows,
            gpus: vec![Gpu { vendor: GpuVendor::Nvidia, name: "NVIDIA GeForce RTX".into(), memory_bytes: mib * MIB }],
            ..MachineProfile::default()
        };
        let rtx_4080 = suggest(&card(16_376));
        assert!(get(&rtx_4080, Offer::Inference).suggested);
        assert!(get(&rtx_4080, Offer::Inference).reason.contains("about 14B"));
        let rtx_4060 = suggest(&card(8_188));
        assert!(!get(&rtx_4060, Offer::Inference).suggested);
        assert!(get(&rtx_4060, Offer::Inference).reason.contains("the largest GPU has 8 GB"));
    }

    #[test]
    fn gaming_laptop_with_a_big_gpu_offers_inference() {
        let p = MachineProfile {
            os: Os::Windows,
            gpus: vec![Gpu {
                vendor: GpuVendor::Nvidia,
                name: "NVIDIA GeForce RTX 5090 Laptop GPU".into(),
                memory_bytes: 24 * GIB,
            }],
            on_battery: Some(false),
            virtualization: Virtualization { hyper_v: true, ..Default::default() },
            ..MachineProfile::default()
        };
        let list = suggest(&p);
        let inference = get(&list, Offer::Inference);
        assert!(inference.suggested);
        assert!(inference.reason.contains("about 32B"));
        assert!(has_limit(inference, "keeps running on battery"));
        assert!(has_limit(inference, "gateway mode"));
        let vm = get(&list, Offer::Vm);
        assert!(!vm.suggested);
        assert!(
            vm.reason.starts_with("agents' work sessions need Windows Hypervisor Platform, which is off"),
            "{vm:?}"
        );
        // Turned on, sessions run in VMs through OpenVMM.
        let on = MachineProfile {
            virtualization: Virtualization { hyper_v: true, hypervisor_platform: true, ..Default::default() },
            ..p
        };
        let list = suggest(&on);
        let vm = get(&list, Offer::Vm);
        assert!(vm.suggested, "{vm:?}");
        assert_eq!(
            vm.reason,
            "agents' work sessions run in Linux VMs through OpenVMM on Windows Hypervisor Platform, one VM each"
        );
        assert!(has_limit(vm, "OpenVMM runs as you"));
        assert!(has_limit(vm, "whole cores"));
        let hosting = get(&list, Offer::Hosting);
        assert!(hosting.suggested && hosting.reason.starts_with("agents' apps run in Linux VMs"), "{hosting:?}");
    }

    #[test]
    fn mac_mini_32gb_is_enough() {
        let p = MachineProfile {
            os: Os::Macos,
            memory_bytes: 32 * GIB,
            unified_memory: true,
            gpus: vec![Gpu { vendor: GpuVendor::Apple, name: "Apple M4 Pro GPU".into(), memory_bytes: 24 * GIB }],
            ..MachineProfile::default()
        };
        let list = suggest(&p);
        assert!(get(&list, Offer::Inference).suggested);
        assert!(get(&list, Offer::Inference).reason.contains("about 32B"));
        // The profile says nothing of the Virtualization framework.
        assert!(!get(&list, Offer::Vm).suggested);
        assert!(get(&list, Offer::Vm).reason.contains("which this Mac doesn't offer"));
    }

    #[test]
    fn small_disks_and_no_disks() {
        let p = MachineProfile { disks: vec![disk("C:\\", 40, false)], ..MachineProfile::default() };
        let ipfs = suggest(&p).into_iter().find(|s| s.offer == Offer::Ipfs).unwrap();
        assert!(!ipfs.suggested);
        assert_eq!(ipfs.reason, "40 GB free on C:\\, under the 100 GB storage needs");
        let none = suggest(&MachineProfile::default()).into_iter().find(|s| s.offer == Offer::Ipfs).unwrap();
        assert_eq!(none.reason, "no disk found");
    }

    #[test]
    fn no_reason_says_not_allowed() {
        let profiles = [
            macbook_air_16gb_on_battery(),
            mac_studio_512gb(),
            linux_laptop_on_battery(),
            linux_server_kvm_no_gpu(),
            aws_8x_h200_no_kvm(),
        ];
        for p in profiles {
            for s in suggest(&p) {
                let text = format!("{} {}", s.reason, s.limits.join(" ")).to_lowercase();
                assert!(!text.contains("not allowed") && !text.contains("forbidden"), "{text}");
                assert!(!text.contains('\u{2014}'), "no em dashes: {text}");
                // No onion service is built, so no advice may offer one.
                assert!(!text.contains("onion"), "{text}");
            }
        }
    }

    #[test]
    fn model_classes_and_sizes() {
        assert_eq!(model_class(0), "3B");
        assert_eq!(model_class(16 * GIB), "14B");
        assert_eq!(model_class(80 * GIB), "120B");
        assert_eq!(model_class(1124 * GIB), "1T");
        assert_eq!(gb(24 * GIB), "24 GB");
        assert_eq!(gb(1536 * GIB), "1.5 TB");
        assert_eq!(gb(28_000 * GIB), "27 TB");
    }
}
