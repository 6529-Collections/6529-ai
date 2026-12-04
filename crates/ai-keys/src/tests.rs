//! The copies of the validator's files: each one is recorded, and none
//! changed since.

use std::collections::BTreeSet;
use std::path::Path;

/// This crate's files that copy nothing: they need no row.
const OWN: [&str; 4] = [
    "crates/ai-keys/src/lib.rs",
    "crates/ai-keys/src/serving.rs",
    "crates/ai-keys/src/tests.rs",
    "crates/ai-keys/src/ecdsa.rs",
];

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Checks a table of copies, as `crates/ai-web` and this crate keep them:
/// each row's file has the SHA-256 the row gives; an unchanged copy has
/// its source's; a changed one says what changed. Returns the files listed.
pub(crate) fn check_copies(root: &Path, table: &str) -> BTreeSet<String> {
    let mut listed = BTreeSet::new();
    for line in table.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 7, "copied.tsv: {line}");
        let (file, commit, source, source_sha, sha, change) = (cols[0], cols[2], cols[3], cols[4], cols[5], cols[6]);
        assert_eq!(commit.len(), 40, "copied.tsv: {file}: the commit is a full SHA-1");
        assert!(!source.is_empty() && source_sha.len() == 64, "copied.tsv: {file}: the source and its SHA-256");
        let bytes = std::fs::read(root.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        assert_eq!(
            sha256_hex(&bytes),
            sha,
            "{file} differs from its row in copied.tsv. Say what changed in its row, with the new SHA-256, or \
             change it in the validator first and copy it again"
        );
        match change {
            "unchanged" => assert_eq!(source_sha, sha, "{file}: a copy marked unchanged has its source's SHA-256"),
            c => assert!(
                c.starts_with("modified: ") && c.len() > "modified: ".len() + 10,
                "{file}: a changed copy says \"modified: \" and what changed, not {c:?}"
            ),
        }
        listed.insert(file.to_string());
    }
    listed
}

/// The workspace's root: the table names files from there, in this crate
/// and in the others that copy the validator's Rust code.
fn workspace() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

#[test]
fn every_copy_is_recorded_and_unchanged_since() {
    let root = workspace();
    let table = std::fs::read_to_string(root.join("crates/ai-keys/copied.tsv")).expect("copied.tsv");
    let listed = check_copies(&root, &table);
    let mut files: Vec<String> = std::fs::read_dir(root.join("crates/ai-keys/src"))
        .expect("src/")
        .flatten()
        .map(|e| format!("crates/ai-keys/src/{}", e.file_name().to_string_lossy()))
        .collect();
    files.sort();
    for f in files {
        assert!(
            listed.contains(&f) || OWN.contains(&f.as_str()),
            "{f} has no row in copied.tsv and isn't listed as this crate's own"
        );
    }
    for other in ["crates/ai-api/src/session.rs", "crates/ai-api/src/login.rs", "crates/ai-cli/src/open.rs"] {
        assert!(listed.contains(other), "{other} has no row in copied.tsv");
    }
}

#[test]
fn a_changed_copy_is_caught() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sha = sha256_hex(&std::fs::read(root.join("src/hex.rs")).unwrap());
    let commit = "0".repeat(40);
    let good =
        format!("src/hex.rs\tr\t{commit}\ts\t{}\t{sha}\tmodified: encode calls this crate's hex", "1".repeat(64));
    assert!(check_copies(root, &good).contains("src/hex.rs"));
    let edited = good.replace(&sha, &"2".repeat(64));
    assert!(std::panic::catch_unwind(|| check_copies(root, &edited)).is_err(), "an edit not in the table");
    let quiet = format!("src/hex.rs\tr\t{commit}\ts\t{}\t{sha}\tunchanged", "1".repeat(64));
    assert!(std::panic::catch_unwind(|| check_copies(root, &quiet)).is_err(), "a change said to be none");
    let vague = format!("src/hex.rs\tr\t{commit}\ts\t{}\t{sha}\tmodified", "1".repeat(64));
    assert!(std::panic::catch_unwind(|| check_copies(root, &vague)).is_err(), "a change that says nothing");
}
