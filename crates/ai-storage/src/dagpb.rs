//! A small reader and writer for dag-pb, the block format UnixFS uses for
//! files' and directories' inner nodes.
//!
//! The format is two protobuf messages:
//!
//! ```text
//! message PBLink { optional bytes Hash = 1; optional string Name = 2; optional uint64 Tsize = 3; }
//! message PBNode { repeated PBLink Links = 2; optional bytes Data = 1; }
//! ```
//!
//! Only the links matter here, because the proof of holding walks them. The
//! reader follows the dag-pb specification's strict rules (links before
//! data, fields in order, nothing unknown), so two parties walking the same
//! block always see the same links, and a block other IPFS software would
//! refuse is refused here too.

use std::fmt;

use cid::Cid;

/// One link of a dag-pb node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PbLink {
    pub cid: Cid,
    pub name: Option<String>,
    /// The size the creator declared for everything under the link. It is
    /// not checked by anything, so it is only an estimate.
    pub tsize: Option<u64>,
}

/// A decoded dag-pb node.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PbNode {
    pub links: Vec<PbLink>,
    pub data: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DagPbError(String);

impl fmt::Display for DagPbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid dag-pb block: {}", self.0)
    }
}

impl std::error::Error for DagPbError {}

fn err<T>(msg: impl Into<String>) -> Result<T, DagPbError> {
    Err(DagPbError(msg.into()))
}

const WIRE_VARINT: u64 = 0;
const WIRE_BYTES: u64 = 2;

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn done(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn varint(&mut self) -> Result<u64, DagPbError> {
        let mut value: u64 = 0;
        for i in 0..10 {
            let Some(&b) = self.bytes.get(self.pos) else {
                return err("varint runs past the end");
            };
            self.pos += 1;
            // The tenth byte may only carry the top bit of a u64.
            if i == 9 && b > 1 {
                return err("varint overflows 64 bits");
            }
            value |= u64::from(b & 0x7f) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        err("varint longer than 10 bytes")
    }

    fn key(&mut self) -> Result<(u64, u64), DagPbError> {
        let key = self.varint()?;
        Ok((key >> 3, key & 7))
    }

    fn bytes(&mut self) -> Result<&'a [u8], DagPbError> {
        let len = self.varint()?;
        let len = usize::try_from(len).or_else(|_| err("length does not fit in memory"))?;
        let end = self.pos.checked_add(len).filter(|&e| e <= self.bytes.len());
        let Some(end) = end else {
            return err("length runs past the end");
        };
        let out = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(out)
    }
}

/// Decodes a dag-pb block.
pub fn decode(bytes: &[u8]) -> Result<PbNode, DagPbError> {
    let mut r = Reader { bytes, pos: 0 };
    let mut node = PbNode::default();
    while !r.done() {
        let (field, wire) = r.key()?;
        match (field, wire) {
            (2, WIRE_BYTES) => {
                if node.data.is_some() {
                    return err("a link after the data");
                }
                node.links.push(decode_link(r.bytes()?)?);
            }
            (1, WIRE_BYTES) => {
                if node.data.is_some() {
                    return err("data appears twice");
                }
                node.data = Some(r.bytes()?.to_vec());
            }
            _ => return err(format!("unexpected field {field} with wire type {wire} in PBNode")),
        }
    }
    Ok(node)
}

