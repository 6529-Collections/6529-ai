//! Reads a GGUF file's header and checks that its tensors fill the file as
//! the pinned llama.cpp's type sizes say they should.
//!
//! llama.cpp checks only that a model file is long enough for its tensors.
//! A file written by a fork of llama.cpp that gives a type ID another size
//! loads anyway, and llama.cpp then reads that tensor's bytes in a format
//! the writer didn't use: the model answers with nonsense. This check gives
//! each tensor the size [`ggml_type`] gives its type, and refuses a file
//! whose tensors then overlap, leave a gap wider than the alignment's
//! padding, or leave more than that padding at the end of the file. It
//! catches a type whose size disagrees. A type ID of the same size and
//! another meaning passes.
//!
//! Model files are untrusted. The reader keeps the tensor list and five
//! keys, skips every other value without holding it, and refuses a header
//! that passes one of the limits below before it reads that far.
//!
//! The same headers give the fit check a model's shape ([`model_shape`]):
//! what its KV cache holds for each token of context, and its vocabulary,
//! which llama.cpp's compute buffer grows with.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

use ai_types::{Engine, ModelDescriptor, ModelFile};

/// The llama.cpp release that `pins/engines.tsv` pins, whose type sizes
/// [`ggml_type`] gives. A new pin needs the table read again from that
/// release's source, and a test fails until [`LLAMA_CPP_COMMIT`] matches
/// the pin.
pub const LLAMA_CPP_TAG: &str = "b12110";

/// The commit of [`LLAMA_CPP_TAG`].
pub const LLAMA_CPP_COMMIT: &str = "cd959bae99ff4bed22bef2604f45241c09bbb8c8";

/// The most header bytes the reader reads. The header of a 2.1 GB
/// Ministral 3 3B GGUF is 8.4 MB, most of it the tokenizer.
pub const MAX_HEADER_BYTES: u64 = 256 << 20;

/// The longest key. Keys such as `tokenizer.ggml.tokens` are tens of bytes.
const MAX_KEY_BYTES: u64 = 1024;

/// The longest string value, such as a chat template.
const MAX_STRING_BYTES: u64 = 64 << 20;

/// The most items in one array value.
const MAX_ARRAY_ITEMS: u64 = 1 << 24;

/// The most key-value pairs.
const MAX_KEYS: u64 = 1 << 16;

/// The most tensors in one file. The reader holds their list: 65,536
/// tensors with names of at most 63 bytes take about 10 MB.
const MAX_TENSORS: u64 = 1 << 16;

/// The most tensors a model's files list together. The model check and
/// the shape keep every file's list until the last is read, so a model of
/// many shards would otherwise hold 10 MB for each. The largest models
/// served list a few thousand.
const MAX_MODEL_TENSORS: u64 = MAX_TENSORS;

/// Adds one more file's tensors to a model's count, or says why the model
/// lists too many.
fn count_tensors(total: &mut u64, h: &Header) -> Result<(), String> {
    *total = total.saturating_add(h.tensors.len() as u64);
    if *total > MAX_MODEL_TENSORS {
        return Err(format!(
            "its files list more than {MAX_MODEL_TENSORS} tensors together, the most this check keeps for one model"
        ));
    }
    Ok(())
}

/// The longest tensor name: ggml's `GGML_MAX_NAME` is 64 with the closing
/// NUL, and gguf.cpp refuses a longer one.
const MAX_NAME_BYTES: u64 = 63;

/// ggml's `GGML_MAX_DIMS`.
const MAX_DIMS: u32 = 4;

/// The alignment of the data section and of each tensor when the file
/// doesn't set `general.alignment`.
const DEFAULT_ALIGNMENT: u64 = 32;

/// GGUF's value types, as gguf.h numbers them.
const TYPE_STRING: u32 = 8;
const TYPE_ARRAY: u32 = 9;

/// The keys the check reads. llama.cpp names the split keys in
/// src/llama-arch.cpp.
const KEY_ALIGNMENT: &[u8] = b"general.alignment";
const KEY_SPLIT_NO: &[u8] = b"split.no";
const KEY_SPLIT_COUNT: &[u8] = b"split.count";
const KEY_SPLIT_TENSORS: &[u8] = b"split.tensors.count";
/// The end of `<architecture>.attention.sliding_window`: the tokens a
/// layer with a sliding window keeps.
const KEY_SLIDING_WINDOW_END: &[u8] = b".attention.sliding_window";

/// A ggml tensor type: `block` values take `bytes` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GgmlType {
    pub name: &'static str,
    pub block: u64,
    pub bytes: u64,
}

const fn ty(name: &'static str, block: u64, bytes: u64) -> Option<GgmlType> {
    Some(GgmlType { name, block, bytes })
}

/// Every ggml type ID that llama.cpp b12110 (commit
/// cd959bae99ff4bed22bef2604f45241c09bbb8c8) reads, by ID. `type_traits` in
/// its ggml/src/ggml.c gives each type's block size and block struct, and
/// ggml/src/ggml-common.h gives each struct's size in a `static_assert`;
/// `QK_K` is 256 and `ggml_half` 2 bytes. IDs 4, 5, 31 to 33 and 36 to 38
/// were removed: ggml.c gives them block size 0, and gguf.cpp refuses them.
const GGML_TYPES: [Option<GgmlType>; 44] = [
    ty("f32", 1, 4),        // 0
    ty("f16", 1, 2),        // 1
    ty("q4_0", 32, 18),     // 2
    ty("q4_1", 32, 20),     // 3
    None,                   // 4, q4_2
    None,                   // 5, q4_3
    ty("q5_0", 32, 22),     // 6
    ty("q5_1", 32, 24),     // 7
    ty("q8_0", 32, 34),     // 8
    ty("q8_1", 32, 36),     // 9
    ty("q2_K", 256, 84),    // 10
    ty("q3_K", 256, 110),   // 11
    ty("q4_K", 256, 144),   // 12
    ty("q5_K", 256, 176),   // 13
    ty("q6_K", 256, 210),   // 14
    ty("q8_K", 256, 292),   // 15
    ty("iq2_xxs", 256, 66), // 16
    ty("iq2_xs", 256, 74),  // 17
    ty("iq3_xxs", 256, 98), // 18
    ty("iq1_s", 256, 50),   // 19
    ty("iq4_nl", 32, 18),   // 20
    ty("iq3_s", 256, 110),  // 21
    ty("iq2_s", 256, 82),   // 22
    ty("iq4_xs", 256, 136), // 23
    ty("i8", 1, 1),         // 24
    ty("i16", 1, 2),        // 25
    ty("i32", 1, 4),        // 26
    ty("i64", 1, 8),        // 27
    ty("f64", 1, 8),        // 28
    ty("iq1_m", 256, 56),   // 29
    ty("bf16", 1, 2),       // 30
    None,                   // 31, q4_0_4_4
    None,                   // 32, q4_0_4_8
    None,                   // 33, q4_0_8_8
    ty("tq1_0", 256, 54),   // 34
    ty("tq2_0", 256, 66),   // 35
    None,                   // 36, iq4_nl_4_4
    None,                   // 37, iq4_nl_4_8
    None,                   // 38, iq4_nl_8_8
    ty("mxfp4", 32, 17),    // 39
    ty("nvfp4", 64, 36),    // 40
    ty("q1_0", 128, 18),    // 41
    ty("q2_0", 64, 18),     // 42
    ty("f8_e4m3", 1, 1),    // 43
];

