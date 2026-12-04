//! The chain's list tree, as the canonical encodings' 3.3 defines it and
//! part B uses it: leaves are tagged hashes, a node is
//! `H("6529.MerkleNode.v1", left, right)`, an odd last node is promoted to
//! the next level, and a root binds the leaf count:
//!
//! ```text
//! ROOT(rootClass, L) = H(rootClass, uint64 len(L), bytes32 TOP(L))
//! ```
//!
//! A path is the siblings from the leaf up. A promoted node takes no
//! sibling at its level, so the index and the count fix a path's length,
//! and [`verify`] refuses a path of any other length.

use ai_keys::abi::Abi;
use ai_keys::B32;

/// The root class of a key's receipts for one hour.
pub const HOUR_RECEIPTS: &str = "6529.AI.HourReceipts.v1";
/// The root class of a batch of hourly leaves, namespace 1.
pub const HOUR_BATCH: &str = "6529.AI.HourBatch.v1";

/// A receipt's leaf in its key's hourly tree: `H("6529.AI.ReceiptLeaf.v2",
/// receiptDigest)`. It binds the digest alone, so a receipt signed twice is
/// one leaf.
pub fn receipt_leaf(receipt_digest: &B32) -> B32 {
    Abi::tagged("6529.AI.ReceiptLeaf.v2").bytes32(receipt_digest).hash()
}

/// An hourly leaf's leaf in a batch: `H("6529.AI.HourLeaf.v2", leafDigest)`.
pub fn hour_leaf(leaf_digest: &B32) -> B32 {
    Abi::tagged("6529.AI.HourLeaf.v2").bytes32(leaf_digest).hash()
}

fn node(l: &B32, r: &B32) -> B32 {
    Abi::tagged("6529.MerkleNode.v1").bytes32(l).bytes32(r).hash()
}

fn next_level(level: &[B32]) -> Vec<B32> {
    let mut out: Vec<B32> = level.chunks_exact(2).map(|p| node(&p[0], &p[1])).collect();
    if level.len() % 2 == 1 {
        out.push(level[level.len() - 1]);
    }
    out
}

/// `TOP(L)`: zero for no leaves.
pub fn top(leaves: &[B32]) -> B32 {
    if leaves.is_empty() {
        return [0; 32];
    }
    let mut level = leaves.to_vec();
    while level.len() > 1 {
        level = next_level(&level);
    }
    level[0]
}

/// `ROOT(class, L)` from the leaf count and `TOP(L)`.
pub fn root_of(class: &str, count: u64, top: &B32) -> B32 {
    Abi::tagged(class).uint(count).bytes32(top).hash()
}

/// `ROOT(class, L)`.
pub fn root(class: &str, leaves: &[B32]) -> B32 {
    root_of(class, leaves.len() as u64, &top(leaves))
}

/// The path of leaf `index`: its siblings from the bottom up. Empty for an
/// index past the end.
pub fn path(leaves: &[B32], index: usize) -> Vec<B32> {
    let mut sib = Vec::new();
    if index >= leaves.len() {
        return sib;
    }
    let mut level = leaves.to_vec();
    let mut i = index;
    while level.len() > 1 {
        if i % 2 == 1 {
            sib.push(level[i - 1]);
        } else if i + 1 < level.len() {
            sib.push(level[i + 1]);
        }
        level = next_level(&level);
        i /= 2;
    }
    sib
}

/// Every level of the tree, the leaves first and the top last, so a path
/// is read off it without hashing ([`path_in`]).
pub fn levels(leaves: &[B32]) -> Vec<Vec<B32>> {
    let mut out = vec![leaves.to_vec()];
    while out.last().is_some_and(|l| l.len() > 1) {
        let next = next_level(out.last().map(Vec::as_slice).unwrap_or_default());
        out.push(next);
    }
    out
}

/// The path of leaf `index`, from [`levels`]. Empty for an index past the
/// end.
pub fn path_in(levels: &[Vec<B32>], index: usize) -> Vec<B32> {
    let mut sib = Vec::new();
    if levels.first().is_none_or(|l| index >= l.len()) {
        return sib;
    }
    let mut i = index;
    for level in levels.iter().take_while(|l| l.len() > 1) {
        if i % 2 == 1 {
            sib.push(level[i - 1]);
        } else if i + 1 < level.len() {
            sib.push(level[i + 1]);
        }
        i /= 2;
    }
    sib
}

/// How many siblings the path of leaf `index` of `count` has.
pub fn path_length(index: u64, count: u64) -> usize {
    let (mut i, mut last, mut k) = (index, count.saturating_sub(1), 0usize);
    while last > 0 {
        if i % 2 == 1 || i < last {
            k += 1;
        }
        i >>= 1;
        last >>= 1;
    }
    k
}

/// The top that `leaf` at `index` of `count` reaches with `siblings`, or
/// None when the index is past the end or the path's length is not the one
/// the index and the count give.
pub fn verify(leaf: &B32, index: u64, count: u64, siblings: &[B32]) -> Option<B32> {
    if index >= count {
        return None;
    }
    let (mut h, mut i, mut last, mut k) = (*leaf, index, count - 1, 0usize);
    while last > 0 {
        if i % 2 == 1 {
            h = node(siblings.get(k)?, &h);
            k += 1;
        } else if i < last {
            h = node(&h, siblings.get(k)?);
            k += 1;
        }
        i >>= 1;
        last >>= 1;
    }
    (k == siblings.len()).then_some(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaves(n: usize) -> Vec<B32> {
        (0..n).map(|i| receipt_leaf(&[i as u8; 32])).collect()
    }

    /// The top, built level by level, against a direct recursive split at
    /// the largest power of two below the count, for 1 to 40 leaves; and
    /// every path checks, with the length the index and count give.
    #[test]
    fn every_path_of_1_to_40_leaves_checks() {
        fn direct(l: &[B32]) -> B32 {
            if l.len() == 1 {
                return l[0];
            }
            let mut k = 1;
            while k * 2 < l.len() {
                k *= 2;
            }
            node(&direct(&l[..k]), &direct(&l[k..]))
        }
        for n in 1..=40 {
            let l = leaves(n);
            assert_eq!(top(&l), direct(&l), "{n} leaves");
            let lv = levels(&l);
            assert_eq!(lv.last().unwrap()[0], top(&l), "{n} leaves: the last level is the top");
            for (i, leaf) in l.iter().enumerate() {
                let p = path(&l, i);
                assert_eq!(path_in(&lv, i), p, "{n} leaves, index {i}: from the levels");
                assert_eq!(p.len(), path_length(i as u64, n as u64), "{n} leaves, index {i}");
                assert_eq!(verify(leaf, i as u64, n as u64, &p), Some(top(&l)), "{n} leaves, index {i}");
                let mut longer = p.clone();
                longer.push([0; 32]);
                assert_eq!(verify(leaf, i as u64, n as u64, &longer), None, "a sibling left over");
                if !p.is_empty() {
                    assert_eq!(verify(leaf, i as u64, n as u64, &p[..p.len() - 1]), None, "a sibling short");
                }
            }
            assert_eq!(verify(&l[0], n as u64, n as u64, &[]), None, "an index past the end");
        }
        assert_eq!(top(&[]), [0; 32]);
        assert_ne!(root(HOUR_RECEIPTS, &leaves(2)), root(HOUR_BATCH, &leaves(2)), "the class is bound");
    }
}
