//! This machine's serving key: one Ed25519 key per machine, as the
//! specification's sections 1.4, 3.3 and 9.2 describe serving keys. The
//! service makes it the first time something asks for it, and keeps it in
//! `keys/serving.key` in the data folder.
//!
//! The file holds the secret in plain hex, 0600 on Unix in a 0700 folder.
//! On Windows it takes the data folder's permissions. Anyone who can read
//! it can sign as this machine until the account's next authorization
//! leaves the key out. The key never leaves the machine: a join code
//! carries its public half and a signature, nothing else.

use std::fmt;
use std::path::{Path, PathBuf};

use ed25519_zebra::{Signature, SigningKey, VerificationKey};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{digests, files, hex, Address, B32};

/// The key file's format.
const KEY_FORMAT: u32 = 1;

/// `keys/serving.key` in the data folder.
pub fn key_path(data_dir: &Path) -> PathBuf {
    data_dir.join("keys").join("serving.key")
}

/// `keys/pay.key` in the data folder: the Ed25519 pay key that signs this
/// computer's vouchers (crate `ai-pay`), kept in the serving key's file
/// format. Anyone who can read it can sign vouchers on this computer's
/// channels, up to what each channel holds.
pub fn pay_key_path(data_dir: &Path) -> PathBuf {
    data_dir.join("keys").join("pay.key")
}

/// The file's contents. The public key is there so a damaged file is
/// noticed: it must be the secret's.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyFile {
    format: u32,
    #[serde(rename = "type")]
    kind: String,
    public: String,
    secret: String,
}

/// The machine's serving key.
pub struct ServingKey {
    secret: Zeroizing<[u8; 32]>,
    public: [u8; 32],
}

impl fmt::Debug for ServingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServingKey").field("public", &hex::encode0x(&self.public)).finish_non_exhaustive()
    }
}

impl ServingKey {
    /// The key of a 32-byte Ed25519 secret: for tests, with fixed test
    /// keys, and for a key read from its file.
    pub fn from_secret(secret: [u8; 32]) -> ServingKey {
        let sk = SigningKey::from(secret);
        let public: [u8; 32] = VerificationKey::from(&sk).into();
        ServingKey { secret: Zeroizing::new(secret), public }
    }

    /// The 32-byte public key.
    pub fn public(&self) -> [u8; 32] {
        self.public
    }

    /// An Ed25519 signature over `msg`.
    pub fn sign(&self, msg: &[u8]) -> [u8; 64] {
        SigningKey::from(*self.secret).sign(msg).into()
    }

    /// A 32-byte secret derived from this key's secret for one use, named by
    /// `tag`: `keccak256(TAG(tag) || secret)`. Another key on this machine
    /// is made from it, such as the serving key's ML-DSA key in
    /// `ai-receipts`, so that key changes when this one does.
    ///
    /// The secret is the Ed25519 seed, which the public key doesn't reveal:
    /// someone who could solve the discrete logarithm of the public key
    /// learns the signing scalar, a hash of the seed, and not the seed.
    pub fn derive(&self, tag: &str) -> Zeroizing<[u8; 32]> {
        let mut buf = Zeroizing::new([0u8; 64]);
        buf[..32].copy_from_slice(&crate::abi::tag(tag));
        buf[32..].copy_from_slice(self.secret.as_slice());
        Zeroizing::new(crate::keccak256(buf.as_slice()))
    }

    /// The key's proof, for a join code, that this machine holds it for
    /// `account` on the network `network_id`: its signature over
    /// [`digests::pop_digest`].
    pub fn pop(&self, registry_domain: &B32, network_id: &B32, account: &Address) -> [u8; 64] {
        self.sign(&digests::pop_digest(registry_domain, network_id, &self.public, account))
    }

    /// The key in `data_dir`, made and kept the first time.
    ///
    /// # Errors
    ///
    /// The folder can't be written, or the file there is damaged.
    pub fn load_or_create(data_dir: &Path) -> std::io::Result<ServingKey> {
        ServingKey::load_or_create_at(&key_path(data_dir), "serving key")
    }

    /// The Ed25519 key in `path`, made and kept the first time, in the
    /// serving key's file format: the serving key's, or the pay key's at
    /// [`pay_key_path`]. `what` names it in the log.
    ///
    /// # Errors
    ///
    /// The folder can't be written, or the file there is damaged.
    pub fn load_or_create_at(path: &Path, what: &str) -> std::io::Result<ServingKey> {
        if let Some(k) = ServingKey::load(path)? {
            return Ok(k);
        }
        let mut secret = Zeroizing::new([0u8; 32]);
        getrandom::fill(secret.as_mut_slice()).map_err(|e| std::io::Error::other(format!("randomness: {e}")))?;
        let key = ServingKey::from_secret(*secret);
        let file = Zeroizing::new(
            serde_json::to_vec_pretty(&KeyFile {
                format: KEY_FORMAT,
                kind: "ed25519".into(),
                public: hex::encode0x(&key.public),
                secret: hex::encode0x(secret.as_slice()),
            })
            .map_err(std::io::Error::other)?,
        );
        // Another request may have made one meanwhile: that one stays.
        if files::write_private_new(path, &file)? {
            log::info!("made this machine's {what} {} in {}", hex::encode0x(&key.public), path.display());
            return Ok(key);
        }
        ServingKey::load(path)?.ok_or_else(|| std::io::Error::other(format!("{} vanished", path.display())))
    }

