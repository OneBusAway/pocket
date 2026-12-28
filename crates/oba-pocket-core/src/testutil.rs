//! Shared test fixtures: a tiny GTFS feed in memory.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::index::{GtfsSource, StopFilter};
use crate::{ByteSource, Error};

/// Hands out one byte per read, to exercise input split at every boundary.
#[derive(Debug)]
pub struct Trickle<'a>(pub &'a [u8]);

impl ByteSource for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        if self.0.is_empty() || buf.is_empty() {
            return Ok(0);
        }
        buf[0] = self.0[0];
        self.0 = &self.0[1..];
        Ok(1)
    }
}

/// A GTFS bundle held in memory, keyed by file name.
#[derive(Debug, Default)]
pub struct MemGtfs(pub BTreeMap<&'static str, &'static [u8]>);

impl GtfsSource for MemGtfs {
    type Reader<'a> = &'static [u8];
    fn open(&mut self, file: &'static str) -> Result<Option<&'static [u8]>, Error> {
        Ok(self.0.get(file).copied())
    }
}

pub const AGENCY: &[u8] = b"agency_id,agency_name,agency_url,agency_timezone\n\
1,Metro,https://example.com,America/Los_Angeles\n";

pub const STOPS: &[u8] = b"stop_id,stop_name\n\
S1,\"1st Ave & Pike St\"\n\
S2,3rd Ave & Pine St\n\
S3,Far Away\n";

pub const ROUTES: &[u8] = b"route_id,agency_id,route_short_name,route_long_name,route_type,route_color,route_text_color\n\
R1,1,1,,3,FDB71A,000000\n\
R2,1,,Galaxy Express,3,,\n\
R3,1,3,,3,,\n";

/// WK: weekdays all of 2026, removed on Thanksgiving. SAT: Saturdays, added on Thanksgiving.
pub const CALENDAR: &[u8] =
    b"service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\n\
WK,1,1,1,1,1,0,0,20260101,20261231\n\
SAT,0,0,0,0,0,1,0,20260101,20261231\n";

pub const CALENDAR_DATES: &[u8] = b"service_id,date,exception_type\n\
WK,20261126,2\n\
SAT,20261126,1\n";

pub const TRIPS: &[u8] = b"route_id,service_id,trip_id,trip_headsign,direction_id,block_id\n\
R1,WK,T1,Downtown,0,B1\n\
R1,WK,T2,Downtown,0,B1\n\
R2,WK,T3,Galaxy,1,B2\n\
R3,SAT,T4,Uptown,0,B3\n\
R1,WK,T5,Downtown,0,B1\n";

/// T1 passes S1 mid-trip; T2 starts at S1; T3 has a stop_headsign and distinct
/// arrival/departure at S1; T4 runs Saturdays; T5 runs past midnight and ends at S1.
pub const STOP_TIMES: &[u8] = b"trip_id,arrival_time,departure_time,stop_id,stop_sequence,stop_headsign,pickup_type,drop_off_type\n\
T1,08:00:00,08:00:00,S3,1,,,\n\
T1,08:10:00,08:10:00,S1,2,,,\n\
T1,08:20:00,08:20:00,S2,3,,,\n\
T2,09:00:00,09:00:00,S1,1,,0,1\n\
T2,09:10:00,09:10:00,S2,2,,,\n\
T3,08:00:00,08:00:00,S3,5,,,\n\
T3,08:14:00,08:15:00,S1,6,Galaxy via 1st,,\n\
T3,08:30:00,08:30:00,S2,7,,,\n\
T4,10:00:00,10:00:00,S1,1,,,\n\
T4,10:10:00,10:10:00,S2,2,,,\n\
T5,24:50:00,24:50:00,S3,1,,,\n\
T5,25:05:00,25:05:00,S1,2,,1,0\n";

pub fn feed() -> MemGtfs {
    let mut m = BTreeMap::new();
    m.insert("agency.txt", AGENCY);
    m.insert("stops.txt", STOPS);
    m.insert("routes.txt", ROUTES);
    m.insert("calendar.txt", CALENDAR);
    m.insert("calendar_dates.txt", CALENDAR_DATES);
    m.insert("trips.txt", TRIPS);
    m.insert("stop_times.txt", STOP_TIMES);
    MemGtfs(m)
}

pub fn stop(id: &str, routes: &[&str]) -> StopFilter {
    StopFilter {
        stop_id: id.into(),
        routes: routes.iter().map(|r| String::from(*r)).collect::<Vec<_>>(),
        title: None,
    }
}

/// A scheduled departure on 2026-11-30, `min` minutes after `now`, for the
/// display layouts' tests.
pub fn departure<'a>(route: &'a str, headsign: &'a str, now: i64, min: i64) -> crate::Arrival<'a> {
    let t = now + min * 60;
    crate::Arrival {
        stop_id: "1000",
        trip_id: "t",
        route_id: "r",
        route_name: route,
        route_color: None,
        route_text_color: None,
        headsign,
        service_date: chrono::NaiveDate::from_ymd_opt(2026, 11, 30).unwrap(),
        stop_sequence: 1,
        scheduled_arrival: t,
        scheduled_departure: t,
        predicted_arrival: None,
        predicted_departure: None,
        vehicle_id: None,
        stops_away: None,
        status: crate::ArrivalStatus::Scheduled,
        kind: crate::TimeKind::Departure,
        frequency: None,
    }
}

/// A snapshot of `stops` in Seattle, with a 35-minute window.
pub fn snapshot(stops: Vec<crate::display::StopSnapshot>) -> crate::display::Snapshot {
    crate::display::Snapshot {
        stops,
        tz: chrono_tz::America::Los_Angeles,
        minutes_after: 35,
        polled_at: 1_796_076_000,
    }
}

/// GTFS-RT messages declared with prost, used only to *encode* test fixtures
/// independently of the core's hand-written decoder. Tags follow
/// gtfs-realtime.proto.
#[allow(missing_debug_implementations, clippy::all)]
pub mod rt {
    use alloc::string::String;
    use alloc::vec::Vec;

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct FeedMessage {
        #[prost(message, optional, tag = "1")]
        pub header: Option<FeedHeader>,
        #[prost(message, repeated, tag = "2")]
        pub entity: Vec<FeedEntity>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct FeedHeader {
        #[prost(string, tag = "1")]
        pub gtfs_realtime_version: String,
        #[prost(uint64, optional, tag = "3")]
        pub timestamp: Option<u64>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct FeedEntity {
        #[prost(string, tag = "1")]
        pub id: String,
        #[prost(bool, optional, tag = "2")]
        pub is_deleted: Option<bool>,
        #[prost(message, optional, tag = "3")]
        pub trip_update: Option<TripUpdate>,
        #[prost(message, optional, tag = "4")]
        pub vehicle: Option<VehiclePosition>,
        /// An encoded [`Alert`] ([`alert_entity`]), or any bytes for a decoder
        /// that must skip it.
        #[prost(bytes = "vec", optional, tag = "5")]
        pub alert: Option<Vec<u8>>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct TripUpdate {
        #[prost(message, optional, tag = "1")]
        pub trip: Option<TripDescriptor>,
        #[prost(message, repeated, tag = "2")]
        pub stop_time_update: Vec<StopTimeUpdate>,
        #[prost(message, optional, tag = "3")]
        pub vehicle: Option<VehicleDescriptor>,
        #[prost(uint64, optional, tag = "4")]
        pub timestamp: Option<u64>,
        #[prost(int32, optional, tag = "5")]
        pub delay: Option<i32>,
        #[prost(message, optional, tag = "6")]
        pub trip_properties: Option<TripProperties>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct TripProperties {
        #[prost(string, optional, tag = "5")]
        pub trip_headsign: Option<String>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct TripDescriptor {
        #[prost(string, optional, tag = "1")]
        pub trip_id: Option<String>,
        #[prost(string, optional, tag = "2")]
        pub start_time: Option<String>,
        #[prost(string, optional, tag = "3")]
        pub start_date: Option<String>,
        #[prost(int32, optional, tag = "4")]
        pub schedule_relationship: Option<i32>,
        #[prost(string, optional, tag = "5")]
        pub route_id: Option<String>,
        #[prost(uint32, optional, tag = "6")]
        pub direction_id: Option<u32>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct VehicleDescriptor {
        #[prost(string, optional, tag = "1")]
        pub id: Option<String>,
        #[prost(string, optional, tag = "2")]
        pub label: Option<String>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct StopTimeUpdate {
        #[prost(uint32, optional, tag = "1")]
        pub stop_sequence: Option<u32>,
        #[prost(message, optional, tag = "2")]
        pub arrival: Option<StopTimeEvent>,
        #[prost(message, optional, tag = "3")]
        pub departure: Option<StopTimeEvent>,
        #[prost(string, optional, tag = "4")]
        pub stop_id: Option<String>,
        #[prost(int32, optional, tag = "5")]
        pub schedule_relationship: Option<i32>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct StopTimeEvent {
        #[prost(int32, optional, tag = "1")]
        pub delay: Option<i32>,
        #[prost(int64, optional, tag = "2")]
        pub time: Option<i64>,
        #[prost(int32, optional, tag = "3")]
        pub uncertainty: Option<i32>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Position {
        #[prost(float, tag = "1")]
        pub latitude: f32,
        #[prost(float, tag = "2")]
        pub longitude: f32,
        #[prost(double, optional, tag = "5")]
        pub speed_like_double: Option<f64>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct VehiclePosition {
        #[prost(message, optional, tag = "1")]
        pub trip: Option<TripDescriptor>,
        #[prost(message, optional, tag = "2")]
        pub position: Option<Position>,
        #[prost(uint32, optional, tag = "3")]
        pub current_stop_sequence: Option<u32>,
        #[prost(int32, optional, tag = "4")]
        pub current_status: Option<i32>,
        #[prost(uint64, optional, tag = "5")]
        pub timestamp: Option<u64>,
        #[prost(string, optional, tag = "7")]
        pub stop_id: Option<String>,
        #[prost(message, optional, tag = "8")]
        pub vehicle: Option<VehicleDescriptor>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Alert {
        #[prost(message, repeated, tag = "1")]
        pub active_period: Vec<TimeRange>,
        #[prost(message, repeated, tag = "5")]
        pub informed_entity: Vec<EntitySelector>,
        #[prost(int32, optional, tag = "6")]
        pub cause: Option<i32>,
        #[prost(int32, optional, tag = "7")]
        pub effect: Option<i32>,
        #[prost(message, optional, tag = "8")]
        pub url: Option<TranslatedString>,
        #[prost(message, optional, tag = "10")]
        pub header_text: Option<TranslatedString>,
        #[prost(message, optional, tag = "11")]
        pub description_text: Option<TranslatedString>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct TimeRange {
        #[prost(uint64, optional, tag = "1")]
        pub start: Option<u64>,
        #[prost(uint64, optional, tag = "2")]
        pub end: Option<u64>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct EntitySelector {
        #[prost(string, optional, tag = "1")]
        pub agency_id: Option<String>,
        #[prost(string, optional, tag = "2")]
        pub route_id: Option<String>,
        #[prost(int32, optional, tag = "3")]
        pub route_type: Option<i32>,
        #[prost(message, optional, tag = "4")]
        pub trip: Option<TripDescriptor>,
        #[prost(string, optional, tag = "5")]
        pub stop_id: Option<String>,
        #[prost(uint32, optional, tag = "6")]
        pub direction_id: Option<u32>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct TranslatedString {
        #[prost(message, repeated, tag = "1")]
        pub translation: Vec<Translation>,
    }
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Translation {
        #[prost(string, tag = "1")]
        pub text: String,
        #[prost(string, optional, tag = "2")]
        pub language: Option<String>,
    }

    /// A `TranslatedString` of (language, text) pairs; `""` is no language.
    pub fn text(translations: &[(&str, &str)]) -> Option<TranslatedString> {
        Some(TranslatedString {
            translation: translations
                .iter()
                .map(|(language, text)| Translation {
                    text: (*text).into(),
                    language: (!language.is_empty()).then(|| (*language).into()),
                })
                .collect(),
        })
    }

    pub fn alert_entity(id: &str, alert: Alert) -> FeedEntity {
        use prost::Message;
        FeedEntity {
            id: id.into(),
            alert: Some(alert.encode_to_vec()),
            ..Default::default()
        }
    }

    pub fn trip(id: &str, start_date: Option<&str>) -> TripDescriptor {
        TripDescriptor {
            trip_id: Some(id.into()),
            start_date: start_date.map(Into::into),
            ..Default::default()
        }
    }

    pub fn stu(seq: u32, stop_id: &str, delay: Option<i32>, time: Option<i64>) -> StopTimeUpdate {
        let ev = StopTimeEvent {
            delay,
            time,
            uncertainty: None,
        };
        StopTimeUpdate {
            stop_sequence: Some(seq),
            stop_id: Some(stop_id.into()),
            arrival: Some(ev.clone()),
            departure: Some(ev),
            schedule_relationship: None,
        }
    }

    pub fn trip_update_entity(id: &str, tu: TripUpdate) -> FeedEntity {
        FeedEntity {
            id: id.into(),
            trip_update: Some(tu),
            ..Default::default()
        }
    }

    pub fn vehicle_entity(id: &str, vp: VehiclePosition) -> FeedEntity {
        FeedEntity {
            id: id.into(),
            vehicle: Some(vp),
            ..Default::default()
        }
    }

    /// Encodes a feed with the header written *after* the entities. Field
    /// order on the wire isn't guaranteed, so decoders must cope.
    pub fn encode_header_last(timestamp: u64, entity: Vec<FeedEntity>) -> Vec<u8> {
        use prost::Message;
        let mut buf = FeedMessage {
            header: None,
            entity,
        }
        .encode_to_vec();
        FeedMessage {
            header: Some(FeedHeader {
                gtfs_realtime_version: "2.0".into(),
                timestamp: Some(timestamp),
            }),
            entity: Vec::new(),
        }
        .encode(&mut buf)
        .expect("Vec grows");
        buf
    }

    pub fn encode(timestamp: u64, entity: Vec<FeedEntity>) -> Vec<u8> {
        use prost::Message;
        FeedMessage {
            header: Some(FeedHeader {
                gtfs_realtime_version: "2.0".into(),
                timestamp: Some(timestamp),
            }),
            entity,
        }
        .encode_to_vec()
    }
}
