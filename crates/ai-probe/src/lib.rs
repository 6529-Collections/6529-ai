//! Detects the machine and suggests which of the five offers it can make.
//! The person running the machine decides; this only suggests. The one
//! exception is a processor that lacks the instructions the engines are
//! built for, where [`engines_cant_run`] says why no engine can start.
//!
//! Each OS module reads that OS's sources (`/sys` on Linux, `sysctl` and
//! `pmset` on macOS, the registry and WMI on Windows). They all compile on
//! every OS, so their parsers are tested everywhere; `sys` picks the one
//! that runs.

mod address;
mod cloud;
mod cmd;
// Elsewhere there is nothing to check, so only the words are used.
#[cfg_attr(not(any(target_arch = "x86_64", all(target_arch = "aarch64", target_os = "linux"))), allow(dead_code))]
mod cpu;
mod disk;
mod gpu;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod linux;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod macos;
mod procs;
mod suggest;
#[cfg_attr(not(windows), allow(dead_code))]
mod windows;

#[cfg(target_os = "linux")]
use linux as sys;
#[cfg(target_os = "macos")]
use macos as sys;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
use other as sys;
#[cfg(windows)]
use windows as sys;

use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};

use ai_types::{Cloud, Cpu, Disk, Gpu, GpuVendor, MachineProfile, OfferSuggestion, Os, Virtualization};
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, System};

pub use address::check_public_address;
pub use cpu::engines_cant_run;
pub use procs::{nvidia_gpu_bytes, process_trees, ProcessTree};

/// `probe()` returns by then even when a helper program or the metadata
/// service hangs.
const BUDGET: Duration = Duration::from_millis(2800);

/// One finished piece of the profile, sent back from its own thread.
enum Part {
    CpuMemory(Cpu, u64),
    Nvidia(Vec<Gpu>),
    Amd(Vec<Gpu>),
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    GpuWiredLimitMb(Option<u64>),
    Disks(Vec<Disk>),
    Virtualization(Virtualization),
    Cloud(Option<Cloud>),
    Battery(Option<bool>),
}

/// Reads the machine: CPU and the instructions it lacks, memory, GPUs,
/// disks, virtualization, operating system, battery and cloud. It never fails: what it can't read stays at
/// its default. It takes at most about three seconds, because each reading
/// runs on its own thread and whatever hasn't answered by then is left out.
/// It does not check for a public address; see [`check_public_address`].
pub fn probe() -> MachineProfile {
    let deadline = Instant::now() + BUDGET;
    let (tx, rx) = mpsc::channel();
    spawn(&tx, "cpu", || {
        let (cpu, memory) = cpu_and_memory();
        Part::CpuMemory(cpu, memory)
    });
    spawn(&tx, "disks", || Part::Disks(disk::disks(sys::mark_ephemeral)));
    if !cfg!(target_os = "macos") {
        spawn(&tx, "nvidia", move || Part::Nvidia(gpu::nvidia(deadline)));
        spawn(&tx, "amd", move || Part::Amd(gpu::amd(deadline)));
    }
    #[cfg(target_os = "macos")]
    spawn(&tx, "metal", move || Part::GpuWiredLimitMb(sys::gpu_wired_limit_mb(deadline)));
    spawn(&tx, "virtualization", move || Part::Virtualization(sys::virtualization(deadline)));
    spawn(&tx, "battery", move || Part::Battery(sys::on_battery(deadline)));
    spawn(&tx, "cloud", move || Part::Cloud(sys::dmi(deadline).and_then(|dmi| cloud::detect(&dmi, deadline))));
    drop(tx);

    let mut profile =
        MachineProfile { os: current_os(), arch: std::env::consts::ARCH.to_string(), ..MachineProfile::default() };
    let (mut nvidia, mut amd, mut wired_limit_mb) = (Vec::new(), Vec::new(), None);
    // Ends when every thread has answered or the budget is spent.
    while let Ok(part) = rx.recv_timeout(cmd::remaining(deadline)) {
        match part {
            Part::CpuMemory(cpu, memory) => {
                profile.cpu = cpu;
                profile.memory_bytes = memory;
            }
            Part::Nvidia(gpus) => nvidia = gpus,
            Part::Amd(gpus) => amd = gpus,
            Part::GpuWiredLimitMb(limit) => wired_limit_mb = limit,
            Part::Disks(disks) => profile.disks = disks,
            Part::Virtualization(v) => profile.virtualization = v,
            Part::Cloud(cloud) => profile.cloud = cloud,
            Part::Battery(on_battery) => profile.on_battery = on_battery,
        }
    }
    profile.gpus = nvidia.into_iter().chain(amd).collect();
    add_shared_memory_gpus(&mut profile, wired_limit_mb);
    profile
}

/// One suggestion for each of the five offers, in `Offer::ALL` order. Every
/// offer stays open on every machine; `suggested` is advice, and the limits
/// say what protects the machine and what the offer exposes.
pub fn suggest(profile: &MachineProfile) -> Vec<OfferSuggestion> {
    suggest::suggest(profile)
}

/// Whether Windows Hypervisor Platform is turned on: `None` off Windows, or
/// when Windows doesn't answer by `deadline`.
pub fn hypervisor_platform(deadline: Instant) -> Option<bool> {
    #[cfg(windows)]
    return windows::hypervisor_platform(deadline);
    #[cfg(not(windows))]
    {
        let _ = deadline;
        None
    }
}

