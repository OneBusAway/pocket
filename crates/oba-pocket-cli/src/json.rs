//! `--json`: arrivals as JSON, for scripts and the parity harness.
//!
//! Field names follow OneBusAway's `arrivals-and-departures-for-stop` where
//! there is an equivalent, but times are unix seconds, and a missing
//! prediction is `null` rather than `0`.

use oba_pocket_core::{Arrival, ArrivalStatus, Index, TimeKind};
use serde::Serialize;

use crate::alerts::Notice;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Board<'a> {
    pub now: i64,
    pub stops: Vec<StopBoard<'a>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StopBoard<'a> {
    pub stop_id: &'a str,
    pub stop_name: &'a str,
    pub arrivals: Vec<JsonArrival<'a>>,
    pub alerts: &'a [Notice],
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonArrival<'a> {
    pub trip_id: &'a str,
    pub route_id: &'a str,
    pub route_name: &'a str,
    pub route_color: Option<&'a str>,
    pub headsign: &'a str,
    /// `YYYY-MM-DD`.
    pub service_date: String,
    pub stop_sequence: u32,
    pub scheduled_arrival: i64,
    pub scheduled_departure: i64,
    pub predicted_arrival: Option<i64>,
    pub predicted_departure: Option<i64>,
    pub predicted: bool,
    /// `scheduled`, `canceled`, or `skipped`.
    pub status: &'static str,
    /// Which time riders see: `arrival` or `departure`.
    pub kind: &'static str,
    pub vehicle_id: Option<&'a str>,
    pub stops_away: Option<u32>,
    pub frequency: Option<JsonFrequency>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonFrequency {
    pub headway_secs: u32,
    pub exact_times: bool,
}

impl<'a> From<&Arrival<'a>> for JsonArrival<'a> {
    fn from(a: &Arrival<'a>) -> Self {
        JsonArrival {
            trip_id: a.trip_id,
            route_id: a.route_id,
            route_name: a.route_name,
            route_color: a.route_color,
            headsign: a.headsign,
            service_date: a.service_date.format("%Y-%m-%d").to_string(),
            stop_sequence: a.stop_sequence,
            scheduled_arrival: a.scheduled_arrival,
            scheduled_departure: a.scheduled_departure,
            predicted_arrival: a.predicted_arrival,
            predicted_departure: a.predicted_departure,
            predicted: a.is_predicted(),
            status: match a.status {
                ArrivalStatus::Scheduled => "scheduled",
                ArrivalStatus::Canceled => "canceled",
                ArrivalStatus::Skipped => "skipped",
            },
            kind: match a.kind {
                TimeKind::Arrival => "arrival",
                TimeKind::Departure => "departure",
            },
            vehicle_id: a.vehicle_id,
            stops_away: a.stops_away,
            frequency: a.frequency.map(|f| JsonFrequency {
                headway_secs: f.headway_secs,
                exact_times: f.exact_times,
            }),
        }
    }
}

/// The JSON board for every stop in `index`, given each stop's arrivals.
pub fn board<'a>(
    index: &'a Index,
    per_stop: &[Vec<Arrival<'a>>],
    notices: &'a [Vec<Notice>],
    now: i64,
) -> Board<'a> {
    Board {
        now,
        stops: index
            .stops
            .iter()
            .zip(per_stop)
            .enumerate()
            .map(|(i, (stop, list))| StopBoard {
                stop_id: &stop.id,
                stop_name: &stop.name,
                arrivals: list.iter().map(JsonArrival::from).collect(),
                alerts: notices.get(i).map_or(&[], Vec::as_slice),
            })
            .collect(),
    }
}

/// Stops from the feed database.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stops<'a> {
    pub stops: Vec<JsonStop<'a>>,
    /// Set by searches that cap their results by area.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit_exceeded: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonStop<'a> {
    pub id: &'a str,
    pub code: Option<&'a str>,
    pub name: &'a str,
    pub lat: f64,
    pub lon: f64,
    pub direction: Option<&'a str>,
    pub routes: &'a [String],
}

impl<'a> From<&'a oba_pocket_db::Stop> for JsonStop<'a> {
    fn from(s: &'a oba_pocket_db::Stop) -> Self {
        JsonStop {
            id: &s.id,
            code: s.code.as_deref(),
            name: &s.name,
            lat: s.lat,
            lon: s.lon,
            direction: s.direction.as_deref(),
            routes: &s.routes,
        }
    }
}
