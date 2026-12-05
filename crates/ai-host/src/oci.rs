//! Sessions' images from container images, named by digest.
//!
//! A requester names an image as `[registry/]repository@sha256:<64 hex>`,
//! never by a tag. The service fetches the document that digest names: an
//! image index, from which it takes the manifest for this computer's
//! processor, or a manifest. Then it fetches the manifest's layers, each
//! checked against its digest and size. [`layers`] unpacks them in order
//! into a root folder, with the rules a checkpoint's restore keeps and the
//! whiteouts of the OCI image layout. gVisor boots that folder. Firecracker
//! and the other VM backends boot an ext4 file made from it with
//! `mkfs.ext4 -d`, with `ai6529-init` copied in from the Linux guest's
//! image, since a container image has no init of ours.
//!
//! The image is untrusted data: the digest says which bytes the requester
//! named, not that they are harmless. The limits below hold whatever the
//! registry sends.

use std::fmt;
use std::fs;
#[cfg(unix)]
use std::io;
#[cfg(unix)]
use std::path::Component;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::workspace;

pub mod layers;

pub use layers::{Compression, LayerFile, Unpacked};

/// The image index and manifest media types the service asks for, OCI's
/// and Docker's.
pub const OCI_INDEX: &str = "application/vnd.oci.image.index.v1+json";
pub const OCI_MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
pub const DOCKER_LIST: &str = "application/vnd.docker.distribution.manifest.list.v2+json";
pub const DOCKER_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";

/// The `Accept` header of a manifest request.
pub const ACCEPT: &str = "application/vnd.oci.image.index.v1+json, application/vnd.oci.image.manifest.v1+json, \
                          application/vnd.docker.distribution.manifest.list.v2+json, \
                          application/vnd.docker.distribution.manifest.v2+json";

/// The most bytes an index, a manifest, or a registry's token answer may
/// have. OCI's distribution specification asks registries to take
/// manifests of up to 4 MiB.
pub const MAX_DOCUMENT_BYTES: u64 = 4 << 20;

/// The most layers an image may have. Docker builds stop at 127.
pub const MAX_LAYERS: usize = 128;

/// The longest reference the service reads.
pub const MAX_REFERENCE_CHARS: usize = 512;

/// The Linux guest's image in an images folder, from which an ext4 image
/// takes `ai6529-init`.
#[cfg(target_arch = "aarch64")]
pub const GUEST_IMAGE: &str = "debian-13-arm64.ext4";
#[cfg(not(target_arch = "aarch64"))]
pub const GUEST_IMAGE: &str = "debian-13-x86_64.ext4";

/// Where the guest's image keeps `ai6529-init`: deploy/guest/build.sh
/// installs it there, and `/sbin` links to `usr/sbin`.
pub const GUEST_INIT: &str = "/usr/sbin/ai6529-init";

/// Where a VM's kernel finds its init, as `FirecrackerConfig::init` and
/// the Mac's and Windows' boot arguments name it.
pub const VM_INIT: &str = "/sbin/ai6529-init";

/// A SHA-256 digest: 64 lowercase hex digits.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Digest(String);

impl Digest {
    /// Reads `sha256:<64 lowercase hex>`. Other algorithms are refused.
    pub fn parse(s: &str) -> Result<Digest, String> {
        let Some(hex) = s.strip_prefix("sha256:") else {
            return Err(format!("the digest {:?} is not sha256:<64 hex digits>", cut(s)));
        };
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err(format!("the digest {:?} is not sha256:<64 lowercase hex digits>", cut(s)));
        }
        Ok(Digest(hex.to_string()))
    }

    pub fn from_hex(hex: &str) -> Result<Digest, String> {
        Digest::parse(&format!("sha256:{hex}"))
    }

    pub fn hex(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sha256:{}", self.0)
    }
}

fn cut(s: &str) -> String {
    s.chars().take(100).collect()
}

/// A container image named by its digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    /// The registry as written, lowercase, with its port: `docker.io` for
    /// Docker Hub, which a reference names by leaving it out.
    pub registry: String,
    /// `library/debian` for Docker Hub's `debian`.
    pub repository: String,
    pub digest: Digest,
}

