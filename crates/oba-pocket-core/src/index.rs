//! Builds the filtered, in-memory schedule index from a GTFS bundle.
//!
//! Every file is streamed; only rows related to the configured
//! (stop, routes) pairs are kept. `stop_times.txt` is read twice: once to
//! find the trips serving our stops, and once to record each of those trips'
//! whole schedule (see [`crate::schedule`]).
//!
//! The index is compact because it has to fit an ESP32: per-visit and
//! per-trip records are small fixed-size structs, and their strings live once
//! in a shared [`Strings`] table referenced by 4-byte [`Str`] handles.

use alloc::string::String;
use alloc::vec::Vec;

use chrono::NaiveDate;
use chrono_tz::Tz;

use crate::csv::{CsvReader, Record};
use crate::schedule::{self, PatternInterner, Patterns, ScheduledStop, TripSchedule};
use crate::table::Table;
use crate::time::{parse_gtfs_date, parse_gtfs_time};
use crate::{ByteSource, Error};

/// Bumped whenever [`build_index`] would build a different index from the
/// same feed (new rules for interpolation, frequencies, and so on), so
/// platforms that cache built indexes know to rebuild them.
pub const BUILD_RULES_VERSION: u32 = 2;

/// Supplies GTFS files by name (`"stops.txt"`). Each call opens the file from
/// the beginning, so a file can be read more than once.
pub trait GtfsSource {
    /// Reader for one file.
    type Reader<'a>: ByteSource
    where
        Self: 'a;
    /// Opens `file`, or returns `None` if the bundle doesn't contain it.
    fn open(&mut self, file: &'static str) -> Result<Option<Self::Reader<'_>>, Error>;
}

/// A stop the rider cares about, optionally restricted to some routes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopFilter {
    /// GTFS `stop_id`.
    pub stop_id: String,
    /// GTFS `route_id`s to keep. Empty means every route at the stop.
    pub routes: Vec<String>,
    /// Shown instead of the GTFS `stop_name`, e.g. to tell apart the stops on
    /// either side of a street.
    pub title: Option<String>,
}

impl StopFilter {
    /// True if the filter keeps visits of route `route_id`.
    pub fn allows(&self, route_id: &str) -> bool {
        self.routes.is_empty() || self.routes.iter().any(|r| r == route_id)
    }
}

/// Handle to a string in an index's [`Strings`] table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Str(pub(crate) u32);

/// Append-only table of strings, stored back to back in one buffer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Strings(Table<String>);

impl Strings {
    /// The string behind `s`.
    pub fn get(&self, s: Str) -> &str {
        self.0.get(s.0 as usize)
    }

    /// Number of strings.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// True when the table holds no strings.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Heap bytes held, for memory accounting.
    pub fn heap_bytes(&self) -> usize {
        self.0.heap_bytes()
    }

    /// The raw table: all strings back to back, and each one's end offset.
    pub fn raw_parts(&self) -> (&str, &[u32]) {
        (self.0.whole(), &self.0.ends)
    }

    /// Rebuilds a table from [`raw_parts`](Self::raw_parts), or `None` if the
    /// offsets don't split `bytes` into whole UTF-8 strings.
    pub fn from_raw_parts(bytes: String, ends: Vec<u32>) -> Option<Self> {
        let boundaries = ends.iter().all(|&e| bytes.is_char_boundary(e as usize));
        Table::from_raw_parts(bytes, ends)
            .filter(|_| boundaries)
            .map(Strings)
    }

    fn push(&mut self, s: &str) -> Str {
        self.0.bytes.push_str(s);
        self.0.ends.push(self.0.bytes.len() as u32);
        Str(self.0.ends.len() as u32 - 1)
    }

    fn shrink_to_fit(&mut self) {
        self.0.bytes.shrink_to_fit();
        self.0.ends.shrink_to_fit();
    }

    /// Removes strings whose `keep` entry is false, compacting in place, and
    /// returns a function mapping old handles of kept strings to new ones.
    fn retain(&mut self, keep: &[bool]) -> impl Fn(Str) -> Str + use<> {
        let mut bytes = core::mem::take(&mut self.0.bytes).into_bytes();
        let mut new_ids = alloc::vec![u32::MAX; self.0.ends.len()];
        let (mut write, mut start, mut kept) = (0usize, 0usize, 0usize);
        for i in 0..self.0.ends.len() {
            let end = self.0.ends[i] as usize;
            if keep[i] {
                bytes.copy_within(start..end, write);
                write += end - start;
                self.0.ends[kept] = write as u32;
                new_ids[i] = kept as u32;
                kept += 1;
            }
            start = end;
        }
        bytes.truncate(write);
        self.0.ends.truncate(kept);
        // Whole strings were moved, so the buffer is still valid UTF-8.
        self.0.bytes = String::from_utf8(bytes).expect("whole strings moved");
        move |s: Str| {
            let id = new_ids[s.0 as usize];
            debug_assert_ne!(id, u32::MAX, "string was not kept");
            Str(id)
        }
    }
}

/// Deduplicating builder for [`Strings`]. The lookup index costs 4 bytes per
/// string and is dropped when building finishes.
#[derive(Debug, Default)]
struct Interner {
    strings: Strings,
    /// String ids sorted by content, for binary search.
    sorted: Vec<u32>,
}

impl Interner {
    fn search(&self, s: &str) -> Result<usize, usize> {
        self.sorted
            .binary_search_by(|&id| self.strings.get(Str(id)).cmp(s))
    }

    fn find(&self, s: &str) -> Option<Str> {
        self.search(s).ok().map(|i| Str(self.sorted[i]))
    }

    fn intern(&mut self, s: &str) -> Str {
        match self.search(s) {
            Ok(i) => Str(self.sorted[i]),
            Err(i) => {
                let id = self.strings.push(s);
                self.sorted.insert(i, id.0);
                id
            }
        }
    }

    fn get(&self, s: Str) -> &str {
        self.strings.get(s)
    }
}

/// A configured stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stop {
    pub id: String,
    pub name: String,
}

/// A route serving one of our stops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub id: String,
    /// GTFS `agency_id`, when the route and feed name one.
    pub agency_id: Option<String>,
    pub short_name: String,
    pub long_name: String,
    pub route_type: u16,
    pub color: Option<String>,
    pub text_color: Option<String>,
}

impl Route {
    /// `route_short_name`, falling back to `route_long_name`.
    pub fn display_name(&self) -> &str {
        if self.short_name.is_empty() {
            &self.long_name
        } else {
            &self.short_name
        }
    }
}

/// A service calendar with its exceptions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Service {
    pub id: String,
    /// Bit 0 = Monday … bit 6 = Sunday.
    pub weekdays: u8,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub added: Vec<NaiveDate>,
    pub removed: Vec<NaiveDate>,
}

/// A trip serving one of our stops. 16 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trip {
    /// GTFS `trip_id`.
    pub id: Str,
    /// `trip_headsign` (may be empty).
    pub headsign: Str,
    /// Index into [`Index::routes`].
    pub route: u16,
    /// Index into [`Index::services`].
    pub service: u16,
    pub direction_id: Option<u8>,
}

/// One scheduled visit of a trip to one of our stops. 24 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopTime {
    /// Index into [`Index::trips`].
    pub trip: u32,
    /// `stop_headsign`; empty means use the trip's headsign.
    pub stop_headsign: Str,
    /// Seconds since the start of the service day (may exceed 86 400).
    pub arrival_secs: u32,
    pub departure_secs: u32,
    pub stop_sequence: u32,
    /// Index into [`Index::stops`].
    pub stop: u16,
    pub flags: u8,
}

impl StopTime {
    pub const FIRST_STOP: u8 = 1 << 0;
    pub const LAST_STOP: u8 = 1 << 1;
    pub const NO_PICKUP: u8 = 1 << 2;
    pub const NO_DROP_OFF: u8 = 1 << 3;

    /// True if `flag` is set.
    pub fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }
}

/// A `frequencies.txt` window of a kept trip. The trip's stop times are a
/// template: each instance shifts them so the first stop departs at the
/// instance's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frequency {
    /// Index into [`Index::trips`].
    pub trip: u32,
    /// Seconds since the start of the service day; instances start in
    /// `start_secs..end_secs`.
    pub start_secs: u32,
    pub end_secs: u32,
    pub headway_secs: u32,
    /// `exact_times = 1`: instances run exactly every headway. Otherwise the
    /// service is headway-based and individual times are estimates.
    pub exact_times: bool,
}

/// Marks a visit whose times are still to be interpolated while building.
/// Never set in a finished index.
const UNTIMED: u8 = 1 << 7;

/// The filtered schedule for the configured stops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    pub timezone: Tz,
    /// Trip IDs and headsigns.
    pub strings: Strings,
    pub stops: Vec<Stop>,
    /// Sorted by route ID.
    pub routes: Vec<Route>,
    /// Sorted by service ID.
    pub services: Vec<Service>,
    /// Sorted by trip ID.
    pub trips: Vec<Trip>,
    /// Sorted by stop, then departure time.
    pub stop_times: Vec<StopTime>,
    /// Each trip's whole schedule, parallel to [`trips`](Self::trips).
    pub trip_schedules: Vec<TripSchedule>,
    /// Running-time patterns shared by [`trip_schedules`](Self::trip_schedules).
    pub patterns: Patterns,
    /// Sorted by trip, then start time.
    pub frequencies: Vec<Frequency>,
}

