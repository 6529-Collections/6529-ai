//! Whether the processor has the instructions 6529 AI's engines are built
//! for. deploy/release/build.sh builds llama.cpp, whisper.cpp and
//! stable-diffusion.cpp for ARMv8.2 with dot products and half floats on
//! 64-bit ARM, and for x86-64 with AVX2, FMA, F16C and BMI2. On a processor
//! without them an engine stops with SIGILL at its first such instruction,
//! as it loads a model. deploy/release/linux/cpu-check.sh checks the same
//! names at install.

use std::collections::BTreeSet;

use ai_types::MachineProfile;

/// What the engines need on 64-bit ARM, by the names in /proc/cpuinfo's
/// Features line: dot products, and half floats in scalar and vector form.
pub(crate) const ARM: [&str; 3] = ["asimddp", "fphp", "asimdhp"];
/// What they need on x86-64, by the names in /proc/cpuinfo's flags line,
/// which `is_x86_feature_detected!` takes too.
pub(crate) const X86_64: [&str; 4] = ["avx2", "fma", "f16c", "bmi2"];

/// The features that every processor in /proc/cpuinfo lists on its
/// Features line (ARM) or flags line (x86), or None when the text has no
/// such line. An engine's threads run on any core, so a feature counts only
/// when every core has it. On x86-64 the processor answers for itself.
#[cfg_attr(not(all(target_arch = "aarch64", target_os = "linux")), allow(dead_code))]
pub(crate) fn cpuinfo_features(text: &str) -> Option<BTreeSet<String>> {
    let mut common: Option<BTreeSet<String>> = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        if !matches!(key.trim(), "Features" | "flags") {
            continue;
        }
        let these: BTreeSet<String> = value.split_whitespace().map(str::to_string).collect();
        common = Some(match common {
            None => these,
            Some(before) => before.intersection(&these).cloned().collect(),
        });
    }
    common
}

/// The features `arch` needs that `has` says are missing, in the order of
/// [`ARM`] or [`X86_64`]. Other architectures have no engines to check.
pub(crate) fn missing(arch: &str, has: impl Fn(&str) -> bool) -> Vec<String> {
    let need: &[&str] = match arch {
        "aarch64" => &ARM,
        "x86_64" => &X86_64,
        _ => &[],
    };
    need.iter().filter(|f| !has(f)).map(|f| f.to_string()).collect()
}

/// The features this processor lacks. The macro asks the processor itself
/// and checks that the system saves the AVX registers.
#[cfg(target_arch = "x86_64")]
pub(crate) fn missing_here() -> Vec<String> {
    missing("x86_64", |f| match f {
        "avx2" => std::arch::is_x86_feature_detected!("avx2"),
        "fma" => std::arch::is_x86_feature_detected!("fma"),
        "f16c" => std::arch::is_x86_feature_detected!("f16c"),
        "bmi2" => std::arch::is_x86_feature_detected!("bmi2"),
        _ => true,
    })
}

/// The features this processor lacks, from /proc/cpuinfo as the install
/// reads it, or else from the kernel's hardware capabilities through the
/// standard library. Its names are coarser: "dotprod" stands for asimddp,
/// and "fp16" for fphp and asimdhp.
#[cfg(all(target_arch = "aarch64", target_os = "linux"))]
pub(crate) fn missing_here() -> Vec<String> {
    match std::fs::read_to_string("/proc/cpuinfo").ok().as_deref().and_then(cpuinfo_features) {
        Some(features) => missing("aarch64", |f| features.contains(f)),
        None => {
            let dotprod = std::arch::is_aarch64_feature_detected!("dotprod");
            let fp16 = std::arch::is_aarch64_feature_detected!("fp16");
            missing("aarch64", |f| if f == "asimddp" { dotprod } else { fp16 })
        }
    }
}

/// Every Apple silicon Mac has them, from the M1 on, and the release builds
/// the Mac's engines with the same flags. Other systems on ARM get no
/// engines from the release, so there is nothing to check.
#[cfg(not(any(target_arch = "x86_64", all(target_arch = "aarch64", target_os = "linux"))))]
pub(crate) fn missing_here() -> Vec<String> {
    Vec::new()
}

/// Why 6529 AI's engines can't run on this machine's processor, in words
/// for a person, or None when they can, or when the probe couldn't tell.
/// The service gives it as the reason it starts no engine, and the API as
/// the reason a model can't be served here.
pub fn engines_cant_run(profile: &MachineProfile) -> Option<String> {
    let lacks = &profile.cpu.missing_features;
    if lacks.is_empty() {
        return None;
    }
    let need = match profile.arch.as_str() {
        "aarch64" => ", which need an ARM processor with dot-product instructions (ARMv8.2), such as a Raspberry Pi 5",
        "x86_64" => ", which need an x86-64 processor with AVX2, such as an Intel Core from 2013 on or an AMD Ryzen",
        _ => "",
    };
    Some(format!("this processor can't run 6529 AI's engines{need}; it lacks {}", and_list(lacks)))
}