/// The size llama.cpp b12110 gives ggml type `id`, or `None` for an ID it
/// refuses.
pub fn ggml_type(id: u32) -> Option<GgmlType> {
    GGML_TYPES.get(id as usize).copied().flatten()
}

/// What the check reads from a GGUF header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub version: u32,
    /// `general.alignment`, or 32 when the file doesn't set it.
    pub alignment: u64,
    /// The byte after the last tensor info. The data section starts at the
    /// next multiple of the alignment.
    pub header_end: u64,
    pub tensors: Vec<TensorInfo>,
    pub split_no: Option<u64>,
    pub split_count: Option<u64>,
    pub split_tensors: Option<u64>,
    /// `<architecture>.attention.sliding_window`, when the model has layers
    /// that keep only that many recent tokens.
    pub sliding_window: Option<u64>,
}

/// One tensor as the header lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TensorInfo {
    pub name: String,
    /// The values along each dimension, at most 4.
    pub dims: Vec<u64>,
    pub ggml_type: u32,
    /// From the start of the data section.
    pub offset: u64,
}

/// Counts what it reads, and refuses to read past [`MAX_HEADER_BYTES`].
struct Reader<R> {
    inner: R,
    pos: u64,
}

impl<R: Read> Reader<R> {
    fn reserve(&self, n: u64) -> Result<(), String> {
        match self.pos.checked_add(n) {
            Some(end) if end <= MAX_HEADER_BYTES => Ok(()),
            _ => Err(format!(
                "its header runs past {MAX_HEADER_BYTES} bytes, the most this check reads; a GGUF header holds \
                 its keys and tensor list, which take far less"
            )),
        }
    }

    fn io_error(&self, e: io::Error) -> String {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            format!("the file ends at byte {} or soon after, inside its header; it is cut short", self.pos)
        } else {
            format!("cannot read its header at byte {}: {e}", self.pos)
        }
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        self.reserve(N as u64)?;
        let mut b = [0u8; N];
        self.inner.read_exact(&mut b).map_err(|e| self.io_error(e))?;
        self.pos += N as u64;
        Ok(b)
    }

    fn u32(&mut self) -> Result<u32, String> {
        self.array().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Result<u64, String> {
        self.array().map(u64::from_le_bytes)
    }

    /// Reads `n` bytes into memory; `n` is already checked against a small
    /// limit.
    fn bytes(&mut self, n: u64) -> Result<Vec<u8>, String> {
        self.reserve(n)?;
        let mut b = vec![0u8; n as usize];
        self.inner.read_exact(&mut b).map_err(|e| self.io_error(e))?;
        self.pos += n;
        Ok(b)
    }

    /// Reads past `n` bytes without holding them.
    fn skip(&mut self, n: u64) -> Result<(), String> {
        self.reserve(n)?;
        let got = io::copy(&mut self.inner.by_ref().take(n), &mut io::sink()).map_err(|e| self.io_error(e))?;
        if got < n {
            self.pos += got;
            return Err(self.io_error(io::ErrorKind::UnexpectedEof.into()));
        }
        self.pos += n;
        Ok(())
    }

    /// A string's length, checked against `max`.
    fn length(&mut self, max: u64, what: &str) -> Result<u64, String> {
        let at = self.pos;
        let n = self.u64()?;
        if n > max {
            return Err(format!("{what} at byte {at} claims {n} bytes, and the most this check takes is {max}"));
        }
        Ok(n)
    }

    /// Reads past one value of GGUF type `vtype`, which `key` names.
    fn skip_value(&mut self, vtype: u32, key: &str) -> Result<(), String> {
        if let Some(n) = fixed_size(vtype) {
            return self.skip(n);
        }
        match vtype {
            TYPE_STRING => {
                let n = self.length(MAX_STRING_BYTES, &format!("the value of {key}"))?;
                self.skip(n)
            }
            TYPE_ARRAY => {
                let item = self.u32()?;
                let count = self.u64()?;
                if count > MAX_ARRAY_ITEMS {
                    return Err(format!(
                        "the array {key} claims {count} items, and the most this check takes is {MAX_ARRAY_ITEMS}"
                    ));
                }
                if let Some(n) = fixed_size(item) {
                    // count and n are both small, so this can't overflow.
                    return self.skip(count * n);
                }
                if item != TYPE_STRING {
                    return Err(format!("the array {key} has items of GGUF type {item}, which no GGUF version has"));
                }
                for _ in 0..count {
                    let n = self.length(MAX_STRING_BYTES, &format!("a string in {key}"))?;
                    self.skip(n)?;
                }
                Ok(())
            }
            _ => Err(format!("the key {key} has GGUF type {vtype}, which no GGUF version has")),
        }
    }

    /// Reads one integer value of GGUF type `vtype`, which `key` names.
    fn int(&mut self, vtype: u32, key: &str) -> Result<u64, String> {
        let v: i128 = match vtype {
            0 => self.array::<1>()?[0].into(),
            1 => i8::from_le_bytes(self.array()?).into(),
            2 => u16::from_le_bytes(self.array()?).into(),
            3 => i16::from_le_bytes(self.array()?).into(),
            4 => self.u32()?.into(),
            5 => i32::from_le_bytes(self.array()?).into(),
            10 => self.u64()?.into(),
            11 => i64::from_le_bytes(self.array()?).into(),
            _ => return Err(format!("{key} has GGUF type {vtype}, and llama.cpp reads it as an integer")),
        };
        u64::try_from(v).map_err(|_| format!("{key} is {v}, and llama.cpp reads it as a count"))
    }
}

/// The size of one value of a fixed-size GGUF type.
fn fixed_size(vtype: u32) -> Option<u64> {
    match vtype {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    }
}

