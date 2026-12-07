//! The arrivals-and-departures engine.
//!
//! Mirrors the business logic behind OneBusAway's
//! `arrivals-and-departures-for-stop`: find the scheduled visits near now on
//! every active service date, attach real-time predictions, and keep the ones
//! whose effective time falls in the display window.

use alloc::vec::Vec;
use core::ops::RangeInclusive;

use chrono::{Datelike, Duration, NaiveDate};

use crate::index::{Frequency, Index, Service, StopTime};
use crate::realtime::{
    ExtraTrip, Realtime, StopRelationship, StopTimeEvent, StopTimeUpdate, TripRef,
    TripRelationship, TripUpdate,
};
use crate::time::{local_date, minutes_between, seconds_apart, seconds_between, service_day_start};
use crate::{ByteSource, Error};

pub use crate::time::round_minutes;

/// Extra time before the display window to consider, so a late bus scheduled
/// before the window still shows up. OneBusAway's `runningLateWindow`.
pub const BEFORE_PADDING_SECS: i64 = 30 * 60;
/// Extra time after the display window to consider, for early-running buses.
/// OneBusAway's `runningEarlyWindow`.
pub const AFTER_PADDING_SECS: i64 = 10 * 60;
/// Predictions older than this are ignored.
pub const STALE_PREDICTION_SECS: i64 = 15 * 60;
const _: () = assert!(STALE_PREDICTION_SECS >= 0);

/// What to compute arrivals for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Query<'a> {
    /// GTFS `stop_id`.
    pub stop_id: &'a str,
    /// Current unix time.
    pub now: i64,
    /// Show buses whose time is up to this many minutes in the past.
    pub minutes_before: u32,
    /// Show buses whose time is up to this many minutes in the future.
    pub minutes_after: u32,
}

impl<'a> Query<'a> {
    /// A query with OneBusAway's default window (5 minutes before, 35 after).
    pub fn new(stop_id: &'a str, now: i64) -> Self {
        Query {
            stop_id,
            now,
            minutes_before: 5,
            minutes_after: 35,
        }
    }
}

/// Whether the rider-facing time is the arrival or the departure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeKind {
    Arrival,
    Departure,
}

/// The state of this visit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrivalStatus {
    /// Running (on schedule or with a prediction).
    Scheduled,
    /// The whole trip is canceled.
    Canceled,
    /// The trip runs but skips this stop.
    Skipped,
}

/// One bus or train arriving at or departing from the stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrival<'a> {
    pub stop_id: &'a str,
    pub trip_id: &'a str,
    pub route_id: &'a str,
    /// `route_short_name`, falling back to `route_long_name`.
    pub route_name: &'a str,
    pub route_color: Option<&'a str>,
    pub route_text_color: Option<&'a str>,
    /// `stop_headsign` if present, else `trip_headsign`.
    pub headsign: &'a str,
    pub service_date: NaiveDate,
    pub stop_sequence: u32,
    pub scheduled_arrival: i64,
    pub scheduled_departure: i64,
    pub predicted_arrival: Option<i64>,
    pub predicted_departure: Option<i64>,
    pub vehicle_id: Option<&'a str>,
    /// How many stops away the vehicle is, when a vehicle position is known.
    pub stops_away: Option<u32>,
    pub status: ArrivalStatus,
    /// Which time riders care about: departure, except at a trip's last stop
    /// or where there is no pickup.
    pub kind: TimeKind,
    /// Set when the trip runs on a `frequencies.txt` headway.
    pub frequency: Option<ArrivalFrequency>,
}

/// How a frequency-based trip runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArrivalFrequency {
    pub headway_secs: u32,
    /// True when instances run exactly every headway (`exact_times = 1`).
    /// Otherwise the scheduled time is an estimate, and riders should see
    /// "every N min" rather than a clock time.
    pub exact_times: bool,
    /// For an exact instance, when it leaves its first stop (seconds since
    /// the start of the service day); otherwise the window's start.
    pub start_secs: u32,
}

impl Arrival<'_> {
    /// Scheduled time of the rider-facing event.
    pub fn scheduled_time(&self) -> i64 {
        match self.kind {
            TimeKind::Arrival => self.scheduled_arrival,
            TimeKind::Departure => self.scheduled_departure,
        }
    }

    /// Predicted time of the rider-facing event, if real-time data exists.
    pub fn predicted_time(&self) -> Option<i64> {
        match self.kind {
            TimeKind::Arrival => self.predicted_arrival,
            TimeKind::Departure => self.predicted_departure,
        }
    }

    /// Predicted time if known, else scheduled.
    pub fn effective_time(&self) -> i64 {
        self.predicted_time().unwrap_or(self.scheduled_time())
    }

    /// True when the time comes from real-time data.
    pub fn is_predicted(&self) -> bool {
        self.predicted_time().is_some()
    }

    /// True when the time is only an estimate: headway-based service with
    /// no prediction.
    pub fn is_estimate(&self) -> bool {
        self.frequency.is_some_and(|f| !f.exact_times) && !self.is_predicted()
    }

    /// Seconds late (positive) or early (negative), when predicted.
    pub fn deviation_secs(&self) -> Option<i64> {
        self.predicted_time()
            .map(|p| seconds_between(p, self.scheduled_time()))
    }

    /// Whole minutes from `now` until the effective time, rounded to nearest.
    pub fn minutes_away(&self, now: i64) -> i64 {
        minutes_between(self.effective_time(), now)
    }

    /// Whether the bus runs as scheduled, early or late: what the CLI's board
    /// and the apps say next to the time, each in its own words.
    pub fn punctuality(&self) -> Punctuality {
        match self.status {
            ArrivalStatus::Canceled => return Punctuality::Canceled,
            ArrivalStatus::Skipped => return Punctuality::Skipped,
            ArrivalStatus::Scheduled => {}
        }
        match self.deviation_secs().map(round_minutes) {
            None => match self.frequency {
                // Headway-based service: the time is only an estimate. A
                // headway under half a minute still reads "every 1 min".
                Some(f) if self.is_estimate() => Punctuality::Frequent {
                    every_minutes: round_minutes(f.headway_secs.into()).max(1),
                },
                _ => Punctuality::Scheduled,
            },
            Some(0) => Punctuality::OnTime,
            Some(m) if m > 0 => Punctuality::Late { minutes: m },
            Some(m) => Punctuality::Early { minutes: -m },
        }
    }
}

/// An arrival's [`punctuality`](Arrival::punctuality). Minutes are whole and
/// rounded to the nearest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Punctuality {
    Canceled,
    /// The bus won't stop here.
    Skipped,
    /// Headway-based service with no prediction: about every so often.
    Frequent {
        every_minutes: i64,
    },
    /// No prediction: the schedule's time.
    Scheduled,
    OnTime,
    Late {
        minutes: i64,
    },
    Early {
        minutes: i64,
    },
}

/// Arrivals at each of the index's stops, in index order: what a board for
/// the configured stops shows.
pub fn for_stops<'a>(
    index: &'a Index,
    rt: &'a Realtime,
    now: i64,
    minutes_before: u32,
    minutes_after: u32,
) -> Vec<Vec<Arrival<'a>>> {
    index
        .stops
        .iter()
        .map(|stop| {
            let query = Query {
                stop_id: &stop.id,
                now,
                minutes_before,
                minutes_after,
            };
            arrivals(index, rt, &query)
        })
        .collect()
}

/// Arrivals and departures at `query.stop_id`, sorted by effective time.
pub fn arrivals<'a>(index: &'a Index, rt: &'a Realtime, query: &Query<'_>) -> Vec<Arrival<'a>> {
    let Some(stop) = index.stop_index(query.stop_id) else {
        return Vec::new();
    };
    let now = query.now;
    let show_from = now - i64::from(query.minutes_before) * 60;
    let show_to = now + i64::from(query.minutes_after) * 60;
    let consider_from = show_from - BEFORE_PADDING_SECS;
    let consider_to = show_to + AFTER_PADDING_SECS;

    // 1. Scheduled candidates on every service date that could reach `now`:
    //    today, tomorrow (for early trips), and as many days back as the
    //    longest GTFS time (e.g. 25:30:00 reaches into the next day).
    let today = local_date(now, index.timezone);
    let days_back = i64::from(index.max_secs() / 86_400);
    let mut candidates: Vec<Arrival<'a>> = Vec::new();
    for offset in -days_back..=1 {
        let date = today + Duration::days(offset);
        let day_start = service_day_start(date, index.timezone);
        for st in index.stop_times_for(stop) {
            let trip = &index.trips[st.trip as usize];
            if !is_active(&index.services[usize::from(trip.service)], date) {
                continue;
            }
            let a = scheduled(index, st, date, day_start);
            let freqs = index.frequencies_for(st.trip);
            if freqs.is_empty() {
                if (consider_from..=consider_to).contains(&a.scheduled_time()) {
                    candidates.push(a);
                }
                continue;
            }
            let window = consider_from..=consider_to;
            let first_dep = index.trip_start_secs(st.trip).unwrap_or(st.departure_secs);
            for f in freqs {
                if f.exact_times {
                    expand_exact(&a, f, first_dep, day_start, &window, &mut candidates);
                } else if let Some(e) = headway_estimate(&a, f, day_start, now, &window) {
                    candidates.push(e);
                }
            }
        }
    }

    // 2. Attach real-time data. Like OneBusAway, a bus that already left
    //    stays listed while it is inside the "before" window.
    let mut out: Vec<Arrival<'a>> = Vec::with_capacity(candidates.len());
    for i in 0..candidates.len() {
        let mut a = candidates[i].clone();
        if let Some(vp) = find_rt(&rt.vehicles, &candidates, i, now, |v| {
            (&v.trip_id, v.start_date, v.start_time)
        }) {
            a.stops_away = vp
                .current_stop_sequence
                .and_then(|seq| a.stop_sequence.checked_sub(seq));
            a.vehicle_id = vp.vehicle_id.as_deref();
        }
        if let Some(tu) = find_rt(&rt.trip_updates, &candidates, i, now, |t| {
            (&t.trip_id, t.start_date, t.start_time)
        }) {
            apply_trip_update(index, &mut a, tu, now);
        }
        // 3. Keep what falls in the display window.
        if (show_from..=show_to).contains(&a.effective_time()) {
            out.push(a);
        }
    }

    // 4. Trips the agency runs on top of its schedule: only the feed knows
    //    them, so each is listed at the time it predicts.
    for (i, tu) in rt.trip_updates.iter().enumerate() {
        // Like a scheduled trip, one that's in two feeds (or twice in one)
        // is listed once, from its first record.
        let repeated = tu.extra.is_some()
            && rt.trip_updates[..i]
                .iter()
                .any(|p| p.extra.is_some() && p.instance() == tu.instance());
        if !repeated {
            extra_arrivals(index, stop, tu, now, &(show_from..=show_to), &mut out);
        }
    }

    out.sort_by_key(|a| (a.effective_time(), a.trip_id));
    out
}

