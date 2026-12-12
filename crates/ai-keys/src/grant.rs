//! Drafts and signed authorizations, kept in `account/` in the data folder.
//!
//! A draft lives in `account/<account>-<authVersion>.json` ([`DraftFile`]):
//! the network it is for, the EIP-712 typed data and its digest, and every
//! key with its proof for the account on that network (a grant on the wire
//! carries the proofs; the typed data does not). [`import`] adds the
//! wallet's signature, builds the [`Grant`], checks it ([`validate_grant`]),
//! and keeps it in the same file. The typed data is also written beside the
//! draft as `<account>-<authVersion>.typed-data.json`, for signing tools
//! such as Foundry's `cast wallet sign --data --from-file`.
//!
//! An authorization serves on the one network it names. One kept here for
//! another network, or written before authorizations named one (format 1,
//! with no `networkId`), stays in the folder and serves nowhere until the
//! wallet signs a new one for this network ([`DraftFile::network_fault`]).
//!
//! Nothing here sends an authorization anywhere: `published` stays false.
//! While this computer serves on the network without the chain, `ai-net`
//! puts the authorization in its provider document.
//!
//! Copied from the 6529 validator (Apache-2.0) and changed for 6529 AI.
//! `crates/ai-keys/copied.tsv` names the source file and commit, and what
//! changed.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::grants::{validate_grant, Grant, GrantError, SignedKey};
use crate::hex::{decode_fixed, encode0x};
use crate::provisional::GRANT_KEYS_MAX;
use crate::serving::{self, ServingKey};
use crate::{eip712, files, Address, B32};

/// The draft file's format: 2 since authorizations name their network.
pub const DRAFT_FORMAT: u32 = 2;

/// A draft that waits for the wallet's signature.
pub const DRAFT: &str = "DRAFT";
/// A draft the wallet signed, checked and kept.
pub const SIGNED: &str = "SIGNED";

/// Why a draft or an import was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fail {
    /// The request itself is wrong: fix it and ask again.
    Usage(String),
    /// The request clashes with what is kept here.
    Conflict(String),
    /// The account folder could not be read or written.
    Io(String),
}

impl Fail {
    pub fn msg(&self) -> &str {
        match self {
            Fail::Usage(m) | Fail::Conflict(m) | Fail::Io(m) => m,
        }
    }
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.msg())
    }
}

pub type Res<T> = Result<T, Fail>;

/// The last 8 hex digits of a public key: the key's code on the page.
pub fn key_code(pubkey: &[u8; 32]) -> String {
    let h = crate::hex::encode(pubkey);
    h[h.len() - 8..].to_string()
}

/// One key of a draft.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftKey {
    /// The 32-byte Ed25519 public key, `0x` hex.
    pub pubkey: String,
    /// The key's proof for the draft's account and network, `0x` hex.
    pub pop: String,
    /// Held on this machine (else from a join code, or kept from the
    /// account's authorization before).
    pub local: bool,
}

/// `account/<account>-<authVersion>.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftFile {
    /// [`DRAFT_FORMAT`].
    pub format: u32,
    /// The EIP-712 domain's salt.
    pub registry_domain: String,
    /// NETWORK_ID of the network the authorization names, `0x` hex. Empty
    /// in a file of format 1, written before authorizations named one.
    #[serde(default)]
    pub network_id: String,
    /// The signing wallet.
    pub account: String,
    /// `authVersion`.
    pub auth_version: u64,
    /// The keys, in the authorization's order. Empty: every key stops.
    pub keys: Vec<DraftKey>,
    /// The `eth_signTypedData_v4` payload.
    pub typed_data: serde_json::Value,
    /// The EIP-712 digest: `grantHash` once signed.
    pub digest: String,
    /// [`DRAFT`] or [`SIGNED`].
    pub state: String,
    /// The wallet's signature, 65 bytes `0x` hex, once signed.
    #[serde(default)]
    pub signature: Option<String>,
    /// `grantHash`, once signed.
    #[serde(default)]
    pub grant_hash: Option<String>,
    /// Whether a network has it. Always false: none exists yet.
    #[serde(default)]
    pub published: bool,
    /// When drafted, Unix seconds.
    pub created_unix: u64,
    /// When signed.
    #[serde(default)]
    pub signed_unix: Option<u64>,
}

impl DraftKey {
    fn signed_key(&self) -> Res<SignedKey> {
        let pubkey = decode_fixed::<32>(&self.pubkey).map_err(|e| Fail::Conflict(format!("pubkey: {e}")))?;
        let pop = decode_fixed::<64>(&self.pop).map_err(|e| Fail::Conflict(format!("pop: {e}")))?;
        Ok(SignedKey { pubkey, pop })
    }

    /// The public key, as bytes.
    pub fn public(&self) -> Option<[u8; 32]> {
        decode_fixed::<32>(&self.pubkey).ok()
    }
}

/// What [`DraftFile::check`] and the page say of a draft made before
/// authorizations named a network.
const NAMES_NO_NETWORK: &str = "was signed before authorizations named a network";
/// What they say of one for another network.
const FOR_ANOTHER_NETWORK: &str = "was signed for another network";

impl DraftFile {
    /// A new draft for the network `network_id`: the typed data and digest
    /// of the message.
    ///
    /// # Errors
    ///
    /// A malformed key.
    pub fn new(
        registry_domain: &B32,
        network_id: &B32,
        account: &Address,
        auth_version: u64,
        keys: Vec<DraftKey>,
        now: u64,
    ) -> Res<Self> {
        let mut d = DraftFile {
            format: DRAFT_FORMAT,
            registry_domain: encode0x(registry_domain),
            network_id: encode0x(network_id),
            account: account.to_string(),
            auth_version,
            keys,
            typed_data: serde_json::Value::Null,
            digest: String::new(),
            state: DRAFT.into(),
            signature: None,
            grant_hash: None,
            published: false,
            created_unix: now,
            signed_unix: None,
        };
        let msg = d.message()?;
        d.typed_data = serde_json::from_str(&msg.typed_data_json(registry_domain))
            .map_err(|e| Fail::Io(format!("typed data: {e}")))?;
        d.digest = encode0x(&msg.digest(registry_domain));
        Ok(d)
    }

