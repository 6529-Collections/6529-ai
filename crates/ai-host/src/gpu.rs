//! GPUs for sessions: a whole NVIDIA GPU in a gVisor sandbox, through
//! gVisor's nvproxy.
//!
//! nvproxy passes a sandbox's ioctls on the NVIDIA device files to the host
//! driver, after checking each against the list of commands it knows for
//! that driver version. gVisor turns it on for a sandbox whose OCI bundle
//! lists `/dev/nvidiactl` among its devices, and only then, so a session
//! without a GPU grant gets no NVIDIA device file and no nvproxy.
//!
//! - [`probe`] reads this computer's driver, its GPUs and the driver's
//!   user-space files, and refuses a driver the pinned runsc doesn't list
//!   in `runsc nvproxy list-supported-drivers`.
//! - [`oci_devices`] and [`oci_mounts`] are what a session with a grant
//!   gets in its bundle: `/dev/nvidiactl`, `/dev/nvidia-uvm` and its one
//!   GPU's `/dev/nvidia<minor>`, and the driver's libraries and
//!   `nvidia-smi` under [`DRIVER_DIR`], read-only.
//!
//! Every grant is a whole device. gVisor 20261109.0's nvproxy refuses MIG
//! devices, so a GPU in MIG mode is never granted.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::HostError;
use crate::runner::{HostCommand, Runner};

/// The NVIDIA driver's character device major, for `/dev/nvidiactl` and
/// `/dev/nvidia<minor>`.
pub const NVIDIA_MAJOR: u32 = 195;
/// `/dev/nvidiactl`'s minor.
pub const CTL_MINOR: u32 = 255;
/// Where a session with a GPU finds the driver's files, read-only. NVIDIA's
/// CUDA images look for the driver's libraries here too.
pub const DRIVER_DIR: &str = "/usr/local/nvidia";
pub const DRIVER_LIBS: &str = "/usr/local/nvidia/lib64";
pub const DRIVER_BIN: &str = "/usr/local/nvidia/bin";

/// The driver's user-space libraries a CUDA program loads: those
/// nvidia-container-toolkit gives a container for the `compute` and
/// `utility` capabilities, the two nvproxy allows unless runsc's
/// `--nvproxy-allowed-driver-capabilities` says otherwise. The service
/// passes no such flag.
pub const DRIVER_LIB_NAMES: [&str; 9] = [
    "libcuda",
    "libcudadebugger",
    "libnvidia-ml",
    "libnvidia-ptxjitcompiler",
    "libnvidia-nvvm",
    "libnvidia-gpucomp",
    "libnvidia-allocator",
    "libnvidia-cfg",
    "libnvidia-opencl",
];

/// Where Linux distributions put the driver's libraries: Debian and
/// Ubuntu, then Fedora, RHEL and openSUSE.
pub const LIB_DIRS: [&str; 4] = ["/usr/lib/x86_64-linux-gnu", "/usr/lib/aarch64-linux-gnu", "/usr/lib64", "/usr/lib"];

/// Where `nvidia-smi` is looked for.
pub const BIN_DIRS: [&str; 3] = ["/usr/bin", "/usr/local/bin", "/usr/sbin"];

/// One NVIDIA GPU on this computer, as the driver lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct GpuDevice {
    /// nvidia-smi's index.
    pub index: u32,
    /// "GPU-" and the GPU's UUID.
    pub uuid: String,
    pub name: String,
    pub memory_bytes: u64,
    /// The minor of its device file, `/dev/nvidia<minor>`.
    pub minor: u32,
    /// Whether MIG mode is on, which keeps it from sessions.
    pub mig: bool,
}

impl GpuDevice {
    /// Whether `name` names it: its index, or its UUID.
    pub fn is(&self, name: &str) -> bool {
        let name = name.trim();
        name == self.index.to_string() || name.eq_ignore_ascii_case(&self.uuid)
    }
}

