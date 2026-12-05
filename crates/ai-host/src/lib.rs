//! The VM and hosting offers: agents' decision steps, work sessions and
//! long-running services, all in one kind of sandbox: gVisor, or a VM
//! whose image runs `ai6529-init` from `ai-guest`, in Firecracker on Linux,
//! Apple's Virtualization framework on a Mac, or OpenVMM on Windows.
//!
//! - [`Backend`] is what a sandbox does: create, start, exec, copy in and
//!   out, checkpoint, stop, destroy. [`gvisor`] runs `runsc` from a
//!   generated OCI bundle and needs no hardware virtualization;
//!   [`firecracker`] boots a microVM through its API socket and needs KVM.
//!   Both are Linux only. [`vz`] runs a Linux VM per session on a Mac,
//!   through the VM runner and Apple's Virtualization framework.
//!   [`openvmm`] runs one on Windows, through OpenVMM and Windows
//!   Hypervisor Platform. The VM backends share their guest agent's side
//!   in `vm`.
//! - A session's only route out is the internet access proxy ([`net`]),
//!   on addresses this machine's own network leaves free ([`hostnet`]).
//!   Setting that up needs root. [`privileged`] holds those commands, as
//!   steps a backend plans and an operator can read. `runsc` needs root
//!   too, and so does a checkpoint restore, which sets file owners inside
//!   the service's own process.
//! - [`gpu`]: a whole NVIDIA GPU for a gVisor session, through gVisor's
//!   nvproxy, and the check of the driver against the pinned runsc.
//! - [`workspace`]: each session's persistent volume, checkpointed as a tar
//!   named by its SHA-256.
//! - [`oci`]: sessions' images from container images, named by digest:
//!   their layers unpacked into a root folder for gVisor, or an ext4 file
//!   for the VM backends.
//! - [`session`]: the state machine every backend runs under, and the
//!   record of what each session used. Signed receipts, which would carry
//!   that record, are not built.
//! - [`helper`]: the sandbox helper, a root process that runs the
//!   backends for a service that runs as its own user, and the
//!   [`helper::RemoteBackend`] the service uses in their place.
//! - [`service`]: restart policies, health checks and loopback ports for
//!   long-running apps. Nothing outside this crate calls it, so a hosting
//!   session gets none of them.

use std::future::Future;
use std::pin::Pin;

pub mod agent;
pub mod backend;
mod error;
pub mod firecracker;
pub mod gpu;
pub mod gvisor;
pub mod helper;
pub mod hostnet;
pub mod jailer;
pub mod net;
pub mod oci;
pub mod openvmm;
pub mod privileged;
pub mod runner;
pub mod service;
pub mod session;
pub mod sleep;
pub mod spec;
pub mod template;
#[cfg(windows)]
pub mod uds;
#[cfg(any(unix, windows))]
mod vm;
pub mod vz;
pub mod workspace;

pub use backend::{
    Backend, EgressSink, ExecOutput, ExecRequest, GuestStatus, NoEgress, SessionPaths, SleepInfo, SleepRecord, WakeInfo,
};
pub use error::HostError;
pub use firecracker::{FirecrackerBackend, FirecrackerConfig};
pub use gpu::{GpuDevice, GpuGrant, NvidiaHost};
pub use gvisor::{GvisorBackend, GvisorConfig};
pub use net::{AddressPool, SessionNet, SessionRange};
pub use openvmm::{OpenVmmBackend, OpenVmmConfig};
pub use runner::{HostCommand, ProcessRunner, Runner, Step};
pub use service::{HealthCheck, InboundHook, Probe, PublishedPort, RestartPolicy, ServiceSpec};
pub use session::{
    CheckpointRecord, CheckpointStore, EgressCommitment, EgressProvider, RestoredFrom, Session, SessionRecord,
    SessionState,
};
pub use spec::{EgressRoute, ImageSpec, Limits, ProcessSpec, SessionId, SessionKind, SessionSpec, SessionTrust};
pub use vz::{VzBackend, VzConfig};
pub use workspace::Checkpoint;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The config table's name of a host offer, as messages say it.
pub fn offer_name(offer: ai_types::Offer) -> &'static str {
    match offer {
        ai_types::Offer::Hosting => "hosting",
        ai_types::Offer::Vm => "vm",
        ai_types::Offer::Inference => "inference",
        ai_types::Offer::Ipfs => "ipfs",
        ai_types::Offer::InternetAccess => "internet_access",
    }
}

/// A backend's isolation, as the offer's `isolation` numbers it
/// (specification, section 3.4): 1 a microVM (Firecracker), 2 gVisor, 3
/// Apple's Virtualization framework, 5 OpenVMM on Windows. 4, a
/// confidential VM, and 6, gVisor inside WSL2, have no backend; 0 is a
/// backend the specification doesn't number.
pub fn isolation(backend: &str) -> u8 {
    match backend {
        "firecracker" => 1,
        "gvisor" => 2,
        "vz" => 3,
        "openvmm" => 5,
        _ => 0,
    }
}

/// Where the workspace is mounted in every guest.
pub const WORKSPACE: &str = "/workspace";

#[cfg(test)]
pub(crate) mod fixtures {
    use std::path::PathBuf;

    fn path(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name)
    }

    pub fn read(name: &str) -> String {
        std::fs::read_to_string(path(name)).unwrap_or_default().replace("\r\n", "\n")
    }

    /// Compares generated output with its fixture. With `AI_HOST_BLESS=1`
    /// it rewrites the fixture instead, for review in the diff.
    const SET: &str = "@sessions"; // scrub-check: allow(at-handle): an nftables set, not a handle
    const SET_PLACEHOLDER: &str = "{SESSIONS_SET}";

    pub fn check(name: &str, got: &str) {
        if std::env::var_os("AI_HOST_BLESS").is_some() {
            // Fixtures name the nftables set by a placeholder, so the content check doesn't take it for a handle.
            std::fs::write(path(name), got.replace(SET, SET_PLACEHOLDER)).unwrap();
            return;
        }
        let want = read(name).replace(SET_PLACEHOLDER, SET);
        assert!(want == got, "{name} differs; got:\n{got}");
    }

    pub fn spec() -> crate::SessionSpec {
        serde_json::from_str(&read("work-session.spec.json")).unwrap()
    }

    /// SHA-256 inputs and their digests from FIPS 180-2's examples, which
    /// Python's hashlib gives too: no bytes, one block, two blocks, and a
    /// million bytes.
    pub fn sha256_answers() -> Vec<(Vec<u8>, &'static str)> {
        vec![
            (Vec::new(), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
            (b"abc".to_vec(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".to_vec(),
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
            (vec![b'a'; 1_000_000], "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"),
        ]
    }
}
