//! A checkpoint's encryption on IPFS, and the key a provider's owner keeps
//! for its own sessions' checkpoints.
//!
//! Before a checkpoint goes to Kubo, it is encrypted with its own key
//! ([`ai_net::session::checkpoint_file_key`]), derived from its owner's key
//! and the tar's SHA-256. The owner's key is the session's checkpoint key
//! for a session another computer started, which that computer derives from
//! the session's secret, or for a session of this computer's owner the key
//! in `keys/checkpoint.key` in the data folder ([`owner_key`]).
//!
//! The format is the AEAD XChaCha20-Poly1305 under STREAM, the
//! construction of Hoang, Reyhanitabar, Rogaway and Vizar for a long
//! message in segments, as the `aead` crate's `EncryptorBE32` implements
//! it:
//!
//! 1. 8 bytes, `6529ckp1`;
//! 2. 19 random bytes, the nonce prefix;
//! 3. the tar in segments of 64 KiB, the last one shorter or empty, each
//!    sealed under the nonce prefix, a 32-bit big-endian segment number and
//!    a byte that is 1 for the last segment and 0 before it. Each sealed
//!    segment carries a 16-byte tag, and the 27 bytes before the first
//!    segment are each segment's associated data.
//!
//! Changing, dropping, reordering or cutting off a segment fails its tag.
//! What stays in the clear: that the file is a 6529 AI checkpoint, its
//! size, from which the tar's size follows within 16 bytes, and that it
//! exists. The tar's SHA-256 stays out of the file.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use ai_keys::abi::Abi;
use chacha20poly1305::aead::generic_array::GenericArray;
use chacha20poly1305::aead::stream::{DecryptorBE32, EncryptorBE32};
use chacha20poly1305::aead::KeyInit;
use chacha20poly1305::XChaCha20Poly1305;

/// The first 8 bytes of every encrypted checkpoint.
pub const MAGIC: &[u8; 8] = b"6529ckp1";
/// The random nonce prefix after the magic.
pub const PREFIX: usize = 19;
/// The magic and the nonce prefix.
pub const HEADER: usize = MAGIC.len() + PREFIX;
/// Plain bytes in each segment but the last.
pub const SEGMENT: usize = 64 * 1024;
/// The tag each sealed segment carries.
pub const TAG: usize = 16;

/// The size of the encrypted file for a tar of `plain` bytes.
pub fn sealed_len(plain: u64) -> u64 {
    let segments = plain.div_ceil(SEGMENT as u64).max(1);
    (HEADER as u64).saturating_add(plain).saturating_add(segments.saturating_mul(TAG as u64))
}

/// What the provider keeps of a checkpoint's key to know that a restore
/// carries it: `H("6529.AI.CheckpointKeyCheck.v1", key)`. It shows nothing
/// of the key itself.
pub fn key_check(file_key: &[u8; 32]) -> [u8; 32] {
    Abi::tagged("6529.AI.CheckpointKeyCheck.v1").bytes32(file_key).hash()
}

type Sealer = EncryptorBE32<XChaCha20Poly1305>;
type Unsealer = DecryptorBE32<XChaCha20Poly1305>;

fn sealer(key: &[u8; 32], header: &[u8; HEADER]) -> Sealer {
    let cipher = XChaCha20Poly1305::new(GenericArray::from_slice(key));
    Sealer::from_aead(cipher, GenericArray::from_slice(&header[MAGIC.len()..]))
}

fn unsealer(key: &[u8; 32], header: &[u8; HEADER]) -> Unsealer {
    let cipher = XChaCha20Poly1305::new(GenericArray::from_slice(key));
    Unsealer::from_aead(cipher, GenericArray::from_slice(&header[MAGIC.len()..]))
}

fn new_header() -> [u8; HEADER] {
    let mut header = [0u8; HEADER];
    header[..MAGIC.len()].copy_from_slice(MAGIC);
    header[MAGIC.len()..].copy_from_slice(&ai_store::random_bytes(PREFIX));
    header
}