impl Reference {
    /// Reads `[registry/]repository@sha256:<64 hex>`. A name with a tag,
    /// with or without a digest, is refused: a tag can point at other bytes
    /// tomorrow, and a digest beside it would leave two answers to which
    /// image was meant. A first part with a dot, a colon or `localhost` is
    /// the registry; otherwise it is Docker Hub, as `docker pull` reads
    /// it, and a one-part name there is under `library/`.
    pub fn parse(s: &str) -> Result<Reference, String> {
        let s = s.trim();
        if s.is_empty() {
            return Err("the image reference is empty; give [registry/]repository@sha256:<64 hex digits>".into());
        }
        if s.chars().count() > MAX_REFERENCE_CHARS {
            return Err(format!("the image reference is longer than {MAX_REFERENCE_CHARS} characters"));
        }
        let (name, digest) = match s.split_once('@') {
            Some((name, digest)) => (name, Some(digest)),
            None => (s, None),
        };
        let last = name.rsplit('/').next().unwrap_or(name);
        if let Some((_, tag)) = last.split_once(':') {
            return Err(format!(
                "the image reference {:?} names the tag {:?}; 6529 AI takes only digests, so give \
                 repository@sha256:<64 hex digits> (`docker buildx imagetools inspect` or `crane digest` prints one)",
                cut(s),
                cut(tag)
            ));
        }
        let Some(digest) = digest else {
            return Err(format!(
                "the image reference {:?} names no digest; give repository@sha256:<64 hex digits>",
                cut(s)
            ));
        };
        let digest = Digest::parse(digest)?;
        let parts: Vec<&str> = name.split('/').collect();
        let first_is_registry =
            parts.len() > 1 && (parts[0].contains('.') || parts[0].contains(':') || parts[0] == "localhost");
        let (registry, path) = if first_is_registry {
            (parts[0].to_ascii_lowercase(), &parts[1..])
        } else {
            ("docker.io".to_string(), &parts[..])
        };
        check_registry(&registry)?;
        let registry = if registry == "index.docker.io" || registry == "registry-1.docker.io" {
            "docker.io".to_string()
        } else {
            registry
        };
        let mut repository = path.join("/");
        if registry == "docker.io" && path.len() == 1 {
            repository = format!("library/{repository}");
        }
        check_repository(&repository)?;
        Ok(Reference { registry, repository, digest })
    }

    /// The host the registry's API answers on: Docker Hub's is
    /// `registry-1.docker.io`.
    pub fn api_host(&self) -> &str {
        if self.registry == "docker.io" {
            "registry-1.docker.io"
        } else {
            &self.registry
        }
    }

    /// This reference with another digest, for a manifest an index names.
    pub fn with_digest(&self, digest: Digest) -> Reference {
        Reference { digest, ..self.clone() }
    }
}

impl fmt::Display for Reference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}@{}", self.registry, self.repository, self.digest)
    }
}

fn check_registry(r: &str) -> Result<(), String> {
    let (host, port) = match r.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (r, None),
    };
    let host_ok = !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !l.starts_with('-')
                && !l.ends_with('-')
        });
    let port_ok = port.is_none_or(|p| p.parse::<u16>().is_ok_and(|n| n > 0));
    if host_ok && port_ok {
        Ok(())
    } else {
        Err(format!("the registry {:?} is not a host name with an optional port", cut(r)))
    }
}

/// A repository's path, as OCI's distribution specification allows it:
/// lowercase letters and digits, joined within a part by `.`, `_`, `__`
/// or dashes, and parts joined by `/`.
fn check_repository(repo: &str) -> Result<(), String> {
    let part_ok = |p: &str| -> bool {
        let b = p.as_bytes();
        let alnum = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
        if b.is_empty() || !alnum(b[0]) || !alnum(b[b.len() - 1]) {
            return false;
        }
        let mut i = 0;
        while i < b.len() {
            if alnum(b[i]) {
                i += 1;
                continue;
            }
            let start = i;
            while i < b.len() && !alnum(b[i]) {
                i += 1;
            }
            let sep = &p[start..i];
            if !(sep == "." || sep == "_" || sep == "__" || sep.bytes().all(|c| c == b'-')) {
                return false;
            }
        }
        true
    };
    if repo.len() > 255 || !repo.split('/').all(part_ok) {
        return Err(format!(
            "the repository {:?} is not a repository name: lowercase letters and digits, joined by '.', '_', '-' \
             or '/'",
            cut(repo)
        ));
    }
    Ok(())
}

/// A descriptor in an index or a manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Descriptor {
    #[serde(rename = "mediaType", default)]
    pub media_type: String,
    pub digest: String,
    pub size: u64,
    /// Where a foreign layer's bytes are. A layer with any is refused.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub urls: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<Platform>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Platform {
    pub architecture: String,
    pub os: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