impl Realtime {
    /// Decodes a GTFS-RT feed for `index`: keeps only trips that serve our
    /// stops, and of each trip's stop time updates only the ones the arrivals
    /// engine reads for our stops. A feed typically lists every remaining stop
    /// of a trip, so this keeps ~3 updates of ~30.
    pub fn decode_feed_for(&mut self, src: impl ByteSource, index: &Index) -> Result<(), Error> {
        self.decode_feed_with(
            src,
            |trip| wanted(trip, index),
            |tu| retain_relevant_updates(tu, index),
        )
    }

    /// [`decode_feed_for`](Self::decode_feed_for), dropping `prev`'s
    /// records as they're replaced: see
    /// [`decode_feed_superseding`](Self::decode_feed_superseding).
    pub fn decode_feed_for_superseding(
        &mut self,
        src: impl ByteSource,
        index: &Index,
        prev: &mut Realtime,
    ) -> Result<(), Error> {
        self.decode_feed_superseding(
            src,
            |trip| wanted(trip, index),
            |tu| retain_relevant_updates(tu, index),
            prev,
        )
    }
}

/// The stop time updates the engine reads for one visit, as indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Relevant {
    /// The update for this visit: matched by stop_sequence, or by stop_id for
    /// updates without a sequence.
    ours: Option<usize>,
    /// The latest earlier non-skipped update (the last one, if several share
    /// that sequence).
    earlier: Option<usize>,
    /// The first later non-skipped update.
    later: Option<usize>,
}

/// The single source of the engine's update-selection rules, shared by
/// [`apply_trip_update`] and [`retain_relevant_updates`] so they can't drift.
fn relevant_updates(updates: &[StopTimeUpdate], stop_sequence: u32, stop_id: &str) -> Relevant {
    let ours = updates.iter().position(|u| match u.stop_sequence {
        Some(seq) => seq == stop_sequence,
        None => u.stop_id.as_deref() == Some(stop_id),
    });
    let usable = |(_, u): &(usize, &StopTimeUpdate)| u.relationship != StopRelationship::Skipped;
    let seq = |(_, u): &(usize, &StopTimeUpdate)| u.stop_sequence;
    let earlier = updates
        .iter()
        .enumerate()
        .filter(|(_, u)| u.stop_sequence.is_some_and(|s| s < stop_sequence))
        .filter(usable)
        .max_by_key(seq)
        .map(|(i, _)| i);
    let later = updates
        .iter()
        .enumerate()
        .filter(|(_, u)| u.stop_sequence.is_some_and(|s| s > stop_sequence))
        .filter(usable)
        .min_by_key(seq)
        .map(|(i, _)| i);
    Relevant {
        ours,
        earlier,
        later,
    }
}

/// True if the feed's records for `trip` are worth decoding for `index`:
/// a trip serving our stops, or a trip update for one run on top of the
/// schedule on a route that does (no vehicle position is matched to such a
/// trip, so its vehicle isn't kept).
fn wanted(trip: &TripRef<'_>, index: &Index) -> bool {
    let Some(trip_id) = trip.trip_id.filter(|id| !id.is_empty()) else {
        return false;
    };
    let ours = |id| {
        index
            .routes
            .binary_search_by(|r| r.id.as_str().cmp(id))
            .is_ok()
    };
    index.trip_index(trip_id).is_some()
        || (!trip.vehicle && trip.relationship.is_extra() && trip.route_id.is_some_and(ours))
}

/// True if `tu` is too old at `now` to predict from.
fn is_stale(tu: &TripUpdate, now: i64) -> bool {
    tu.timestamp
        .is_some_and(|ts| seconds_between(now, ts) > STALE_PREDICTION_SECS)
}

/// Drops stop time updates that can't affect any of our stops' arrivals:
/// everything [`relevant_updates`] doesn't select for one of the trip's
/// visits to our stops, and the stop IDs the engine doesn't read. Of a trip
/// run on top of the schedule, keeps the updates [`extra_visit`] can list.
/// False if nothing of `tu` is worth keeping.
fn retain_relevant_updates(tu: &mut TripUpdate, index: &Index) -> bool {
    let trip = index.trip_index(&tu.trip_id);
    if trip.is_none() {
        let extra = tu.extra.as_deref();
        // Where the trip ends, nobody boards: it only arrives there. A
        // feed lists a trip's stops through to its last; one that leaves
        // its last listed stop later than it arrives is going on.
        if let Some((last, earlier)) = tu.stop_time_updates.split_last_mut() {
            // It leaves every stop before that: a feed that gives only
            // when it arrives there means when it leaves, too.
            for u in earlier {
                if u.departure.and_then(|e| e.time).is_none() {
                    u.departure = u.arrival.filter(|e| e.time.is_some());
                }
            }
            let arrival = last.arrival.and_then(|e| e.time);
            let departure = last.departure.and_then(|e| e.time);
            if !arrival.zip(departure).is_some_and(|(a, d)| d > a) {
                last.arrival = arrival.or(departure).map(|time| StopTimeEvent {
                    delay: None,
                    time: Some(time),
                });
                last.departure = None;
            }
        }
        tu.stop_time_updates.retain(|u| {
            let stop = u.stop_id.as_deref().and_then(|id| index.stop_index(id));
            stop.zip(extra)
                .is_some_and(|(stop, extra)| extra_visit(index, stop, extra, u).is_some())
        });
        tu.stop_time_updates.shrink_to_fit();
        return !tu.stop_time_updates.is_empty();
    }
    // In the schedule: that's where its route and headsign are.
    tu.extra = None;
    let mut keep = alloc::vec![false; tu.stop_time_updates.len()];
    for st in index.stop_times.iter().filter(|st| Some(st.trip) == trip) {
        let stop_id = &index.stops[usize::from(st.stop)].id;
        let r = relevant_updates(&tu.stop_time_updates, st.stop_sequence, stop_id);
        for i in [r.ours, r.earlier, r.later].into_iter().flatten() {
            keep[i] = true;
        }
    }
    let mut keep = keep.into_iter();
    tu.stop_time_updates
        .retain(|_| keep.next().unwrap_or(false));
    tu.stop_time_updates.shrink_to_fit();
    // An update with a sequence is matched by it, never by its stop ID. The
    // trip's vehicle ID stays: `apply_trip_update` falls back to it when
    // there's no vehicle position.
    for u in &mut tu.stop_time_updates {
        if u.stop_sequence.is_some() {
            u.stop_id = None;
        }
    }
    true
}

/// An extra trip's visit to `stop`, if `update` is one that can be listed:
/// a scheduled visit there by the same route (in the same direction, if
/// there is one), for the route's name and a headsign, and when the update
/// says the trip arrives and departs. `None` unless the update gives a time
/// and the trip's route serves the stop, so a board that lists only some of
/// a stop's routes gains none.
fn extra_visit<'a>(
    index: &'a Index,
    stop: u32,
    extra: &ExtraTrip,
    update: &StopTimeUpdate,
) -> Option<(&'a StopTime, i64, i64)> {
    if matches!(
        update.relationship,
        StopRelationship::Skipped | StopRelationship::NoData
    ) {
        return None;
    }
    let arrival = update.arrival.and_then(|e| e.time);
    let departure = update.departure.and_then(|e| e.time);
    let (arrival, departure) = (arrival.or(departure)?, departure.or(arrival)?);
    let route = index
        .routes
        .binary_search_by(|r| r.id.as_str().cmp(&extra.route_id))
        .ok()?;
    let trip_of = |st: &StopTime| &index.trips[st.trip as usize];
    let like = index
        .stop_times_for(stop)
        .iter()
        .filter(|st| usize::from(trip_of(st).route) == route)
        // The first in the trip's direction, else the first.
        .min_by_key(|st| trip_of(st).direction_id != extra.direction_id)?;
    Some((like, arrival, departure))
}

