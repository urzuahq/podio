use std::io;

use serde::Serialize;
use serde_json::ser::Formatter;
use serde_json::Value;

/// JSON text in the running engine's layout (`", "` and `": "` separators, not ASCII-escaped),
/// so rows both engines write compare equal byte for byte.
pub fn dumps(v: &Value) -> String {
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, Spaced);
    v.serialize(&mut ser).expect("a Value always serializes");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

struct Spaced;

impl Formatter for Spaced {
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
}
