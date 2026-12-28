//! Compact indexes for a few stops, built from the database.
//!
//! The core builds an [`Index`] by streaming GTFS files through a
//! [`GtfsSource`]. Here the source is the database: each "file" is a small
//! CSV holding only the rows a build for the requested stops reads (the
//! stops, every trip serving them with all of its stop times, and those
//! trips' routes, services, and frequencies). The core then builds the same
//! index it would from the whole zip, in milliseconds.

use std::collections::HashSet;
use std::fmt::Write;

use oba_pocket_core::alerts::Place;
use oba_pocket_core::{Error as CoreError, GtfsSource, Index, StopFilter, build_index};
use rusqlite::types::ValueRef;
use rusqlite::{OptionalExtension, Row, params_from_iter};

use crate::{Error, FeedDb};

/// What riders see under a stop's name: its number and which way its buses
/// go.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StopLabel {
    /// GTFS `stop_code`.
    pub code: Option<String>,
    /// `N`, `NE`, … `NW`, as [`Stop::direction`](crate::Stop::direction).
    pub direction: Option<String>,
}

impl FeedDb {
    /// A compact index for one stop, every route.
    pub fn index_for_stop(&self, stop_id: &str) -> Result<Index, Error> {
        self.index_for_stops(&[StopFilter {
            stop_id: stop_id.into(),
            routes: Vec::new(),
            title: None,
        }])
    }

