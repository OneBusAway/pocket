//! What every display shows, independent of the display: each stop's
//! upcoming buses, owned, so a display can keep them after the poll's index
//! and real-time data are freed and work out what to show at any later
//! moment (a countdown that stays current between polls).
//!
//! [`Departure`] is one bus as a layout sees it. It's implemented both for
//! [`Arrival`], which borrows the poll's data, and for the buses in a
//! [`Snapshot`], so a layout can be built from either.

use alloc::string::String;
use alloc::vec::Vec;

use chrono_tz::Tz;

use crate::arrivals::round_minutes;
use crate::{Arrival, ArrivalStatus, Index};

/// One bus at a stop, as a layout needs it.
pub trait Departure {
    fn route(&self) -> &str;
    fn headsign(&self) -> &str;
    /// When it arrives or departs: predicted if there's a prediction, else
    /// scheduled.
    fn at(&self) -> i64;
    fn status(&self) -> ArrivalStatus;
    /// A headway-based time with no prediction: only an estimate.
    fn is_estimate(&self) -> bool;
    /// The time comes from real-time data.
    fn is_live(&self) -> bool;
    /// Seconds late (positive) or early (negative), when predicted.
    fn deviation_secs(&self) -> Option<i64>;

    /// Whole minutes from `now`, rounded to nearest.
    fn minutes_away(&self, now: i64) -> i64 {
        round_minutes(self.at() - now)
    }
}

impl Departure for Arrival<'_> {
    fn route(&self) -> &str {
        self.route_name
    }
    fn headsign(&self) -> &str {
        self.headsign
    }
    fn at(&self) -> i64 {
        self.effective_time()
    }
    fn status(&self) -> ArrivalStatus {
        self.status
    }
    fn is_estimate(&self) -> bool {
        Arrival::is_estimate(self)
    }
    fn is_live(&self) -> bool {
        self.is_predicted()
    }
    fn deviation_secs(&self) -> Option<i64> {
        Arrival::deviation_secs(self)
    }
    fn minutes_away(&self, now: i64) -> i64 {
        Arrival::minutes_away(self, now)
    }
}

/// A cap on buses kept per route and headsign at a stop that suits a
/// character LCD: more than a 16×2 row of times (at most four fit), with room
/// for the ones that leave before the next poll. Counted per route and
/// headsign, so frequent routes can't crowd out the rest, and a second
/// headsign on the same route still gets its own buses. A display with more
/// room passes a bigger cap (a pixel board, the rows it fits).
pub const KEEP_PER_ROUTE: usize = 6;

/// A poll's buses for every stop, owned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub stops: Vec<StopSnapshot>,
    /// The agency's timezone, for clock times.
    pub tz: Tz,
    /// The arrivals window when polled, for "no buses in the next N min".
    pub minutes_after: u32,
    /// Unix time at which this snapshot was polled, so the empty-board note
    /// can count down as time passes.
    pub polled_at: i64,
}

/// One stop's buses. Each route and headsign pair is stored once, however
/// many buses share it, to keep a big stop small in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopSnapshot {
    /// The stop's name, or its `title` from the config.
    pub title: String,
    pub stop_id: String,
    lines: Vec<Line>,
    buses: Vec<Bus>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    route: String,
    headsign: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Bus {
    line: u16,
    at: i64,
    status: ArrivalStatus,
    estimate: bool,
    live: bool,
    deviation_secs: Option<i32>,
}

/// A bus in a [`StopSnapshot`], with its route and headsign.
#[derive(Debug, Clone, Copy)]
pub struct SnapshotBus<'a> {
    line: &'a Line,
    bus: &'a Bus,
}

impl Departure for SnapshotBus<'_> {
    fn route(&self) -> &str {
        &self.line.route
    }
    fn headsign(&self) -> &str {
        &self.line.headsign
    }
    fn at(&self) -> i64 {
        self.bus.at
    }
    fn status(&self) -> ArrivalStatus {
        self.bus.status
    }
    fn is_estimate(&self) -> bool {
        self.bus.estimate
    }
    fn is_live(&self) -> bool {
        self.bus.live
    }
    fn deviation_secs(&self) -> Option<i64> {
        self.bus.deviation_secs.map(i64::from)
    }
}

