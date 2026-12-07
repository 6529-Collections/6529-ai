//! Founder-run champions on the chain, from 6529 AI's minimal chain page
//! for them (stage 2a): CHAMPION_CREATE, CHAMPION_UPDATE and
//! STORE_ROOT_SET, the consent a champion's wallet signs, and the
//! Champion, ChampionWallet and ChampionStore records. The chain runs none
//! of it yet; 6529 AI sends these operations only once `/v1/ops` lists
//! them, and validator v1 may renumber them, so every number is in
//! [`ids`].
//!
//! A champion is a 6529 identity with exactly one wallet, keyType 1, that
//! has signed on the chain. Its founder, another identity, marks it with
//! CHAMPION_CREATE from a bound wallet, carrying the champion wallet's
//! consent, and changes its charter hash, daily cap and pause with
//! CHAMPION_UPDATE. The champion's wallet records its stores' roots with
//! STORE_ROOT_SET. From rule version 7 no transfer credits an identity, so
//! a champion's money is at its wallet's address.

use ai_keys::eip712::{digest, hash_struct, type_hash, word_uint};
use ai_keys::B32;
use serde_json::{json, Value};

use crate::ce::{DecodeError, Reader, Writer};
use crate::tx::{chain_domain, encode_type};

/// Every number of the champions' rule, in one place.
pub mod ids {
    /// Operations.
    pub const CHAMPION_CREATE: u16 = 0x1101;
    pub const STORE_ROOT_SET: u16 = 0x1134;
    pub const CHAMPION_UPDATE: u16 = 0x1135;
    /// Record families.
    pub const CHAMPION: u16 = 0x1401;
    pub const CHAMPION_STORE: u16 = 0x1423;
    /// Every champion in order of creation, and the singleton of the
    /// champions' count and freeze scan.
    pub const CHAMPION_AT: u16 = 0x1425;
    pub const CHAMPION_SCAN: u16 = 0x1426;
    /// Result codes, with their names, for the log.
    pub const CODES: &[(u16, &str)] = &[
        (0x3140, "CHAMPION_FROZEN"),
        (0x3143, "CONSENT"),
        (0x3144, "DAILY_OUT"),
        (0x314A, "STORE_GAP"),
        (0x314B, "STORE_VERSION"),
        (0x314C, "STORE_FLAG"),
        (0x3150, "CHAMPION_PAUSED"),
        (0x3151, "NOT_FOUNDER"),
        (0x3153, "CHAMPION_WALLET"),
    ];
}

/// A code's name, when it is one of the champions'.
pub fn code_name(code: u16) -> Option<&'static str> {
    ids::CODES.iter().find(|(c, _)| *c == code).map(|(_, n)| *n)
}

/// The most stores a champion has.
pub const MAX_STORES: usize = 4;
/// A store's flag: its files are encrypted.
pub const STORE_ENCRYPTED: u8 = 1;
/// The least time between two roots of one store, ms.
pub const STORE_GAP_MS: u64 = 3_600_000;
/// How long a frozen champion stays frozen after its level comes back to
/// zero or above, ms.
pub const UNFREEZE_WAIT_MS: u64 = 7 * 86_400_000;
/// The longest CID a record holds.
pub const MAX_CID_BYTES: usize = 64;
/// CHAMPION_UPDATE's field bits.
pub const SET_CHARTER: u8 = 1;
pub const SET_CAP: u8 = 2;
pub const SET_PAUSED: u8 = 4;

pub(crate) const CHAMPION_CREATE_MEMBERS: &[(&str, &str)] =
    &[("bytes32", "champion"), ("bytes32", "charterHash"), ("uint128", "dailyOutCap"), ("bytes", "consent")];