/// An image manifest: its config and its layers, bottom first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub config: Descriptor,
    pub layers: Vec<Descriptor>,
}

/// What a digest names: an index of manifests, or one manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Document {
    Index(Vec<Descriptor>),
    Manifest(Manifest),
}

/// Reads an index or a manifest. Its `mediaType` decides, then the
/// `Content-Type` the registry sent, then which list it holds. Docker's
/// schema 1 is refused.
pub fn parse_document(bytes: &[u8], content_type: Option<&str>) -> Result<Document, String> {
    if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err(format!("the image's manifest is more than {MAX_DOCUMENT_BYTES} bytes"));
    }
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("the image's manifest is not JSON: {e}"))?;
    let schema = v.get("schemaVersion").and_then(Value::as_u64);
    if schema != Some(2) {
        return Err(format!(
            "the image's manifest has schemaVersion {}; only version 2, OCI's and Docker's, is read",
            schema.map(|s| s.to_string()).unwrap_or_else(|| "none".into())
        ));
    }
    let declared = v.get("mediaType").and_then(Value::as_str);
    let content_type = content_type.map(|c| c.split(';').next().unwrap_or(c).trim());
    let kind = declared.or(content_type).unwrap_or("");
    let is_index = match kind {
        OCI_INDEX | DOCKER_LIST => true,
        OCI_MANIFEST | DOCKER_MANIFEST => false,
        _ if v.get("manifests").is_some() => true,
        _ if v.get("layers").is_some() => false,
        other => return Err(format!("the image's manifest has the media type {:?}, which isn't read", cut(other))),
    };
    let field = |name: &str| -> Result<Vec<Descriptor>, String> {
        let list = v.get(name).ok_or_else(|| format!("the image's manifest has no {name} list"))?;
        serde_json::from_value(list.clone()).map_err(|e| format!("the image's manifest's {name}: {e}"))
    };
    if is_index {
        return Ok(Document::Index(field("manifests")?));
    }
    let config: Descriptor = serde_json::from_value(
        v.get("config").cloned().ok_or_else(|| "the image's manifest has no config".to_string())?,
    )
    .map_err(|e| format!("the image's manifest's config: {e}"))?;
    Ok(Document::Manifest(Manifest { config, layers: field("layers")? }))
}

/// This computer's processor as OCI names it.
pub fn host_architecture() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    }
}

/// The manifest an index lists for Linux on `architecture`. For arm64 a
/// variant other than `v8` is passed over.
pub fn choose(index: &[Descriptor], architecture: &str) -> Result<Descriptor, String> {
    let fits = |d: &&Descriptor| -> bool {
        let Some(p) = &d.platform else { return false };
        let manifest = d.media_type.is_empty() || d.media_type == OCI_MANIFEST || d.media_type == DOCKER_MANIFEST;
        let variant_ok = architecture != "arm64" || p.variant.as_deref().is_none_or(|v| v == "v8");
        manifest && p.os == "linux" && p.architecture == architecture && variant_ok
    };
    match index.iter().find(fits) {
        Some(d) => Ok(d.clone()),
        None => {
            let have: Vec<String> = index
                .iter()
                .filter_map(|d| d.platform.as_ref())
                .filter(|p| p.os != "unknown")
                .map(|p| match &p.variant {
                    Some(v) => format!("{}/{}/{v}", p.os, p.architecture),
                    None => format!("{}/{}", p.os, p.architecture),
                })
                .collect();
            Err(format!(
                "the image has no manifest for linux/{architecture}; it has {}",
                if have.is_empty() { "none for any platform".to_string() } else { have.join(", ") }
            ))
        }
    }
}

/// How much one image may hold, from the offer's largest workspace: the
/// layers' compressed bytes and the files they write may each come to
/// `max_bytes`, and the tars they unpack to to
/// [`workspace::max_checkpoint_bytes`] of it, the same most a checkpoint
/// of that workspace may have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportLimits {
    pub max_bytes: u64,
}

impl ImportLimits {
    pub fn from_disk(disk_bytes: u64) -> ImportLimits {
        ImportLimits { max_bytes: disk_bytes }
    }

    /// The most bytes all the layers' tars may come to once decompressed.
    pub fn max_tar_bytes(&self) -> u64 {
        workspace::max_checkpoint_bytes(self.max_bytes)
    }

    /// The most entries all the layers may hold: one per 4 KiB of the
    /// image, and at least 65,536.
    pub fn max_entries(&self) -> u64 {
        (self.max_bytes / 4096).max(65_536)
    }
}

