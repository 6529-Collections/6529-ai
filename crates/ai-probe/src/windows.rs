//! Windows: firmware strings from the registry with `reg`, the battery and
//! Windows Hypervisor Platform from WMI through PowerShell, Hyper-V from its
//! service's program file. Calling the Win32 APIs directly would need unsafe
//! code, which the workspace denies.

use std::path::PathBuf;
use std::time::Instant;

use ai_types::{Disk, Virtualization};

use crate::cloud::Dmi;
use crate::cmd;

fn system_root() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
}

/// Full paths, so a program of the same name earlier on PATH is never run.
fn system_program(relative: &str) -> String {
    system_root().join(relative).to_string_lossy().into_owned()
}

pub(crate) fn virtualization(deadline: Instant) -> Virtualization {
    // A best effort: vmms.exe is the Hyper-V management service and is there
    // only when the Hyper-V role or feature is installed. Asking whether the
    // hypervisor is running would need WMI and a second or more.
    let hyper_v = system_root().join(r"System32\vmms.exe").exists();
    let hypervisor_platform = hypervisor_platform(deadline).unwrap_or(false);
    Virtualization { hyper_v, hypervisor_platform, ..Virtualization::default() }
}

/// Whether the optional feature HypervisorPlatform is turned on, from the
/// servicing stack's record of its packages in the registry, which a user
/// who isn't an administrator can read. Neither WMI's Win32_OptionalFeature
/// nor DISM answers such a user, and WinHvPlatform.dll is no sign of it:
/// Windows Server 2025 has the file with the feature off.
pub(crate) fn hypervisor_platform(deadline: Instant) -> Option<bool> {
    let script =
        "Get-ChildItem 'HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Component Based Servicing\\Packages' | \
                  Where-Object PSChildName -like 'HyperV-HypervisorPlatform-Package~*' | \
                  ForEach-Object { (Get-ItemProperty $_.PSPath).CurrentState }";
    let out = cmd::run(
        &system_program(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
        &["-NoProfile", "-NonInteractive", "-Command", script],
        deadline,
    )?;
    parse_package_states(&out)
}

/// The feature's packages' CurrentState, one a line: 112 is installed, so
/// one of those means the feature is on. Packages none of which is
/// installed mean it is off, and no package at all says nothing.
pub(crate) fn parse_package_states(out: &str) -> Option<bool> {
    let states: Vec<u32> = out.lines().filter_map(|l| l.trim().parse().ok()).collect();
    if states.is_empty() {
        return None;
    }
    Some(states.contains(&112))
}

pub(crate) fn dmi(deadline: Instant) -> Option<Dmi> {
    let out =
        cmd::run(&system_program(r"System32\reg.exe"), &["query", r"HKLM\HARDWARE\DESCRIPTION\System\BIOS"], deadline)?;
    Some(dmi_from_reg_query(&out))
}

pub(crate) fn on_battery(deadline: Instant) -> Option<bool> {
    let script = "Get-CimInstance -ClassName Win32_Battery | ForEach-Object { $_.BatteryStatus }";
    let out = cmd::run(
        &system_program(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
        &["-NoProfile", "-NonInteractive", "-Command", script],
        deadline,
    )?;
    parse_battery_status(&out)
}

/// Only Linux has a way to tell instance storage apart.
pub(crate) fn mark_ephemeral(_disks: &mut [Disk]) {}

/// The firmware strings Windows copies into the registry at boot. They hold
/// the same SMBIOS fields Linux shows in /sys/class/dmi/id, but not the asset tags.
pub(crate) fn dmi_from_reg_query(out: &str) -> Dmi {
    let value = |wanted: &str| {
        out.lines()
            .find_map(|line| {
                let line = line.trim();
                let (name, rest) = line.split_once(char::is_whitespace)?;
                if name != wanted {
                    return None;
                }
                let rest = rest.trim_start();
                let (kind, value) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                kind.starts_with("REG_SZ").then(|| value.trim().to_string())
            })
            .unwrap_or_default()
    };
    Dmi {
        sys_vendor: value("SystemManufacturer"),
        product_name: value("SystemProductName"),
        product_version: value("SystemVersion"),
        bios_vendor: value("BIOSVendor"),
        bios_version: value("BIOSVersion"),
        ..Dmi::default()
    }
}

/// Win32_Battery's BatteryStatus, one line per battery. None when there is
/// no battery.
pub(crate) fn parse_battery_status(out: &str) -> Option<bool> {
    let codes: Vec<u16> = out.lines().filter_map(|l| l.trim().parse().ok()).collect();
    if codes.is_empty() {
        return None;
    }
    // 1 is "discharging"; 4 and 5, "low" and "critical", are only reported
    // while discharging. 2 means on AC power, and 3 and 6 to 11 are charge states.
    Some(codes.iter().any(|c| matches!(c, 1 | 4 | 5)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hypervisor_platforms_state_comes_from_its_packages() {
        // Windows Server 2025 with the feature on, then off.
        assert_eq!(parse_package_states("64\r\n112\r\n64\r\n112\r\n"), Some(true));
        assert_eq!(parse_package_states("64\r\n64\r\n64\r\n64\r\n"), Some(false));
        assert_eq!(parse_package_states(""), None);
        assert_eq!(parse_package_states("Get-ChildItem : Access is denied"), None);
    }

    const EC2: &str = "\r
HKEY_LOCAL_MACHINE\\HARDWARE\\DESCRIPTION\\System\\BIOS\r
    BiosMajorRelease    REG_DWORD    0x1\r
    BaseBoardManufacturer    REG_SZ    Amazon EC2\r
    BaseBoardProduct    REG_SZ    \r
    BIOSReleaseDate    REG_SZ    10/16/2017\r
    BIOSVendor    REG_SZ    Amazon EC2\r
    BIOSVersion    REG_SZ    1.0\r
    SystemFamily    REG_SZ    \r
    SystemManufacturer    REG_SZ    Amazon EC2\r
    SystemProductName    REG_SZ    r8i.12xlarge\r
    SystemVersion    REG_SZ    \r
";

    #[test]
    fn reg_query_on_ec2() {
        let dmi = dmi_from_reg_query(EC2);
        assert_eq!(dmi.sys_vendor, "Amazon EC2");
        assert_eq!(dmi.product_name, "r8i.12xlarge");
        assert_eq!(dmi.bios_vendor, "Amazon EC2");
        assert_eq!(dmi.bios_version, "1.0");
        assert_eq!(dmi.product_version, "");
        assert_eq!(crate::cloud::classify(&dmi), Some(ai_types::CloudProvider::Aws));
    }

    #[test]
    fn reg_query_on_a_desktop() {
        let out = "    SystemManufacturer    REG_SZ    ASUS System Product Name, Inc.\n    SystemProductName    REG_SZ    ROG STRIX X670E-E GAMING WIFI\n";
        let dmi = dmi_from_reg_query(out);
        assert_eq!(dmi.sys_vendor, "ASUS System Product Name, Inc.");
        assert_eq!(dmi.product_name, "ROG STRIX X670E-E GAMING WIFI");
        assert_eq!(crate::cloud::classify(&dmi), None);
        assert_eq!(dmi_from_reg_query(""), Dmi::default());
    }

    #[test]
    fn battery_codes() {
        assert_eq!(parse_battery_status(""), None);
        assert_eq!(parse_battery_status("\r\n"), None);
        assert_eq!(parse_battery_status("2\r\n"), Some(false));
        assert_eq!(parse_battery_status("1\r\n"), Some(true));
        assert_eq!(parse_battery_status("6\r\n"), Some(false));
        assert_eq!(parse_battery_status("4\r\n"), Some(true));
        assert_eq!(parse_battery_status("2\r\n1\r\n"), Some(true));
    }
}