/// The number of segments a tar of `len` bytes takes: one at least.
fn segments(len: u64) -> u64 {
    len.div_ceil(SEGMENT as u64).max(1)
}

fn sealing_failed() -> io::Error {
    io::Error::other("the checkpoint could not be encrypted")
}

/// Encrypts the tar at `plain` into a new file at `out`, and returns the
/// encrypted file's size. It reads the tar in 64 KiB pieces, so a large
/// one never sits in memory whole.
///
/// # Errors
///
/// Either file can't be read or written, or the tar changed size while it
/// was read.
pub fn seal_file(plain: &Path, out: &Path, key: &[u8; 32]) -> io::Result<u64> {
    let mut input = File::open(plain)?;
    let len = input.metadata()?.len();
    let mut output = io::BufWriter::new(File::create(out)?);
    let header = new_header();
    output.write_all(&header)?;
    let mut sealer = sealer(key, &header);
    let mut buf = Vec::with_capacity(SEGMENT + TAG);
    let mut written = HEADER as u64;
    let mut read = |buf: &mut Vec<u8>, i: u64| {
        let n = (len - i * SEGMENT as u64).min(SEGMENT as u64) as usize;
        buf.clear();
        buf.resize(n, 0);
        input.read_exact(buf)
    };
    let last = segments(len) - 1;
    for i in 0..last {
        read(&mut buf, i)?;
        sealer.encrypt_next_in_place(&header, &mut buf).map_err(|_| sealing_failed())?;
        output.write_all(&buf)?;
        written += buf.len() as u64;
    }
    read(&mut buf, last)?;
    sealer.encrypt_last_in_place(&header, &mut buf).map_err(|_| sealing_failed())?;
    output.write_all(&buf)?;
    written += buf.len() as u64;
    let mut rest = [0u8; 1];
    if input.read(&mut rest)? != 0 {
        return Err(io::Error::other(format!("{} grew while it was encrypted", plain.display())));
    }
    output.flush()?;
    output.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    Ok(written)
}

/// Encrypts `plain` in memory, as [`seal_file`] does on disk.
///
/// # Errors
///
/// The cipher refused, which it does only past 2^32 segments.
pub fn seal(plain: &[u8], key: &[u8; 32]) -> io::Result<Vec<u8>> {
    let header = new_header();
    let mut out = Vec::with_capacity(sealed_len(plain.len() as u64) as usize);
    out.extend_from_slice(&header);
    let mut sealer = sealer(key, &header);
    let split = ((segments(plain.len() as u64) - 1) as usize) * SEGMENT;
    for chunk in plain[..split].chunks(SEGMENT) {
        let mut buf = chunk.to_vec();
        sealer.encrypt_next_in_place(&header, &mut buf).map_err(|_| sealing_failed())?;
        out.extend_from_slice(&buf);
    }
    let mut buf = plain[split..].to_vec();
    sealer.encrypt_last_in_place(&header, &mut buf).map_err(|_| sealing_failed())?;
    out.extend_from_slice(&buf);
    Ok(out)
}

/// Why an encrypted checkpoint can't be opened.
#[derive(Debug, PartialEq, Eq)]
pub enum OpenError {
    /// It doesn't start with [`MAGIC`].
    NotEncrypted,
    /// A segment's tag fails: another key, or changed, reordered or missing
    /// bytes.
    WrongKeyOrDamaged,
    /// It ends before its header or its first segment's tag.
    Short,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            OpenError::NotEncrypted => "it is not an encrypted 6529 AI checkpoint",
            OpenError::WrongKeyOrDamaged => "it doesn't open with the checkpoint's key: another key, or changed bytes",
            OpenError::Short => "it ends before its first segment does",
        })
    }
}

/// Opens an encrypted checkpoint piece by piece, as its bytes arrive.
pub struct Opener {
    key: [u8; 32],
    buf: Vec<u8>,
    header: Option<[u8; HEADER]>,
    opener: Option<Unsealer>,
}

impl Opener {
    pub fn new(key: &[u8; 32]) -> Opener {
        Opener { key: *key, buf: Vec::new(), header: None, opener: None }
    }