impl Index {
    /// The string behind `s`.
    pub fn str(&self, s: Str) -> &str {
        self.strings.get(s)
    }

    /// GTFS `trip_id` of trip `trip`.
    pub fn trip_id(&self, trip: u32) -> &str {
        self.str(self.trips[trip as usize].id)
    }

    /// Rider-facing headsign of a visit: `stop_headsign`, else `trip_headsign`.
    pub fn headsign(&self, st: &StopTime) -> &str {
        match self.str(st.stop_headsign) {
            "" => self.str(self.trips[st.trip as usize].headsign),
            s => s,
        }
    }

    /// Index into [`stops`](Self::stops) of the stop with `stop_id`.
    pub fn stop_index(&self, stop_id: &str) -> Option<u32> {
        self.stops
            .iter()
            .position(|s| s.id == stop_id)
            .map(|i| i as u32)
    }

    /// Stop times for one stop, sorted by departure time.
    pub fn stop_times_for(&self, stop: u32) -> &[StopTime] {
        let start = self
            .stop_times
            .partition_point(|st| u32::from(st.stop) < stop);
        let end = self
            .stop_times
            .partition_point(|st| u32::from(st.stop) <= stop);
        &self.stop_times[start..end]
    }

    /// The trip with GTFS `trip_id`, if it serves one of our stops.
    pub fn trip_index(&self, trip_id: &str) -> Option<u32> {
        self.trips
            .binary_search_by(|t| self.str(t.id).cmp(trip_id))
            .ok()
            .map(|i| i as u32)
    }

    /// Every timed stop of trip `trip`, in stop_sequence order.
    pub fn trip_stops(&self, trip: u32) -> impl Iterator<Item = ScheduledStop> + '_ {
        let s = self.trip_schedules[trip as usize];
        schedule::decode(self.patterns.get(s.pattern), s.start_secs)
    }

    /// Scheduled (arrival, departure) seconds of trip `trip` at `stop_sequence`.
    pub fn scheduled_at(&self, trip: u32, stop_sequence: u32) -> Option<(u32, u32)> {
        self.trip_stops(trip)
            .take_while(|s| s.stop_sequence <= stop_sequence)
            .find(|s| s.stop_sequence == stop_sequence)
            .map(|s| (s.arrival_secs, s.departure_secs))
    }

    /// The frequency windows of trip `trip`; empty for a scheduled trip.
    pub fn frequencies_for(&self, trip: u32) -> &[Frequency] {
        let start = self.frequencies.partition_point(|f| f.trip < trip);
        let end = self.frequencies.partition_point(|f| f.trip <= trip);
        &self.frequencies[start..end]
    }

    /// Departure of trip `trip` from its first stop, the anchor of its
    /// frequency instances.
    pub fn trip_start_secs(&self, trip: u32) -> Option<u32> {
        self.trip_stops(trip).next().map(|s| s.departure_secs)
    }

    /// Largest scheduled time of day in the index, in seconds, including
    /// frequency instances.
    pub fn max_secs(&self) -> u32 {
        self.stop_times
            .iter()
            .map(|st| {
                let t = st.arrival_secs.max(st.departure_secs);
                let freqs = self.frequencies_for(st.trip);
                if freqs.is_empty() {
                    return t;
                }
                // Only frequency trips pay for decoding their schedule.
                let offset = t.saturating_sub(self.trip_start_secs(st.trip).unwrap_or(t));
                freqs
                    .iter()
                    .map(|f| f.end_secs.saturating_add(offset))
                    .fold(t, u32::max)
            })
            .max()
            .unwrap_or(0)
    }
}

/// A trimmed field, or `""` when the column is absent.
fn field(rec: &Record, col: Option<usize>) -> &str {
    col.map_or("", |c| rec.get(c).trim())
}

fn invalid(file: &'static str, line: u64, column: &'static str) -> Error {
    Error::InvalidField { file, line, column }
}

/// Opens `file` as CSV. Errors if `required` and absent.
fn open_csv<'a, G: GtfsSource>(
    src: &'a mut G,
    file: &'static str,
    required: bool,
) -> Result<Option<CsvReader<G::Reader<'a>>>, Error> {
    match src.open(file)? {
        Some(r) => Ok(Some(CsvReader::new(r, file)?)),
        None if required => Err(Error::MissingFile(file)),
        None => Ok(None),
    }
}

/// A trip while building: IDs are still interned strings.
#[derive(Debug, Clone, Copy)]
struct TmpTrip {
    id: Str,
    route: Str,
    service: Str,
    headsign: Str,
    direction_id: Option<u8>,
    schedule: TripSchedule,
}

/// Pushes onto `v`, growing capacity by 25% instead of doubling. Doubling
/// briefly holds up to 3x the data while reallocating and can leave half the
/// buffer unused; on a microcontroller that difference decides what fits.
fn push_frugal<T>(v: &mut Vec<T>, item: T) {
    if v.len() == v.capacity() {
        v.reserve_exact((v.capacity() / 4).max(16));
    }
    v.push(item);
}

/// Sorted, deduplicated copy of `items`.
fn sorted_unique<T: Ord + Copy>(items: impl Iterator<Item = T>) -> Vec<T> {
    let mut v: Vec<T> = items.collect();
    v.sort_unstable();
    v.dedup();
    v.shrink_to_fit();
    v
}