/// One file of the driver's that a session with a GPU gets, read-only,
/// under each name the host gives it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverFile {
    /// The file on the host, every link resolved.
    pub source: String,
    /// The folder in the session: [`DRIVER_LIBS`] or [`DRIVER_BIN`].
    pub dir: String,
    /// The names it gets there: its own, and every link to it beside it
    /// on the host, such as `libcuda.so.1` and `libcuda.so`.
    pub names: Vec<String>,
}

/// This computer's NVIDIA driver, GPUs and driver files, as [`probe`] read
/// them when the offer started.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NvidiaHost {
    /// The kernel module's version, such as "580.95.05".
    pub driver: String,
    pub devices: Vec<GpuDevice>,
    /// `/dev/nvidia-uvm`'s major, which the driver picks when it loads.
    pub uvm_major: u32,
    pub files: Vec<DriverFile>,
}

impl NvidiaHost {
    pub fn device(&self, uuid: &str) -> Option<&GpuDevice> {
        self.devices.iter().find(|d| d.uuid.eq_ignore_ascii_case(uuid))
    }
}

/// A session's GPU: which device it holds, and the memory that takes from
/// the models served here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct GpuGrant {
    pub index: u32,
    pub uuid: String,
    pub name: String,
    /// The GPU memory the session holds: the whole device's, since every
    /// grant is a whole device.
    pub memory_bytes: u64,
    /// The driver's version when it was granted.
    pub driver: String,
}

impl GpuGrant {
    pub fn of(device: &GpuDevice, driver: &str) -> GpuGrant {
        GpuGrant {
            index: device.index,
            uuid: device.uuid.clone(),
            name: device.name.clone(),
            memory_bytes: device.memory_bytes,
            driver: driver.to_string(),
        }
    }
}

/// The command that lists the drivers a runsc's nvproxy supports, one
/// version a line. It needs no root.
pub fn supported_drivers_cmd(runsc: &str) -> HostCommand {
    HostCommand::new(runsc, ["nvproxy", "list-supported-drivers"])
}

/// The command that lists the GPUs, one CSV line each. `memory.total` is in
/// MiB.
pub fn smi_cmd(smi: &str) -> HostCommand {
    HostCommand::new(
        smi,
        ["--query-gpu=index,uuid,name,memory.total,pci.bus_id,mig.mode.current", "--format=csv,noheader,nounits"],
    )
}

/// The driver's version from `/sys/module/nvidia/version`, or from
/// `/proc/driver/nvidia/version`: "NVRM version: NVIDIA UNIX x86_64 Kernel
/// Module  580.95.05  ..." or "... Open Kernel Module for x86_64
/// 580.95.05  ...".
pub fn parse_driver_version(text: &str) -> Option<String> {
    let is_version = |w: &str| {
        let parts: Vec<&str> = w.split('.').collect();
        (2..=3).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    };
    let text = text.trim();
    if is_version(text) {
        return Some(text.to_string());
    }
    let after = text.find("Kernel Module").map(|i| &text[i..])?;
    after.split_whitespace().find(|w| is_version(w)).map(str::to_string)
}

/// The versions `runsc nvproxy list-supported-drivers` printed.
pub fn parse_supported(stdout: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(stdout).lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

/// Refuses a driver the pinned runsc's nvproxy doesn't support, in words
/// that say what to do.
pub fn check_driver(driver: &str, supported: &[String], runsc: &str) -> Result<(), HostError> {
    if supported.iter().any(|s| s == driver) {
        return Ok(());
    }
    if supported.is_empty() {
        return Err(HostError::NotSupported(format!(
            "`{runsc} nvproxy list-supported-drivers` listed no driver, so this runsc can't give sessions a GPU; \
             install the runsc that pins/binaries.tsv names"
        )));
    }
    Err(HostError::NotSupported(format!(
        "this computer's NVIDIA driver is {driver}, and {runsc}'s nvproxy supports only {}; install one of those \
         drivers, or turn GPU grants off with local = false and network = false under the offer's gpu table",
        supported.join(", ")
    )))
}

/// One line of [`smi_cmd`]'s output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmiGpu {
    pub index: u32,
    pub uuid: String,
    pub name: String,
    pub memory_bytes: u64,
    /// The PCI address as `/proc/driver/nvidia/gpus/` names its folder:
    /// "0000:31:00.0".
    pub bus: String,
    pub mig: bool,
}

