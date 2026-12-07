//! UnixFS directories built here, block by block: a dag-pb node whose
//! links name each entry, with the UnixFS data of a directory. Kubo's
//! `add` takes one file at a time, so a folder of files added one by one
//! becomes a directory by putting this node with
//! [`crate::rpc::KuboClient::block_put_dag_pb`].
//!
//! The node is the one `ipfs add -r` writes for the same entries: links
//! sorted by name, each with its CID and the cumulative size under it, and
//! `Data` holding the UnixFS message `Type: Directory`. Directories past
//! one block's size (sharded HAMT directories) are not built.

use cid::Cid;

use crate::dagpb::{encode, PbLink, PbNode};
use crate::proof::{cid_for, DAG_PB};

/// The UnixFS `Data` of a plain directory: field 1, `Type`, varint 1.
pub const DIRECTORY_DATA: [u8; 2] = [0x08, 0x01];
/// The most entries one directory node holds here.
pub const MAX_ENTRIES: usize = 1024;
/// The largest block Kubo takes by default, which a directory must fit.
pub const MAX_BLOCK: usize = 1 << 20;

/// One entry of a directory: its name, its CID and the cumulative size of
/// everything under it, which the parent adds to its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub cid: Cid,
    pub size: u64,
}

/// A directory's block, its CID and its cumulative size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Directory {
    pub block: Vec<u8>,
    pub cid: Cid,
    pub size: u64,
}

/// Builds the directory holding `entries`.
///
/// # Errors
///
/// An empty name, one with a slash or a NUL, one of "." or "..", a name
/// given twice, more than [`MAX_ENTRIES`] entries, or a block past
/// [`MAX_BLOCK`].
pub fn directory(mut entries: Vec<Entry>) -> Result<Directory, String> {
    if entries.len() > MAX_ENTRIES {
        return Err(format!("{} entries, over the {MAX_ENTRIES} one directory holds", entries.len()));
    }
    for e in &entries {
        if e.name.is_empty() || e.name == "." || e.name == ".." || e.name.contains(['/', '\0']) {
            return Err(format!("{:?} is not a name one directory entry takes", e.name));
        }
    }
    // UnixFS sorts a directory's links by their names' bytes.
    entries.sort_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));
    if entries.windows(2).any(|w| w[0].name == w[1].name) {
        return Err("a name is given twice".into());
    }
    let node = PbNode {
        links: entries.iter().map(|e| PbLink { cid: e.cid, name: Some(e.name.clone()), tsize: Some(e.size) }).collect(),
        data: Some(DIRECTORY_DATA.to_vec()),
    };
    let block = encode(&node);
    if block.len() > MAX_BLOCK {
        return Err(format!("the directory's block is {} bytes, over {MAX_BLOCK}", block.len()));
    }
    let size = entries.iter().fold(block.len() as u64, |n, e| n.saturating_add(e.size));
    Ok(Directory { cid: cid_for(DAG_PB, &block), block, size })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dagpb::decode;
    use crate::proof::RAW;

    fn file(name: &str, bytes: &[u8]) -> Entry {
        Entry { name: name.into(), cid: cid_for(RAW, bytes), size: bytes.len() as u64 }
    }

    #[test]
    fn a_directory_sorts_its_links_and_adds_their_sizes() {
        let d = directory(vec![file("b.md", b"bee"), file("a.json", b"{}")]).unwrap();
        let node = decode(&d.block).unwrap();
        let names: Vec<_> = node.links.iter().map(|l| l.name.clone().unwrap()).collect();
        assert_eq!(names, ["a.json", "b.md"]);
        assert_eq!(node.data.as_deref(), Some(&DIRECTORY_DATA[..]));
        assert_eq!(d.size, d.block.len() as u64 + 5);
        assert_eq!(d.cid, cid_for(DAG_PB, &d.block));
        assert_eq!(d.cid.codec(), DAG_PB);
    }

    #[test]
    fn the_empty_directory_is_kubos() {
        // `ipfs object new unixfs-dir`, as CIDv1: the empty directory's CID.
        let d = directory(Vec::new()).unwrap();
        assert_eq!(d.block, DIRECTORY_DATA_BLOCK);
        assert_eq!(d.cid.to_string(), "bafybeiczsscdsbs7ffqz55asqdf3smv6klcw3gofszvwlyarci47bgf354");
    }

    /// The empty directory's block: field 1 (`Data`), 2 bytes, `08 01`.
    const DIRECTORY_DATA_BLOCK: [u8; 4] = [0x0a, 0x02, 0x08, 0x01];

    #[test]
    fn bad_names_and_repeats_are_refused() {
        for bad in ["", ".", "..", "a/b", "nul\0"] {
            assert!(directory(vec![file(bad, b"x")]).is_err(), "{bad:?}");
        }
        assert!(directory(vec![file("a", b"x"), file("a", b"y")]).is_err());
        let many: Vec<Entry> = (0..=MAX_ENTRIES).map(|i| file(&format!("f{i}"), b"x")).collect();
        assert!(directory(many).is_err());
    }
}