/// Adds the visits to `stop`, within `shown`, of `tu` if it is for a trip
/// run on top of the schedule.
fn extra_arrivals<'a>(
    index: &'a Index,
    stop: u32,
    tu: &'a TripUpdate,
    now: i64,
    shown: &RangeInclusive<i64>,
    out: &mut Vec<Arrival<'a>>,
) {
    let Some(extra) = tu.extra.as_deref() else {
        return;
    };
    // A feed decoded without an index's pruning may say "extra" of a trip
    // the schedule has.
    if is_stale(tu, now) || index.trip_index(&tu.trip_id).is_some() {
        return;
    }
    let stop_id = index.stops[stop as usize].id.as_str();
    for u in &tu.stop_time_updates {
        if u.stop_id.as_deref() != Some(stop_id) {
            continue;
        }
        let Some((like, arrival, departure)) = extra_visit(index, stop, extra, u) else {
            continue;
        };
        let date = tu
            .start_date
            .unwrap_or_else(|| local_date(departure, index.timezone));
        let like = scheduled(index, like, date, 0);
        let a = Arrival {
            trip_id: &tu.trip_id,
            headsign: extra.headsign.as_deref().unwrap_or(like.headsign),
            stop_sequence: u.stop_sequence.unwrap_or(0),
            // There is no schedule: the feed's time is the only one.
            scheduled_arrival: arrival,
            scheduled_departure: departure,
            predicted_arrival: Some(arrival),
            predicted_departure: Some(departure),
            vehicle_id: tu.vehicle_id.as_deref(),
            kind: if u.departure.is_some_and(|e| e.time.is_some()) {
                TimeKind::Departure
            } else {
                TimeKind::Arrival
            },
            ..like
        };
        if shown.contains(&a.effective_time()) {
            out.push(a);
        }
    }
}

/// True if `service` runs on `date`.
fn is_active(service: &Service, date: NaiveDate) -> bool {
    if service.removed.contains(&date) {
        return false;
    }
    if service.added.contains(&date) {
        return true;
    }
    let in_range = service.start_date.is_some_and(|s| s <= date)
        && service.end_date.is_some_and(|e| date <= e);
    let weekday_bit = 1u8 << date.weekday().num_days_from_monday();
    in_range && service.weekdays & weekday_bit != 0
}

fn scheduled<'a>(
    index: &'a Index,
    st: &'a StopTime,
    date: NaiveDate,
    day_start: i64,
) -> Arrival<'a> {
    let trip = &index.trips[st.trip as usize];
    let route = &index.routes[usize::from(trip.route)];
    let kind = if st.has(StopTime::LAST_STOP) || st.has(StopTime::NO_PICKUP) {
        TimeKind::Arrival
    } else {
        TimeKind::Departure
    };
    Arrival {
        stop_id: &index.stops[usize::from(st.stop)].id,
        trip_id: index.str(trip.id),
        route_id: &route.id,
        route_name: route.display_name(),
        route_color: route.color.as_deref(),
        route_text_color: route.text_color.as_deref(),
        headsign: index.headsign(st),
        service_date: date,
        stop_sequence: st.stop_sequence,
        scheduled_arrival: day_start + i64::from(st.arrival_secs),
        scheduled_departure: day_start + i64::from(st.departure_secs),
        predicted_arrival: None,
        predicted_departure: None,
        vehicle_id: None,
        stops_away: None,
        status: ArrivalStatus::Scheduled,
        kind,
        frequency: None,
    }
}

/// Instances of an `exact_times = 1` frequency window, from the template
/// visit `a` (whose trip first departs at `first_dep`), within `window`.
fn expand_exact<'a>(
    a: &Arrival<'a>,
    f: &Frequency,
    first_dep: u32,
    day_start: i64,
    window: &RangeInclusive<i64>,
    out: &mut Vec<Arrival<'a>>,
) {
    let headway = i64::from(f.headway_secs);
    // Instance k starts at f.start + k * headway; skip straight to the first
    // one that can reach the window.
    let offset = a.scheduled_time() - day_start - i64::from(first_dep);
    let lowest = window.start() - day_start - offset - i64::from(f.start_secs);
    let mut start = i64::from(f.start_secs) + (lowest.max(0) + headway - 1) / headway * headway;
    while start < i64::from(f.end_secs) {
        let shift = start - i64::from(first_dep);
        let mut inst = a.clone();
        inst.scheduled_arrival += shift;
        inst.scheduled_departure += shift;
        if inst.scheduled_time() > *window.end() {
            break;
        }
        inst.frequency = Some(ArrivalFrequency {
            headway_secs: f.headway_secs,
            exact_times: true,
            start_secs: start as u32,
        });
        if window.contains(&inst.scheduled_time()) {
            out.push(inst);
        }
        start += headway;
    }
}

/// The single entry OneBusAway lists for an `exact_times = 0` window that
/// overlaps `window`: half a headway from now, clamped to the window's
/// start and end (`ArrivalAndDepartureServiceImpl.getScheduledTime`).
///
/// Like OneBusAway, the clamp uses the trip-level window (times at the first
/// stop) even at downstream stops, without adding the running time to this
/// stop. That looks like an OneBusAway quirk, but parity comes first.
fn headway_estimate<'a>(
    a: &Arrival<'a>,
    f: &Frequency,
    day_start: i64,
    now: i64,
    window: &RangeInclusive<i64>,
) -> Option<Arrival<'a>> {
    let (from, to) = (
        day_start + i64::from(f.start_secs),
        day_start + i64::from(f.end_secs),
    );
    if to < from || to < *window.start() || *window.end() < from {
        return None;
    }
    let dep = (now + i64::from(f.headway_secs) / 2).clamp(from, to);
    let mut e = a.clone();
    e.scheduled_arrival = dep - (a.scheduled_departure - a.scheduled_arrival);
    e.scheduled_departure = dep;
    e.frequency = Some(ArrivalFrequency {
        headway_secs: f.headway_secs,
        exact_times: false,
        start_secs: f.start_secs,
    });
    Some(e)
}

/// Finds the real-time record for `candidates[i]`, matching on trip_id,
/// start_date and, for an exact frequency instance, start_time. A record
/// that leaves out the date or start time applies to the matching instance
/// scheduled closest to `now`.
fn find_rt<'r, T>(
    records: &'r [T],
    candidates: &[Arrival<'_>],
    i: usize,
    now: i64,
    key: impl Fn(&T) -> (&str, Option<NaiveDate>, Option<u32>),
) -> Option<&'r T> {
    let a = &candidates[i];
    let dist = |c: &Arrival<'_>| seconds_apart(c.scheduled_time(), now);
    let instance = |c: &Arrival<'_>| (c.service_date, c.frequency.map(|f| f.start_secs));
    records.iter().find(|r| {
        let (trip_id, start_date, start_time) = key(r);
        if trip_id != a.trip_id {
            return false;
        }
        let fits = |c: &Arrival<'_>| {
            start_date.is_none_or(|d| d == c.service_date)
                && match (start_time, c.frequency) {
                    (Some(t), Some(f)) if f.exact_times => t == f.start_secs,
                    _ => true,
                }
        };
        // Ties (now exactly between two instances) go to the earlier
        // instance, so one record never applies to both.
        let rank = |c: &Arrival<'_>| (dist(c), instance(c));
        fits(a)
            && !candidates.iter().any(|c| {
                c.trip_id == a.trip_id && instance(c) != instance(a) && fits(c) && rank(c) < rank(a)
            })
    })
}

fn apply_trip_update<'a>(index: &Index, a: &mut Arrival<'a>, tu: &'a TripUpdate, now: i64) {
    if a.vehicle_id.is_none() {
        a.vehicle_id = tu.vehicle_id.as_deref();
    }
    if tu.relationship == TripRelationship::Canceled {
        a.status = ArrivalStatus::Canceled;
        return;
    }
    if is_stale(tu, now) {
        return;
    }

    let updates = &tu.stop_time_updates;
    let r = relevant_updates(updates, a.stop_sequence, a.stop_id);

    if let Some(u) = r.ours.map(|i| &updates[i]) {
        match u.relationship {
            StopRelationship::Skipped => a.status = ArrivalStatus::Skipped,
            StopRelationship::NoData => {}
            _ => {
                let arr = event_delay(u.arrival, Some(a.scheduled_arrival));
                let dep = event_delay(u.departure, Some(a.scheduled_departure));
                if let Some(arr) = arr.or(dep) {
                    a.predicted_arrival = Some(a.scheduled_arrival.saturating_add(arr));
                }
                if let Some(dep) = dep.or(arr) {
                    a.predicted_departure = Some(a.scheduled_departure.saturating_add(dep));
                }
            }
        }
        return;
    }

    // Propagate from the latest earlier stop. A NO_DATA update there means we
    // know nothing; a SKIPPED one carries no delay, so look further back.
    // Like OneBusAway, an update's deviation prefers its departure, and an
    // absolute time is measured against that stop's own schedule.
    let schedule_of = scheduled_elsewhere(index, a);
    let delay_of = |u: &StopTimeUpdate| match u.relationship {
        StopRelationship::NoData => None,
        _ => {
            let (arr, dep) = u.stop_sequence.and_then(&schedule_of).unzip();
            event_delay(u.departure, dep).or_else(|| event_delay(u.arrival, arr))
        }
    };
    let delay = match r.earlier {
        Some(i) => delay_of(&updates[i]),
        // Nothing at or before our stop. Feeds drop stops the bus has passed,
        // and OneBusAway then applies the vehicle's current deviation (the
        // first remaining update) to them, after any trip-level delay.
        None => tu
            .delay
            .map(i64::from)
            .or_else(|| r.later.and_then(|i| delay_of(&updates[i]))),
    };
    if let Some(delay) = delay {
        a.predicted_arrival = Some(a.scheduled_arrival.saturating_add(delay));
        a.predicted_departure = Some(a.scheduled_departure.saturating_add(delay));
    }
}

