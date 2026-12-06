//! The chain's canonical encoding (CE): big-endian fixed-width integers,
//! fixed byte strings as they are, and a 4-byte length before `bytes`, a
//! string and each list. An option is one byte, 0 for none and 1 before the
//! value. A set is a list whose items rise strictly.
//!
//! [`Writer`] builds the bytes of a header, a body or a record, and
//! [`Reader`] takes them apart. A reader refuses bytes left over, a length
//! past the end, a list longer than its bound and a set whose items don't
//! rise, so each value has one encoding.

/// Why bytes didn't decode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeError(pub String);

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DecodeError {}

/// Builds CE bytes.
#[derive(Clone, Debug, Default)]
pub struct Writer {
    out: Vec<u8>,
}

impl Writer {
    pub fn new() -> Writer {
        Writer::default()
    }

    pub fn u8(mut self, v: u8) -> Writer {
        self.out.push(v);
        self
    }

    pub fn u16(mut self, v: u16) -> Writer {
        self.out.extend_from_slice(&v.to_be_bytes());
        self
    }

    pub fn u32(mut self, v: u32) -> Writer {
        self.out.extend_from_slice(&v.to_be_bytes());
        self
    }

    pub fn u64(mut self, v: u64) -> Writer {
        self.out.extend_from_slice(&v.to_be_bytes());
        self
    }

    pub fn u128(mut self, v: u128) -> Writer {
        self.out.extend_from_slice(&v.to_be_bytes());
        self
    }

    /// A fixed byte string, such as a `bytes32` or an address, as it is.
    pub fn fixed(mut self, v: &[u8]) -> Writer {
        self.out.extend_from_slice(v);
        self
    }

    /// `bytes`: its length as a u32, then the bytes.
    pub fn bytes(self, v: &[u8]) -> Writer {
        self.u32(len32(v.len())).fixed(v)
    }

    /// `opt<bytes32>`.
    pub fn opt32(self, v: Option<&[u8; 32]>) -> Writer {
        match v {
            None => self.u8(0),
            Some(w) => self.u8(1).fixed(w),
        }
    }

    /// `list<bytes>`.
    pub fn list_bytes<T: AsRef<[u8]>>(self, items: &[T]) -> Writer {
        let mut w = self.u32(len32(items.len()));
        for i in items {
            w = w.bytes(i.as_ref());
        }
        w
    }

    /// `list<bytes32>`.
    pub fn list32(self, items: &[[u8; 32]]) -> Writer {
        let mut w = self.u32(len32(items.len()));
        for i in items {
            w = w.fixed(i);
        }
        w
    }

    /// `list<uint16>`, and `set<uint16>` when the items rise.
    pub fn list_u16(self, items: &[u16]) -> Writer {
        let mut w = self.u32(len32(items.len()));
        for i in items {
            w = w.u16(*i);
        }
        w
    }

    pub fn finish(self) -> Vec<u8> {
        self.out
    }
}

