//! The wallet 6529 AI keeps for the 6529 chain: one secp256k1 key, the
//! chain's keyType 1, whose Ethereum-style address is the account it signs
//! for. It signs the txIds of [`crate::register::prepare`]'s drafts, so the
//! page and the CLI send transactions without an outside wallet.
//!
//! The key stays in `keys/chain-wallet.json` in the data folder, sealed
//! under a passphrase the owner chooses:
//!
//! 1. PBKDF2-HMAC-SHA256 of the passphrase, a 16-byte random salt and
//!    [`ROUNDS`] rounds, gives a 32-byte key;
//! 2. XChaCha20-Poly1305 under that key and a 24-byte random nonce seals
//!    the 32-byte secret, with [`AAD`] and the address as associated data.
//!
//! The file shows the address without the passphrase. A wrong passphrase,
//! a changed address and a damaged file all fail the seal's tag. Nothing
//! here writes the secret anywhere else, and [`Wallet`]'s `Debug` shows
//! the address alone. The service holds an unlocked wallet in memory until
//! it stops or the owner locks it again.

use std::fmt;
use std::path::{Path, PathBuf};

use ai_keys::{files, hex, Address, B32};
use chacha20poly1305::aead::generic_array::GenericArray;
use chacha20poly1305::aead::{Aead, KeyInit as _, Payload};
use chacha20poly1305::XChaCha20Poly1305;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

/// The file's format.
pub const FORMAT: u32 = 1;
/// PBKDF2's rounds for a new file: OWASP's figure for HMAC-SHA256.
pub const ROUNDS: u32 = 600_000;
/// The fewest rounds a file may name, so a file that names few is refused
/// rather than opened with a weak key.
pub const MIN_ROUNDS: u32 = 100_000;
/// The shortest passphrase, in characters.
pub const MIN_PASSPHRASE: usize = 8;
/// The longest passphrase, in bytes.
pub const MAX_PASSPHRASE: usize = 1024;
/// The associated data before the address.
pub const AAD: &[u8] = b"6529 AI chain wallet v1";

/// The decimals of the chain's currency.
pub const DECIMALS: u32 = 18;

/// An amount of the currency with up to 18 decimals, such as "0.1", in
/// base units.
///
/// # Errors
///
/// Text that isn't such an amount, or one over `u128`.
pub fn parse_amount(text: &str) -> Result<u128, String> {
    let text = text.trim();
    let bad = || format!("{text:?}: an amount such as \"0.1\", with at most 18 decimals");
    let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty() && frac.is_empty()
        || frac.len() > DECIMALS as usize
        || !whole.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit())
    {
        return Err(bad());
    }
    let w: u128 = if whole.is_empty() { 0 } else { whole.parse().map_err(|_| bad())? };
    let f: u128 = if frac.is_empty() { 0 } else { format!("{frac:0<18}").parse().map_err(|_| bad())? };
    w.checked_mul(10u128.pow(DECIMALS)).and_then(|x| x.checked_add(f)).ok_or_else(bad)
}

/// Base units as a decimal amount of the currency, with no trailing zeros:
/// 1990499200000000000 is "1.9904992".
pub fn amount_text(base: u128) -> String {
    let unit = 10u128.pow(DECIMALS);
    let (w, f) = (base / unit, base % unit);
    if f == 0 {
        return w.to_string();
    }
    let frac = format!("{f:018}");
    format!("{w}.{}", frac.trim_end_matches('0'))
}

/// `keys/chain-wallet.json` in the data folder.
pub fn wallet_path(data_dir: &Path) -> PathBuf {
    data_dir.join("keys").join("chain-wallet.json")
}

/// Why the wallet couldn't be made, read or opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WalletError {
    /// No wallet file.
    NoWallet,
    /// A wallet file is there already.
    Exists(Address),
    /// The passphrase doesn't open the file.
    WrongPassphrase,
    /// A passphrase or secret the wallet doesn't take, and why.
    Refused(String),
    /// The file isn't a wallet file this program reads.
    Damaged(String),
    /// The file couldn't be read or written.
    Io(String),
}

impl fmt::Display for WalletError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WalletError::NoWallet => f.write_str("this computer has no chain wallet yet"),
            WalletError::Exists(a) => write!(f, "this computer has a chain wallet already, {a}"),
            WalletError::WrongPassphrase => f.write_str("the passphrase doesn't open the wallet"),
            WalletError::Refused(m) => f.write_str(m),
            WalletError::Damaged(m) => write!(f, "the wallet file is damaged: {m}"),
            WalletError::Io(m) => write!(f, "the wallet file: {m}"),
        }
    }
}