fn decode_link(bytes: &[u8]) -> Result<PbLink, DagPbError> {
    let mut r = Reader { bytes, pos: 0 };
    let mut cid = None;
    let mut name = None;
    let mut tsize = None;
    let mut last_field = 0;
    while !r.done() {
        let (field, wire) = r.key()?;
        if field <= last_field {
            return err("PBLink fields out of order or repeated");
        }
        last_field = field;
        match (field, wire) {
            (1, WIRE_BYTES) => {
                let raw = r.bytes()?;
                let parsed = Cid::try_from(raw).or_else(|e| err(format!("link hash is not a CID: {e}")))?;
                cid = Some(parsed);
            }
            (2, WIRE_BYTES) => {
                let raw = r.bytes()?.to_vec();
                name = Some(String::from_utf8(raw).or_else(|_| err("link name is not UTF-8"))?);
            }
            (3, WIRE_VARINT) => tsize = Some(r.varint()?),
            _ => return err(format!("unexpected field {field} with wire type {wire} in PBLink")),
        }
    }
    let Some(cid) = cid else {
        return err("a link without a hash");
    };
    Ok(PbLink { cid, name, tsize })
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn put_bytes(out: &mut Vec<u8>, field: u64, bytes: &[u8]) {
    put_varint(out, (field << 3) | WIRE_BYTES);
    put_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

/// Encodes a dag-pb node in the canonical order the specification asks for,
/// so the bytes, and so the CID, match what Kubo writes for the same node.
pub fn encode(node: &PbNode) -> Vec<u8> {
    let mut out = Vec::new();
    for link in &node.links {
        let mut l = Vec::new();
        put_bytes(&mut l, 1, &link.cid.to_bytes());
        if let Some(name) = &link.name {
            put_bytes(&mut l, 2, name.as_bytes());
        }
        if let Some(tsize) = link.tsize {
            put_varint(&mut l, 3 << 3);
            put_varint(&mut l, tsize);
        }
        put_bytes(&mut out, 2, &l);
    }
    if let Some(data) = &node.data {
        put_bytes(&mut out, 1, data);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proof::{cid_for, DAG_PB, RAW};

    #[test]
    fn known_unixfs_blocks_hash_to_their_published_cids() {
        // The empty UnixFS directory, which every IPFS implementation knows.
        let empty_dir = PbNode { links: vec![], data: Some(vec![0x08, 0x01]) };
        let bytes = encode(&empty_dir);
        assert_eq!(bytes, [0x0a, 0x02, 0x08, 0x01]);
        let v0 = Cid::new_v0(*cid_for(DAG_PB, &bytes).hash()).unwrap();
        assert_eq!(v0.to_string(), "QmUNLLsPACCz1vLxQVkXqqLX5R1X345qqfHbsf67hvA3Nn");
        assert_eq!(decode(&bytes).unwrap(), empty_dir);

        // A raw leaf holding nothing, as CIDv1.
        assert_eq!(cid_for(RAW, b"").to_string(), "bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku");
    }

    #[test]
    fn links_round_trip_in_order() {
        let a = cid_for(RAW, b"a");
        let b = cid_for(RAW, b"b");
        let node = PbNode {
            links: vec![
                PbLink { cid: a, name: Some("first".into()), tsize: Some(1) },
                PbLink { cid: b, name: None, tsize: None },
            ],
            data: Some(vec![8, 2]),
        };
        let back = decode(&encode(&node)).unwrap();
        assert_eq!(back, node);
    }

    #[test]
    fn refuses_malformed_blocks() {
        let a = cid_for(RAW, b"a");
        let with_link = encode(&PbNode { links: vec![PbLink { cid: a, name: None, tsize: None }], data: None });

        // Data before a link.
        let mut data_first = vec![0x0a, 0x00];
        data_first.extend_from_slice(&with_link);
        assert!(decode(&data_first).is_err());

        // An unknown field.
        assert!(decode(&[0x18, 0x01]).is_err());

        // A length past the end.
        assert!(decode(&[0x0a, 0x05, 0x01]).is_err());

        // A link whose hash is not a CID.
        let mut bad_link = Vec::new();
        put_bytes(&mut bad_link, 1, &[0xff, 0xff]);
        let mut node = Vec::new();
        put_bytes(&mut node, 2, &bad_link);
        assert!(decode(&node).is_err());

        // A link without a hash.
        let mut nameless = Vec::new();
        put_bytes(&mut nameless, 2, b"x");
        let mut node = Vec::new();
        put_bytes(&mut node, 2, &nameless);
        assert!(decode(&node).is_err());
    }
}
