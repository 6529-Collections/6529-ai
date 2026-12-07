//! The chain records 6529 AI reads, their state keys and their values.
//!
//! A state key is `uint16 family` and the key's fields in CE. A value is
//! the record header, `uint16 family || uint16 schemaVersion`, then the
//! fields in CE. Every record here has schema version 1, and a value whose
//! header names another family or version is refused.

use ai_keys::{keccak256, B32};

use crate::ce::{DecodeError, Reader, Writer};
use crate::tx::{AuditRef, ModelRegister};

/// NumberCounter: the next number of a number kind.
pub const NUMBER_COUNTER: u16 = 0x0003;
/// NumberToId: a number's object.
pub const NUMBER_TO_ID: u16 = 0x0004;
/// IdToNumber: an object's number.
pub const ID_TO_NUMBER: u16 = 0x0005;
/// ModelEntry: an entry of the model registry.
pub const MODEL_ENTRY: u16 = 0x1201;
/// Provider: a provider's record.
pub const PROVIDER: u16 = 0x1202;
/// ServingKey: one serving key of a provider, by its index.
pub const SERVING_KEY: u16 = 0x1203;
/// ServingKeyOwner: the provider and index a public key belongs to.
pub const SERVING_KEY_OWNER: u16 = 0x1211;
/// Balance: a holder's amount of one asset.
pub const BALANCE: u16 = 0x0901;
/// Channel: a buyer's money locked for one provider (stage 1's draft).
pub const CHANNEL: u16 = 0x1204;
/// A Balance's holder kind 7: a channel, by its ID.
pub const HOLDER_CHANNEL: u8 = 7;
/// A Balance's holder kind 2: an address, as its address word.
pub const HOLDER_ADDRESS: u8 = 2;

/// Number kind 11: providers.
pub const KIND_PROVIDER: u8 = 11;
/// Number kind 13: the model registry's entries.
pub const KIND_MODEL: u8 = 13;

/// The most contacts a provider record holds, and the most bytes of one.
pub const MAX_CONTACTS: usize = 3;
pub const MAX_CONTACT_BYTES: usize = 64;
/// The most serving keys a provider record and a grant list.
pub const MAX_KEYS: usize = 60;
/// The most bytes of a Cid.
pub const MAX_CID_BYTES: usize = 64;

/// A provider record's status.
pub const ACTIVE: u8 = 1;
pub const PAUSED: u8 = 2;
/// A model entry's status.
pub const REGISTERED: u8 = 1;
pub const WITHDRAWN: u8 = 2;

/// `NumberCounter`'s key: `0x0003 || kind || scope`.
pub fn number_counter_key(kind: u8) -> Vec<u8> {
    Writer::new().u16(NUMBER_COUNTER).u8(kind).fixed(&[0; 32]).finish()
}

/// `NumberToId`'s key: `0x0004 || kind || scope || number`.
pub fn number_to_id_key(kind: u8, number: u64) -> Vec<u8> {
    Writer::new().u16(NUMBER_TO_ID).u8(kind).fixed(&[0; 32]).u64(number).finish()
}

/// `IdToNumber`'s key: `0x0005 || kind || scope || id`.
pub fn id_to_number_key(kind: u8, id: &B32) -> Vec<u8> {
    Writer::new().u16(ID_TO_NUMBER).u8(kind).fixed(&[0; 32]).fixed(id).finish()
}

/// `Provider`'s key: `0x1202 || provider`, the account's address word.
pub fn provider_key(provider: &B32) -> Vec<u8> {
    Writer::new().u16(PROVIDER).fixed(provider).finish()
}

/// `ServingKey`'s key: `0x1203 || provider || keyIndex`.
pub fn serving_key_key(provider: &B32, index: u16) -> Vec<u8> {
    Writer::new().u16(SERVING_KEY).fixed(provider).u16(index).finish()
}

/// `ServingKeyOwner`'s key: `0x1211 || publicKey`.
pub fn serving_key_owner_key(public_key: &B32) -> Vec<u8> {
    Writer::new().u16(SERVING_KEY_OWNER).fixed(public_key).finish()
}

/// `ModelEntry`'s key: `0x1201 || modelId`.
pub fn model_entry_key(model_id: &B32) -> Vec<u8> {
    Writer::new().u16(MODEL_ENTRY).fixed(model_id).finish()
}

/// `Balance`'s key for an address holder: `0x0901 || 2 || addressWord ||
/// assetId`.
pub fn balance_key(holder: &ai_keys::Address, asset: &B32) -> Vec<u8> {
    Writer::new().u16(BALANCE).u8(HOLDER_ADDRESS).fixed(&crate::tx::address_word(holder)).fixed(asset).finish()
}