impl std::error::Error for WalletError {}

/// The file's contents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WalletFile {
    format: u32,
    #[serde(rename = "type")]
    kind: String,
    address: String,
    kdf: String,
    rounds: u32,
    salt: String,
    cipher: String,
    nonce: String,
    sealed: String,
}

const KIND: &str = "secp256k1";
const KDF: &str = "pbkdf2-hmac-sha256";
const CIPHER: &str = "xchacha20-poly1305";

/// PBKDF2-HMAC-SHA256 with a 32-byte output, RFC 8018 section 5.2.
fn pbkdf2(passphrase: &[u8], salt: &[u8], rounds: u32) -> Zeroizing<[u8; 32]> {
    // HMAC takes a key of any length.
    let prf = <Hmac<Sha256> as KeyInit>::new_from_slice(passphrase).unwrap_or_else(|_| unreachable!());
    let mut first = prf.clone();
    first.update(salt);
    first.update(&1u32.to_be_bytes());
    let mut u: Zeroizing<[u8; 32]> = Zeroizing::new(first.finalize().into_bytes().into());
    let mut out = u.clone();
    for _ in 1..rounds {
        let mut m = prf.clone();
        m.update(u.as_slice());
        *u = m.finalize().into_bytes().into();
        for (o, x) in out.iter_mut().zip(u.iter()) {
            *o ^= x;
        }
    }
    out
}

fn random<const N: usize>() -> Result<[u8; N], WalletError> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| WalletError::Io(format!("randomness: {e}")))?;
    Ok(b)
}

fn aad(address: &Address) -> Vec<u8> {
    let mut a = AAD.to_vec();
    a.extend_from_slice(&address.0);
    a
}

fn check_passphrase(p: &str) -> Result<(), WalletError> {
    if p.chars().count() < MIN_PASSPHRASE {
        return Err(WalletError::Refused(format!("a passphrase of at least {MIN_PASSPHRASE} characters")));
    }
    if p.len() > MAX_PASSPHRASE {
        return Err(WalletError::Refused(format!("a passphrase of at most {MAX_PASSPHRASE} bytes")));
    }
    Ok(())
}

impl WalletFile {
    fn seal(secret: &B32, address: &Address, passphrase: &str, rounds: u32) -> Result<WalletFile, WalletError> {
        let salt: [u8; 16] = random()?;
        let nonce: [u8; 24] = random()?;
        let key = pbkdf2(passphrase.as_bytes(), &salt, rounds);
        let cipher = XChaCha20Poly1305::new(GenericArray::from_slice(key.as_slice()));
        let sealed = cipher
            .encrypt(GenericArray::from_slice(&nonce), Payload { msg: secret, aad: &aad(address) })
            .map_err(|_| WalletError::Io("sealing the secret failed".into()))?;
        Ok(WalletFile {
            format: FORMAT,
            kind: KIND.into(),
            address: address.to_string(),
            kdf: KDF.into(),
            rounds,
            salt: hex::encode0x(&salt),
            cipher: CIPHER.into(),
            nonce: hex::encode0x(&nonce),
            sealed: hex::encode0x(&sealed),
        })
    }

    fn parse(bytes: &[u8]) -> Result<(WalletFile, Address), WalletError> {
        let f: WalletFile = serde_json::from_slice(bytes).map_err(|e| WalletError::Damaged(e.to_string()))?;
        if f.format != FORMAT || f.kind != KIND || f.kdf != KDF || f.cipher != CIPHER {
            return Err(WalletError::Damaged(format!(
                "format {} of type {:?} with {:?} and {:?} is not this program's",
                f.format, f.kind, f.kdf, f.cipher
            )));
        }
        if f.rounds < MIN_ROUNDS {
            return Err(WalletError::Damaged(format!(
                "{} rounds, under the {MIN_ROUNDS} this program takes",
                f.rounds
            )));
        }
        let address = Address::parse(&f.address).map_err(|e| WalletError::Damaged(format!("address: {e}")))?;
        Ok((f, address))
    }

