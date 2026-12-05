//! What a session is asked to be: its image, process, limits and route out.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::HostError;

/// A session or service ID. It names folders, a network namespace and a
/// cgroup, so it is limited to characters safe in all of them.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(type = "string"))]
#[serde(try_from = "String", into = "String")]
pub struct SessionId(String);

impl SessionId {
    pub fn new(id: &str) -> Result<SessionId, HostError> {
        let ok = !id.is_empty()
            && id.len() <= 64
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            && id.as_bytes()[0].is_ascii_alphanumeric();
        if ok {
            Ok(SessionId(id.to_string()))
        } else {
            Err(HostError::Invalid(format!(
                "session ID {id:?}: use 1 to 64 letters, digits, '-' or '_', starting with a letter or digit"
            )))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the two IDs differ at most in case. The volumes Macs and
    /// Windows use by default ignore case, so two such IDs would name the
    /// same folder there, and only one may be in use at a time.
    pub fn same_folder(&self, other: &SessionId) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for SessionId {
    type Error = HostError;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        SessionId::new(&s)
    }
}

impl From<SessionId> for String {
    fn from(s: SessionId) -> String {
        s.0
    }
}

/// The three uses of the one VM kind. They differ in how long they live
/// and what they keep, not in how they are isolated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum SessionKind {
    /// One step of a decision: minutes, then gone.
    Decision,
    /// A harness such as Codex CLI working for hours, with checkpoints.
    Work,
    /// A long-running app: a website, API, bot or database.
    Service,
}

/// CPU, memory, disk and process count for one session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Limits {
    /// Thousandths of a CPU core: 1500 is one and a half cores.
    pub cpu_millis: u32,
    pub memory_bytes: u64,
    /// The size of the session's workspace volume.
    pub disk_bytes: u64,
    pub pids: u32,
}

const MIB: u64 = 1024 * 1024;

impl Limits {
    pub fn validate(&self) -> Result<(), HostError> {
        let bad = |why: &str| Err(HostError::Invalid(format!("limits: {why}")));
        if self.cpu_millis < 100 {
            return bad("at least 100 millicores");
        }
        if self.memory_bytes < 128 * MIB {
            return bad("at least 128 MiB of memory");
        }
        // ext4 with a journal needs a few MiB before it holds any file.
        if self.disk_bytes < 64 * MIB {
            return bad("at least 64 MiB of disk");
        }
        if self.pids < 16 {
            return bad("at least 16 processes");
        }
        Ok(())
    }

    /// Whole vCPUs for a VM: a fraction of a core still needs one, and the
    /// host's CPU quota holds it to the fraction.
    pub fn vcpus(&self) -> u32 {
        self.cpu_millis.div_ceil(1000).max(1)
    }

    pub fn memory_mib(&self) -> u64 {
        self.memory_bytes / MIB
    }
}

/// The image a session boots. The digest names it in the session record;
/// the path is where this host keeps it: an unpacked root filesystem
/// folder for gVisor, an ext4 image file for Firecracker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ImageSpec {
    /// For example "sha256:4f1c...". Left out with `oci`, which names it.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(as = "Option<String>", optional))]
    pub digest: String,
    /// Left out with `oci`: the service finds the image it made from it.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(as = "Option<String>", optional))]
    pub path: String,
    /// A container image by its digest, `[registry/]repository@sha256:<64
    /// hex>`, in place of `path`. The service pulls it first when this
    /// computer has no image made from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub oci: Option<String>,
}

/// The session's main process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ProcessSpec {
    pub argv: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "default_cwd")]
    pub cwd: String,
    #[serde(default = "default_id")]
    pub uid: u32,
    #[serde(default = "default_id")]
    pub gid: u32,
}

fn default_cwd() -> String {
    crate::WORKSPACE.to_string()
}

/// Not root: the sandbox is the boundary, but a process that isn't root
/// inside it has less to work with if it gets through.
fn default_id() -> u32 {
    1000
}

/// How the session reaches the internet access proxy. The proxy's address
/// comes from the session's network; these are the credentials, when the
/// proxy identifies sessions by them rather than by source address.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct EgressRoute {
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

/// Certificates a session trusts besides its image's own, when the
/// internet access proxy records inside its HTTPS: the certificate
/// authority the proxy made for the session. Neither holds a private key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTrust {
    /// The authority's certificate, PEM.
    pub ca_pem: String,
    /// The roots the proxy checks sites against, then the authority, PEM.
    pub bundle_pem: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SessionSpec {
    pub id: SessionId,
    pub kind: SessionKind,
    pub image: ImageSpec,
    pub process: ProcessSpec,
    pub limits: Limits,
    #[serde(default)]
    pub egress: EgressRoute,
    /// Set by the service when the session's internet policy turns TLS
    /// recording on. The gVisor backend installs it; the Firecracker
    /// backend doesn't. A new authority comes with each registration, so
    /// a suspended session's record leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(skip))]
    pub trust: Option<SessionTrust>,
    /// Set by the service when the session's start carries a sleep policy.
    /// A Mac's VM can sleep only when it boots ready for it: with a machine
    /// identifier and no entropy device. The other backends ignore it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts", ts(skip))]
    pub sleepable: bool,
    /// The GPU the service granted the session, which the gVisor backend
    /// gives it through nvproxy. The other backends refuse a spec with
    /// one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub gpu: Option<crate::gpu::GpuGrant>,
}

impl SessionSpec {
    pub fn validate(&self) -> Result<(), HostError> {
        self.limits.validate()?;
        if self.process.argv.is_empty() {
            return Err(HostError::Invalid("process: argv is empty".into()));
        }
        if !self.image.digest.starts_with("sha256:") || self.image.digest.len() != 71 {
            return Err(HostError::Invalid(format!("image digest {:?} is not sha256:<64 hex>", self.image.digest)));
        }
        if self.process.env.keys().any(|k| k.is_empty() || k.contains('=')) {
            return Err(HostError::Invalid("process: an environment name is empty or holds '='".into()));
        }
        if let Some(g) = &self.gpu {
            if !g.uuid.starts_with("GPU-") {
                return Err(HostError::Invalid(format!("gpu: {:?} is not a GPU's UUID", g.uuid)));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_safe_names() {
        assert!(SessionId::new("work-1_a").is_ok());
        for bad in ["", "-x", "a.b", "a/b", "a b", &"x".repeat(65)] {
            assert!(SessionId::new(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn ids_that_differ_only_in_case_name_one_folder() {
        let id = |s: &str| SessionId::new(s).unwrap();
        assert!(id("Work-1").same_folder(&id("wORK-1")));
        assert!(id("work-1").same_folder(&id("work-1")));
        assert!(!id("work-1").same_folder(&id("work-2")));
    }

    #[test]
    fn limits_have_floors_and_round_cpus_up() {
        let l = Limits { cpu_millis: 1500, memory_bytes: 512 * MIB, disk_bytes: 1024 * MIB, pids: 256 };
        assert!(l.validate().is_ok());
        assert_eq!(l.vcpus(), 2);
        assert_eq!(Limits { cpu_millis: 250, ..l }.vcpus(), 1);
        assert!(Limits { memory_bytes: MIB, ..l }.validate().is_err());
        assert!(Limits { pids: 1, ..l }.validate().is_err());
    }
}
