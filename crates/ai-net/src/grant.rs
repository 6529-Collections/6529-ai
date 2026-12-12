//! The account's authorization as a provider document carries it, and its
//! check.
//!
//! The document carries the authorization's account, `networkId`,
//! `authVersion`, every key it lists and the wallet's signature: what the
//! wallet signed, so anyone can recover the wallet from it with `ai-keys`'
//! EIP-712 code. It leaves out each key's proof of possession, which only
//! the chain's key reservation needs; the document's own signature, made
//! for this network, proves that its signer holds its key.
//!
//! An authorization counts only on the network its `networkId` names: a
//! computer checks it against its own NETWORK_ID before it rebuilds the
//! typed data with that ID, so a grant signed for another network fails
//! either way.
//!
//! Without the chain, nothing says whether the account is a registered
//! provider, or whether a later authorization exists in a document this
//! computer hasn't fetched. The latest `authVersion` a computer has seen
//! counts.

use std::collections::BTreeSet;
use std::path::Path;

use ai_keys::eip712::{self, GrantKey, ServingGrant};
use ai_keys::grant::{self, DraftFile};
use ai_keys::hex::{decode_fixed, encode0x};
use ai_keys::provisional::{registry_domain, GRANT_KEYS_MAX};
use ai_keys::{serving, Address};
use serde::{Deserialize, Serialize};

use crate::network::NetworkId;

/// An authorization, as the network carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrantProof {
    /// The account's wallet address, `0x` hex.
    pub account: String,
    /// NETWORK_ID of the network it serves on, `0x` hex.
    pub network_id: String,
    pub auth_version: u64,
    /// Every key it lists, in its order: 32-byte Ed25519 public keys, `0x`
    /// hex.
    pub keys: Vec<String>,
    /// The wallet's 65-byte signature over the EIP-712 digest, `0x` hex.
    pub signature: String,
}

/// A [`GrantProof`] whose signature recovered to its account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedGrant {
    pub account: Address,
    pub auth_version: u64,
    pub keys: Vec<[u8; 32]>,
}

/// Compare two verified authorizations of one account on one network.
/// At a tie the shorter list wins, so an empty list always revokes.
/// Compare equal lengths by the raw key bytes in the order signed.
pub(crate) fn outranks(version: u64, keys: &[[u8; 32]], held: u64, other: &[[u8; 32]]) -> bool {
    version > held || (version == held && (keys.len(), keys) < (other.len(), other))
}

impl VerifiedGrant {
    /// Whether the authorization lists `key`.
    pub fn lists(&self, key: &[u8; 32]) -> bool {
        self.keys.contains(key)
    }
}

impl GrantProof {
    /// The proof of a signed authorization from the account folder.
    ///
    /// # Errors
    ///
    /// A draft no wallet signed, or a malformed file.
    pub fn from_draft(d: &DraftFile) -> Result<GrantProof, String> {
        if d.state != grant::SIGNED {
            return Err(format!("authorization {} of {} is not signed", d.auth_version, d.account));
        }
        let signature = d.signature.clone().ok_or_else(|| format!("{}'s authorization has no signature", d.account))?;
        Ok(GrantProof {
            account: d.account.to_ascii_lowercase(),
            network_id: d.network_id.to_ascii_lowercase(),
            auth_version: d.auth_version,
            keys: d.keys.iter().map(|k| k.pubkey.to_ascii_lowercase()).collect(),
            signature: signature.to_ascii_lowercase(),
        })
    }

    /// Checks the authorization on the network `net`: it names `net`; at
    /// most 64 keys, none twice, each an Ed25519 public key; and a wallet
    /// signature that recovers to the account over the typed data rebuilt
    /// with `net`'s NETWORK_ID, under the authorization's EIP-712 domain.
    ///
    /// # Errors
    ///
    /// The fault, in words.
    pub fn verify(&self, net: &NetworkId) -> Result<VerifiedGrant, String> {
        if !self.network_id.eq_ignore_ascii_case(&encode0x(net.id())) {
            return Err(format!(
                "authorization {} of {} is for the network {}, not this one, {} ({})",
                self.auth_version,
                self.account,
                short_id(&self.network_id),
                net.name(),
                short_id(&encode0x(net.id()))
            ));
        }
        if self.keys.len() > GRANT_KEYS_MAX {
            return Err(format!("the authorization lists {} keys, more than {GRANT_KEYS_MAX}", self.keys.len()));
        }
        let account = Address::parse(&self.account).map_err(|e| format!("the authorization's account: {e}"))?;
        let mut keys = Vec::with_capacity(self.keys.len());
        let mut seen = BTreeSet::new();
        for (i, k) in self.keys.iter().enumerate() {
            let key = decode_fixed::<32>(k).map_err(|e| format!("the authorization's key {i}: {e}"))?;
            if !serving::is_public_key(&key) || !seen.insert(key) {
                return Err(format!("the authorization's key {i} is not an Ed25519 public key, or is listed twice"));
            }
            keys.push(key);
        }
        let sig = decode_fixed::<65>(&self.signature).map_err(|e| format!("the wallet's signature: {e}"))?;
        let message = ServingGrant {
            account,
            network_id: *net.id(),
            auth_version: self.auth_version,
            keys: keys.iter().map(|&pubkey| GrantKey { pubkey }).collect(),
        };
        let signer = eip712::recover(&message.digest(&registry_domain()), &sig)
            .map_err(|e| format!("the wallet's signature: {e:?}"))?;
        if signer != account {
            return Err(format!("the authorization's signature recovers to {signer}, not to its account {account}"));
        }
        Ok(VerifiedGrant { account, auth_version: self.auth_version, keys })
    }
}

