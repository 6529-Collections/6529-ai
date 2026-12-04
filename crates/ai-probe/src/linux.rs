//! Linux: everything comes from /sys, /proc and /dev, so it needs no helper
//! programs. The code uses only `std::fs` and compiles on every OS, which lets
//! the parsers run in tests anywhere.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::Instant;

use ai_types::{Disk, Virtualization};

use crate::cloud::Dmi;

pub(crate) fn virtualization(_deadline: Instant) -> Virtualization {
    // Existing isn't enough: the service user must be able to open it, which
    // needs membership in the kvm group on most distributions.
    let kvm = fs::OpenOptions::new().read(true).write(true).open("/dev/kvm").is_ok();
    Virtualization { kvm, ..Virtualization::default() }
}

pub(crate) fn dmi(_deadline: Instant) -> Option<Dmi> {
    let dir = Path::new("/sys/class/dmi/id");
    let read = |name: &str| fs::read_to_string(dir.join(name)).map(|s| s.trim().to_string()).unwrap_or_default();
    let dmi = Dmi {
        sys_vendor: read("sys_vendor"),
        product_name: read("product_name"),
        product_version: read("product_version"),
        board_asset_tag: read("board_asset_tag"),
        chassis_asset_tag: read("chassis_asset_tag"),
        bios_vendor: read("bios_vendor"),
        bios_version: read("bios_version"),
    };
    (dmi != Dmi::default()).then_some(dmi)
}

pub(crate) fn on_battery(_deadline: Instant) -> Option<bool> {
    let entries = fs::read_dir("/sys/class/power_supply").ok()?;
    let supplies: Vec<PowerSupply> = entries
        .flatten()
        .map(|entry| {
            let dir = entry.path();
            let read =
                |name: &str| fs::read_to_string(dir.join(name)).map(|s| s.trim().to_string()).unwrap_or_default();
            PowerSupply { kind: read("type"), status: read("status"), online: read("online"), scope: read("scope") }
        })
        .collect();
    battery_state(&supplies)
}

/// The files of one `/sys/class/power_supply/<name>` directory that matter.
#[derive(Clone, Debug, Default)]
pub(crate) struct PowerSupply {
    pub kind: String,
    pub status: String,
    pub online: String,
    pub scope: String,
}

/// None without a system battery; otherwise whether the machine runs on it now.
pub(crate) fn battery_state(supplies: &[PowerSupply]) -> Option<bool> {
    // Wireless mice and headsets report batteries too, marked with scope "Device".
    let batteries: Vec<&PowerSupply> =
        supplies.iter().filter(|s| s.kind == "Battery" && !s.scope.eq_ignore_ascii_case("Device")).collect();
    if batteries.is_empty() {
        return None;
    }
    let adapters: Vec<&PowerSupply> =
        supplies.iter().filter(|s| s.kind != "Battery" && !s.scope.eq_ignore_ascii_case("Device")).collect();
    if !adapters.is_empty() {
        return Some(!adapters.iter().any(|s| s.online == "1"));
    }
    // No adapter is listed on some laptops, so fall back to what the battery says.
    Some(batteries.iter().any(|b| b.status == "Discharging"))
}

/// Marks disks that live on a cloud instance's local drives, which are erased
/// when the instance stops.
pub(crate) fn mark_ephemeral(disks: &mut [Disk]) {
    let local = instance_store_disks();
    if local.is_empty() {
        return;
    }
    let Ok(mountinfo) = fs::read_to_string("/proc/self/mountinfo") else { return };
    let mounts = parse_mountinfo(&mountinfo);
    for disk in disks.iter_mut() {
        // A later mount on the same path hides the earlier ones.
        let Some(mount) = mounts.iter().rev().find(|m| m.mount_point == disk.mount) else { continue };
        let Ok(device) = fs::canonicalize(format!("/sys/dev/block/{}", mount.device)) else { continue };
        let Some(name) = device.file_name().and_then(|n| n.to_str()) else { continue };
        let mut bases = Vec::new();
        base_disks(name, 0, &mut bases);
        // A RAID or LVM volume is only as lasting as its least lasting member.
        disk.ephemeral = !bases.is_empty() && bases.iter().any(|b| local.contains(b));
    }
}

