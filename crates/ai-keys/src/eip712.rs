//! EIP-712 hashing for the authorization a wallet signs for its account's
//! serving keys, and secp256k1 recovery of the wallet's address.
//!
//! The generic part ([`encode_type`], [`Domain`], [`hash_struct`],
//! [`digest`]) is checked in the tests against EIP-712's own "Mail"
//! example, and against the 6529 validator's pinned grant, before the
//! authorization uses it.
//!
//! The authorization:
//!
//! ```text
//! EIP712Domain(string name, string version, bytes32 salt)
//!   name "6529 AI", version "1", salt registryDomain("6529-ai")
//! ServingGrant(string purpose, address account, bytes32 networkId,
//!              uint64 authVersion, ServingKey[] keys)
//! ServingKey(bytes pubkey)
//! ```
//!
//! `grantHash` is the EIP-712 digest the wallet signed. The salt names the
//! network family, and `networkId` the one network the keys serve on, by
//! its NETWORK_ID. The wallet shows it, and a signature over one network's
//! grant recovers to another address when the message names any other.
//! The validator's grant also names a reference block of Ethereum and a
//! share for each key. Serving has no shares, and the service follows no
//! Ethereum chain, so this authorization has neither.
//!
//! Copied from the 6529 validator (Apache-2.0) and changed for 6529 AI.
//! `crates/ai-keys/copied.tsv` names the source file and commit, and what
//! changed.

use crate::abi::{word_address, word_u128, Abi};
use crate::provisional::{GRANT_DOMAIN_NAME, GRANT_DOMAIN_VERSION, GRANT_PURPOSE};
use crate::{keccak256, Address, B32};
use k256::ecdsa::{RecoveryId, Signature as EcdsaSignature, SigningKey, VerifyingKey};
use std::collections::BTreeSet;
use std::fmt;

/// One struct type: its name and its `(type, name)` members in order.
#[derive(Clone, Copy, Debug)]
pub struct StructType {
    pub name: &'static str,
    pub members: &'static [(&'static str, &'static str)],
}

/// `encodeType` of EIP-712: the primary type's signature, then every type
/// it references, directly or not, sorted by name.
pub fn encode_type(primary: &str, types: &[StructType]) -> String {
    let find = |n: &str| types.iter().find(|t| t.name == n).copied();
    let mut deps = BTreeSet::new();
    let mut stack = vec![primary.to_string()];
    while let Some(n) = stack.pop() {
        let Some(t) = find(&n) else { continue };
        for (ty, _) in t.members {
            let base = ty.split('[').next().unwrap_or(ty);
            if base != primary && find(base).is_some() && deps.insert(base.to_string()) {
                stack.push(base.to_string());
            }
        }
    }
    let sig = |t: StructType| {
        let fields: Vec<String> = t.members.iter().map(|(ty, n)| format!("{} {}", ty, n)).collect();
        format!("{}({})", t.name, fields.join(","))
    };
    let mut out = find(primary).map(sig).unwrap_or_default();
    for d in deps {
        if let Some(t) = find(&d) {
            out.push_str(&sig(t));
        }
    }
    out
}

/// `typeHash = keccak256(encodeType)`.
pub fn type_hash(encoded_type: &str) -> B32 {
    keccak256(encoded_type.as_bytes())
}

/// `hashStruct(s) = keccak256(typeHash || encodeData(s))`, with the members
/// already encoded as 32-byte words.
pub fn hash_struct(type_hash: &B32, words: &[B32]) -> B32 {
    let mut abi = Abi::plain().bytes32(type_hash);
    for w in words {
        abi = abi.bytes32(w);
    }
    abi.hash()
}

/// A `string` or `bytes` member: `keccak256` of its contents.
pub fn word_dynamic(contents: &[u8]) -> B32 {
    keccak256(contents)
}

/// A `uint<N>` member up to 128 bits.
pub fn word_uint(v: u128) -> B32 {
    word_u128(v)
}

/// An `address` member.
pub fn word_addr(a: &Address) -> B32 {
    word_address(a)
}

