use std::time::{SystemTime, UNIX_EPOCH};

use crate::records::clock;

pub(crate) fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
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
}