    /// The account.
    ///
    /// # Errors
    ///
    /// A malformed file.
    pub fn account(&self) -> Res<Address> {
        Address::parse(&self.account).map_err(Fail::Conflict)
    }

    /// Whether it names the network `network_id`.
    pub fn names_network(&self, network_id: &B32) -> bool {
        self.network_id.eq_ignore_ascii_case(&encode0x(network_id))
    }

    /// Why it can't serve on the network `network_id`, as words that follow
    /// "authorization 3 of 0x...": signed for another network, or before
    /// authorizations named one. None when it names that network.
    pub fn network_fault(&self, network_id: &B32) -> Option<&'static str> {
        if self.names_network(network_id) {
            None
        } else if self.network_id.is_empty() {
            Some(NAMES_NO_NETWORK)
        } else {
            Some(FOR_ANOTHER_NETWORK)
        }
    }

    /// The EIP-712 message.
    ///
    /// # Errors
    ///
    /// A malformed key or field, or a file that names no network.
    pub fn message(&self) -> Res<eip712::ServingGrant> {
        let mut ks = Vec::with_capacity(self.keys.len());
        for k in &self.keys {
            let pubkey = decode_fixed::<32>(&k.pubkey).map_err(|e| Fail::Conflict(format!("pubkey: {e}")))?;
            ks.push(eip712::GrantKey { pubkey });
        }
        let network_id = decode_fixed::<32>(&self.network_id).map_err(|_| {
            Fail::Conflict(format!("Authorization number {} names no network. Draft it again.", self.auth_version))
        })?;
        Ok(eip712::ServingGrant { account: self.account()?, network_id, auth_version: self.auth_version, keys: ks })
    }

    /// The typed data as the wallet gets it: the text `eth_signTypedData_v4`
    /// takes.
    pub fn typed_data_text(&self) -> String {
        serde_json::to_string_pretty(&self.typed_data).unwrap_or_default()
    }

    /// Checks that the file is for this network family and this network,
    /// and that its typed data and digest are its message's.
    ///
    /// # Errors
    ///
    /// Another family or network, or a file edited by hand.
    pub fn check(&self, registry_domain: &B32, network_id: &B32) -> Res<()> {
        if !self.registry_domain.eq_ignore_ascii_case(&encode0x(registry_domain)) {
            return Err(Fail::Conflict(format!(
                "this draft is for the network family whose salt is {}, not this one's",
                self.registry_domain
            )));
        }
        if let Some(fault) = self.network_fault(network_id) {
            let fault = if self.state == DRAFT { fault.replace("was signed", "was drafted") } else { fault.into() };
            return Err(Fail::Conflict(format!(
                "Authorization number {} of {} {fault}. Draft it again for this network.",
                self.auth_version, self.account
            )));
        }
        let msg = self.message()?;
        if !encode0x(&msg.digest(registry_domain)).eq_ignore_ascii_case(&self.digest) {
            return Err(Fail::Conflict("This file changed after it was drafted. Draft it again.".into()));
        }
        let typed: serde_json::Value =
            serde_json::from_str(&msg.typed_data_json(registry_domain)).map_err(|e| Fail::Conflict(e.to_string()))?;
        if typed != self.typed_data {
            return Err(Fail::Conflict("This file changed after it was drafted. Draft it again.".into()));
        }
        Ok(())
    }

    /// Name the file when an old record is damaged or its format is unsupported.
    pub fn format_error(&self) -> Fail {
        let account = match self.account() {
            Ok(account) => account,
            Err(e) => return e,
        };
        let n = self.auth_version;
        if self.format > DRAFT_FORMAT {
            Fail::Conflict(format!(
                "account/{account}-{n}.json was saved by a newer release of 6529 AI. \
                 Install the newest release from 6529.io/ai now."
            ))
        } else {
            Fail::Conflict(format!(
                "Authorization number {n} of {account} is damaged: account/{account}-{n}.json. \
                 Move the file out of the account folder, then try again."
            ))
        }
    }

    /// Recheck the saved signature and every key's proof before using the
    /// authorization or carrying any of its keys into a new one.
    ///
    /// # Errors
    ///
    /// The authorization is unsigned, changed or for a different network.
    pub fn verify_signed(&self, rd: &B32, nid: &B32) -> Res<()> {
        if self.format != DRAFT_FORMAT {
            return Err(self.format_error());
        }
        self.check(rd, nid)?;
        let signature = self
            .signature
            .as_deref()
            .filter(|_| self.state == SIGNED)
            .ok_or_else(|| Fail::Conflict("the authorization has no signature".into()))?;
        let grant = self.grant(parse_signature(signature)?)?;
        validate_grant(&grant, rd, nid).map_err(|e| Fail::Conflict(e.to_string()))?;
        Ok(())
    }

    /// The [`Grant`] with `signature`.
    ///
    /// # Errors
    ///
    /// A malformed key, or a file that names no network.
    pub fn grant(&self, signature: [u8; 65]) -> Res<Grant> {
        let msg = self.message()?;
        let keys = self.keys.iter().map(DraftKey::signed_key).collect::<Res<Vec<_>>>()?;
        Ok(Grant {
            account: msg.account,
            network_id: msg.network_id,
            auth_version: msg.auth_version,
            keys,
            wallet_signature: signature,
        })
    }

    /// Whether it lists `pubkey`.
    pub fn lists(&self, pubkey: &[u8; 32]) -> bool {
        self.keys.iter().any(|k| k.public().as_ref() == Some(pubkey))
    }
}

/// Every draft in `dir`, by path, sorted by account then authVersion.
pub fn drafts(dir: &Path) -> Vec<(PathBuf, DraftFile)> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !name.ends_with(".json") || name.ends_with(".typed-data.json") || name.starts_with('.') {
            continue;
        }
        if let Ok(d) = std::fs::read_to_string(&p)
            .map_err(|e| e.to_string())
            .and_then(|t| serde_json::from_str::<DraftFile>(&t).map_err(|e| e.to_string()))
        {
            out.push((p, d));
        }
    }
    out.sort_by(|a, b| (a.1.account.as_str(), a.1.auth_version).cmp(&(b.1.account.as_str(), b.1.auth_version)));
    out
}