/// Absolute scheduled (arrival, departure) of `a`'s trip instance at another
/// stop_sequence, from the trip's whole schedule.
fn scheduled_elsewhere<'i>(
    index: &'i Index,
    a: &Arrival<'_>,
) -> impl Fn(u32) -> Option<(i64, i64)> + use<'i> {
    // The instance's offset from the stored schedule: the service day start
    // (and, for frequency trips, the instance's shift).
    let trip = index.trip_index(a.trip_id);
    let base = trip
        .and_then(|t| index.scheduled_at(t, a.stop_sequence))
        .map(|(_, dep)| a.scheduled_departure - i64::from(dep));
    move |seq| {
        let (arr, dep) = index.scheduled_at(trip?, seq)?;
        let base = base?;
        Some((base + i64::from(arr), base + i64::from(dep)))
    }
}

/// The delay an event implies: its absolute time minus `scheduled` (when
/// known), else its delay.
fn event_delay(ev: Option<StopTimeEvent>, scheduled: Option<i64>) -> Option<i64> {
    let ev = ev?;
    ev.time
        .zip(scheduled)
        .map(|(t, s)| seconds_between(t, s))
        .or(ev.delay.map(i64::from))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::build_index;
    use crate::realtime::{StopTimeUpdate, VehiclePosition};
    use crate::testutil::{feed, stop};
    use alloc::boxed::Box;
    use alloc::string::String;
    use alloc::vec;

    /// Midnight PST, Monday 2026-11-30: the service day start.
    const MON: i64 = 1_796_025_600;
    const H: i64 = 3600;
    const M: i64 = 60;

    fn index() -> Index {
        build_index(&mut feed(), &[stop("S1", &[])]).unwrap()
    }

    fn d(y: i32, m: u32, day: u32) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(y, m, day)
    }

    fn ids<'a>(a: &[Arrival<'a>]) -> Vec<&'a str> {
        a.iter().map(|x| x.trip_id).collect()
    }

    fn tu(trip: &str, stus: Vec<StopTimeUpdate>) -> TripUpdate {
        TripUpdate {
            trip_id: trip.into(),
            start_date: d(2026, 11, 30),
            timestamp: Some(MON + 8 * H),
            stop_time_updates: stus,
            ..Default::default()
        }
    }

    fn stu(seq: u32, delay: Option<i32>, time: Option<i64>) -> StopTimeUpdate {
        let ev = Some(StopTimeEvent { delay, time });
        StopTimeUpdate {
            stop_sequence: Some(seq),
            stop_id: None,
            arrival: ev,
            departure: ev,
            relationship: StopRelationship::Scheduled,
        }
    }

    fn with_rel(mut u: StopTimeUpdate, relationship: StopRelationship) -> StopTimeUpdate {
        u.relationship = relationship;
        u
    }

    fn rt(updates: Vec<TripUpdate>) -> Realtime {
        Realtime {
            trip_updates: updates,
            vehicles: vec![],
        }
    }

    fn at<'a>(ix: &'a Index, r: &'a Realtime, now: i64) -> Vec<Arrival<'a>> {
        arrivals(ix, r, &Query::new("S1", now))
    }

    fn find<'a, 'b>(a: &'b [Arrival<'a>], trip: &str) -> &'b Arrival<'a> {
        a.iter().find(|x| x.trip_id == trip).unwrap()
    }

    #[test]
    fn scheduled_arrivals_in_the_window_sorted_by_time() {
        let ix = index();
        let r = Realtime::default();
        let a = at(&ix, &r, MON + 8 * H);
        assert_eq!(ids(&a), vec!["T1", "T3"]);
        let t1 = &a[0];
        assert_eq!(t1.scheduled_departure, MON + 8 * H + 10 * M);
        assert_eq!(
            t1.service_date,
            NaiveDate::from_ymd_opt(2026, 11, 30).unwrap()
        );
        assert_eq!(t1.route_name, "1");
        assert_eq!(t1.route_color, Some("FDB71A"));
        assert_eq!(t1.headsign, "Downtown");
        assert_eq!(t1.status, ArrivalStatus::Scheduled);
        assert!(!t1.is_predicted());
        assert_eq!(t1.minutes_away(MON + 8 * H), 10);
    }

    #[test]
    fn window_honors_minutes_before_and_after() {
        let ix = index();
        let r = Realtime::default();
        // 08:14 → T1 (08:10) is 4 min ago, inside the 5-minute "before" window.
        assert_eq!(ids(&at(&ix, &r, MON + 8 * H + 14 * M)), vec!["T1", "T3"]);
        // 08:16 → T1 is 6 min ago and drops out.
        assert_eq!(ids(&at(&ix, &r, MON + 8 * H + 16 * M)), vec!["T3"]);
        let q = Query {
            minutes_after: 60,
            ..Query::new("S1", MON + 8 * H)
        };
        assert_eq!(ids(&arrivals(&ix, &r, &q)), vec!["T1", "T3", "T2"]);
    }

    #[test]
    fn calendar_exceptions_swap_service_on_holidays() {
        let ix = index();
        let r = Realtime::default();
        let thanksgiving = MON - 4 * 24 * H;
        assert_eq!(ids(&at(&ix, &r, thanksgiving + 8 * H)), Vec::<&str>::new());
        assert_eq!(ids(&at(&ix, &r, thanksgiving + 9 * H + 55 * M)), vec!["T4"]);
    }

    #[test]
    fn trips_past_midnight_belong_to_the_previous_service_day() {
        let ix = index();
        let r = Realtime::default();
        // Tuesday 00:55 → Monday's 25:05 trip.
        let a = at(&ix, &r, MON + 24 * H + 55 * M);
        assert_eq!(ids(&a), vec!["T5"]);
        assert_eq!(
            a[0].service_date,
            NaiveDate::from_ymd_opt(2026, 11, 30).unwrap()
        );
        assert_eq!(a[0].scheduled_arrival, MON + 25 * H + 5 * M);
        // Monday 00:55 → Sunday has no WK service, so nothing.
        assert!(at(&ix, &r, MON + 55 * M).is_empty());
    }

    #[test]
    fn rider_facing_time_kind() {
        let ix = index();
        let r = Realtime::default();
        let q = Query {
            minutes_after: 60,
            ..Query::new("S1", MON + 8 * H + 12 * M)
        };
        let a = arrivals(&ix, &r, &q);
        let t3 = find(&a, "T3");
        assert_eq!(t3.kind, TimeKind::Departure);
        assert_eq!(t3.scheduled_time(), MON + 8 * H + 15 * M);
        assert_eq!(find(&a, "T2").kind, TimeKind::Departure); // first stop
        let late = at(&ix, &r, MON + 24 * H + 55 * M);
        assert_eq!(late[0].kind, TimeKind::Arrival); // last stop
    }

    #[test]
    fn stop_headsign_and_long_name_fallbacks() {
        let ix = index();
        let r = Realtime::default();
        let a = at(&ix, &r, MON + 8 * H);
        let t3 = find(&a, "T3");
        assert_eq!(t3.headsign, "Galaxy via 1st");
        assert_eq!(t3.route_name, "Galaxy Express");
    }

    #[test]
    fn direct_stop_time_update_delay() {
        let ix = index();
        let r = rt(vec![tu("T1", vec![stu(2, Some(120), None)])]);
        let a = at(&ix, &r, MON + 8 * H);
        let t1 = find(&a, "T1");
        assert_eq!(t1.predicted_departure, Some(MON + 8 * H + 12 * M));
        assert_eq!(t1.predicted_arrival, Some(MON + 8 * H + 12 * M));
        assert_eq!(t1.deviation_secs(), Some(120));
        assert_eq!(t1.minutes_away(MON + 8 * H), 12);
    }

    #[test]
    fn absolute_time_wins_over_delay() {
        let ix = index();
        let r = rt(vec![tu(
            "T1",
            vec![stu(2, Some(120), Some(MON + 8 * H + 11 * M))],
        )]);
        let a = at(&ix, &r, MON + 8 * H);
        assert_eq!(
            find(&a, "T1").predicted_departure,
            Some(MON + 8 * H + 11 * M)
        );
    }

    #[test]
    fn matches_by_stop_id_when_sequence_is_absent() {
        let ix = index();
        let mut u = stu(0, Some(90), None);
        u.stop_sequence = None;
        u.stop_id = Some("S1".into());
        let r = rt(vec![tu("T1", vec![u])]);
        let a = at(&ix, &r, MON + 8 * H);
        assert_eq!(find(&a, "T1").deviation_secs(), Some(90));
    }

    #[test]
    fn delay_propagates_forward_from_an_earlier_stop() {
        let ix = index();
        let r = rt(vec![tu("T1", vec![stu(1, Some(300), None)])]);
        let a = at(&ix, &r, MON + 8 * H);
        assert_eq!(find(&a, "T1").deviation_secs(), Some(300));
    }

    fn time_only(seq: u32, arrival: Option<i64>, departure: Option<i64>) -> StopTimeUpdate {
        let ev = |time: Option<i64>| {
            time.map(|t| StopTimeEvent {
                delay: None,
                time: Some(t),
            })
        };
        StopTimeUpdate {
            arrival: ev(arrival),
            departure: ev(departure),
            ..stu(seq, None, None)
        }
    }

    #[test]
    fn time_only_updates_at_an_earlier_stop_carry_forward() {
        // Many agencies send absolute times without delays. T1 was due at S3
        // (sequence 1) at 08:00 and is predicted there at 08:03.
        let ix = index();
        let r = rt(vec![tu(
            "T1",
            vec![time_only(1, None, Some(MON + 8 * H + 3 * M))],
        )]);
        let a = at(&ix, &r, MON + 8 * H);
        assert_eq!(find(&a, "T1").deviation_secs(), Some(180));
        assert_eq!(
            find(&a, "T1").predicted_departure,
            Some(MON + 8 * H + 13 * M)
        );
    }

    #[test]
    fn time_only_updates_prefer_the_departure_like_oba() {
        // T3 at sequence 6 is scheduled 08:14 arrive, 08:15 depart. Our stop
        // is S2 (sequence 7): the departure deviation from S1 carries forward.
        let ix = build_index(&mut feed(), &[stop("S2", &[])]).unwrap();
        let r = rt(vec![tu(
            "T3",
            vec![time_only(
                6,
                Some(MON + 8 * H + 16 * M),
                Some(MON + 8 * H + 17 * M),
            )],
        )]);
        let a = arrivals(&ix, &r, &Query::new("S2", MON + 8 * H + 10 * M));
        assert_eq!(find(&a, "T3").deviation_secs(), Some(120));
        // With only an arrival, it is measured against the scheduled arrival.
        let r = rt(vec![tu(
            "T3",
            vec![time_only(6, Some(MON + 8 * H + 16 * M), None)],
        )]);
        let a = arrivals(&ix, &r, &Query::new("S2", MON + 8 * H + 10 * M));
        assert_eq!(find(&a, "T3").deviation_secs(), Some(120));
    }

    #[test]
    fn time_only_later_updates_apply_when_nothing_earlier_exists() {
        let ix = index();
        // T1's sequence 3 (S2) is scheduled 08:20 and predicted 08:24.
        let r = rt(vec![tu(
            "T1",
            vec![time_only(
                3,
                Some(MON + 8 * H + 24 * M),
                Some(MON + 8 * H + 24 * M),
            )],
        )]);
        let a = at(&ix, &r, MON + 8 * H);
        assert_eq!(find(&a, "T1").deviation_secs(), Some(240));
    }

    #[test]
    fn without_earlier_updates_the_first_later_one_applies_like_oba() {
        // Feeds such as King County Metro's drop stops the bus has passed.
        // OneBusAway then shows the passed stop with the vehicle's current
        // deviation, i.e. the first remaining update's delay.
        let ix = index();
        let r = rt(vec![tu("T1", vec![stu(3, Some(300), None)])]);
        let a = at(&ix, &r, MON + 8 * H);
        assert_eq!(find(&a, "T1").deviation_secs(), Some(300));
    }

    #[test]
    fn trip_level_delay_beats_a_later_stop_update() {
        let ix = index();
        let mut u = tu("T1", vec![stu(3, Some(300), None)]);
        u.delay = Some(60);
        let r = rt(vec![u]);
        let a = at(&ix, &r, MON + 8 * H);
        assert_eq!(find(&a, "T1").deviation_secs(), Some(60));
    }

    #[test]
    fn trip_level_delay_is_the_fallback() {
        let ix = index();
        let mut u = tu("T1", vec![]);
        u.delay = Some(-60);
        let r = rt(vec![u]);
        let a = at(&ix, &r, MON + 8 * H);
        assert_eq!(find(&a, "T1").deviation_secs(), Some(-60));
    }

    #[test]
    fn for_stops_lists_each_indexed_stop_in_order() {
        let ix = build_index(&mut feed(), &[stop("S2", &[]), stop("S1", &[])]).unwrap();
        let r = Realtime::default();
        let now = MON + 8 * H;
        let per_stop = for_stops(&ix, &r, now, 5, 35);
        assert_eq!(per_stop.len(), ix.stops.len());
        for (stop, list) in ix.stops.iter().zip(&per_stop) {
            assert_eq!(list, &arrivals(&ix, &r, &Query::new(&stop.id, now)));
        }
    }

    #[test]
    fn a_very_late_bus_stays_in_view() {
        let ix = index();
        // T1 was scheduled at 08:10 but is 40 minutes late; at 08:40 it is due in 10.
        let mut u = tu("T1", vec![stu(2, Some(40 * 60), None)]);
        u.timestamp = Some(MON + 8 * H + 39 * M);
        let r = rt(vec![u]);
        let a = at(&ix, &r, MON + 8 * H + 40 * M);
        assert_eq!(find(&a, "T1").minutes_away(MON + 8 * H + 40 * M), 10);
    }

    #[test]
    fn an_early_bus_enters_the_window_and_a_late_one_leaves_it() {
        let ix = index();
        // At 08:20 the window is 08:15–08:55. T2 (09:00) runs 10 minutes
        // early, into it; T3 (08:15) runs 45 minutes late, out of it.
        let now = MON + 8 * H + 20 * M;
        let fresh = |mut u: TripUpdate| {
            u.timestamp = Some(now);
            u
        };
        let r = rt(vec![
            fresh(tu("T2", vec![stu(1, Some(-10 * 60), None)])),
            fresh(tu("T3", vec![stu(6, Some(45 * 60), None)])),
        ]);
        let a = at(&ix, &r, now);
        assert_eq!(ids(&a), vec!["T2"]);
    }

    #[test]
    fn like_oba_a_trip_scheduled_over_30_minutes_before_the_window_is_not_considered() {
        let ix = index();
        // At 08:55 the window starts at 08:50, and OneBusAway looks back 30
        // minutes more, to 08:20. T1 (08:10) is 45 minutes late, due now,
        // but OneBusAway never considers it.
        let mut u = tu("T1", vec![stu(2, Some(45 * 60), None)]);
        u.timestamp = Some(MON + 8 * H + 54 * M);
        let r = rt(vec![u]);
        let a = at(&ix, &r, MON + 8 * H + 55 * M);
        assert!(!ids(&a).contains(&"T1"), "{:?}", ids(&a));
    }

    #[test]
    fn like_oba_a_trip_scheduled_over_10_minutes_after_the_window_is_not_considered() {
        let ix = index();
        // At 08:00 the window ends at 08:35, and OneBusAway looks ahead 10
        // minutes more, to 08:45. T2 (09:00) is 30 minutes early, due at
        // 08:30, but OneBusAway never considers it.
        let r = rt(vec![tu("T2", vec![stu(1, Some(-30 * 60), None)])]);
        let a = at(&ix, &r, MON + 8 * H);
        assert!(!ids(&a).contains(&"T2"), "{:?}", ids(&a));
    }

    #[test]
    fn canceled_trips_are_shown_as_canceled() {
        let ix = index();
        let mut u = tu("T1", vec![stu(2, Some(120), None)]);
        u.relationship = TripRelationship::Canceled;
        let r = rt(vec![u]);
        let a = at(&ix, &r, MON + 8 * H);
        let t1 = find(&a, "T1");
        assert_eq!(t1.status, ArrivalStatus::Canceled);
        assert!(!t1.is_predicted());
    }

    #[test]
    fn skipped_stops_are_shown_as_skipped() {
        let ix = index();
        let mut u = stu(2, None, None);
        u.relationship = StopRelationship::Skipped;
        let r = rt(vec![tu("T1", vec![stu(1, Some(60), None), u])]);
        let a = at(&ix, &r, MON + 8 * H);
        assert_eq!(find(&a, "T1").status, ArrivalStatus::Skipped);
    }

    #[test]
    fn no_data_means_no_prediction_and_blocks_propagation() {
        let ix = index();
        let mut at_stop = stu(2, Some(60), None);
        at_stop.relationship = StopRelationship::NoData;
        let mut earlier = stu(1, Some(60), None);
        earlier.relationship = StopRelationship::NoData;
        let r = rt(vec![tu("T1", vec![at_stop]), tu("T3", vec![earlier])]);
        let a = at(&ix, &r, MON + 8 * H);
        assert!(!find(&a, "T1").is_predicted());
        assert!(!find(&a, "T3").is_predicted());
    }

    fn extra(trip: &str, route: &str, stop: &str, time: i64) -> TripUpdate {
        let mut u = stu(4, None, Some(time));
        u.stop_id = Some(stop.into());
        TripUpdate {
            relationship: TripRelationship::New,
            extra: Some(Box::new(ExtraTrip {
                route_id: route.into(),
                direction_id: Some(0),
                headsign: None,
            })),
            ..tu(trip, vec![u])
        }
    }

    #[test]
    fn a_trip_added_on_top_of_the_schedule_is_listed_at_its_predicted_time() {
        let ix = index();
        let now = MON + 8 * H;
        let r = rt(vec![extra("X1", "R1", "S1", now + 6 * 60)]);
        let a = at(&ix, &r, now);
        let x = find(&a, "X1");
        // Its route's name and colour, and a headsign, are the schedule's.
        assert_eq!(
            (x.route_id, x.route_name, x.headsign),
            ("R1", "1", "Downtown")
        );
        assert_eq!(x.route_color, Some("FDB71A"));
        assert_eq!(x.effective_time(), now + 6 * 60);
        assert!(x.is_predicted());
        assert_eq!(x.kind, TimeKind::Departure);
        // In order with the scheduled buses: T1 leaves at 8:10.
        assert_eq!(ids(&a)[..2], ["X1", "T1"]);

        // The feed's own headsign wins; the older ADDED means the same.
        let mut named = extra("X1", "R2", "S1", now + 6 * 60);
        named.relationship = TripRelationship::Added;
        named.extra.as_mut().unwrap().headsign = Some("Stadium".into());
        let r = rt(vec![named]);
        let a = at(&ix, &r, now);
        let x = find(&a, "X1");
        assert_eq!((x.route_name, x.headsign), ("Galaxy Express", "Stadium"));
    }

    #[test]
    fn an_added_trip_only_arrives_at_its_last_stop() {
        let ix = index();
        let now = MON + 8 * H;
        let kind = |mut u: TripUpdate| {
            assert!(retain_relevant_updates(&mut u, &ix));
            let r = rt(vec![u]);
            find(&at(&ix, &r, now), "X1").kind
        };
        // The feed gives both times at every stop, the last included.
        assert_eq!(kind(extra("X1", "R1", "S1", now + 360)), TimeKind::Arrival);
        let mut goes_on = extra("X1", "R1", "S1", now + 360);
        let mut next = stu(5, None, Some(now + 600));
        next.stop_id = Some("S2".into());
        goes_on.stop_time_updates.push(next);
        assert_eq!(kind(goes_on), TimeKind::Departure);
        // A feed that gives only arrivals: it still leaves all but the last.
        let mut arrives = extra("X1", "R1", "S1", now + 360);
        let first = &mut arrives.stop_time_updates[0];
        first.arrival = first.departure.take();
        let mut next = stu(5, None, Some(now + 600));
        next.stop_id = Some("S2".into());
        arrives.stop_time_updates.push(next);
        assert_eq!(kind(arrives), TimeKind::Departure);
        // Only its next stops are listed, and it waits at the last of them.
        let mut waits = extra("X1", "R1", "S1", now + 360);
        waits.stop_time_updates[0].departure = Some(StopTimeEvent {
            delay: None,
            time: Some(now + 480),
        });
        assert_eq!(kind(waits), TimeKind::Departure);
    }

    #[test]
    fn an_added_trip_is_listed_only_where_and_when_it_can_be_trusted() {
        let ix = index();
        let now = MON + 8 * H;
        let listed = |u: TripUpdate| {
            let r = rt(vec![u]);
            ids(&at(&ix, &r, now)).contains(&"X1")
        };
        assert!(listed(extra("X1", "R1", "S1", now + 6 * 60)));
        // Another stop; a route that doesn't serve this one; outside the
        // window; a stale update.
        assert!(!listed(extra("X1", "R1", "S2", now + 6 * 60)));
        assert!(!listed(extra("X1", "R9", "S1", now + 6 * 60)));
        assert!(!listed(extra("X1", "R1", "S1", now + 5 * H)));
        let mut stale = extra("X1", "R1", "S1", now + 6 * 60);
        stale.timestamp = Some(now - STALE_PREDICTION_SECS - 1);
        assert!(!listed(stale));
        // It skips the stop, or says only how late it is (than what?).
        let mut skips = extra("X1", "R1", "S1", now + 6 * 60);
        skips.stop_time_updates[0].relationship = StopRelationship::Skipped;
        assert!(!listed(skips));
        let mut delay_only = extra("X1", "R1", "S1", now + 6 * 60);
        delay_only.stop_time_updates[0] = StopTimeUpdate {
            stop_id: Some("S1".into()),
            ..stu(4, Some(60), None)
        };
        assert!(!listed(delay_only));
        // The schedule has the trip after all: it's listed once, from there.
        let r = rt(vec![extra("T1", "R1", "S1", now + 6 * 60)]);
        let a = at(&ix, &r, now);
        assert_eq!(ids(&a).iter().filter(|id| **id == "T1").count(), 1);
        // A board showing only route R2 at the stop doesn't gain an R1 trip.
        let only_r2 = build_index(&mut feed(), &[stop("S1", &["R2"])]).unwrap();
        let r = rt(vec![extra("X1", "R1", "S1", now + 6 * 60)]);
        assert!(!ids(&at(&only_r2, &r, now)).contains(&"X1"));
    }

    #[test]
    fn decoding_for_an_index_keeps_added_trips_that_call_at_its_stops() {
        use crate::testutil::rt as pb;
        let now = MON + 8 * H;
        let update = |stop: &str, time: i64| pb::StopTimeUpdate {
            stop_sequence: Some(3),
            stop_id: Some(stop.into()),
            arrival: Some(pb::StopTimeEvent {
                time: Some(time),
                ..Default::default()
            }),
            ..Default::default()
        };
        let entity =
            |trip: &str, route: Option<&str>, relationship: i32, stop: &str| pb::FeedEntity {
                id: trip.into(),
                trip_update: Some(pb::TripUpdate {
                    trip: Some(pb::TripDescriptor {
                        trip_id: Some(trip.into()),
                        start_date: Some("20261130".into()),
                        schedule_relationship: Some(relationship),
                        route_id: route.map(Into::into),
                        direction_id: Some(1),
                        ..Default::default()
                    }),
                    stop_time_update: vec![update("S9", now), update(stop, now + 300)],
                    ..Default::default()
                }),
                ..Default::default()
            };
        let feed = pb::encode(
            now as u64,
            vec![
                entity("NEW", Some("R2"), 8, "S1"),
                entity("ADDED", Some("R1"), 1, "S1"),
                // Elsewhere; of no known route; of no route; not extra.
                entity("ELSEWHERE", Some("R1"), 8, "S2"),
                entity("ODD-ROUTE", Some("R9"), 8, "S1"),
                entity("NO-ROUTE", None, 8, "S1"),
                entity("UNKNOWN", Some("R1"), 0, "S1"),
            ],
        );
        let ix = index();
        let mut r = Realtime::default();
        r.decode_feed_for(&feed[..], &ix).unwrap();
        let kept: Vec<_> = r.trip_updates.iter().map(|t| t.trip_id.as_str()).collect();
        assert_eq!(kept, ["NEW", "ADDED"]);
        // Only the stop that's ours is kept of each.
        assert!(
            r.trip_updates
                .iter()
                .all(|t| t.stop_time_updates.len() == 1)
        );
        let a = at(&ix, &r, now);
        let new = find(&a, "NEW");
        assert_eq!(
            (new.route_name, new.headsign),
            ("Galaxy Express", "Galaxy via 1st")
        );
        assert_eq!(
            (new.effective_time(), new.kind),
            (now + 300, TimeKind::Arrival)
        );
        assert!(ids(&a).contains(&"ADDED"));

        // A later poll replaces it.
        let mut next = Realtime::default();
        next.decode_feed_for_superseding(&feed[..], &ix, &mut r)
            .unwrap();
        assert!(r.trip_updates.is_empty());
        assert_eq!(next.trip_updates.len(), 2);

        // The same feed decoded twice lists each trip once.
        let mut twice = next.clone();
        twice.decode_feed_for(&feed[..], &ix).unwrap();
        let a = at(&ix, &twice, now);
        assert_eq!(ids(&a).iter().filter(|id| **id == "NEW").count(), 1);

        // A poll in which the trip no longer calls here replaces it too,
        // and its vehicle is never kept.
        let vehicle = pb::FeedEntity {
            id: "v".into(),
            vehicle: Some(pb::VehiclePosition {
                trip: Some(pb::TripDescriptor {
                    trip_id: Some("NEW".into()),
                    schedule_relationship: Some(8),
                    route_id: Some("R2".into()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let gone = pb::encode(
            now as u64,
            vec![entity("NEW", Some("R2"), 8, "S2"), vehicle],
        );
        let mut last = Realtime::default();
        last.decode_feed_for_superseding(&gone[..], &ix, &mut next)
            .unwrap();
        assert!(last.trip_updates.is_empty() && last.vehicles.is_empty());
        let left: Vec<_> = next.trip_updates.iter().map(|t| &t.trip_id).collect();
        assert_eq!(left, ["ADDED"]);
    }

    #[test]
    fn stale_predictions_are_ignored() {
        let ix = index();
        let mut u = tu("T1", vec![stu(2, Some(120), None)]);
        u.timestamp = Some(MON + 7 * H);
        let r = rt(vec![u]);
        let a = at(&ix, &r, MON + 8 * H);
        assert!(!find(&a, "T1").is_predicted());
    }

    #[test]
    fn stale_predictions_handle_extreme_timestamps_without_overflow() {
        for (now, ts, expected_stale) in [
            (MON + 8 * H, i64::MIN, true),
            (10_000, i64::MIN, true),
            (10_000, i64::MIN + 10_000, true),
            (0, i64::MIN, true),
            (i64::MAX, i64::MIN, true),
            (-10_000, i64::MAX, false),
            (i64::MIN, i64::MAX, false),
            (i64::MAX, i64::MAX - STALE_PREDICTION_SECS, false),
            (i64::MAX, i64::MAX - STALE_PREDICTION_SECS - 1, true),
            (i64::MIN + STALE_PREDICTION_SECS, i64::MIN, false),
            (i64::MIN + STALE_PREDICTION_SECS + 1, i64::MIN, true),
        ] {
            let mut u = tu("T1", vec![stu(2, Some(120), None)]);
            u.timestamp = Some(ts);
            assert_eq!(is_stale(&u, now), expected_stale, "({now}, {ts})");
        }

        // End-to-end through both scheduled and extra-trip paths: a corrupt
        // i64::MIN timestamp must neither panic in debug nor wrap to fresh in
        // release.
        let ix = index();
        let now = MON + 8 * H;
        for ts in [i64::MIN, i64::MIN + 10_000] {
            let mut scheduled = tu("T1", vec![stu(2, Some(120), None)]);
            scheduled.timestamp = Some(ts);
            let mut added = extra("X1", "R1", "S1", now + 6 * 60);
            added.timestamp = Some(ts);
            let r = rt(vec![scheduled, added]);
            let board = at(&ix, &r, now);
            assert!(!find(&board, "T1").is_predicted(), "scheduled ({ts})");
            assert!(!ids(&board).contains(&"X1"), "extra ({ts})");
        }
    }

    #[test]
    fn deviation_and_minutes_away_handle_extreme_timestamps_without_overflow() {
        let ix = index();
        let empty = Realtime::default();
        let template = at(&ix, &empty, MON + 8 * H)
            .into_iter()
            .find(|a| a.trip_id == "T1")
            .unwrap();

        for (sched, pred, expected_dev, expected_punctuality) in [
            (
                10_000,
                i64::MIN,
                i64::MIN,
                Punctuality::Early {
                    minutes: -(i64::MIN / 60),
                },
            ),
            (
                -10_000,
                i64::MAX,
                i64::MAX,
                Punctuality::Late {
                    minutes: i64::MAX / 60,
                },
            ),
            (
                i64::MIN,
                i64::MAX,
                i64::MAX,
                Punctuality::Late {
                    minutes: i64::MAX / 60,
                },
            ),
            (
                i64::MAX,
                i64::MIN,
                i64::MIN,
                Punctuality::Early {
                    minutes: -(i64::MIN / 60),
                },
            ),
            (
                i64::MAX - 90,
                i64::MAX,
                90,
                Punctuality::Late { minutes: 2 },
            ),
            (
                i64::MIN + 90,
                i64::MIN,
                -90,
                Punctuality::Early { minutes: 2 },
            ),
        ] {
            let mut a = template.clone();
            a.scheduled_arrival = sched;
            a.scheduled_departure = sched;
            a.predicted_arrival = Some(pred);
            a.predicted_departure = Some(pred);
            assert_eq!(a.deviation_secs(), Some(expected_dev), "({sched}, {pred})");
            assert_eq!(a.punctuality(), expected_punctuality, "({sched}, {pred})");
        }

        for (eff, now, expected_mins) in [
            (i64::MAX, i64::MIN, i64::MAX / 60),
            (i64::MIN, i64::MAX, i64::MIN / 60),
            (10_000, i64::MIN, i64::MAX / 60),
            (-10_000, i64::MAX, i64::MIN / 60),
            (i64::MAX, i64::MAX - 90, 2),
            (i64::MIN, i64::MIN + 90, -2),
        ] {
            let mut a = template.clone();
            a.predicted_arrival = Some(eff);
            a.predicted_departure = Some(eff);
            assert_eq!(a.minutes_away(now), expected_mins, "({eff}, {now})");
        }

        // Extreme StopTimeEvent.time values must not panic in debug or wrap in
        // release in event_delay / apply_trip_update (direct or propagated).
        for (seq, ts, expect_positive) in [
            (2, i64::MIN, false),
            (2, i64::MAX, true),
            (1, i64::MIN, false),
            (1, i64::MAX, true),
        ] {
            let update = tu("T1", vec![stu(seq, None, Some(ts))]);
            let mut a = template.clone();
            apply_trip_update(&ix, &mut a, &update, MON + 8 * H);
            let predicted = a.predicted_time().expect("prediction should be set");
            if expect_positive {
                assert_eq!(predicted, i64::MAX, "seq {seq}, ts {ts}");
            } else {
                assert!(predicted < 0, "seq {seq}, ts {ts} wrapped to {predicted}");
            }

            let r = rt(vec![update]);
            let board = at(&ix, &r, MON + 8 * H);
            assert!(!ids(&board).contains(&"T1"), "seq {seq}, ts {ts}");
        }
    }

    #[test]
    fn find_rt_handles_extreme_timestamps_without_overflow() {
        let ix = index();
        let empty = Realtime::default();
        let base = at(&ix, &empty, MON + 8 * H)
            .into_iter()
            .find(|a| a.trip_id == "T1")
            .unwrap();
        let mut undated = tu("T1", vec![]);
        undated.start_date = None;
        let records = [undated];

        for (first_time, second_time, now, expected_index) in [
            (i64::MIN, 10_000, 0, 1),
            (i64::MAX, -10_000, 0, 1),
            (i64::MIN, i64::MAX, i64::MIN + 10, 0),
            (i64::MIN, i64::MAX, i64::MAX - 10, 1),
            (i64::MIN, i64::MIN + 10_000, 10_000, 1),
            (i64::MAX - 10_000, i64::MAX, -10_000, 0),
        ] {
            let mut c0 = base.clone();
            c0.service_date = d(2026, 11, 29).unwrap();
            c0.scheduled_arrival = first_time;
            c0.scheduled_departure = first_time;

            let mut c1 = base.clone();
            c1.service_date = d(2026, 11, 30).unwrap();
            c1.scheduled_arrival = second_time;
            c1.scheduled_departure = second_time;

            let candidates = [c0, c1];
            fn key(t: &TripUpdate) -> (&str, Option<NaiveDate>, Option<u32>) {
                (&t.trip_id, t.start_date, t.start_time)
            }
            let m0 = find_rt(&records, &candidates, 0, now, key).is_some();
            let m1 = find_rt(&records, &candidates, 1, now, key).is_some();
            assert_eq!(
                (m0, m1),
                (expected_index == 0, expected_index == 1),
                "({first_time}, {second_time}, {now})"
            );
        }
    }

    #[test]
    fn start_date_selects_the_service_day() {
        let ix = index();
        let mut wrong_day = tu("T1", vec![stu(2, Some(120), None)]);
        wrong_day.start_date = d(2026, 11, 27);
        let r = rt(vec![wrong_day]);
        assert!(!find(&at(&ix, &r, MON + 8 * H), "T1").is_predicted());

        let mut undated = tu("T1", vec![stu(2, Some(120), None)]);
        undated.start_date = None;
        let r = rt(vec![undated]);
        assert!(find(&at(&ix, &r, MON + 8 * H), "T1").is_predicted());
    }

    #[test]
    fn departed_buses_stay_in_the_before_window_like_oba() {
        let ix = index();
        let mut u = tu("T1", vec![stu(3, Some(120), None)]);
        u.timestamp = Some(MON + 8 * H + 13 * M);
        let r = Realtime {
            trip_updates: vec![u],
            vehicles: vec![VehiclePosition {
                trip_id: "T1".into(),
                start_date: d(2026, 11, 30),
                current_stop_sequence: Some(3),
                ..Default::default()
            }],
        };
        // T1 left S1 at 08:12 (2 min late); at 08:14 it's 2 minutes ago.
        let a = at(&ix, &r, MON + 8 * H + 14 * M);
        let t1 = find(&a, "T1");
        assert_eq!(t1.minutes_away(MON + 8 * H + 14 * M), -2);
        assert_eq!(t1.stops_away, None);
    }

    #[test]
    fn vehicle_positions_count_stops_away() {
        let ix = index();
        let vp = |trip: &str, seq: u32| VehiclePosition {
            trip_id: trip.into(),
            start_date: d(2026, 11, 30),
            start_time: None,
            vehicle_id: Some(String::from("4326")),
            current_stop_sequence: Some(seq),
            stop_id: None,
            timestamp: Some(MON + 8 * H),
        };
        let r = Realtime {
            trip_updates: vec![tu("T3", vec![stu(5, Some(60), None)])],
            vehicles: vec![vp("T1", 3), vp("T3", 5)],
        };
        let a = at(&ix, &r, MON + 8 * H);
        assert_eq!(ids(&a), vec!["T1", "T3"]);
        let t3 = find(&a, "T3");
        assert_eq!(t3.stops_away, Some(1));
        assert_eq!(t3.vehicle_id, Some("4326"));
        assert_eq!(find(&a, "T1").stops_away, None);
    }

    fn seqs(tu: &TripUpdate) -> Vec<Option<u32>> {
        tu.stop_time_updates
            .iter()
            .map(|u| u.stop_sequence)
            .collect()
    }

    #[test]
    fn pruning_keeps_only_updates_the_engine_reads() {
        let ix = index(); // T1 visits S1 at sequence 2 of 3.
        let mut u = tu("T1", (1..=9).map(|s| stu(s, Some(60), None)).collect());
        retain_relevant_updates(&mut u, &ix);
        assert_eq!(seqs(&u), vec![Some(1), Some(2), Some(3)]);

        // Skipped neighbours don't count; the next usable ones are kept.
        let skipped = |seq| with_rel(stu(seq, None, None), StopRelationship::Skipped);
        let mut u = tu(
            "T3",
            vec![
                stu(4, Some(60), None),
                skipped(5),
                skipped(7),
                stu(8, Some(60), None),
                stu(9, Some(60), None),
            ],
        );
        retain_relevant_updates(&mut u, &ix); // T3 visits S1 at sequence 6.
        assert_eq!(seqs(&u), vec![Some(4), Some(8)]);

        // A skip at our own stop is what the engine needs to see.
        let mut u = tu(
            "T1",
            vec![stu(1, Some(60), None), skipped(2), stu(3, Some(60), None)],
        );
        retain_relevant_updates(&mut u, &ix);
        assert_eq!(seqs(&u), vec![Some(1), Some(2), Some(3)]);
    }

    #[test]
    fn pruning_drops_stop_ids_the_engine_does_not_read() {
        // With a sequence, an update is matched by it, never by its stop
        // ID. The vehicle ID is kept: it's the fallback when there's no
        // vehicle position.
        let ix = index();
        let mut u = tu(
            "T1",
            vec![StopTimeUpdate {
                stop_id: Some("S1".into()),
                ..stu(1, Some(30), None)
            }],
        );
        u.vehicle_id = Some("7001".into());
        retain_relevant_updates(&mut u, &ix);
        assert_eq!(u.stop_time_updates.len(), 1);
        assert_eq!(u.stop_time_updates[0].stop_id, None);
        assert_eq!(u.vehicle_id.as_deref(), Some("7001"));
    }

    #[test]
    fn pruning_keeps_stop_id_only_updates_for_our_stops() {
        let ix = index();
        let by_id = |id: &str| StopTimeUpdate {
            stop_sequence: None,
            stop_id: Some(id.into()),
            ..stu(0, Some(30), None)
        };
        let mut u = tu("T1", vec![by_id("S3"), by_id("S1"), by_id("S2")]);
        retain_relevant_updates(&mut u, &ix);
        let ids: Vec<_> = u
            .stop_time_updates
            .iter()
            .map(|u| u.stop_id.as_deref())
            .collect();
        assert_eq!(ids, vec![Some("S1")]);
    }

    #[test]
    fn pruning_never_changes_arrivals() {
        let ix = build_index(&mut feed(), &[stop("S1", &[]), stop("S2", &[])]).unwrap();
        let skip = with_rel(stu(3, None, None), StopRelationship::Skipped);
        let no_data = with_rel(stu(1, Some(60), None), StopRelationship::NoData);
        let mut with_trip_delay = tu("T3", vec![stu(7, Some(400), None)]);
        with_trip_delay.delay = Some(-30);
        let updates = vec![
            tu(
                "T1",
                (1..=3)
                    .map(|s| stu(s, Some(60 * s as i32), Some(MON + 8 * H + s as i64 * 7 * M)))
                    .collect(),
            ),
            tu("T2", vec![no_data, stu(2, Some(-90), None)]),
            with_trip_delay,
            tu("T5", vec![stu(1, Some(120), None), skip]),
        ];
        let full = rt(updates.clone());
        let mut pruned = rt(updates);
        for u in &mut pruned.trip_updates {
            retain_relevant_updates(u, &ix);
        }
        for stop_id in ["S1", "S2"] {
            for minutes in (7 * 60..9 * 60).step_by(5).chain([24 * 60 + 55]) {
                let q = Query::new(stop_id, MON + minutes * M);
                assert_eq!(
                    arrivals(&ix, &full, &q),
                    arrivals(&ix, &pruned, &q),
                    "{stop_id} at {minutes} min"
                );
            }
        }
    }

    #[test]
    fn pruning_keeps_the_same_update_the_engine_reads_when_sequences_repeat() {
        let ix = index();
        // Two updates claim sequence 1; the engine carries the later one forward.
        let updates = vec![tu(
            "T1",
            vec![stu(1, Some(60), None), stu(1, Some(600), None)],
        )];
        let full = rt(updates.clone());
        let mut pruned = rt(updates);
        retain_relevant_updates(&mut pruned.trip_updates[0], &ix);
        let q = Query::new("S1", MON + 8 * H);
        assert_eq!(
            find(&arrivals(&ix, &full, &q), "T1").deviation_secs(),
            Some(600)
        );
        assert_eq!(arrivals(&ix, &full, &q), arrivals(&ix, &pruned, &q));
    }

    #[test]
    fn decode_feed_for_prunes_while_decoding() {
        use crate::testutil::rt as pb;
        let ix = index();
        let buf = pb::encode(
            1,
            vec![
                pb::trip_update_entity(
                    "a",
                    pb::TripUpdate {
                        trip: Some(pb::trip("T1", Some("20261130"))),
                        stop_time_update: (1..=30)
                            .map(|s| pb::stu(s, "X", Some(60), None))
                            .collect(),
                        ..Default::default()
                    },
                ),
                pb::trip_update_entity(
                    "b",
                    pb::TripUpdate {
                        trip: Some(pb::trip("not-ours", None)),
                        ..Default::default()
                    },
                ),
            ],
        );
        let mut r = Realtime::default();
        r.decode_feed_for(&buf[..], &ix).unwrap();
        assert_eq!(r.trip_updates.len(), 1);
        assert_eq!(seqs(&r.trip_updates[0]), vec![Some(1), Some(2), Some(3)]);
        // shrink_to_fit may leave a little slack, but not the original 30.
        assert!(r.trip_updates[0].stop_time_updates.capacity() < 30);
    }

    fn freq_index(frequencies: &'static [u8]) -> Index {
        let mut g = feed();
        g.0.insert("frequencies.txt", frequencies);
        build_index(&mut g, &[stop("S1", &[])]).unwrap()
    }

    fn sched_times(a: &[Arrival<'_>], trip: &str) -> Vec<i64> {
        a.iter()
            .filter(|x| x.trip_id == trip)
            .map(|x| x.scheduled_time())
            .collect()
    }

    #[test]
    fn exact_frequency_trips_expand_into_instances() {
        // T2 starts at S1 at 09:00; every 20 min from 09:00 until 10:00.
        let ix = freq_index(
            b"trip_id,start_time,end_time,headway_secs,exact_times\nT2,09:00:00,10:00:00,1200,1\n",
        );
        let r = Realtime::default();
        let a = at(&ix, &r, MON + 9 * H + 10 * M);
        assert_eq!(
            sched_times(&a, "T2"),
            vec![MON + 9 * H + 20 * M, MON + 9 * H + 40 * M]
        );
        let i = find(&a, "T2");
        assert_eq!(
            i.frequency,
            Some(ArrivalFrequency {
                headway_secs: 1200,
                exact_times: true,
                start_secs: 9 * 3600 + 20 * 60,
            })
        );
        // The end time is exclusive: no 10:00 instance.
        let q = Query {
            minutes_after: 120,
            ..Query::new("S1", MON + 9 * H + 50 * M)
        };
        assert!(sched_times(&arrivals(&ix, &r, &q), "T2").is_empty());
    }

    #[test]
    fn real_time_matches_a_frequency_instance_by_start_time() {
        let ix = freq_index(
            b"trip_id,start_time,end_time,headway_secs,exact_times\nT2,09:00:00,10:00:00,1200,1\n",
        );
        let mut u = tu("T2", vec![stu(1, Some(120), None)]);
        u.start_time = Some(9 * 3600 + 40 * 60);
        u.timestamp = Some(MON + 9 * H + 10 * M);
        let r = rt(vec![u]);
        let a = at(&ix, &r, MON + 9 * H + 10 * M);
        let by_start = |start: u32| {
            a.iter()
                .find(|x| x.frequency.is_some_and(|f| f.start_secs == start))
                .unwrap()
        };
        assert_eq!(by_start(9 * 3600 + 20 * 60).deviation_secs(), None);
        assert_eq!(by_start(9 * 3600 + 40 * 60).deviation_secs(), Some(120));
    }

    #[test]
    fn a_record_without_start_time_applies_to_one_instance_even_on_a_tie() {
        let ix = freq_index(
            b"trip_id,start_time,end_time,headway_secs,exact_times\nT2,09:00:00,10:00:00,1200,1\n",
        );
        let mut u = tu("T2", vec![stu(1, Some(120), None)]);
        u.timestamp = Some(MON + 9 * H + 30 * M);
        let r = rt(vec![u]);
        // 09:30 is exactly between the 09:20 and 09:40 instances.
        let q = Query {
            minutes_before: 15,
            ..Query::new("S1", MON + 9 * H + 30 * M)
        };
        let a = arrivals(&ix, &r, &q);
        assert_eq!(sched_times(&a, "T2").len(), 2);
        let predicted = a
            .iter()
            .filter(|x| x.trip_id == "T2" && x.deviation_secs().is_some())
            .count();
        assert_eq!(predicted, 1);
    }

    #[test]
    fn headway_trips_show_one_estimated_entry_like_oba() {
        // exact_times=0: OneBusAway lists the window once, at now + half a
        // headway, flagged as a frequency so it isn't shown as exact.
        let ix = freq_index(
            b"trip_id,start_time,end_time,headway_secs,exact_times\nT2,09:00:00,10:00:00,600,0\n",
        );
        let r = Realtime::default();
        let a = at(&ix, &r, MON + 9 * H + 30 * M);
        assert_eq!(sched_times(&a, "T2"), vec![MON + 9 * H + 35 * M]);
        let f = find(&a, "T2").frequency.unwrap();
        assert_eq!((f.headway_secs, f.exact_times), (600, false));
        // Clamped to the window's end near its close.
        let a = at(&ix, &r, MON + 9 * H + 58 * M);
        assert_eq!(sched_times(&a, "T2"), vec![MON + 10 * H]);
        // Before the window opens, the estimate is its start.
        let a = at(&ix, &r, MON + 8 * H + 50 * M);
        assert_eq!(sched_times(&a, "T2"), vec![MON + 9 * H]);
        // Long after it closes, nothing.
        assert!(sched_times(&at(&ix, &r, MON + 11 * H), "T2").is_empty());
    }

    #[test]
    fn headway_windows_use_the_trip_level_window_at_every_stop_like_oba() {
        // T2 reaches S2 ten minutes after leaving S1. OneBusAway still clamps
        // the estimate to the 09:00-10:00 window there (getScheduledTime uses
        // the trip's FrequencyEntry, not a per-stop one).
        let mut g = feed();
        g.0.insert(
            "frequencies.txt",
            b"trip_id,start_time,end_time,headway_secs,exact_times\nT2,09:00:00,10:00:00,600,0\n",
        );
        let ix = build_index(&mut g, &[stop("S2", &[])]).unwrap();
        let r = Realtime::default();
        let q = |now| arrivals(&ix, &r, &Query::new("S2", now));
        assert_eq!(
            sched_times(&q(MON + 9 * H + 58 * M), "T2"),
            vec![MON + 10 * H]
        );
        assert_eq!(
            sched_times(&q(MON + 8 * H + 50 * M), "T2"),
            vec![MON + 9 * H]
        );
    }

    #[test]
    fn unknown_stop_has_no_arrivals() {
        let ix = index();
        let r = Realtime::default();
        assert!(arrivals(&ix, &r, &Query::new("S2", MON + 8 * H)).is_empty());
    }

    #[test]
    fn rounds_minutes_to_nearest() {
        assert_eq!(round_minutes(0), 0);
        assert_eq!(round_minutes(29), 0);
        assert_eq!(round_minutes(30), 1);
        assert_eq!(round_minutes(89), 1);
        assert_eq!(round_minutes(90), 2);
        assert_eq!(round_minutes(-29), 0);
        assert_eq!(round_minutes(-90), -2);
    }
}
