//! macOS: hypervisor support and GPU memory limit through `sysctl`, the
//! battery through `pmset`. Both programs ship with every macOS.

use std::time::Instant;

use ai_types::{Disk, Virtualization};

use crate::cloud::Dmi;
use crate::cmd;

pub(crate) fn virtualization(deadline: Instant) -> Virtualization {
    let out = cmd::run("/usr/sbin/sysctl", &["kern.hv_support"], deadline).unwrap_or_default();
    // The Virtualization framework runs on Hypervisor.framework, which needs this.
    let apple_virtualization = sysctl_value(&out, "kern.hv_support") == Some("1");
    Virtualization { apple_virtualization, ..Virtualization::default() }
}

/// What `iogpu.wired_limit_mb` is set to; 0 or missing means macOS's default.
pub(crate) fn gpu_wired_limit_mb(deadline: Instant) -> Option<u64> {
    let out = cmd::run("/usr/sbin/sysctl", &["iogpu.wired_limit_mb"], deadline)?;
    sysctl_value(&out, "iogpu.wired_limit_mb")?.parse().ok()
}

pub(crate) fn on_battery(deadline: Instant) -> Option<bool> {
    parse_pmset_batt(&cmd::run("/usr/bin/pmset", &["-g", "batt"], deadline)?)
}

/// EC2 Mac instances are real Mac minis and show no cloud in firmware.
pub(crate) fn dmi(_deadline: Instant) -> Option<Dmi> {
    None
}

/// Only Linux has a way to tell instance storage apart.
pub(crate) fn mark_ephemeral(_disks: &mut [Disk]) {}

/// The value of `name` in sysctl's `name: value` output.
pub(crate) fn sysctl_value<'a>(out: &'a str, name: &str) -> Option<&'a str> {
    out.lines().find_map(|line| {
        let (key, value) = line.split_once(':').or_else(|| line.split_once('='))?;
        (key.trim() == name).then(|| value.trim())
    })
}

/// None for a Mac without an internal battery; otherwise whether it draws
/// from that battery now.
pub(crate) fn parse_pmset_batt(out: &str) -> Option<bool> {
    // A desktop Mac on a UPS lists the UPS, never an internal battery.
    if !out.contains("InternalBattery") {
        return None;
    }
    Some(out.contains("'Battery Power'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sysctl_lines() {
        assert_eq!(sysctl_value("kern.hv_support: 1\n", "kern.hv_support"), Some("1"));
        assert_eq!(sysctl_value("kern.hv_support: 0\n", "kern.hv_support"), Some("0"));
        assert_eq!(sysctl_value("iogpu.wired_limit_mb: 0\n", "iogpu.wired_limit_mb"), Some("0"));
        assert_eq!(sysctl_value("kern.hv_support = 1\n", "kern.hv_support"), Some("1"));
        assert_eq!(sysctl_value("hw.memsize: 549755813888\n", "kern.hv_support"), None);
        assert_eq!(sysctl_value("", "kern.hv_support"), None);
        let both = "machdep.cpu.brand_string: Apple M3 Ultra\nkern.hv_support: 1\n";
        assert_eq!(sysctl_value(both, "machdep.cpu.brand_string"), Some("Apple M3 Ultra"));
    }

    #[test]
    fn pmset_laptop_on_battery() {
        let out = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=4653155)\t85%; discharging; 5:12 remaining present: true\n";
        assert_eq!(parse_pmset_batt(out), Some(true));
    }

    #[test]
    fn pmset_laptop_on_mains() {
        let out = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=4653155)\t100%; charged; 0:00 remaining present: true\n";
        assert_eq!(parse_pmset_batt(out), Some(false));
    }

    #[test]
    fn pmset_desktop() {
        assert_eq!(parse_pmset_batt("Now drawing from 'AC Power'\n"), None);
        let ups = "Now drawing from 'UPS Power'\n -CP1500PFCLCD (id=1234)\t100%; charging present: true\n";
        assert_eq!(parse_pmset_batt(ups), None);
    }
}
