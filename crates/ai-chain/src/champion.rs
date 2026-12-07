//! Champions on the chain, from the stage 2 draft of 6529 AI's chain pages:
//! CHAMPION_CREATE's body, the IDs it derives, and the Champion and Store
//! records a founder-run champion reads. The chain runs none of it yet;
//! 6529 AI drafts these operations only once `/v1/ops` lists them.
//!
//! The draft gives a champion its own Ed25519 key under a principal of
//! kind 5. Founder-run champions in 6529 AI sign with an in-app wallet
//! instead, keyType 1, until validator v1 settles the formats of its
//! minimal champion rule; the bodies here are the draft's, checked against
//! its vectors (`tests/vectors.rs`).

use ai_keys::abi::Abi;
use ai_keys::eip712::{hash_struct, type_hash, word_dynamic, word_uint};
use ai_keys::{keccak256, B32};
use serde_json::{json, Value};

use crate::ce::{DecodeError, Reader, Writer};
use crate::tx::encode_type;

/// CHAMPION_CREATE's opType.
pub const CHAMPION_CREATE: u16 = 0x1101;
/// STORE_ROOT_SET's opType.
pub const STORE_ROOT_SET: u16 = 0x1134;
/// The Champion record's family.
pub const CHAMPION: u16 = 0x1401;
/// The Store record's family.
pub const STORE: u16 = 0x1423;
/// The most founders, stores and assents a body holds.
pub const MAX_FOUNDERS: usize = 8;
pub const MAX_STORES: usize = 4;
pub const MAX_ASSENTS: usize = 7;
/// A store's kinds.
pub const STORE_PUBLIC: u8 = 1;
pub const STORE_ENCRYPTED: u8 = 2;
/// The least time between two roots of one store, ms.
pub const STORE_GAP_MS: u64 = 3_600_000;
/// The longest CID a record holds.
pub const MAX_CID_BYTES: usize = 64;

/// One knowledge store a champion declares: its index, its kind and the
/// keccak256 of its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreDecl {
    pub index: u8,
    pub kind: u8,
    pub name_hash: B32,
}

/// A founder's assent: an index into the founders, and its wallet's
/// signature over the founding message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assent {
    pub founder: u8,
    pub signature: Vec<u8>,
}

/// CHAMPION_CREATE's body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChampionCreate {
    pub salt: B32,
    pub founders: Vec<B32>,
    pub founder_key: B32,
    pub charter_hash: B32,
    pub charter_cid: Vec<u8>,
    pub daily_out_cap: u128,
    pub stores: Vec<StoreDecl>,
    pub assents: Vec<Assent>,
}

pub(crate) const CHAMPION_CREATE_MEMBERS: &[(&str, &str)] = &[
    ("bytes32", "salt"),
    ("bytes32[]", "founders"),
    ("bytes32", "founderKey"),
    ("bytes32", "charterHash"),
    ("bytes", "charterCid"),
    ("uint128", "dailyOutCap"),
    ("StoreDecl[]", "stores"),
    ("Assent[]", "assents"),
];
pub(crate) const STORE_DECL_MEMBERS: &[(&str, &str)] =
    &[("uint8", "index"), ("uint8", "kind"), ("bytes32", "nameHash")];
pub(crate) const ASSENT_MEMBERS: &[(&str, &str)] = &[("uint8", "founder"), ("bytes", "signature")];

fn hx(b: &[u8]) -> String {
    ai_keys::hex::encode0x(b)
}

impl StoreDecl {
    fn hash(&self) -> B32 {
        let th = type_hash(&encode_type("StoreDecl", &[("StoreDecl", STORE_DECL_MEMBERS)]));
        hash_struct(&th, &[word_uint(self.index.into()), word_uint(self.kind.into()), self.name_hash])
    }
}

impl Assent {
    fn hash(&self) -> B32 {
        let th = type_hash(&encode_type("Assent", &[("Assent", ASSENT_MEMBERS)]));
        hash_struct(&th, &[word_uint(self.founder.into()), word_dynamic(&self.signature)])
    }
}

