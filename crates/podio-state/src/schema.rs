//! The subset of JSON Schema that `schema/state-docs.v1.schema.json` uses, applied to that file.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::Error;

const SCHEMA: &str = include_str!("../../../schema/state-docs.v1.schema.json");

fn defs() -> &'static Map<String, Value> {
    static DEFS: OnceLock<Map<String, Value>> = OnceLock::new();
    DEFS.get_or_init(|| {
        let root: Value = serde_json::from_str(SCHEMA).expect("state docs schema is valid JSON");
        root["$defs"]
            .as_object()
            .expect("state docs schema has $defs")
            .clone()
    })
}

/// Check `doc` against `$defs.<def>`.
pub fn validate(def: &str, doc: &Value) -> Result<(), Error> {
    let schema = defs()
        .get(def)
        .ok_or_else(|| Error::invalid(def, "no such $defs entry"))?;
    check(schema, doc, def)
}

/// Check one meta key's value against `$defs.meta.properties.<key>`; unknown keys pass.
pub fn validate_meta(key: &str, value: &Value) -> Result<(), Error> {
    match defs()["meta"]["properties"].get(key) {
        Some(schema) => check(schema, value, &format!("meta.{key}")),
        None => Ok(()),
    }
}

fn check(schema: &Value, v: &Value, at: &str) -> Result<(), Error> {
    let Some(s) = schema.as_object() else {
        return Ok(());
    };
    if let Some(r) = s.get("$ref").and_then(Value::as_str) {
        let name = r.trim_start_matches("#/$defs/");
        check(&defs()[name], v, at)?;
    }
    if let Some(any) = s.get("anyOf").and_then(Value::as_array) {
        if !any.iter().any(|alt| check(alt, v, at).is_ok()) {
            return Err(Error::invalid(at, "matches none of the allowed forms"));
        }
    }
    if let Some(c) = s.get("const") {
        if !same(c, v) {
            return Err(Error::invalid(at, format!("must be {c}")));
        }
    }
    if let Some(e) = s.get("enum").and_then(Value::as_array) {
        if !e.iter().any(|x| same(x, v)) {
            return Err(Error::invalid(
                at,
                format!("must be one of {}", Value::from(e.clone())),
            ));
        }
    }
    if let Some(t) = s.get("type") {
        let ok = match t {
            Value::String(t) => is_type(t, v),
            Value::Array(ts) => ts.iter().filter_map(Value::as_str).any(|t| is_type(t, v)),
            _ => true,
        };
        if !ok {
            return Err(Error::invalid(at, format!("must be of type {t}")));
        }
    }
    match v {
        Value::String(x) => string(s, x, at)?,
        Value::Number(n) => {
            if let (Some(min), Some(x)) = (s.get("minimum").and_then(Value::as_f64), n.as_f64()) {
                if x < min {
                    return Err(Error::invalid(at, format!("must be at least {min}")));
                }
            }
        }
        Value::Array(items) => {
            let n = items.len() as u64;
            if s.get("minItems")
                .and_then(Value::as_u64)
                .is_some_and(|m| n < m)
            {
                return Err(Error::invalid(at, "has too few items"));
            }
            if s.get("maxItems")
                .and_then(Value::as_u64)
                .is_some_and(|m| n > m)
            {
                return Err(Error::invalid(at, "has too many items"));
            }
            if let Some(item) = s.get("items") {
                for (i, x) in items.iter().enumerate() {
                    check(item, x, &format!("{at}[{i}]"))?;
                }
            }
        }
        Value::Object(o) => object(s, o, at)?,
        _ => {}
    }
    Ok(())
}

fn object(s: &Map<String, Value>, o: &Map<String, Value>, at: &str) -> Result<(), Error> {
    for r in s
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(r) = r.as_str() {
            if !o.contains_key(r) {
                return Err(Error::invalid(format!("{at}.{r}"), "is required"));
            }
        }
    }
    let props = s.get("properties").and_then(Value::as_object);
    for (k, x) in o {
        let field = format!("{at}.{k}");
        match props.and_then(|p| p.get(k)) {
            Some(p) => check(p, x, &field)?,
            None => match s.get("additionalProperties") {
                Some(Value::Bool(false)) => {
                    return Err(Error::invalid(field, "is not a known field"))
                }
                Some(extra @ Value::Object(_)) => check(extra, x, &field)?,
                _ => {}
            },
        }
    }
    Ok(())
}

fn string(s: &Map<String, Value>, x: &str, at: &str) -> Result<(), Error> {
    let n = x.chars().count() as u64;
    if s.get("minLength")
        .and_then(Value::as_u64)
        .is_some_and(|m| n < m)
    {
        return Err(Error::invalid(at, "is too short"));
    }
    if s.get("maxLength")
        .and_then(Value::as_u64)
        .is_some_and(|m| n > m)
    {
        return Err(Error::invalid(at, "is too long"));
    }
    if let Some(p) = s.get("pattern").and_then(Value::as_str) {
        let re = Regex::new(p).map_err(|e| Error::invalid(at, e.to_string()))?;
        if !re.is_match(x) {
            return Err(Error::invalid(at, format!("must match {p}")));
        }
    }
    match s.get("format").and_then(Value::as_str) {
        Some("date-time") if !crate::time::is_date_time(x) => Err(Error::invalid(
            at,
            "must be an RFC 3339 time with an offset",
        )),
        Some("date") if !crate::time::is_date(x) => Err(Error::invalid(at, "must be a date")),
        _ => Ok(()),
    }
}

fn is_type(t: &str, v: &Value) -> bool {
    match t {
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        "object" => v.is_object(),
        "array" => v.is_array(),
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64() || v.as_f64().is_some_and(|f| f.fract() == 0.0),
        _ => false,
    }
}

fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}