/// `Channel`'s key: `0x1204 || channelId`.
pub fn channel_key(channel_id: &B32) -> Vec<u8> {
    Writer::new().u16(CHANNEL).fixed(channel_id).finish()
}

/// `ObjectId(txId, sub, kind) = H("6529.ObjectId.v1", txId, sub, kind)`:
/// the ID of an object a transaction makes.
pub fn object_id(tx_id: &B32, sub: u64, kind: u64) -> B32 {
    ai_keys::abi::Abi::tagged("6529.ObjectId.v1").bytes32(tx_id).uint(sub).uint(kind).hash()
}

/// A channel's ID: `ObjectId(txId, 0, 0x1204)` of its CHANNEL_OPEN.
pub fn channel_id(open_tx_id: &B32) -> B32 {
    object_id(open_tx_id, 0, u64::from(CHANNEL))
}

/// A channel, family 0x1204.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Channel {
    /// The buyer's address word.
    pub payer: B32,
    /// The provider's address word.
    pub provider: B32,
    /// The asset it was funded in.
    pub asset_id: B32,
    pub deposited: u128,
    /// What the provider has taken so far.
    pub paid: u128,
    /// The voucher key's type, 1 or 2, and the key.
    pub key_type: u8,
    pub key: B32,
    pub opened_at: u64,
    /// The end date: the provider serves until then.
    pub expires_at: u64,
    /// Claims and closes count until then.
    pub settle_at: u64,
}

impl Channel {
    /// Reads a Channel record's value.
    ///
    /// # Errors
    ///
    /// Bytes of another family, version or layout.
    pub fn decode(value: &[u8]) -> Result<Channel, DecodeError> {
        let mut r = open(value, CHANNEL, "Channel")?;
        let c = Channel {
            payer: r.b32("payer")?,
            provider: r.b32("provider")?,
            asset_id: r.b32("assetId")?,
            deposited: r.u128("deposited")?,
            paid: r.u128("paid")?,
            key_type: r.u8("keyType")?,
            key: r.b32("key")?,
            opened_at: r.u64("openedAt")?,
            expires_at: r.u64("expiresAt")?,
            settle_at: r.u64("settleAt")?,
        };
        r.end("Channel")?;
        Ok(c)
    }

    /// The value's bytes.
    pub fn encode(&self) -> Vec<u8> {
        Writer::new()
            .u16(CHANNEL)
            .u16(1)
            .fixed(&self.payer)
            .fixed(&self.provider)
            .fixed(&self.asset_id)
            .u128(self.deposited)
            .u128(self.paid)
            .u8(self.key_type)
            .fixed(&self.key)
            .u64(self.opened_at)
            .u64(self.expires_at)
            .u64(self.settle_at)
            .finish()
    }

    /// What the channel still holds.
    pub fn left(&self) -> u128 {
        self.deposited.saturating_sub(self.paid)
    }
}

/// `DerivedId(parent, index, kind) = H("6529.DerivedId.v1", parent, index,
/// kind)`.
pub fn derived_id(parent: &B32, index: u64, kind: u64) -> B32 {
    ai_keys::abi::Abi::tagged("6529.DerivedId.v1").bytes32(parent).uint(index).uint(kind).hash()
}

/// A model entry's ID: `DerivedId(keccak256(CE of the MODEL_REGISTER
/// body), 0, 0x1201)`. It binds every field of the body.
pub fn model_id(body: &ModelRegister) -> B32 {
    let ce = crate::tx::Body::ModelRegister(body.clone()).ce();
    derived_id(&keccak256(&ce), 0, u64::from(MODEL_ENTRY))
}

/// Reads the header and refuses another family or schema version.
pub(crate) fn open<'a>(value: &'a [u8], family: u16, what: &str) -> Result<Reader<'a>, DecodeError> {
    let mut r = Reader::new(value);
    let f = r.u16(what)?;
    let v = r.u16(what)?;
    if f != family || v != 1 {
        return Err(DecodeError(format!(
            "{what}: header names family {f:#06x} version {v}, not {family:#06x} version 1"
        )));
    }
    Ok(r)
}

/// `NumberCounter`'s value: the next number.
pub fn decode_number_counter(value: &[u8]) -> Result<u64, DecodeError> {
    let mut r = open(value, NUMBER_COUNTER, "NumberCounter")?;
    let next = r.u64("next")?;
    r.end("NumberCounter")?;
    Ok(next)
}