impl ChampionCreate {
    pub(crate) fn ce(&self) -> Vec<u8> {
        let mut w = Writer::new()
            .fixed(&self.salt)
            .list32(&self.founders)
            .fixed(&self.founder_key)
            .fixed(&self.charter_hash)
            .bytes(&self.charter_cid)
            .u128(self.daily_out_cap)
            .u32(u32::try_from(self.stores.len()).unwrap_or(u32::MAX));
        for s in &self.stores {
            w = w.u8(s.index).u8(s.kind).fixed(&s.name_hash);
        }
        w = w.u32(u32::try_from(self.assents.len()).unwrap_or(u32::MAX));
        for a in &self.assents {
            w = w.u8(a.founder).bytes(&a.signature);
        }
        w.finish()
    }

    pub(crate) fn words(&self) -> Vec<B32> {
        let cat = |hs: Vec<B32>| keccak256(&hs.concat());
        vec![
            self.salt,
            keccak256(&self.founders.concat()),
            self.founder_key,
            self.charter_hash,
            word_dynamic(&self.charter_cid),
            word_uint(self.daily_out_cap),
            cat(self.stores.iter().map(StoreDecl::hash).collect()),
            cat(self.assents.iter().map(Assent::hash).collect()),
        ]
    }

    pub(crate) fn json(&self) -> Value {
        json!({
            "salt": hx(&self.salt),
            "founders": self.founders.iter().map(|f| hx(f)).collect::<Vec<_>>(),
            "founderKey": hx(&self.founder_key),
            "charterHash": hx(&self.charter_hash),
            "charterCid": hx(&self.charter_cid),
            "dailyOutCap": self.daily_out_cap.to_string(),
            "stores": self.stores.iter().map(|s| json!({
                "index": s.index, "kind": s.kind, "nameHash": hx(&s.name_hash),
            })).collect::<Vec<_>>(),
            "assents": self.assents.iter().map(|a| json!({
                "founder": a.founder, "signature": hx(&a.signature),
            })).collect::<Vec<_>>(),
        })
    }

    /// What step 6 of the draft refuses, checked before a draft: the
    /// founders, the cap, the stores and the CID.
    ///
    /// # Errors
    ///
    /// The field the chain would refuse.
    pub fn check(&self) -> Result<(), String> {
        if self.founders.is_empty() || self.founders.len() > MAX_FOUNDERS {
            return Err(format!("1 to {MAX_FOUNDERS} founders"));
        }
        let mut seen = std::collections::BTreeSet::new();
        if self.founders.iter().any(|f| *f == [0; 32] || !seen.insert(*f)) {
            return Err("a founder is zero or named twice".into());
        }
        if self.charter_hash == [0; 32] || !crate::register::cid_ok(&self.charter_cid) {
            return Err("the charter's hash is zero or its CID isn't one".into());
        }
        if self.daily_out_cap == 0 {
            return Err("a daily cap above 0".into());
        }
        check_stores(&self.stores)?;
        if self.assents.len() > MAX_ASSENTS {
            return Err(format!("at most {MAX_ASSENTS} assents"));
        }
        Ok(())
    }
}

/// The stores ascending by index, each below [`MAX_STORES`], of a known
/// kind and with a name.
///
/// # Errors
///
/// The first store that breaks one of those.
pub fn check_stores(stores: &[StoreDecl]) -> Result<(), String> {
    if stores.len() > MAX_STORES {
        return Err(format!("at most {MAX_STORES} stores"));
    }
    let mut last: Option<u8> = None;
    for s in stores {
        if usize::from(s.index) >= MAX_STORES || last.is_some_and(|l| s.index <= l) {
            return Err(format!("store {}: indexes ascend, each below {MAX_STORES}", s.index));
        }
        if s.kind != STORE_PUBLIC && s.kind != STORE_ENCRYPTED {
            return Err(format!("store {}: kind 1 (public) or 2 (encrypted)", s.index));
        }
        if s.name_hash == [0; 32] {
            return Err(format!("store {}: a name", s.index));
        }
        last = Some(s.index);
    }
    Ok(())
}