/// Reads a GGUF header, version 2 or 3, little-endian, from the start of a
/// file. It reads only the header, never the tensors' data.
pub fn read_header(source: impl Read) -> Result<Header, String> {
    let mut r = Reader { inner: source, pos: 0 };
    let magic: [u8; 4] = r.array()?;
    if &magic != b"GGUF" {
        return Err(format!("it starts with {magic:02x?}, not \"GGUF\"; it is no GGUF file"));
    }
    let version = r.u32()?;
    if !matches!(version, 2 | 3) {
        return Err(format!(
            "it is GGUF version {version}, and llama.cpp {LLAMA_CPP_TAG} reads versions 2 and 3, little-endian"
        ));
    }
    let n_tensors = r.u64()?;
    if n_tensors > MAX_TENSORS {
        return Err(format!("it claims {n_tensors} tensors, and the most this check takes is {MAX_TENSORS}"));
    }
    let n_keys = r.u64()?;
    if n_keys > MAX_KEYS {
        return Err(format!("it claims {n_keys} keys, and the most this check takes is {MAX_KEYS}"));
    }

    let mut alignment = None;
    let (mut split_no, mut split_count, mut split_tensors, mut sliding_window) = (None, None, None, None);
    for _ in 0..n_keys {
        let n = r.length(MAX_KEY_BYTES, "a key")?;
        let key = r.bytes(n)?;
        let name = String::from_utf8_lossy(&key).into_owned();
        let vtype = r.u32()?;
        let slot = match key.as_slice() {
            KEY_ALIGNMENT => {
                if vtype != 4 {
                    return Err(format!(
                        "general.alignment has GGUF type {vtype}, and llama.cpp reads only type 4, u32"
                    ));
                }
                &mut alignment
            }
            KEY_SPLIT_NO => &mut split_no,
            KEY_SPLIT_COUNT => &mut split_count,
            KEY_SPLIT_TENSORS => &mut split_tensors,
            k if k.ends_with(KEY_SLIDING_WINDOW_END) && matches!(vtype, 4 | 5 | 10 | 11) => &mut sliding_window,
            _ => {
                r.skip_value(vtype, &name)?;
                continue;
            }
        };
        if slot.is_some() {
            return Err(format!("the key {name} appears twice, which llama.cpp refuses"));
        }
        *slot = Some(r.int(vtype, &name)?);
    }
    let alignment = alignment.unwrap_or(DEFAULT_ALIGNMENT);
    if !alignment.is_power_of_two() {
        return Err(format!("general.alignment is {alignment}, and llama.cpp takes only a power of 2"));
    }

    let mut tensors = Vec::new();
    for _ in 0..n_tensors {
        let n = r.length(MAX_NAME_BYTES, "a tensor name")?;
        let name = String::from_utf8_lossy(&r.bytes(n)?).into_owned();
        let n_dims = r.u32()?;
        if n_dims > MAX_DIMS {
            return Err(format!("tensor {name} has {n_dims} dimensions, and ggml takes at most {MAX_DIMS}"));
        }
        let mut dims = Vec::with_capacity(n_dims as usize);
        for _ in 0..n_dims {
            let d = r.u64()?;
            if d > i64::MAX as u64 {
                return Err(format!("tensor {name} has a dimension of {d} values, which llama.cpp reads as negative"));
            }
            dims.push(d);
        }
        let ggml_type = r.u32()?;
        let offset = r.u64()?;
        tensors.push(TensorInfo { name, dims, ggml_type, offset });
    }
    Ok(Header { version, alignment, header_end: r.pos, tensors, split_no, split_count, split_tensors, sliding_window })
}

/// The next multiple of `alignment`, a power of 2, at or after `n`.
fn align_up(n: u64, alignment: u64) -> Option<u64> {
    n.checked_add(alignment - 1).map(|x| x & !(alignment - 1))
}

/// How llama.cpp stores a type, for messages.
fn describe(id: u32, t: GgmlType) -> String {
    let per = if t.block == 1 {
        format!("{} a value", plural(t.bytes, "byte"))
    } else {
        format!("{} for each {} values", plural(t.bytes, "byte"), t.block)
    };
    format!("ggml type {id} ({}), which llama.cpp {LLAMA_CPP_TAG} stores as {per}", t.name)
}

fn plural(n: u64, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// What to do about a size that disagrees, said once after each such error.
fn advice() -> String {
    format!(
        "The program that wrote the file gives a type another size than llama.cpp {LLAMA_CPP_TAG} does, or added \
         bytes its header doesn't describe. Use a GGUF made for mainline llama.cpp."
    )
}

/// A tensor with the size its type gives it.
struct Span<'h> {
    tensor: &'h TensorInfo,
    ty: GgmlType,
    values: u64,
    bytes: u64,
}

impl Span<'_> {
    fn what(&self) -> String {
        format!("tensor {} has {}", self.tensor.name, describe(self.tensor.ggml_type, self.ty))
    }
}

fn span(t: &TensorInfo, alignment: u64) -> Result<Span<'_>, String> {
    let ty = ggml_type(t.ggml_type).ok_or_else(|| {
        format!(
            "tensor {} has ggml type {}, which llama.cpp {LLAMA_CPP_TAG} doesn't read: it reads 0 to 43, except 4, \
             5, 31 to 33 and 36 to 38. Use a GGUF made for mainline llama.cpp.",
            t.name, t.ggml_type
        )
    })?;
    let row = t.dims.first().copied().unwrap_or(1);
    if !row.is_multiple_of(ty.block) {
        return Err(format!(
            "tensor {} has {row} values a row, and its ggml type {} ({}) packs values in blocks of {}",
            t.name, t.ggml_type, ty.name, ty.block
        ));
    }
    let values =
        t.dims.iter().try_fold(1u64, |acc, &d| acc.checked_mul(d)).filter(|&v| v <= i64::MAX as u64).ok_or_else(
            || format!("tensor {} has dimensions {:?}, more values than llama.cpp can count", t.name, t.dims),
        )?;
    let bytes = (values / ty.block)
        .checked_mul(ty.bytes)
        .ok_or_else(|| format!("tensor {} has dimensions {:?}, more bytes than llama.cpp can count", t.name, t.dims))?;
    if !t.offset.is_multiple_of(alignment) {
        return Err(format!(
            "tensor {} starts at byte {} of the data section, which is no multiple of the alignment, {alignment}",
            t.name, t.offset
        ));
    }
    Ok(Span { tensor: t, ty, values, bytes })
}

/// Checks that the tensors `h` lists fill a file of `file_len` bytes, by
/// llama.cpp b12110's type sizes: each tensor starts at an aligned offset,
/// the first at the start of the data section and each next one right
/// after the padding that follows the one before. After the last tensor the
/// file holds at most that padding.
pub fn check_layout(h: &Header, file_len: u64) -> Result<(), String> {
    let a = h.alignment;
    let too_big = || format!("its header puts the data section past {} bytes", u64::MAX);
    let data_start = align_up(h.header_end, a).ok_or_else(too_big)?;

    let mut spans = h.tensors.iter().map(|t| span(t, a)).collect::<Result<Vec<_>, _>>()?;
    spans.sort_by_key(|s| (s.tensor.offset, s.bytes));

    let mut end = 0u64;
    let mut prev: Option<&Span> = None;
    for s in &spans {
        let start = s.tensor.offset;
        let padded = align_up(end, a).ok_or_else(too_big)?;
        // `end` is above 0 only after a tensor, so an overlap has a `prev`.
        if let Some(p) = prev.filter(|_| start < end) {
            return Err(format!(
                "{}, so it takes {} bytes from byte {} of the data section. That overlaps tensor {}, which starts \
                 at byte {start}. {}",
                p.what(),
                p.bytes,
                p.tensor.offset,
                s.tensor.name,
                advice()
            ));
        }
        if start > padded {
            return Err(match prev {
                None => format!(
                    "its data section starts with {start} bytes before the first tensor, {}, which llama.cpp \
                     doesn't read. {}",
                    s.tensor.name,
                    advice()
                ),
                Some(p) => format!(
                    "{}, so its {} values take {} bytes. {} bytes lie between its end and tensor {}, and padding \
                     allows at most {}. {}",
                    p.what(),
                    p.values,
                    p.bytes,
                    start - end,
                    s.tensor.name,
                    a - 1,
                    advice()
                ),
            });
        }
        end = start.checked_add(s.bytes).ok_or_else(too_big)?;
        prev = Some(s);
    }

    let described = match prev {
        Some(_) => data_start.checked_add(end).ok_or_else(too_big)?,
        // gguf.cpp seeks to the data section only when there are tensors.
        None => h.header_end,
    };
    if described > file_len {
        let last = prev.map_or(String::new(), |p| format!(", and tensor {} ends at byte {described}", p.tensor.name));
        return Err(format!("the file is {file_len} bytes{last}; it is cut short"));
    }
    let left = file_len - described;
    if left >= a {
        return Err(match prev {
            Some(p) => format!(
                "{}, so its {} values take {} bytes. {left} bytes follow it to the end of the file, and padding \
                 allows at most {}. {}",
                p.what(),
                p.values,
                p.bytes,
                a - 1,
                advice()
            ),
            None => {
                format!("{left} bytes follow its header, and it lists no tensors; padding allows at most {}", a - 1)
            }
        });
    }
    Ok(())
}