/// Whole-disk names (such as "nvme1n1") that are instance storage.
fn instance_store_disks() -> HashSet<String> {
    let mut found = HashSet::new();
    if let Ok(entries) = fs::read_dir("/sys/block") {
        for entry in entries.flatten() {
            let model = fs::read_to_string(entry.path().join("device/model")).unwrap_or_default();
            if is_instance_store_model(&model) {
                found.insert(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    // Google and Azure name their local drives with udev links rather than a model string.
    for dir in ["/dev/disk/by-id", "/dev/disk/azure"] {
        let Ok(entries) = fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            if !is_instance_store_link(&entry.file_name().to_string_lossy()) {
                continue;
            }
            if let Ok(target) = fs::canonicalize(entry.path()) {
                if let Some(name) = target.file_name().and_then(|n| n.to_str()) {
                    let mut bases = Vec::new();
                    base_disks(name, 0, &mut bases);
                    found.extend(bases);
                }
            }
        }
    }
    found
}

/// Follows a block device down to the whole disks under it: a partition to
/// its disk, an md or device-mapper volume to its members.
fn base_disks(name: &str, depth: u8, out: &mut Vec<String>) {
    if depth > 8 {
        return;
    }
    let class = Path::new("/sys/class/block").join(name);
    if class.join("partition").exists() {
        if let Some(parent) = fs::canonicalize(&class).ok().and_then(|p| Some(p.parent()?.file_name()?.to_owned())) {
            base_disks(&parent.to_string_lossy(), depth + 1, out);
        }
        return;
    }
    let members: Vec<String> = fs::read_dir(class.join("slaves"))
        .map(|entries| entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    if members.is_empty() {
        out.push(name.to_string());
    } else {
        for member in members {
            base_disks(&member, depth + 1, out);
        }
    }
}

/// The model string a cloud gives its local drives in
/// `/sys/block/<disk>/device/model`.
pub(crate) fn is_instance_store_model(model: &str) -> bool {
    let model = model.trim();
    model == "Amazon EC2 NVMe Instance Storage"
        || model.starts_with("Microsoft NVMe Direct Disk")
        // Google's local SSDs on the SCSI interface.
        || model == "EphemeralDisk"
}

/// Names of the udev links that point at local drives.
pub(crate) fn is_instance_store_link(name: &str) -> bool {
    name.starts_with("google-local-ssd") || name.starts_with("google-local-nvme-ssd") || name == "resource"
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mount {
    /// "major:minor" of the device, the key into /sys/dev/block.
    pub device: String,
    pub mount_point: String,
}

/// `/proc/self/mountinfo`: field 3 is major:minor, field 5 the mount point.
pub(crate) fn parse_mountinfo(text: &str) -> Vec<Mount> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split(' ');
            let device = fields.nth(2)?;
            let mount_point = fields.nth(1)?;
            device.contains(':').then(|| Mount { device: device.to_string(), mount_point: unescape_octal(mount_point) })
        })
        .collect()
}

/// The kernel writes a space in a path as `\040`, and likewise tab, newline
/// and backslash.
fn unescape_octal(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escape = bytes
            .get(i + 1..i + 4)
            .filter(|_| bytes[i] == b'\\')
            .filter(|digits| digits.iter().all(|b| (b'0'..=b'7').contains(b)))
            .map(|d| u16::from(d[0] - b'0') * 64 + u16::from(d[1] - b'0') * 8 + u16::from(d[2] - b'0'))
            .and_then(|value| u8::try_from(value).ok());
        if let Some(value) = escape {
            out.push(value);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supply(kind: &str, status: &str, online: &str) -> PowerSupply {
        PowerSupply { kind: kind.into(), status: status.into(), online: online.into(), scope: String::new() }
    }

    #[test]
    fn server_without_battery() {
        assert_eq!(battery_state(&[]), None);
        assert_eq!(battery_state(&[supply("Mains", "", "1")]), None);
    }

    #[test]
    fn laptop_plugged_in_and_unplugged() {
        let plugged = [supply("Mains", "", "1"), supply("Battery", "Charging", "")];
        assert_eq!(battery_state(&plugged), Some(false));
        let unplugged = [supply("Mains", "", "0"), supply("Battery", "Discharging", "")];
        assert_eq!(battery_state(&unplugged), Some(true));
        let usb_c = [supply("USB", "", "1"), supply("Battery", "Not charging", "")];
        assert_eq!(battery_state(&usb_c), Some(false));
    }

    #[test]
    fn laptop_without_an_adapter_entry() {
        assert_eq!(battery_state(&[supply("Battery", "Discharging", "")]), Some(true));
        assert_eq!(battery_state(&[supply("Battery", "Full", "")]), Some(false));
    }

    #[test]
    fn a_wireless_mouse_is_not_a_laptop() {
        let mouse = PowerSupply { scope: "Device".into(), ..supply("Battery", "Discharging", "") };
        assert_eq!(battery_state(&[supply("Mains", "", "1"), mouse]), None);
    }

    #[test]
    fn instance_store_models() {
        assert!(is_instance_store_model("Amazon EC2 NVMe Instance Storage        \n"));
        assert!(is_instance_store_model("Microsoft NVMe Direct Disk v2"));
        assert!(is_instance_store_model("EphemeralDisk"));
        assert!(!is_instance_store_model("Amazon Elastic Block Store"));
        assert!(!is_instance_store_model("PersistentDisk"));
        assert!(!is_instance_store_model("Samsung SSD 990 PRO 2TB"));
        assert!(is_instance_store_link("google-local-nvme-ssd-0"));
        assert!(is_instance_store_link("resource"));
        assert!(!is_instance_store_link("google-persistent-disk-0"));
        assert!(!is_instance_store_link("nvme-Amazon_Elastic_Block_Store_vol0abc"));
    }

    #[test]
    fn mountinfo_lines() {
        let text = "\
22 1 259:1 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p1 rw,discard
25 22 0:22 / /proc rw,nosuid shared:12 - proc proc rw
98 22 9:0 / /opt/dlami/nvme rw,relatime shared:50 - ext4 /dev/md0 rw
99 22 259:9 / /mnt/my\\040disk rw,relatime shared:51 - xfs /dev/nvme2n1 rw
";
        let mounts = parse_mountinfo(text);
        assert_eq!(mounts.len(), 4);
        assert_eq!(mounts[0], Mount { device: "259:1".into(), mount_point: "/".into() });
        assert_eq!(mounts[2].device, "9:0");
        assert_eq!(mounts[2].mount_point, "/opt/dlami/nvme");
        assert_eq!(mounts[3].mount_point, "/mnt/my disk");
    }

    #[test]
    fn octal_escapes() {
        assert_eq!(unescape_octal(r"/a\040b\011c\134d"), "/a b\tc\\d");
        assert_eq!(unescape_octal(r"/trailing\04"), r"/trailing\04");
        assert_eq!(unescape_octal(r"/not\999"), r"/not\999");
        assert_eq!(unescape_octal(r"/too\777big"), r"/too\777big");
    }
}