    /// Takes the next encrypted bytes, and returns the plain bytes they
    /// complete. A segment opens once a byte after it has arrived, since
    /// only the end of the file says which segment is the last.
    ///
    /// # Errors
    ///
    /// The bytes so far aren't an encrypted checkpoint, or don't open with
    /// the key.
    pub fn push(&mut self, data: &[u8]) -> Result<Vec<u8>, OpenError> {
        self.buf.extend_from_slice(data);
        if self.header.is_none() {
            if self.buf.len() < HEADER {
                if !MAGIC.starts_with(&self.buf[..self.buf.len().min(MAGIC.len())]) {
                    return Err(OpenError::NotEncrypted);
                }
                return Ok(Vec::new());
            }
            let header: [u8; HEADER] = self.buf[..HEADER].try_into().map_err(|_| OpenError::Short)?;
            if &header[..MAGIC.len()] != MAGIC {
                return Err(OpenError::NotEncrypted);
            }
            self.opener = Some(unsealer(&self.key, &header));
            self.header = Some(header);
            self.buf.drain(..HEADER);
        }
        let (Some(header), Some(opener)) = (self.header, self.opener.as_mut()) else { return Err(OpenError::Short) };
        let mut out = Vec::new();
        while self.buf.len() > SEGMENT + TAG {
            let mut segment: Vec<u8> = self.buf.drain(..SEGMENT + TAG).collect();
            opener.decrypt_next_in_place(&header, &mut segment).map_err(|_| OpenError::WrongKeyOrDamaged)?;
            out.extend_from_slice(&segment);
        }
        Ok(out)
    }

    /// Ends the file, and returns the last segment's plain bytes.
    ///
    /// # Errors
    ///
    /// The file ended too soon, or its last segment doesn't open.
    pub fn finish(mut self) -> Result<Vec<u8>, OpenError> {
        let (Some(header), Some(opener)) = (self.header, self.opener.take()) else {
            let start = &self.buf[..self.buf.len().min(MAGIC.len())];
            return Err(if MAGIC.starts_with(start) { OpenError::Short } else { OpenError::NotEncrypted });
        };
        if self.buf.len() < TAG {
            return Err(OpenError::Short);
        }
        let mut last = std::mem::take(&mut self.buf);
        opener.decrypt_last_in_place(&header, &mut last).map_err(|_| OpenError::WrongKeyOrDamaged)?;
        Ok(last)
    }
}

/// Opens a whole encrypted checkpoint held in memory.
///
/// # Errors
///
/// As [`Opener::push`] and [`Opener::finish`].
pub fn open(sealed: &[u8], key: &[u8; 32]) -> Result<Vec<u8>, OpenError> {
    let mut o = Opener::new(key);
    let mut out = o.push(sealed)?;
    out.extend(o.finish()?);
    Ok(out)
}

/// `keys/checkpoint.key` in the data folder.
pub fn owner_key_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("keys").join("checkpoint.key")
}