pub(crate) const CHAMPION_UPDATE_MEMBERS: &[(&str, &str)] = &[
    ("bytes32", "champion"),
    ("uint8", "fields"),
    ("bytes32", "charterHash"),
    ("uint128", "dailyOutCap"),
    ("uint8", "paused"),
];
pub(crate) const STORE_ROOT_SET_MEMBERS: &[(&str, &str)] =
    &[("uint8", "store"), ("uint8", "flags"), ("uint32", "version"), ("bytes", "cid"), ("uint64", "sizeBytes")];
/// The consent's EIP-712 members.
pub const CONSENT_MEMBERS: &[(&str, &str)] =
    &[("bytes32", "champion"), ("bytes32", "founder"), ("bytes32", "charterHash"), ("uint128", "dailyOutCap")];

/// The digest the champion's wallet signs to consent to being marked:
/// `ChampionConsent(champion, founder, charterHash, dailyOutCap)` as
/// EIP-712 in the chain's transaction domain for `network_id`.
pub fn consent_digest(network_id: &B32, champion: &B32, founder: &B32, charter_hash: &B32, cap: u128) -> B32 {
    let th = type_hash(&encode_type("ChampionConsent", &[("ChampionConsent", CONSENT_MEMBERS)]));
    let s = hash_struct(&th, &[*champion, *founder, *charter_hash, word_uint(cap)]);
    digest(&chain_domain(network_id).separator(), &s)
}

/// The consent as typed data, for a wallet that signs typed data.
pub fn consent_typed_data(network_id: &B32, champion: &B32, founder: &B32, charter_hash: &B32, cap: u128) -> Value {
    let hx = |b: &[u8]| ai_keys::hex::encode0x(b);
    json!({
        "types": {
            "EIP712Domain": [
                { "name": "name", "type": "string" },
                { "name": "version", "type": "string" },
                { "name": "salt", "type": "bytes32" },
            ],
            "ChampionConsent": CONSENT_MEMBERS.iter().map(|(t, n)| json!({ "name": n, "type": t })).collect::<Vec<_>>(),
        },
        "primaryType": "ChampionConsent",
        "domain": { "name": crate::tx::CHAIN_DOMAIN_NAME, "version": crate::tx::CHAIN_DOMAIN_VERSION, "salt": hx(network_id) },
        "message": {
            "champion": hx(champion), "founder": hx(founder), "charterHash": hx(charter_hash),
            "dailyOutCap": cap.to_string(),
        },
    })
}

/// The Champion record's key: its family, then the champion's principal.
pub fn champion_key(champion: &B32) -> Vec<u8> {
    Writer::new().u16(ids::CHAMPION).fixed(champion).finish()
}

/// IDENTITY_CREATE's opType.
pub const IDENTITY_CREATE: u16 = 0x0101;
/// The Principal and AddressBinding record families.
pub const PRINCIPAL: u16 = 0x0101;
pub const ADDRESS_BINDING: u16 = 0x0102;

/// The identity an IDENTITY_CREATE makes: `ObjectId(txId, 0, 0x0101)`.
pub fn identity_of_create(tx_id: &B32) -> B32 {
    crate::records::object_id(tx_id, 0, u64::from(IDENTITY_CREATE))
}

/// The AddressBinding record's key: its family, then the wallet's 20
/// bytes. The chain has no record from a champion's wallet to the
/// champion: the wallet's binding names its identity.
pub fn address_binding_key(wallet: &ai_keys::Address) -> Vec<u8> {
    Writer::new().u16(ADDRESS_BINDING).fixed(&wallet.0).finish()
}

/// The identity an AddressBinding record's value binds its wallet to: the
/// first field after the record header. The record's other fields follow
/// and aren't read.
///
/// # Errors
///
/// A header of another family, or a value too short for the identity.
pub fn bound_identity(value: &[u8]) -> Result<B32, DecodeError> {
    let mut r = Reader::new(value);
    let family = r.u16("AddressBinding")?;
    if family != ADDRESS_BINDING {
        return Err(DecodeError(format!("AddressBinding: header names family {family:#06x}")));
    }
    let _schema = r.u16("AddressBinding")?;
    r.b32("principalId")
}