impl Snapshot {
    /// The buses for `index`'s stops, given their arrivals at `now` as
    /// [`arrivals::for_stops`](crate::arrivals::for_stops) returns them.
    /// Buses that have already left (by a rounded minute or more) are
    /// dropped and don't count toward the `keep_per_route` kept for each
    /// route and headsign pair (see [`KEEP_PER_ROUTE`]).
    pub fn for_index(
        index: &Index,
        per_stop: &[Vec<Arrival<'_>>],
        now: i64,
        minutes_after: u32,
        keep_per_route: usize,
    ) -> Snapshot {
        let stops = index
            .stops
            .iter()
            .zip(per_stop)
            .map(|(s, list)| StopSnapshot::new(&s.name, &s.id, list, now, keep_per_route))
            .collect();
        Snapshot {
            stops,
            tz: index.timezone,
            minutes_after,
            polled_at: now,
        }
    }

    /// Minutes left in the arrivals window at `now`, once time since the
    /// poll has passed.
    pub fn remaining_minutes(&self, now: i64) -> u32 {
        let elapsed = now.saturating_sub(self.polled_at).max(0);
        let elapsed_mins = u32::try_from(elapsed / 60).unwrap_or(u32::MAX);
        self.minutes_after.saturating_sub(elapsed_mins)
    }
}

impl StopSnapshot {
    /// The stop's buses from `list` still to come at `now`, up to
    /// `keep_per_route` per route and headsign.
    pub fn new<D: Departure>(
        title: &str,
        stop_id: &str,
        list: &[D],
        now: i64,
        keep_per_route: usize,
    ) -> StopSnapshot {
        let mut s = StopSnapshot {
            title: title.into(),
            stop_id: stop_id.into(),
            lines: Vec::new(),
            buses: Vec::new(),
        };
        for d in list.iter().filter(|d| d.minutes_away(now) >= 0) {
            let existing = s
                .lines
                .iter()
                .position(|l| l.route == d.route() && l.headsign == d.headsign());
            let kept = s
                .buses
                .iter()
                .filter(|b| {
                    let l = &s.lines[usize::from(b.line)];
                    l.route == d.route() && l.headsign == d.headsign()
                })
                .count();
            if kept >= keep_per_route {
                continue;
            }
            let line = match existing {
                Some(i) => i,
                None => {
                    s.lines.push(Line {
                        route: d.route().into(),
                        headsign: d.headsign().into(),
                    });
                    s.lines.len() - 1
                }
            };
            // A stop with more than 65,535 route and headsign pairs keeps
            // the first ones.
            let Ok(line) = u16::try_from(line) else {
                continue;
            };
            s.buses.push(Bus {
                line,
                at: d.at(),
                status: d.status(),
                estimate: d.is_estimate(),
                live: d.is_live(),
                deviation_secs: d
                    .deviation_secs()
                    .map(|v| v.clamp(i32::MIN.into(), i32::MAX.into()) as i32),
            });
        }
        // Kept until the next poll: give back what growing left over.
        s.lines.shrink_to_fit();
        s.buses.shrink_to_fit();
        s
    }

    /// The buses, soonest first (the order they were given in).
    pub fn buses(&self) -> impl Iterator<Item = SnapshotBus<'_>> + Clone {
        self.buses.iter().map(|bus| SnapshotBus {
            line: &self.lines[usize::from(bus.line)],
            bus,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::departure as arrival;

    const NOW: i64 = 1_796_076_000;

    #[test]
    fn keeps_upcoming_buses_per_route_and_shares_their_text() {
        let mut list: Vec<Arrival<'_>> = (0..9)
            .map(|m| arrival("C Line", "Westwood", NOW, m * 3))
            .collect();
        list.push(arrival("40", "Northgate", NOW, 30));
        list.insert(0, arrival("C Line", "Westwood", NOW, -2));
        let s = StopSnapshot::new("Stop", "1", &list, NOW, KEEP_PER_ROUTE);
        let routes: Vec<String> = s.buses().map(|b| b.route().into()).collect();
        assert_eq!(
            routes.iter().filter(|r| **r == "C Line").count(),
            KEEP_PER_ROUTE
        );
        assert_eq!(routes.last().map(String::as_str), Some("40"));
        assert_eq!(s.lines.len(), 2, "one line per route and headsign");
        assert_eq!(s.buses().next().unwrap().minutes_away(NOW), 0);
    }

    #[test]
    fn a_snapshot_bus_reads_like_its_arrival() {
        let mut a = arrival("7", "Rainier Beach", NOW, 5);
        a.predicted_arrival = Some(a.scheduled_arrival + 180);
        a.predicted_departure = a.predicted_arrival;
        let s = StopSnapshot::new("S", "1", core::slice::from_ref(&a), NOW, KEEP_PER_ROUTE);
        let b = s.buses().next().unwrap();
        assert_eq!(
            (
                b.route(),
                b.headsign(),
                b.at(),
                b.is_live(),
                b.is_estimate(),
                b.deviation_secs()
            ),
            (
                a.route(),
                Departure::headsign(&a),
                a.at(),
                a.is_live(),
                Departure::is_estimate(&a),
                Departure::deviation_secs(&a)
            )
        );
    }

    #[test]
    fn keeps_buses_per_route_and_headsign() {
        let mut list: Vec<Arrival<'_>> = (0..KEEP_PER_ROUTE + 2)
            .map(|m| arrival("7", "Rainier Beach", NOW, (m as i64) * 3))
            .collect();
        list.push(arrival("7", "Northgate", NOW, 30));
        let s = StopSnapshot::new("Stop", "1", &list, NOW, KEEP_PER_ROUTE);
        assert_eq!(s.lines.len(), 2);
        let northgate = s.buses().filter(|b| b.headsign() == "Northgate").count();
        assert_eq!(northgate, 1);
    }
}
