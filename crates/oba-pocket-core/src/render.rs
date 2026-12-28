//! Plain-text arrivals board, shared by every shell that prints one (the
//! CLI, the ESP32's serial log).

use alloc::format;
use alloc::string::{String, ToString};
use core::fmt::Write;

use chrono::TimeZone;
use chrono_tz::Tz;
use unicode_width::UnicodeWidthStr;

use crate::Arrival;
use crate::arrivals::Punctuality;

/// `2:07 PM` in the agency timezone.
pub fn clock(t: i64, tz: Tz) -> String {
    format_time(t, tz, "%-I:%M %p")
}

/// `t` in the agency timezone, formatted with chrono's `fmt`.
pub(crate) fn format_time(t: i64, tz: Tz, fmt: &str) -> String {
    tz.timestamp_opt(t, 0)
        .single()
        .map(|dt| dt.format(fmt).to_string())
        .unwrap_or_else(|| "--:--".into())
}

/// `12 min`, `now`, or `3 min ago`.
pub fn minutes(m: i64) -> String {
    match m {
        0 => "now".into(),
        m if m > 0 => format!("{m} min"),
        m => format!("{} min ago", -m),
    }
}

/// `on time`, `3 min late`, `canceled`, `scheduled`, ….
pub fn status(a: &Arrival<'_>) -> String {
    match a.punctuality() {
        Punctuality::Canceled => "canceled".into(),
        Punctuality::Skipped => "stop skipped".into(),
        Punctuality::Frequent { every_minutes } => format!("every {every_minutes} min"),
        Punctuality::Scheduled => "scheduled".into(),
        Punctuality::OnTime => "on time".into(),
        Punctuality::Late { minutes } => format!("{minutes} min late"),
        Punctuality::Early { minutes } => format!("{minutes} min early"),
    }
}