/// "a", "a and b", "a, b and c".
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_types::Cpu;

    /// A Raspberry Pi 4 Model B on Raspberry Pi OS's 64-bit kernel: four
    /// Cortex-A72 cores (part 0xd08), ARMv8.0. The serial number is zeroed.
    const PI_4: &str = "\
processor\t: 0
BogoMIPS\t: 108.00
Features\t: fp asimd evtstrm crc32 cpuid
CPU implementer\t: 0x41
CPU architecture: 8
CPU variant\t: 0x0
CPU part\t: 0xd08
CPU revision\t: 3

processor\t: 1
BogoMIPS\t: 108.00
Features\t: fp asimd evtstrm crc32 cpuid
CPU implementer\t: 0x41
CPU architecture: 8
CPU variant\t: 0x0
CPU part\t: 0xd08
CPU revision\t: 3

Hardware\t: BCM2835
Revision\t: c03111
Serial\t\t: 1000000000000000
Model\t\t: Raspberry Pi 4 Model B Rev 1.1
";

    /// An AWS Graviton2 (m6g), Neoverse N1 cores (part 0xd0c), ARMv8.2.
    const GRAVITON_2: &str = "\
processor\t: 0
BogoMIPS\t: 243.75
Features\t: fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics fphp asimdhp cpuid asimdrdm lrcpc dcpop asimddp ssbs
CPU implementer\t: 0x41
CPU architecture: 8
CPU variant\t: 0x3
CPU part\t: 0xd0c
CPU revision\t: 1

