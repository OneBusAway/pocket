//! Arrivals on a character LCD: the stop's name on the top row, and below
//! it a route per row with its next few times, taking turns. Laid out for
//! any size ([`Geometry`]); the common 16×2 is [`Geometry::LCD_1602`].
//!
//! There's no room for destinations; a stop's `title` (say, "SLU
//! northbound") carries the direction. An LCD redraws instantly, so it
//! counts down minutes (`3m`, `now`) like the OneBusAway apps. The screens
//! are worked out from a [`Snapshot`] at the moment they're shown, so the
//! countdowns stay current between polls.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::ArrivalStatus;
use crate::display::{Departure, Snapshot};
use crate::text::{Charset, fold, fold_title};

/// A character display's size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    /// Characters per row.
    pub cols: usize,
    /// Rows: the stop's name, then routes. At least 2 are used.
    pub rows: usize,
    /// What the character ROM has: ASCII on the common A00 ROM.
    pub charset: Charset,
}

impl Geometry {
    /// The common 16×2 ("1602") module.
    pub const LCD_1602: Geometry = Geometry {
        cols: 16,
        rows: 2,
        charset: Charset::Ascii,
    };
    /// The common 20×4 ("2004") module.
    pub const LCD_2004: Geometry = Geometry {
        cols: 20,
        rows: 4,
        charset: Charset::Ascii,
    };
}

/// One screen: [`Geometry::rows`] rows, each exactly [`Geometry::cols`]
/// characters.
pub type Screen = Vec<String>;

/// Every screen in one cycle at `now`: each stop with its routes in turn,
/// soonest first, as many per screen as there are rows under the stop's
/// name, or with a note when nothing's coming. Never empty. Text is folded
/// to the geometry's charset.
pub fn screens(snapshot: &Snapshot, now: i64, geometry: Geometry) -> Vec<Screen> {
    let Geometry {
        cols,
        rows,
        charset,
    } = geometry;
    let per_screen = rows.max(2) - 1;
    let screen = |title: &str, lines: &[String]| -> Screen {
        core::iter::once(title)
            .chain((0..per_screen).map(|i| lines.get(i).map_or("", String::as_str)))
            .map(|row| fit(row, cols))
            .collect()
    };
    let mut out = Vec::new();
    for stop in &snapshot.stops {
        let title = fold_title(&stop.title, &stop.stop_id, charset);
        let upcoming: Vec<_> = stop.buses().filter(|b| b.minutes_away(now) >= 0).collect();
        if upcoming.is_empty() {
            let note = format!("No buses in {}m", snapshot.remaining_minutes(now));
            out.push(screen(&title, &[note]));
            continue;
        }
        // Routes in the order of their next bus.
        let mut routes: Vec<&str> = Vec::new();
        for b in &upcoming {
            if !routes.contains(&b.route()) {
                routes.push(b.route());
            }
        }
        let lines: Vec<String> = routes
            .iter()
            .map(|&route| {
                let times = upcoming
                    .iter()
                    .filter(|b| b.route() == route)
                    .map(|b| time(b, now));
                line(&fold(route, charset), times, cols)
            })
            .collect();
        for chunk in lines.chunks(per_screen) {
            out.push(screen(&title, chunk));
        }
    }
    if out.is_empty() {
        out.push(screen("OneBusAway", &["No stops set up".into()]));
    }
    out
}

/// `8m`, `now`, `~5m` (estimate), `canc` or `skip`.
fn time(b: &impl Departure, now: i64) -> String {
    match b.status() {
        ArrivalStatus::Canceled => "canc".into(),
        ArrivalStatus::Skipped => "skip".into(),
        ArrivalStatus::Scheduled => {
            let tilde = if b.is_estimate() { "~" } else { "" };
            match b.minutes_away(now) {
                m if m <= 0 => format!("{tilde}now"),
                m => format!("{tilde}{m}m"),
            }
        }
    }
}

/// `C  8m 13m 23m`: the route, then as many of its times as fit whole in
/// `cols`.
fn line(route: &str, times: impl Iterator<Item = String>, cols: usize) -> String {
    let route = short_route(route);
    // A short route still lines up with two-character ones.
    let prefix = format!("{route:<2}");
    let times: Vec<String> = times.collect();
    let mut out = prefix.clone();
    // Prefer times that fit whole, skipping a long one if a later, shorter
    // status still fits on the row.
    for t in &times {
        if out.chars().count() + 1 + t.len() <= cols {
            out.push(' ');
            out += t;
        }
    }
    if out == prefix
        && let Some(first) = times.first()
    {
        // Nothing fit; make room for the first time by shortening the route.
        return fit(&fit_first_time(&route, first, cols), cols);
    }
    fit(&out, cols)
}

