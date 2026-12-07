//! Service-day and timezone math.
//!
//! GTFS stop times are seconds since the start of a *service day*, which is
//! defined as noon minus 12 hours in the agency timezone. On DST transition
//! days that is not local midnight, and a service day is 23 or 25 hours long.

use chrono::{Duration, NaiveDate, NaiveTime, TimeZone};
use chrono_tz::Tz;

/// Parses a GTFS time (`HH:MM:SS`, hours may exceed 23) into seconds since
/// the start of the service day.
pub fn parse_gtfs_time(s: &str) -> Option<u32> {
    let mut parts = s.trim().split(':');
    let h: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let sec: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || m > 59 || sec > 59 {
        return None;
    }
    // A huge hour would overflow: not a time.
    h.checked_mul(3600)?.checked_add(m * 60 + sec)
}

/// Parses a GTFS date (`YYYYMMDD`).
pub fn parse_gtfs_date(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    if s.len() != 8 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let y: i32 = s[0..4].parse().ok()?;
    let m: u32 = s[4..6].parse().ok()?;
    let d: u32 = s[6..8].parse().ok()?;
    NaiveDate::from_ymd_opt(y, m, d)
}

/// Unix time at which the service day for `date` starts: noon minus 12 hours
/// in `tz`.
pub fn service_day_start(date: NaiveDate, tz: Tz) -> i64 {
    let noon = date.and_time(NaiveTime::from_hms_opt(12, 0, 0).expect("valid time"));
    // Noon is never inside a DST gap or overlap in any real timezone, but be
    // defensive and take the earliest interpretation.
    let local_noon = tz
        .from_local_datetime(&noon)
        .earliest()
        .unwrap_or_else(|| tz.from_utc_datetime(&noon));
    (local_noon - Duration::hours(12)).timestamp()
}

/// The calendar date in `tz` at unix time `t`.
pub fn local_date(t: i64, tz: Tz) -> NaiveDate {
    tz.timestamp_opt(t, 0)
        .single()
        .map(|dt| dt.date_naive())
        .unwrap_or_default()
}

/// Signed seconds from `from` to `to` (`to - from`), saturating on overflow.
pub fn seconds_between(to: i64, from: i64) -> i64 {
    to.saturating_sub(from)
}

/// Unsigned seconds between `a` and `b` (`|a - b|`), without overflow.
pub fn seconds_apart(a: i64, b: i64) -> u64 {
    a.abs_diff(b)
}

/// Rounds seconds to the nearest whole minute (halves away from zero),
/// without overflow.
pub fn round_minutes(secs: i64) -> i64 {
    let (q, r) = (secs / 60, secs % 60);
    if r >= 30 {
        q + 1
    } else if r <= -30 {
        q - 1
    } else {
        q
    }
}

/// Whole minutes from `now` until `at`, rounded to nearest (halves away from
/// zero), without overflow.
pub fn minutes_between(at: i64, now: i64) -> i64 {
    round_minutes(seconds_between(at, now))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::America::Los_Angeles;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn parses_ordinary_times() {
        assert_eq!(parse_gtfs_time("08:15:30"), Some(8 * 3600 + 15 * 60 + 30));
    }

    #[test]
    fn parses_times_past_midnight() {
        assert_eq!(parse_gtfs_time("25:30:00"), Some(25 * 3600 + 30 * 60));
    }

    #[test]
    fn parses_single_digit_hours_and_whitespace() {
        assert_eq!(parse_gtfs_time(" 5:03:00 "), Some(5 * 3600 + 3 * 60));
    }

    #[test]
    fn rejects_malformed_times() {
        assert_eq!(parse_gtfs_time(""), None);
        assert_eq!(parse_gtfs_time("08:15"), None);
        assert_eq!(parse_gtfs_time("08:61:00"), None);
        assert_eq!(parse_gtfs_time("08:00:00:00"), None);
        assert_eq!(parse_gtfs_time("ab:cd:ef"), None);
        assert_eq!(parse_gtfs_time("9999999:00:00"), None);
    }

    #[test]
    fn parses_dates() {
        assert_eq!(parse_gtfs_date("20261130"), Some(date(2026, 11, 30)));
        assert_eq!(parse_gtfs_date("20261340"), None);
        assert_eq!(parse_gtfs_date("2026-11-30"), None);
    }

    #[test]
    fn service_day_starts_at_local_midnight_on_ordinary_days() {
        // 2026-11-30T08:00:00Z == midnight PST
        assert_eq!(
            service_day_start(date(2026, 11, 30), Los_Angeles),
            1_796_025_600
        );
    }

    #[test]
    fn service_day_starts_an_hour_before_midnight_on_spring_forward() {
        // Noon PDT minus 12h == 2026-03-08T07:00:00Z == 23:00 PST the night before
        assert_eq!(
            service_day_start(date(2026, 3, 8), Los_Angeles),
            1_772_953_200
        );
    }

    #[test]
    fn service_day_starts_an_hour_after_midnight_on_fall_back() {
        // Noon PST minus 12h == 2026-11-01T08:00:00Z == 01:00 PDT
        assert_eq!(
            service_day_start(date(2026, 11, 1), Los_Angeles),
            1_793_520_000
        );
    }

    #[test]
    fn local_date_uses_the_agency_timezone() {
        // 2026-11-30T22:00:00Z is 14:00 PST on the 30th
        assert_eq!(local_date(1_796_076_000, Los_Angeles), date(2026, 11, 30));
        // 2026-11-30T07:59:59Z is still the 29th in Seattle
        assert_eq!(local_date(1_796_025_599, Los_Angeles), date(2026, 11, 29));
    }

    #[test]
    fn timestamp_helpers_handle_extreme_values_without_overflow() {
        for (to, from, expected) in [
            (10_000, i64::MIN, i64::MAX),
            (0, i64::MIN, i64::MAX),
            (i64::MAX, i64::MIN, i64::MAX),
            (-10_000, i64::MAX, i64::MIN),
            (i64::MIN, i64::MAX, i64::MIN),
            (i64::MAX, i64::MAX - 90, 90),
            (i64::MIN + 90, i64::MIN, 90),
        ] {
            assert_eq!(seconds_between(to, from), expected, "({to}, {from})");
        }

        for (a, b, expected) in [
            (i64::MAX, i64::MIN, u64::MAX),
            (i64::MIN, i64::MAX, u64::MAX),
            (0, i64::MIN, (i64::MAX as u64) + 1),
            (10_000, 10_000, 0),
        ] {
            assert_eq!(seconds_apart(a, b), expected, "({a}, {b})");
        }

        for (secs, expected) in [
            (0, 0),
            (29, 0),
            (30, 1),
            (89, 1),
            (90, 2),
            (-29, 0),
            (-30, -1),
            (-89, -1),
            (-90, -2),
            (i64::MAX, i64::MAX / 60),
            (i64::MAX - 30, i64::MAX / 60),
            (i64::MIN, i64::MIN / 60),
            (i64::MIN + 30, i64::MIN / 60),
        ] {
            assert_eq!(round_minutes(secs), expected, "round_minutes({secs})");
        }

        for (at, now, expected) in [
            (i64::MAX, i64::MIN, i64::MAX / 60),
            (i64::MIN, i64::MAX, i64::MIN / 60),
            (10_000, i64::MIN, i64::MAX / 60),
            (-10_000, i64::MAX, i64::MIN / 60),
            (i64::MAX, i64::MAX - 90, 2),
            (i64::MIN, i64::MIN + 90, -2),
        ] {
            assert_eq!(minutes_between(at, now), expected, "({at}, {now})");
        }
    }
}