/// The first 8 hex digits of a NETWORK_ID, as identify's protocol version
/// shows them.
fn short_id(id: &str) -> String {
    id.trim_start_matches("0x").chars().take(8).collect()
}

/// The latest authorization signed on this computer for the network `net`
/// that lists `key`, from the account folder (`account/` in the data
/// folder). None when the latest one for `net` leaves the key out, or none
/// was signed.
///
/// # Errors
///
/// No authorization was signed here for `net`, and the one signed last,
/// which lists `key`, is for another network or names none. The error
/// says, in words for the log and the page, that the wallet must sign one
/// again for this network.
pub fn latest_listing(account_dir: &Path, key: &[u8; 32], net: &NetworkId) -> Result<Option<GrantProof>, String> {
    effective_listing(account_dir, key, net, |_| None).map_err(ListingError::message)
}

/// Setup can sign for this network when a verified record names another
/// or an old record predates network IDs. Neither can authorize serving here.
#[derive(Debug, PartialEq, Eq)]
pub enum ListingError {
    OtherNetwork(String),
    Invalid(String),
}

impl ListingError {
    pub fn message(self) -> String {
        match self {
            Self::OtherNetwork(s) | Self::Invalid(s) => s,
        }
    }
}

impl From<String> for ListingError {
    fn from(message: String) -> Self {
        Self::Invalid(message)
    }
}

/// Compare versions before testing membership. An authorization with no
/// keys revokes every previous listing, including ones other computers
/// still carry. With no account selected locally a peer can introduce one.
pub(crate) fn effective_listing(
    account_dir: &Path,
    key: &[u8; 32],
    net: &NetworkId,
    carried: impl FnOnce(Option<&Address>) -> Option<GrantProof>,
) -> Result<Option<GrantProof>, ListingError> {
    if let Some(d) = grant::latest_signed_for(account_dir, net.id()) {
        d.verify_signed(&registry_domain(), net.id()).map_err(|e| e.to_string())?;
        let account = d.account().map_err(|e| e.to_string())?;
        if let Some(other) = carried(Some(&account)) {
            let checked = other.verify(net)?;
            if checked.account != account {
                return Err(ListingError::Invalid("the authorization belongs to a different account".into()));
            }
            let local: Vec<_> = d.keys.iter().filter_map(|k| k.public()).collect();
            if outranks(checked.auth_version, &checked.keys, d.auth_version, &local) {
                return Ok(checked.lists(key).then_some(other));
            }
        }
        return Ok(if d.lists(key) { Some(GrantProof::from_draft(&d)?) } else { None });
    }
    if let Some(other) = carried(None) {
        return Ok(other.verify(net)?.lists(key).then_some(other));
    }
    let Some(d) = grant::latest_signed(account_dir) else { return Ok(None) };
    let listed = d.lists(key);
    let fault = d.network_fault(net.id()).ok_or_else(|| "the authorization changed during lookup".to_string())?;
    let why = format!(
        "authorization {} of {} {fault}, so it doesn't count on {}: sign it again for this network on the \
         Keys screen",
        d.auth_version,
        d.account,
        net.name()
    );
    match d.format {
        1 if d.network_id.is_empty() => {
            // Format 1 has no network to verify against. Check the saved
            // record's shape, but never use its keys or signature as a grant.
            d.account().map_err(|e| e.to_string())?;
            let sig = d.signature.as_deref().and_then(|s| grant::parse_signature(s).ok());
            if !sig.is_some_and(|s| matches!(s[64], 27 | 28)) || d.keys.iter().any(|k| k.public().is_none()) {
                return Err(ListingError::Invalid(d.format_error().to_string()));
            }
        }
        grant::DRAFT_FORMAT if !d.network_id.is_empty() => {
            let source = decode_fixed::<32>(&d.network_id)?;
            d.verify_signed(&registry_domain(), &source).map_err(|e| e.to_string())?;
        }
        grant::DRAFT_FORMAT => return Err(ListingError::Invalid(why)),
        _ => return Err(ListingError::Invalid(d.format_error().to_string())),
    }
    if listed {
        return Err(ListingError::OtherNetwork(why));
    }
    Ok(None)
}

