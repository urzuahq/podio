use std::time::{SystemTime, UNIX_EPOCH};

use crate::records::clock;

pub(crate) fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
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

/// An ISO 8601 time with an offset (or `Z`), as seconds since the epoch.
pub(crate) fn parse(s: &str) -> Option<f64> {
    let s = s.trim().to_ascii_uppercase();
    let (_, time) = s.split_once(['T', ' '])?;
    let (time, _) = time.split_at(time.find(['Z', '+', '-'])?);
    if time.len() < 8 {
        return None;
    }
    let whole = clock::parse(&s)? as f64;
    let fraction = time.split_once('.').map_or("0", |(_, f)| f);
    Some(whole + format!("0.{fraction}").parse::<f64>().ok()?)
}

/// The machine's UTC offset in seconds at `epoch`.
fn local_offset(epoch: i64) -> i64 {
    let t: libc::time_t = epoch as libc::time_t;
    // SAFETY: an all-zero `tm` is a valid value.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r takes a plain value and a buffer this function owns.
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return 0;
    }
    tm.tm_gmtoff
}

/// Midnight starting the current budget period in the machine's local time: the month's first
/// day for a month, else the week's Monday. The offset is today's, as the running engine uses it.
pub(super) fn period_start(month: bool) -> f64 {
    let now = now() as i64;
    let off = local_offset(now);
    let days = (now + off).div_euclid(86_400);
    let first = if month {
        let (y, m, _) = civil_from_days(days);
        days_from_civil(y, m, 1)
    } else {
        days - (days + 3).rem_euclid(7)
    };
    (first * 86_400 - off) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_offsets() {
        assert_eq!(parse("1970-01-01T00:00:00+00:00"), Some(0.0));
        assert_eq!(parse("1970-01-01T01:00:00+01:00"), Some(0.0));
        assert_eq!(parse("1970-01-01T00:00:00Z"), Some(0.0));
        assert_eq!(parse("1970-01-01T00:00:00.5-00:30"), Some(1800.5));
        assert_eq!(parse("2026-12-09"), None);
    }

    #[test]
    fn what_is_no_whole_time_is_refused() {
        for bad in [
            "2026-1é-9T09:00:00Z",
            "2026-12-09T0é:00:0Z",
            "2026-12-09T09:00:00+1é2",
            "2026-12-09T09:00:00+01:75",
            "2026-12-09T09:00:00+24:00",
            "2026-12-09T09:00:00+01:00x",
            "2026-12-09T09:00:00+0:100",
            "2026-12-09T25:00:00Z",
            "2026-12-41T09:00:00Z",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn civil_round_trips() {
        for z in [-1, 0, 365, 20_000, 24_000] {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
    }

    #[test]
    fn week_starts_on_monday() {
        // 2026-12-09 is a Wednesday: two days after Monday.
        let days = days_from_civil(2026, 12, 9);
        assert_eq!((days + 3).rem_euclid(7), 2);
    }
}