fn spawn(tx: &Sender<Part>, name: &str, job: impl FnOnce() -> Part + Send + 'static) {
    let tx = tx.clone();
    // A thread that can't start, or that panics, only leaves its part at the default.
    let _ = thread::Builder::new().name(format!("ai-probe-{name}")).spawn(move || {
        let _ = tx.send(job());
    });
}

fn current_os() -> Os {
    if cfg!(target_os = "linux") {
        Os::Linux
    } else if cfg!(target_os = "macos") {
        Os::Macos
    } else if cfg!(windows) {
        Os::Windows
    } else {
        Os::Other
    }
}

fn cpu_and_memory() -> (Cpu, u64) {
    let mut system = System::new();
    system.refresh_cpu_list(CpuRefreshKind::nothing());
    system.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
    let cpus = system.cpus();
    let cpu = Cpu {
        model: cpus.first().map(|c| c.brand().trim().to_string()).unwrap_or_default(),
        physical_cores: System::physical_core_count().and_then(|n| u32::try_from(n).ok()).unwrap_or(0),
        logical_cores: u32::try_from(cpus.len()).unwrap_or(u32::MAX),
        missing_features: cpu::missing_here(),
    };
    (cpu, system.total_memory())
}

/// GPUs that use the CPU's memory: every Apple Silicon Mac, and NVIDIA parts
/// such as GB10, for which nvidia-smi reports no memory size.
fn add_shared_memory_gpus(profile: &mut MachineProfile, wired_limit_mb: Option<u64>) {
    if profile.memory_bytes == 0 {
        return;
    }
    // Every arm64 Mac is Apple Silicon.
    if profile.os == Os::Macos && profile.arch == "aarch64" {
        profile.unified_memory = true;
        profile.gpus.push(gpu::apple_gpu(&profile.cpu.model, profile.memory_bytes, wired_limit_mb));
    }
    for g in profile.gpus.iter_mut().filter(|g| g.vendor == GpuVendor::Nvidia && g.memory_bytes == 0) {
        // Three quarters, the share Metal gives a Mac's GPU above 32 GiB:
        // an estimate, as nvidia-smi gives no figure.
        g.memory_bytes = profile.memory_bytes / 4 * 3;
        profile.unified_memory = true;
    }
}

/// Operating systems other than Linux, macOS and Windows: only what sysinfo reads.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod other {
    use std::time::Instant;

    use ai_types::{Disk, Virtualization};

    use crate::cloud::Dmi;

    pub(crate) fn virtualization(_deadline: Instant) -> Virtualization {
        Virtualization::default()
    }

    pub(crate) fn dmi(_deadline: Instant) -> Option<Dmi> {
        None
    }

    pub(crate) fn on_battery(_deadline: Instant) -> Option<bool> {
        None
    }

    pub(crate) fn mark_ephemeral(_disks: &mut [Disk]) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    #[test]
    fn apple_silicon_gets_one_shared_memory_gpu() {
        let mut p = MachineProfile {
            os: Os::Macos,
            arch: "aarch64".into(),
            cpu: Cpu { model: "Apple M4 Max".into(), ..Cpu::default() },
            memory_bytes: 128 * GIB,
            ..MachineProfile::default()
        };
        add_shared_memory_gpus(&mut p, None);
        assert!(p.unified_memory);
        assert_eq!(p.gpus.len(), 1);
        assert_eq!(p.gpus[0].vendor, GpuVendor::Apple);
        assert_eq!(p.gpus[0].memory_bytes, 96 * GIB);
    }

    #[test]
    fn intel_mac_and_unknown_memory_get_none() {
        let mut intel =
            MachineProfile { os: Os::Macos, arch: "x86_64".into(), memory_bytes: GIB, ..Default::default() };
        add_shared_memory_gpus(&mut intel, None);
        assert!(intel.gpus.is_empty() && !intel.unified_memory);
        let mut unread = MachineProfile { os: Os::Macos, arch: "aarch64".into(), ..Default::default() };
        add_shared_memory_gpus(&mut unread, None);
        assert!(unread.gpus.is_empty());
    }

    #[test]
    fn nvidia_gpu_without_its_own_memory_shares_the_cpus() {
        let mut p = MachineProfile {
            os: Os::Linux,
            arch: "aarch64".into(),
            memory_bytes: 128 * GIB,
            gpus: gpu::parse_nvidia_smi("NVIDIA GB10, [N/A]\n"),
            ..MachineProfile::default()
        };
        add_shared_memory_gpus(&mut p, None);
        assert!(p.unified_memory);
        assert_eq!(p.gpus[0].memory_bytes, 96 * GIB);
    }

    /// Reads this machine for real. Not run by default: it depends on the
    /// hardware, and on AWS it calls the metadata service.
    #[test]
    #[ignore = "reads the real machine; run with --ignored --nocapture"]
    fn probe_this_machine() {
        let started = Instant::now();
        let profile = probe();
        let took = started.elapsed();
        println!("probe took {} ms", took.as_millis());
        println!("{}", serde_json::to_string_pretty(&profile).unwrap());
        println!("check_public_address: {:?}", check_public_address());
        for s in suggest(&profile) {
            println!("{}", serde_json::to_string(&s).unwrap());
        }
        assert!(took < Duration::from_millis(3500));
    }
}