/// Checks a manifest before any layer is fetched: how many layers, their
/// digests and media types, and their sizes against the limits. Returns
/// each layer's compression.
pub fn check_manifest(m: &Manifest, limits: &ImportLimits) -> Result<Vec<Compression>, String> {
    if m.layers.is_empty() {
        return Err("the image's manifest lists no layer".into());
    }
    if m.layers.len() > MAX_LAYERS {
        return Err(format!("the image has {} layers, more than the {MAX_LAYERS} taken", m.layers.len()));
    }
    Digest::parse(&m.config.digest).map_err(|e| format!("the image's config: {e}"))?;
    let mut total: u64 = 0;
    let mut out = Vec::new();
    for (i, layer) in m.layers.iter().enumerate() {
        Digest::parse(&layer.digest).map_err(|e| format!("layer {}: {e}", i + 1))?;
        if !layer.urls.is_empty() {
            return Err(format!(
                "layer {} is a foreign layer, whose bytes come from {} and not from the registry; it isn't taken",
                i + 1,
                cut(&layer.urls[0])
            ));
        }
        out.push(Compression::of(&layer.media_type).map_err(|e| format!("layer {}: {e}", i + 1))?);
        total = total.saturating_add(layer.size);
    }
    if total > limits.max_bytes {
        return Err(format!(
            "the image's layers come to {total} bytes compressed, more than this offer's most, {} (its \
             session.disk_mb)",
            limits.max_bytes
        ));
    }
    Ok(out)
}

/// A manifest whose bytes were checked against the digest a reference
/// names, directly or through an index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verified {
    pub manifest_digest: Digest,
    pub manifest: Manifest,
    pub compressions: Vec<Compression>,
}

impl Verified {
    /// The record an import of it keeps; the import fills in what the
    /// layers wrote.
    pub fn record(&self, reference: &Reference) -> OciRecord {
        OciRecord {
            reference: reference.to_string(),
            digest: reference.digest.to_string(),
            manifest: self.manifest_digest.to_string(),
            platform: format!("linux/{}", host_architecture()),
            layers: self.manifest.layers.iter().map(|l| l.digest.clone()).collect(),
            bytes: 0,
            entries: 0,
        }
    }
}

/// The SHA-256 of `bytes`, as a digest.
pub fn sha256(bytes: &[u8]) -> Digest {
    use sha2::Digest as _;
    Digest(workspace::hex(&sha2::Sha256::digest(bytes)))
}

/// Checks what a reference's digest named, `named`, and returns the
/// manifest to import. `named` must hash to the reference's digest. When
/// it is an index, `manifest` must be the one it lists for this
/// processor, with that entry's digest and size; when it is a manifest,
/// `manifest` is left out. The manifest then passes [`check_manifest`].
/// The sandbox helper runs this on what the service sends, so it takes
/// none of the service's word for which bytes the requester named.
pub fn verify(
    reference: &Reference,
    named: &[u8],
    manifest: Option<&[u8]>,
    limits: &ImportLimits,
) -> Result<Verified, String> {
    if sha256(named) != reference.digest {
        return Err(format!("what the registry sent for {reference} has another SHA-256, {}", sha256(named)));
    }
    let (manifest_digest, manifest) = match (parse_document(named, None)?, manifest) {
        (Document::Manifest(m), None) => (reference.digest.clone(), m),
        (Document::Manifest(_), Some(_)) => return Err("the digest names a manifest, and another came after it".into()),
        (Document::Index(_), None) => return Err("the digest names an index, and no manifest came after it".into()),
        (Document::Index(list), Some(bytes)) => {
            let entry = choose(&list, host_architecture())?;
            let want = Digest::parse(&entry.digest)?;
            if sha256(bytes) != want || bytes.len() as u64 != entry.size {
                return Err(format!(
                    "the manifest the index lists for linux/{} came with {} bytes and SHA-256 {}, where the index \
                     gives {} bytes and {want}",
                    host_architecture(),
                    bytes.len(),
                    sha256(bytes),
                    entry.size
                ));
            }
            match parse_document(bytes, None)? {
                Document::Manifest(m) => (want, m),
                Document::Index(_) => return Err("the index lists another index; only one level is read".into()),
            }
        }
    };
    let compressions = check_manifest(&manifest, limits)?;
    Ok(Verified { manifest_digest, manifest, compressions })
}

/// Whether this process can give files their owners: it runs as root.
#[cfg(unix)]
pub fn keeps_owners() -> bool {
    rustix::process::geteuid().is_root()
}