/// A store's name hash: keccak256 of its name's UTF-8.
pub fn name_hash(name: &str) -> B32 {
    keccak256(name.as_bytes())
}

/// A champion's ID: `H("6529.AI.ChampionId.v1", NETWORK_ID, creator,
/// salt)`, with `creator` the founder's principal or address word.
pub fn champion_id(network_id: &B32, creator: &B32, salt: &B32) -> B32 {
    Abi::tagged("6529.AI.ChampionId.v1").bytes32(network_id).bytes32(creator).bytes32(salt).hash()
}

/// The Champion record's key: `0x1401 || championId`.
pub fn champion_key(champion: &B32) -> Vec<u8> {
    Writer::new().u16(CHAMPION).fixed(champion).finish()
}

/// The Store record's key: `0x1423 || championId || store`.
pub fn store_key(champion: &B32, store: u8) -> Vec<u8> {
    Writer::new().u16(STORE).fixed(champion).u8(store).finish()
}

/// A knowledge store's record, family 0x1423.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    pub kind: u8,
    pub name_hash: B32,
    pub version: u32,
    pub cid: Vec<u8>,
    pub size_bytes: u64,
    pub manifest_hash: B32,
    pub updated_ms: u64,
}

impl Store {
    /// The record's CE bytes.
    pub fn encode(&self) -> Vec<u8> {
        Writer::new()
            .u8(self.kind)
            .fixed(&self.name_hash)
            .u32(self.version)
            .bytes(&self.cid)
            .u64(self.size_bytes)
            .fixed(&self.manifest_hash)
            .u64(self.updated_ms)
            .finish()
    }

    /// Reads a record's value.
    ///
    /// # Errors
    ///
    /// Bytes that aren't one Store record.
    pub fn decode(value: &[u8]) -> Result<Store, DecodeError> {
        let mut r = Reader::new(value);
        let s = Store {
            kind: r.u8("kind")?,
            name_hash: r.b32("nameHash")?,
            version: r.u32("version")?,
            cid: r.bytes(MAX_CID_BYTES, "cid")?,
            size_bytes: r.u64("sizeBytes")?,
            manifest_hash: r.b32("manifestHash")?,
            updated_ms: r.u64("updatedMs")?,
        };
        r.end("Store")?;
        Ok(s)
    }

    /// The earliest block time at which the next root of this store lands.
    pub fn next_root_at(&self) -> u64 {
        if self.version == 0 {
            0
        } else {
            self.updated_ms.saturating_add(STORE_GAP_MS)
        }
    }
}

/// The parts of a Champion record a founder-run champion reads: its mode,
/// charter version and hash, daily cap and what it sent today, and its
/// freeze. The record's other fields come after them and are skipped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChampionRecord {
    pub mode: u8,
    pub version: u32,
    pub charter_hash: B32,
    pub charter_cid: Vec<u8>,
    pub founders: Vec<B32>,
    pub daily_out_cap: u128,
    pub out_day: u32,
    pub out_today: u128,
    pub frozen_since_ms: u64,
    pub clear_at_ms: u64,
}

/// The record's modes.
pub const MODE_FOUNDER_RUN: u8 = 1;
/// How long after its score returns to 0 or above a frozen champion
/// unfreezes, ms.
pub const UNFREEZE_WAIT_MS: u64 = 7 * 86_400_000;