    /// The stop's number (`stop_code`) and direction, or `None` if it isn't
    /// in the schedule as [`index_for_stop`](Self::index_for_stop) needs: a
    /// stop with no coordinates (so not on the map) counts, but one that
    /// only `stop_times.txt` mentions (not in `stops.txt`, so no name)
    /// doesn't.
    pub fn stop_label(&self, stop_id: &str) -> Result<Option<StopLabel>, Error> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT code, direction FROM stops WHERE stop_id = ?1 AND name IS NOT NULL",
        )?;
        Ok(stmt
            .query_row([stop_id], |r| {
                Ok(StopLabel {
                    code: r.get(0)?,
                    direction: r.get(1)?,
                })
            })
            .optional()?)
    }

    /// The stop as service alerts see it: its station, and the agencies
    /// whose routes call there. Empty for a stop that isn't in the feed.
    pub fn alert_place(&self, stop_id: &str) -> Result<Place, Error> {
        let station = self
            .conn
            .prepare_cached("SELECT parent_station FROM stops WHERE stop_id = ?1")?
            .query_row([stop_id], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten()
            .filter(|s| !s.is_empty());
        let agencies = self
            .conn
            .prepare_cached(
                "SELECT DISTINCT r.agency_id FROM stops s
                 JOIN stop_routes sr ON sr.stop = s.id
                 JOIN routes r ON r.id = sr.route
                 WHERE s.stop_id = ?1 AND r.agency_id IS NOT NULL AND r.agency_id != ''
                 ORDER BY r.agency_id",
            )?
            .query_map([stop_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(Place {
            stop_id: stop_id.into(),
            station,
            agencies,
        })
    }

    /// A compact index for `filters`, as
    /// [`build_index`](oba_pocket_core::build_index) would build from the
    /// whole feed. A stop that isn't in the feed is an
    /// [`UnknownStop`](oba_pocket_core::Error::UnknownStop) error.
    pub fn index_for_stops(&self, filters: &[StopFilter]) -> Result<Index, Error> {
        let ids: Vec<&str> = filters.iter().map(|f| f.stop_id.as_str()).collect();
        let ph = (1..=ids.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(",");
        // Every trip with a visit at one of the stops, and all of those
        // trips' stop times, found through each trip's row range.
        let with = format!(
            "WITH wanted (trip) AS (SELECT DISTINCT st.trip FROM stop_times st \
             JOIN stops s ON s.id = st.stop WHERE s.stop_id IN ({ph})), \
             wanted_trips AS (SELECT t.* FROM wanted w JOIN trips t ON t.id = w.trip), \
             visits AS (SELECT st.rowid AS row, st.* FROM wanted_trips t \
             JOIN stop_times st ON st.rowid BETWEEN t.first_row AND t.last_row \
             AND st.trip = t.id) "
        );
        let mut feed = MiniFeed::default();
        let mut file = |name: &'static str, header: &str, sql: &str| -> Result<(), Error> {
            let mut csv = Csv::new(header);
            self.each_row(&format!("{with}{sql}"), &ids, |r| {
                csv.row(r, r.as_ref().column_count())
            })?;
            feed.0.push((name, csv.0));
            Ok(())
        };
        file(
            "trips.txt",
            "route_id,service_id,trip_id,trip_headsign,direction_id",
            "SELECT route_id, service_id, trip_id, headsign, direction_id FROM wanted_trips",
        )?;
        file(
            "routes.txt",
            "route_id,agency_id,route_short_name,route_long_name,route_type,route_color,route_text_color",
            "SELECT route_id, agency_id, short_name, long_name, route_type, color, text_color FROM routes \
             WHERE route_id IN (SELECT route_id FROM wanted_trips)",
        )?;
        file(
            "calendar.txt",
            "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,\
             start_date,end_date",
            "SELECT service_id, days & 1, days >> 1 & 1, days >> 2 & 1, days >> 3 & 1, \
             days >> 4 & 1, days >> 5 & 1, days >> 6 & 1, start_date, end_date FROM calendar \
             WHERE service_id IN (SELECT service_id FROM wanted_trips)",
        )?;
        file(
            "calendar_dates.txt",
            "service_id,date,exception_type",
            "SELECT service_id, date, exception_type FROM calendar_dates \
             WHERE service_id IN (SELECT service_id FROM wanted_trips) ORDER BY rowid",
        )?;
        file(
            "frequencies.txt",
            "trip_id,start_time,end_time,headway_secs,exact_times",
            &format!(
                "SELECT t.trip_id, {}, {}, f.headway, f.exact FROM frequencies f \
                 JOIN wanted_trips t ON t.id = f.trip ORDER BY f.rowid",
                time_sql("f.start"),
                time_sql("f.end")
            ),
        )?;

        // stop_times.txt, and stops.txt with every stop of the trips (the
        // core needs their coordinates to interpolate untimed visits) as
        // well as the requested ones.
        let mut stop_times = Csv::new(
            "trip_id,arrival_time,departure_time,stop_id,stop_sequence,stop_headsign,\
             pickup_type,drop_off_type,shape_dist_traveled",
        );
        let mut stops = Csv::new("stop_id,stop_name,stop_lat,stop_lon");
        let mut seen = HashSet::new();
        // Columns 0-8 are the stop time; 9 is the stop's row, and 10-13 its
        // stops.txt row (without a name if stops.txt lacks it).
        let stop_columns = |r: &Row<'_>, seen: &mut HashSet<i64>, stops: &mut Csv| {
            if seen.insert(r.get::<_, i64>(9)?) && r.get_ref(11)? != ValueRef::Null {
                stops.row_from(r, 10, 4)?;
            }
            Ok(())
        };
        self.each_row(
            &format!(
                "{with}SELECT t.trip_id, {}, {}, s.stop_id, v.seq, v.headsign, \
                 CASE WHEN v.no_pickup THEN 1 END, CASE WHEN v.no_drop_off THEN 1 END, v.dist, \
                 s.id, s.stop_id, s.name, s.lat, s.lon FROM visits v \
                 JOIN trips t ON t.id = v.trip JOIN stops s ON s.id = v.stop \
                 ORDER BY v.trip, v.row",
                time_sql("v.arrival"),
                time_sql("v.departure")
            ),
            &ids,
            |r| {
                stop_times.row(r, 9)?;
                stop_columns(r, &mut seen, &mut stops)
            },
        )?;
        self.each_row(
            &format!(
                "SELECT NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, \
                 id, stop_id, name, lat, lon FROM stops WHERE stop_id IN ({ph})"
            ),
            &ids,
            |r| stop_columns(r, &mut seen, &mut stops),
        )?;
        feed.0.push(("stop_times.txt", stop_times.0));
        feed.0.push(("stops.txt", stops.0));
        let mut agency = Csv::new("agency_timezone");
        agency.field(ValueRef::Text(self.meta.timezone.as_bytes()));
        agency.0.push('\n');
        feed.0.push(("agency.txt", agency.0));

        Ok(build_index(&mut feed, filters)?)
    }

    /// Runs `sql` with `ids` as its parameters, calling `f` for each row.
    fn each_row(
        &self,
        sql: &str,
        ids: &[&str],
        mut f: impl FnMut(&Row<'_>) -> rusqlite::Result<()>,
    ) -> Result<(), Error> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        let mut rows = stmt.query(params_from_iter(ids))?;
        while let Some(r) = rows.next()? {
            f(r)?;
        }
        Ok(())
    }
}

/// Seconds since the start of the service day in `column` as `HH:MM:SS`,
/// NULL for NULL.
fn time_sql(column: &str) -> String {
    format!(
        "CASE WHEN {column} IS NOT NULL THEN \
         printf('%02d:%02d:%02d', {column} / 3600, {column} / 60 % 60, {column} % 60) END"
    )
}

/// A CSV file being written. Values are written as the feed would write
/// them: NULL as a blank field, a number as the shortest text that parses
/// back to it.
struct Csv(String);

impl Csv {
    fn new(header: &str) -> Self {
        Csv(format!("{header}\n"))
    }

    /// Writes the first `n` columns of `r` as a row.
    fn row(&mut self, r: &Row<'_>, n: usize) -> rusqlite::Result<()> {
        self.row_from(r, 0, n)
    }

    /// Writes `n` columns of `r`, starting at `first`, as a row.
    fn row_from(&mut self, r: &Row<'_>, first: usize, n: usize) -> rusqlite::Result<()> {
        for i in first..first + n {
            if i > first {
                self.0.push(',');
            }
            self.field(r.get_ref(i)?);
        }
        self.0.push('\n');
        Ok(())
    }

    fn field(&mut self, value: ValueRef<'_>) {
        // Writing to a String can't fail.
        let _ = match value {
            ValueRef::Integer(n) => write!(self.0, "{n}"),
            ValueRef::Real(x) => write!(self.0, "{x}"),
            ValueRef::Text(t) => {
                let t = String::from_utf8_lossy(t);
                if t.contains([',', '"', '\n', '\r']) {
                    write!(self.0, "\"{}\"", t.replace('"', "\"\""))
                } else {
                    self.0.push_str(&t);
                    Ok(())
                }
            }
            ValueRef::Null | ValueRef::Blob(_) => Ok(()),
        };
    }
}

/// GTFS files held in memory, by name.
#[derive(Debug, Default)]
pub(crate) struct MiniFeed(pub(crate) Vec<(&'static str, String)>);

impl GtfsSource for MiniFeed {
    type Reader<'a> = &'a [u8];

    fn open(&mut self, file: &'static str) -> Result<Option<&[u8]>, CoreError> {
        Ok(self
            .0
            .iter()
            .find(|(name, _)| *name == file)
            .map(|(_, body)| body.as_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;
    use oba_pocket_core::realtime::{
        StopRelationship, StopTimeEvent, StopTimeUpdate, TripRelationship, TripUpdate,
        VehiclePosition,
    };
    use oba_pocket_core::{Query, Realtime, arrivals, build_index};

    use super::*;
    use crate::testutil::{
        FILES, MONDAY_2PM, db_of, fixture_db, mem_gtfs, with_stop_times_reordered,
    };

    fn filter(stop_id: &str, routes: &[&str]) -> StopFilter {
        StopFilter {
            stop_id: stop_id.into(),
            routes: routes.iter().map(|r| r.to_string()).collect(),
            title: None,
        }
    }

    const HOUR: i64 = 3600;
    const DAY: i64 = 86_400;

    /// Times that exercise every kind of trip in the fixture: frequencies in
    /// the morning, untimed stops in the afternoon, after midnight,
    /// Saturday, Thanksgiving (Saturday service), and Christmas (a service
    /// only in calendar_dates).
    fn times() -> Vec<i64> {
        let monday = MONDAY_2PM - 14 * HOUR;
        let mut out = vec![
            monday + 6 * HOUR + 10 * 60,
            monday + 8 * HOUR + 59 * 60,
            MONDAY_2PM,
            MONDAY_2PM + 15 * 60,
            MONDAY_2PM + HOUR + 10 * 60,
            monday + 25 * HOUR,
            MONDAY_2PM - 2 * DAY - 4 * HOUR,
            MONDAY_2PM - 4 * DAY - 4 * HOUR + 5 * 60,
            MONDAY_2PM + 25 * DAY - 2 * HOUR,
        ];
        out.sort_unstable();
        out
    }

    fn date(y: i32, m: u32, d: u32) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(y, m, d)
    }

    /// Delays, an absolute time elsewhere on a trip, a cancellation, a
    /// skipped stop, and a vehicle position.
    fn realtime() -> Realtime {
        let monday = date(2026, 11, 30);
        Realtime {
            trip_updates: vec![
                TripUpdate {
                    trip_id: "7-1".into(),
                    start_date: monday,
                    timestamp: Some(MONDAY_2PM),
                    stop_time_updates: vec![StopTimeUpdate {
                        stop_sequence: Some(3),
                        arrival: Some(StopTimeEvent {
                            delay: None,
                            time: Some(MONDAY_2PM + 23 * 60),
                        }),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                TripUpdate {
                    trip_id: "E-1".into(),
                    start_date: monday,
                    relationship: TripRelationship::Canceled,
                    timestamp: Some(MONDAY_2PM),
                    ..Default::default()
                },
                TripUpdate {
                    trip_id: "7-2".into(),
                    start_date: monday,
                    timestamp: Some(MONDAY_2PM + HOUR),
                    delay: Some(240),
                    stop_time_updates: vec![StopTimeUpdate {
                        stop_id: Some("1001".into()),
                        relationship: StopRelationship::Skipped,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                TripUpdate {
                    trip_id: "F-2".into(),
                    start_date: monday,
                    start_time: Some(6 * 3600 + 15 * 60),
                    timestamp: Some(MONDAY_2PM - 8 * HOUR),
                    delay: Some(120),
                    ..Default::default()
                },
            ],
            vehicles: vec![VehiclePosition {
                trip_id: "7-1".into(),
                start_date: monday,
                vehicle_id: Some("bus 42".into()),
                current_stop_sequence: Some(2),
                timestamp: Some(MONDAY_2PM),
                ..Default::default()
            }],
        }
    }

    /// Arrivals from `index_for_stops` match arrivals from the index built
    /// straight from the zip, for every stop, time, and window.
    fn assert_parity(filters: &[StopFilter]) {
        assert_parity_in(&FILES, filters);
    }

    fn assert_parity_in(files: &[(&'static str, &'static str)], filters: &[StopFilter]) {
        let (_dir, db) = db_of(files);
        let from_zip = build_index(&mut mem_gtfs(files), filters).unwrap();
        let from_db = db.index_for_stops(filters).unwrap();
        assert_eq!(from_db.stops, from_zip.stops);
        assert_eq!(from_db.routes, from_zip.routes);
        let mut compared = 0;
        for rt in [Realtime::default(), realtime()] {
            for now in times() {
                for (before, after) in [(5, 35), (60, 600)] {
                    for f in filters {
                        let q = Query {
                            stop_id: &f.stop_id,
                            now,
                            minutes_before: before,
                            minutes_after: after,
                        };
                        let want = arrivals(&from_zip, &rt, &q);
                        let got = arrivals(&from_db, &rt, &q);
                        assert_eq!(got, want, "stop {} at {now}", f.stop_id);
                        compared += want.len();
                    }
                }
            }
        }
        assert!(compared > 0, "the times should find some arrivals");
    }

    #[test]
    fn arrivals_match_the_zip_for_each_stop() {
        for stop in ["1000", "1001", "1002", "1500", "2000", "3000", "3001"] {
            assert_parity(&[filter(stop, &[])]);
        }
    }

    #[test]
    fn arrivals_match_the_zip_for_several_stops_with_route_filters() {
        let mut titled = filter("1001", &[]);
        titled.title = Some("Pine (NB)".into());
        assert_parity(&[
            filter("1000", &["100", "400"]),
            titled,
            filter("3000", &["400"]),
        ]);
    }

    #[test]
    fn arrivals_match_when_trips_rows_are_not_together() {
        let all: Vec<StopFilter> = ["1000", "1001", "1002", "3000"]
            .into_iter()
            .map(|s| filter(s, &[]))
            .collect();
        // One trip split in two: its row range spans other trips' rows.
        let split = with_stop_times_reordered(|rows| {
            let first = rows.remove(0);
            rows.push(first);
        });
        assert_parity_in(&split, &all);
        // Every trip scattered.
        let scattered = with_stop_times_reordered(|rows| {
            rows.sort_by_key(|r| r.split(',').nth(3).unwrap_or(""));
        });
        assert_parity_in(&scattered, &all);
    }

    #[test]
    fn the_index_holds_only_what_the_stop_needs() {
        let (_dir, db) = fixture_db();
        let ix = db.index_for_stop("1002").unwrap();
        assert_eq!(ix.stops.len(), 1);
        assert_eq!(ix.trips.len(), 1);
        assert_eq!(ix.routes[0].long_name, "Galaxy Express");
        let q = Query::new("1002", MONDAY_2PM - 2 * DAY - 4 * HOUR);
        let rt = Realtime::default();
        let found = arrivals(&ix, &rt, &q);
        assert_eq!(found[0].headsign, "Galaxy via 3rd");
    }

    #[test]
    fn alert_place_has_the_stops_station_and_agencies() {
        let (_dir, db) = fixture_db();
        assert_eq!(
            db.alert_place("1000").unwrap(),
            Place {
                stop_id: "1000".into(),
                station: Some("1003".into()),
                agencies: vec!["1".into()],
            }
        );
        assert_eq!(db.alert_place("1001").unwrap().station, None);
        // The station itself, where no route calls, and a stop not in the feed.
        assert_eq!(db.alert_place("1003").unwrap(), Place::stop("1003"));
        assert_eq!(db.alert_place("nowhere").unwrap(), Place::stop("nowhere"));
    }

    #[test]
    fn stop_label_agrees_with_index_for_stop() {
        let files: Vec<(&str, String)> = FILES
            .iter()
            .map(|&(name, body)| match name {
                // 1001 without coordinates; 1002 only in stop_times.txt.
                "stops.txt" => (
                    name,
                    body.replace("47.6110,-122.3390", ",")
                        .lines()
                        .filter(|l| !l.starts_with("1002,"))
                        .map(|l| format!("{l}\n"))
                        .collect(),
                ),
                _ => (name, body.to_owned()),
            })
            .collect();
        let files: Vec<(&str, &str)> = files.iter().map(|(n, b)| (*n, b.as_str())).collect();
        let (_dir, db) = db_of(&files);
        // Off the map, so `stop` doesn't find it.
        assert_eq!(db.stop("1001").unwrap(), None);
        for id in ["1000", "1001", "1002", "nope"] {
            assert_eq!(
                db.stop_label(id).unwrap().is_some(),
                db.index_for_stop(id).is_ok(),
                "stop {id}"
            );
        }
        assert_eq!(
            db.stop_label("1001").unwrap(),
            Some(StopLabel {
                code: Some("1001".into()),
                direction: None,
            })
        );
        assert_eq!(db.stop_label("1002").unwrap(), None);
    }

    #[test]
    fn unknown_stops_are_reported() {
        let (_dir, db) = fixture_db();
        for id in ["nope", "9999"] {
            assert!(matches!(
                db.index_for_stop(id),
                Err(Error::Gtfs(oba_pocket_core::Error::UnknownStop(s))) if s == id
            ));
        }
    }
}