/// Reads [`smi_cmd`]'s output. A line it can't read is an error: a GPU
/// left out would look like one that isn't there.
pub fn parse_smi(stdout: &[u8]) -> Result<Vec<SmiGpu>, String> {
    let mut out = Vec::new();
    for line in String::from_utf8_lossy(stdout).lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = line.split(',').map(str::trim).collect();
        let bad = || format!("nvidia-smi printed a line this service can't read: {line:?}");
        let [index, uuid, name, mib, bus, mig] = f.as_slice() else { return Err(bad()) };
        let index: u32 = index.parse().map_err(|_| bad())?;
        let mib: u64 = mib.parse().map_err(|_| bad())?;
        if !uuid.starts_with("GPU-") {
            return Err(bad());
        }
        out.push(SmiGpu {
            index,
            uuid: uuid.to_string(),
            name: name.to_string(),
            memory_bytes: mib << 20,
            bus: proc_bus(bus).ok_or_else(bad)?,
            mig: mig.eq_ignore_ascii_case("enabled"),
        });
    }
    Ok(out)
}

/// nvidia-smi's "00000000:31:00.0" as procfs's "0000:31:00.0".
fn proc_bus(smi: &str) -> Option<String> {
    let (domain, rest) = smi.split_once(':')?;
    let domain = u32::from_str_radix(domain, 16).ok()?;
    Some(format!("{domain:04x}:{}", rest.to_ascii_lowercase()))
}

/// "Device Minor: 0" from `/proc/driver/nvidia/gpus/<bus>/information`.
pub fn parse_minor(information: &str) -> Option<u32> {
    information.lines().find_map(|l| l.trim().strip_prefix("Device Minor:")).and_then(|v| v.trim().parse().ok())
}

/// A device number's major and minor, as glibc's `gnu_dev_major` and
/// `gnu_dev_minor` split it.
pub fn major_minor(rdev: u64) -> (u32, u32) {
    let major = ((rdev >> 8) & 0xfff) | ((rdev >> 32) & !0xfff);
    let minor = (rdev & 0xff) | ((rdev >> 12) & !0xff);
    (major as u32, minor as u32)
}

/// The driver's files for `driver` in `lib_dirs` and `bin_dirs`, each with
/// the names it has there. Only the first folder that holds a library
/// counts, so a 32-bit copy in another folder stays out.
pub fn find_driver_files(driver: &str, lib_dirs: &[&Path], bin_dirs: &[&Path]) -> Vec<DriverFile> {
    let mut files = Vec::new();
    for lib in DRIVER_LIB_NAMES {
        let file = format!("{lib}.so.{driver}");
        let Some(dir) = lib_dirs.iter().find(|d| d.join(&file).is_file()) else { continue };
        let Ok(source) = std::fs::canonicalize(dir.join(&file)) else { continue };
        let mut names = vec![file.clone()];
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut links: Vec<String> = entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_symlink()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with(&format!("{lib}.so")) && *n != file)
                .filter(|n| std::fs::canonicalize(dir.join(n)).is_ok_and(|p| p == source))
                .collect();
            links.sort();
            names.extend(links);
        }
        files.push(DriverFile { source: source.to_string_lossy().into_owned(), dir: DRIVER_LIBS.into(), names });
    }
    if let Some(smi) = bin_dirs.iter().map(|d| d.join("nvidia-smi")).find(|p| p.is_file()) {
        if let Ok(source) = std::fs::canonicalize(&smi) {
            files.push(DriverFile {
                source: source.to_string_lossy().into_owned(),
                dir: DRIVER_BIN.into(),
                names: vec!["nvidia-smi".into()],
            });
        }
    }
    files
}