/// Builds an [`Index`] for `filters` by streaming `src`.
pub fn build_index<G: GtfsSource>(src: &mut G, filters: &[StopFilter]) -> Result<Index, Error> {
    if filters.len() > usize::from(u16::MAX) {
        return Err(Error::TooLarge("configured stops"));
    }
    let timezone = read_timezone(src)?;
    let stops = read_stops(src, filters)?;
    let mut strings = Interner::default();

    // When a stop only wants some routes, learn which trips belong to those
    // routes first, so other routes' visits are never held in memory.
    let route_of = read_trips_of_filtered_routes(src, filters, &mut strings)?;

    // Rows at our stops. Until trips are resolved, `trip` holds the trip_id's
    // interned `Str`.
    let mut rows = read_stop_times_at_stops(src, &stops, filters, &route_of, &mut strings)?;
    drop(route_of);

    let wanted = sorted_unique(rows.iter().map(|r| Str(r.trip)));
    let mut trips = read_trips(src, &wanted, &mut strings)?;
    drop(wanted);
    trips.sort_unstable_by_key(|t| t.id);

    // Apply route filters in place; drop rows whose trip isn't in trips.txt.
    let tmp_trip = |trips: &[TmpTrip], id: Str| trips.binary_search_by_key(&id, |t| t.id).ok();
    rows.retain(|r| {
        tmp_trip(&trips, Str(r.trip))
            .is_some_and(|i| filters[usize::from(r.stop)].allows(strings.get(trips[i].route)))
    });
    let kept = sorted_unique(rows.iter().map(|r| Str(r.trip)));
    trips.retain(|t| kept.binary_search(&t.id).is_ok());
    drop(kept);
    trips.shrink_to_fit();

    // Each kept trip's whole schedule, and its first and last stop.
    let mut patterns = PatternInterner::default();
    let (mut shapes, needs_coords) =
        read_trip_schedules(src, &trips, &strings, &mut patterns, None)?;
    if !needs_coords.is_empty() {
        // Some trips have untimed stops but no shape_dist_traveled: like
        // OneBusAway without a shape, interpolate by straight-line distance.
        let coords = read_stop_coords(src, &trips, &needs_coords, &mut strings)?;
        let redo = Redo {
            trips: &needs_coords,
            coords: &coords,
        };
        let (again, _) = read_trip_schedules(src, &trips, &strings, &mut patterns, Some(redo))?;
        for &i in &needs_coords {
            shapes[i] = again[i];
        }
    }
    drop(needs_coords);
    for r in &mut rows {
        let i = tmp_trip(&trips, Str(r.trip)).expect("kept trip");
        if r.stop_sequence == shapes[i].min_seq {
            r.flags |= StopTime::FIRST_STOP;
        }
        if r.stop_sequence == shapes[i].max_seq {
            r.flags |= StopTime::LAST_STOP;
        }
    }
    for (t, shape) in trips.iter_mut().zip(&shapes) {
        t.schedule = shape.schedule;
    }
    drop(shapes);
    let mut patterns = patterns.patterns;

    // Untimed visits take their interpolated times. Ones that couldn't be
    // interpolated are dropped, and so are trips left with no visits.
    if rows.iter().any(|r| r.flags & UNTIMED != 0) {
        rows.retain_mut(|r| {
            if r.flags & UNTIMED == 0 {
                return true;
            }
            let t = trips[tmp_trip(&trips, Str(r.trip)).expect("kept trip")].schedule;
            let found = schedule::decode(patterns.get(t.pattern), t.start_secs)
                .find(|s| s.stop_sequence == r.stop_sequence);
            if let Some(s) = found {
                r.arrival_secs = s.arrival_secs;
                r.departure_secs = s.departure_secs;
                r.flags &= !UNTIMED;
            }
            found.is_some()
        });
        let kept = sorted_unique(rows.iter().map(|r| Str(r.trip)));
        trips.retain(|t| kept.binary_search(&t.id).is_ok());
    }
    // Drop patterns left behind by trips whose rows had to be re-read.
    let mut used = alloc::vec![false; patterns.len()];
    for t in &trips {
        used[t.schedule.pattern as usize] = true;
    }
    if used.contains(&false) {
        let new_ids = patterns.retain(&used);
        for t in &mut trips {
            t.schedule.pattern = new_ids[t.schedule.pattern as usize];
        }
    }
    drop(used);
    patterns.shrink_to_fit();

    let mut frequencies = read_frequencies(src, &trips, &strings)?;

    let route_ids = sorted_unique(trips.iter().map(|t| t.route));
    let service_ids = sorted_unique(trips.iter().map(|t| t.service));
    let mut routes = read_routes(src, &route_ids, &strings)?;
    let mut services = read_services(src, &service_ids, &strings)?;
    // Sort by ID text so lookups and output are stable, and remember where
    // each interned ID ended up.
    let route_pos = position_by_text(&mut routes, &route_ids, |r| &r.id);
    let service_pos = position_by_text(&mut services, &service_ids, |s| &s.id);
    if routes.len() > usize::from(u16::MAX) || services.len() > usize::from(u16::MAX) {
        return Err(Error::TooLarge("routes or services"));
    }

    // No more lookups by text from here on.
    let mut strings = strings.strings;

    // Trips in trip_id order (sorted in place), and rows pointing at them.
    trips.sort_unstable_by(|a, b| strings.get(a.id).cmp(strings.get(b.id)));
    let position = |id: Str| {
        let id = strings.get(id);
        trips
            .binary_search_by(|t| strings.get(t.id).cmp(id))
            .expect("kept trip") as u32
    };
    for r in &mut rows {
        r.trip = position(Str(r.trip));
    }
    // `frequencies` holds trip_id `Str`s in `trip` until now, too.
    for f in &mut frequencies {
        f.trip = position(Str(f.trip));
    }
    frequencies.sort_unstable_by_key(|f| (f.trip, f.start_secs));
    frequencies.shrink_to_fit();

    // Keep only strings the index refers to: trip IDs and headsigns.
    let mut keep = alloc::vec![false; strings.len()];
    for t in &trips {
        keep[t.id.0 as usize] = true;
        keep[t.headsign.0 as usize] = true;
    }
    for r in &rows {
        keep[r.stop_headsign.0 as usize] = true;
    }
    let remap = strings.retain(&keep);
    drop(keep);
    let final_trips: Vec<Trip> = trips
        .iter()
        .map(|t| {
            let lookup = |ids: &[Str], id: Str| ids.binary_search(&id).expect("known id");
            Trip {
                id: remap(t.id),
                headsign: remap(t.headsign),
                route: route_pos[lookup(&route_ids, t.route)],
                service: service_pos[lookup(&service_ids, t.service)],
                direction_id: t.direction_id,
            }
        })
        .collect();
    let trip_schedules: Vec<TripSchedule> = trips.iter().map(|t| t.schedule).collect();
    drop(trips);
    for r in &mut rows {
        r.stop_headsign = remap(r.stop_headsign);
    }

    rows.sort_unstable_by_key(|st| (st.stop, st.departure_secs, st.trip));
    rows.shrink_to_fit();
    strings.shrink_to_fit();

    Ok(Index {
        timezone,
        strings,
        stops,
        routes,
        services,
        trips: final_trips,
        stop_times: rows,
        trip_schedules,
        patterns,
        frequencies,
    })
}

/// Sorts `items` (one per entry of `ids`, in the same order) by their ID text
/// and returns, for each entry of `ids`, its position after sorting.
fn position_by_text<T>(items: &mut Vec<T>, ids: &[Str], id_of: impl Fn(&T) -> &String) -> Vec<u16> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| id_of(&items[a]).cmp(id_of(&items[b])));
    let mut pos = alloc::vec![0u16; ids.len()];
    for (new, &old) in order.iter().enumerate() {
        pos[old] = new as u16;
    }
    let mut slots: Vec<Option<T>> = items.drain(..).map(Some).collect();
    items.extend(
        order
            .iter()
            .map(|&i| slots[i].take().expect("each item once")),
    );
    pos
}

fn read_timezone<G: GtfsSource>(src: &mut G) -> Result<Tz, Error> {
    let mut csv = open_csv(src, "agency.txt", true)?.expect("required");
    let col = csv.require("agency_timezone")?;
    let mut rec = Record::default();
    let mut timezone: Option<(Tz, String)> = None;
    while csv.next_record(&mut rec)? {
        let name = rec.get(col).trim();
        let tz: Tz = name
            .parse()
            .map_err(|_| Error::UnknownTimezone(String::from(name)))?;
        match &timezone {
            None => timezone = Some((tz, String::from(name))),
            Some((first, first_name)) if *first != tz => {
                return Err(Error::MixedTimezones(
                    first_name.clone(),
                    String::from(name),
                ));
            }
            Some(_) => {}
        }
    }
    timezone
        .map(|(tz, _)| tz)
        .ok_or_else(|| invalid("agency.txt", 2, "agency_timezone"))
}

fn read_stops<G: GtfsSource>(src: &mut G, filters: &[StopFilter]) -> Result<Vec<Stop>, Error> {
    let mut csv = open_csv(src, "stops.txt", true)?.expect("required");
    let id_col = csv.require("stop_id")?;
    let name_col = csv.column("stop_name");
    let mut names: Vec<Option<String>> = alloc::vec![None; filters.len()];
    // Filters sorted by stop ID, so each row of stops.txt costs a binary
    // search rather than a scan of every configured stop.
    let mut by_id: Vec<usize> = (0..filters.len()).collect();
    by_id.sort_by(|&a, &b| filters[a].stop_id.cmp(&filters[b].stop_id));
    let mut rec = Record::default();
    while csv.next_record(&mut rec)? {
        let id = rec.get(id_col).trim();
        let mut i = by_id.partition_point(|&i| filters[i].stop_id.as_str() < id);
        while i < by_id.len() && filters[by_id[i]].stop_id == id {
            let slot = by_id[i];
            if names[slot].is_some() {
                return Err(Error::DuplicateStop(String::from(id)));
            }
            names[slot] = Some(String::from(field(&rec, name_col)));
            i += 1;
        }
    }
    filters
        .iter()
        .zip(names)
        .map(|(f, name)| match name {
            Some(name) => Ok(Stop {
                id: f.stop_id.clone(),
                name: f
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map_or(name, String::from),
            }),
            None => Err(Error::UnknownStop(f.stop_id.clone())),
        })
        .collect()
}

/// `(trip_id, route_id)` for every trip of a route some stop is filtered to,
/// sorted by trip. Empty when no stop has a route filter.
fn read_trips_of_filtered_routes<G: GtfsSource>(
    src: &mut G,
    filters: &[StopFilter],
    strings: &mut Interner,
) -> Result<Vec<(Str, Str)>, Error> {
    let mut routes: Vec<&str> = filters
        .iter()
        .flat_map(|f| f.routes.iter().map(String::as_str))
        .collect();
    if routes.is_empty() {
        return Ok(Vec::new());
    }
    routes.sort_unstable();
    routes.dedup();
    let mut csv = open_csv(src, "trips.txt", true)?.expect("required");
    let trip_col = csv.require("trip_id")?;
    let route_col = csv.require("route_id")?;
    let mut out = Vec::new();
    let mut rec = Record::default();
    while csv.next_record(&mut rec)? {
        let route = rec.get(route_col).trim();
        if routes.binary_search(&route).is_ok() {
            let trip = strings.intern(rec.get(trip_col).trim());
            let route = strings.intern(route);
            push_frugal(&mut out, (trip, route));
        }
    }
    out.sort_unstable();
    Ok(out)
}

