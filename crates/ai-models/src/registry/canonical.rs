//! Canonical JSON, RFC 8785 (the JSON Canonicalization Scheme), for the
//! values the registry writes: objects, arrays, strings, integers, booleans
//! and null. Two writers of the same value get the same bytes, so the bytes
//! have one SHA-256 and one CID.
//!
//! The scheme writes a number the way ECMAScript prints it. The registry
//! holds integers only, so a number with a fraction or above 2^53, where a
//! reader in JavaScript would lose digits, is refused here instead.

use serde_json::Value;

/// The largest integer every JSON reader holds exactly: 2^53.
const MAX_EXACT: u64 = 1 << 53;

/// `value` as canonical JSON text.
pub fn canonical(value: &Value) -> Result<String, String> {
    let mut out = String::new();
    write(value, &mut out)?;
    Ok(out)
}

/// `value`, serialized by serde, as canonical JSON text.
pub fn to_canonical<T: serde::Serialize>(value: &T) -> Result<String, String> {
    canonical(&serde_json::to_value(value).map_err(|e| e.to_string())?)
}

fn write(value: &Value, out: &mut String) -> Result<(), String> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            let text = match (n.as_u64(), n.as_i64()) {
                (Some(u), _) if u <= MAX_EXACT => u.to_string(),
                (_, Some(i)) if i.unsigned_abs() <= MAX_EXACT => i.to_string(),
                _ => return Err(format!("{n} is not an integer of at most 2^53, which the registry's JSON holds")),
            };
            out.push_str(&text);
        }
        Value::String(s) => string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(item, out)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            // The scheme sorts keys by their UTF-16 code units, which for
            // characters outside the Basic Multilingual Plane differs from
            // sorting by code points.
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                string(key, out);
                out.push(':');
                write(&map[key], out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

/// A string with the escapes the scheme names: the quote, the backslash,
/// and control characters, which take a short escape where JSON has one
/// and `\u00xx` in lowercase hex otherwise. Everything else stays as it is.
fn string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keys_sort_and_whitespace_goes() {
        let v: Value = serde_json::from_str("{ \"b\": [1, 2, {\"z\": null, \"a\": true}], \"a\": \"x\" }").unwrap();
        assert_eq!(canonical(&v).unwrap(), r#"{"a":"x","b":[1,2,{"a":true,"z":null}]}"#);
    }

    /// RFC 8785, section 3.2.3: keys sort by UTF-16 code units. The emoji
    /// (U+1F600, a surrogate pair from 0xD83D) sorts before U+FB33, which
    /// a sort by code points would put after it.
    #[test]
    fn keys_sort_by_utf16_code_units() {
        let v = json!({"\u{fb33}": 1, "\u{1f600}": 2, "\r": 3, "1": 4, "\u{80}": 5, "\u{f6}": 6});
        assert_eq!(
            canonical(&v).unwrap(),
            "{\"\\r\":3,\"1\":4,\"\u{80}\":5,\"\u{f6}\":6,\"\u{1f600}\":2,\"\u{fb33}\":1}"
        );
    }

    /// RFC 8785's rule for strings: the escapes, and characters that stay
    /// as they are.
    #[test]
    fn strings_escape_as_the_scheme_says() {
        let v = json!("\u{20ac}$\u{f}\nA'B\"\\\\\"/");
        assert_eq!(canonical(&v).unwrap(), "\"\u{20ac}$\\u000f\\nA'B\\\"\\\\\\\\\\\"/\"");
        assert_eq!(canonical(&json!("\u{7f}\u{1f}")).unwrap(), "\"\u{7f}\\u001f\"");
    }

    #[test]
    fn integers_only_and_within_2_to_the_53() {
        assert_eq!(canonical(&json!([0, -7, 9_007_199_254_740_992u64])).unwrap(), "[0,-7,9007199254740992]");
        assert!(canonical(&json!(1.5)).is_err());
        assert!(canonical(&json!(9_007_199_254_740_993u64)).is_err());
    }
}