/// The ChampionStore record's key: its family, the champion, the store.
pub fn store_key(champion: &B32, store: u8) -> Vec<u8> {
    Writer::new().u16(ids::CHAMPION_STORE).fixed(champion).u8(store).finish()
}

/// A champion's record, family 0x1401.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChampionRecord {
    pub founder: B32,
    pub charter_hash: B32,
    pub daily_out_cap: u128,
    pub out_day: u32,
    pub out_today: u128,
    pub paused: u8,
    pub frozen_since_ms: u64,
    pub clear_at_ms: u64,
}

impl ChampionRecord {
    /// The record's CE bytes.
    pub fn encode(&self) -> Vec<u8> {
        Writer::new()
            .u16(ids::CHAMPION)
            .u16(1)
            .fixed(&self.founder)
            .fixed(&self.charter_hash)
            .u128(self.daily_out_cap)
            .u32(self.out_day)
            .u128(self.out_today)
            .u8(self.paused)
            .u64(self.frozen_since_ms)
            .u64(self.clear_at_ms)
            .finish()
    }

    /// Reads a record's value.
    ///
    /// # Errors
    ///
    /// Bytes that aren't one Champion record.
    pub fn decode(value: &[u8]) -> Result<ChampionRecord, DecodeError> {
        let mut r = crate::records::open(value, ids::CHAMPION, "Champion")?;
        let c = ChampionRecord {
            founder: r.b32("founder")?,
            charter_hash: r.b32("charterHash")?,
            daily_out_cap: r.u128("dailyOutCap")?,
            out_day: r.u32("outDay")?,
            out_today: r.u128("outToday")?,
            paused: r.u8("paused")?,
            frozen_since_ms: r.u64("frozenSinceMs")?,
            clear_at_ms: r.u64("clearAtMs")?,
        };
        r.end("Champion")?;
        Ok(c)
    }

    /// Whether the chain holds the champion frozen at block time `t`: a
    /// freeze began, and either its level is still below zero or the 7
    /// days since it came back haven't passed.
    pub fn frozen_at(&self, t: u64) -> bool {
        self.frozen_since_ms != 0 && (self.clear_at_ms == 0 || t < self.clear_at_ms)
    }

    /// What the champion may still send out on the UTC day of block time
    /// `t`, fees included.
    pub fn left_at(&self, t: u64) -> u128 {
        let day = u32::try_from(t / 86_400_000).unwrap_or(u32::MAX);
        let spent = if self.out_day == day { self.out_today } else { 0 };
        self.daily_out_cap.saturating_sub(spent)
    }
}

/// A champion's store as the chain records it, family 0x1423.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChampionStore {
    pub flags: u8,
    pub version: u32,
    pub cid: Vec<u8>,
    pub size_bytes: u64,
    pub updated_ms: u64,
}

impl ChampionStore {
    /// The record's CE bytes.
    pub fn encode(&self) -> Vec<u8> {
        Writer::new()
            .u16(ids::CHAMPION_STORE)
            .u16(1)
            .u8(self.flags)
            .u32(self.version)
            .bytes(&self.cid)
            .u64(self.size_bytes)
            .u64(self.updated_ms)
            .finish()
    }

    /// Reads a record's value.
    ///
    /// # Errors
    ///
    /// Bytes that aren't one ChampionStore record.
    pub fn decode(value: &[u8]) -> Result<ChampionStore, DecodeError> {
        let mut r = crate::records::open(value, ids::CHAMPION_STORE, "ChampionStore")?;
        let s = ChampionStore {
            flags: r.u8("flags")?,
            version: r.u32("version")?,
            cid: r.bytes(MAX_CID_BYTES, "cid")?,
            size_bytes: r.u64("sizeBytes")?,
            updated_ms: r.u64("updatedMs")?,
        };
        r.end("ChampionStore")?;
        Ok(s)
    }

    /// The earliest block time at which the store's next root lands.
    pub fn next_root_at(&self) -> u64 {
        self.updated_ms.saturating_add(STORE_GAP_MS)
    }
}