fn read_stop_times_at_stops<G: GtfsSource>(
    src: &mut G,
    stops: &[Stop],
    filters: &[StopFilter],
    route_of: &[(Str, Str)],
    strings: &mut Interner,
) -> Result<Vec<StopTime>, Error> {
    const F: &str = "stop_times.txt";
    let mut csv = open_csv(src, F, true)?.expect("required");
    let trip_col = csv.require("trip_id")?;
    let arr_col = csv.require("arrival_time")?;
    let dep_col = csv.require("departure_time")?;
    let stop_col = csv.require("stop_id")?;
    let seq_col = csv.require("stop_sequence")?;
    let headsign_col = csv.column("stop_headsign");
    let pickup_col = csv.column("pickup_type");
    let drop_col = csv.column("drop_off_type");

    let mut out = Vec::new();
    let mut rec = Record::default();
    while csv.next_record(&mut rec)? {
        let stop_id = rec.get(stop_col).trim();
        let Some(stop) = stops.iter().position(|s| s.id == stop_id) else {
            continue;
        };
        let trip_id = rec.get(trip_col).trim();
        let filter = &filters[stop];
        if !filter.routes.is_empty() {
            // Look up before interning, so other routes' trips cost nothing.
            let allowed = strings.find(trip_id).is_some_and(|trip| {
                route_of
                    .binary_search_by_key(&trip, |&(t, _)| t)
                    .is_ok_and(|i| filter.allows(strings.get(route_of[i].1)))
            });
            if !allowed {
                continue;
            }
        }
        let line = csv.line();
        let parse_time = |col: usize, name: &'static str| {
            let s = rec.get(col).trim();
            if s.is_empty() {
                Ok(None)
            } else {
                parse_gtfs_time(s).map(Some).ok_or(invalid(F, line, name))
            }
        };
        let arr = parse_time(arr_col, "arrival_time")?;
        let dep = parse_time(dep_col, "departure_time")?;
        let mut flags = 0;
        // Untimed stops get interpolated times once their trip's schedule is read.
        let (arrival_secs, departure_secs) = match (arr, dep) {
            (Some(a), Some(d)) => (a, d),
            (Some(a), None) => (a, a),
            (None, Some(d)) => (d, d),
            (None, None) => {
                flags |= UNTIMED;
                (0, 0)
            }
        };
        let stop_sequence = rec
            .get(seq_col)
            .trim()
            .parse()
            .map_err(|_| invalid(F, line, "stop_sequence"))?;
        if field(&rec, pickup_col) == "1" {
            flags |= StopTime::NO_PICKUP;
        }
        if field(&rec, drop_col) == "1" {
            flags |= StopTime::NO_DROP_OFF;
        }
        push_frugal(
            &mut out,
            StopTime {
                trip: strings.intern(trip_id).0,
                stop_headsign: strings.intern(field(&rec, headsign_col)),
                arrival_secs,
                departure_secs,
                stop_sequence,
                stop: stop as u16,
                flags,
            },
        );
    }
    Ok(out)
}

fn read_trips<G: GtfsSource>(
    src: &mut G,
    wanted: &[Str],
    strings: &mut Interner,
) -> Result<Vec<TmpTrip>, Error> {
    let mut csv = open_csv(src, "trips.txt", true)?.expect("required");
    let trip_col = csv.require("trip_id")?;
    let route_col = csv.require("route_id")?;
    let service_col = csv.require("service_id")?;
    let headsign_col = csv.column("trip_headsign");
    let dir_col = csv.column("direction_id");
    let mut out = Vec::new();
    let mut rec = Record::default();
    while csv.next_record(&mut rec)? {
        let Some(id) = strings.find(rec.get(trip_col).trim()) else {
            continue;
        };
        if wanted.binary_search(&id).is_err() {
            continue;
        }
        push_frugal(
            &mut out,
            TmpTrip {
                id,
                route: strings.intern(rec.get(route_col).trim()),
                service: strings.intern(rec.get(service_col).trim()),
                headsign: strings.intern(field(&rec, headsign_col)),
                direction_id: field(&rec, dir_col).parse().ok(),
                schedule: TripSchedule::default(),
            },
        );
    }
    Ok(out)
}

/// What the second `stop_times.txt` pass learns about one kept trip.
#[derive(Debug, Clone, Copy, Default)]
struct TripShape {
    /// Smallest and largest stop_sequence across all of the trip's rows.
    min_seq: u32,
    max_seq: u32,
    schedule: TripSchedule,
}

/// One `stop_times.txt` row of a kept trip.
#[derive(Debug, Clone, Copy)]
struct Row {
    seq: u32,
    arr: Option<u32>,
    dep: Option<u32>,
    /// `shape_dist_traveled`.
    dist: Option<f64>,
    /// The stop, if its ID is interned (only stops whose coordinates were read).
    stop: Option<Str>,
}

/// Columns of `stop_times.txt` that make up a [`Row`].
#[derive(Debug, Clone, Copy)]
struct RowColumns {
    seq: usize,
    arr: usize,
    dep: usize,
    stop: usize,
    dist: Option<usize>,
}

impl RowColumns {
    fn new<S: ByteSource>(csv: &CsvReader<S>) -> Result<Self, Error> {
        Ok(RowColumns {
            seq: csv.require("stop_sequence")?,
            arr: csv.require("arrival_time")?,
            dep: csv.require("departure_time")?,
            stop: csv.require("stop_id")?,
            dist: csv.column("shape_dist_traveled"),
        })
    }

    fn parse(&self, rec: &Record, line: u64, strings: &Interner) -> Result<Row, Error> {
        const F: &str = "stop_times.txt";
        let time = |col: usize, name: &'static str| {
            let s = rec.get(col).trim();
            if s.is_empty() {
                Ok(None)
            } else {
                parse_gtfs_time(s).map(Some).ok_or(invalid(F, line, name))
            }
        };
        Ok(Row {
            seq: rec
                .get(self.seq)
                .trim()
                .parse()
                .map_err(|_| invalid(F, line, "stop_sequence"))?,
            arr: time(self.arr, "arrival_time")?,
            dep: time(self.dep, "departure_time")?,
            dist: field(rec, self.dist).parse().ok(),
            stop: strings.find(rec.get(self.stop).trim()),
        })
    }
}

/// Latitude and longitude of the stops needed for straight-line distances,
/// sorted by stop.
type Coords = Vec<(Str, f64, f64)>;

/// A second look at some trips, now with stop coordinates.
#[derive(Debug, Clone, Copy)]
struct Redo<'a> {
    /// Indices into the trips, sorted.
    trips: &'a [usize],
    coords: &'a Coords,
}

/// The schedule and extents of every trip in `trips` (sorted by `id`),
/// parallel to it, and the trips that need stop coordinates to interpolate.
/// With `redo`, only those trips are read, using the coordinates.
///
/// Rows are normally grouped by trip, so each trip is finished as soon as
/// the next one starts and only one trip's rows are held at a time. GTFS
/// doesn't require grouping, though: a trip that shows up again later is
/// re-read in a second pass that collects all of its rows.
fn read_trip_schedules<G: GtfsSource>(
    src: &mut G,
    trips: &[TmpTrip],
    strings: &Interner,
    patterns: &mut PatternInterner,
    redo: Option<Redo<'_>>,
) -> Result<(Vec<TripShape>, Vec<usize>), Error> {
    let wanted = |i: usize| redo.is_none_or(|r| r.trips.binary_search(&i).is_ok());
    let coords = redo.map(|r| r.coords);
    let mut out = alloc::vec![TripShape::default(); trips.len()];
    let mut needs_coords = Vec::new();
    // Returns whether trip `i` needs stop coordinates.
    let mut finish = |i: usize, rows: &mut Vec<Row>, out: &mut Vec<TripShape>| {
        let (shape, needs) = finish_trip(rows, patterns, coords);
        out[i] = shape;
        needs
    };
    let mut done = alloc::vec![false; trips.len()];
    let mut scattered: Vec<usize> = Vec::new();
    let mut is_scattered = alloc::vec![false; trips.len()];
    let mut rows: Vec<Row> = Vec::new();
    let mut current: Option<usize> = None;
    for_each_kept_row(src, trips, strings, |i, row| {
        if !wanted(i) {
            return;
        }
        if current != Some(i) {
            if let Some(c) = current {
                if finish(c, &mut rows, &mut out) {
                    needs_coords.push(c);
                }
                done[c] = true;
            }
            if done[i] && !is_scattered[i] {
                is_scattered[i] = true;
                scattered.push(i);
            }
            current = Some(i);
        }
        rows.push(row);
    })?;
    if let Some(c) = current
        && finish(c, &mut rows, &mut out)
    {
        needs_coords.push(c);
    }
    if !scattered.is_empty() {
        scattered.sort_unstable();
        needs_coords.retain(|i| scattered.binary_search(i).is_err());
        let mut buffers: Vec<Vec<Row>> = alloc::vec![Vec::new(); scattered.len()];
        for_each_kept_row(src, trips, strings, |i, row| {
            if let Ok(b) = scattered.binary_search(&i) {
                buffers[b].push(row);
            }
        })?;
        for (&i, mut rows) in scattered.iter().zip(buffers) {
            if finish(i, &mut rows, &mut out) {
                needs_coords.push(i);
            }
        }
    }
    needs_coords.sort_unstable();
    needs_coords.dedup();
    Ok((out, needs_coords))
}

/// Calls `f(trip, row)` for each `stop_times.txt` row of a trip in `trips`.
fn for_each_kept_row<G: GtfsSource>(
    src: &mut G,
    trips: &[TmpTrip],
    strings: &Interner,
    mut f: impl FnMut(usize, Row),
) -> Result<(), Error> {
    let mut csv = open_csv(src, "stop_times.txt", true)?.expect("required");
    let trip_col = csv.require("trip_id")?;
    let cols = RowColumns::new(&csv)?;
    let mut rec = Record::default();
    while csv.next_record(&mut rec)? {
        let Some(id) = strings.find(rec.get(trip_col).trim()) else {
            continue;
        };
        let Ok(i) = trips.binary_search_by_key(&id, |t| t.id) else {
            continue;
        };
        f(i, cols.parse(&rec, csv.line(), strings)?);
    }
    Ok(())
}

