//! Service alerts for the board: which of the feed's each configured stop's
//! riders should see, as the phone apps choose them.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use oba_pocket_core::alerts::{Alert, Place, decode_alerts};
use oba_pocket_core::csv::{CsvReader, Record};
use oba_pocket_core::file::ReadSource;
use oba_pocket_core::{GtfsSource, Index};
use serde::Serialize;

use crate::config::Feeds;
use crate::fetch;
use crate::gtfs_zip::ZipGtfs;

/// An alert in the rider's language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub id: String,
    pub title: String,
    pub body: Option<String>,
    pub url: Option<String>,
}

impl Notice {
    /// `None` for an alert with no words to show.
    fn new(alert: &Alert, languages: &[&str]) -> Option<Notice> {
        let header = alert.header.pick(languages);
        let description = alert.description.pick(languages);
        let (title, body) = match (header, description) {
            (Some(header), description) => (header, description.filter(|d| *d != header)),
            (None, Some(description)) => (description, None),
            (None, None) => return None,
        };
        Some(Notice {
            id: alert.id.clone(),
            title: title.into(),
            body: body.map(Into::into),
            url: alert
                .url
                .pick(languages)
                .filter(|u| fetch::is_url(u))
                .map(Into::into),
        })
    }

    /// The board's line for the alert. It's the agency's text going to a
    /// terminal, so no line breaks or control codes.
    pub fn line(&self) -> String {
        let words: Vec<&str> = self
            .title
            .split(|c: char| c.is_whitespace() || c.is_control())
            .filter(|word| !word.is_empty())
            .collect();
        format!("  Alert: {}\n", words.join(" "))
    }
}

/// The alerts in effect at `now` for each of `places`, in their order. All
/// empty without an alerts feed, or (with a warning) when it can't be read.
pub fn for_stops(feeds: &Feeds, index: &Index, places: &[Place], now: i64) -> Vec<Vec<Notice>> {
    let alerts = match &feeds.alerts {
        Some(src) => fetch::open(src, &feeds.headers)
            .and_then(|body| {
                decode_alerts(ReadSource(body), |alert| {
                    alert.active_at(now) && places.iter().any(|p| alert.affects(index, p))
                })
                .with_context(|| format!("decoding {src}"))
            })
            .unwrap_or_else(|e| {
                eprintln!("warning: no service alerts: {e:#}");
                Vec::new()
            }),
        None => Vec::new(),
    };
    let locale = locale();
    let languages: Vec<&str> = locale.iter().map(String::as_str).collect();
    places
        .iter()
        .map(|place| {
            alerts
                .iter()
                .filter(|a| a.affects(index, place))
                .filter_map(|a| Notice::new(a, &languages))
                .collect()
        })
        .collect()
}

/// The terminal's language as a BCP-47 code (`es_MX.UTF-8` is `es-MX`).
fn locale() -> Option<String> {
    let value = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))?;
    let code = value.split(['.', '@']).next()?;
    Some(code.replace('_', "-"))
}

/// Each of `index`'s stops with its station and agencies, read from the
/// static zip. If they can't be read, alerts still match by stop, route and
/// trip.
pub fn places(zip: &Path, index: &Index) -> Vec<Place> {
    read_places(zip, index).unwrap_or_else(|e| {
        eprintln!("warning: station and agency alerts may be off: {e:#}");
        index.stops.iter().map(|s| Place::stop(&s.id)).collect()
    })
}

fn read_places(zip: &Path, index: &Index) -> Result<Vec<Place>> {
    let mut gtfs = ZipGtfs::open(zip)?;
    let stations = column_by_id(&mut gtfs, "stops.txt", "stop_id", "parent_station")?;
    let agencies = column_by_id(&mut gtfs, "routes.txt", "route_id", "agency_id")?;
    let places = index.stops.iter().zip(0..).map(|(stop, i)| {
        let mut at_stop: Vec<String> = index
            .stop_times_for(i)
            .iter()
            .filter_map(|st| {
                let route = index.trips[st.trip as usize].route;
                agencies.get(&index.routes[usize::from(route)].id).cloned()
            })
            .collect();
        at_stop.sort();
        at_stop.dedup();
        Place {
            stop_id: stop.id.clone(),
            station: stations.get(&stop.id).cloned(),
            agencies: at_stop,
        }
    });
    Ok(places.collect())
}

/// `file`'s non-empty `value` column, keyed by its `id` column.
fn column_by_id(
    gtfs: &mut ZipGtfs,
    file: &'static str,
    id: &'static str,
    value: &str,
) -> Result<HashMap<String, String>> {
    let mut values = HashMap::new();
    let Some(src) = gtfs.open(file)? else {
        return Ok(values);
    };
    let mut csv = CsvReader::new(src, file)?;
    let id = csv.require(id)?;
    let Some(value) = csv.column(value) else {
        return Ok(values);
    };
    let mut row = Record::default();
    while csv.next_record(&mut row)? {
        let v = row.get(value).trim();
        if !v.is_empty() {
            values.insert(row.get(id).trim().into(), v.into());
        }
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    use oba_pocket_core::{StopFilter, build_index};

    #[test]
    fn places_have_the_stops_station_and_agencies() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gtfs.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (name, body) in [
            (
                "agency.txt",
                "agency_id,agency_name,agency_url,agency_timezone\n\
                 1,Metro,https://example.com,America/Los_Angeles\n",
            ),
            (
                "stops.txt",
                "stop_id,stop_name,parent_station\n1,Bay 1,hub\n2,Corner,\nhub,Hub,\n",
            ),
            (
                "routes.txt",
                "route_id,agency_id,route_short_name,route_type\nr,1,7,3\n",
            ),
            ("trips.txt", "route_id,service_id,trip_id\nr,s,t\n"),
            (
                "stop_times.txt",
                "trip_id,arrival_time,departure_time,stop_id,stop_sequence\n\
                 t,08:00:00,08:00:00,1,1\nt,08:05:00,08:05:00,2,2\n",
            ),
            (
                "calendar_dates.txt",
                "service_id,date,exception_type\ns,20261130,1\n",
            ),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let filters: Vec<StopFilter> = ["1", "2"]
            .iter()
            .map(|id| StopFilter {
                stop_id: (*id).into(),
                routes: vec![],
                title: None,
            })
            .collect();
        let index = build_index(&mut ZipGtfs::open(&path).unwrap(), &filters).unwrap();

        let agencies = vec!["1".to_string()];
        assert_eq!(
            places(&path, &index),
            [
                Place {
                    stop_id: "1".into(),
                    station: Some("hub".into()),
                    agencies: agencies.clone(),
                },
                Place {
                    stop_id: "2".into(),
                    station: None,
                    agencies,
                },
            ]
        );
    }
}