/// An array of structs: `keccak256` of their concatenated struct hashes.
pub fn word_struct_array(hashes: &[B32]) -> B32 {
    let mut buf = Vec::with_capacity(32 * hashes.len());
    for h in hashes {
        buf.extend_from_slice(h);
    }
    keccak256(&buf)
}

/// An `EIP712Domain` with any of its five standard fields. The type lists
/// the present fields in EIP-712's order.
#[derive(Clone, Debug, Default)]
pub struct Domain {
    pub name: Option<String>,
    pub version: Option<String>,
    /// `uint256`, big-endian.
    pub chain_id: Option<B32>,
    pub verifying_contract: Option<Address>,
    pub salt: Option<B32>,
}

impl Domain {
    pub fn encode_type(&self) -> String {
        let mut f = Vec::new();
        if self.name.is_some() {
            f.push("string name");
        }
        if self.version.is_some() {
            f.push("string version");
        }
        if self.chain_id.is_some() {
            f.push("uint256 chainId");
        }
        if self.verifying_contract.is_some() {
            f.push("address verifyingContract");
        }
        if self.salt.is_some() {
            f.push("bytes32 salt");
        }
        format!("EIP712Domain({})", f.join(","))
    }

    /// `domainSeparator = hashStruct(eip712Domain)`.
    pub fn separator(&self) -> B32 {
        let mut w = Vec::new();
        if let Some(n) = &self.name {
            w.push(word_dynamic(n.as_bytes()));
        }
        if let Some(v) = &self.version {
            w.push(word_dynamic(v.as_bytes()));
        }
        if let Some(c) = &self.chain_id {
            w.push(*c);
        }
        if let Some(a) = &self.verifying_contract {
            w.push(word_addr(a));
        }
        if let Some(s) = &self.salt {
            w.push(*s);
        }
        hash_struct(&type_hash(&self.encode_type()), &w)
    }
}

/// `keccak256("\x19\x01" || domainSeparator || hashStruct(message))`.
pub fn digest(domain_separator: &B32, struct_hash: &B32) -> B32 {
    let mut buf = [0u8; 66];
    buf[0] = 0x19;
    buf[1] = 0x01;
    buf[2..34].copy_from_slice(domain_separator);
    buf[34..].copy_from_slice(struct_hash);
    keccak256(&buf)
}

// ------------------------------------------------------- the authorization ----

/// `ServingKey(bytes pubkey)`.
pub const SERVING_KEY_TYPE: StructType = StructType { name: "ServingKey", members: &[("bytes", "pubkey")] };

/// `ServingGrant(...)`.
pub const SERVING_GRANT_TYPE: StructType = StructType {
    name: "ServingGrant",
    members: &[
        ("string", "purpose"),
        ("address", "account"),
        ("bytes32", "networkId"),
        ("uint64", "authVersion"),
        ("ServingKey[]", "keys"),
    ],
};

/// `encodeType(ServingGrant)`, spelled out; a test checks it against
/// [`encode_type`].
pub const SERVING_GRANT_ENCODED: &str = "ServingGrant(string purpose,address account,bytes32 networkId,uint64 authVersion,ServingKey[] keys)ServingKey(bytes pubkey)";
/// `encodeType(ServingKey)`.
pub const SERVING_KEY_ENCODED: &str = "ServingKey(bytes pubkey)";

/// The authorization's domain: name, version, and `registryDomain` as the
/// salt. No `chainId` and no `verifyingContract`, so no chain can execute
/// it as a transaction.
pub fn grant_domain(registry_domain: &B32) -> Domain {
    Domain {
        name: Some(GRANT_DOMAIN_NAME.into()),
        version: Some(GRANT_DOMAIN_VERSION.into()),
        chain_id: None,
        verifying_contract: None,
        salt: Some(*registry_domain),
    }
}

/// One `ServingKey`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrantKey {
    /// The 32-byte Ed25519 public key.
    pub pubkey: [u8; 32],
}

impl GrantKey {
    pub fn struct_hash(&self) -> B32 {
        hash_struct(&type_hash(SERVING_KEY_ENCODED), &[word_dynamic(&self.pubkey)])
    }
}