/// Coordinates of every stop of the trips at `which` (sorted indices into
/// `trips`). Their stop IDs are interned so rows can refer to them.
fn read_stop_coords<G: GtfsSource>(
    src: &mut G,
    trips: &[TmpTrip],
    which: &[usize],
    strings: &mut Interner,
) -> Result<Coords, Error> {
    let mut stops = Vec::new();
    {
        let mut csv = open_csv(src, "stop_times.txt", true)?.expect("required");
        let trip_col = csv.require("trip_id")?;
        let stop_col = csv.require("stop_id")?;
        let mut rec = Record::default();
        while csv.next_record(&mut rec)? {
            let Some(id) = strings.find(rec.get(trip_col).trim()) else {
                continue;
            };
            let is_wanted = trips
                .binary_search_by_key(&id, |t| t.id)
                .is_ok_and(|i| which.binary_search(&i).is_ok());
            if is_wanted {
                push_frugal(&mut stops, strings.intern(rec.get(stop_col).trim()));
            }
        }
    }
    let stops = sorted_unique(stops.into_iter());
    let mut csv = open_csv(src, "stops.txt", true)?.expect("required");
    let id_col = csv.require("stop_id")?;
    let (lat_col, lon_col) = (csv.column("stop_lat"), csv.column("stop_lon"));
    let mut out = Vec::new();
    let mut rec = Record::default();
    while csv.next_record(&mut rec)? {
        let Some(id) = strings.find(rec.get(id_col).trim()) else {
            continue;
        };
        if stops.binary_search(&id).is_err() {
            continue;
        }
        let lat = field(&rec, lat_col).parse::<f64>();
        let lon = field(&rec, lon_col).parse::<f64>();
        if let (Ok(lat), Ok(lon)) = (lat, lon)
            && lat.is_finite()
            && lon.is_finite()
            && (-90.0..=90.0).contains(&lat)
            && (-180.0..=180.0).contains(&lon)
        {
            out.push((id, lat, lon));
        }
    }
    out.sort_unstable_by_key(|c| c.0);
    out.dedup_by_key(|c| c.0);
    Ok(out)
}

/// Great-circle distance in meters, like OneBusAway's
/// `SphericalGeometryLibrary.distance`.
fn distance((lat1, lon1): (f64, f64), (lat2, lon2): (f64, f64)) -> f64 {
    const EARTH_RADIUS_M: f64 = 6_371_010.0;
    let (lat1, lat2) = (lat1.to_radians(), lat2.to_radians());
    let dlat = lat2 - lat1;
    let dlon = (lon2 - lon1).to_radians();
    let (sin_lat, sin_lon) = (libm::sin(dlat / 2.0), libm::sin(dlon / 2.0));
    let h = sin_lat * sin_lat + libm::cos(lat1) * libm::cos(lat2) * sin_lon * sin_lon;
    2.0 * EARTH_RADIUS_M * libm::asin(libm::sqrt(h).min(1.0))
}

/// Distance along the trip of each of `rows`: `shape_dist_traveled` when
/// every row has it, else cumulative straight-line distance between stops
/// when `coords` knows them all.
fn distances(rows: &[Row], coords: Option<&Coords>) -> Option<Vec<f64>> {
    if rows.iter().all(|r| r.dist.is_some()) {
        return Some(rows.iter().map(|r| r.dist.unwrap_or(0.0)).collect());
    }
    let coords = coords?;
    let point = |r: &Row| {
        let i = coords.binary_search_by_key(&r.stop?, |c| c.0).ok()?;
        Some((coords[i].1, coords[i].2))
    };
    let mut out = Vec::with_capacity(rows.len());
    let mut prev = None;
    let mut total = 0.0;
    for r in rows {
        let p = point(r)?;
        if let Some(prev) = prev {
            total += distance(prev, p);
        }
        out.push(total);
        prev = Some(p);
    }
    Some(out)
}

/// Encodes one trip's rows (in any order) and clears them. Untimed stops are
/// interpolated like OneBusAway's `StopTimeEntriesFactory`: linearly by
/// distance from the previous timed stop's departure to the next one's
/// arrival, truncated to whole seconds, with arrival == departure. Also
/// returns `true` when that needs stop coordinates that `coords` lacks.
fn finish_trip(
    rows: &mut Vec<Row>,
    patterns: &mut PatternInterner,
    coords: Option<&Coords>,
) -> (TripShape, bool) {
    rows.sort_by_key(|r| r.seq);
    let min_seq = rows.first().map_or(0, |r| r.seq);
    let max_seq = rows.last().map_or(0, |r| r.seq);
    let times = |r: &Row| match (r.arr, r.dep) {
        (Some(a), Some(d)) => Some((a, d)),
        (Some(a), None) => Some((a, a)),
        (None, Some(d)) => Some((d, d)),
        (None, None) => None,
    };
    // Only untimed stops between two timed ones can be interpolated; ones
    // outside that range are dropped, so they mustn't trigger the extra
    // passes that read stop coordinates.
    let first_timed = rows.iter().position(|r| times(r).is_some());
    let last_timed = rows.iter().rposition(|r| times(r).is_some());
    let has_untimed = match (first_timed, last_timed) {
        (Some(f), Some(l)) => rows[f..=l].iter().any(|r| times(r).is_none()),
        _ => false,
    };
    let dists = if has_untimed {
        distances(rows, coords)
    } else {
        None
    };
    let needs_coords = has_untimed && dists.is_none() && coords.is_none();

    let mut stops: Vec<ScheduledStop> = Vec::with_capacity(rows.len());
    for (k, r) in rows.iter().enumerate() {
        let (arr, dep) = match (times(r), &dists) {
            (Some(t), _) => t,
            (None, Some(d)) => {
                let prev = rows[..k].iter().rposition(|r| times(r).is_some());
                let next = rows[k + 1..]
                    .iter()
                    .position(|r| times(r).is_some())
                    .map(|n| k + 1 + n);
                let (Some(p), Some(n)) = (prev, next) else {
                    continue;
                };
                let from = f64::from(times(&rows[p]).expect("timed").1);
                let to = f64::from(times(&rows[n]).expect("timed").0);
                let span = d[n] - d[p];
                let frac = if span > 0.0 {
                    (d[k] - d[p]) / span
                } else {
                    0.0
                };
                let t = (from + (to - from) * frac) as u32;
                (t, t)
            }
            (None, None) => continue,
        };
        stops.push(ScheduledStop {
            stop_sequence: r.seq,
            arrival_secs: arr,
            departure_secs: dep,
        });
    }
    rows.clear();
    let shape = TripShape {
        min_seq,
        max_seq,
        schedule: patterns.intern(&stops),
    };
    (shape, needs_coords)
}

/// `frequencies.txt` rows of kept trips (`trips` sorted by `id`). Until the
/// trips' final order is known, `trip` holds the trip_id's interned `Str`.
fn read_frequencies<G: GtfsSource>(
    src: &mut G,
    trips: &[TmpTrip],
    strings: &Interner,
) -> Result<Vec<Frequency>, Error> {
    const F: &str = "frequencies.txt";
    let Some(mut csv) = open_csv(src, F, false)? else {
        return Ok(Vec::new());
    };
    let trip_col = csv.require("trip_id")?;
    let start_col = csv.require("start_time")?;
    let end_col = csv.require("end_time")?;
    let headway_col = csv.require("headway_secs")?;
    let exact_col = csv.column("exact_times");
    let mut out = Vec::new();
    let mut rec = Record::default();
    while csv.next_record(&mut rec)? {
        let Some(id) = strings.find(rec.get(trip_col).trim()) else {
            continue;
        };
        if trips.binary_search_by_key(&id, |t| t.id).is_err() {
            continue;
        }
        // A malformed row (no headway, a window that ends before it starts,
        // an unreadable time) is skipped, so one bad row can't fail the
        // whole build: the trip just runs on its template schedule.
        let headway = rec.get(headway_col).trim().parse().ok().filter(|&h| h > 0);
        let start = parse_gtfs_time(rec.get(start_col));
        let end = parse_gtfs_time(rec.get(end_col));
        let (Some(headway_secs), Some(start_secs), Some(end_secs)) = (headway, start, end) else {
            continue;
        };
        if end_secs < start_secs {
            continue;
        }
        out.push(Frequency {
            trip: id.0,
            start_secs,
            end_secs,
            headway_secs,
            exact_times: field(&rec, exact_col) == "1",
        });
    }
    Ok(out)
}

/// Routes for `wanted` (sorted interned IDs), in the same order.
fn read_routes<G: GtfsSource>(
    src: &mut G,
    wanted: &[Str],
    strings: &Interner,
) -> Result<Vec<Route>, Error> {
    let mut csv = open_csv(src, "routes.txt", true)?.expect("required");
    let id_col = csv.require("route_id")?;
    let agency_col = csv.column("agency_id");
    let short_col = csv.column("route_short_name");
    let long_col = csv.column("route_long_name");
    let type_col = csv.column("route_type");
    let color_col = csv.column("route_color");
    let text_col = csv.column("route_text_color");
    let opt = |s: &str| (!s.is_empty()).then(|| String::from(s));
    let mut out: Vec<Option<Route>> = alloc::vec![None; wanted.len()];
    let mut rec = Record::default();
    while csv.next_record(&mut rec)? {
        let id = rec.get(id_col).trim();
        let Some(i) = strings.find(id).and_then(|s| wanted.binary_search(&s).ok()) else {
            continue;
        };
        out[i] = Some(Route {
            id: String::from(id),
            agency_id: opt(field(&rec, agency_col)),
            short_name: String::from(field(&rec, short_col)),
            long_name: String::from(field(&rec, long_col)),
            route_type: field(&rec, type_col).parse().unwrap_or(3),
            color: opt(field(&rec, color_col)),
            text_color: opt(field(&rec, text_col)),
        });
    }
    out.into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or(invalid("trips.txt", 0, "route_id"))
}

