use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since the epoch. A time without an offset is read as UTC: the local zone is not
/// looked up.
pub fn parse(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.len() < 10 || !s.is_char_boundary(10) {
        return None;
    }
    let b = s.as_bytes();
    let (y, m, d) = (num(s.get(0..4)?)?, num(s.get(5..7)?)?, num(s.get(8..10)?)?);
    if b[4] != b'-' || b[7] != b'-' || !(1..=12).contains(&m) || d < 1 || d > days_in(y, m) {
        return None;
    }
    let mut secs = days_from_civil(y, m, d) * 86_400;
    let rest = &s[10..];
    if rest.is_empty() {
        return Some(secs);
    }
    let rest = rest.strip_prefix(['T', 't', ' '])?;
    let (clock, zone) = match rest.find(['Z', 'z', '+', '-']) {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    let mut parts = clock.split(':');
    let h = num(parts.next()?)?;
    let mi = num(parts.next()?)?;
    let sec_part = parts.next().unwrap_or("0");
    if parts.next().is_some() {
        return None;
    }
    let sec = num(sec_part.split('.').next()?)?;
    if h > 23 || mi > 59 || sec > 59 {
        return None;
    }
    secs += h * 3600 + mi * 60 + sec;
    let offset = match zone {
        "" | "Z" | "z" => 0,
        z => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let z = &z[1..];
            let (oh, om) = match z.split_once(':') {
                Some((a, b)) => (num(a)?, num(b)?),
                None if z.len() == 4 => (num(&z[..2])?, num(&z[2..])?),
                None if z.len() == 2 => (num(z)?, 0),
                None => return None,
            };
            sign * (oh * 3600 + om * 60)
        }
    };
    Some(secs - offset)
}

fn num(s: &str) -> Option<i64> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn days_in(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        _ => 28,
    }
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// `YYYY-MM-DDTHH:MM:SS+00:00`.
pub fn iso(secs: i64) -> String {
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}+00:00",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Midnight starting this week (Monday) or month, for a spend period.
pub fn period_start(period: &str, now: i64) -> i64 {
    let day = now.div_euclid(86_400);
    if period == "month" {
        let (y, m, _) = civil_from_days(day);
        return days_from_civil(y, m, 1) * 86_400;
    }
    let weekday = (day + 3).rem_euclid(7);
    (day - weekday) * 86_400
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats() {
        assert_eq!(parse("1970-01-01"), Some(0));
        assert_eq!(parse("2026-12-09T09:00"), parse("2026-12-09T09:00:00Z"));
        assert_eq!(
            parse("2026-12-09T10:00:00+01:00"),
            parse("2026-12-09T09:00:00+00:00")
        );
        assert_eq!(parse("2026-02-30"), None);
        assert_eq!(parse("soon"), None);
        assert_eq!(parse("2026-12-09T09:00:05Z"), Some(1_796_806_805));
    }

    #[test]
    fn periods_start_at_midnight() {
        let wed = parse("2026-12-09T21:36:57Z").unwrap();
        assert_eq!(period_start("week", wed), parse("2026-12-07").unwrap());
        assert_eq!(period_start("month", wed), parse("2026-12-01").unwrap());
    }
}
