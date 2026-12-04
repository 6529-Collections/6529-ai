//! Mounted disks with their size and free space, from sysinfo, without the
//! pseudo file systems and system volumes that hold no one's data.

use ai_types::Disk;
use sysinfo::{DiskRefreshKind, Disks};

pub(crate) fn disks(mark_ephemeral: fn(&mut [Disk])) -> Vec<Disk> {
    let list = Disks::new_with_refreshed_list_specifics(DiskRefreshKind::nothing().with_storage());
    let mut disks: Vec<Disk> = list
        .list()
        .iter()
        .filter_map(|d| {
            let mount = d.mount_point().to_string_lossy().into_owned();
            keep(&mount, &d.file_system().to_string_lossy(), d.total_space()).then(|| Disk {
                mount,
                total_bytes: d.total_space(),
                free_bytes: d.available_space(),
                ephemeral: false,
            })
        })
        .collect();
    mark_ephemeral(&mut disks);
    disks
}

/// File systems that live in memory, are read-only images, or are layers
/// over another disk already listed.
const SKIPPED_FILE_SYSTEMS: [&str; 11] = [
    "overlay",
    "tmpfs",
    "devtmpfs",
    "ramfs",
    "squashfs",
    "efivarfs",
    "autofs",
    "nsfs",
    "fuse.snapfuse",
    "fuse.lxcfs",
    "devfs",
];

pub(crate) fn keep(mount: &str, file_system: &str, total_bytes: u64) -> bool {
    if total_bytes == 0 || SKIPPED_FILE_SYSTEMS.contains(&file_system) {
        return false;
    }
    // Boot partitions are small and not for data; snaps are read-only images;
    // containers bind single files such as /etc/hosts from the host's disk.
    if mount == "/boot" || mount.starts_with("/boot/") || mount.starts_with("/snap/") || mount.starts_with("/etc/") {
        return false;
    }
    // macOS splits one APFS container into many volumes that all report the
    // container's free space. People's files live on the Data volume.
    if mount.starts_with("/System/Volumes/") && mount != "/System/Volumes/Data" {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_data_disks() {
        assert!(keep("/", "ext4", 1));
        assert!(keep("/opt/dlami/nvme", "xfs", 1));
        assert!(keep("C:\\", "NTFS", 1));
        assert!(keep("/System/Volumes/Data", "apfs", 1));
        assert!(keep("/Volumes/Archive", "apfs", 1));
    }

    #[test]
    fn skips_the_rest() {
        assert!(!keep("/", "overlay", 1));
        assert!(!keep("/dev/shm", "tmpfs", 1));
        assert!(!keep("/snap/core22/1380", "squashfs", 1));
        assert!(!keep("/boot/efi", "vfat", 1));
        assert!(!keep("/etc/hosts", "ext4", 1));
        assert!(!keep("/System/Volumes/VM", "apfs", 1));
        assert!(!keep("/System/Volumes/Preboot", "apfs", 1));
        assert!(!keep("/mnt/empty", "ext4", 0));
    }
}