/// The bundle's `linux.devices` for a session holding `device`: the
/// control device, the unified memory device and its one GPU. gVisor
/// takes each from the host path of the same name, so only these reach the
/// sandbox.
pub fn oci_devices(host: &NvidiaHost, device: &GpuDevice) -> Vec<Value> {
    let dev = |path: String, major: u32, minor: u32| json!({ "path": path, "type": "c", "major": major, "minor": minor, "fileMode": 0o666, "uid": 0, "gid": 0 });
    vec![
        dev("/dev/nvidiactl".into(), NVIDIA_MAJOR, CTL_MINOR),
        dev("/dev/nvidia-uvm".into(), host.uvm_major, 0),
        dev(format!("/dev/nvidia{}", device.minor), NVIDIA_MAJOR, device.minor),
    ]
}

/// What a session's own driver folder holds before runsc starts: an empty
/// file for each name a driver file takes, relative to the folder, such as
/// "lib64/libcuda.so.1".
pub fn skeleton(host: &NvidiaHost) -> Vec<String> {
    host.files
        .iter()
        .flat_map(|f| {
            let sub = f.dir.trim_start_matches(DRIVER_DIR).trim_start_matches('/');
            f.names.iter().map(move |n| format!("{sub}/{n}"))
        })
        .collect()
}

/// The bundle's read-only mounts under [`DRIVER_DIR`]: `folder`, the
/// session's own folder that [`skeleton`] lays out, then each driver file
/// onto its empty file there. runsc makes a missing mount point inside the
/// image's folder on the host before it makes the root read-only, so
/// without the session's folder every driver file would leave an empty
/// file in the image; this way the image gets at most the folder
/// `/usr/local/nvidia`. A library keeps its exec permission, since the
/// loader maps it to run.
pub fn oci_mounts(host: &NvidiaHost, folder: &str) -> Vec<Value> {
    let mut mounts = vec![json!({ "destination": DRIVER_DIR, "type": "bind", "source": folder,
        "options": ["rbind", "ro", "nosuid", "nodev"] })];
    mounts.extend(host.files.iter().flat_map(|f| {
        f.names.iter().map(move |n| {
            json!({ "destination": format!("{}/{n}", f.dir), "type": "bind", "source": f.source,
                "options": ["bind", "ro", "nosuid", "nodev"] })
        })
    }));
    mounts
}

/// What a session with a GPU gets in its environment unless its request
/// sets the variable: the driver's libraries on the loader's path, and
/// `nvidia-smi` on `PATH`.
pub fn env(path: &str) -> Vec<(String, String)> {
    vec![("LD_LIBRARY_PATH".into(), DRIVER_LIBS.into()), ("PATH".into(), format!("{path}:{DRIVER_BIN}"))]
}