/// Reads the header of the GGUF file at `path` and checks its layout
/// against the file's length. It reads the header and the length that the
/// file system reports, never the tensors' data.
pub fn check_file(path: &Path) -> Result<Header, String> {
    let file = File::open(path).map_err(|e| format!("cannot open it: {e}"))?;
    let len = file.metadata().map_err(|e| format!("cannot read its size: {e}"))?.len();
    let header = read_header(BufReader::with_capacity(1 << 16, file))?;
    check_layout(&header, len)?;
    Ok(header)
}

/// Checks the GGUF files that llama.cpp loads for `model`, whose files are
/// in `dir`: each file's layout on its own, and the file with role "model"
/// and those with role "shard" as one split set. A "vision" or "speech"
/// file, which llama-server loads with `--mmproj`, is checked on its own.
/// Another engine's model passes unread.
pub fn check_model(model: &ModelDescriptor, dir: &Path) -> Result<(), String> {
    if model.engine != Engine::LlamaCpp {
        return Ok(());
    }
    let mut set = Vec::new();
    let mut total = 0;
    let roles = ["model", "shard", "vision", crate::catalog::SPEECH_ROLE];
    for role in roles {
        for f in model.files.iter().filter(|f| f.role == role) {
            let h = check_file(&dir.join(&f.name)).map_err(|e| format!("{}: {e}", f.name))?;
            if role == "model" || role == "shard" {
                count_tensors(&mut total, &h).map_err(|e| format!("{}: {e}", model.id))?;
                set.push((f, h));
            }
        }
    }
    check_split(&set)
}

/// What a llama.cpp model's engine holds for each token of context, and
/// what its compute buffer grows with, from the tensors its headers list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelShape {
    /// The key and the value elements one token takes in the KV cache,
    /// summed over the layers that keep the whole context.
    pub full: (u64, u64),
    /// The same, summed over the layers that keep only `window` tokens.
    pub windowed: (u64, u64),
    /// The sliding window's tokens, when the model has one.
    pub window: Option<u64>,
    /// The tokens of its vocabulary: the rows of its output, which
    /// llama.cpp computes for each token of a batch.
    pub vocab: u64,
}

/// The shape of a model whose files' headers are `headers`. Each layer's
/// `attn_k.weight` and `attn_v.weight` give its keys' and values' width,
/// the second dimension; `token_embd.weight` or `output.weight` the
/// vocabulary. A model whose header names a sliding window has some layers
/// that keep only that window. Which ones, llama.cpp decides by
/// architecture: here every second layer counts as windowed, as gpt-oss
/// and Gemma 2 have it, which counts more than Gemma 3's five in six. None
/// when no layer has both tensors, as for keys and values in one tensor or
/// compressed into one, which the caller then estimates.
pub fn shape_of(headers: &[Header]) -> Option<ModelShape> {
    let window = headers.iter().find_map(|h| h.sliding_window).filter(|&w| w > 0);
    let tensors = || headers.iter().flat_map(|h| h.tensors.iter());
    let width = |name: &str| tensors().find(|t| t.name == name).and_then(|t| t.dims.get(1).copied());
    let (mut full, mut windowed, mut layers) = ((0, 0), (0, 0), 0u64);
    for layer in 0.. {
        let (Some(k), Some(v)) =
            (width(&format!("blk.{layer}.attn_k.weight")), width(&format!("blk.{layer}.attn_v.weight")))
        else {
            // A layer without its own keys, such as a recurrent one, holds
            // none; the layers end where no block tensor is left.
            if tensors().any(|t| t.name.starts_with(&format!("blk.{layer}."))) {
                continue;
            }
            break;
        };
        let into = if window.is_some() && layer % 2 == 0 { &mut windowed } else { &mut full };
        into.0 += k;
        into.1 += v;
        layers += 1;
    }
    if layers == 0 {
        return None;
    }
    let vocab = width("token_embd.weight").or_else(|| width("output.weight")).unwrap_or(0);
    Some(ModelShape { full, windowed, window, vocab })
}

/// The shape of `model`, from the headers of its GGUF files in `dir`: the
/// file with role "model" and those with role "shard". None for another
/// engine's model, a file not there yet, or a header that doesn't read; it
/// reads only the headers.
pub fn model_shape(model: &ModelDescriptor, dir: &Path) -> Option<ModelShape> {
    if model.engine != Engine::LlamaCpp {
        return None;
    }
    let mut headers = Vec::new();
    let mut total = 0;
    for f in model.files.iter().filter(|f| f.role == "model" || f.role == "shard") {
        let file = File::open(dir.join(&f.name)).ok()?;
        let h = read_header(BufReader::with_capacity(1 << 16, file)).ok()?;
        count_tensors(&mut total, &h).ok()?;
        headers.push(h);
    }
    shape_of(&headers)
}

