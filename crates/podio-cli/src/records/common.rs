use podio_state::{Actor, Collection, Error, State};
use serde_json::{json, Map, Value};

pub(crate) type Res<T = ()> = Result<T, Error>;

/// A refusal in a command's own words, as an error to return.
pub(super) fn invalid(message: &str) -> Error {
    Error::Invalid {
        field: String::new(),
        message: message.into(),
    }
}

/// A command's refusal: printed as `podio: <message>`, exit 1.
pub(crate) fn die<T>(message: impl Into<String>) -> Res<T> {
    Err(Error::Invalid {
        field: String::new(),
        message: message.into(),
    })
}

/// JSON text in the running engine's layout: `", "` and `": "` separators, not ASCII-escaped.
pub(crate) fn dumps(v: &Value) -> String {
    let mut out = String::new();
    write(v, &mut out);
    out
}

fn write(v: &Value, out: &mut String) {
    match v {
        Value::Array(items) => {
            out.push('[');
            for (i, x) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write(x, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (i, (k, x)) in map.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push_str(": ");
                write(x, out);
            }
            out.push('}');
        }
        other => out.push_str(&other.to_string()),
    }
}

pub(crate) fn out(v: &Value) {
    println!("{}", crate::outside::json(&dumps(v)));
}

/// A Python `repr` of a string, as the running engine's messages show names.
pub(crate) fn repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut r = String::from(quote);
    for c in s.chars() {
        match c {
            '\\' => r.push_str("\\\\"),
            '\n' => r.push_str("\\n"),
            '\r' => r.push_str("\\r"),
            '\t' => r.push_str("\\t"),
            c if c == quote => {
                r.push('\\');
                r.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                r.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => r.push(c),
        }
    }
    r.push(quote);
    r
}

/// Python's `str()` of a JSON value, which `find` compares ids and names by.
pub(crate) fn py_str(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "None".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(true)) => "True".into(),
        Some(Value::Bool(false)) => "False".into(),
        Some(other) => other.to_string(),
    }
}

/// The replies a decision offers, one per option. An asker that packed several options into one
/// reply ("a: x | b: y") gets them split on " | ", so each is its own button.
pub(crate) fn split_replies<'a>(replies: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    replies
        .into_iter()
        .flat_map(|r| r.split(" | "))
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(String::from)
        .collect()
}

/// [`split_replies`] over a card's or decision's `replies` array.
pub(crate) fn offered_replies(d: &Value) -> Vec<String> {
    let all: Vec<String> = d
        .get("replies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|r| py_str(Some(r)))
        .collect();
    split_replies(all.iter().map(String::as_str))
}

/// `key=value` arguments, later ones replacing earlier ones, in order of first appearance.
pub(crate) fn now() -> String {
    podio_state::now()
}

pub(super) fn find(st: &State, coll: Collection, key: &str, value: &str, what: &str) -> Res<usize> {
    match st
        .list(coll)
        .iter()
        .position(|it| py_str(it.get(key)) == value)
    {
        Some(i) => Ok(i),
        None => die(format!("no {what} {}", repr(value))),
    }
}

/// `key=value` arguments; a repeated key keeps its first position and takes the last value.
pub(super) fn pairs(items: &[String]) -> Res<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    for it in items {
        let Some((k, v)) = it.split_once('=') else {
            return die(format!("expected key=value, got {}", repr(it)));
        };
        match out.iter_mut().find(|(ek, _)| ek == k) {
            Some(e) => e.1 = v.to_string(),
            None => out.push((k.to_string(), v.to_string())),
        }
    }
    Ok(out)
}

pub(super) fn links(items: &[String]) -> Res<Value> {
    Ok(Value::Array(
        pairs(items)?
            .into_iter()
            .map(|(k, v)| json!({"label": k, "url": v}))
            .collect(),
    ))
}

pub(crate) fn log_change(st: &mut State, text: &str) {
    st.list_mut(Collection::Changes)
        .push(json!({"when": now(), "text": text}));
}

pub(super) fn domain_of(actor: &Actor) -> Option<&str> {
    match actor {
        Actor::Domain(d) => Some(d),
        _ => None,
    }
}

pub(crate) fn obj(v: &mut Value) -> &mut Map<String, Value> {
    v.as_object_mut().expect("a record doc is an object")
}

/// A new decision or todo, stamped with the acting domain, which then owns it.
pub(super) fn claim(actor: &Actor, item: &mut Value, what: &str) -> Res {
    if let Some(dom) = domain_of(actor) {
        let o = obj(item);
        match o.get("domain") {
            None | Some(Value::Null) => {}
            Some(Value::String(d)) if d == dom => {}
            Some(other) => {
                return die(format!(
                    "{what}: domain/{dom} may only add its own items, not {}'s",
                    py_str(Some(other))
                ))
            }
        }
        o.insert("domain".into(), dom.into());
        o.insert("owner".into(), dom.into());
    }
    Ok(())
}

/// Only the owning domain, or central, may change an item a domain created.
pub(super) fn guard_owner(actor: &Actor, item: &Value, what: &str) -> Res {
    match domain_of(actor) {
        Some(dom) if text(item, "owner") != Some(dom) => die(format!(
            "{what} {} belongs to {}; ask central",
            py_str(item.get("id")),
            text(item, "owner")
                .filter(|o| !o.is_empty())
                .unwrap_or("central")
        )),
        _ => Ok(()),
    }
}

pub(crate) fn is_set(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

pub(crate) fn text<'a>(doc: &'a Value, key: &str) -> Option<&'a str> {
    doc.get(key).and_then(Value::as_str)
}

#[cfg(test)]
mod tests {
    #[test]
    fn options_packed_into_one_reply_become_one_each() {
        let one = ["a: home only | b: also on the Directory | c: also in the header picker"];
        assert_eq!(
            super::split_replies(one),
            [
                "a: home only",
                "b: also on the Directory",
                "c: also in the header picker"
            ]
        );
        assert_eq!(super::split_replies(["yes", "no"]), ["yes", "no"]);
        assert_eq!(super::split_replies(["a|b", " | "]), ["a|b"]);
        let d = serde_json::json!({"replies": ["ship | hold"]});
        assert_eq!(super::offered_replies(&d), ["ship", "hold"]);
    }

    use super::*;

    #[test]
    fn dumps_like_the_running_engine() {
        let v = serde_json::json!({"a": [1, 2.5, "é\n"], "b": {"c": null}, "d": [], "e": 60.0});
        assert_eq!(
            dumps(&v),
            r#"{"a": [1, 2.5, "é\n"], "b": {"c": null}, "d": [], "e": 60.0}"#
        );
    }

    #[test]
    fn reprs_like_python() {
        assert_eq!(repr("x"), "'x'");
        assert_eq!(repr("it's"), "\"it's\"");
        assert_eq!(repr("a\\b"), "'a\\\\b'");
    }
}