/// Whether an import may make an image whose files belong to whoever runs
/// it, because it doesn't run as root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owners {
    /// Refuse to import without root. Without it, every file, `/etc` and
    /// `/bin` included, would belong to the user the import runs as, who
    /// can be the session's own user, 1000, and could then change the
    /// programs root runs in the session.
    Required,
    /// Tests alone: files belong to whoever runs the import.
    AsWhoeverRuns,
}

/// Imports for a backend that boots images of `kind`, "folder" or "ext4":
/// [`import_folder`] or [`import_ext4`], with `ai6529-init` from
/// [`GUEST_IMAGE`] in the same images folder.
#[cfg(unix)]
pub fn import(
    images: &Path,
    kind: &str,
    record: &mut OciRecord,
    layers: &[LayerFile],
    limits: &ImportLimits,
    owners: Owners,
) -> io::Result<String> {
    let as_root = keeps_owners();
    if !as_root && owners == Owners::Required {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "an image from a container image is made as root, so its files keep their owners and none belongs to \
             the session's user: run the sessions through the sandbox helper, or the service as root",
        ));
    }
    room_for(images, room_needed(limits))?;
    match kind {
        "ext4" => import_ext4(images, record, layers, as_root, limits, &guests(images)),
        _ => import_folder(images, record, layers, as_root, limits),
    }
}

/// The images `ai6529-init` may come from, in the order they are tried:
/// [`GUEST_IMAGE`], then the folder's other ext4 images by name, such as
/// the guest under the name a config gave it. Images made from container
/// images are left out.
#[cfg(unix)]
pub fn guests(images: &Path) -> Vec<PathBuf> {
    let mut others: Vec<PathBuf> = fs::read_dir(images)
        .map(|d| {
            d.filter_map(|e| e.ok())
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    n.ends_with(".ext4") && !n.starts_with('.') && !n.starts_with("oci-") && n != GUEST_IMAGE
                })
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    others.sort();
    let mut all = vec![images.join(GUEST_IMAGE)];
    all.extend(others);
    all
}

/// The free space an import needs on the images folder's disk before it
/// starts: twice the most one image may write, for its files and an ext4
/// file of them, and 1 GiB.
#[cfg(unix)]
pub fn room_needed(limits: &ImportLimits) -> u64 {
    limits.max_bytes.saturating_mul(2).saturating_add(1 << 30)
}

/// Refuses when the disk of `dir` has less than `need` bytes free: an
/// import's images folder, [`room_needed`], and the folders a pull's layers
/// land in, their bytes and 1 GiB. So pulls can't fill the disk the
/// sandbox helper's images and work are on.
#[cfg(unix)]
pub fn room_for(dir: &Path, need: u64) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let st = rustix::fs::statvfs(dir)?;
    let free = st.f_bavail.saturating_mul(st.f_frsize);
    if free < need {
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            format!("the disk of {} has {free} bytes free, and the image needs {need}", dir.display()),
        ));
    }
    Ok(())
}

/// What the service keeps beside an image it imported, as
/// `.<image name>.oci.json` in the images folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OciRecord {
    /// The reference as the service read it, with the digest named.
    pub reference: String,
    /// The digest named: of the index, or of the manifest when it named one.
    pub digest: String,
    /// The manifest's digest, which differs from `digest` when that named an
    /// index.
    pub manifest: String,
    /// `linux/amd64` or `linux/arm64`.
    pub platform: String,
    /// The layers' digests, bottom first.
    pub layers: Vec<String>,
    /// What the layers held: their regular files' bytes, and their entries,
    /// whiteouts included.
    pub bytes: u64,
    pub entries: u64,
}

/// The name an image from `digest` has in an images folder: a folder for
/// gVisor, an ext4 file for the VM backends.
pub fn image_name(digest: &Digest, kind: &str) -> String {
    match kind {
        "ext4" => format!("oci-{}.ext4", digest.hex()),
        _ => format!("oci-{}", digest.hex()),
    }
}

fn record_path(images: &Path, name: &str) -> PathBuf {
    images.join(format!(".{name}.oci.json"))
}

/// The record beside the image `name`, if it is one the service imported.
pub fn read_record(images: &Path, name: &str) -> Option<OciRecord> {
    let text = fs::read(record_path(images, name)).ok()?;
    serde_json::from_slice(&text).ok()
}