    fn open(&self, address: &Address, passphrase: &str) -> Result<Zeroizing<B32>, WalletError> {
        let damaged = |what: &str| WalletError::Damaged(what.to_string());
        let salt = hex::decode(&self.salt).map_err(|_| damaged("salt"))?;
        let nonce = hex::decode_fixed::<24>(&self.nonce).map_err(|_| damaged("nonce"))?;
        let sealed = hex::decode(&self.sealed).map_err(|_| damaged("sealed"))?;
        if salt.len() != 16 || sealed.len() != 32 + 16 {
            return Err(damaged("the salt or the sealed secret has another length"));
        }
        let key = pbkdf2(passphrase.as_bytes(), &salt, self.rounds);
        let cipher = XChaCha20Poly1305::new(GenericArray::from_slice(key.as_slice()));
        let plain = Zeroizing::new(
            cipher
                .decrypt(GenericArray::from_slice(&nonce), Payload { msg: &sealed, aad: &aad(address) })
                .map_err(|_| WalletError::WrongPassphrase)?,
        );
        let mut secret = Zeroizing::new([0u8; 32]);
        secret.copy_from_slice(&plain);
        Ok(secret)
    }
}

/// 64 hex digits, with or without `0x` or `0X`, decoded into a buffer that
/// is wiped when dropped, with no other copy made.
fn decode_secret(text: &str) -> Option<Zeroizing<B32>> {
    let t = text.trim();
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t).as_bytes();
    if t.len() != 64 {
        return None;
    }
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    let mut out = Zeroizing::new([0u8; 32]);
    for (i, pair) in t.chunks_exact(2).enumerate() {
        out[i] = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(out)
}

/// Makes a new file's directory entry durable: on Unix, by syncing its
/// folder. Windows has no such call for a folder; NTFS logs the entry.
fn sync_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        std::fs::File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// The address in the wallet file at `path`, read without the passphrase,
/// or `None` with no file.
///
/// # Errors
///
/// The file can't be read or isn't a wallet file.
pub fn address_at(path: &Path) -> Result<Option<Address>, WalletError> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(WalletFile::parse(&b)?.1)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(WalletError::Io(e.to_string())),
    }
}

/// An unlocked wallet.
pub struct Wallet {
    secret: Zeroizing<B32>,
    address: Address,
}

impl fmt::Debug for Wallet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Wallet").field("address", &self.address.to_string()).finish_non_exhaustive()
    }
}

impl Wallet {
    fn of_secret(secret: Zeroizing<B32>) -> Result<Wallet, WalletError> {
        let address = ai_keys::eip712::address_of_secret(&secret)
            .map_err(|_| WalletError::Refused("not a secp256k1 secret: zero, or not below the group order".into()))?;
        Ok(Wallet { secret, address })
    }

    fn keep(self, path: &Path, passphrase: &str, rounds: u32) -> Result<Wallet, WalletError> {
        check_passphrase(passphrase)?;
        if let Some(a) = address_at(path)? {
            return Err(WalletError::Exists(a));
        }
        let file = WalletFile::seal(&self.secret, &self.address, passphrase, rounds)?;
        let bytes = serde_json::to_vec_pretty(&file).map_err(|e| WalletError::Io(e.to_string()))?;
        // Another request may have made one meanwhile: that one stays.
        match files::write_private_new(path, &bytes) {
            Ok(true) => {
                sync_dir(path).map_err(|e| WalletError::Io(format!("syncing the folder: {e}")))?;
                Ok(self)
            }
            Ok(false) => {
                Err(address_at(path)?.map_or(WalletError::Io("a wallet file appeared".into()), WalletError::Exists))
            }
            Err(e) => Err(WalletError::Io(e.to_string())),
        }
    }

    /// Makes a new key from the operating system's randomness, seals it
    /// under `passphrase` in `path`, and returns it unlocked.
    ///
    /// # Errors
    ///
    /// A wallet file is there already, the passphrase is too short, or the
    /// file can't be written.
    pub fn create(path: &Path, passphrase: &str) -> Result<Wallet, WalletError> {
        Wallet::create_with(path, passphrase, ROUNDS)
    }

    fn create_with(path: &Path, passphrase: &str, rounds: u32) -> Result<Wallet, WalletError> {
        check_passphrase(passphrase)?;
        loop {
            // A random 32 bytes is a valid secret but for odds of 2^-128.
            if let Ok(w) = Wallet::of_secret(Zeroizing::new(random()?)) {
                return w.keep(path, passphrase, rounds);
            }
        }
    }

