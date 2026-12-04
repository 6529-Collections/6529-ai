//! The copies of the 6529 validator's code in this crate: each one is
//! recorded in copied.tsv, and none changed since.

use std::path::Path;

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn every_copy_is_recorded_and_unchanged_since() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let table = std::fs::read_to_string(root.join("crates/ai-net/copied.tsv")).expect("copied.tsv");
    let mut rows = 0;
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
            "{file} differs from its row in copied.tsv. Say what changed in its row, with the new SHA-256"
        );
        match change {
            "unchanged" => assert_eq!(source_sha, sha, "{file}: a copy marked unchanged has its source's SHA-256"),
            c => assert!(
                c.starts_with("modified: ") && c.len() > "modified: ".len() + 10,
                "{file}: a changed copy says \"modified: \" and what changed, not {c:?}"
            ),
        }
        rows += 1;
    }
    assert!(rows >= 1, "copied.tsv lists onion.rs");
}