    /// The key in `path`, or None when there is no file.
    ///
    /// # Errors
    ///
    /// The file can't be read, or isn't a serving key whose public key is
    /// its secret's.
    pub fn load(path: &Path) -> std::io::Result<Option<ServingKey>> {
        let text = match std::fs::read(path) {
            Ok(t) => Zeroizing::new(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let damaged = |why: &str| {
            std::io::Error::other(format!(
                "{} is damaged: {why}. Move it aside to make a new key; the account's next authorization, or a \
                 channel for a pay key, then needs the new one",
                path.display()
            ))
        };
        let f: KeyFile = serde_json::from_slice(&text).map_err(|e| damaged(&e.to_string()))?;
        if f.format != KEY_FORMAT || f.kind != "ed25519" {
            return Err(damaged(&format!("format {} of type {:?} is not this program's", f.format, f.kind)));
        }
        let secret = Zeroizing::new(hex::decode_fixed::<32>(&f.secret).map_err(|e| damaged(&e))?);
        let key = ServingKey::from_secret(*secret);
        if hex::encode0x(&key.public) != f.public.to_ascii_lowercase() {
            return Err(damaged("its public key is not its secret's"));
        }
        Ok(Some(key))
    }
}

/// Whether `pubkey` is an Ed25519 public key: a point on the curve.
pub fn is_public_key(pubkey: &[u8; 32]) -> bool {
    VerificationKey::try_from(*pubkey).is_ok()
}

/// Checks an Ed25519 signature under ZIP-215's rules.
pub fn verify(pubkey: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> bool {
    VerificationKey::try_from(*pubkey).is_ok_and(|vk| vk.verify(&Signature::from(*sig), msg).is_ok())
}

/// Checks a join code's proof: the key's signature over
/// [`digests::pop_digest`] for `account` on the network `network_id`.
pub fn verify_pop(
    registry_domain: &B32,
    network_id: &B32,
    pubkey: &[u8; 32],
    account: &Address,
    pop: &[u8; 64],
) -> bool {
    verify(pubkey, &digests::pop_digest(registry_domain, network_id, pubkey, account), pop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ai-keys-serving-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// RFC 8032's first Ed25519 vector: the key and the signature over the
    /// empty message.
    #[test]
    fn rfc_8032_test_1() {
        let secret =
            hex::decode_fixed::<32>("0x9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60").unwrap();
        let k = ServingKey::from_secret(secret);
        assert_eq!(hex::encode0x(&k.public()), "0xd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
        let sig = k.sign(b"");
        assert_eq!(
            hex::encode0x(&sig),
            "0xe5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
        );
        assert!(verify(&k.public(), b"", &sig));
        assert!(!verify(&k.public(), b"x", &sig));
    }

    #[test]
    fn a_derived_secret_depends_on_the_key_and_the_tag() {
        let k = ServingKey::from_secret([0x11; 32]);
        let mut buf = crate::abi::tag("6529.AI.Test.v1").to_vec();
        buf.extend_from_slice(&[0x11; 32]);
        assert_eq!(*k.derive("6529.AI.Test.v1"), crate::keccak256(&buf));
        assert_ne!(*k.derive("6529.AI.Test.v1"), *k.derive("6529.AI.Test.v2"), "another tag");
        assert_ne!(*k.derive("6529.AI.Test.v1"), *ServingKey::from_secret([0x12; 32]).derive("6529.AI.Test.v1"));
    }

    #[test]
    fn made_once_kept_and_read_back() {
        let dir = temp("made");
        let a = ServingKey::load_or_create(&dir).unwrap();
        let b = ServingKey::load_or_create(&dir).unwrap();
        assert_eq!(a.public(), b.public(), "the same key after a restart");
        assert!(is_public_key(&a.public()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&key_path(&dir)), 0o600);
            assert_eq!(mode(&dir.join("keys")), 0o700);
        }
        assert!(!format!("{a:?}").contains("secret"), "Debug shows the public key only");
        let other = temp("other");
        assert_ne!(ServingKey::load_or_create(&other).unwrap().public(), a.public(), "each machine its own");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn a_damaged_file_is_refused_and_left_alone() {
        let dir = temp("damaged");
        let k = ServingKey::load_or_create(&dir).unwrap();
        let path = key_path(&dir);
        let mut f: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        f["public"] = serde_json::Value::String(hex::encode0x(&[7u8; 32]));
        std::fs::write(&path, serde_json::to_vec(&f).unwrap()).unwrap();
        let e = ServingKey::load_or_create(&dir).unwrap_err().to_string();
        assert!(e.contains("is damaged: its public key is not its secret's"), "{e}");
        std::fs::write(&path, b"not json").unwrap();
        assert!(ServingKey::load(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"not json", "never replaced");
        let _ = k;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_proof_holds_for_its_own_account_and_network_only() {
        let rd = crate::provisional::registry_domain();
        let net = [0x5e; 32];
        let k = ServingKey::from_secret([0x11; 32]);
        let me = Address([0x22; 20]);
        let pop = k.pop(&rd, &net, &me);
        assert!(verify_pop(&rd, &net, &k.public(), &me, &pop));
        assert!(!verify_pop(&rd, &net, &k.public(), &Address([0x23; 20]), &pop), "another account");
        assert!(!verify_pop(&rd, &[0x5f; 32], &k.public(), &me, &pop), "another network");
        assert!(!verify_pop(&[0; 32], &net, &k.public(), &me, &pop), "another network family");
        let other = ServingKey::from_secret([0x12; 32]);
        assert!(!verify_pop(&rd, &net, &other.public(), &me, &pop), "another key");
        assert!(!is_public_key(&[0xff; 32]) || !verify_pop(&rd, &net, &[0xff; 32], &me, &pop));
    }
}
