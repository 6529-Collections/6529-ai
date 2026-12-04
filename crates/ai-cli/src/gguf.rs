//! `6529-ai-cli gguf check`: the service's GGUF layout check, run on one
//! file before it goes into a catalog or the registry.
//!
//! The file may be a whole GGUF, or only its first bytes with `--size`
//! giving the whole file's length, such as a header fetched with an HTTP
//! range request. The check reads the header and compares the tensors'
//! sizes with that length, so it needs no tensor data.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use ai_models::gguf::{check_layout, read_header, Header, LLAMA_CPP_TAG};

/// Checks the GGUF header at the start of `path` against a file of `size`
/// bytes, or against `path`'s own length when `size` is `None`.
pub fn check(path: &Path, size: Option<u64>) -> Result<String, String> {
    let at = |e: String| format!("{}: {e}", path.display());
    let file = File::open(path).map_err(|e| at(format!("cannot open it: {e}")))?;
    let have = file.metadata().map_err(|e| at(format!("cannot read its size: {e}")))?.len();
    let len = match size {
        Some(s) if s < have => {
            return Err(at(format!("it has {have} bytes, more than the {s} that --size gives the whole file")))
        }
        Some(s) => s,
        None => have,
    };
    let header = read_header(BufReader::with_capacity(1 << 16, file)).map_err(at)?;
    check_layout(&header, len).map_err(at)?;
    Ok(format!("ok {}: {}\n", path.display(), summary(&header, len)))
}

/// What passed, in a few words.
fn summary(h: &Header, len: u64) -> String {
    let split = match (h.split_no, h.split_count) {
        (Some(no), Some(count)) => format!(", shard {} of {count}", no + 1),
        _ => String::new(),
    };
    format!(
        "GGUF version {}, {} tensors that fill {len} bytes by llama.cpp {LLAMA_CPP_TAG}'s type sizes{split}",
        h.version,
        h.tensors.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GGUF of version 3 with one key, `split.count` = 2 and `split.no`
    /// = 1 when `split`, and one tensor of `values` values of type `ty`,
    /// followed by `data` bytes.
    fn gguf(ty: u32, values: u64, data: u64, split: bool) -> Vec<u8> {
        let mut out = b"GGUF".to_vec();
        out.extend(3u32.to_le_bytes());
        out.extend(1u64.to_le_bytes());
        let keys: &[(&str, u16)] = if split { &[("split.no", 1), ("split.count", 2)] } else { &[] };
        out.extend((keys.len() as u64 + 1).to_le_bytes());
        let put = |out: &mut Vec<u8>, s: &str| {
            out.extend((s.len() as u64).to_le_bytes());
            out.extend(s.as_bytes());
        };
        put(&mut out, "general.architecture");
        out.extend(8u32.to_le_bytes());
        put(&mut out, "llama");
        for (k, v) in keys {
            put(&mut out, k);
            out.extend(2u32.to_le_bytes());
            out.extend(v.to_le_bytes());
        }
        put(&mut out, "w");
        out.extend(1u32.to_le_bytes());
        out.extend(values.to_le_bytes());
        out.extend(ty.to_le_bytes());
        out.extend(0u64.to_le_bytes());
        out.resize(out.len().div_ceil(32) * 32, 0);
        out.resize(out.len() + data as usize, 0x5a);
        out
    }

    fn write(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ai-cli-gguf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_whole_file_and_its_header_alone_pass_with_its_size() {
        // 64 f16 values take 128 bytes.
        let file = gguf(1, 64, 128, true);
        let whole = write("whole.gguf", &file);
        let text = check(&whole, None).unwrap();
        assert!(text.contains("1 tensors that fill"), "{text}");
        assert!(text.ends_with("shard 2 of 2\n"), "{text}");

        let header_len = file.len() - 128;
        let head = write("head.gguf", &file[..header_len]);
        let size = file.len() as u64;
        assert!(check(&head, Some(size)).unwrap().contains(&format!("fill {size} bytes")));
        // Without --size, the header alone is a file cut short.
        assert!(check(&head, None).unwrap_err().contains("cut short"));
        // A size with a block more than the tensor takes: a type of another
        // size, or bytes the header doesn't describe.
        let e = check(&head, Some(size + 32)).unwrap_err();
        assert!(e.contains("32 bytes follow it") && e.contains("head.gguf: "), "{e}");
        assert!(check(&head, Some(size - 1)).unwrap_err().contains("cut short"));
        // --size smaller than the bytes at hand is a mistake in the size.
        assert!(check(&whole, Some(10)).unwrap_err().contains("more than the 10"));
    }

    #[test]
    fn a_type_llama_cpp_does_not_read_and_a_missing_file_are_refused() {
        let path = write("type.gguf", &gguf(44, 32, 64, false));
        let e = check(&path, None).unwrap_err();
        assert!(e.contains("ggml type 44, which llama.cpp b12110 doesn't read"), "{e}");
        let e = check(&path.with_file_name("absent.gguf"), None).unwrap_err();
        assert!(e.contains("absent.gguf: cannot open it"), "{e}");
        let text = write("text.gguf", b"not a GGUF file at all");
        assert!(check(&text, None).unwrap_err().contains("no GGUF file"));
    }
}