/// The image of `kind` imported from `digest` in `images`, if there is
/// one whose record names that digest.
pub fn find(images: &Path, digest: &Digest, kind: &str) -> Option<(String, OciRecord)> {
    let name = image_name(digest, kind);
    let present = match kind {
        "ext4" => fs::symlink_metadata(images.join(&name)).is_ok_and(|m| m.is_file()),
        _ => fs::symlink_metadata(images.join(&name)).is_ok_and(|m| m.is_dir()),
    };
    let record = read_record(images, &name)?;
    (present && record.digest == digest.to_string()).then_some((name, record))
}

#[cfg(unix)]
fn refuse(why: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

/// Unpacks `layers` into `images/oci-<hex>`, a root folder gVisor boots,
/// through a hidden folder renamed into place once it is whole. With
/// `owners`, files keep their owners from the layers, which needs root.
/// Returns the image's name; one already imported from the same digest
/// is kept.
#[cfg(unix)]
pub fn import_folder(
    images: &Path,
    record: &mut OciRecord,
    layers: &[LayerFile],
    owners: bool,
    limits: &ImportLimits,
) -> io::Result<String> {
    let digest = Digest::parse(&record.digest).map_err(refuse)?;
    let name = image_name(&digest, "folder");
    if find(images, &digest, "folder").is_some() {
        return Ok(name);
    }
    fs::create_dir_all(images)?;
    let to = images.join(&name);
    if fs::symlink_metadata(&to).is_ok() {
        return Err(refuse(format!(
            "{} is in the images folder without the record of an import; move it away to import this image",
            to.display()
        )));
    }
    let staging = images.join(format!(".{name}.part-{}", attempt()));
    let result = (|| {
        let done = layers::unpack(layers, &staging, owners, limits)?;
        record.bytes = done.bytes;
        record.entries = done.entries;
        // gVisor mounts the workspace here.
        ensure_dir(&staging, Path::new(crate::WORKSPACE.trim_start_matches('/')), 0o755)?;
        publish(images, &name, &digest, "folder", &staging, record)
    })();
    let _ = remove_any(&staging);
    result.map(|()| name)
}

/// A name of its own for each attempt at an import, so two attempts at the
/// same digest, such as a retry while the first still runs, never share a
/// staging file.
#[cfg(unix)]
fn attempt() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!("{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// Puts a finished image, `made`, in place as `name`, with its record: the
/// record first, then the image, never over another. If another attempt put
/// the same digest's image there first, that one stays and this one is
/// done. A record is never deleted: one without its image is passed over.
#[cfg(unix)]
fn publish(images: &Path, name: &str, digest: &Digest, kind: &str, made: &Path, record: &OciRecord) -> io::Result<()> {
    write_record(images, name, record)?;
    let to = images.join(name);
    // A folder renames only onto nothing or an empty folder; a file links
    // only where nothing is.
    let placed = if kind == "folder" {
        fs::rename(made, &to)
    } else {
        fs::hard_link(made, &to).and_then(|()| fs::remove_file(made))
    };
    match placed {
        Ok(()) => Ok(()),
        Err(_) if find(images, digest, kind).is_some() => Ok(()),
        Err(e) => Err(e),
    }
}

/// Unpacks `layers` and makes `images/oci-<hex>.ext4` of them, the root
/// image a VM boots: the layers' files, the folders `ai6529-init` mounts
/// on, and `ai6529-init` itself, copied with `debugfs` out of the first of
/// `guests` (the Linux guest's ext4 image, [`guests`]) that holds it. `mkfs.ext4` makes the file at its files'
/// size and a quarter more, with no journal, since every VM mounts it
/// read-only under an overlay, as deploy/guest/build.sh makes the
/// guest's.
#[cfg(unix)]
pub fn import_ext4(
    images: &Path,
    record: &mut OciRecord,
    layers: &[LayerFile],
    owners: bool,
    limits: &ImportLimits,
    guests: &[PathBuf],
) -> io::Result<String> {
    let digest = Digest::parse(&record.digest).map_err(refuse)?;
    let name = image_name(&digest, "ext4");
    if find(images, &digest, "ext4").is_some() {
        return Ok(name);
    }
    fs::create_dir_all(images)?;
    let to = images.join(&name);
    if fs::symlink_metadata(&to).is_ok() {
        return Err(refuse(format!(
            "{} is in the images folder without the record of an import; move it away to import this image",
            to.display()
        )));
    }
    let sfx = attempt();
    let staging = images.join(format!(".{name}.staging-{sfx}"));
    let part = images.join(format!(".{name}.part-{sfx}"));
    let init = images.join(format!(".{name}.init-{sfx}"));
    let result = (|| {
        let mut tried = Vec::new();
        for guest in guests {
            match extract_init(guest, &init) {
                Ok(()) => break,
                Err(e) => tried.push(format!("{}: {e}", guest.display())),
            }
        }
        if tried.len() == guests.len() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "an ext4 image from a container image takes ai6529-init from the Linux guest's image, put in \
                     the images folder as {GUEST_IMAGE}; none held it ({})",
                    tried.join("; ")
                ),
            ));
        }
        let done = layers::unpack(layers, &staging, owners, limits)?;
        record.bytes = done.bytes;
        record.entries = done.entries;
        add_vm_files(&staging, &init, owners)?;
        let size = Footprint::of(&staging)?;
        make_ext4(&staging, &part, &size)?;
        publish(images, &name, &digest, "ext4", &part, record)
    })();
    let _ = remove_any(&staging);
    let _ = fs::remove_file(&init);
    let _ = fs::remove_file(&part);
    result.map(|()| name)
}

