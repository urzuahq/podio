use serde_json::Value;

/// JSON in the running engine's `json.dumps(..., ensure_ascii=False)` layout.
pub(super) fn compact(v: &Value) -> String {
    let mut s = String::new();
    write(v, &mut s, None, 0);
    s
}

/// `json.dumps(..., indent=1, ensure_ascii=False)`.
pub(crate) fn pretty(v: &Value) -> String {
    let mut s = String::new();
    write(v, &mut s, Some(1), 0);
    s
}

/// `json.dumps(..., indent=n, ensure_ascii=False)`.
pub(crate) fn indented(v: &Value, n: usize) -> String {
    let mut s = String::new();
    write(v, &mut s, Some(n), 0);
    s
}

pub(super) fn out(v: &Value) {
    println!("{}", crate::outside::json(&compact(v)));
}

fn write(v: &Value, s: &mut String, indent: Option<usize>, depth: usize) {
    let nl = |s: &mut String, d: usize| {
        if let Some(n) = indent {
            s.push('\n');
            s.push_str(&" ".repeat(n * d));
        }
    };
    let sep = if indent.is_some() { "," } else { ", " };
    match v {
        Value::Array(a) if !a.is_empty() => {
            s.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    s.push_str(sep);
                }
                nl(s, depth + 1);
                write(x, s, indent, depth + 1);
            }
            nl(s, depth);
            s.push(']');
        }
        Value::Object(o) if !o.is_empty() => {
            s.push('{');
            for (i, (k, x)) in o.iter().enumerate() {
                if i > 0 {
                    s.push_str(sep);
                }
                nl(s, depth + 1);
                s.push_str(&Value::String(k.clone()).to_string());
                s.push_str(": ");
                write(x, s, indent, depth + 1);
            }
            nl(s, depth);
            s.push('}');
        }
        other => s.push_str(&other.to_string()),
    }
}

/// Python truthiness of a JSON value.
pub(super) fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// Python `str()` of a JSON value, as an f-string shows it.
pub(super) fn display(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "None".into(),
        Some(Value::Bool(true)) => "True".into(),
        Some(Value::Bool(false)) => "False".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// Python `repr()` of a string.
pub(super) fn repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut o = String::from(quote);
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if c == quote => {
                o.push('\\');
                o.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                o.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => o.push(c),
        }
    }
    o.push(quote);
    o
}

/// `round(x, digits)` as Python does it: the exact value, rounded half to even.
pub(super) fn round(x: f64, digits: usize) -> f64 {
    format!("{x:.digits$}").parse().unwrap_or(x)
}

/// Python 3.12+ `sum()` over floats: Neumaier-compensated.
pub(super) fn float_sum(xs: impl IntoIterator<Item = f64>) -> f64 {
    let (mut total, mut c) = (0.0f64, 0.0f64);
    for x in xs {
        let t = total + x;
        if total.abs() >= x.abs() {
            c += (total - t) + x;
        } else {
            c += (x - t) + total;
        }
        total = t;
    }
    if c != 0.0 && c.is_finite() {
        total + c
    } else {
        total
    }
}

pub(super) fn num(f: f64) -> Value {
    serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number)
}
