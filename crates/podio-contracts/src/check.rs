use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};

use crate::Error;

pub(crate) fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

pub(crate) fn typed<'de, D, T>(d: D) -> Result<T, Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    serde_path_to_error::deserialize(d).map_err(|e| {
        let path = e.path().to_string();
        let field = if path == "." { "(root)".into() } else { path };
        Error::field(field, e.into_inner().to_string())
    })
}

pub(crate) fn length(field: &str, s: &str, min: usize, max: usize) -> Result<(), Error> {
    let n = s.chars().count();
    if n < min {
        return Err(Error::field(
            field,
            format!("must be at least {min} characters"),
        ));
    }
    if n > max {
        return Err(Error::field(
            field,
            format!("must be at most {max} characters"),
        ));
    }
    Ok(())
}

pub(crate) fn lower_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn sha(field: &str, s: &str) -> Result<(), Error> {
    if lower_hex(s, 40) || lower_hex(s, 64) {
        Ok(())
    } else {
        Err(Error::field(
            field,
            "must be 40 or 64 lowercase hex characters",
        ))
    }
}

pub(crate) fn receipt_id(field: &str, s: &str) -> Result<(), Error> {
    match s.strip_prefix("sha256:") {
        Some(hex) if lower_hex(hex, 64) => Ok(()),
        _ => Err(Error::field(
            field,
            "must be sha256: and 64 lowercase hex characters",
        )),
    }
}

fn name_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')
}

pub(crate) fn owner_name(s: &str) -> bool {
    match s.split_once('/') {
        Some((owner, name)) => {
            !owner.is_empty()
                && !name.is_empty()
                && owner.bytes().all(name_char)
                && name.bytes().all(name_char)
        }
        None => false,
    }
}

pub(crate) fn relative_inside(cwd: &str) -> bool {
    !cwd.starts_with('/')
        && !cwd.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
        && cwd.split('/').all(|segment| segment != "..")
}

pub(crate) fn base64url(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub(crate) fn ed25519_key(field: &str, s: &str) -> Result<(), Error> {
    match s.strip_prefix("ed25519:") {
        Some(k) if base64url(k, 43) => Ok(()),
        _ => Err(Error::field(
            field,
            "must be ed25519: and a 43-character base64url key",
        )),
    }
}

pub(crate) fn date_time(field: &str, s: &str) -> Result<(), Error> {
    if rfc3339(s) {
        Ok(())
    } else {
        Err(Error::field(field, "must be an RFC 3339 date-time"))
    }
}

fn rfc3339(s: &str) -> bool {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let d = b.get(r)?;
        d.iter()
            .all(u8::is_ascii_digit)
            .then(|| d.iter().fold(0, |n, c| n * 10 + u32::from(c - b'0')))
    };
    let at = |i: usize, c: &[u8]| b.get(i).is_some_and(|x| c.contains(x));
    let (Some(year), Some(month), Some(day), Some(hour), Some(min), Some(sec)) = (
        num(0..4),
        num(5..7),
        num(8..10),
        num(11..13),
        num(14..16),
        num(17..19),
    ) else {
        return false;
    };
    if !(at(4, b"-") && at(7, b"-") && at(10, b"Tt") && at(13, b":") && at(16, b":")) {
        return false;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    if day == 0 || day > days || hour > 23 || min > 59 || sec > 60 {
        return false;
    }
    let mut i = 19;
    if at(i, b".") {
        let start = i + 1;
        i = start;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    if at(i, b"Zz") {
        return i + 1 == b.len();
    }
    if !at(i, b"+-") || !at(i + 3, b":") || i + 6 != b.len() {
        return false;
    }
    matches!((num(i + 1..i + 3), num(i + 4..i + 6)), (Some(h), Some(m)) if h <= 23 && m <= 59)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_cases() {
        for ok in [
            "2026-12-07T10:42:00Z",
            "2026-12-07t10:42:00z",
            "2024-02-29T23:59:60.123+05:30",
            "2026-01-01T00:00:00-00:00",
        ] {
            assert!(rfc3339(ok), "{ok}");
        }
        for bad in [
            "2026-12-07",
            "2026-12-07 10:42:00Z",
            "2025-02-29T10:42:00Z",
            "2026-13-01T10:42:00Z",
            "2026-12-07T24:00:00Z",
            "2026-12-07T10:42:00",
            "2026-12-07T10:42:00.Z",
            "2026-12-07T10:42:00+0530",
            "2026-12-07T10:42:00Z\n",
        ] {
            assert!(!rfc3339(bad), "{bad}");
        }
    }

    #[test]
    fn cwd_rules() {
        for ok in ["", "api", "packages/api", "a/..b", "...", "a/b..", "./x"] {
            assert!(relative_inside(ok), "{ok}");
        }
        for bad in ["/abs", "..", "../x", "a/../b", "a/..", "a\nb"] {
            assert!(!relative_inside(bad), "{bad}");
        }
    }

    #[test]
    fn repo_names() {
        assert!(owner_name("example/app.rs"));
        assert!(!owner_name("example"));
        assert!(!owner_name("a/b/c"));
        assert!(!owner_name("/app"));
    }
}