/// The account's signed authorization for the network `network_id` with
/// the greatest `authVersion`.
pub fn latest_for(dir: &Path, account: &Address, network_id: &B32) -> Option<DraftFile> {
    let a = account.to_string();
    drafts(dir)
        .into_iter()
        .map(|(_, d)| d)
        .filter(|d| d.state == SIGNED && d.account.eq_ignore_ascii_case(&a) && d.names_network(network_id))
        .max_by_key(|d| d.auth_version)
}

/// The greatest `authVersion` the account signed here, for any network,
/// or 0. Drafts are numbered above it, so no two files share a name.
fn last_number(dir: &Path, account: &Address) -> u64 {
    let a = account.to_string();
    drafts(dir)
        .into_iter()
        .filter(|(_, d)| d.state == SIGNED && d.account.eq_ignore_ascii_case(&a))
        .map(|(_, d)| d.auth_version)
        .max()
        .unwrap_or(0)
}

// Local time selects the account and network this computer serves.
// Within that pair only the signed version counts. A clock correction
// must never bring back a key a later version removed.
fn selected(dir: &Path, network: Option<&B32>) -> Option<DraftFile> {
    let all = drafts(dir);
    let (_, last) = all
        .iter()
        .filter(|(_, d)| d.state == SIGNED && network.is_none_or(|id| d.names_network(id)))
        .max_by_key(|(_, d)| (d.signed_unix.unwrap_or(0), d.auth_version))?;
    all.iter()
        .map(|(_, d)| d)
        .filter(|d| {
            d.state == SIGNED
                && d.account.eq_ignore_ascii_case(&last.account)
                && d.network_id.eq_ignore_ascii_case(&last.network_id)
        })
        .max_by_key(|d| d.auth_version)
        .cloned()
}

/// The highest signed version for the account and network used last.
pub fn latest_signed(dir: &Path) -> Option<DraftFile> {
    selected(dir, None)
}

/// The highest signed version for the account used last on `network_id`.
pub fn latest_signed_for(dir: &Path, network_id: &B32) -> Option<DraftFile> {
    selected(dir, Some(network_id))
}

/// The authorization the page shows on the network `network_id`: the one
/// signed last for it, or else the one signed last for any network, which
/// [`DraftFile::network_fault`] says must be signed again.
pub fn shown(dir: &Path, network_id: &B32) -> Option<DraftFile> {
    latest_signed_for(dir, network_id).or_else(|| latest_signed(dir))
}

/// Whether a draft in `all` was abandoned: no wallet will sign it any more,
/// because its account already holds a signed authorization at its
/// `authVersion` or later.
pub fn abandoned(all: &[(PathBuf, DraftFile)], d: &DraftFile) -> bool {
    d.state == DRAFT
        && all.iter().any(|(_, o)| {
            o.state == SIGNED && o.account.eq_ignore_ascii_case(&d.account) && o.auth_version >= d.auth_version
        })
}

/// Removes the abandoned drafts of `dir` ([`abandoned`]) and their typed
/// data; returns how many.
pub fn remove_abandoned(dir: &Path) -> usize {
    let all = drafts(dir);
    let mut n = 0;
    for (path, d) in &all {
        if !abandoned(&all, d) {
            continue;
        }
        if std::fs::remove_file(path).is_ok() {
            n += 1;
        }
        if let Ok(a) = d.account() {
            let _ = std::fs::remove_file(typed_data_path(dir, &a, d.auth_version));
        }
    }
    n
}

/// The path of a draft.
pub fn draft_path(dir: &Path, account: &Address, auth_version: u64) -> PathBuf {
    dir.join(format!("{account}-{auth_version}.json"))
}

/// The path of the typed data beside a draft.
pub fn typed_data_path(dir: &Path, account: &Address, auth_version: u64) -> PathBuf {
    dir.join(format!("{account}-{auth_version}.typed-data.json"))
}

fn save(dir: &Path, d: &DraftFile) -> Res<PathBuf> {
    let account = d.account()?;
    let path = draft_path(dir, &account, d.auth_version);
    let text = serde_json::to_string_pretty(d).map_err(|e| Fail::Io(e.to_string()))?;
    files::write_private(&path, text.as_bytes()).map_err(|e| Fail::Io(format!("{}: {e}", path.display())))?;
    let tpath = typed_data_path(dir, &account, d.auth_version);
    files::write_private(&tpath, d.typed_data_text().as_bytes())
        .map_err(|e| Fail::Io(format!("{}: {e}", tpath.display())))?;
    Ok(path)
}

/// Another computer's key, as it offers itself for one account on one
/// network: its public key, its proof that it holds the key, the account
/// and the network's NETWORK_ID. Nothing in it can sign anything, so it is
/// safe to copy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinCode {
    pub pubkey: String,
    pub pop: String,
    pub account: String,
    #[serde(rename = "networkId")]
    pub network_id: String,
}

impl JoinCode {
    /// Reads a join code from the line the other computer shows.
    ///
    /// # Errors
    ///
    /// Not a join code.
    pub fn parse(text: &str) -> Result<JoinCode, String> {
        serde_json::from_str(text.trim())
            .map_err(|_| "That isn't a join code: copy the whole line the other computer shows.".into())
    }

    /// The key, its proof and its account, once the code names the network
    /// `network_id` and its proof verifies there.
    ///
    /// # Errors
    ///
    /// A malformed field, another network, or a proof that does not verify.
    pub fn check(&self, registry_domain: &B32, network_id: &B32) -> Result<([u8; 32], [u8; 64], Address), String> {
        let pubkey = decode_fixed::<32>(&self.pubkey).map_err(|e| format!("the join code's key: {e}"))?;
        let pop = decode_fixed::<64>(&self.pop).map_err(|e| format!("the join code's proof: {e}"))?;
        let account = Address::parse(&self.account)?;
        if !serving::is_public_key(&pubkey) {
            return Err(format!("the join code's key {} is not an Ed25519 public key", key_code(&pubkey)));
        }
        if !self.network_id.eq_ignore_ascii_case(&encode0x(network_id)) {
            return Err(format!(
                "the join code of key {} is for another network than this computer's: make it again on a computer \
                 on the same network",
                key_code(&pubkey)
            ));
        }
        if !serving::verify_pop(registry_domain, network_id, &pubkey, &account, &pop) {
            return Err(format!(
                "the join code's proof does not verify for key {} and {account}: copy the code again",
                key_code(&pubkey)
            ));
        }
        Ok((pubkey, pop, account))
    }
}

