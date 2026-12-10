//! The scope's timezone, `timezone` in its config: an IANA name, else the machine's own zone.

use chrono::{DateTime, NaiveDate, Offset as _, TimeZone as _};
use chrono_tz::Tz;
use podio_state::State;

use super::clock;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Zone {
    Machine,
    Named(Tz),
}

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

impl Zone {
    pub(crate) fn named(name: Option<&str>) -> Zone {
        name.and_then(|n| n.parse::<Tz>().ok())
            .map_or(Zone::Machine, Zone::Named)
    }

    pub(crate) fn of(st: &State) -> Zone {
        Zone::named(st.meta.get("timezone").and_then(|v| v.as_str()))
    }

    /// Seconds east of UTC at instant `t`.
    pub(crate) fn offset_at(self, t: i64) -> i64 {
        match self {
            Zone::Machine => clock::local_offset(t),
            Zone::Named(tz) => DateTime::from_timestamp(t, 0).map_or(0, |d| {
                i64::from(
                    tz.offset_from_utc_datetime(&d.naive_utc())
                        .fix()
                        .local_minus_utc(),
                )
            }),
        }
    }

    /// `YYYY-MM-DDTHH:MM:SS+HH:MM` at instant `t`.
    pub(crate) fn iso(self, t: i64) -> String {
        clock::iso_offset(t, self.offset_at(t))
    }

    /// `YYYY-MM-DD` at instant `t`.
    pub(crate) fn day(self, t: i64) -> String {
        self.iso(t).chars().take(10).collect()
    }

    /// `Wed 9 Dec, 14:05` at instant `t`.
    pub(crate) fn short(self, t: i64) -> String {
        let wall = t + self.offset_at(t);
        let days = wall.div_euclid(86_400);
        let (_, m, d) = clock::civil_from_days(days);
        let rem = wall.rem_euclid(86_400);
        format!(
            "{} {d} {}, {:02}:{:02}",
            DAYS[(days + 4).rem_euclid(7) as usize],
            MONTHS[(m - 1) as usize],
            rem / 3600,
            rem % 3600 / 60
        )
    }

    /// The latest instant at or before `now` whose wall clock here reads `hour:minute`.
    pub(crate) fn last_at(self, hour: i64, minute: i64, now: i64) -> i64 {
        let Zone::Named(tz) = self else {
            return clock::last_local(hour, minute, now);
        };
        let wall = now + self.offset_at(now);
        let mut civil = wall.div_euclid(86_400) * 86_400 + hour * 3600 + minute * 60;
        if civil > wall {
            civil -= 86_400;
        }
        let naive = DateTime::from_timestamp(civil, 0)
            .map(|d| d.naive_utc())
            .or_else(|| NaiveDate::from_ymd_opt(1970, 1, 1).and_then(|d| d.and_hms_opt(0, 0, 0)));
        naive
            .and_then(|n| tz.from_local_datetime(&n).earliest())
            .map_or(civil - self.offset_at(now), |d| d.timestamp())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_zone_moves_the_day_and_the_reset() {
        let z = Zone::named(Some("Pacific/Auckland"));
        let t = clock::parse("2026-12-09T23:00:00Z").unwrap();
        assert_eq!(z.day(t), "2026-12-10");
        assert_eq!(z.iso(t), "2026-12-10T12:00:00+13:00");
        assert_eq!(z.short(t), "Thu 10 Dec, 12:00");
        let reset = z.last_at(6, 30, t);
        assert_eq!(clock::iso(reset), "2026-12-09T17:30:00+00:00");
        let la = Zone::named(Some("America/Los_Angeles"));
        assert_eq!(la.day(t), "2026-12-09");
        assert_eq!(
            clock::iso(la.last_at(6, 30, t)),
            "2026-12-09T14:30:00+00:00"
        );
    }

    #[test]
    fn an_unknown_name_is_the_machine_zone() {
        assert!(matches!(Zone::named(Some("Not/AZone")), Zone::Machine));
        assert!(matches!(Zone::named(None), Zone::Machine));
    }
}