/// One stop's board.
pub fn board(
    stop_name: &str,
    stop_id: &str,
    arrivals: &[Arrival<'_>],
    now: i64,
    tz: Tz,
    minutes_after: u32,
) -> String {
    let mut out = format!("{stop_name} (stop {stop_id}) · {}\n", clock(now, tz));
    if arrivals.is_empty() {
        let unit = if minutes_after == 1 {
            "minute"
        } else {
            "minutes"
        };
        let _ = writeln!(out, "  No arrivals in the next {minutes_after} {unit}.");
        return out;
    }
    let route_w = arrivals
        .iter()
        .map(|a| UnicodeWidthStr::width(a.route_name))
        .max()
        .unwrap_or(0);
    let head_w = arrivals
        .iter()
        .map(|a| UnicodeWidthStr::width(a.headsign))
        .max()
        .unwrap_or(0);
    for a in arrivals {
        let _ = writeln!(
            out,
            "  {}  {}  {:>8}  {:>10}  {}",
            pad(a.route_name, route_w),
            pad(a.headsign, head_w),
            clock(a.effective_time(), tz),
            minutes(a.minutes_away(now)),
            status(a),
        );
    }
    out
}

fn pad(s: &str, width: usize) -> String {
    let mut out = String::from(s);
    out.extend(core::iter::repeat_n(
        ' ',
        width.saturating_sub(UnicodeWidthStr::width(s)),
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ArrivalFrequency, ArrivalStatus, TimeKind};
    use chrono::NaiveDate;
    use chrono_tz::America::Los_Angeles;

    /// 2026-11-30 14:00 PST.
    const NOW: i64 = 1_796_076_000;

    fn arrival<'a>(
        route: &'a str,
        headsign: &'a str,
        sched_min: i64,
        dev_secs: Option<i64>,
    ) -> Arrival<'a> {
        let t = NOW + sched_min * 60;
        Arrival {
            stop_id: "1000",
            trip_id: "t",
            route_id: "r",
            route_name: route,
            route_color: None,
            route_text_color: None,
            headsign,
            service_date: NaiveDate::from_ymd_opt(2026, 11, 30).unwrap(),
            stop_sequence: 1,
            scheduled_arrival: t,
            scheduled_departure: t,
            predicted_arrival: dev_secs.map(|d| t + d),
            predicted_departure: dev_secs.map(|d| t + d),
            vehicle_id: None,
            stops_away: None,
            status: ArrivalStatus::Scheduled,
            kind: TimeKind::Departure,
            frequency: None,
        }
    }

    #[test]
    fn formats_clock_times_in_the_agency_timezone() {
        assert_eq!(clock(NOW, Los_Angeles), "2:00 PM");
        assert_eq!(clock(NOW - 14 * 3600, Los_Angeles), "12:00 AM");
    }

    #[test]
    fn formats_minutes() {
        assert_eq!(minutes(0), "now");
        assert_eq!(minutes(12), "12 min");
        assert_eq!(minutes(-3), "3 min ago");
    }

    #[test]
    fn formats_status() {
        assert_eq!(status(&arrival("7", "x", 5, None)), "scheduled");
        assert_eq!(status(&arrival("7", "x", 5, Some(20))), "on time");
        assert_eq!(status(&arrival("7", "x", 5, Some(180))), "3 min late");
        assert_eq!(status(&arrival("7", "x", 5, Some(-120))), "2 min early");
        let mut c = arrival("7", "x", 5, Some(180));
        c.status = ArrivalStatus::Canceled;
        assert_eq!(status(&c), "canceled");
        c.status = ArrivalStatus::Skipped;
        assert_eq!(status(&c), "stop skipped");
        let mut f = arrival("7", "x", 5, None);
        f.frequency = Some(ArrivalFrequency {
            headway_secs: 600,
            exact_times: false,
            start_secs: 0,
        });
        assert_eq!(status(&f), "every 10 min");
        f.frequency = f.frequency.map(|f| ArrivalFrequency {
            exact_times: true,
            ..f
        });
        assert_eq!(status(&f), "scheduled");
    }

    #[test]
    fn punctuality_is_the_rule_every_display_shares() {
        use crate::arrivals::Punctuality as P;
        let p = |a: &Arrival<'_>| a.punctuality();
        assert_eq!(p(&arrival("7", "x", 5, None)), P::Scheduled);
        assert_eq!(p(&arrival("7", "x", 5, Some(29))), P::OnTime);
        assert_eq!(p(&arrival("7", "x", 5, Some(150))), P::Late { minutes: 3 });
        assert_eq!(p(&arrival("7", "x", 5, Some(-90))), P::Early { minutes: 2 });
        let mut c = arrival("7", "x", 5, Some(180));
        c.status = ArrivalStatus::Canceled;
        assert_eq!(p(&c), P::Canceled);
        c.status = ArrivalStatus::Skipped;
        assert_eq!(p(&c), P::Skipped);
        let mut f = arrival("7", "x", 5, None);
        f.frequency = Some(ArrivalFrequency {
            headway_secs: 570,
            exact_times: false,
            start_secs: 0,
        });
        assert_eq!(p(&f), P::Frequent { every_minutes: 10 });
        // A prediction beats the headway estimate.
        f.predicted_departure = Some(f.scheduled_departure + 120);
        f.predicted_arrival = f.predicted_departure;
        assert_eq!(p(&f), P::Late { minutes: 2 });
    }

    #[test]
    fn renders_an_aligned_board() {
        let a = [
            arrival("7", "Rainier Beach", 7, None),
            arrival("E Line", "Aurora Village", 9, Some(180)),
        ];
        assert_eq!(
            board("3rd Ave & Pike St", "1000", &a, NOW, Los_Angeles, 35),
            "3rd Ave & Pike St (stop 1000) · 2:00 PM\n\
             \x20 7       Rainier Beach    2:07 PM       7 min  scheduled\n\
             \x20 E Line  Aurora Village   2:12 PM      12 min  3 min late\n"
        );
    }

    #[test]
    fn renders_an_empty_board() {
        assert_eq!(
            board("Pike", "1", &[], NOW, Los_Angeles, 35),
            "Pike (stop 1) · 2:00 PM\n  No arrivals in the next 35 minutes.\n"
        );
        assert_eq!(
            board("Pike", "1", &[], NOW, Los_Angeles, 1),
            "Pike (stop 1) · 2:00 PM\n  No arrivals in the next 1 minute.\n"
        );
    }

    #[test]
    fn aligns_wide_and_combining_characters_by_display_width() {
        let a = [
            arrival("新宿", "東京", 5, None),
            arrival("7", "Cafe\u{301}", 7, None),
        ];
        let out = board("Pike", "1", &a, NOW, Los_Angeles, 35);
        // Both route cells are 4 columns wide, both headsign cells 4.
        assert!(out.contains("  新宿  東京"), "{out}");
        assert!(out.contains("  7     Cafe\u{301}"), "{out}");
    }
}