    /// Seals an existing secret, `0x` and 64 hex digits, under
    /// `passphrase` in `path`, and returns it unlocked.
    ///
    /// # Errors
    ///
    /// The secret isn't one, a wallet file is there already, the
    /// passphrase is too short, or the file can't be written.
    pub fn import(path: &Path, secret_hex: &str, passphrase: &str) -> Result<Wallet, WalletError> {
        Wallet::import_with(path, secret_hex, passphrase, ROUNDS)
    }

    fn import_with(path: &Path, secret_hex: &str, passphrase: &str, rounds: u32) -> Result<Wallet, WalletError> {
        let secret = decode_secret(secret_hex)
            .ok_or_else(|| WalletError::Refused("a secret key: 64 hex digits, with or without 0x".into()))?;
        Wallet::of_secret(secret)?.keep(path, passphrase, rounds)
    }

    /// Opens the wallet file at `path` with `passphrase`.
    ///
    /// # Errors
    ///
    /// No file, a wrong passphrase, or a file that isn't a wallet file or
    /// whose secret isn't its address's.
    pub fn unlock(path: &Path, passphrase: &str) -> Result<Wallet, WalletError> {
        let bytes = match std::fs::read(path) {
            Ok(b) => Zeroizing::new(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(WalletError::NoWallet),
            Err(e) => return Err(WalletError::Io(e.to_string())),
        };
        let (f, address) = WalletFile::parse(&bytes)?;
        let w = Wallet::of_secret(f.open(&address, passphrase)?)?;
        if w.address != address {
            return Err(WalletError::Damaged("its secret is not its address's".into()));
        }
        Ok(w)
    }

    /// The account's address.
    pub fn address(&self) -> Address {
        self.address
    }

    /// The wallet's 65-byte signature, `r || s || v`, over a 32-byte
    /// digest such as a txId.
    ///
    /// # Errors
    ///
    /// None for a key [`Wallet`] holds; the signer's own error otherwise.
    pub fn sign(&self, digest: &B32) -> Result<[u8; 65], String> {
        ai_keys::eip712::sign(&self.secret, digest).map_err(|e| e.to_string())
    }

    /// A 32-byte key for `label`, derived from the secret: HMAC-SHA256 under
    /// the secret, over the label. Whoever holds the wallet's passphrase
    /// derives it again, and the key gives away nothing of the secret.
    pub fn derive_key(&self, label: &str) -> Zeroizing<B32> {
        // HMAC takes a key of any length.
        let mut mac =
            <Hmac<Sha256> as KeyInit>::new_from_slice(self.secret.as_slice()).unwrap_or_else(|_| unreachable!());
        mac.update(b"6529 AI wallet-derived key v1\0");
        mac.update(label.as_bytes());
        Zeroizing::new(mac.finalize().into_bytes().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ai-chain-wallet-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn amounts_have_18_decimals() {
        assert_eq!(parse_amount("0.1").unwrap(), 100_000_000_000_000_000);
        assert_eq!(parse_amount("2").unwrap(), 2_000_000_000_000_000_000);
        assert_eq!(parse_amount(".5").unwrap(), 500_000_000_000_000_000);
        assert_eq!(parse_amount("0.000000000000000001").unwrap(), 1);
        for bad in ["", ".", "1.0000000000000000001", "-1", "1e3", "0x10"] {
            assert!(parse_amount(bad).is_err(), "{bad}");
        }
        assert_eq!(amount_text(1_990_499_200_000_000_000), "1.9904992");
        assert_eq!(amount_text(2_000_000_000_000_000_000), "2");
        assert_eq!(amount_text(1), "0.000000000000000001");
        assert_eq!(amount_text(0), "0");
        for t in ["0.1", "12.345", "0.000000000000000007"] {
            assert_eq!(amount_text(parse_amount(t).unwrap()), t);
        }
    }

    #[test]
    fn pbkdf2_gives_the_published_values() {
        // The PBKDF2-HMAC-SHA256 values for "password" and "salt" that
        // RFC 7914's test suite and many libraries give.
        let h = |r| ai_keys::hex32(&pbkdf2(b"password", b"salt", r));
        assert_eq!(h(1), "0x120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b");
        assert_eq!(h(2), "0xae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43");
        assert_eq!(h(4096), "0xc5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a");
    }

    #[test]
    fn a_wallet_is_made_kept_and_opened_with_its_passphrase() {
        let d = dir("make");
        let path = wallet_path(&d);
        assert_eq!(address_at(&path), Ok(None));
        assert_eq!(Wallet::unlock(&path, "whatever1").unwrap_err(), WalletError::NoWallet);
        assert!(matches!(Wallet::create_with(&path, "short", MIN_ROUNDS), Err(WalletError::Refused(_))));
        let w = Wallet::create_with(&path, "a long passphrase", MIN_ROUNDS).unwrap();
        assert_eq!(address_at(&path), Ok(Some(w.address())));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&hex::encode(w.secret.as_slice())), "the secret is sealed");
        assert!(!format!("{w:?}").contains(&hex::encode(w.secret.as_slice())), "Debug shows the address alone");
        let again = Wallet::unlock(&path, "a long passphrase").unwrap();
        assert_eq!(again.address(), w.address());
        assert_eq!(Wallet::unlock(&path, "a wrong passphrase").unwrap_err(), WalletError::WrongPassphrase);
        assert_eq!(
            Wallet::create_with(&path, "another passphrase", MIN_ROUNDS).unwrap_err(),
            WalletError::Exists(w.address())
        );
        // Its signature recovers to its address.
        let sig = again.sign(&[7; 32]).unwrap();
        assert_eq!(ai_keys::eip712::recover(&[7; 32], &sig).unwrap(), w.address());
        // A derived key comes back the same after an unlock, differs by
        // label, and isn't the secret.
        assert_eq!(*again.derive_key("store 0"), *w.derive_key("store 0"));
        assert_ne!(*w.derive_key("store 0"), *w.derive_key("store 1"));
        assert_ne!(*w.derive_key("store 0"), *w.secret);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_imported_secret_keeps_its_address() {
        let d = dir("import");
        let path = wallet_path(&d);
        let secret = [0x11u8; 32];
        let want = ai_keys::eip712::address_of_secret(&secret).unwrap();
        assert!(matches!(
            Wallet::import_with(&path, "0x1234", "a long passphrase", MIN_ROUNDS),
            Err(WalletError::Refused(_))
        ));
        assert!(matches!(
            Wallet::import_with(&path, &"00".repeat(32), "a long passphrase", MIN_ROUNDS),
            Err(WalletError::Refused(_))
        ));
        let w = Wallet::import_with(&path, &hex::encode(&secret), "a long passphrase", MIN_ROUNDS).unwrap();
        assert_eq!(w.address(), want);
        assert_eq!(Wallet::unlock(&path, "a long passphrase").unwrap().address(), want);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_secret_decodes_with_either_prefix_or_none() {
        let want = [0xab; 32];
        for t in [format!("0x{}", "ab".repeat(32)), format!("0X{}", "AB".repeat(32)), "ab".repeat(32)] {
            assert_eq!(*decode_secret(&format!(" {t}\n")).unwrap(), want, "{t}");
        }
        for bad in ["0x12".to_string(), "zz".repeat(32), format!("0x{}", "ab".repeat(33))] {
            assert!(decode_secret(&bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_changed_file_is_refused() {
        let d = dir("changed");
        let path = wallet_path(&d);
        let w = Wallet::import_with(&path, &hex::encode(&[0x22u8; 32]), "a long passphrase", MIN_ROUNDS).unwrap();
        let mut f: WalletFile = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        // Another address in the file fails the seal, as a wrong passphrase.
        let other = WalletFile { address: Address([9; 20]).to_string(), ..f.clone() };
        std::fs::write(&path, serde_json::to_vec(&other).unwrap()).unwrap();
        assert_eq!(Wallet::unlock(&path, "a long passphrase").unwrap_err(), WalletError::WrongPassphrase);
        // Too few rounds is refused before any passphrase is tried.
        f.rounds = 1_000;
        std::fs::write(&path, serde_json::to_vec(&f).unwrap()).unwrap();
        assert!(matches!(Wallet::unlock(&path, "a long passphrase"), Err(WalletError::Damaged(_))));
        assert!(matches!(address_at(&path), Err(WalletError::Damaged(_))));
        std::fs::write(&path, b"{}").unwrap();
        assert!(matches!(Wallet::unlock(&path, "a long passphrase"), Err(WalletError::Damaged(_))));
        drop(w);
        let _ = std::fs::remove_dir_all(&d);
    }
}