/// The signed content of an authorization. `purpose` is the constant
/// [`GRANT_PURPOSE`], which the service inserts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServingGrant {
    pub account: Address,
    /// NETWORK_ID of the one network the keys serve on: the chain's
    /// `state.network_id`, or without the chain the ID derived from the
    /// network's name (the specification's section 4.6).
    pub network_id: B32,
    pub auth_version: u64,
    pub keys: Vec<GrantKey>,
}

impl ServingGrant {
    pub fn struct_hash(&self) -> B32 {
        let key_hashes: Vec<B32> = self.keys.iter().map(GrantKey::struct_hash).collect();
        hash_struct(
            &type_hash(SERVING_GRANT_ENCODED),
            &[
                word_dynamic(GRANT_PURPOSE.as_bytes()),
                word_addr(&self.account),
                self.network_id,
                word_uint(self.auth_version as u128),
                word_struct_array(&key_hashes),
            ],
        )
    }

    /// `grantHash`: the EIP-712 digest the wallet signs.
    pub fn digest(&self, registry_domain: &B32) -> B32 {
        digest(&grant_domain(registry_domain).separator(), &self.struct_hash())
    }

    /// The `eth_signTypedData_v4` payload a wallet signs, as JSON. Integers
    /// are decimal strings and byte strings `0x` hex, which wallets accept.
    pub fn typed_data_json(&self, registry_domain: &B32) -> String {
        use serde_json::json;
        let hex = crate::hex::encode0x;
        let keys: Vec<serde_json::Value> = self.keys.iter().map(|k| json!({ "pubkey": hex(&k.pubkey) })).collect();
        let v = json!({
            "types": {
                "EIP712Domain": [
                    { "name": "name", "type": "string" },
                    { "name": "version", "type": "string" },
                    { "name": "salt", "type": "bytes32" }
                ],
                "ServingGrant": SERVING_GRANT_TYPE.members.iter()
                    .map(|(t, n)| json!({ "name": n, "type": t })).collect::<Vec<_>>(),
                "ServingKey": SERVING_KEY_TYPE.members.iter()
                    .map(|(t, n)| json!({ "name": n, "type": t })).collect::<Vec<_>>(),
            },
            "primaryType": "ServingGrant",
            "domain": {
                "name": GRANT_DOMAIN_NAME,
                "version": GRANT_DOMAIN_VERSION,
                "salt": hex(registry_domain),
            },
            "message": {
                "purpose": GRANT_PURPOSE,
                "account": hex(&self.account.0),
                "networkId": hex(&self.network_id),
                "authVersion": self.auth_version.to_string(),
                "keys": keys,
            },
        });
        serde_json::to_string_pretty(&v).unwrap_or_default()
    }
}

// ------------------------------------------------------------ secp256k1 ----

/// Why a wallet signature was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoverError {
    /// `v` is not 27 or 28 (EIP-2098 compact forms and the 0/1 forms are
    /// rejected, so each signature has one encoding).
    BadV,
    /// `r` or `s` is zero or not below the group order.
    BadScalar,
    /// `s > n/2` (EIP-2).
    HighS,
    /// No public key recovers, or it does not verify.
    NoKey,
}

impl fmt::Display for RecoverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RecoverError::BadV => "v not in {27, 28}",
            RecoverError::BadScalar => "r or s out of range",
            RecoverError::HighS => "s above n/2",
            RecoverError::NoKey => "no key recovers",
        })
    }
}

impl std::error::Error for RecoverError {}

/// The Ethereum address of a secp256k1 public key.
fn address_of(vk: &VerifyingKey) -> Address {
    let point = vk.to_sec1_point(false);
    let h = keccak256(&point.as_bytes()[1..]);
    let mut a = [0u8; 20];
    a.copy_from_slice(&h[12..]);
    Address(a)
}

/// The encoding rules alone, without recovery: `v` in {27, 28},
/// `1 <= r, s < n`, `s <= n/2`. A decoder uses it to reject every encoding
/// but the one canonical form.
pub fn check_encoding(sig: &[u8; 65]) -> Result<(), RecoverError> {
    parse(sig).map(|_| ())
}