/// Reads this computer's NVIDIA driver and GPUs, and checks the driver
/// against what `runsc`'s nvproxy supports. Linux only.
pub async fn probe(runner: &dyn Runner, runsc: &str) -> Result<NvidiaHost, HostError> {
    let read = |p: &str| std::fs::read_to_string(p).ok();
    let driver = read("/sys/module/nvidia/version")
        .or_else(|| read("/proc/driver/nvidia/version"))
        .and_then(|t| parse_driver_version(&t))
        .ok_or_else(|| {
            HostError::NotSupported(
                "no NVIDIA driver is loaded on this computer (/sys/module/nvidia/version is missing), so sessions \
                 can't have a GPU"
                    .into(),
            )
        })?;
    let cmd = supported_drivers_cmd(runsc);
    let out = crate::runner::check(&cmd, runner.run(&cmd, &[], Some(crate::runner::COMMAND_TIMEOUT)).await?)?;
    check_driver(&driver, &parse_supported(&out.stdout), runsc)?;

    let bin_dirs: Vec<&Path> = BIN_DIRS.iter().map(Path::new).collect();
    let smi = bin_dirs
        .iter()
        .map(|d| d.join("nvidia-smi"))
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("nvidia-smi"));
    let cmd = smi_cmd(&smi.to_string_lossy());
    let out = crate::runner::check(&cmd, runner.run(&cmd, &[], Some(crate::runner::COMMAND_TIMEOUT)).await?)?;
    let listed = parse_smi(&out.stdout).map_err(HostError::Protocol)?;
    if listed.is_empty() {
        return Err(HostError::NotSupported("nvidia-smi lists no GPU on this computer".into()));
    }
    let mut devices = Vec::new();
    for g in listed {
        let info = format!("/proc/driver/nvidia/gpus/{}/information", g.bus);
        let minor = read(&info).as_deref().and_then(parse_minor).ok_or_else(|| {
            HostError::Protocol(format!("GPU {} ({}): {info} gives no device minor", g.index, g.uuid))
        })?;
        devices.push(GpuDevice {
            index: g.index,
            uuid: g.uuid,
            name: g.name,
            memory_bytes: g.memory_bytes,
            minor,
            mig: g.mig,
        });
    }
    let uvm_major = device_major("/dev/nvidia-uvm").ok_or_else(|| {
        HostError::NotSupported(
            "/dev/nvidia-uvm is missing, so CUDA can't run in a session; load the module and make the file with: \
             sudo nvidia-modprobe -u -c=0"
                .into(),
        )
    })?;
    let mut need: Vec<String> = vec!["/dev/nvidiactl".into()];
    need.extend(devices.iter().map(|d| format!("/dev/nvidia{}", d.minor)));
    if let Some(missing) = need.iter().find(|p| device_major(p).is_none()) {
        return Err(HostError::NotSupported(format!(
            "{missing} is missing; load the NVIDIA driver's device files with: sudo nvidia-modprobe -c=0"
        )));
    }
    let lib_dirs: Vec<&Path> = LIB_DIRS.iter().map(Path::new).collect();
    let files = find_driver_files(&driver, &lib_dirs, &bin_dirs);
    if !files.iter().any(|f| f.names.iter().any(|n| n.starts_with("libcuda.so"))) {
        return Err(HostError::NotSupported(format!(
            "libcuda.so.{driver} is in none of {}; install the user-space half of driver {driver}",
            LIB_DIRS.join(", ")
        )));
    }
    Ok(NvidiaHost { driver, devices, uvm_major, files })
}