/// `NumberToId`'s value: the object's ID and the height it was assigned at.
pub fn decode_number_to_id(value: &[u8]) -> Result<(B32, u64), DecodeError> {
    let mut r = open(value, NUMBER_TO_ID, "NumberToId")?;
    let id = r.b32("id")?;
    let height = r.u64("assignedHeight")?;
    r.end("NumberToId")?;
    Ok((id, height))
}

/// `Balance`'s value: the amount, in base units.
pub fn decode_balance(value: &[u8]) -> Result<u128, DecodeError> {
    let mut r = open(value, BALANCE, "Balance")?;
    let amount = r.u128("amount")?;
    r.end("Balance")?;
    Ok(amount)
}

/// `IdToNumber`'s value: the number and the height it was assigned at.
pub fn decode_id_to_number(value: &[u8]) -> Result<(u64, u64), DecodeError> {
    let mut r = open(value, ID_TO_NUMBER, "IdToNumber")?;
    let n = r.u64("number")?;
    let height = r.u64("assignedHeight")?;
    r.end("IdToNumber")?;
    Ok((n, height))
}

/// A provider record, family 0x1202.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provider {
    pub version: u32,
    /// [`ACTIVE`] or [`PAUSED`].
    pub status: u8,
    /// Bits 0 to 4: inference, VM, hosting, IPFS, internet access.
    pub offers: u8,
    /// Bits 0 to 3: float, proved, TEE, upstream.
    pub classes: u8,
    pub doc_cid: Vec<u8>,
    pub doc_hash: B32,
    /// 1 to 3 binary multiaddrs.
    pub contact: Vec<Vec<u8>>,
    pub grant_version: u64,
    pub registered_at: u64,
    pub next_key_index: u16,
    /// The indexes of the keys the last grant lists, rising.
    pub keys: Vec<u16>,
}

impl Provider {
    pub fn encode(&self) -> Vec<u8> {
        Writer::new()
            .u16(PROVIDER)
            .u16(1)
            .u32(self.version)
            .u8(self.status)
            .u8(self.offers)
            .u8(self.classes)
            .bytes(&self.doc_cid)
            .fixed(&self.doc_hash)
            .list_bytes(&self.contact)
            .u64(self.grant_version)
            .u64(self.registered_at)
            .u16(self.next_key_index)
            .list_u16(&self.keys)
            .finish()
    }

    pub fn decode(value: &[u8]) -> Result<Provider, DecodeError> {
        let mut r = open(value, PROVIDER, "Provider")?;
        let p = Provider {
            version: r.u32("version")?,
            status: r.u8("status")?,
            offers: r.u8("offers")?,
            classes: r.u8("classes")?,
            doc_cid: r.bytes(MAX_CID_BYTES, "docCid")?,
            doc_hash: r.b32("docHash")?,
            contact: r.list_bytes(MAX_CONTACTS, MAX_CONTACT_BYTES, "contact")?,
            grant_version: r.u64("grantVersion")?,
            registered_at: r.u64("registeredAt")?,
            next_key_index: r.u16("nextKeyIndex")?,
            keys: r.set_u16(MAX_KEYS, "keys")?,
        };
        r.end("Provider")?;
        Ok(p)
    }
}

/// A serving key's record, family 0x1203.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServingKey {
    /// The Ed25519 public key.
    pub public_key: B32,
    /// Unix ms from which its signatures count.
    pub active_from: u64,
    /// 0 while the last grant lists it; else Unix ms from which its
    /// signatures stop counting.
    pub retired_at: u64,
}

impl ServingKey {
    pub fn encode(&self) -> Vec<u8> {
        Writer::new()
            .u16(SERVING_KEY)
            .u16(1)
            .fixed(&self.public_key)
            .u64(self.active_from)
            .u64(self.retired_at)
            .finish()
    }

    pub fn decode(value: &[u8]) -> Result<ServingKey, DecodeError> {
        let mut r = open(value, SERVING_KEY, "ServingKey")?;
        let k = ServingKey {
            public_key: r.b32("publicKey")?,
            active_from: r.u64("activeFrom")?,
            retired_at: r.u64("retiredAt")?,
        };
        r.end("ServingKey")?;
        Ok(k)
    }

    /// Whether a signature made at `t` counts: `activeFrom <= t`, and
    /// `retiredAt` 0 or above `t`.
    pub fn counts_at(&self, t: u64) -> bool {
        self.active_from <= t && (self.retired_at == 0 || t < self.retired_at)
    }
}

/// `ServingKeyOwner`'s value: the provider and the key's newest index.
pub fn decode_serving_key_owner(value: &[u8]) -> Result<(B32, u16), DecodeError> {
    let mut r = open(value, SERVING_KEY_OWNER, "ServingKeyOwner")?;
    let p = r.b32("provider")?;
    let i = r.u16("keyIndex")?;
    r.end("ServingKeyOwner")?;
    Ok((p, i))
}

