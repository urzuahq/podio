use std::io;

use serde::Serialize;
use serde_json::ser::Formatter;
use serde_json::Value;

use crate::Error;

/// JSON text in the running engine's layout (`", "` and `": "` separators, not ASCII-escaped),
/// so rows both engines write compare equal byte for byte.
pub(crate) fn dumps(v: &Value) -> String {
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, Spaced);
    v.serialize(&mut ser).expect("a Value always serializes");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

/// Parse stored JSON text. The running engine can write bare `NaN`, `Infinity` and `-Infinity`,
/// which a `Value` cannot hold; they read as null, and this engine never writes them.
pub(crate) fn loads(text: &str) -> Result<Value, Error> {
    match serde_json::from_str(text) {
        Ok(v) => Ok(v),
        Err(e) => match without_non_finite(text) {
            Some(fixed) => Ok(serde_json::from_str(&fixed)?),
            None => Err(e.into()),
        },
    }
}

fn without_non_finite(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut i, mut last, mut found) = (0, 0, false);
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'N' | b'I' | b'-' => {
                let hit = ["NaN", "Infinity", "-Infinity"]
                    .into_iter()
                    .find(|t| text[i..].starts_with(t));
                match hit {
                    Some(t) => {
                        out.push_str(&text[last..i]);
                        out.push_str("null");
                        i += t.len();
                        last = i;
                        found = true;
                    }
                    None => i += 1,
                }
            }
            _ => i += 1,
        }
    }
    out.push_str(&text[last.min(text.len())..]);
    found.then_some(out)
}

/// A float as Python's `repr` lays it out: positional for exponents -4 to 15, else `1e+16`, `1e-05`.
fn python_float(f: f64) -> String {
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0" } else { "0.0" }.into();
    }
    let sci = format!("{:e}", f.abs());
    let (mant, exp) = sci.split_once('e').expect("LowerExp has an exponent");
    let exp: i32 = exp.parse().expect("LowerExp exponent is an integer");
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let sign = if f < 0.0 { "-" } else { "" };
    if (-4..16).contains(&exp) {
        if exp < 0 {
            format!("{sign}0.{}{digits}", "0".repeat((-exp - 1) as usize))
        } else {
            let int_len = exp as usize + 1;
            if digits.len() <= int_len {
                format!("{sign}{digits}{}.0", "0".repeat(int_len - digits.len()))
            } else {
                format!("{sign}{}.{}", &digits[..int_len], &digits[int_len..])
            }
        }
    } else {
        let frac = if digits.len() > 1 {
            format!(".{}", &digits[1..])
        } else {
            String::new()
        };
        let esign = if exp < 0 { '-' } else { '+' };
        format!("{sign}{}{frac}e{esign}{:02}", &digits[..1], exp.abs())
    }
}

struct Spaced;

impl Formatter for Spaced {
    fn write_f64<W: ?Sized + io::Write>(&mut self, w: &mut W, v: f64) -> io::Result<()> {
        w.write_all(python_float(v).as_bytes())
    }

    fn begin_array_value<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        if first {
            Ok(())
        } else {
            w.write_all(b", ")
        }
    }

    fn begin_object_key<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        if first {
            Ok(())
        } else {
            w.write_all(b", ")
        }
    }

    fn begin_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b": ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn spaced_like_the_running_engine() {
        let v = json!({"a": [1, 2.5, "é"], "b": {"c": null}, "d": []});
        assert_eq!(
            dumps(&v),
            r#"{"a": [1, 2.5, "é"], "b": {"c": null}, "d": []}"#
        );
    }

    #[test]
    fn floats_are_laid_out_like_python_repr() {
        let cases = [
            (1e16, "1e+16"),
            (1.5e16, "1.5e+16"),
            (1e15, "1000000000000000.0"),
            (123_456_789_012_345.6, "123456789012345.6"),
            (1e-5, "1e-05"),
            (1.5e-5, "1.5e-05"),
            (0.0001, "0.0001"),
            (0.00012, "0.00012"),
            (1e100, "1e+100"),
            (1e-100, "1e-100"),
            (2.5, "2.5"),
            (100.0, "100.0"),
            (-0.0, "-0.0"),
            (0.0, "0.0"),
            (-1e16, "-1e+16"),
            (-2.5e-7, "-2.5e-07"),
            (f64::MAX, "1.7976931348623157e+308"),
        ];
        for (f, want) in cases {
            assert_eq!(dumps(&json!(f)), want, "{f:?}");
        }
        assert_eq!(dumps(&json!({"a": [1e16, 7]})), r#"{"a": [1e+16, 7]}"#);
    }

    #[test]
    fn non_finite_numbers_read_as_null_and_are_never_written() {
        let v =
            loads(r#"{"a": NaN, "b": [Infinity, -Infinity, 1], "s": "NaN \" Infinity"}"#).unwrap();
        assert_eq!(
            v,
            json!({"a": null, "b": [null, null, 1], "s": "NaN \" Infinity"})
        );
        assert!(dumps(&v).starts_with(r#"{"a": null, "b": [null, null, 1]"#));
        assert!(loads("{nope").is_err());
    }
}