/// The major of the character device at `path`, if it is one.
fn device_major(path: &str) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let meta = std::fs::metadata(path).ok()?;
        meta.file_type().is_char_device().then(|| major_minor(meta.rdev()).0)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_versions_parse_from_sysfs_and_procfs() {
        assert_eq!(parse_driver_version("580.95.05\n").as_deref(), Some("580.95.05"));
        let closed = "NVRM version: NVIDIA UNIX x86_64 Kernel Module  580.95.05  Tue Sep 23 09:50:12 UTC 2025\n\
                      GCC version:  gcc version 13.3.0";
        assert_eq!(parse_driver_version(closed).as_deref(), Some("580.95.05"));
        let open =
            "NVRM version: NVIDIA UNIX Open Kernel Module for x86_64  590.48.01  Release Build  (dvs-builder@U16)";
        assert_eq!(parse_driver_version(open).as_deref(), Some("590.48.01"));
        assert_eq!(parse_driver_version("no driver here"), None);
        assert_eq!(parse_driver_version("580.95.x"), None);
    }

    #[test]
    fn a_driver_off_runscs_list_is_refused_in_words_that_say_what_to_do() {
        let list = parse_supported(b"570.195.03\n580.95.05\n\n590.48.01\n");
        assert_eq!(list, ["570.195.03", "580.95.05", "590.48.01"]);
        check_driver("580.95.05", &list, "/usr/local/bin/runsc").unwrap();
        let err = check_driver("575.51.02", &list, "/usr/local/bin/runsc").unwrap_err().to_string();
        assert!(err.contains("this computer's NVIDIA driver is 575.51.02"), "{err}");
        assert!(err.contains("supports only 570.195.03, 580.95.05, 590.48.01"), "{err}");
        assert!(err.contains("local = false and network = false"), "{err}");
        let none = check_driver("580.95.05", &[], "runsc").unwrap_err().to_string();
        assert!(none.contains("listed no driver"), "{none}");
        assert_eq!(
            supported_drivers_cmd("/usr/local/bin/runsc").shell_line(),
            "/usr/local/bin/runsc nvproxy list-supported-drivers"
        );
        assert!(!supported_drivers_cmd("runsc").privileged);
    }

    #[test]
    fn nvidia_smi_lines_parse_and_a_bad_one_is_an_error() {
        let out = b"0, GPU-3d2c1a3e-5b7d-4f9a-8c1e-2b4d6f8a0c2e, NVIDIA L4, 23034, 00000000:31:00.0, [N/A]\n\
                    1, GPU-7e9a1c3e-5b7d-4f9a-8c1e-2b4d6f8a0c2f, NVIDIA A100-SXM4-40GB, 40960, 00000000:4B:00.0, Enabled\n";
        let gpus = parse_smi(out).unwrap();
        assert_eq!(gpus.len(), 2);
        assert_eq!(gpus[0].name, "NVIDIA L4");
        assert_eq!(gpus[0].memory_bytes, 23034 << 20);
        assert_eq!(gpus[0].bus, "0000:31:00.0");
        assert!(!gpus[0].mig);
        assert_eq!(gpus[1].bus, "0000:4b:00.0");
        assert!(gpus[1].mig);
        assert!(parse_smi(b"0, GPU-x, NVIDIA L4, lots, 00000000:31:00.0, [N/A]\n").is_err());
        assert!(parse_smi(b"0, MIG-x, NVIDIA L4, 1, 00000000:31:00.0, [N/A]\n").is_err());
        assert!(parse_smi(b"0, GPU-x, NVIDIA L4\n").is_err());
        assert_eq!(parse_smi(b"\n").unwrap(), []);
        assert_eq!(
            smi_cmd("/usr/bin/nvidia-smi").shell_line(),
            "/usr/bin/nvidia-smi --query-gpu=index,uuid,name,memory.total,pci.bus_id,mig.mode.current \
             --format=csv,noheader,nounits"
        );
    }

    #[test]
    fn the_minor_comes_from_procfs_and_device_numbers_split_as_glibc_does() {
        let info = "Model: \t\t NVIDIA L4\nIRQ:   \t\t 74\nGPU UUID: \t GPU-3d2c\nDevice Minor: \t 3\n";
        assert_eq!(parse_minor(info), Some(3));
        assert_eq!(parse_minor("Model: NVIDIA L4\n"), None);
        // makedev(195, 255) and makedev(509, 0) and makedev(4100, 300).
        assert_eq!(major_minor((195 << 8) | 255), (195, 255));
        assert_eq!(major_minor(509 << 8), (509, 0));
        let big = ((4100u64 & 0xfff) << 8) | ((4100u64 & !0xfff) << 32) | (300 & 0xff) | ((300u64 & !0xff) << 12);
        assert_eq!(major_minor(big), (4100, 300));
    }

    fn host() -> NvidiaHost {
        NvidiaHost {
            driver: "580.95.05".into(),
            devices: vec![GpuDevice {
                index: 0,
                uuid: "GPU-3d2c1a3e".into(),
                name: "NVIDIA L4".into(),
                memory_bytes: 23034 << 20,
                minor: 2,
                mig: false,
            }],
            uvm_major: 509,
            files: vec![
                DriverFile {
                    source: "/usr/lib/x86_64-linux-gnu/libcuda.so.580.95.05".into(),
                    dir: DRIVER_LIBS.into(),
                    names: vec!["libcuda.so.580.95.05".into(), "libcuda.so".into(), "libcuda.so.1".into()],
                },
                DriverFile {
                    source: "/usr/bin/nvidia-smi".into(),
                    dir: DRIVER_BIN.into(),
                    names: vec!["nvidia-smi".into()],
                },
            ],
        }
    }

    #[test]
    fn a_grant_gets_three_device_files_and_the_drivers_files_read_only() {
        let h = host();
        let devs = oci_devices(&h, &h.devices[0]);
        let paths: Vec<(&str, u64, u64)> = devs
            .iter()
            .map(|d| (d["path"].as_str().unwrap(), d["major"].as_u64().unwrap(), d["minor"].as_u64().unwrap()))
            .collect();
        assert_eq!(paths, [("/dev/nvidiactl", 195, 255), ("/dev/nvidia-uvm", 509, 0), ("/dev/nvidia2", 195, 2)]);
        assert_eq!(
            skeleton(&h),
            ["lib64/libcuda.so.580.95.05", "lib64/libcuda.so", "lib64/libcuda.so.1", "bin/nvidia-smi"]
        );
        let mounts = oci_mounts(&h, "/var/lib/6529-ai/host/sessions/s-1/nvidia");
        // The session's own folder first, so runsc finds each file's mount
        // point there.
        assert_eq!(mounts[0]["source"], "/var/lib/6529-ai/host/sessions/s-1/nvidia");
        let dests: Vec<&str> = mounts.iter().map(|m| m["destination"].as_str().unwrap()).collect();
        assert_eq!(
            dests,
            [
                "/usr/local/nvidia",
                "/usr/local/nvidia/lib64/libcuda.so.580.95.05",
                "/usr/local/nvidia/lib64/libcuda.so",
                "/usr/local/nvidia/lib64/libcuda.so.1",
                "/usr/local/nvidia/bin/nvidia-smi"
            ]
        );
        for m in &mounts {
            let opts = m["options"].as_array().unwrap();
            assert!(opts.contains(&json!("ro")) && opts.contains(&json!("nosuid")), "{m}");
            assert!(!opts.contains(&json!("noexec")), "{m}");
        }
        assert!(h.devices[0].is("0") && h.devices[0].is("gpu-3d2c1a3e") && !h.devices[0].is("1"));
        assert_eq!(h.device("GPU-3D2C1A3E").map(|d| d.index), Some(0));
        let g = GpuGrant::of(&h.devices[0], &h.driver);
        assert_eq!((g.index, g.memory_bytes, g.driver.as_str()), (0, 23034 << 20, "580.95.05"));
    }

    #[cfg(unix)]
    #[test]
    fn driver_files_take_every_name_that_links_to_them() {
        let root = std::env::temp_dir().join(format!("ai-host-gpu-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (lib, other, bin) = (root.join("lib"), root.join("lib32"), root.join("bin"));
        for d in [&lib, &other, &bin] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(lib.join("libcuda.so.580.95.05"), "elf").unwrap();
        std::os::unix::fs::symlink("libcuda.so.580.95.05", lib.join("libcuda.so.1")).unwrap();
        std::os::unix::fs::symlink("libcuda.so.1", lib.join("libcuda.so")).unwrap();
        // A link to another version, and a copy in a later folder, stay out.
        std::fs::write(lib.join("libcuda.so.570.1.1"), "old").unwrap();
        std::os::unix::fs::symlink("libcuda.so.570.1.1", lib.join("libcuda.so.old")).unwrap();
        std::fs::write(other.join("libcuda.so.580.95.05"), "elf32").unwrap();
        std::fs::write(other.join("libnvidia-ml.so.580.95.05"), "elf").unwrap();
        std::fs::write(bin.join("nvidia-smi"), "elf").unwrap();
        let files = find_driver_files("580.95.05", &[&lib, &other], &[&bin]);
        let got: Vec<(&str, Vec<&str>)> =
            files.iter().map(|f| (f.dir.as_str(), f.names.iter().map(String::as_str).collect())).collect();
        assert_eq!(
            got,
            [
                (DRIVER_LIBS, vec!["libcuda.so.580.95.05", "libcuda.so", "libcuda.so.1"]),
                (DRIVER_LIBS, vec!["libnvidia-ml.so.580.95.05"]),
                (DRIVER_BIN, vec!["nvidia-smi"]),
            ]
        );
        assert!(files[0].source.ends_with("/lib/libcuda.so.580.95.05"), "{}", files[0].source);
        let _ = std::fs::remove_dir_all(&root);
    }
}
