//! ABI words and tagged hashes.
//!
//! `H(name, f1, ..., fk) = keccak256(abi.encode(TAG(name), f1, ..., fk))`
//! with `TAG(name) = keccak256(ASCII name)`. Every field is one 32-byte word
//! except `address[]`, the only dynamic type these hashes use, which
//! `abi.encode` places in the tail behind an offset word.
//!
//! Copied from the 6529 validator (Apache-2.0) and changed for 6529 AI.
//! `crates/ai-keys/copied.tsv` names the source file and commit, and what
//! changed.

use crate::{keccak256, Address, B32};

/// `TAG(name) = keccak256(ASCII name)`.
pub fn tag(name: &str) -> B32 {
    assert!(name.is_ascii(), "tags are ASCII");
    keccak256(name.as_bytes())
}

enum Field {
    Word(B32),
    Addresses(Vec<Address>),
}

/// Builder for `abi.encode(TAG(name), fields...)` and its hash.
pub struct Abi {
    fields: Vec<Field>,
}

impl Abi {
    /// Start `H(name, ...)`: the first word is `TAG(name)`.
    pub fn tagged(name: &str) -> Self {
        Abi { fields: vec![Field::Word(tag(name))] }
    }

    /// Start a plain `abi.encode(...)` with no tag.
    pub fn plain() -> Self {
        Abi { fields: Vec::new() }
    }

    pub fn bytes32(mut self, v: &B32) -> Self {
        self.fields.push(Field::Word(*v));
        self
    }

    /// An unsigned integer of any declared width up to 64 bits, as one word.
    pub fn uint(mut self, v: u64) -> Self {
        self.fields.push(Field::Word(word_u128(v as u128)));
        self
    }

    pub fn uint128(mut self, v: u128) -> Self {
        self.fields.push(Field::Word(word_u128(v)));
        self
    }

    /// A `uint256` given as 32 big-endian bytes.
    pub fn uint256(mut self, be: &B32) -> Self {
        self.fields.push(Field::Word(*be));
        self
    }

    pub fn boolean(mut self, v: bool) -> Self {
        self.fields.push(Field::Word(word_u128(v as u128)));
        self
    }

    pub fn address(mut self, a: &Address) -> Self {
        self.fields.push(Field::Word(word_address(a)));
        self
    }

    /// `address[]`, encoded in the tail.
    pub fn addresses(mut self, v: &[Address]) -> Self {
        self.fields.push(Field::Addresses(v.to_vec()));
        self
    }

    /// The `abi.encode` bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut head = Vec::with_capacity(32 * self.fields.len());
        let mut tail = Vec::new();
        let head_len = 32 * self.fields.len() as u128;
        for f in &self.fields {
            match f {
                Field::Word(w) => head.extend_from_slice(w),
                Field::Addresses(v) => {
                    head.extend_from_slice(&word_u128(head_len + tail.len() as u128));
                    tail.extend_from_slice(&word_u128(v.len() as u128));
                    for a in v {
                        tail.extend_from_slice(&word_address(a));
                    }
                }
            }
        }
        head.extend_from_slice(&tail);
        head
    }

    /// `keccak256` of the encoding.
    pub fn hash(&self) -> B32 {
        keccak256(&self.encode())
    }
}

/// One ABI word holding an unsigned integer.
pub fn word_u128(v: u128) -> B32 {
    let mut w = [0u8; 32];
    w[16..].copy_from_slice(&v.to_be_bytes());
    w
}

/// One ABI word holding an address (12 zero bytes, then the address).
pub fn word_address(a: &Address) -> B32 {
    let mut w = [0u8; 32];
    w[12..].copy_from_slice(&a.0);
    w
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hex32, parse32};

    #[test]
    fn known_tags() {
        assert_eq!(
            hex32(&tag("6529.MerkleNode.v1")),
            "0x43332606081b0acd6a569fa4ba32297773ae067c609ddc4d24cad45c4d97fe94"
        );
        assert_eq!(
            hex32(&tag("6529.TdhWalletLeaf.v1")),
            "0x3ef30cf9989b2acc9dd89d0061d0f8395d5ee0dc2d6b7e3bf34e72cd691a9d7e"
        );
        assert_eq!(
            tag("6529.DecisionMessage.v1"),
            parse32("0x711e179936ff876fd0e97cdf7eaa37db530d64429790398044d5ecf13b333c35").unwrap()
        );
    }

    #[test]
    fn dynamic_array_layout() {
        let a = Address([0x11; 20]);
        let enc = Abi::tagged("x").addresses(&[a, a]).encode();
        // tag word, offset word (64), length word (2), two address words.
        assert_eq!(enc.len(), 5 * 32);
        assert_eq!(enc[32..64], word_u128(64));
        assert_eq!(enc[64..96], word_u128(2));
    }
}