fn fit_first_time(route: &str, time: &str, cols: usize) -> String {
    let t_len = time.chars().count();
    if t_len >= cols {
        return time.chars().take(cols).collect();
    }
    let room = cols - t_len - 1;
    if room == 0 {
        return time.chars().take(cols).collect();
    }
    let route: String = route.chars().take(room).collect();
    format!("{route} {time}")
}

/// A route name in at most 4 characters: `C Line` becomes `C`, since its
/// first word is what riders call it; `Route 10` becomes `10`; longer names
/// are cut.
fn short_route(name: &str) -> String {
    let mut words = name.split_whitespace();
    let first = words.next().unwrap_or("");
    let second = words.next();
    let name = if first.eq_ignore_ascii_case("route") && second.is_some() {
        second.unwrap_or("")
    } else if name.chars().count() > 4 && first.chars().count() <= 4 {
        first
    } else {
        name
    };
    name.chars().take(4).collect()
}

/// `s` cut or padded with spaces to exactly `width` characters.
fn fit(s: &str, width: usize) -> String {
    let mut out: String = s.chars().take(width).collect();
    let n = out.chars().count();
    out.extend(core::iter::repeat_n(' ', width - n));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::{KEEP_PER_ROUTE, StopSnapshot};
    use crate::{Arrival, ArrivalFrequency};

    const NOW: i64 = 1_796_076_000;
    const COLS: usize = Geometry::LCD_1602.cols;

    fn arrival(route: &str, min: i64) -> Arrival<'_> {
        crate::testutil::departure(route, "Downtown Seattle", NOW, min)
    }

    /// The buses as given, departed or not, as at an earlier poll.
    fn pages(stops: &[(&str, &[Arrival<'_>])]) -> Snapshot {
        crate::testutil::snapshot(
            stops
                .iter()
                .map(|(t, list)| StopSnapshot::new(t, "1", list, NOW - 3600, KEEP_PER_ROUTE))
                .collect(),
        )
    }

    fn rows(p: &Snapshot, now: i64) -> Vec<String> {
        screens(p, now, Geometry::LCD_1602)
            .into_iter()
            .map(|s| s.join("|"))
            .collect()
    }

    fn bottom(p: &Snapshot, now: i64, i: usize) -> String {
        screens(p, now, Geometry::LCD_1602)[i][1].clone()
    }

    #[test]
    fn each_route_shows_its_next_times_under_the_stop() {
        let slu = [
            arrival("C Line", 8),
            arrival("40", 10),
            arrival("C Line", 13),
            arrival("C Line", 23),
            arrival("C Line", 33),
        ];
        let westwood = [
            arrival("C Line", 2),
            arrival("C Line", 5),
            arrival("C Line", 18),
            arrival("C Line", 29),
        ];
        let p = pages(&[
            ("South Lake Union (NB)", &slu),
            ("Westwood Village", &westwood),
        ]);
        assert_eq!(
            rows(&p, NOW),
            [
                "South Lake Union|C  8m 13m 23m   ",
                "South Lake Union|40 10m          ",
                "Westwood Village|C  2m 5m 18m 29m",
            ]
        );
        assert!(
            screens(&p, NOW, Geometry::LCD_1602)
                .iter()
                .flatten()
                .all(|r| r.chars().count() == COLS)
        );
        assert_eq!(
            [
                "C Line",
                "RapidRide",
                "1 Line",
                "545",
                "Route 10",
                "Route 20"
            ]
            .map(short_route),
            ["C", "Rapi", "1", "545", "10", "20"]
        );
    }

    #[test]
    fn a_taller_display_shows_more_routes_per_screen() {
        let list = [
            arrival("C Line", 2),
            arrival("40", 4),
            arrival("C Line", 9),
            arrival("120", 11),
            arrival("H", 15),
        ];
        let p = pages(&[("Alaska Junction", &list)]);
        let s = screens(&p, NOW, Geometry::LCD_2004);
        assert_eq!(
            s,
            [
                [
                    "Alaska Junction     ",
                    "C  2m 9m            ",
                    "40 4m               ",
                    "120 11m             "
                ],
                [
                    "Alaska Junction     ",
                    "H  15m              ",
                    "                    ",
                    "                    "
                ],
            ]
        );
        // A wide row fits more times.
        let many: Vec<_> = (1..8).map(|i| arrival("8", i * 5)).collect();
        let p = pages(&[("Stop", &many)]);
        let wide = Geometry {
            cols: 24,
            ..Geometry::LCD_1602
        };
        assert_eq!(screens(&p, NOW, wide)[0][1], "8  5m 10m 15m 20m 25m   ");
        // One row still shows the stop's name and a route.
        let one_row = Geometry {
            rows: 1,
            ..Geometry::LCD_1602
        };
        assert_eq!(screens(&p, NOW, one_row)[0].len(), 2);
    }

    #[test]
    fn counts_down_and_drops_departed_buses() {
        let a = [arrival("8", 1), arrival("8", 12)];
        let p = pages(&[("Stop", &a)]);
        assert_eq!(bottom(&p, NOW, 0), fit("8  1m 12m", COLS));
        // Two minutes on, the first bus has gone and the next is closer.
        assert_eq!(bottom(&p, NOW + 120, 0), fit("8  10m", COLS));
        assert_eq!(bottom(&p, NOW + 60, 0), fit("8  now 11m", COLS));
    }

    #[test]
    fn marks_estimates_cancellations_and_skips() {
        let mut h = arrival("70", 5);
        h.frequency = Some(ArrivalFrequency {
            headway_secs: 600,
            exact_times: false,
            start_secs: 0,
        });
        let mut c = arrival("70", 9);
        c.status = ArrivalStatus::Canceled;
        let mut s = arrival("70", 9);
        s.status = ArrivalStatus::Skipped;
        let p = pages(&[("Stop", &[h, c, s])]);
        assert_eq!(bottom(&p, NOW, 0), fit("70 ~5m canc skip", COLS));
    }

    #[test]
    fn a_frequent_route_does_not_crowd_out_the_others() {
        let mut list: Vec<Arrival<'_>> = (0..14).map(|m| arrival("C Line", m * 2 + 1)).collect();
        list.push(arrival("40", 30));
        let p = crate::testutil::snapshot(alloc::vec![StopSnapshot::new(
            "Stop",
            "1",
            &list,
            NOW,
            KEEP_PER_ROUTE
        )]);
        let s = screens(&p, NOW, Geometry::LCD_1602);
        assert_eq!(s.len(), 2);
        assert_eq!(s[1][1], fit("40 30m", COLS));
    }

    #[test]
    fn folds_text_to_ascii() {
        let p = pages(&[
            ("Côte\u{2013}Vertu", &[arrival("Ligne\u{A0}2", 3)]),
            ("新宿駅", &[]),
        ]);
        let s = screens(&p, NOW, Geometry::LCD_1602);
        assert_eq!(s[0], [fit("Cote-Vertu", COLS), fit("Lign 3m", COLS)]);
        assert_eq!(s[1][0], fit("Stop 1", COLS));
    }

    #[test]
    fn narrow_rows_shrink_route_for_a_status_or_skip_it_for_a_later_time() {
        let mut c = arrival("Lign", 9);
        c.status = ArrivalStatus::Canceled;
        let narrow = Geometry {
            cols: 8,
            ..Geometry::LCD_1602
        };
        // With only a time too long for "Lign" and "canc", the route gives way.
        let p = pages(&[("Stop", &[c])]);
        assert_eq!(screens(&p, NOW, narrow)[0][1], "Lig canc");

        // A long first status doesn't hide a shorter later time.
        let mut c = arrival("Lign", 5);
        c.status = ArrivalStatus::Canceled;
        let times = [c, arrival("Lign", 6)];
        let p = pages(&[("Stop", &times)]);
        assert_eq!(screens(&p, NOW, narrow)[0][1], "Lign 6m ");
    }

    #[test]
    fn empty_note_counts_down_from_the_poll() {
        let p = pages(&[("Two", &[])]);
        assert_eq!(bottom(&p, NOW, 0), fit("No buses in 35m", COLS));
        let mut p = p;
        p.polled_at = NOW;
        assert_eq!(bottom(&p, NOW + 600, 0), fit("No buses in 25m", COLS));
        assert_eq!(bottom(&p, NOW + 3 * 3600, 0), fit("No buses in 0m", COLS));
    }

    #[test]
    fn notes_empty_stops() {
        let p = pages(&[("One", &[arrival("1", 3)]), ("Two", &[])]);
        let s = screens(&p, NOW, Geometry::LCD_1602);
        assert_eq!(s[1], [fit("Two", COLS), fit("No buses in 35m", COLS)]);
        assert_eq!(screens(&pages(&[]), NOW, Geometry::LCD_1602).len(), 1);
    }
}