/// This computer's join code for `account` on the network `network_id`.
pub fn join_code(serving: &ServingKey, registry_domain: &B32, network_id: &B32, account: &Address) -> JoinCode {
    JoinCode {
        pubkey: encode0x(&serving.public()),
        pop: encode0x(&serving.pop(registry_domain, network_id, account)),
        account: account.to_string(),
        network_id: encode0x(network_id),
    }
}

/// A key the draft names.
#[derive(Clone, Debug)]
pub enum KeySpec {
    /// By its public key: this computer's, or one the account's latest
    /// authorization here for this network lists.
    Key(String),
    /// Another computer's key, by its join code.
    Code(JoinCode),
}

/// What to draft.
#[derive(Clone, Debug)]
pub struct DraftRequest {
    /// The signing wallet.
    pub account: Address,
    /// The keys, in order (empty with `revoke`).
    pub keys: Vec<KeySpec>,
    /// An authorization with no keys: every key of the account stops.
    pub revoke: bool,
}

/// The keys of a request, each with its proof for the account on the
/// network `nid`.
fn resolve_keys(
    serving: &ServingKey,
    held: Option<&DraftFile>,
    rd: &B32,
    nid: &B32,
    req: &DraftRequest,
) -> Res<Vec<DraftKey>> {
    if req.revoke && !req.keys.is_empty() {
        return Err(Fail::Usage("revoke drafts an authorization with no keys, so name no keys".into()));
    }
    if !req.revoke && req.keys.is_empty() {
        return Err(Fail::Usage("name the keys, or ask to revoke every key".into()));
    }
    if req.keys.len() > GRANT_KEYS_MAX {
        return Err(Fail::Usage(format!(
            "An authorization lists at most {GRANT_KEYS_MAX} keys, and {} were given.",
            req.keys.len()
        )));
    }
    let mine = serving.public();
    let mut out: Vec<DraftKey> = Vec::new();
    for spec in &req.keys {
        let k = match spec {
            KeySpec::Key(text) => {
                let pubkey = decode_fixed::<32>(text.trim()).map_err(|e| {
                    Fail::Usage(format!("key {text:?}: an Ed25519 public key is 0x and 64 hex digits: {e}"))
                })?;
                if pubkey == mine {
                    DraftKey {
                        pubkey: encode0x(&pubkey),
                        pop: encode0x(&serving.pop(rd, nid, &req.account)),
                        local: true,
                    }
                } else if let Some(kept) = held.and_then(|h| h.keys.iter().find(|k| k.public() == Some(pubkey))) {
                    DraftKey { local: false, ..kept.clone() }
                } else {
                    return Err(Fail::Usage(format!(
                        "key {} is neither this computer's nor in {}'s latest authorization here for this \
                         network: add it with its join code",
                        key_code(&pubkey),
                        req.account
                    )));
                }
            }
            KeySpec::Code(code) => {
                let (pubkey, pop, account) = code.check(rd, nid).map_err(Fail::Usage)?;
                if account != req.account {
                    return Err(Fail::Usage(format!(
                        "a join code is for {account}, not {}: on the other computer, make it for {}",
                        req.account, req.account
                    )));
                }
                DraftKey { pubkey: encode0x(&pubkey), pop: encode0x(&pop), local: pubkey == mine }
            }
        };
        if out.iter().any(|o| o.pubkey.eq_ignore_ascii_case(&k.pubkey)) {
            let code = k.public().map(|p| key_code(&p)).unwrap_or_default();
            return Err(Fail::Usage(format!("key {code} is listed twice")));
        }
        out.push(k);
    }
    Ok(out)
}