processor\t: 1
BogoMIPS\t: 243.75
Features\t: fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics fphp asimdhp cpuid asimdrdm lrcpc dcpop asimddp ssbs
CPU implementer\t: 0x41
CPU architecture: 8
CPU variant\t: 0x3
CPU part\t: 0xd0c
CPU revision\t: 1
";

    /// An AWS Graviton3 (c7g), Neoverse V1 cores (part 0xd40).
    const GRAVITON_3: &str = "\
processor\t: 0
BogoMIPS\t: 2100.00
Features\t: fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics fphp asimdhp cpuid asimdrdm jscvt fcma lrcpc dcpop sha3 sm3 sm4 asimddp sha512 sve asimdfhm dit uscat ilrcpc flagm ssbs paca pacg dcpodp svei8mm svebf16 i8mm bf16 dgh rng
CPU implementer\t: 0x41
CPU architecture: 8
CPU variant\t: 0x1
CPU part\t: 0xd40
CPU revision\t: 1
";

    /// An Intel Celeron N4020 (Gemini Lake), which has no AVX at all. Only
    /// the lines that matter.
    const CELERON_N4020: &str = "\
processor\t: 0
vendor_id\t: GenuineIntel
model name\t: Intel(R) Celeron(R) N4020 CPU @ 1.10GHz
flags\t\t: fpu vme de pse tsc msr pae mce cx8 apic sep mtrr pge mca cmov pat pse36 clflush dts acpi mmx fxsr sse sse2 ss ht tm pbe syscall nx pdpe1gb rdtscp lm constant_tsc art arch_perfmon pebs bts rep_good nopl xtopology tsc_reliable nonstop_tsc cpuid aperfmperf tsc_known_freq pni pclmulqdq dtes64 monitor ds_cpl vmx est tm2 ssse3 sdbg cx16 xtpr pdcm sse4_1 sse4_2 x2apic movbe popcnt tsc_deadline_timer aes xsave rdrand lahf_lm 3dnowprefetch cpuid_fault cat_l2 pti cdp_l2 ssbd ibrs ibpb stibp ibrs_enhanced tpr_shadow vnmi flexpriority ept vpid ept_ad fsgsbase tsc_adjust smep erms mpx rdt_a rdseed smap clflushopt intel_pt sha_ni xsaveopt xsavec xgetbv1 xsaves dtherm ida arat pln pts umip rdpid md_clear arch_capabilities
vmx flags\t: vnmi preemption_timer posted_intr invvpid ept_x_only ept_ad ept_1gb flexpriority apicv tsc_offset vtpr mtf vapic ept vpid unrestricted_guest vapic_reg vid ple shadow_vmcs ept_mode_based_exec tsc_scaling
bugs\t\t: spectre_v1 spectre_v2 spec_store_bypass swapgs srbds
";

    /// An AMD EPYC 7R13 (Zen 3, an AWS m6a), with the flags that matter.
    const EPYC_7R13: &str = "\
processor\t: 0
vendor_id\t: AuthenticAMD
model name\t: AMD EPYC 7R13 Processor
flags\t\t: fpu vme de pse tsc msr pae mce cx8 apic sep mtrr pge mca cmov pat pse36 clflush mmx fxsr sse sse2 ht syscall nx mmxext fxsr_opt pdpe1gb rdtscp lm constant_tsc rep_good nopl nonstop_tsc cpuid extd_apicid aperfmperf tsc_known_freq pni pclmulqdq ssse3 fma cx16 pcid sse4_1 sse4_2 x2apic movbe popcnt aes xsave avx f16c rdrand hypervisor lahf_lm cmp_legacy cr8_legacy abm sse4a misalignsse 3dnowprefetch topoext invpcid_single ssbd ibrs ibpb stibp vmmcall fsgsbase bmi1 avx2 smep bmi2 invpcid rdseed adx smap clflushopt clwb sha_ni xsaveopt xsavec xgetbv1 clzero xsaveerptr rdpru wbnoinvd arat npt nrip_save vaes vpclmulqdq rdpid
";

    fn lacks(arch: &str, cpuinfo: &str) -> Vec<String> {
        let features = cpuinfo_features(cpuinfo).expect("a Features or flags line");
        missing(arch, |f| features.contains(f))
    }

    #[test]
    fn a_raspberry_pi_4_lacks_dot_products_and_half_floats() {
        assert_eq!(lacks("aarch64", PI_4), ["asimddp", "fphp", "asimdhp"]);
    }

    #[test]
    fn gravitons_have_what_the_engines_need() {
        assert!(lacks("aarch64", GRAVITON_2).is_empty());
        assert!(lacks("aarch64", GRAVITON_3).is_empty());
    }

    #[test]
    fn x86_64_needs_avx2_fma_f16c_and_bmi2() {
        assert_eq!(lacks("x86_64", CELERON_N4020), ["avx2", "fma", "f16c", "bmi2"]);
        assert!(lacks("x86_64", EPYC_7R13).is_empty());
        // "vmx flags" is another line, and names no instruction set.
        assert!(!cpuinfo_features(CELERON_N4020).unwrap().contains("preemption_timer"));
    }

    #[test]
    fn a_feature_counts_only_when_every_core_lists_it() {
        let mixed = format!("{GRAVITON_2}\nprocessor\t: 2\nFeatures\t: fp asimd evtstrm crc32 cpuid\n");
        assert_eq!(lacks("aarch64", &mixed), ["asimddp", "fphp", "asimdhp"]);
    }

    #[test]
    fn text_without_a_features_line_tells_nothing() {
        assert_eq!(cpuinfo_features(""), None);
        assert_eq!(cpuinfo_features("processor\t: 0\nBogoMIPS\t: 108.00\n"), None);
        assert!(missing("riscv64", |_| false).is_empty(), "no engines to check");
    }

    fn profile(arch: &str, missing_features: &[&str]) -> MachineProfile {
        MachineProfile {
            arch: arch.into(),
            cpu: Cpu { missing_features: missing_features.iter().map(|s| s.to_string()).collect(), ..Cpu::default() },
            ..MachineProfile::default()
        }
    }

    #[test]
    fn the_reason_names_what_the_engines_need_and_what_is_missing() {
        assert_eq!(
            engines_cant_run(&profile("aarch64", &ARM)).as_deref(),
            Some(
                "this processor can't run 6529 AI's engines, which need an ARM processor with dot-product \
                 instructions (ARMv8.2), such as a Raspberry Pi 5; it lacks asimddp, fphp and asimdhp"
            )
        );
        assert_eq!(
            engines_cant_run(&profile("x86_64", &["avx2"])).as_deref(),
            Some(
                "this processor can't run 6529 AI's engines, which need an x86-64 processor with AVX2, such as \
                 an Intel Core from 2013 on or an AMD Ryzen; it lacks avx2"
            )
        );
        assert_eq!(engines_cant_run(&profile("aarch64", &[])), None);
    }

    /// The install's check reads the same text and warns on the same
    /// processors. It needs a POSIX shell and awk, so it runs on Linux and
    /// macOS.
    #[cfg(unix)]
    #[test]
    fn the_install_script_warns_on_the_same_processors_unix_only() {
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/release/linux/cpu-check.sh");
        let dir = std::env::temp_dir().join(format!("ai-probe-cpu-check-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let run = |arch: &str, name: &str, text: &str| {
            let file = dir.join(name);
            std::fs::write(&file, text).unwrap();
            let out = std::process::Command::new("sh").arg(&script).arg(arch).arg(&file).output().unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        let pi = run("aarch64", "pi4", PI_4);
        assert!(pi.contains("this processor can't run models"), "{pi}");
        assert!(pi.contains("this one lacks asimddp, fphp and asimdhp"), "{pi}");
        assert_eq!(run("aarch64", "graviton2", GRAVITON_2), "");
        let celeron = run("x86_64", "celeron", CELERON_N4020);
        assert!(celeron.contains("this one lacks avx2, fma, f16c and bmi2"), "{celeron}");
        assert_eq!(run("x86_64", "epyc", EPYC_7R13), "");
        assert_eq!(run("aarch64", "empty", ""), "", "no Features line tells nothing");
        assert_eq!(run("riscv64", "other", PI_4), "", "no engines to check");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