/// A model registry entry, family 0x1201.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelEntry {
    /// The address word of the account that sent this body last.
    pub registrant: B32,
    /// [`REGISTERED`] or [`WITHDRAWN`].
    pub status: u8,
    /// The body's fields, as registered.
    pub body: ModelRegister,
    pub registered_at: u64,
    pub withdrawn_at: u64,
}

fn read_audit_ref(r: &mut Reader<'_>) -> Result<AuditRef, DecodeError> {
    Ok(AuditRef {
        int_files_root: r.b32("intFilesRoot")?,
        int_spec_sha256: r.b32("intSpecSha256")?,
        intref_build: r.b32("intrefBuild")?,
        commit_scheme: r.u16("commitScheme")?,
        prover_config_root: r.b32("proverConfigRoot")?,
        max_context: r.u32("maxContext")?,
        decode_modes: r.u8("decodeModes")?,
        proof_kinds: {
            let n = r.count(4, "proofKinds")?;
            (0..n).map(|_| r.u16("proofKinds")).collect::<Result<_, _>>()?
        },
    })
}

impl ModelEntry {
    pub fn decode(value: &[u8]) -> Result<ModelEntry, DecodeError> {
        let mut r = open(value, MODEL_ENTRY, "ModelEntry")?;
        let registrant = r.b32("registrant")?;
        let status = r.u8("status")?;
        let body = ModelRegister {
            kind: r.u8("kind")?,
            inputs: r.u8("inputs")?,
            outputs: r.u16("outputs")?,
            files_cid: r.bytes(MAX_CID_BYTES, "filesCid")?,
            cid_profile: r.u8("cidProfile")?,
            files_root: r.b32("filesRoot")?,
            total_bytes: r.u64("totalBytes")?,
            license_id: r.u16("licenseId")?,
            license_class: r.u8("licenseClass")?,
            conditions: r.u32("conditions")?,
            engines: r.u16("engines")?,
            manifest_cid: r.bytes(MAX_CID_BYTES, "manifestCid")?,
            manifest_sha256: r.b32("manifestSha256")?,
            base_model_id: r.b32("baseModelId")?,
            relation: r.u8("relation")?,
            audit_ref: {
                let n = r.count(1, "auditRef")?;
                (0..n).map(|_| read_audit_ref(&mut r)).collect::<Result<_, _>>()?
            },
        };
        let e = ModelEntry {
            registrant,
            status,
            body,
            registered_at: r.u64("registeredAt")?,
            withdrawn_at: r.u64("withdrawnAt")?,
        };
        r.end("ModelEntry")?;
        Ok(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_round_trips() {
        let p = Provider {
            version: 2,
            status: PAUSED,
            offers: 3,
            classes: 1,
            doc_cid: vec![1; 36],
            doc_hash: [2; 32],
            contact: vec![vec![4, 1, 2, 3, 4, 6, 0x11, 0xb1]],
            grant_version: 5,
            registered_at: 6,
            next_key_index: 2,
            keys: vec![0, 1],
        };
        assert_eq!(Provider::decode(&p.encode()).unwrap(), p);
        let mut other = p.encode();
        other[1] = 0x03;
        assert!(Provider::decode(&other).is_err(), "another family");
    }

    #[test]
    fn a_keys_times_bound_its_signatures() {
        let k = ServingKey { public_key: [0; 32], active_from: 10, retired_at: 0 };
        assert!(!k.counts_at(9));
        assert!(k.counts_at(10));
        assert!(k.counts_at(u64::MAX));
        let r = ServingKey { retired_at: 20, ..k };
        assert!(r.counts_at(19));
        assert!(!r.counts_at(20));
    }

    #[test]
    fn a_balance_has_the_chains_key_and_value() {
        let holder = ai_keys::Address([0xab; 20]);
        let key = balance_key(&holder, &[0xcd; 32]);
        let want = format!("0x090102{}{}{}", "00".repeat(12), "ab".repeat(20), "cd".repeat(32));
        assert_eq!(ai_keys::hex::encode0x(&key), want);
        // A value the chain API gave for 1.9904992 of the currency.
        let v = ai_keys::hex::decode("0x0901000100000000000000001b9fac79edb30000").unwrap();
        assert_eq!(decode_balance(&v).unwrap(), 1_990_499_200_000_000_000);
        assert!(decode_balance(&v[..v.len() - 1]).is_err(), "cut short");
    }
}