/// Checks that the split keys of a model's files agree with the files the
/// model lists. The first is the file with role "model"; llama.cpp starts
/// from it and finds the others by its name.
fn check_split(set: &[(&ModelFile, Header)]) -> Result<(), String> {
    let Some(((first, head), _)) = set.split_first() else { return Ok(()) };
    let count = head.split_count.unwrap_or(1);
    if count <= 1 {
        if set.len() > 1 {
            let said = head.split_count.map_or("no split.count".to_string(), |c| format!("split.count {c}"));
            return Err(format!(
                "{}: its header has {said}, so llama.cpp loads it alone, and the model lists {} with role \"shard\"",
                first.name,
                plural(set.len() as u64 - 1, "more file")
            ));
        }
        return Ok(());
    }
    if count != set.len() as u64 {
        return Err(format!(
            "{}: its split.count is {count}, and the model lists {} files with role \"model\" or \"shard\"",
            first.name,
            set.len()
        ));
    }
    let first_suffix = format!("-00001-of-{count:05}.gguf");
    let prefix = first.name.strip_suffix(&first_suffix).filter(|p| !p.is_empty()).ok_or_else(|| {
        format!(
            "{}: llama.cpp finds the other {} shards by this file's name, which must end in {first_suffix}",
            first.name,
            count - 1
        )
    })?;
    let mut seen = HashSet::new();
    for (i, (f, h)) in set.iter().enumerate() {
        if h.split_count != Some(count) {
            let said = h.split_count.map_or("no split.count".to_string(), |c| format!("split.count {c}"));
            return Err(format!("{}: its header has {said}, and {} has split.count {count}", f.name, first.name));
        }
        let no = h.split_no.ok_or_else(|| format!("{}: its header has no split.no, which llama.cpp needs", f.name))?;
        if i == 0 && no != 0 {
            return Err(format!(
                "{}: its split.no is {no}, and llama.cpp needs the file with role \"model\" to be split.no 0",
                f.name
            ));
        }
        if no >= count || !seen.insert(no) {
            return Err(format!(
                "{}: its split.no is {no}, which is past split.count {count} or another shard's",
                f.name
            ));
        }
        let want = format!("{prefix}-{:05}-of-{count:05}.gguf", no + 1);
        if f.name != want {
            return Err(format!("{}: its split.no is {no}, so llama.cpp looks for it as {want}", f.name));
        }
    }
    if let Some(total) = head.split_tensors {
        let held: u64 = set.iter().map(|(_, h)| h.tensors.len() as u64).sum();
        if held != total {
            return Err(format!(
                "{}: its split.tensors.count is {total}, and the {count} shards hold {held} tensors",
                first.name
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A key's value, as the test files write it.
    enum V<'a> {
        U16(u16),
        U32(u32),
        I32(i32),
        Str(&'a str),
        Strs(&'a [&'a str]),
        F32s(&'a [f32]),
    }

    fn put_str(out: &mut Vec<u8>, s: &str) {
        out.extend((s.len() as u64).to_le_bytes());
        out.extend(s.as_bytes());
    }

    /// One tensor: name, dimensions, type ID and offset.
    type T<'a> = (&'a str, &'a [u64], u32, u64);

    /// A GGUF file: header, padding to `alignment`, then `data` bytes.
    fn gguf(keys: &[(&str, V)], tensors: &[T], alignment: u64, data: u64) -> Vec<u8> {
        let mut out = b"GGUF".to_vec();
        out.extend(3u32.to_le_bytes());
        out.extend((tensors.len() as u64).to_le_bytes());
        out.extend((keys.len() as u64).to_le_bytes());
        for (k, v) in keys {
            put_str(&mut out, k);
            match v {
                V::U16(x) => {
                    out.extend(2u32.to_le_bytes());
                    out.extend(x.to_le_bytes());
                }
                V::U32(x) => {
                    out.extend(4u32.to_le_bytes());
                    out.extend(x.to_le_bytes());
                }
                V::I32(x) => {
                    out.extend(5u32.to_le_bytes());
                    out.extend(x.to_le_bytes());
                }
                V::Str(s) => {
                    out.extend(8u32.to_le_bytes());
                    put_str(&mut out, s);
                }
                V::Strs(list) => {
                    out.extend(9u32.to_le_bytes());
                    out.extend(8u32.to_le_bytes());
                    out.extend((list.len() as u64).to_le_bytes());
                    for s in *list {
                        put_str(&mut out, s);
                    }
                }
                V::F32s(list) => {
                    out.extend(9u32.to_le_bytes());
                    out.extend(6u32.to_le_bytes());
                    out.extend((list.len() as u64).to_le_bytes());
                    for x in *list {
                        out.extend(x.to_le_bytes());
                    }
                }
            }
        }
        for (name, dims, t, offset) in tensors {
            put_str(&mut out, name);
            out.extend((dims.len() as u32).to_le_bytes());
            for d in *dims {
                out.extend(d.to_le_bytes());
            }
            out.extend(t.to_le_bytes());
            out.extend(offset.to_le_bytes());
        }
        out.resize(align_up(out.len() as u64, alignment).unwrap() as usize, 0);
        out.resize(out.len() + data as usize, 0x5a);
        out
    }

    /// Tensors laid out as a writer for llama.cpp b12110 lays them out:
    /// each after the padded end of the one before. Returns the tensors
    /// and the data section's length with the last tensor padded.
    fn packed<'a>(list: &[(&'a str, &'a [u64], u32)], alignment: u64) -> (Vec<T<'a>>, u64) {
        let mut offset = 0;
        let mut out = Vec::new();
        for &(name, dims, t) in list {
            out.push((name, dims, t, offset));
            let ty = ggml_type(t).unwrap();
            let bytes = dims.iter().product::<u64>() / ty.block * ty.bytes;
            offset = align_up(offset + bytes, alignment).unwrap();
        }
        (out, offset)
    }

    fn header_of(bytes: &[u8]) -> Header {
        read_header(bytes).unwrap()
    }

    fn check(bytes: &[u8]) -> Result<(), String> {
        let h = read_header(bytes)?;
        check_layout(&h, bytes.len() as u64)
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ai-models-gguf-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const LAYERS: &[(&str, &[u64], u32)] = &[
        ("token_embd.weight", &[256, 4], 12),
        ("blk.0.attn_norm.weight", &[3], 0),
        ("blk.0.ffn_up.weight", &[64, 2], 8),
        ("output_norm.weight", &[5], 30),
    ];

    fn good_keys() -> Vec<(&'static str, V<'static>)> {
        vec![
            ("general.architecture", V::Str("llama")),
            ("tokenizer.ggml.tokens", V::Strs(&["<s>", "</s>", "hello", "world"])),
            ("tokenizer.ggml.scores", V::F32s(&[0.0, 0.0, -1.5, -2.5])),
        ]
    }

    #[test]
    fn a_file_laid_out_by_the_pinned_sizes_passes() {
        let (tensors, data) = packed(LAYERS, 32);
        let file = gguf(&good_keys(), &tensors, 32, data);
        let h = header_of(&file);
        assert_eq!((h.version, h.alignment, h.tensors.len()), (3, 32, 4));
        assert_eq!(h.tensors[0].dims, [256, 4]);
        check_layout(&h, file.len() as u64).unwrap();

        // A writer may leave the last tensor's padding off.
        let last_pad = data - (tensors[3].3 + 10);
        check(&file[..file.len() - last_pad as usize]).unwrap();

        // general.alignment moves every offset.
        let mut keys = good_keys();
        keys.push(("general.alignment", V::U32(64)));
        let (tensors, data) = packed(LAYERS, 64);
        let file = gguf(&keys, &tensors, 64, data);
        assert_eq!(header_of(&file).alignment, 64);
        check(&file).unwrap();

        // A file of no tensors, such as a vocabulary alone.
        check(&gguf(&good_keys(), &[], 32, 0)).unwrap();
    }

    #[test]
    fn a_last_tensor_with_more_bytes_than_its_type_takes_is_refused() {
        // A fork's type 43 is MXFP8: 33 bytes for each 32 values. llama.cpp
        // b12110's type 43 is F8_E4M3, 1 byte a value.
        let dims: &[u64] = &[256, 30];
        let fork_bytes = 256 * 30 / 32 * 33;
        let file = gguf(&good_keys(), &[("per_layer_token_embd.weight", dims, 43, 0)], 32, fork_bytes);
        let e = check(&file).unwrap_err();
        for want in ["per_layer_token_embd.weight", "ggml type 43 (f8_e4m3)", "1 byte a value", "240 bytes follow it"] {
            assert!(e.contains(want), "{want:?} missing from: {e}");
        }

        // Up to 31 bytes after it are padding.
        let file = gguf(&good_keys(), &[("per_layer_token_embd.weight", dims, 43, 0)], 32, 256 * 30 + 31);
        check(&file).unwrap();
        let file = gguf(&good_keys(), &[("per_layer_token_embd.weight", dims, 43, 0)], 32, 256 * 30 + 32);
        assert!(check(&file).unwrap_err().contains("32 bytes follow it"));
    }

    #[test]
    fn the_shard_that_loaded_as_gibberish_is_refused() {
        // The ninth shard of a 9-shard GGUF: one tensor of type 43, written
        // as MXFP8, in a file of 202,758,032,592 bytes whose data section
        // starts at byte 192.
        let h = Header {
            version: 3,
            alignment: 32,
            header_end: 170,
            tensors: vec![TensorInfo {
                name: "per_layer_token_embd.weight".into(),
                dims: vec![256, 768_022_850],
                ggml_type: 43,
                offset: 0,
            }],
            split_no: Some(8),
            split_count: Some(9),
            split_tensors: None,
            sliding_window: None,
        };
        let e = check_layout(&h, 202_758_032_592).unwrap_err();
        assert!(e.contains("196613849600 values take 196613849600 bytes"), "{e}");
        assert!(e.contains("6144182800 bytes follow it"), "{e}");
    }

    #[test]
    fn unknown_and_removed_type_ids_are_refused() {
        for t in [4, 5, 31, 33, 36, 38, 44, 1000, u32::MAX] {
            let file = gguf(&[], &[("w", &[32], t, 0)], 32, 64);
            let e = check(&file).unwrap_err();
            assert!(e.contains(&format!("ggml type {t}, which llama.cpp b12110 doesn't read")), "{e}");
        }
        assert!(GGML_TYPES.iter().enumerate().all(|(i, t)| t.is_some() == ggml_type(i as u32).is_some()));
    }

    #[test]
    fn block_sizes_agree_with_the_bits_per_value_ggml_states() {
        // The comments above these block structs in ggml-common.h give
        // their bits per value, a second source for the table's sizes.
        let stated = [
            (10, 2.625),
            (11, 3.4375),
            (12, 4.5),
            (13, 5.5),
            (14, 6.5625),
            (16, 2.0625),
            (17, 2.3125),
            (18, 3.0625),
            (19, 1.5625),
            (21, 3.4375),
            (22, 2.5625),
            (29, 1.75),
            (34, 1.6875),
            (35, 2.0625),
        ];
        for (id, bits) in stated {
            let t = ggml_type(id).unwrap();
            assert_eq!(t.bytes as f64 * 8.0 / t.block as f64, bits, "{}", t.name);
        }
    }

    #[test]
    fn a_row_that_splits_a_block_is_refused() {
        let file = gguf(&[], &[("w", &[100, 2], 2, 0)], 32, 128);
        assert!(check(&file).unwrap_err().contains("100 values a row"));
    }

    #[test]
    fn overlapping_unaligned_and_gapped_tensors_are_refused() {
        // b starts inside a, which takes 64 bytes.
        let file = gguf(&[], &[("a", &[16], 0, 0), ("b", &[16], 0, 32)], 32, 96);
        let e = check(&file).unwrap_err();
        assert!(e.contains("tensor a has ggml type 0 (f32)") && e.contains("overlaps tensor b"), "{e}");

        // Listed out of order, the same two still overlap.
        let file = gguf(&[], &[("b", &[16], 0, 32), ("a", &[16], 0, 0)], 32, 96);
        assert!(check(&file).unwrap_err().contains("overlaps tensor b"));

        let file = gguf(&[], &[("a", &[4], 0, 16)], 32, 64);
        assert!(check(&file).unwrap_err().contains("tensor a starts at byte 16"));

        // 96 bytes between a's end and b: a's type is too small for them.
        let file = gguf(&[], &[("a", &[8], 0, 0), ("b", &[8], 0, 128)], 32, 160);
        let e = check(&file).unwrap_err();
        assert!(e.contains("96 bytes lie between its end and tensor b"), "{e}");

        let file = gguf(&[], &[("a", &[8], 0, 64)], 32, 96);
        assert!(check(&file).unwrap_err().contains("64 bytes before the first tensor, a"));

        // Empty tensors may share an offset with the next.
        let file = gguf(&[], &[("e", &[0], 0, 0), ("a", &[8], 0, 0)], 32, 32);
        check(&file).unwrap();
    }

    #[test]
    fn a_truncated_file_is_refused() {
        let (tensors, data) = packed(LAYERS, 32);
        let file = gguf(&good_keys(), &tensors, 32, data);
        let last_end = (file.len() as u64 - data) + tensors[3].3 + 10;
        for cut in 0..last_end as usize {
            let part = &file[..cut];
            let e = match read_header(part) {
                Err(e) => e,
                Ok(h) => check_layout(&h, cut as u64).unwrap_err(),
            };
            assert!(e.contains("cut short"), "cut at {cut}: {e}");
        }
    }

    /// The bytes of a header up to its first key, claiming `n_keys` keys.
    fn start(n_tensors: u64, n_keys: u64) -> Vec<u8> {
        let mut out = b"GGUF".to_vec();
        out.extend(3u32.to_le_bytes());
        out.extend(n_tensors.to_le_bytes());
        out.extend(n_keys.to_le_bytes());
        out
    }

    #[test]
    fn oversized_header_fields_are_refused_before_they_are_read() {
        let e = read_header(&start(1 << 40, 0)[..]).unwrap_err();
        assert!(e.contains("claims 1099511627776 tensors"), "{e}");
        let e = read_header(&start(0, u64::MAX)[..]).unwrap_err();
        assert!(e.contains("keys"), "{e}");

        // A key of 2^62 bytes.
        let mut f = start(0, 1);
        f.extend((1u64 << 62).to_le_bytes());
        assert!(read_header(&f[..]).unwrap_err().contains("a key at byte 24 claims 4611686018427387904 bytes"));

        // A string value of 2^40 bytes.
        let mut f = start(0, 1);
        put_str(&mut f, "tokenizer.chat_template");
        f.extend(8u32.to_le_bytes());
        f.extend((1u64 << 40).to_le_bytes());
        assert!(read_header(&f[..]).unwrap_err().contains("the value of tokenizer.chat_template"));

        // An array of 2^40 items.
        let mut f = start(0, 1);
        put_str(&mut f, "tokenizer.ggml.tokens");
        f.extend(9u32.to_le_bytes());
        f.extend(8u32.to_le_bytes());
        f.extend((1u64 << 40).to_le_bytes());
        assert!(read_header(&f[..]).unwrap_err().contains("claims 1099511627776 items"));

        // A tensor name of 64 bytes, and 5 dimensions.
        let mut f = start(1, 0);
        put_str(&mut f, &"n".repeat(64));
        assert!(read_header(&f[..]).unwrap_err().contains("a tensor name at byte 24 claims 64 bytes"));
        let mut f = start(1, 0);
        put_str(&mut f, "w");
        f.extend(5u32.to_le_bytes());
        assert!(read_header(&f[..]).unwrap_err().contains("5 dimensions"));

        // Two arrays of 128 MiB each fit their own limits, and together
        // pass the header's. The reader refuses the second before it reads
        // it, from a source that never ends.
        let array = |key: &str| {
            let mut f = Vec::new();
            put_str(&mut f, key);
            f.extend(9u32.to_le_bytes());
            f.extend(10u32.to_le_bytes());
            f.extend(MAX_ARRAY_ITEMS.to_le_bytes());
            f
        };
        let mut first = start(0, 2);
        first.extend(array("a"));
        let source = io::Cursor::new(first)
            .chain(io::repeat(0).take(MAX_ARRAY_ITEMS * 8))
            .chain(io::Cursor::new(array("b")))
            .chain(io::repeat(0));
        let e = read_header(source).unwrap_err();
        assert!(e.contains("runs past 268435456 bytes"), "{e}");
    }

    #[test]
    fn malformed_headers_are_refused() {
        assert!(check(b"GGML\x03\0\0\0").unwrap_err().contains("no GGUF file"));
        let mut f = b"GGUF".to_vec();
        f.extend(1u32.to_le_bytes());
        assert!(read_header(&f[..]).unwrap_err().contains("version 1"));
        // A version 3 file written big-endian.
        let mut f = b"GGUF".to_vec();
        f.extend(3u32.to_be_bytes());
        assert!(read_header(&f[..]).unwrap_err().contains("version 50331648"));

        let file = gguf(&[("general.alignment", V::U16(32))], &[], 32, 0);
        assert!(check(&file).unwrap_err().contains("type 2"));
        let file = gguf(&[("general.alignment", V::U32(48))], &[], 32, 0);
        assert!(check(&file).unwrap_err().contains("power of 2"));
        let file = gguf(&[("split.no", V::U16(0)), ("split.no", V::U16(1))], &[], 32, 0);
        assert!(check(&file).unwrap_err().contains("appears twice"));
        let file = gguf(&[("split.count", V::Str("nine"))], &[], 32, 0);
        assert!(check(&file).unwrap_err().contains("integer"));
        let file = gguf(&[("split.tensors.count", V::I32(-1))], &[], 32, 0);
        assert!(check(&file).unwrap_err().contains("split.tensors.count is -1"));
    }

    fn file(name: &str, role: &str) -> ModelFile {
        ModelFile {
            name: name.into(),
            url: format!("https://example.com/{name}"),
            mirrors: vec![],
            sha256: "a".repeat(64),
            bytes: 1,
            role: role.into(),
        }
    }

    fn model(files: Vec<ModelFile>) -> ModelDescriptor {
        ModelDescriptor {
            id: "m".into(),
            engine: Engine::LlamaCpp,
            modality: ai_types::Modality::Chat,
            license: "MIT".into(),
            files,
        }
    }

    /// Writes shard `no` of `count`, holding one tensor of 128 bytes, and
    /// `split.tensors.count` when `total` is given.
    fn shard(dir: &Path, name: &str, no: u16, count: u16, total: Option<i32>) {
        let mut keys = vec![("split.no", V::U16(no)), ("split.count", V::U16(count))];
        if let Some(t) = total {
            keys.push(("split.tensors.count", V::I32(t)));
        }
        let tensor = format!("blk.{no}.w");
        std::fs::write(dir.join(name), gguf(&keys, &[(&tensor, &[32], 0, 0)], 32, 128)).unwrap();
    }

    #[test]
    fn a_split_model_is_checked_shard_by_shard_and_as_a_set() {
        let dir = temp_dir("split");
        let names = ["m-00001-of-00003.gguf", "m-00002-of-00003.gguf", "m-00003-of-00003.gguf"];
        for (i, n) in names.iter().enumerate() {
            shard(&dir, n, i as u16, 3, (i == 0).then_some(3));
        }
        let (tensors, data) = packed(&[("v.patch_embd.weight", &[32], 1)], 32);
        std::fs::write(dir.join("mmproj.gguf"), gguf(&[], &tensors, 32, data)).unwrap();
        std::fs::write(dir.join("LICENSE"), "not a GGUF file").unwrap();
        let files = |shards: &[&str]| {
            let mut v = vec![file("LICENSE", "extra"), file("mmproj.gguf", "vision")];
            v.extend(shards.iter().map(|s| file(s, "shard")));
            v.push(file(names[0], "model"));
            v
        };
        check_model(&model(files(&names[1..])), &dir).unwrap();

        // A shard missing from the list.
        let e = check_model(&model(files(&names[1..2])), &dir).unwrap_err();
        assert!(e.contains("split.count is 3, and the model lists 2 files"), "{e}");

        // Two shards that both say they are the second.
        shard(&dir, names[2], 1, 3, None);
        let e = check_model(&model(files(&names[1..])), &dir).unwrap_err();
        assert!(e.contains("m-00003-of-00003.gguf: its split.no is 1"), "{e}");
        shard(&dir, names[2], 2, 3, None);

        // A shard of another split.
        shard(&dir, names[1], 1, 4, None);
        let e = check_model(&model(files(&names[1..])), &dir).unwrap_err();
        assert!(e.contains("m-00002-of-00003.gguf: its header has split.count 4"), "{e}");
        shard(&dir, names[1], 1, 3, None);

        // The first shard's count of tensors disagrees with the shards.
        shard(&dir, names[0], 0, 3, Some(4));
        let e = check_model(&model(files(&names[1..])), &dir).unwrap_err();
        assert!(e.contains("split.tensors.count is 4, and the 3 shards hold 3 tensors"), "{e}");
        shard(&dir, names[0], 0, 3, Some(3));

        // A shard named for another place in the split.
        std::fs::rename(dir.join(names[2]), dir.join("m-3.gguf")).unwrap();
        let e = check_model(&model(files(&[names[1], "m-3.gguf"])), &dir).unwrap_err();
        assert!(e.contains("so llama.cpp looks for it as m-00003-of-00003.gguf"), "{e}");
        std::fs::rename(dir.join("m-3.gguf"), dir.join(names[2])).unwrap();

        // A bad vision file is refused too, by its name.
        std::fs::write(dir.join("mmproj.gguf"), gguf(&[], &[("v", &[8], 0, 0)], 32, 64)).unwrap();
        let e = check_model(&model(files(&names[1..])), &dir).unwrap_err();
        assert!(e.starts_with("mmproj.gguf: tensor v has ggml type 0"), "{e}");

        // So is a text-to-speech model's speech file, which counts in no split.
        let mut speech = files(&names[1..]);
        speech[1].role = "speech".into();
        let e = check_model(&model(speech.clone()), &dir).unwrap_err();
        assert!(e.starts_with("mmproj.gguf: tensor v has ggml type 0"), "{e}");
        let (tensors, data) = packed(&[("a.dec.weight", &[32], 1)], 32);
        std::fs::write(dir.join("mmproj.gguf"), gguf(&[], &tensors, 32, data)).unwrap();
        check_model(&model(speech), &dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_keys_that_disagree_with_the_files_are_refused() {
        let dir = temp_dir("split-keys");
        // Shards listed beside a file that has no split keys.
        let (tensors, data) = packed(LAYERS, 32);
        std::fs::write(dir.join("one.gguf"), gguf(&good_keys(), &tensors, 32, data)).unwrap();
        shard(&dir, "one-00002-of-00002.gguf", 1, 2, None);
        let m = model(vec![file("one.gguf", "model"), file("one-00002-of-00002.gguf", "shard")]);
        let e = check_model(&m, &dir).unwrap_err();
        assert!(e.contains("no split.count, so llama.cpp loads it alone"), "{e}");
        check_model(&model(vec![file("one.gguf", "model")]), &dir).unwrap();

        // The model file is the second shard.
        shard(&dir, "two-00001-of-00002.gguf", 1, 2, None);
        shard(&dir, "two-00002-of-00002.gguf", 0, 2, None);
        let m = model(vec![file("two-00001-of-00002.gguf", "model"), file("two-00002-of-00002.gguf", "shard")]);
        assert!(check_model(&m, &dir).unwrap_err().contains("to be split.no 0"));

        // The model file's name lacks llama.cpp's shard suffix.
        shard(&dir, "three.gguf", 0, 2, None);
        shard(&dir, "three-00002-of-00002.gguf", 1, 2, None);
        let m = model(vec![file("three.gguf", "model"), file("three-00002-of-00002.gguf", "shard")]);
        assert!(check_model(&m, &dir).unwrap_err().contains("must end in -00001-of-00002.gguf"));

        // A whisper.cpp model passes unread, and a missing file is named.
        let mut w = model(vec![file("absent.bin", "model")]);
        w.engine = Engine::WhisperCpp;
        check_model(&w, &dir).unwrap();
        let e = check_model(&model(vec![file("absent.gguf", "model")]), &dir).unwrap_err();
        assert!(e.starts_with("absent.gguf: cannot open it"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A header that lists `tensors`, each as name and dimensions.
    fn listing(tensors: &[(String, Vec<u64>)], sliding_window: Option<u64>) -> Header {
        let tensors = tensors
            .iter()
            .map(|(n, d)| TensorInfo { name: n.clone(), dims: d.clone(), ggml_type: 8, offset: 0 })
            .collect();
        Header {
            version: 3,
            alignment: 32,
            header_end: 0,
            tensors,
            split_no: None,
            split_count: None,
            split_tensors: None,
            sliding_window,
        }
    }

    /// The attention tensors of `layers` layers, each with keys and values
    /// `kv` wide, a model `embd` wide.
    fn attention(layers: u64, embd: u64, kv: u64) -> Vec<(String, Vec<u64>)> {
        let mut out = Vec::new();
        for i in 0..layers {
            out.push((format!("blk.{i}.attn_q.weight"), vec![embd, embd * 2]));
            out.push((format!("blk.{i}.attn_k.weight"), vec![embd, kv]));
            out.push((format!("blk.{i}.attn_v.weight"), vec![embd, kv]));
            out.push((format!("blk.{i}.ffn_up.weight"), vec![embd, embd * 3]));
        }
        out
    }

    #[test]
    fn qwen3_0_6b_keeps_112_kib_a_token_as_llama_server_logged_it() {
        // Qwen3-0.6B's GGUF: 28 layers 1024 wide, keys and values of 8
        // heads of 128, a vocabulary of 151,936 tokens.
        let mut t = attention(28, 1024, 1024);
        t.push(("token_embd.weight".into(), vec![1024, 151_936]));
        let shape = shape_of(&[listing(&t, None)]).unwrap();
        assert_eq!(shape, ModelShape { full: (28 * 1024, 28 * 1024), windowed: (0, 0), window: None, vocab: 151_936 });
        // In 16-bit values, 16,384 tokens take 1,792 MiB: llama-server's
        // "KV buffer size = 1792.00 MiB" with -c 16384 on an M1.
        assert_eq!((shape.full.0 + shape.full.1) * 2 * 16_384, 1792 << 20);
    }

    #[test]
    fn a_sliding_window_keeps_every_second_layer_short_and_a_split_model_adds_up() {
        let mut first = attention(4, 2880, 512);
        first.push(("token_embd.weight".into(), vec![2880, 201_088]));
        let window = listing(&first, Some(128));
        let shape = shape_of(&[window]).unwrap();
        assert_eq!((shape.full, shape.windowed, shape.window), ((1024, 1024), (1024, 1024), Some(128)));
        // Layers in a second file of a split model count; the vocabulary
        // comes from the output when the first file has no embedding.
        let mut a = attention(2, 1024, 256);
        a.retain(|(n, _)| !n.starts_with("blk.1."));
        let mut b: Vec<(String, Vec<u64>)> =
            attention(2, 1024, 256).into_iter().filter(|(n, _)| n.starts_with("blk.1.")).collect();
        b.push(("output.weight".into(), vec![1024, 32_000]));
        let split = shape_of(&[listing(&a, None), listing(&b, None)]).unwrap();
        assert_eq!((split.full, split.vocab), ((512, 512), 32_000));
    }

    #[test]
    fn a_model_without_separate_keys_and_values_has_no_shape() {
        // Phi-3 keeps queries, keys and values in one tensor.
        let fused = vec![("blk.0.attn_qkv.weight".to_string(), vec![3072, 9216])];
        assert_eq!(shape_of(&[listing(&fused, None)]), None);
        // A layer without attention, as in a hybrid model, holds no keys.
        let mut hybrid = attention(1, 512, 128);
        hybrid.push(("blk.1.ssm_in.weight".into(), vec![512, 2048]));
        hybrid.extend(attention(3, 512, 128).into_iter().filter(|(n, _)| n.starts_with("blk.2.")));
        assert_eq!(shape_of(&[listing(&hybrid, None)]).unwrap().full, (256, 256));
    }

    #[test]
    fn the_header_gives_the_sliding_window_and_model_shape_reads_the_files() {
        let dir = temp_dir("shape");
        let (tensors, data) =
            packed(&[("blk.0.attn_k.weight", &[64, 32], 0), ("blk.0.attn_v.weight", &[64, 32], 0)], 32);
        let bytes = gguf(&[("gpt-oss.attention.sliding_window", V::U32(128))], &tensors, 32, data);
        std::fs::write(dir.join("w.gguf"), &bytes).unwrap();
        let h = read_header(&bytes[..]).unwrap();
        assert_eq!(h.sliding_window, Some(128));
        let m = model(vec![file("w.gguf", "model")]);
        let shape = model_shape(&m, &dir).unwrap();
        assert_eq!((shape.windowed, shape.window), ((32, 32), Some(128)));
        // A file not there yet, and another engine's model, give none.
        assert_eq!(model_shape(&model(vec![file("later.gguf", "model")]), &dir), None);
        let mut w = model(vec![file("w.gguf", "model")]);
        w.engine = Engine::WhisperCpp;
        assert_eq!(model_shape(&w, &dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each file's tensor list stays within its own limit, and the check
    /// and the shape keep every file's list until the last: together they
    /// may hold no more than one file's most.
    #[test]
    fn a_model_whose_shards_list_too_many_tensors_together_is_refused() {
        let dir = temp_dir("many-tensors");
        let per = (MAX_MODEL_TENSORS / 2 + 1) as usize;
        let mut names = vec!["blk.0.attn_k.weight".to_string(), "blk.0.attn_v.weight".to_string()];
        names.extend((2..per).map(|i| format!("x.{i}")));
        let list: Vec<(&str, &[u64], u32)> = names.iter().map(|n| (n.as_str(), &[8u64, 8][..], 0)).collect();
        let (tensors, data) = packed(&list, 32);
        let files = ["m-00001-of-00002.gguf", "m-00002-of-00002.gguf"];
        for (no, name) in files.iter().enumerate() {
            let keys = [("split.no", V::U16(no as u16)), ("split.count", V::U16(2))];
            std::fs::write(dir.join(name), gguf(&keys, &tensors, 32, data)).unwrap();
            check_file(&dir.join(name)).unwrap();
        }
        let one = model(vec![file(files[0], "model")]);
        assert!(model_shape(&one, &dir).is_some(), "one file alone has a shape");
        let both = model(vec![file(files[0], "model"), file(files[1], "shard")]);
        let e = check_model(&both, &dir).unwrap_err();
        assert!(e.contains("tensors together"), "{e}");
        assert_eq!(model_shape(&both, &dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_type_table_is_for_the_pinned_llama_cpp() {
        let pins =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pins/engines.tsv")).unwrap();
        let row = pins.lines().find(|l| l.starts_with("llama.cpp\t")).expect("pins/engines.tsv has a llama.cpp row");
        let cols: Vec<&str> = row.split('\t').collect();
        assert_eq!(
            (cols[3], cols[4]),
            (LLAMA_CPP_TAG, LLAMA_CPP_COMMIT),
            "the pin moved: read GGML_TYPES again from the new commit's ggml/src/ggml.c and ggml-common.h"
        );
    }
}