fn parse(sig: &[u8; 65]) -> Result<(EcdsaSignature, RecoveryId), RecoverError> {
    let v = sig[64];
    if v != 27 && v != 28 {
        return Err(RecoverError::BadV);
    }
    let s = EcdsaSignature::from_slice(&sig[..64]).map_err(|_| RecoverError::BadScalar)?;
    // A signature whose low form differs from it has a high `s`.
    if s.normalize_s() != s {
        return Err(RecoverError::HighS);
    }
    Ok((s, RecoveryId::new(v == 28, false)))
}

/// `ecrecover` with these rules: 65 bytes `r || s || v`, `v` in {27, 28},
/// `1 <= r, s < n`, `s <= n/2`.
pub fn recover(digest: &B32, sig: &[u8; 65]) -> Result<Address, RecoverError> {
    let (s, rid) = parse(sig)?;
    let vk = VerifyingKey::recover_from_prehash(digest, &s, rid).map_err(|_| RecoverError::NoKey)?;
    Ok(address_of(&vk))
}

/// Sign a digest with a secp256k1 secret: RFC 6979 nonces, low `s`, `v` in
/// {27, 28}. For tests and tooling only: the service never holds a wallet
/// key, and wallets sign authorizations themselves.
pub fn sign(secret: &[u8; 32], digest: &B32) -> Result<[u8; 65], RecoverError> {
    let sk = SigningKey::from_slice(secret).map_err(|_| RecoverError::BadScalar)?;
    let (sig, rid) = sk.sign_prehash_recoverable(digest);
    let low = sig.normalize_s();
    // Negating `s` flips the parity of the point that recovers.
    let odd = if low != sig { !rid.is_y_odd() } else { rid.is_y_odd() };
    let mut out = [0u8; 65];
    out[..64].copy_from_slice(&low.to_bytes());
    out[64] = 27 + odd as u8;
    Ok(out)
}