#[cfg(unix)]
fn write_record(images: &Path, name: &str, record: &OciRecord) -> io::Result<()> {
    let path = record_path(images, name);
    let tmp = images.join(format!(".{name}.oci.json.part-{}", attempt()));
    fs::write(&tmp, serde_json::to_vec_pretty(record).map_err(io::Error::other)?)?;
    fs::rename(tmp, path)
}

/// Removes a file, a link or a whole folder, without following a link.
#[cfg(unix)]
fn remove_any(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Makes `rel`, a place the sandbox mounts on, a real folder under
/// `root`. A folder the image has there stays as it is; a file or a link
/// there gives way, since nothing can be mounted on it.
#[cfg(unix)]
fn ensure_dir(root: &Path, rel: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join(rel);
    match fs::symlink_metadata(&path) {
        Ok(m) if m.is_dir() => return Ok(()),
        Ok(_) => fs::remove_file(&path)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    fs::create_dir(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(mode))
}

/// Copies `ai6529-init` out of the guest's image with `debugfs`, and checks
/// that what came is an ELF file. debugfs answers 0 even when the dump
/// fails, so the file itself is the answer.
#[cfg(unix)]
fn extract_init(guest: &Path, out: &Path) -> io::Result<()> {
    if !guest.is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no such image"));
    }
    let _ = fs::remove_file(out);
    // debugfs splits its request at spaces, so the output is named
    // relative to a working folder.
    let (dir, file) = match (out.parent(), out.file_name()) {
        (Some(d), Some(f)) => (d, f.to_string_lossy().into_owned()),
        _ => return Err(refuse(format!("{} names no file", out.display()))),
    };
    if file.contains(char::is_whitespace) || file.contains('"') {
        return Err(refuse(format!("{file:?} can't go through debugfs's request")));
    }
    let request = format!("dump {GUEST_INIT} {file}");
    let run = std::process::Command::new("debugfs")
        .current_dir(dir)
        .arg("-R")
        .arg(&request)
        .arg(std::path::absolute(guest)?)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| io::Error::new(e.kind(), format!("debugfs, which copies ai6529-init out of the guest: {e}")))?;
    let head = fs::read(out).ok().map(|b| b.get(..4).map(<[u8]>::to_vec).unwrap_or_default());
    if head.as_deref() != Some(b"\x7fELF") {
        return Err(io::Error::other(format!(
            "debugfs didn't copy {GUEST_INIT} out of {}: {}",
            guest.display(),
            String::from_utf8_lossy(&run.stderr).trim()
        )));
    }
    Ok(())
}

/// The folders `ai6529-init` mounts on before it has a writable root, and
/// `ai6529-init` at [`VM_INIT`], where the kernel looks for it. `/sbin`
/// may be a link into `/usr`, so the path is followed inside the root.
#[cfg(unix)]
fn add_vm_files(root: &Path, init: &Path, owners: bool) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for (dir, mode) in [("dev", 0o755), ("proc", 0o555), ("sys", 0o555), ("run", 0o755), ("tmp", 0o1777)] {
        ensure_dir(root, Path::new(dir), mode)?;
    }
    ensure_dir(root, Path::new(crate::WORKSPACE.trim_start_matches('/')), 0o755)?;
    let at = resolve_in_root(root, VM_INIT)?;
    let path = root.join(&at);
    remove_any(&path)?;
    fs::copy(init, &path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
    // Root's, as every system file is; mkfs.ext4 copies owners.
    if owners {
        std::os::unix::fs::chown(&path, Some(0), Some(0))?;
    }
    Ok(())
}