/// A length as CE's u32. Every length here is bounded far below 2^32 by
/// the chain's 4,096-byte transactions and its record sizes.
fn len32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Takes CE bytes apart.
pub struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Reader<'a> {
        Reader { rest: bytes }
    }

    fn take(&mut self, n: usize, what: &str) -> Result<&'a [u8], DecodeError> {
        if self.rest.len() < n {
            return Err(DecodeError(format!("{what}: {n} bytes wanted, {} left", self.rest.len())));
        }
        let (a, b) = self.rest.split_at(n);
        self.rest = b;
        Ok(a)
    }

    pub fn u8(&mut self, what: &str) -> Result<u8, DecodeError> {
        Ok(self.take(1, what)?[0])
    }

    pub fn u16(&mut self, what: &str) -> Result<u16, DecodeError> {
        let b = self.take(2, what)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    pub fn u32(&mut self, what: &str) -> Result<u32, DecodeError> {
        let mut a = [0u8; 4];
        a.copy_from_slice(self.take(4, what)?);
        Ok(u32::from_be_bytes(a))
    }

    pub fn u64(&mut self, what: &str) -> Result<u64, DecodeError> {
        let mut a = [0u8; 8];
        a.copy_from_slice(self.take(8, what)?);
        Ok(u64::from_be_bytes(a))
    }

    pub fn u128(&mut self, what: &str) -> Result<u128, DecodeError> {
        let mut a = [0u8; 16];
        a.copy_from_slice(self.take(16, what)?);
        Ok(u128::from_be_bytes(a))
    }

    pub fn b32(&mut self, what: &str) -> Result<[u8; 32], DecodeError> {
        let mut a = [0u8; 32];
        a.copy_from_slice(self.take(32, what)?);
        Ok(a)
    }

    pub fn addr(&mut self, what: &str) -> Result<[u8; 20], DecodeError> {
        let mut a = [0u8; 20];
        a.copy_from_slice(self.take(20, what)?);
        Ok(a)
    }

    /// `bytes` of at most `max` bytes.
    pub fn bytes(&mut self, max: usize, what: &str) -> Result<Vec<u8>, DecodeError> {
        let n = self.u32(what)? as usize;
        if n > max {
            return Err(DecodeError(format!("{what}: {n} bytes, over its {max}")));
        }
        Ok(self.take(n, what)?.to_vec())
    }

    /// `opt<bytes32>`.
    pub fn opt32(&mut self, what: &str) -> Result<Option<[u8; 32]>, DecodeError> {
        match self.u8(what)? {
            0 => Ok(None),
            1 => Ok(Some(self.b32(what)?)),
            t => Err(DecodeError(format!("{what}: option tag {t}"))),
        }
    }

    /// A list's length, at most `max`.
    pub fn count(&mut self, max: usize, what: &str) -> Result<usize, DecodeError> {
        let n = self.u32(what)? as usize;
        if n > max {
            return Err(DecodeError(format!("{what}: {n} items, over its {max}")));
        }
        Ok(n)
    }

    /// `list<bytes>` of at most `max` items of at most `max_item` bytes.
    pub fn list_bytes(&mut self, max: usize, max_item: usize, what: &str) -> Result<Vec<Vec<u8>>, DecodeError> {
        let n = self.count(max, what)?;
        (0..n).map(|_| self.bytes(max_item, what)).collect()
    }

    /// `set<uint16>` of at most `max` items, strictly rising.
    pub fn set_u16(&mut self, max: usize, what: &str) -> Result<Vec<u16>, DecodeError> {
        let n = self.count(max, what)?;
        let v: Vec<u16> = (0..n).map(|_| self.u16(what)).collect::<Result<_, _>>()?;
        if v.windows(2).any(|w| w[0] >= w[1]) {
            return Err(DecodeError(format!("{what}: a set whose items don't rise")));
        }
        Ok(v)
    }

    /// How many bytes are left.
    pub fn left(&self) -> usize {
        self.rest.len()
    }

    /// Refuses bytes left over.
    pub fn end(self, what: &str) -> Result<(), DecodeError> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(DecodeError(format!("{what}: {} bytes left over", self.rest.len())))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip() {
        let b = Writer::new()
            .u8(1)
            .u16(0x1004)
            .u32(7)
            .u64(9)
            .u128(11)
            .bytes(b"ab")
            .opt32(None)
            .opt32(Some(&[3; 32]))
            .list_bytes(&[b"x".to_vec()])
            .list_u16(&[1, 4])
            .finish();
        let mut r = Reader::new(&b);
        assert_eq!(r.u8("a").unwrap(), 1);
        assert_eq!(r.u16("b").unwrap(), 0x1004);
        assert_eq!(r.u32("c").unwrap(), 7);
        assert_eq!(r.u64("d").unwrap(), 9);
        assert_eq!(r.u128("e").unwrap(), 11);
        assert_eq!(r.bytes(2, "f").unwrap(), b"ab");
        assert_eq!(r.opt32("g").unwrap(), None);
        assert_eq!(r.opt32("h").unwrap(), Some([3; 32]));
        assert_eq!(r.list_bytes(3, 64, "i").unwrap(), vec![b"x".to_vec()]);
        assert_eq!(r.set_u16(60, "j").unwrap(), vec![1, 4]);
        r.end("k").unwrap();
    }

    #[test]
    fn bad_bytes_are_refused() {
        assert!(Reader::new(&[0, 0, 0, 3, 1]).bytes(8, "short").is_err());
        assert!(Reader::new(&[0, 0, 0, 9]).bytes(8, "long").is_err());
        assert!(Reader::new(&[2]).opt32("tag").is_err());
        let falling = Writer::new().list_u16(&[4, 1]).finish();
        assert!(Reader::new(&falling).set_u16(60, "set").is_err());
        let twice = Writer::new().list_u16(&[4, 4]).finish();
        assert!(Reader::new(&twice).set_u16(60, "set").is_err());
        let mut r = Reader::new(&[1, 2]);
        r.u8("one").unwrap();
        assert!(r.end("left").is_err());
    }
}
