use std::time::{SystemTime, UNIX_EPOCH};

/// The current time, RFC 3339 in UTC to the second with a `+00:00` offset.
pub fn now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}+00:00",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

// Howard Hinnant's days-to-civil algorithm, proleptic Gregorian.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

fn digits(s: &[u8]) -> Option<u32> {
    if s.is_empty() || !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    s.iter().try_fold(0u32, |n, b| {
        n.checked_mul(10)?.checked_add(u32::from(b - b'0'))
    })
}

pub(crate) fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let (Some(y), Some(m), Some(d)) = (digits(&b[0..4]), digits(&b[5..7]), digits(&b[8..10]))
    else {
        return false;
    };
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&d)
}

pub(crate) fn is_date_time(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 20 || !s.is_ascii() || !is_date(&s[..10]) || !matches!(b[10], b'T' | b't') {
        return false;
    }
    let clock = &b[11..19];
    let ok_clock = clock[2] == b':'
        && clock[5] == b':'
        && digits(&clock[0..2]).is_some_and(|h| h < 24)
        && digits(&clock[3..5]).is_some_and(|m| m < 60)
        && digits(&clock[6..8]).is_some_and(|s| s <= 60);
    if !ok_clock {
        return false;
    }
    let mut rest = &b[19..];
    if rest.first() == Some(&b'.') {
        let n = rest[1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if n == 0 {
            return false;
        }
        rest = &rest[1 + n..];
    }
    match rest {
        [b'Z' | b'z'] => true,
        [b'+' | b'-', h1, h2, b':', m1, m2] => {
            digits(&[*h1, *h2]).is_some_and(|h| h < 24)
                && digits(&[*m1, *m2]).is_some_and(|m| m < 60)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert!(is_date_time("2026-12-09T10:00:00+00:00"));
        assert!(is_date_time("2026-12-09T10:00:00.123-05:30"));
        assert!(is_date_time("2026-12-09T10:00:00Z"));
        assert!(!is_date_time("2026-12-09T10:00:00"));
        assert!(!is_date_time("2026-02-30T10:00:00Z"));
        assert!(!is_date_time("2026-12-09 10:00"));
        assert!(is_date("2024-02-29"));
        assert!(!is_date("2026-13-01"));
        assert!(is_date_time(&now()));
    }

    #[test]
    fn non_ascii_values_are_refused_not_panicked_on() {
        for s in [
            "2026-12-0é0T10:00:00Z",
            "2026-12-09T1é:00:00Z",
            "é026-12-09T10:00:00Z",
            "2026-12-09T10:00:00é",
            "2026-12-09T10:00:00+0é:00",
            "2026-12-09T10:00:00.é1Z",
            "日本語日本語日本語日本語日本語日本語日本語",
        ] {
            assert!(!is_date_time(s), "{s}");
            assert!(!is_date(s), "{s}");
        }
    }
}