/// Services for `wanted` (sorted interned IDs), in the same order. A service
/// that appears in neither calendar file never runs.
fn read_services<G: GtfsSource>(
    src: &mut G,
    wanted: &[Str],
    strings: &Interner,
) -> Result<Vec<Service>, Error> {
    let mut out: Vec<Service> = wanted
        .iter()
        .map(|&s| Service {
            id: String::from(strings.get(s)),
            ..Default::default()
        })
        .collect();
    let slot = |id: &str| strings.find(id).and_then(|s| wanted.binary_search(&s).ok());
    let mut found_any = false;
    let mut rec = Record::default();

    if let Some(mut csv) = open_csv(src, "calendar.txt", false)? {
        found_any = true;
        const F: &str = "calendar.txt";
        const DAYS: [&str; 7] = [
            "monday",
            "tuesday",
            "wednesday",
            "thursday",
            "friday",
            "saturday",
            "sunday",
        ];
        let id_col = csv.require("service_id")?;
        let mut day_cols = [0usize; 7];
        for (col, day) in day_cols.iter_mut().zip(DAYS) {
            *col = csv.require(day)?;
        }
        let start_col = csv.require("start_date")?;
        let end_col = csv.require("end_date")?;
        while csv.next_record(&mut rec)? {
            let Some(i) = slot(rec.get(id_col).trim()) else {
                continue;
            };
            let line = csv.line();
            let mut weekdays = 0u8;
            for (i, (&col, day)) in day_cols.iter().zip(DAYS).enumerate() {
                match rec.get(col).trim() {
                    "0" => {}
                    "1" => weekdays |= 1 << i,
                    _ => return Err(invalid(F, line, day)),
                }
            }
            let start =
                parse_gtfs_date(rec.get(start_col)).ok_or(invalid(F, line, "start_date"))?;
            let end = parse_gtfs_date(rec.get(end_col)).ok_or(invalid(F, line, "end_date"))?;
            if end < start {
                return Err(invalid(F, line, "end_date"));
            }
            let s = &mut out[i];
            s.weekdays = weekdays;
            s.start_date = Some(start);
            s.end_date = Some(end);
        }
    }

    if let Some(mut csv) = open_csv(src, "calendar_dates.txt", false)? {
        found_any = true;
        const F: &str = "calendar_dates.txt";
        let id_col = csv.require("service_id")?;
        let date_col = csv.require("date")?;
        let type_col = csv.require("exception_type")?;
        while csv.next_record(&mut rec)? {
            let Some(i) = slot(rec.get(id_col).trim()) else {
                continue;
            };
            let line = csv.line();
            let date = parse_gtfs_date(rec.get(date_col)).ok_or(invalid(F, line, "date"))?;
            match rec.get(type_col).trim() {
                "1" => out[i].added.push(date),
                "2" => out[i].removed.push(date),
                _ => return Err(invalid(F, line, "exception_type")),
            }
        }
    }

    if !found_any {
        return Err(Error::MissingFile("calendar.txt"));
    }
    for s in &mut out {
        s.added.shrink_to_fit();
        s.removed.shrink_to_fit();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{feed, stop};
    use alloc::vec;

    fn build(filters: &[StopFilter]) -> Index {
        build_index(&mut feed(), filters).unwrap()
    }

    fn trip_ids_at(ix: &Index, stop_id: &str) -> Vec<String> {
        let s = ix.stop_index(stop_id).unwrap();
        ix.stop_times_for(s)
            .iter()
            .map(|st| String::from(ix.trip_id(st.trip)))
            .collect()
    }

    #[test]
    fn records_are_compact() {
        assert_eq!(core::mem::size_of::<StopTime>(), 24);
        assert_eq!(core::mem::size_of::<Trip>(), 16);
    }

    #[test]
    fn interner_deduplicates_and_finds() {
        let mut i = Interner::default();
        let a = i.intern("Downtown");
        let b = i.intern("Aurora");
        assert_eq!(i.intern("Downtown"), a);
        assert_ne!(a, b);
        assert_eq!(i.find("Aurora"), Some(b));
        assert_eq!(i.find("Nowhere"), None);
        assert_eq!(i.get(a), "Downtown");
        assert_eq!(i.strings.len(), 2);
        let empty = i.intern("");
        assert_eq!(i.get(empty), "");
        assert_eq!(i.get(b), "Aurora");
    }

    #[test]
    fn final_string_table_holds_only_referenced_strings() {
        // Route/service IDs and filtered-out trips' IDs don't survive.
        let ix = build(&[stop("S1", &["R2"])]);
        let all: Vec<&str> = (0..ix.strings.len() as u32)
            .map(|i| ix.strings.get(Str(i)))
            .collect();
        for s in ["T3", "Galaxy", "Galaxy via 1st"] {
            assert!(all.contains(&s), "{s} missing from {all:?}");
        }
        for s in ["T1", "R2", "WK", "Downtown"] {
            assert!(!all.contains(&s), "{s} should not be in {all:?}");
        }
    }

    #[test]
    fn reads_agency_timezone_and_stop_names() {
        let ix = build(&[stop("S1", &[])]);
        assert_eq!(ix.timezone, chrono_tz::America::Los_Angeles);
        assert_eq!(
            ix.stops,
            vec![Stop {
                id: "S1".into(),
                name: "1st Ave & Pike St".into()
            }]
        );
    }

    #[test]
    fn a_title_replaces_the_stop_name() {
        let mut s1 = stop("S1", &[]);
        s1.title = Some("Pike (southbound)".into());
        assert_eq!(build(&[s1]).stops[0].name, "Pike (southbound)");
    }

    #[test]
    fn keeps_only_configured_stops_sorted_by_departure() {
        let ix = build(&[stop("S1", &[])]);
        assert_eq!(trip_ids_at(&ix, "S1"), vec!["T1", "T3", "T2", "T4", "T5"]);
        assert_eq!(ix.stop_index("S2"), None);
        assert!(ix.stop_times.iter().all(|st| st.stop == 0));
    }

    #[test]
    fn supports_several_stops() {
        let ix = build(&[stop("S2", &[]), stop("S1", &["R3"])]);
        assert_eq!(trip_ids_at(&ix, "S1"), vec!["T4"]);
        assert_eq!(trip_ids_at(&ix, "S2"), vec!["T1", "T3", "T2", "T4"]);
    }

    #[test]
    fn route_filter_drops_other_routes_and_their_trips() {
        let ix = build(&[stop("S1", &["R2"])]);
        assert_eq!(trip_ids_at(&ix, "S1"), vec!["T3"]);
        assert_eq!(ix.trips.len(), 1);
        assert_eq!(ix.routes.len(), 1);
        assert_eq!(ix.routes[0].display_name(), "Galaxy Express");
        assert_eq!(ix.services.len(), 1);
    }

    #[test]
    fn captures_trip_and_stop_details() {
        let ix = build(&[stop("S1", &[])]);
        let s = ix.stop_index("S1").unwrap();
        let t3 = &ix.stop_times_for(s)[1];
        let trip = &ix.trips[t3.trip as usize];
        assert_eq!(ix.str(trip.id), "T3");
        assert_eq!(ix.str(trip.headsign), "Galaxy");
        assert_eq!(trip.direction_id, Some(1));
        assert_eq!(ix.str(t3.stop_headsign), "Galaxy via 1st");
        assert_eq!(ix.headsign(t3), "Galaxy via 1st");
        assert_eq!(t3.arrival_secs, 8 * 3600 + 14 * 60);
        assert_eq!(t3.departure_secs, 8 * 3600 + 15 * 60);
        assert_eq!(t3.stop_sequence, 6);
        let t1 = &ix.stop_times_for(s)[0];
        assert_eq!(ix.headsign(t1), "Downtown");
        let r1 = &ix.routes[usize::from(ix.trips[t1.trip as usize].route)];
        assert_eq!(r1.short_name, "1");
        assert_eq!(r1.agency_id.as_deref(), Some("1"));
        assert_eq!(r1.color.as_deref(), Some("FDB71A"));
        assert_eq!(
            ix.services[usize::from(ix.trips[t1.trip as usize].service)].id,
            "WK"
        );
    }

    #[test]
    fn routes_services_and_trips_are_sorted_by_id() {
        let ix = build(&[stop("S1", &[])]);
        let ids: Vec<&str> = ix.routes.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["R1", "R2", "R3"]);
        let ids: Vec<&str> = ix.services.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["SAT", "WK"]);
        let ids: Vec<&str> = (0..ix.trips.len() as u32).map(|t| ix.trip_id(t)).collect();
        assert_eq!(ids, vec!["T1", "T2", "T3", "T4", "T5"]);
        let t4 = &ix.trips[ix.trip_index("T4").unwrap() as usize];
        assert_eq!(ix.routes[usize::from(t4.route)].id, "R3");
        assert_eq!(ix.services[usize::from(t4.service)].id, "SAT");
    }

    #[test]
    fn flags_first_last_and_pickup_rules_from_whole_trip() {
        let ix = build(&[stop("S1", &[])]);
        let at = |trip: &str| {
            *ix.stop_times
                .iter()
                .find(|st| ix.trip_id(st.trip) == trip)
                .unwrap()
        };
        let t1 = at("T1");
        assert!(!t1.has(StopTime::FIRST_STOP) && !t1.has(StopTime::LAST_STOP));
        let t2 = at("T2");
        assert!(t2.has(StopTime::FIRST_STOP) && !t2.has(StopTime::LAST_STOP));
        assert!(t2.has(StopTime::NO_DROP_OFF) && !t2.has(StopTime::NO_PICKUP));
        let t5 = at("T5");
        assert!(t5.has(StopTime::LAST_STOP) && t5.has(StopTime::NO_PICKUP));
        assert_eq!(t5.departure_secs, 25 * 3600 + 5 * 60);
        assert_eq!(ix.max_secs(), 25 * 3600 + 5 * 60);
    }

    #[test]
    fn keeps_each_trips_whole_schedule() {
        let ix = build(&[stop("S1", &[])]);
        let t3 = ix.trip_index("T3").unwrap();
        assert_eq!(ix.scheduled_at(t3, 5), Some((8 * 3600, 8 * 3600)));
        assert_eq!(
            ix.scheduled_at(t3, 6),
            Some((8 * 3600 + 14 * 60, 8 * 3600 + 15 * 60))
        );
        assert_eq!(
            ix.scheduled_at(t3, 7),
            Some((8 * 3600 + 30 * 60, 8 * 3600 + 30 * 60))
        );
        assert_eq!(ix.scheduled_at(t3, 4), None);
        assert_eq!(ix.scheduled_at(t3, 8), None);
        let t5 = ix.trip_index("T5").unwrap();
        assert_eq!(
            ix.scheduled_at(t5, 2),
            Some((25 * 3600 + 5 * 60, 25 * 3600 + 5 * 60))
        );
    }

    #[test]
    fn trips_with_the_same_running_times_share_a_pattern() {
        let mut g = feed();
        g.0.insert(
            "stop_times.txt",
            b"trip_id,arrival_time,departure_time,stop_id,stop_sequence\n\
T1,08:00:00,08:00:00,S3,1\nT1,08:10:00,08:10:00,S1,2\nT1,08:20:00,08:20:00,S2,3\n\
T2,09:00:00,09:00:00,S3,1\nT2,09:10:00,09:10:00,S1,2\nT2,09:20:00,09:20:00,S2,3\n\
T3,10:00:00,10:00:00,S3,1\nT3,10:12:00,10:12:00,S1,2\n",
        );
        let ix = build_index(&mut g, &[stop("S1", &[])]).unwrap();
        let sched = |t: &str| ix.trip_schedules[ix.trip_index(t).unwrap() as usize];
        assert_eq!(sched("T1").pattern, sched("T2").pattern);
        assert_ne!(sched("T1").pattern, sched("T3").pattern);
        assert_eq!(sched("T2").start_secs, 9 * 3600);
        assert_eq!(ix.patterns.len(), 2);
        let t2 = ix.trip_index("T2").unwrap();
        assert_eq!(
            ix.scheduled_at(t2, 3),
            Some((9 * 3600 + 20 * 60, 9 * 3600 + 20 * 60))
        );
    }

    #[test]
    fn schedules_survive_unsorted_and_interleaved_stop_times() {
        // GTFS doesn't require rows to be grouped by trip or sorted.
        let mut g = feed();
        g.0.insert(
            "stop_times.txt",
            b"trip_id,arrival_time,departure_time,stop_id,stop_sequence\n\
T1,08:20:00,08:20:00,S2,3\nT3,08:14:00,08:15:00,S1,6\nT1,08:10:00,08:10:00,S1,2\n\
T3,08:00:00,08:00:00,S3,5\nT1,08:00:00,08:00:00,S3,1\n",
        );
        let ix = build_index(&mut g, &[stop("S1", &[])]).unwrap();
        let t1 = ix.trip_index("T1").unwrap();
        assert_eq!(ix.scheduled_at(t1, 1), Some((8 * 3600, 8 * 3600)));
        assert_eq!(
            ix.scheduled_at(t1, 3),
            Some((8 * 3600 + 20 * 60, 8 * 3600 + 20 * 60))
        );
        let st = ix.stop_times.iter().find(|st| st.trip == t1).unwrap();
        assert!(!st.has(StopTime::FIRST_STOP) && !st.has(StopTime::LAST_STOP));
        let t3 = ix.trip_index("T3").unwrap();
        assert_eq!(ix.scheduled_at(t3, 5), Some((8 * 3600, 8 * 3600)));
        let st = ix.stop_times.iter().find(|st| st.trip == t3).unwrap();
        assert!(st.has(StopTime::LAST_STOP));
    }

    fn visit(ix: &Index, trip: &str) -> StopTime {
        *ix.stop_times
            .iter()
            .find(|st| ix.trip_id(st.trip) == trip)
            .unwrap()
    }

    #[test]
    fn untimed_stops_are_interpolated_by_shape_distance() {
        // S1 is a quarter of the way (by shape_dist_traveled) from S3 at
        // 08:00 to S2 at 08:20.
        let mut g = feed();
        g.0.insert(
            "stop_times.txt",
            b"trip_id,arrival_time,departure_time,stop_id,stop_sequence,shape_dist_traveled\n\
T1,08:00:00,08:00:00,S3,1,0\nT1,,,S1,2,300\nT1,08:20:00,08:20:00,S2,3,1200\n",
        );
        let ix = build_index(&mut g, &[stop("S1", &[])]).unwrap();
        let t1 = visit(&ix, "T1");
        assert_eq!(
            (t1.arrival_secs, t1.departure_secs),
            (8 * 3600 + 300, 8 * 3600 + 300)
        );
        let t = ix.trip_index("T1").unwrap();
        assert_eq!(
            ix.scheduled_at(t, 2),
            Some((8 * 3600 + 300, 8 * 3600 + 300))
        );
    }

    #[test]
    fn interpolation_runs_from_the_previous_departure_to_the_next_arrival() {
        let mut g = feed();
        g.0.insert(
            "stop_times.txt",
            b"trip_id,arrival_time,departure_time,stop_id,stop_sequence,shape_dist_traveled\n\
T1,07:55:00,08:00:00,S3,1,0\nT1,,,S1,2,500\nT1,08:10:00,08:12:00,S2,3,1000\n",
        );
        let ix = build_index(&mut g, &[stop("S1", &[])]).unwrap();
        assert_eq!(visit(&ix, "T1").departure_secs, 8 * 3600 + 300);
    }

    #[test]
    fn without_shape_distances_untimed_stops_use_straight_line_distance_like_oba() {
        // Along one meridian: S1 is 1.0 of 3.9 units from S3 to S2, so
        // 1200 s * 1/3.9 = 307.69 s, truncated like OneBusAway to 307.
        let mut g = feed();
        g.0.insert(
            "stops.txt",
            b"stop_id,stop_name,stop_lat,stop_lon\n\
S1,Pike,47.6010,-122.33\nS2,Pine,47.6039,-122.33\nS3,Far,47.6000,-122.33\n",
        );
        g.0.insert(
            "stop_times.txt",
            b"trip_id,arrival_time,departure_time,stop_id,stop_sequence\n\
T1,08:00:00,08:00:00,S3,1\nT1,,,S1,2\nT1,08:20:00,08:20:00,S2,3\n\
T3,08:00:00,08:00:00,S3,5\nT3,08:14:00,08:15:00,S1,6\n",
        );
        let ix = build_index(&mut g, &[stop("S1", &[])]).unwrap();
        assert_eq!(visit(&ix, "T1").departure_secs, 8 * 3600 + 307);
        // Fully timed trips are unaffected.
        assert_eq!(visit(&ix, "T3").departure_secs, 8 * 3600 + 15 * 60);
        // Helper stop IDs read for distances don't stay in the string table.
        let all: Vec<&str> = (0..ix.strings.len() as u32)
            .map(|i| ix.strings.get(Str(i)))
            .collect();
        assert!(!all.contains(&"S3"), "{all:?}");
    }

    #[test]
    fn untimed_stops_outside_the_timed_range_are_dropped() {
        // GTFS requires a trip's first and last stops to be timed; a trip
        // that breaks that rule can't be interpolated at its ends.
        let mut g = feed();
        g.0.insert(
            "stop_times.txt",
            b"trip_id,arrival_time,departure_time,stop_id,stop_sequence,shape_dist_traveled\n\
T1,08:00:00,08:00:00,S3,1,0\nT1,08:10:00,08:10:00,S2,2,500\nT1,,,S1,3,900\n\
T3,08:14:00,08:15:00,S1,6,0\n",
        );
        let ix = build_index(&mut g, &[stop("S1", &[])]).unwrap();
        assert_eq!(trip_ids_at(&ix, "S1"), vec!["T3"]);
    }

    const FREQUENCIES: &[u8] = b"trip_id,start_time,end_time,headway_secs,exact_times\n\
T2,09:00:00,10:00:00,1200,1\nT9,06:00:00,07:00:00,600,0\nT3,06:00:00,07:00:00,600,0\n";

    #[test]
    fn reads_frequencies_of_kept_trips() {
        let mut g = feed();
        g.0.insert("frequencies.txt", FREQUENCIES);
        let ix = build_index(&mut g, &[stop("S1", &["R1"])]).unwrap();
        let t2 = ix.trip_index("T2").unwrap();
        assert_eq!(
            ix.frequencies,
            vec![Frequency {
                trip: t2,
                start_secs: 9 * 3600,
                end_secs: 10 * 3600,
                headway_secs: 1200,
                exact_times: true,
            }]
        );
        assert_eq!(ix.frequencies_for(t2).len(), 1);
        assert!(ix.frequencies_for(ix.trip_index("T1").unwrap()).is_empty());
        // Frequency trips run past their template: up to 10:00 + 0 at S1.
        assert_eq!(ix.max_secs(), 25 * 3600 + 5 * 60);
    }

    #[test]
    fn malformed_frequency_rows_are_skipped_not_fatal() {
        // frequencies.txt used to be ignored; one bad row mustn't take the
        // whole board down now.
        let mut g = feed();
        g.0.insert(
            "frequencies.txt",
            b"trip_id,start_time,end_time,headway_secs,exact_times\n\
T2,10:00:00,09:00:00,600,0\nT2,09:00:00,10:00:00,0,0\nT2,,10:00:00,600,0\n\
T2,11:00:00,12:00:00,600,0\n",
        );
        let ix = build_index(&mut g, &[stop("S1", &[])]).unwrap();
        let starts: Vec<u32> = ix.frequencies.iter().map(|f| f.start_secs).collect();
        assert_eq!(starts, vec![11 * 3600]);
    }

    #[test]
    fn frequencies_txt_is_optional() {
        assert!(build(&[stop("S1", &[])]).frequencies.is_empty());
    }

    #[test]
    fn reads_calendars_and_exceptions() {
        let ix = build(&[stop("S1", &[])]);
        let wk = ix.services.iter().find(|s| s.id == "WK").unwrap();
        assert_eq!(wk.weekdays, 0b0011111);
        assert_eq!(wk.start_date, NaiveDate::from_ymd_opt(2026, 1, 1));
        assert_eq!(
            wk.removed,
            vec![NaiveDate::from_ymd_opt(2026, 11, 26).unwrap()]
        );
        let sat = ix.services.iter().find(|s| s.id == "SAT").unwrap();
        assert_eq!(sat.weekdays, 0b0100000);
        assert_eq!(
            sat.added,
            vec![NaiveDate::from_ymd_opt(2026, 11, 26).unwrap()]
        );
    }

    #[test]
    fn calendar_dates_alone_is_enough() {
        let mut g = feed();
        g.0.remove("calendar.txt");
        let ix = build_index(&mut g, &[stop("S1", &["R3"])]).unwrap();
        assert_eq!(ix.services[0].weekdays, 0);
        assert_eq!(ix.services[0].added.len(), 1);
    }

    #[test]
    fn looks_up_trips() {
        let ix = build(&[stop("S1", &[])]);
        assert_eq!(ix.trip_id(ix.trip_index("T4").unwrap()), "T4");
        assert_eq!(ix.trip_index("nope"), None);
    }

    #[test]
    fn unknown_stop_is_an_error() {
        let err = build_index(&mut feed(), &[stop("NOPE", &[])]).unwrap_err();
        assert_eq!(err, Error::UnknownStop("NOPE".into()));
    }

    #[test]
    fn missing_required_file_is_an_error() {
        let mut g = feed();
        g.0.remove("stop_times.txt");
        assert_eq!(
            build_index(&mut g, &[stop("S1", &[])]).unwrap_err(),
            Error::MissingFile("stop_times.txt")
        );
    }

    #[test]
    fn missing_route_is_an_error() {
        let mut g = feed();
        g.0.insert("routes.txt", b"route_id,route_short_name\nR1,1\n");
        assert_eq!(
            build_index(&mut g, &[stop("S1", &[])]).unwrap_err(),
            Error::InvalidField {
                file: "trips.txt",
                line: 0,
                column: "route_id"
            }
        );
    }

    #[test]
    fn unknown_timezone_is_an_error() {
        let mut g = feed();
        g.0.insert("agency.txt", b"agency_timezone\nMars/Olympus_Mons\n");
        assert_eq!(
            build_index(&mut g, &[stop("S1", &[])]).unwrap_err(),
            Error::UnknownTimezone("Mars/Olympus_Mons".into())
        );
    }

    #[test]
    fn differing_agency_timezones_are_an_error() {
        let mut g = feed();
        g.0.insert(
            "agency.txt",
            b"agency_timezone\nAmerica/Los_Angeles\nAmerica/New_York\n",
        );
        assert_eq!(
            build_index(&mut g, &[stop("S1", &[])]).unwrap_err(),
            Error::MixedTimezones("America/Los_Angeles".into(), "America/New_York".into())
        );
        // Repeating the same timezone is fine.
        g.0.insert(
            "agency.txt",
            b"agency_timezone\nAmerica/Los_Angeles\nAmerica/Los_Angeles\n",
        );
        assert!(build_index(&mut g, &[stop("S1", &[])]).is_ok());
    }

    #[test]
    fn a_duplicate_configured_stop_is_an_error() {
        let mut g = feed();
        g.0.insert(
            "stops.txt",
            b"stop_id,stop_name\nS1,First\nS2,Pine\nS1,Second\n",
        );
        assert_eq!(
            build_index(&mut g, &[stop("S1", &[]), stop("S2", &[])]).unwrap_err(),
            Error::DuplicateStop("S1".into())
        );
    }

    #[test]
    fn untimed_stops_with_invalid_coordinates_are_not_interpolated() {
        let invalid_stops: [&'static [u8]; 4] = [
            b"stop_id,stop_name,stop_lat,stop_lon\n\
S1,Pike,NaN,-122.33\nS2,Pine,47.6039,-122.33\nS3,Far,47.6000,-122.33\n",
            b"stop_id,stop_name,stop_lat,stop_lon\n\
S1,Pike,47.6,181\nS2,Pine,47.6039,-122.33\nS3,Far,47.6000,-122.33\n",
            b"stop_id,stop_name,stop_lat,stop_lon\n\
S1,Pike,95,-122.33\nS2,Pine,47.6039,-122.33\nS3,Far,47.6000,-122.33\n",
            b"stop_id,stop_name,stop_lat,stop_lon\n\
S1,Pike,inf,-122.33\nS2,Pine,47.6039,-122.33\nS3,Far,47.6000,-122.33\n",
        ];
        for stops in invalid_stops {
            let mut g = feed();
            g.0.insert("stops.txt", stops);
            g.0.insert(
                "stop_times.txt",
                b"trip_id,arrival_time,departure_time,stop_id,stop_sequence\n\
T1,08:00:00,08:00:00,S3,1\nT1,,,S1,2\nT1,08:20:00,08:20:00,S2,3\n\
T3,08:00:00,08:00:00,S3,5\nT3,08:14:00,08:15:00,S1,6\n",
            );
            let ix = build_index(&mut g, &[stop("S1", &[])]).unwrap();
            assert_eq!(trip_ids_at(&ix, "S1"), vec!["T3"]);
        }
    }

    #[test]
    fn calendar_weekdays_must_be_zero_or_one() {
        let mut g = feed();
        g.0.insert(
            "calendar.txt",
            b"service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\n\
WK,2,1,1,1,1,0,0,20260101,20261231\n",
        );
        assert_eq!(
            build_index(&mut g, &[stop("S1", &[])]).unwrap_err(),
            Error::InvalidField {
                file: "calendar.txt",
                line: 2,
                column: "monday"
            }
        );
    }

    #[test]
    fn calendar_end_date_must_not_precede_start_date() {
        let mut g = feed();
        g.0.insert(
            "calendar.txt",
            b"service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\n\
WK,1,1,1,1,1,0,0,20261231,20260101\n",
        );
        assert_eq!(
            build_index(&mut g, &[stop("S1", &[])]).unwrap_err(),
            Error::InvalidField {
                file: "calendar.txt",
                line: 2,
                column: "end_date"
            }
        );
    }

    #[test]
    fn bad_times_are_reported_with_line_numbers() {
        let mut g = feed();
        g.0.insert(
            "stop_times.txt",
            b"trip_id,arrival_time,departure_time,stop_id,stop_sequence\nT1,8am,08:00:00,S1,1\n",
        );
        assert_eq!(
            build_index(&mut g, &[stop("S1", &[])]).unwrap_err(),
            Error::InvalidField {
                file: "stop_times.txt",
                line: 2,
                column: "arrival_time"
            }
        );
    }
}
