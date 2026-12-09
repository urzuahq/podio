//! RFC 8785 (JCS) for JSON whose numbers are all integers. A float is an error, not canonicalized.

use std::fmt::Write;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::Error;

pub fn canonicalize(value: &Value) -> Result<Vec<u8>, Error> {
    let mut out = String::new();
    write(value, "", &mut out)?;
    Ok(out.into_bytes())
}

/// `sha256:` and the hex SHA-256 of the canonical form.
pub fn content_id(value: &Value) -> Result<String, Error> {
    let digest = Sha256::digest(canonicalize(value)?);
    let mut id = String::from("sha256:");
    for b in digest {
        write!(id, "{b:02x}").unwrap();
    }
    Ok(id)
}

pub fn integers_only(value: &Value) -> Result<(), Error> {
    canonicalize(value).map(|_| ())
}

fn child(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn write(value: &Value, path: &str, out: &mut String) -> Result<(), Error> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                write!(out, "{i}").unwrap();
            } else if let Some(u) = n.as_u64() {
                write!(out, "{u}").unwrap();
            } else {
                let field = if path.is_empty() { "(root)" } else { path };
                return Err(Error::field(field, "must be an integer"));
            }
        }
        Value::String(s) => string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(item, &child(path, &i.to_string()), out)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            out.push('{');
            for (i, (k, v)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                string(k, out);
                out.push(':');
                write(v, &child(path, k), out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

fn string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => write!(out, "\\u{:04x}", c as u32).unwrap(),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn jcs(v: Value) -> String {
        String::from_utf8(canonicalize(&v).unwrap()).unwrap()
    }

    #[test]
    fn sorts_keys_recursively_without_whitespace() {
        let v = json!({"b": [1, {"z": null, "a": true}], "a": -3, "": "x"});
        assert_eq!(jcs(v), r#"{"":"x","a":-3,"b":[1,{"a":true,"z":null}]}"#);
    }

    #[test]
    fn sorts_by_utf16_code_units() {
        let v = json!({"\u{e000}": 1, "\u{1f600}": 2, "a": 3, "\u{80}": 4});
        assert_eq!(
            jcs(v),
            "{\"a\":3,\"\u{80}\":4,\"\u{1f600}\":2,\"\u{e000}\":1}"
        );
    }

    #[test]
    fn escapes_only_what_rfc8785_requires() {
        let v = json!("q\" b\\ \u{8}\u{c}\n\r\t \u{0}\u{1f} \u{7f} / é \u{2028} 😀");
        assert_eq!(
            jcs(v),
            "\"q\\\" b\\\\ \\b\\f\\n\\r\\t \\u0000\\u001f \u{7f} / é \u{2028} 😀\""
        );
    }

    #[test]
    fn integers_print_plainly() {
        assert_eq!(
            jcs(json!([0, -0, 255, -255, u64::MAX, i64::MIN])),
            "[0,0,255,-255,18446744073709551615,-9223372036854775808]"
        );
    }

    #[test]
    fn rejects_floats_naming_the_field() {
        let v: Value = serde_json::from_str(r#"{"a":{"b":[1, 2.0]}}"#).unwrap();
        let err = canonicalize(&v).unwrap_err().to_string();
        assert_eq!(err, "a.b.1: must be an integer");
    }
}
