use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since the epoch. A time without an offset is read as UTC.
pub(crate) fn parse(s: &str) -> Option<i64> {
    parse_in(s, false)
}

/// Like `parse`, but a time without an offset is read in the local zone.
pub(super) fn parse_local(s: &str) -> Option<i64> {
    parse_in(s, true)
}

fn parse_in(s: &str, local: bool) -> Option<i64> {
    if s.trim().len() != s.len() || s.len() < 10 || !s.is_char_boundary(10) {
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
    let (clock, zone) = match rest.find(['Z', '+', '-']) {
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
    let sec = match sec_part.split_once('.') {
        Some((s, f)) if !f.is_empty() && f.bytes().all(|c| c.is_ascii_digit()) => num(s)?,
        Some(_) => return None,
        None => num(sec_part)?,
    };
    if h > 23 || mi > 59 || sec > 59 {
        return None;
    }
    secs += h * 3600 + mi * 60 + sec;
    let offset = match zone {
        "" if local => return Some(zone::epoch_of(secs)),
        "" | "Z" => 0,
        z => {
            let (sign, z) = match z.strip_prefix('-') {
                Some(z) => (-1, z),
                None => (1, z.strip_prefix('+')?),
            };
            let (oh, om) = match z.len() {
                2 => (z, "00"),
                4 => (z.get(..2)?, z.get(2..)?),
                5 => z.split_once(':').filter(|(h, _)| h.len() == 2)?,
                _ => return None,
            };
            let (oh, om) = (num(oh)?, num(om)?);
            if oh > 23 || om > 59 {
                return None;
            }
            sign * (oh * 3600 + om * 60)
        }
    };
    Some(secs - offset)
}

#[cfg(all(unix, target_pointer_width = "64"))]
mod zone {
    use std::ffi::{c_char, c_int, c_long};

    #[repr(C)]
    struct Tm {
        sec: c_int,
        min: c_int,
        hour: c_int,
        mday: c_int,
        mon: c_int,
        year: c_int,
        wday: c_int,
        yday: c_int,
        isdst: c_int,
        gmtoff: c_long,
        zone: *const c_char,
    }

    extern "C" {
        fn tzset();
        fn mktime(tm: *mut Tm) -> i64;
        fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    }

    fn blank() -> Tm {
        Tm {
            sec: 0,
            min: 0,
            hour: 0,
            mday: 0,
            mon: 0,
            year: 0,
            wday: 0,
            yday: 0,
            isdst: -1,
            gmtoff: 0,
            zone: std::ptr::null(),
        }
    }

    /// The instant whose local wall clock reads `civil` (seconds counted as if the wall clock were UTC).
    pub(super) fn epoch_of(civil: i64) -> i64 {
        let (y, m, d) = super::civil_from_days(civil.div_euclid(86_400));
        let rem = civil.rem_euclid(86_400);
        let mut tm = blank();
        tm.sec = (rem % 60) as c_int;
        tm.min = (rem % 3600 / 60) as c_int;
        tm.hour = (rem / 3600) as c_int;
        tm.mday = d as c_int;
        tm.mon = (m - 1) as c_int;
        tm.year = (y - 1900) as c_int;
        // SAFETY: tzset takes no arguments; it reads TZ and sets libc's zone globals, and podio never writes the environment.
        unsafe { tzset() };
        // SAFETY: `tm` is a fully initialised `struct tm` of the platform's layout.
        let t = unsafe { mktime(&mut tm) };
        if t == -1 {
            civil
        } else {
            t
        }
    }

    /// Seconds east of UTC in the local zone at instant `t`.
    pub(super) fn offset_at(t: i64) -> i64 {
        let mut tm = blank();
        // SAFETY: tzset takes no arguments; it reads TZ and sets libc's zone globals, and podio never writes the environment.
        unsafe { tzset() };
        // SAFETY: both pointers refer to live values of the right types.
        unsafe { localtime_r(&t, &mut tm) };
        tm.gmtoff
    }
}

#[cfg(not(all(unix, target_pointer_width = "64")))]
mod zone {
    pub fn epoch_of(civil: i64) -> i64 {
        civil
    }

    pub fn offset_at(_: i64) -> i64 {
        0
    }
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

pub(super) fn civil_from_days(z: i64) -> (i64, i64, i64) {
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
pub(crate) fn iso(secs: i64) -> String {
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}+00:00",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Seconds east of UTC in the machine's zone at instant `t`.
pub(crate) fn local_offset(t: i64) -> i64 {
    zone::offset_at(t)
}

/// `YYYY-MM-DDTHH:MM:SS+HH:MM` in the local zone.
pub(crate) fn iso_local(secs: i64) -> String {
    iso_offset(secs, zone::offset_at(secs))
}

/// `YYYY-MM-DDTHH:MM:SS+HH:MM` at `off` seconds east of UTC.
pub(crate) fn iso_offset(secs: i64, off: i64) -> String {
    let wall = iso(secs + off);
    let sign = if off < 0 { '-' } else { '+' };
    let off = off.abs();
    format!(
        "{}{sign}{:02}:{:02}",
        &wall[..19],
        off / 3600,
        off % 3600 / 60
    )
}

/// The latest instant at or before `now` whose local wall clock reads `hour:minute`.
pub(super) fn last_local(hour: i64, minute: i64, now: i64) -> i64 {
    let local = now + zone::offset_at(now);
    let mut civil = local.div_euclid(86_400) * 86_400 + hour * 3600 + minute * 60;
    if civil > local {
        civil -= 86_400;
    }
    zone::epoch_of(civil)
}

pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Local midnight starting this week (Monday) or month, for a spend period, at the offset of `now`.
pub(crate) fn period_start(period: &str, now: i64) -> i64 {
    period_start_at(period, now, zone::offset_at(now))
}

fn period_start_at(period: &str, now: i64, off: i64) -> i64 {
    let day = (now + off).div_euclid(86_400);
    let first = if period == "month" {
        let (y, m, _) = civil_from_days(day);
        days_from_civil(y, m, 1)
    } else {
        day - (day + 3).rem_euclid(7)
    };
    first * 86_400 - off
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
    fn surrounding_whitespace_and_day_long_offsets_are_refused() {
        for bad in [
            " 2026-12-09",
            "2026-12-09 ",
            "2026-12-09\n",
            "2026-12-09T09:00:00+24:00",
            "2026-12-09T09:00:00-24:00",
            "2026-12-09T09:00:00+23:60",
            "2026-12-09T09:00:00+2400",
            "2026-12-09T09:00:00z",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
        assert_eq!(
            parse("2026-12-09T09:00:00+23:59"),
            parse("2026-12-08T09:01:00Z")
        );
    }

    #[test]
    fn only_a_whole_offset_and_fraction_are_read() {
        for bad in [
            "2026-12-09T09:00+1é2",
            "2026-12-09T09:00+aéb",
            "2026-12-09T09:00+1€",
            "2026-12-09T09:00:00+00:60",
            "2026-12-09T09:00:00+01:75",
            "2026-12-09T09:00:00+1:00",
            "2026-12-09T09:00:00+01:0",
            "2026-12-09T09:00:00+99999999999999999:00",
            "2026-12-09T09:00:00+",
            "2026-12-09T09:00:00Z01:00",
            "2026-12-09T09:00:00ZZ",
            "2026-12-09T09:00:00.5z",
            "2026-12-09T09:00:00.xyz",
            "2026-12-09T09:00:00.",
            "2026-12-09T09:00:00.5.5",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
            assert_eq!(parse_local(bad), None, "{bad:?}");
        }
        for good in [
            "2026-12-09T10:00:00+01:00",
            "2026-12-09T10:00:00+0100",
            "2026-12-09T10:00:00.25+01",
            "2026-12-09T07:30:00-01:30",
            "2026-12-09T09:00:00.12345678901234567890Z",
        ] {
            assert_eq!(parse(good), parse("2026-12-09T09:00:00Z"), "{good:?}");
        }
    }

    #[test]
    fn periods_start_at_midnight() {
        let wed = parse("2026-12-09T21:36:57Z").unwrap();
        assert_eq!(
            period_start_at("week", wed, 0),
            parse("2026-12-07").unwrap()
        );
        assert_eq!(
            period_start_at("month", wed, 0),
            parse("2026-12-01").unwrap()
        );
        let sunday = parse("2026-12-06T23:30:00Z").unwrap();
        let berlin = parse("2026-12-07T00:00:00+01:00").unwrap();
        assert_eq!(period_start_at("week", sunday, 3600), berlin);
        let new_york = parse("2026-11-30T00:00:00-05:00").unwrap();
        assert_eq!(period_start_at("week", sunday, -5 * 3600), new_york);
    }
}