impl ChampionRecord {
    /// Reads a Champion record's value, in the draft's field order.
    ///
    /// # Errors
    ///
    /// Bytes that aren't one Champion record.
    pub fn decode(value: &[u8]) -> Result<ChampionRecord, DecodeError> {
        let mut r = Reader::new(value);
        let mode = r.u8("mode")?;
        let version = r.u32("version")?;
        let charter_hash = r.b32("charterHash")?;
        let charter_cid = r.bytes(MAX_CID_BYTES, "charterCid")?;
        let n = r.count(MAX_FOUNDERS, "founders")?;
        let mut founders = Vec::with_capacity(n);
        for _ in 0..n {
            founders.push(r.b32("founders")?);
        }
        let _key = r.b32("key")?;
        let _term = r.u32("term")?;
        let _term_start = r.u64("termStartMs")?;
        let _roster_day = r.u32("rosterDay")?;
        let _runner = r.b32("runner")?;
        let _draw_epoch = r.u64("drawEpoch")?;
        let _redraws = r.u32("redraws")?;
        let daily_out_cap = r.u128("dailyOutCap")?;
        let out_day = r.u32("outDay")?;
        let out_today = r.u128("outToday")?;
        let frozen_since_ms = r.u64("frozenSinceMs")?;
        let clear_at_ms = r.u64("clearAtMs")?;
        r.end("Champion")?;
        Ok(ChampionRecord {
            mode,
            version,
            charter_hash,
            charter_cid,
            founders,
            daily_out_cap,
            out_day,
            out_today,
            frozen_since_ms,
            clear_at_ms,
        })
    }

    /// Whether the chain holds the champion frozen at block time `t`: a
    /// freeze began and either its score is still below zero or the 7 days
    /// since it came back haven't passed.
    pub fn frozen_at(&self, t: u64) -> bool {
        self.frozen_since_ms != 0 && (self.clear_at_ms == 0 || t < self.clear_at_ms)
    }

    /// What the champion may still send out on UTC day `day`, fees
    /// included.
    pub fn left_on(&self, day: u32) -> u128 {
        let spent = if self.out_day == day { self.out_today } else { 0 };
        self.daily_out_cap.saturating_sub(spent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decl(index: u8, kind: u8) -> StoreDecl {
        StoreDecl { index, kind, name_hash: name_hash("notes") }
    }

    #[test]
    fn stores_ascend_below_four_with_a_kind_and_a_name() {
        assert!(check_stores(&[decl(0, 1), decl(3, 2)]).is_ok());
        assert!(check_stores(&[decl(1, 1), decl(0, 1)]).is_err(), "descending");
        assert!(check_stores(&[decl(0, 1), decl(0, 1)]).is_err(), "twice");
        assert!(check_stores(&[decl(4, 1)]).is_err(), "index 4");
        assert!(check_stores(&[decl(0, 3)]).is_err(), "kind 3");
        assert!(check_stores(&[StoreDecl { index: 0, kind: 1, name_hash: [0; 32] }]).is_err(), "no name");
        assert!(check_stores(&[decl(0, 1), decl(1, 1), decl(2, 1), decl(3, 1)]).is_ok());
    }

    #[test]
    fn a_store_record_round_trips_and_waits_an_hour() {
        let s = Store {
            kind: 2,
            name_hash: [3; 32],
            version: 4,
            cid: vec![1, 0x55, 0x12, 0x20],
            size_bytes: 9,
            manifest_hash: [5; 32],
            updated_ms: 1_000,
        };
        assert_eq!(Store::decode(&s.encode()).unwrap(), s);
        assert_eq!(s.next_root_at(), 1_000 + STORE_GAP_MS);
        assert_eq!(Store { version: 0, ..s.clone() }.next_root_at(), 0, "the first root waits for nothing");
        let mut longer = s.encode();
        longer.push(0);
        assert!(Store::decode(&longer).is_err());
    }

    #[test]
    fn the_freeze_holds_until_seven_days_after_the_score_came_back() {
        let r = ChampionRecord {
            mode: MODE_FOUNDER_RUN,
            version: 1,
            charter_hash: [1; 32],
            charter_cid: Vec::new(),
            founders: vec![[2; 32]],
            daily_out_cap: 50,
            out_day: 10,
            out_today: 20,
            frozen_since_ms: 0,
            clear_at_ms: 0,
        };
        assert!(!r.frozen_at(5));
        let frozen = ChampionRecord { frozen_since_ms: 100, ..r.clone() };
        assert!(frozen.frozen_at(1_000_000_000));
        let clearing = ChampionRecord { clear_at_ms: 500, ..frozen };
        assert!(clearing.frozen_at(499));
        assert!(!clearing.frozen_at(500));
        assert_eq!(r.left_on(10), 30);
        assert_eq!(r.left_on(11), 50, "a new day starts at the full cap");
    }
}