/// Drafts an authorization for the network `nid` and saves it. Its
/// `authVersion` is one above the account's latest signed here, for any
/// network, and a draft at that number that no wallet signed yet is
/// replaced. A key kept by its public key comes, with its proof, from the
/// account's latest authorization for this network.
///
/// # Errors
///
/// A key that can't be listed, or a folder that can't be written.
pub fn draft(
    dir: &Path,
    rd: &B32,
    nid: &B32,
    serving: &ServingKey,
    req: &DraftRequest,
    now: u64,
) -> Res<(PathBuf, DraftFile)> {
    let held = latest_for(dir, &req.account, nid);
    // A damaged record cannot supply keys to a new draft. Keep the
    // owner's ability to revoke every key, which copies nothing.
    if let Some(saved) = held.as_ref().filter(|_| !req.revoke) {
        saved.verify_signed(rd, nid)?;
    }
    let keys = resolve_keys(serving, held.as_ref(), rd, nid, req)?;
    let auth_version = last_number(dir, &req.account)
        .checked_add(1)
        .ok_or_else(|| Fail::Conflict("no authorization number remains for this account".into()))?;
    let existing = draft_path(dir, &req.account, auth_version);
    let file = format!("account/{}-{auth_version}.json", req.account);
    let remedy = "Restore the file or move it out of the account folder, then try again.";
    // An unreadable signed file can be missing from the draft listing.
    // Never replace it with a fresh draft at the same number.
    match std::fs::read(&existing) {
        Ok(bytes) => {
            let old = serde_json::from_slice::<DraftFile>(&bytes)
                .map_err(|_| Fail::Conflict(format!("Can't read {file}. {remedy}")))?;
            if old.state != DRAFT {
                return Err(Fail::Conflict(format!(
                    "Authorization number {auth_version} of {} is already signed. Draft again.",
                    req.account
                )));
            }
            if old.signature.is_some() || old.account().ok() != Some(req.account) || old.auth_version != auth_version {
                return Err(Fail::Conflict(format!("The saved draft doesn't match {file}. {remedy}")));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(Fail::Io(format!("Can't read {file}. {remedy}"))),
    }
    let d = DraftFile::new(rd, nid, &req.account, auth_version, keys, now)?;
    let path = save(dir, &d)?;
    Ok((path, d))
}

/// A wallet signature from text: 65 bytes of hex, `0x` optional, or JSON
/// with a `signature` (or `result`) field. `v` of 0 or 1 becomes 27 or 28.
///
/// # Errors
///
/// Anything else.
pub fn parse_signature(text: &str) -> Res<[u8; 65]> {
    let t = text.trim();
    let hexs = if t.starts_with('{') {
        let v: serde_json::Value = serde_json::from_str(t).map_err(|e| Fail::Usage(format!("signature JSON: {e}")))?;
        v.get("signature")
            .or_else(|| v.get("result"))
            .and_then(|s| s.as_str())
            .ok_or_else(|| Fail::Usage("signature JSON without a \"signature\" field".into()))?
            .to_string()
    } else {
        t.split_whitespace().collect()
    };
    let b = crate::hex::decode(hexs.trim_start_matches("0x")).map_err(|_| {
        Fail::Usage(
            "That isn't a wallet signature. Paste the 0x code your wallet gave you, 132 characters long.".into(),
        )
    })?;
    let mut sig: [u8; 65] = b.try_into().map_err(|b: Vec<u8>| {
        Fail::Usage(format!(
            "That signature is {} bytes long, and a wallet signature is 65: 0x and 130 more characters.",
            b.len()
        ))
    })?;
    if sig[64] < 2 {
        sig[64] += 27;
    }
    Ok(sig)
}

/// The draft [`import`] works on: `auth_version`, or the highest drafted for
/// the account.
///
/// # Errors
///
/// No such draft.
pub fn find_draft(dir: &Path, account: &Address, auth_version: Option<u64>) -> Res<(PathBuf, DraftFile)> {
    let a = account.to_string();
    let mine: Vec<(PathBuf, DraftFile)> =
        drafts(dir).into_iter().filter(|(_, d)| d.account.eq_ignore_ascii_case(&a)).collect();
    let found = match auth_version {
        Some(v) => mine.into_iter().find(|(_, d)| d.auth_version == v),
        None => mine.into_iter().max_by_key(|(_, d)| d.auth_version),
    };
    found.ok_or_else(|| {
        Fail::Usage(format!(
            "No authorization was drafted for {account}{}. Draft one first.",
            auth_version.map(|v| format!(" with number {v}")).unwrap_or_default(),
        ))
    })
}

fn grant_error_words(e: &GrantError, draft: &DraftFile, digest: &B32, sig: &[u8; 65]) -> String {
    match e {
        GrantError::WrongSigner => {
            let by = eip712::recover(digest, sig).map(|a| a.to_string()).unwrap_or_else(|_| "nobody".into());
            format!(
                "the signature is by {by}, not by {}: sign with the wallet the draft names (or draft for {by})",
                draft.account
            )
        }
        GrantError::WalletSignature(r) => format!("the wallet signature is malformed ({r})"),
        GrantError::BadPop(i) => format!(
            "key {}'s proof does not verify for {} on this network (was its join code made for this account, on \
             this network?)",
            draft.keys.get(*i).and_then(DraftKey::public).map(|p| key_code(&p)).unwrap_or_default(),
            draft.account
        ),
        GrantError::OtherNetwork => {
            format!("authorization number {} is for another network: draft it again for this one", draft.auth_version)
        }
        other => other.to_string(),
    }
}

/// Imports `signature` into the draft, checks the grant on the network
/// `nid`, and keeps it.
///
/// # Errors
///
/// No such draft, a draft edited since or made for another network, another
/// signature already there, or a grant that isn't valid: above all, a
/// signature by any wallet but the account's.
pub fn import(
    dir: &Path,
    rd: &B32,
    nid: &B32,
    account: &Address,
    auth_version: Option<u64>,
    signature: [u8; 65],
    now: u64,
) -> Res<DraftFile> {
    let (_, mut d) = find_draft(dir, account, auth_version)?;
    d.check(rd, nid)?;
    if d.state != DRAFT && d.signature.as_deref() != Some(&encode0x(&signature)) {
        return Err(Fail::Conflict(format!(
            "Authorization number {} of {} already has another signature. Draft again.",
            d.auth_version, d.account
        )));
    }
    let grant = d.grant(signature)?;
    let digest = grant.grant_hash(rd);
    let valid =
        validate_grant(&grant, rd, nid).map_err(|e| Fail::Usage(grant_error_words(&e, &d, &digest, &signature)))?;
    if d.state == DRAFT {
        d.state = SIGNED.into();
        d.signature = Some(encode0x(&signature));
        d.grant_hash = Some(encode0x(&valid.grant_hash()));
        d.signed_unix = Some(now);
        save(dir, &d)?;
    }
    remove_abandoned(dir);
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eip712::{address_of_secret, sign};
    use crate::keccak256;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ai-keys-grant-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn rd() -> B32 {
        crate::provisional::registry_domain()
    }

    /// A network's NETWORK_ID, as `ai-net` derives one from a name.
    fn net(name: &str) -> B32 {
        crate::network::network_id(name, &keccak256(format!("{name} no genesis").as_bytes()))
    }

    fn nid() -> B32 {
        net("6529-ai-test-1")
    }

    /// The test wallet: EIP-712's example signer, `keccak256("cow")`.
    fn wallet() -> ([u8; 32], Address) {
        let secret = keccak256(b"cow");
        (secret, address_of_secret(&secret).unwrap())
    }

    fn req(account: Address, keys: Vec<KeySpec>) -> DraftRequest {
        DraftRequest { account, keys, revoke: false }
    }

    fn sign_draft(secret: &[u8; 32], d: &DraftFile) -> [u8; 65] {
        sign(secret, &decode_fixed::<32>(&d.digest).unwrap()).unwrap()
    }

    #[test]
    fn a_blocked_draft_names_the_file_and_how_to_retry_without_overwriting_it() {
        let dir = temp("blocked");
        let me = ServingKey::from_secret([1; 32]);
        let (_, account) = wallet();
        let request = req(account, vec![KeySpec::Key(encode0x(&me.public()))]);
        let (path, mut saved) = draft(&dir, &rd(), &nid(), &me, &request, 1).unwrap();
        let original = std::fs::read(&path).unwrap();
        saved.auth_version = 2;
        let mut wrong = saved.clone();
        wrong.auth_version = 1;
        wrong.account = "invalid".into();
        for (bytes, why) in [
            (b"{".to_vec(), "Can't read"),
            (serde_json::to_vec(&saved).unwrap(), "The saved draft doesn't match"),
            (serde_json::to_vec(&wrong).unwrap(), "The saved draft doesn't match"),
        ] {
            std::fs::write(&path, &bytes).unwrap();
            let error = draft(&dir, &rd(), &nid(), &me, &request, 2).unwrap_err();
            assert_eq!(
                error,
                Fail::Conflict(format!(
                    "{why} account/{account}-1.json. Restore the file or move it out of the account folder, then try again."
                ))
            );
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
        std::fs::write(&path, original).unwrap();
        assert_eq!(draft(&dir, &rd(), &nid(), &me, &request, 3).unwrap().0, path);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_signed_authorization_needs_the_current_format_even_when_the_network_matches() {
        let dir = temp("signed-format");
        let me = ServingKey::from_secret([1; 32]);
        let (secret, account) = wallet();
        let request = req(account, vec![KeySpec::Key(encode0x(&me.public()))]);
        let (_, d) = draft(&dir, &rd(), &nid(), &me, &request, 1).unwrap();
        let mut signed = import(&dir, &rd(), &nid(), &account, None, sign_draft(&secret, &d), 2).unwrap();
        signed.verify_signed(&rd(), &nid()).unwrap();
        signed.account[2..].make_ascii_uppercase();
        for format in [0, 1, 3, u32::MAX] {
            signed.format = format;
            assert!(signed.names_network(&nid()));
            let Err(Fail::Conflict(why)) = signed.verify_signed(&rd(), &nid()) else {
                panic!("expected a conflict for format {format}");
            };
            let expected = if format > DRAFT_FORMAT {
                format!(
                    "account/{account}-1.json was saved by a newer release of 6529 AI. \
                     Install the newest release from 6529.io/ai now."
                )
            } else {
                format!(
                    "Authorization number 1 of {account} is damaged: account/{account}-1.json. \
                     Move the file out of the account folder, then try again."
                )
            };
            assert_eq!(why, expected);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn draft_sign_import_round_trip() {
        let dir = temp("round");
        let me = ServingKey::from_secret([1; 32]);
        let (secret, account) = wallet();
        let (path, d) =
            draft(&dir, &rd(), &nid(), &me, &req(account, vec![KeySpec::Key(encode0x(&me.public()))]), 100).unwrap();
        assert_eq!(d.auth_version, 1);
        assert_eq!(d.state, DRAFT);
        assert_eq!(d.format, DRAFT_FORMAT);
        assert_eq!(d.network_id, encode0x(&nid()));
        assert!(path.ends_with(format!("{account}-1.json")));
        assert!(typed_data_path(&dir, &account, 1).exists(), "the typed data beside it, for signing tools");
        assert_eq!(d.typed_data["domain"]["name"], "6529 AI");
        assert_eq!(d.typed_data["message"]["purpose"], crate::provisional::GRANT_PURPOSE);
        assert_eq!(d.typed_data["message"]["networkId"], encode0x(&nid()));
        assert!(latest_signed(&dir).is_none(), "nothing is signed yet");

        let sig = sign_draft(&secret, &d);
        let signed = import(&dir, &rd(), &nid(), &account, None, sig, 200).unwrap();
        assert_eq!(signed.state, SIGNED);
        assert_eq!(signed.signed_unix, Some(200));
        assert!(!signed.published, "nothing is published");
        assert_eq!(signed.grant_hash.as_deref(), Some(d.digest.as_str()));
        assert_eq!(latest_signed(&dir).unwrap(), signed);
        assert_eq!(latest_signed_for(&dir, &nid()).unwrap(), signed);
        assert_eq!(signed.network_fault(&nid()), None);
        // The same signature again changes nothing.
        assert_eq!(import(&dir, &rd(), &nid(), &account, Some(1), sig, 300).unwrap(), signed);
        // The next draft is number 2.
        let (_, d2) =
            draft(&dir, &rd(), &nid(), &me, &req(account, vec![KeySpec::Key(encode0x(&me.public()))]), 400).unwrap();
        assert_eq!(d2.auth_version, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An authorization signed for one network serves on no other: the
    /// page shows it as one to sign again, a draft for it can't be signed
    /// on another network, and the next draft, for the network in force,
    /// takes the next number and keeps no other computer's key from it.
    #[test]
    fn an_authorization_for_another_network_serves_nowhere_else() {
        let dir = temp("network");
        let me = ServingKey::from_secret([1; 32]);
        let laptop = ServingKey::from_secret([2; 32]);
        let (secret, account) = wallet();
        let (lab_a, lab_b) = (net("lab-a"), net("lab-b"));
        let code = join_code(&laptop, &rd(), &lab_a, &account);
        let both = vec![KeySpec::Key(encode0x(&me.public())), KeySpec::Code(code.clone())];
        let (_, d) = draft(&dir, &rd(), &lab_a, &me, &req(account, both), 1).unwrap();
        // The draft can't be signed on lab-b.
        let e = import(&dir, &rd(), &lab_b, &account, None, sign_draft(&secret, &d), 2).unwrap_err();
        assert_eq!(
            e,
            Fail::Conflict(format!(
                "Authorization number 1 of {account} was drafted for another network. Draft it again for this \
                 network."
            ))
        );
        let a = import(&dir, &rd(), &lab_a, &account, None, sign_draft(&secret, &d), 3).unwrap();
        assert_eq!(a.network_fault(&lab_b), Some("was signed for another network"));
        assert!(latest_for(&dir, &account, &lab_b).is_none());
        assert!(latest_signed_for(&dir, &lab_b).is_none());
        assert_eq!(shown(&dir, &lab_b).unwrap(), a, "the page shows it, to be signed again");
        // On lab-b the laptop's key needs a join code made there.
        let kept = vec![KeySpec::Key(encode0x(&me.public())), KeySpec::Key(encode0x(&laptop.public()))];
        let e = draft(&dir, &rd(), &lab_b, &me, &req(account, kept), 4).unwrap_err();
        assert!(e.msg().contains("for this network: add it with its join code"), "{e}");
        let e = draft(&dir, &rd(), &lab_b, &me, &req(account, vec![KeySpec::Code(code)]), 4).unwrap_err();
        assert!(e.msg().contains("is for another network than this computer's"), "{e}");
        // A code that claims lab-b over lab-a's proof fails its proof.
        let mut relabelled = join_code(&laptop, &rd(), &lab_a, &account);
        relabelled.network_id = encode0x(&lab_b);
        let e = draft(&dir, &rd(), &lab_b, &me, &req(account, vec![KeySpec::Code(relabelled)]), 4).unwrap_err();
        assert!(e.msg().contains("proof does not verify"), "{e}");
        // Signed again for lab-b: number 2, the next one here.
        let again =
            vec![KeySpec::Key(encode0x(&me.public())), KeySpec::Code(join_code(&laptop, &rd(), &lab_b, &account))];
        let (_, b) = draft(&dir, &rd(), &lab_b, &me, &req(account, again), 5).unwrap();
        assert_eq!(b.auth_version, 2);
        assert_ne!(b.keys[0].pop, a.keys[0].pop, "each network has its own proofs");
        let b = import(&dir, &rd(), &lab_b, &account, None, sign_draft(&secret, &b), 6).unwrap();
        assert_eq!(shown(&dir, &lab_b).unwrap(), b);
        // lab-a keeps its own: switching back needs no new signature.
        assert_eq!(shown(&dir, &lab_a).unwrap(), a);
        assert_eq!(latest_for(&dir, &account, &lab_a).unwrap(), a);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file of format 1, written before authorizations named a network,
    /// still reads, says why it serves nowhere, and can't be signed.
    #[test]
    fn a_file_that_names_no_network_must_be_signed_again() {
        let dir = temp("format1");
        std::fs::create_dir_all(&dir).unwrap();
        let me = ServingKey::from_secret([1; 32]);
        let (_, account) = wallet();
        let (_, d) =
            draft(&dir, &rd(), &nid(), &me, &req(account, vec![KeySpec::Key(encode0x(&me.public()))]), 1).unwrap();
        let mut old = serde_json::to_value(&d).unwrap();
        old["format"] = 1.into();
        old.as_object_mut().unwrap().remove("networkId");
        old["state"] = SIGNED.into();
        old["signature"] = encode0x(&[0x1b; 65]).into();
        std::fs::write(draft_path(&dir, &account, 1), serde_json::to_string(&old).unwrap()).unwrap();
        let read = latest_signed(&dir).expect("an old file still reads");
        assert_eq!(read.network_id, "");
        assert_eq!(read.network_fault(&nid()), Some("was signed before authorizations named a network"));
        assert!(latest_signed_for(&dir, &nid()).is_none());
        assert!(read.check(&rd(), &nid()).unwrap_err().msg().contains("before authorizations named a network"));
        assert!(read.grant([0x1b; 65]).unwrap_err().msg().contains("names no network"));
        // The next draft takes number 2.
        let (_, next) =
            draft(&dir, &rd(), &nid(), &me, &req(account, vec![KeySpec::Key(encode0x(&me.public()))]), 2).unwrap();
        assert_eq!(next.auth_version, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_signature_by_another_wallet_is_refused_and_named() {
        let dir = temp("wrong");
        let me = ServingKey::from_secret([1; 32]);
        let (_, account) = wallet();
        let (_, d) =
            draft(&dir, &rd(), &nid(), &me, &req(account, vec![KeySpec::Key(encode0x(&me.public()))]), 1).unwrap();
        let other = keccak256(b"another wallet");
        let by = address_of_secret(&other).unwrap();
        let e = import(&dir, &rd(), &nid(), &account, None, sign_draft(&other, &d), 2).unwrap_err();
        assert!(
            matches!(&e, Fail::Usage(m) if m.contains(&format!("the signature is by {by}, not by {account}"))),
            "{e:?}"
        );
        assert_eq!(find_draft(&dir, &account, None).unwrap().1.state, DRAFT, "nothing kept");
        assert!(latest_signed(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_draft_edited_by_hand_is_refused() {
        let dir = temp("edited");
        let me = ServingKey::from_secret([1; 32]);
        let (secret, account) = wallet();
        let (path, d) =
            draft(&dir, &rd(), &nid(), &me, &req(account, vec![KeySpec::Key(encode0x(&me.public()))]), 1).unwrap();
        let sig = sign_draft(&secret, &d);
        let mut edited = d.clone();
        edited.keys[0].pubkey = encode0x(&ServingKey::from_secret([2; 32]).public());
        std::fs::write(&path, serde_json::to_string(&edited).unwrap()).unwrap();
        let e = import(&dir, &rd(), &nid(), &account, None, sig, 2).unwrap_err();
        assert_eq!(e, Fail::Conflict("This file changed after it was drafted. Draft it again.".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keys_join_kept_and_stop() {
        let dir = temp("keys");
        let me = ServingKey::from_secret([1; 32]);
        let laptop = ServingKey::from_secret([2; 32]);
        let (secret, account) = wallet();
        let code = join_code(&laptop, &rd(), &nid(), &account);
        // A join code made for another account is refused.
        let elsewhere = join_code(&laptop, &rd(), &nid(), &Address([7; 20]));
        let e = draft(&dir, &rd(), &nid(), &me, &req(account, vec![KeySpec::Code(elsewhere)]), 1).unwrap_err();
        assert!(e.msg().starts_with("a join code is for 0x0707"), "{e}");
        // A forged proof is refused.
        let mut forged = code.clone();
        forged.pop = encode0x(&me.pop(&rd(), &nid(), &account));
        assert!(draft(&dir, &rd(), &nid(), &me, &req(account, vec![KeySpec::Code(forged)]), 1).is_err());
        // This computer and the laptop.
        let both = vec![KeySpec::Key(encode0x(&me.public())), KeySpec::Code(code.clone())];
        let (_, d) = draft(&dir, &rd(), &nid(), &me, &req(account, both), 1).unwrap();
        assert_eq!(d.keys.len(), 2);
        assert!(d.keys[0].local && !d.keys[1].local);
        import(&dir, &rd(), &nid(), &account, None, sign_draft(&secret, &d), 2).unwrap();
        // The laptop is lost: the next authorization keeps this computer only.
        let (_, stop) =
            draft(&dir, &rd(), &nid(), &me, &req(account, vec![KeySpec::Key(encode0x(&me.public()))]), 3).unwrap();
        assert_eq!(stop.auth_version, 2);
        assert!(!stop.lists(&laptop.public()));
        // Kept by its public key, the laptop's proof comes from the last one.
        let (_, keep) = draft(
            &dir,
            &rd(),
            &nid(),
            &me,
            &req(account, vec![KeySpec::Key(encode0x(&me.public())), KeySpec::Key(encode0x(&laptop.public()))]),
            3,
        )
        .unwrap();
        assert_eq!(keep.keys[1].pop, code.pop);
        // A key nobody here knows can't be kept by its public key.
        let stranger = ServingKey::from_secret([3; 32]);
        let e = draft(&dir, &rd(), &nid(), &me, &req(account, vec![KeySpec::Key(encode0x(&stranger.public()))]), 3)
            .unwrap_err();
        assert!(e.msg().contains("add it with its join code"), "{e}");
        // Twice is refused.
        let twice = vec![KeySpec::Key(encode0x(&me.public())), KeySpec::Key(encode0x(&me.public()))];
        assert!(draft(&dir, &rd(), &nid(), &me, &req(account, twice), 3).unwrap_err().msg().contains("listed twice"));
        // Every key stops.
        let (_, none) =
            draft(&dir, &rd(), &nid(), &me, &DraftRequest { account, keys: vec![], revoke: true }, 4).unwrap();
        assert!(none.keys.is_empty());
        assert_eq!(none.typed_data["message"]["keys"], serde_json::json!([]));
        let gone = import(&dir, &rd(), &nid(), &account, None, sign_draft(&secret, &none), 5).unwrap();
        assert_eq!(gone.auth_version, 2);
        assert_eq!(latest_signed(&dir).unwrap().keys.len(), 0);
        // Its drafts at number 2 that nobody will sign are gone.
        assert_eq!(drafts(&dir).len(), 2, "{:?}", drafts(&dir).iter().map(|(p, _)| p.clone()).collect::<Vec<_>>());
        // Naming no keys without asking to revoke is refused.
        assert!(draft(&dir, &rd(), &nid(), &me, &req(account, vec![]), 6).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_saved_key_needs_a_signed_authorization_to_be_kept() {
        let dir = temp("keep");
        let me = ServingKey::from_secret([1; 32]);
        let laptop = ServingKey::from_secret([2; 32]);
        let (secret, account) = wallet();
        let code = join_code(&laptop, &rd(), &nid(), &account);
        let (_, d) = draft(&dir, &rd(), &nid(), &me, &req(account, vec![KeySpec::Code(code)]), 1).unwrap();
        let mut saved = import(&dir, &rd(), &nid(), &account, None, sign_draft(&secret, &d), 2).unwrap();
        saved.signature = None;
        std::fs::write(draft_path(&dir, &account, 1), serde_json::to_vec(&saved).unwrap()).unwrap();
        let keep = req(account, vec![KeySpec::Key(encode0x(&laptop.public()))]);
        assert!(matches!(draft(&dir, &rd(), &nid(), &me, &keep, 3), Err(Fail::Conflict(_))));
        let stop = DraftRequest { account, keys: vec![], revoke: true };
        assert!(draft(&dir, &rd(), &nid(), &me, &stop, 3).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_clock_set_back_never_revives_a_revoked_serving_key() {
        let dir = temp("clock");
        let me = ServingKey::from_secret([1; 32]);
        let (secret, account) = wallet();
        let request = req(account, vec![KeySpec::Key(encode0x(&me.public()))]);
        let (_, first) = draft(&dir, &rd(), &nid(), &me, &request, 99).unwrap();
        import(&dir, &rd(), &nid(), &account, None, sign_draft(&secret, &first), 100).unwrap();
        let revoke = DraftRequest { account, keys: vec![], revoke: true };
        let (_, stop) = draft(&dir, &rd(), &nid(), &me, &revoke, 49).unwrap();
        import(&dir, &rd(), &nid(), &account, None, sign_draft(&secret, &stop), 50).unwrap();
        let shown = latest_signed_for(&dir, &nid()).unwrap();
        assert_eq!(shown.auth_version, 2);
        assert!(!shown.lists(&me.public()));
        assert_eq!(latest_signed(&dir).unwrap().auth_version, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn at_most_64_keys_in_a_draft() {
        let dir = temp("many");
        let me = ServingKey::from_secret([1; 32]);
        let (_, account) = wallet();
        let codes: Vec<KeySpec> = (0..65u8)
            .map(|i| KeySpec::Code(join_code(&ServingKey::from_secret(keccak256(&[i])), &rd(), &nid(), &account)))
            .collect();
        let e = draft(&dir, &rd(), &nid(), &me, &req(account, codes.clone()), 1).unwrap_err();
        assert_eq!(e, Fail::Usage("An authorization lists at most 64 keys, and 65 were given.".into()));
        assert_eq!(draft(&dir, &rd(), &nid(), &me, &req(account, codes[..64].to_vec()), 1).unwrap().1.keys.len(), 64);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn signatures_parse_strictly() {
        let sig = "0x".to_string() + &"ab".repeat(64) + "1b";
        assert_eq!(parse_signature(&sig).unwrap()[64], 27);
        assert_eq!(parse_signature(&format!("{{\"signature\": \"{sig}\"}}")).unwrap()[64], 27);
        let zero_one = "0x".to_string() + &"ab".repeat(64) + "01";
        assert_eq!(parse_signature(&zero_one).unwrap()[64], 28);
        assert!(parse_signature("0x1234").is_err());
        assert!(parse_signature("not hex").is_err());
        assert!(JoinCode::parse("9f3a2c71").is_err());
        // A join code from before codes named a network is refused whole.
        assert!(JoinCode::parse(r#"{"pubkey": "0x12", "pop": "0x34", "account": "0x56"}"#).is_err());
    }
}