/// The address of a secp256k1 secret (tests and tooling).
pub fn address_of_secret(secret: &[u8; 32]) -> Result<Address, RecoverError> {
    let sk = SigningKey::from_slice(secret).map_err(|_| RecoverError::BadScalar)?;
    Ok(address_of(sk.verifying_key()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hex::{decode_fixed, encode0x};

    const PERSON: StructType = StructType { name: "Person", members: &[("string", "name"), ("address", "wallet")] };
    const MAIL: StructType =
        StructType { name: "Mail", members: &[("Person", "from"), ("Person", "to"), ("string", "contents")] };

    fn addr(s: &str) -> Address {
        Address(decode_fixed::<20>(s).unwrap())
    }

    fn person_hash(name: &str, wallet: &str) -> B32 {
        let th = type_hash(&encode_type("Person", &[PERSON, MAIL]));
        hash_struct(&th, &[word_dynamic(name.as_bytes()), word_addr(&addr(wallet))])
    }

    /// EIP-712's own example (`assets/eip-712/Example.js`): every value it
    /// asserts, including the signature by `keccak256("cow")`.
    #[test]
    fn eip712_mail_example() {
        let types = [PERSON, MAIL];
        let enc = encode_type("Mail", &types);
        assert_eq!(enc, "Mail(Person from,Person to,string contents)Person(string name,address wallet)");
        let th = type_hash(&enc);
        assert_eq!(encode0x(&th), "0xa0cedeb2dc280ba39b857546d74f5549c3a1d7bdc2dd96bf881f76108e23dac2");

        let words = [
            person_hash("Cow", "0xCD2a3d9F938E13CD947Ec05AbC7FE734Df8DD826"),
            person_hash("Bob", "0xbBbBBBBbbBBBbbbBbbBbbbbBBbBbbbbBbBbbBBbB"),
            word_dynamic(b"Hello, Bob!"),
        ];
        let mut encode_data = th.to_vec();
        for w in &words {
            encode_data.extend_from_slice(w);
        }
        assert_eq!(
            encode0x(&encode_data),
            "0xa0cedeb2dc280ba39b857546d74f5549c3a1d7bdc2dd96bf881f76108e23dac2fc71e5fa27ff56c350aa531bc129ebdf613b772b6604664f5d8dbe21b85eb0c8cd54f074a4af31b4411ff6a60c9719dbd559c221c8ac3492d9d872b041d703d1b5aadf3154a261abdd9086fc627b61efca26ae5702701d05cd2305f7c52a2fc8"
        );
        let sh = hash_struct(&th, &words);
        assert_eq!(encode0x(&sh), "0xc52c0ee5d84264471806290a3f2c4cecfc5490626bf912d01f240d7a274b371e");

        let domain = Domain {
            name: Some("Ether Mail".into()),
            version: Some("1".into()),
            chain_id: Some(word_uint(1)),
            verifying_contract: Some(addr("0xCcCCccccCCCCcCCCCCCcCcCccCcCCCcCcccccccC")),
            salt: None,
        };
        assert_eq!(
            domain.encode_type(),
            "EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"
        );
        let ds = domain.separator();
        assert_eq!(encode0x(&ds), "0xf2cee375fa42b42143804025fc449deafd50cc031ca257e0b194a650a912090f");
        let d = digest(&ds, &sh);
        assert_eq!(encode0x(&d), "0xbe609aee343fb3c4b28e1df9e632fca64fcfaede20f02e86244efddf30957bd2");

        let cow = keccak256(b"cow");
        assert_eq!(encode0x(&address_of_secret(&cow).unwrap().0), "0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826");
        let sig = sign(&cow, &d).unwrap();
        assert_eq!(sig[64], 28);
        assert_eq!(encode0x(&sig[..32]), "0x4355c47d63924e8a72e509b65029052eb6c299d53a04e167c5775fd466751c9d");
        assert_eq!(encode0x(&sig[32..64]), "0x07299936d304c153f6443dfa05f40ff007d72911b6f72307f996231605b91562");
        assert_eq!(recover(&d, &sig).unwrap(), addr("0xCD2a3d9F938E13CD947Ec05AbC7FE734Df8DD826"));
    }

    /// The 6529 validator's pinned grant (its `crates/keys/tests/vectors/
    /// keys.json`), hashed here with the generic encoder and its own types:
    /// the same type hashes, domain separator, struct hash and digest, and
    /// its wallet signature recovers to its test wallet. The wallet's
    /// secret is `keccak256` of the label below, as the validator makes it.
    #[test]
    fn the_validators_pinned_grant() {
        const KEY: StructType =
            StructType { name: "ValidatorKey", members: &[("bytes", "pubkey"), ("uint16", "share")] };
        const GRANT: StructType = StructType {
            name: "ValidatorGrant",
            members: &[
                ("string", "purpose"),
                ("address", "account"),
                ("uint64", "authVersion"),
                ("uint64", "refBlockNumber"),
                ("bytes32", "refBlockHash"),
                ("ValidatorKey[]", "keys"),
            ],
        };
        let enc = encode_type("ValidatorGrant", &[GRANT, KEY]);
        assert_eq!(
            enc,
            "ValidatorGrant(string purpose,address account,uint64 authVersion,uint64 refBlockNumber,bytes32 refBlockHash,ValidatorKey[] keys)ValidatorKey(bytes pubkey,uint16 share)"
        );
        assert_eq!(encode0x(&type_hash(&enc)), "0x7e98a4c49cee2e00a95807390e49859c7b47e8489e70f7c31e58832ab8f8c8f3");
        let key_enc = encode_type("ValidatorKey", &[GRANT, KEY]);
        assert_eq!(
            encode0x(&type_hash(&key_enc)),
            "0x391886ad3cbeb5914efc6bf23312f8f4e987cdc38cce324541b650bd0231fc22"
        );

        let domain = Domain {
            name: Some("6529 Validator".into()),
            version: Some("1".into()),
            chain_id: None,
            verifying_contract: None,
            salt: Some(crate::network::v1_registry_domain()),
        };
        assert_eq!(domain.encode_type(), "EIP712Domain(string name,string version,bytes32 salt)");
        let ds = domain.separator();
        assert_eq!(encode0x(&ds), "0x38de29e6457667634c15bdb3fa13c6141d06adfd401ae1df7f2f0d149ff36f33");

        let wallet = keccak256(b"6529 validator v1 test wallet 1");
        let account = address_of_secret(&wallet).unwrap();
        let keys: Vec<B32> = [
            (
                "0x97f88376734c877f9dffbea4963fc2b776a2a5466fa82c1592d022f590d09c1fb355eb0ae7aef964fb356f2a6181333f",
                7000u128,
            ),
            (
                "0x86622bc23fd5add17b873905150f115d80e3a430b736bfedc201e872362ec6982dd34e313c60f58110a592e3ae1ae83f",
                3000,
            ),
        ]
        .iter()
        .map(|(pk, share)| {
            let pk = decode_fixed::<48>(pk).unwrap();
            hash_struct(&type_hash(&key_enc), &[word_dynamic(&pk), word_uint(*share)])
        })
        .collect();
        let purpose =
            "These keys may sign daily TDH roots for this account and nothing else. They cannot move NFTs or funds.";
        let sh = hash_struct(
            &type_hash(&enc),
            &[
                word_dynamic(purpose.as_bytes()),
                word_addr(&account),
                word_uint(1),
                word_uint(26_165_481),
                keccak256(b"example reference block"),
                word_struct_array(&keys),
            ],
        );
        assert_eq!(encode0x(&sh), "0x414e3c7335f6bb64b2b303d8efbe41211fafaf04cd52b27bcf463111215f9d82");
        let d = digest(&ds, &sh);
        assert_eq!(encode0x(&d), "0x81e3d7bfc5369e0fbc38ddd8c80f7e50b19fb6e05aed16843242d9b2a59f6c09");
        let pinned = decode_fixed::<65>("0xbd3641d41af5449779ed86c18cc7555c6cd512e963bc1712b9fe25570e2b5d1d6eeac08e3f2a19e6c763f2d21be78a14e5764a7c8913f9d4166074a4faf1da3f1c").unwrap();
        assert_eq!(recover(&d, &pinned), Ok(account));
        assert_eq!(sign(&wallet, &d).unwrap(), pinned, "RFC 6979 signs the same bytes here");
    }

    #[test]
    fn grant_types_match_the_generic_encoder() {
        let types = [SERVING_GRANT_TYPE, SERVING_KEY_TYPE];
        assert_eq!(encode_type("ServingGrant", &types), SERVING_GRANT_ENCODED);
        assert_eq!(encode_type("ServingKey", &types), SERVING_KEY_ENCODED);
        let d = grant_domain(&[9u8; 32]);
        assert_eq!(d.encode_type(), "EIP712Domain(string name,string version,bytes32 salt)");
    }

    #[test]
    fn recovery_rules() {
        let secret = keccak256(b"wallet");
        let me = address_of_secret(&secret).unwrap();
        let d = keccak256(b"message");
        let sig = sign(&secret, &d).unwrap();
        assert_eq!(recover(&d, &sig), Ok(me));

        // v outside {27, 28}.
        for v in [0u8, 1, 26, 29, 35] {
            let mut s = sig;
            s[64] = v;
            assert_eq!(recover(&d, &s), Err(RecoverError::BadV));
        }
        // The other parity recovers a different key, or none.
        let mut flip = sig;
        flip[64] ^= 27 ^ 28;
        assert_ne!(recover(&d, &flip), Ok(me));

        // High s: s' = n - s with the parity flipped is the same signature
        // in its other form, and is rejected.
        const N: [u8; 32] = [
            0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfe, 0xba, 0xae,
            0xdc, 0xe6, 0xaf, 0x48, 0xa0, 0x3b, 0xbf, 0xd2, 0x5e, 0x8c, 0xd0, 0x36, 0x41, 0x41,
        ];
        let mut high = sig;
        let mut borrow = 0i16;
        for i in (0..32).rev() {
            let v = N[i] as i16 - sig[32 + i] as i16 - borrow;
            high[32 + i] = v.rem_euclid(256) as u8;
            borrow = (v < 0) as i16;
        }
        high[64] ^= 27 ^ 28;
        assert_eq!(recover(&d, &high), Err(RecoverError::HighS));
        assert_eq!(check_encoding(&high), Err(RecoverError::HighS));
        assert_eq!(check_encoding(&sig), Ok(()));

        // Zero r or s, and r = n.
        let mut z = sig;
        z[..32].fill(0);
        assert_eq!(recover(&d, &z), Err(RecoverError::BadScalar));
        let mut z = sig;
        z[32..64].fill(0);
        assert_eq!(recover(&d, &z), Err(RecoverError::BadScalar));
        let mut big = sig;
        big[..32].copy_from_slice(&N);
        assert_eq!(recover(&d, &big), Err(RecoverError::BadScalar));
    }

    fn grant() -> ServingGrant {
        ServingGrant {
            account: Address([1; 20]),
            network_id: [5; 32],
            auth_version: 1,
            keys: vec![GrantKey { pubkey: [3; 32] }],
        }
    }

    #[test]
    fn grant_digest_binds_every_field() {
        let rd = [7u8; 32];
        let g = grant();
        let base = g.digest(&rd);
        let variants = [
            ServingGrant { account: Address([9; 20]), ..g.clone() },
            ServingGrant { network_id: [6; 32], ..g.clone() },
            ServingGrant { auth_version: 2, ..g.clone() },
            ServingGrant { keys: vec![], ..g.clone() },
            ServingGrant { keys: vec![GrantKey { pubkey: [4; 32] }], ..g.clone() },
            ServingGrant { keys: vec![GrantKey { pubkey: [3; 32] }, GrantKey { pubkey: [4; 32] }], ..g.clone() },
        ];
        for v in &variants {
            assert_ne!(v.digest(&rd), base);
        }
        // The order of the keys is part of what the wallet signs.
        let ab = ServingGrant { keys: vec![GrantKey { pubkey: [3; 32] }, GrantKey { pubkey: [4; 32] }], ..g.clone() };
        let ba = ServingGrant { keys: vec![GrantKey { pubkey: [4; 32] }, GrantKey { pubkey: [3; 32] }], ..g.clone() };
        assert_ne!(ab.digest(&rd), ba.digest(&rd));
        assert_ne!(g.digest(&[8u8; 32]), base);
        let json = g.typed_data_json(&rd);
        assert!(json.contains("\"primaryType\": \"ServingGrant\""));
        assert!(json.contains(GRANT_PURPOSE));
    }

    /// The wallet sees the network: `networkId` is a field of the message,
    /// right after the account, as the type lists it.
    #[test]
    fn the_typed_data_shows_the_network() {
        let v: serde_json::Value = serde_json::from_str(&grant().typed_data_json(&[7u8; 32])).unwrap();
        assert_eq!(v["message"]["networkId"], encode0x(&[5u8; 32]));
        let fields: Vec<(&str, &str)> = v["types"]["ServingGrant"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| (m["name"].as_str().unwrap(), m["type"].as_str().unwrap()))
            .collect();
        assert_eq!(
            fields,
            [
                ("purpose", "string"),
                ("account", "address"),
                ("networkId", "bytes32"),
                ("authVersion", "uint64"),
                ("keys", "ServingKey[]")
            ]
        );
    }

    /// An authorization never hashes as the validator's grant would, even
    /// with the same salt: another domain name and other types.
    #[test]
    fn an_authorization_is_never_a_validator_grant() {
        let rd = crate::network::v1_registry_domain();
        let g = ServingGrant { account: Address([1; 20]), network_id: [5; 32], auth_version: 1, keys: vec![] };
        let validator = Domain {
            name: Some("6529 Validator".into()),
            version: Some("1".into()),
            chain_id: None,
            verifying_contract: None,
            salt: Some(rd),
        };
        assert_ne!(grant_domain(&rd).separator(), validator.separator());
        assert_ne!(g.digest(&rd), digest(&validator.separator(), &g.struct_hash()));
    }
}
