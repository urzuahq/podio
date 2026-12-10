//! What two engines' outputs are compared as: JSON parsed (so key order never counts), every
//! RFC 3339 timestamp masked, and the values of fields that measure elapsed time masked. Arrays
//! keep their order: the spec defines none of the shadowed outputs' lists as unordered.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

static TS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:?\d\d)?")
        .expect("a valid pattern")
});

/// Fields whose value is the time something took or has waited, so it moves between two runs
/// seconds apart.
const ELAPSED: &[&str] = &[
    "waiting_hours",
    "age",
    "age_hours",
    "age_secs",
    "elapsed",
    "duration",
    "took",
];

fn elapsed(key: &str) -> bool {
    ELAPSED.contains(&key) || key.ends_with("_ms") || key.ends_with("_secs")
}

pub(crate) const MASK_TS: &str = "<ts>";
pub(crate) const MASK_ELAPSED: &str = "<elapsed>";

pub(crate) fn text(s: &str) -> String {
    TS.replace_all(s, MASK_TS).into_owned()
}

pub(crate) fn value(v: Value) -> Value {
    match v {
        Value::String(s) => Value::String(text(&s)),
        Value::Array(a) => Value::Array(a.into_iter().map(value).collect()),
        Value::Object(o) => {
            let mut out = Map::new();
            for (k, v) in o {
                let v = if elapsed(&k) && (v.is_number() || v.is_string()) {
                    Value::String(MASK_ELAPSED.into())
                } else {
                    value(v)
                };
                out.insert(text(&k), v);
            }
            Value::Object(out)
        }
        other => other,
    }
}

/// A command's output as compared: its JSON when it is JSON, else its text, masked either way.
pub(crate) fn output(raw: &str) -> Value {
    match serde_json::from_str::<Value>(raw) {
        Ok(v) => value(v),
        Err(_) => Value::String(text(raw)),
    }
}

/// The JSON path of the first place `a` and `b` differ, `$` for the whole value.
pub(crate) fn first_diff(a: &Value, b: &Value) -> Option<String> {
    fn walk(a: &Value, b: &Value, path: &mut String) -> bool {
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => {
                let mut keys: Vec<&String> = x.keys().chain(y.keys()).collect();
                keys.sort();
                keys.dedup();
                for k in keys {
                    let len = path.len();
                    path.push('.');
                    path.push_str(k);
                    match (x.get(k), y.get(k)) {
                        (Some(p), Some(q)) => {
                            if walk(p, q, path) {
                                return true;
                            }
                        }
                        _ => return true,
                    }
                    path.truncate(len);
                }
                false
            }
            (Value::Array(x), Value::Array(y)) => {
                for (i, (p, q)) in x.iter().zip(y).enumerate() {
                    let len = path.len();
                    path.push_str(&format!("[{i}]"));
                    if walk(p, q, path) {
                        return true;
                    }
                    path.truncate(len);
                }
                if x.len() != y.len() {
                    path.push_str(&format!("[{}]", x.len().min(y.len())));
                    return true;
                }
                false
            }
            _ => a != b,
        }
    }
    let mut path = "$".to_string();
    walk(a, b, &mut path).then_some(path)
}

/// The value at a path `first_diff` returned, or null when one side lacks it.
pub(crate) fn at<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    let rest = path.strip_prefix('$')?;
    let mut chars = rest;
    while !chars.is_empty() {
        if let Some(r) = chars.strip_prefix('.') {
            let end = r.find(['.', '[']).unwrap_or(r.len());
            cur = cur.get(&r[..end])?;
            chars = &r[end..];
        } else if let Some(r) = chars.strip_prefix('[') {
            let end = r.find(']')?;
            cur = cur.get(r[..end].parse::<usize>().ok()?)?;
            chars = &r[end + 1..];
        } else {
            return None;
        }
    }
    Some(cur)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn timestamps_are_masked_in_values_and_keys() {
        let v = output(
            r#"{"at": "2026-12-10T16:57:20+00:00", "2026-12-10 01:02:03Z": 1,
                "reason": "no progress since 2026-12-01T08:46:13.5Z", "day": "2026-12-01"}"#,
        );
        assert_eq!(
            v,
            json!({"at": "<ts>", "<ts>": 1, "reason": "no progress since <ts>", "day": "2026-12-01"})
        );
    }

    #[test]
    fn elapsed_fields_are_masked_but_ids_and_counts_are_not() {
        let v = output(
            r#"[{"id": 160, "waiting_hours": 281.2, "took_ms": 5, "count": 3, "age": "4h"}]"#,
        );
        assert_eq!(
            v,
            json!([{"id": 160, "waiting_hours": "<elapsed>", "took_ms": "<elapsed>", "count": 3, "age": "<elapsed>"}])
        );
    }

    #[test]
    fn key_order_never_counts_and_array_order_does() {
        assert_eq!(output(r#"{"a": 1, "b": 2}"#), output(r#"{"b": 2, "a": 1}"#));
        assert_ne!(output("[1, 2]"), output("[2, 1]"));
    }

    #[test]
    fn text_output_is_masked_text() {
        assert_eq!(
            output("**3 things** as of 2026-12-10T16:00:00Z\n"),
            json!("**3 things** as of <ts>\n")
        );
    }

    #[test]
    fn two_runs_seconds_apart_compare_equal() {
        let a = output(
            r#"{"at": "2026-12-10T16:57:20+00:00", "rows": [{"id": 1, "waiting_hours": 1.0}]}"#,
        );
        let b = output(
            r#"{"rows": [{"waiting_hours": 1.1, "id": 1}], "at": "2026-12-10T16:57:31+00:00"}"#,
        );
        assert_eq!(first_diff(&a, &b), None);
    }

    #[test]
    fn first_diff_names_the_path() {
        let a = json!({"rows": [{"id": 1, "t": "x"}, {"id": 2}]});
        let b = json!({"rows": [{"id": 1, "t": "y"}]});
        assert_eq!(first_diff(&a, &b).as_deref(), Some("$.rows[0].t"));
        assert_eq!(at(&a, "$.rows[0].t"), Some(&json!("x")));
        let c = json!({"rows": [{"id": 1, "t": "x"}]});
        assert_eq!(first_diff(&a, &c).as_deref(), Some("$.rows[1]"));
        assert_eq!(at(&c, "$.rows[1]"), None);
        assert_eq!(first_diff(&json!("a"), &json!(1)).as_deref(), Some("$"));
    }
}