/// The key this computer's owner's checkpoints are encrypted under: 32
/// random bytes from the operating system, made the first time and kept as
/// 64 hex digits in `path`, readable by its owner only on Linux and macOS.
/// On Windows the file takes the data folder's permissions. Whoever reads
/// it can open every checkpoint of this computer's own sessions that they
/// fetch from IPFS.
///
/// # Errors
///
/// The file can't be read or written, or doesn't hold a key.
pub fn owner_key(path: &Path) -> io::Result<[u8; 32]> {
    let read = |path: &Path| -> io::Result<[u8; 32]> {
        let text = std::fs::read_to_string(path)?;
        ai_keys::hex::decode_fixed::<32>(text.trim()).map_err(|why| {
            io::Error::new(io::ErrorKind::InvalidData, format!("{} doesn't hold a key: {why}", path.display()))
        })
    };
    match read(path) {
        Ok(k) => return Ok(k),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        Err(_) => {}
    }
    let key: [u8; 32] = ai_store::random_bytes(32).try_into().map_err(|_| io::Error::other("no randomness"))?;
    let text = format!("{}\n", ai_keys::hex::encode(&key));
    // Another start that made a key first wins, and both read its key.
    ai_keys::files::write_private_new(path, text.as_bytes())?;
    read(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 7 + i / 300) as u8).collect()
    }

    #[test]
    fn a_checkpoint_opens_with_its_key_alone() {
        let key = [5; 32];
        for n in [0, 1, 1024, SEGMENT - 1, SEGMENT, SEGMENT + 1, 3 * SEGMENT, 3 * SEGMENT + 77] {
            let plain = data(n);
            let sealed = seal(&plain, &key).unwrap();
            assert_eq!(sealed.len() as u64, sealed_len(n as u64), "{n} bytes");
            assert_eq!(&sealed[..8], MAGIC);
            assert_eq!(open(&sealed, &key).unwrap(), plain, "{n} bytes");
            assert_eq!(open(&sealed, &[6; 32]), Err(OpenError::WrongKeyOrDamaged), "{n} bytes");
            // Byte by byte, as a slow fetch would bring it.
            let mut o = Opener::new(&key);
            let mut got = Vec::new();
            for b in &sealed {
                got.extend(o.push(std::slice::from_ref(b)).unwrap());
            }
            got.extend(o.finish().unwrap());
            assert_eq!(got, plain);
        }
        // Two encryptions of one tar differ, by their nonce prefix.
        assert_ne!(seal(&data(10), &key).unwrap(), seal(&data(10), &key).unwrap());
    }

    #[test]
    fn changed_cut_or_reordered_bytes_fail() {
        let key = [9; 32];
        let plain = data(3 * SEGMENT + 5);
        let sealed = seal(&plain, &key).unwrap();
        let mut flipped = sealed.clone();
        flipped[HEADER + 100] ^= 1;
        assert_eq!(open(&flipped, &key), Err(OpenError::WrongKeyOrDamaged));
        let mut prefix = sealed.clone();
        prefix[MAGIC.len()] ^= 1;
        assert_eq!(open(&prefix, &key), Err(OpenError::WrongKeyOrDamaged), "the nonce prefix is bound");
        // Cut after a whole segment: that segment wasn't sealed as the last.
        let cut = &sealed[..HEADER + 2 * (SEGMENT + TAG)];
        assert_eq!(open(cut, &key), Err(OpenError::WrongKeyOrDamaged));
        let seg = SEGMENT + TAG;
        let mut swapped = sealed[..HEADER].to_vec();
        swapped.extend_from_slice(&sealed[HEADER + seg..HEADER + 2 * seg]);
        swapped.extend_from_slice(&sealed[HEADER..HEADER + seg]);
        swapped.extend_from_slice(&sealed[HEADER + 2 * seg..]);
        assert_eq!(open(&swapped, &key), Err(OpenError::WrongKeyOrDamaged));
        assert_eq!(open(&plain, &key), Err(OpenError::NotEncrypted), "a plain tar is refused");
        assert_eq!(open(&sealed[..10], &key), Err(OpenError::Short));
        assert_eq!(open(&sealed[..HEADER + 3], &key), Err(OpenError::Short));
    }

    #[test]
    fn a_file_on_disk_seals_as_in_memory() {
        let dir = std::env::temp_dir().join(format!("ai-api-cipher-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let plain = data(2 * SEGMENT + 9);
        std::fs::write(dir.join("a.tar"), &plain).unwrap();
        let n = seal_file(&dir.join("a.tar"), &dir.join("a.sealed"), &[3; 32]).unwrap();
        let sealed = std::fs::read(dir.join("a.sealed")).unwrap();
        assert_eq!(n, sealed.len() as u64);
        assert_eq!(n, sealed_len(plain.len() as u64));
        assert_eq!(open(&sealed, &[3; 32]).unwrap(), plain);

        let path = owner_key_path(&dir);
        let k = owner_key(&path).unwrap();
        assert_eq!(owner_key(&path).unwrap(), k, "made once, then read");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::write(&path, "not a key").unwrap();
        assert!(owner_key(&path).unwrap_err().to_string().contains("doesn't hold a key"));
        assert_ne!(key_check(&k), k);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