/// A grant signed by `wallet` for `keys` on the network `net`: for tests
/// and tooling.
///
/// # Errors
///
/// A wallet secret that is no secp256k1 scalar.
pub fn sign_for_tests(
    wallet: &[u8; 32],
    net: &NetworkId,
    auth_version: u64,
    keys: &[[u8; 32]],
) -> Result<GrantProof, String> {
    let account = eip712::address_of_secret(wallet).map_err(|e| format!("{e:?}"))?;
    let message = ServingGrant {
        account,
        network_id: *net.id(),
        auth_version,
        keys: keys.iter().map(|&pubkey| GrantKey { pubkey }).collect(),
    };
    let sig = eip712::sign(wallet, &message.digest(&registry_domain())).map_err(|e| format!("{e:?}"))?;
    Ok(GrantProof {
        account: account.to_string(),
        network_id: encode0x(net.id()),
        auth_version,
        keys: keys.iter().map(|k| encode0x(k)).collect(),
        signature: encode0x(&sig),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_keys::serving::ServingKey;

    #[test]
    fn a_signed_grant_checks_and_a_changed_one_does_not() {
        let net = NetworkId::new("t").unwrap();
        let k1 = ServingKey::from_secret([1; 32]).public();
        let k2 = ServingKey::from_secret([2; 32]).public();
        let g = sign_for_tests(&[0x42; 32], &net, 3, &[k1, k2]).unwrap();
        let v = g.verify(&net).unwrap();
        assert_eq!(v.auth_version, 3);
        assert!(v.lists(&k1) && v.lists(&k2));
        let mut later = g.clone();
        later.auth_version = 4;
        assert!(later.verify(&net).unwrap_err().contains("recovers to"), "a changed version");
        let mut fewer = g.clone();
        fewer.keys.pop();
        assert!(fewer.verify(&net).is_err(), "a key left out after signing");
        let mut other = g.clone();
        other.account = Address([9; 20]).to_string();
        assert!(other.verify(&net).is_err(), "another account");
        let mut twice = g.clone();
        twice.keys.push(twice.keys[0].clone());
        assert!(twice.verify(&net).unwrap_err().contains("listed twice"));
    }

    /// A grant for one network counts on no other: by its `networkId`, and
    /// by its signature when the `networkId` is rewritten.
    #[test]
    fn a_grant_for_another_network_is_refused() {
        let t = NetworkId::new("t").unwrap();
        let u = NetworkId::new("u").unwrap();
        let k = ServingKey::from_secret([1; 32]).public();
        let g = sign_for_tests(&[0x42; 32], &t, 1, &[k]).unwrap();
        let e = g.verify(&u).unwrap_err();
        assert!(e.contains(&format!("is for the network {}, not this one, u ({})", t.tag(), u.tag())), "{e}");
        let mut moved = g.clone();
        moved.network_id = encode0x(u.id());
        assert!(moved.verify(&u).unwrap_err().contains("recovers to"), "the signature is t's");
        assert!(sign_for_tests(&[0x42; 32], &u, 1, &[k]).unwrap().verify(&u).is_ok());
    }

    /// The vector file's grant on the network named 6529-ai-test-1 checks
    /// here as the document carries it: this crate derives that network's
    /// ID as `ai-keys` does.
    #[test]
    fn the_vector_files_grant_checks_on_its_network() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../ai-keys/tests/vectors/authorization.json");
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let n = &v["networks"][0];
        let net = NetworkId::new(n["name"].as_str().unwrap()).unwrap();
        assert_eq!(n["network_id"], encode0x(net.id()));
        let g = GrantProof {
            account: v["account"].as_str().unwrap().into(),
            network_id: n["network_id"].as_str().unwrap().into(),
            auth_version: 1,
            keys: v["serving_keys"].as_array().unwrap().iter().map(|k| k["pubkey"].as_str().unwrap().into()).collect(),
            signature: n["wallet_signature"].as_str().unwrap().into(),
        };
        assert!(g.verify(&net).is_ok());
        assert!(g.verify(&NetworkId::new("6529-ai-test-2").unwrap()).is_err());
    }

    /// The account folder's authorization serves on its own network; one
    /// signed for another, or before authorizations named one, says it
    /// must be signed again.
    #[test]
    fn the_folders_authorization_serves_on_its_own_network() {
        use ai_keys::grant::{DraftRequest, KeySpec};
        let dir = std::env::temp_dir().join(format!("ai-net-grant-listing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (t, u) = (NetworkId::new("lab-t").unwrap(), NetworkId::new("lab-u").unwrap());
        let me = ServingKey::from_secret([1; 32]);
        let wallet = ai_keys::keccak256(b"cow");
        let account = eip712::address_of_secret(&wallet).unwrap();
        let req = DraftRequest { account, keys: vec![KeySpec::Key(encode0x(&me.public()))], revoke: false };
        let rd = registry_domain();
        assert_eq!(latest_listing(&dir, &me.public(), &t), Ok(None));
        let (_, d) = grant::draft(&dir, &rd, t.id(), &me, &req, 1).unwrap();
        let sig = eip712::sign(&wallet, &decode_fixed::<32>(&d.digest).unwrap()).unwrap();
        grant::import(&dir, &rd, t.id(), &account, None, sig, 2).unwrap();
        let on_t = latest_listing(&dir, &me.public(), &t).unwrap().unwrap();
        assert!(on_t.verify(&t).is_ok());
        let choose = |proof: GrantProof| effective_listing(&dir, &me.public(), &t, |_| Some(proof));
        assert_eq!(choose(on_t.clone()).unwrap(), Some(on_t.clone()));
        assert_eq!(choose(sign_for_tests(&wallet, &t, 1, &[]).unwrap()), Ok(None));
        assert_eq!(choose(sign_for_tests(&wallet, &t, 2, &[]).unwrap()).unwrap(), None);
        assert!(choose(sign_for_tests(&wallet, &u, 3, &[me.public()]).unwrap()).is_err());
        let e = latest_listing(&dir, &me.public(), &u).unwrap_err();
        assert_eq!(
            e,
            format!(
                "authorization 1 of {account} was signed for another network, so it doesn't count on lab-u: sign it \
                 again for this network on the Keys screen"
            )
        );
        assert_eq!(latest_listing(&dir, &ServingKey::from_secret([2; 32]).public(), &u), Ok(None), "another key");
        let revoke = DraftRequest { account, keys: vec![], revoke: true };
        let (_, stop) = grant::draft(&dir, &rd, t.id(), &me, &revoke, 1).unwrap();
        let sig = eip712::sign(&wallet, &decode_fixed::<32>(&stop.digest).unwrap()).unwrap();
        grant::import(&dir, &rd, t.id(), &account, None, sig, 1).unwrap();
        assert_eq!(latest_listing(&dir, &me.public(), &t), Ok(None));
        assert_eq!(choose(on_t).unwrap(), None, "an older peer listing cannot undo a local revocation");
        let renewed = sign_for_tests(&wallet, &t, 3, &[me.public()]).unwrap();
        assert_eq!(choose(renewed.clone()).unwrap(), Some(renewed));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tie_lists_the_same_key_on_both_computers() {
        use ai_keys::grant::{DraftRequest, KeySpec};
        let net = NetworkId::new("lab-t").unwrap();
        let wallet = ai_keys::keccak256(b"two computers");
        let account = eip712::address_of_secret(&wallet).unwrap();
        let rd = registry_domain();
        let a = ServingKey::from_secret([1; 32]);
        let b = ServingKey::from_secret([2; 32]);
        let first = a.public().min(b.public());
        for (me, peer) in [(&a, &b), (&b, &a)] {
            let dir = std::env::temp_dir().join(format!("ai-net-grant-tie-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let req = DraftRequest { account, keys: vec![KeySpec::Key(encode0x(&me.public()))], revoke: false };
            let (_, d) = grant::draft(&dir, &rd, net.id(), me, &req, 1).unwrap();
            let sig = eip712::sign(&wallet, &decode_fixed::<32>(&d.digest).unwrap()).unwrap();
            grant::import(&dir, &rd, net.id(), &account, None, sig, 2).unwrap();
            let local = GrantProof::from_draft(&grant::latest_signed_for(&dir, net.id()).unwrap()).unwrap();
            let carried = sign_for_tests(&wallet, &net, 1, &[peer.public()]).unwrap();
            assert_eq!(local.auth_version, 1);
            for key in [me.public(), peer.public()] {
                let got = effective_listing(&dir, &key, &net, |_| Some(carried.clone())).unwrap();
                assert_eq!(got.is_some(), key == first);
            }
            let later = sign_for_tests(&wallet, &net, 2, &[peer.public()]).unwrap();
            assert_eq!(effective_listing(&dir, &me.public(), &net, |_| Some(later)), Ok(None));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