/// Where `path`, absolute inside the image, lands when its links are
/// followed inside `root`, as the VM's kernel follows them: an absolute
/// link starts again at `root`, and `..` stops there. Folders on the way
/// that are missing are made, and a link in the last place is not
/// followed. Returns the path relative to `root`; every folder on it is a
/// real folder.
#[cfg(unix)]
pub(crate) fn resolve_in_root(root: &Path, path: &str) -> io::Result<PathBuf> {
    let mut todo: Vec<std::ffi::OsString> =
        Path::new(path).components().rev().filter_map(name_of).map(|c| c.to_os_string()).collect();
    let mut at: Vec<std::ffi::OsString> = Vec::new();
    let mut links = 0;
    while let Some(part) = todo.pop() {
        if part == ".." {
            at.pop();
            continue;
        }
        let mut next = at.clone();
        next.push(part.clone());
        let full: PathBuf = std::iter::once(root.as_os_str().to_os_string()).chain(next.iter().cloned()).collect();
        match fs::symlink_metadata(&full) {
            // A link in the last place is the file itself, which the
            // import replaces; following it would replace its target.
            Ok(m) if m.file_type().is_symlink() && !todo.is_empty() => {
                links += 1;
                if links > 40 {
                    return Err(refuse(format!("{path} passes more than 40 links in the image")));
                }
                let target = fs::read_link(&full)?;
                if target.is_absolute() {
                    at.clear();
                }
                for c in target.components().rev() {
                    match c {
                        Component::ParentDir => todo.push("..".into()),
                        Component::Normal(n) => todo.push(n.to_os_string()),
                        _ => {}
                    }
                }
            }
            Ok(m) if m.is_dir() || todo.is_empty() => at = next,
            Ok(_) => return Err(refuse(format!("{path} passes a file in the image, {}", full.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if !todo.is_empty() {
                    fs::create_dir(&full)?;
                }
                at = next;
            }
            Err(e) => return Err(e),
        }
    }
    if at.is_empty() {
        return Err(refuse(format!("{path} is the image's root")));
    }
    Ok(at.iter().collect())
}

#[cfg(unix)]
fn name_of(c: Component<'_>) -> Option<&std::ffi::OsStr> {
    match c {
        Component::Normal(n) => Some(n),
        Component::ParentDir => Some(std::ffi::OsStr::new("..")),
        _ => None,
    }
}

/// What an ext4 file needs to hold a folder: its blocks, at 4 KiB, and
/// its inodes.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Footprint {
    pub bytes: u64,
    pub inodes: u64,
}

#[cfg(unix)]
impl Footprint {
    fn of(root: &Path) -> io::Result<Footprint> {
        let mut f = Footprint { bytes: 4096, inodes: 1 };
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let m = fs::symlink_metadata(entry.path())?;
                f.inodes += 1;
                f.bytes += m.len().div_ceil(4096).max(1) * 4096;
                if m.is_dir() {
                    stack.push(entry.path());
                }
            }
        }
        Ok(f)
    }

    /// The file's size in MiB and its inodes: a quarter more than the
    /// files take, and 64 MiB and 4,096 inodes for ext4's own.
    pub fn sized(&self) -> (u64, u64) {
        let mib = (self.bytes.saturating_mul(5) / 4) / (1 << 20) + 64;
        let inodes = self.inodes.saturating_mul(5) / 4 + 4096;
        (mib, inodes)
    }
}

/// `mkfs.ext4 -d`, which copies the folder's files with their owners,
/// modes and times into a new file system, and needs no root to make it.
#[cfg(unix)]
fn make_ext4(dir: &Path, out: &Path, size: &Footprint) -> io::Result<()> {
    let (mib, inodes) = size.sized();
    let run = std::process::Command::new("mkfs.ext4")
        .args(["-q", "-F", "-t", "ext4", "-O", "^has_journal", "-m", "0", "-L", "ai6529-root"])
        .arg("-N")
        .arg(inodes.to_string())
        .args(["-E", "root_owner=0:0", "-d"])
        .arg(dir)
        .arg(out)
        .arg(format!("{mib}M"))
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| io::Error::new(e.kind(), format!("mkfs.ext4: {e}")))?;
    if !run.status.success() {
        return Err(io::Error::other(format!(
            "mkfs.ext4 couldn't make the image: {}",
            String::from_utf8_lossy(&run.stderr).trim()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