/// The next STORE_ROOT_SET of store `store` with `flags`, after the
/// record the chain holds, at block time `t`: its version, or why none
/// can go now.
///
/// # Errors
///
/// The store index is out of range, its flags differ from its first
/// root's, or its last root is less than an hour old.
pub fn next_root(store: u8, flags: u8, held: Option<&ChampionStore>, t: u64) -> Result<u32, String> {
    if usize::from(store) >= MAX_STORES {
        return Err(format!("a champion has stores 0 to {}", MAX_STORES - 1));
    }
    match held {
        None => Ok(1),
        Some(s) if s.flags != flags => Err(format!("store {store} was first recorded with other flags")),
        Some(s) if t < s.next_root_at() => Err(format!("store {store}'s last root is less than an hour old")),
        Some(s) => Ok(s.version + 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_round_trip() {
        let c = ChampionRecord {
            founder: [1; 32],
            charter_hash: [2; 32],
            daily_out_cap: 50,
            out_day: 7,
            out_today: 20,
            paused: 1,
            frozen_since_ms: 3,
            clear_at_ms: 4,
        };
        assert_eq!(ChampionRecord::decode(&c.encode()).unwrap(), c);
        let s =
            ChampionStore { flags: 1, version: 2, cid: vec![1, 0x55, 0x12, 0x20], size_bytes: 9, updated_ms: 1_000 };
        assert_eq!(ChampionStore::decode(&s.encode()).unwrap(), s);
        let mut longer = s.encode();
        longer.push(0);
        assert!(ChampionStore::decode(&longer).is_err());
        // A value starts with its record header: family, then schema version.
        assert_eq!(&c.encode()[..4], &[0x14, 0x01, 0, 1]);
        assert!(ChampionRecord::decode(&s.encode()).is_err(), "another family");
        assert!(ChampionStore::decode(&s.encode()[4..]).is_err(), "no header");
        let mut binding = vec![0x01, 0x02, 0, 1];
        binding.extend_from_slice(&[7; 32]);
        binding.extend_from_slice(&[0; 9]);
        assert_eq!(bound_identity(&binding).unwrap(), [7; 32]);
        binding[1] = 0x03;
        assert!(bound_identity(&binding).is_err(), "another family");
    }

    #[test]
    fn the_freeze_holds_until_seven_days_after_the_level_came_back() {
        let r = ChampionRecord { daily_out_cap: 50, out_day: 10, out_today: 20, ..ChampionRecord::default() };
        assert!(!r.frozen_at(5));
        let frozen = ChampionRecord { frozen_since_ms: 100, ..r.clone() };
        assert!(frozen.frozen_at(1_000_000_000));
        let clearing = ChampionRecord { clear_at_ms: 500, ..frozen };
        assert!(clearing.frozen_at(499));
        assert!(!clearing.frozen_at(500));
        assert_eq!(r.left_at(10 * 86_400_000 + 5), 30);
        assert_eq!(r.left_at(11 * 86_400_000), 50, "a new day starts at the full cap");
    }

    #[test]
    fn a_stores_next_root_follows_its_record() {
        assert_eq!(next_root(0, 0, None, 0), Ok(1));
        assert!(next_root(4, 0, None, 0).is_err());
        let s = ChampionStore { flags: 0, version: 3, cid: vec![], size_bytes: 0, updated_ms: 1_000 };
        assert!(next_root(0, 0, Some(&s), 1_000 + STORE_GAP_MS - 1).is_err(), "within the hour");
        assert_eq!(next_root(0, 0, Some(&s), 1_000 + STORE_GAP_MS), Ok(4), "at exactly the hour");
        assert!(next_root(0, STORE_ENCRYPTED, Some(&s), u64::MAX).is_err(), "flags fixed by the first root");
        assert_eq!(code_name(0x3144), Some("DAILY_OUT"));
        assert_eq!(code_name(0x0001), None);
    }
}
