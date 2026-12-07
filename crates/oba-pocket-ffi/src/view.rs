//! What the app's screens show: stops and arrivals, ready to display.

use oba_pocket_core::alerts::Alert;
use oba_pocket_core::arrivals::Arrival;
use oba_pocket_core::time::minutes_between;

use crate::RealtimeStatus;
use crate::net::Source;

/// A stop on the map or in search results.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StopSummary {
    /// GTFS `stop_id`: pass it to `arrivals`, and save it for My Stops.
    pub id: String,
    /// The number on the stop's sign, if it has one.
    pub code: Option<String>,
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    /// The way buses at the stop head: `N`, `SW`, …
    pub direction: Option<String>,
    /// The short names of every route serving the stop.
    pub routes: Vec<String>,
}

impl From<oba_pocket_db::Stop> for StopSummary {
    fn from(s: oba_pocket_db::Stop) -> Self {
        StopSummary {
            id: s.id,
            code: s.code,
            name: s.name,
            lat: s.lat,
            lon: s.lon,
            direction: s.direction,
            routes: s.routes,
        }
    }
}

/// Stops found on the map or by a search.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StopList {
    pub stops: Vec<StopSummary>,
    /// More stops matched than were returned: zoom in, or narrow the search.
    pub limit_exceeded: bool,
}

/// How a bus is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ArrivalStatus {
    /// Predicted this many minutes early.
    Early { minutes: u32 },
    /// Predicted this many minutes late.
    Late { minutes: u32 },
    /// Predicted, and on time (within half a minute).
    OnTime,
    /// No prediction: the time is from the schedule.
    Scheduled,
    /// No prediction, and the route runs on a headway ("every 10 min"):
    /// the time is only an estimate.
    Frequent { every_minutes: u32 },
    /// The trip is canceled.
    Canceled,
    /// The trip runs but won't stop here.
    Skipped,
}

/// One bus arriving at (or leaving) a stop.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ArrivalItem {
    pub trip_id: String,
    pub route_id: String,
    /// `route_short_name`, falling back to the long name: `7`, `E Line`.
    pub route_name: String,
    /// The route's color as `RRGGBB` hex, if the agency gives one.
    pub route_color: Option<String>,
    /// The text color to draw on `route_color`, as `RRGGBB` hex.
    pub route_text_color: Option<String>,
    /// Where the bus is going.
    pub headsign: String,
    /// Unix time from the schedule.
    pub scheduled_time: i64,
    /// Unix time from real-time data, when there is a prediction.
    pub predicted_time: Option<i64>,
    /// Whole minutes from now until the bus (predicted if known): 0 or less
    /// means "now" (negative: it just left).
    pub minutes_until: i64,
    pub status: ArrivalStatus,
}

impl ArrivalItem {
    pub fn new(a: &Arrival<'_>, now: i64) -> ArrivalItem {
        ArrivalItem {
            trip_id: a.trip_id.into(),
            route_id: a.route_id.into(),
            route_name: a.route_name.into(),
            route_color: a.route_color.map(Into::into),
            route_text_color: a.route_text_color.map(Into::into),
            headsign: a.headsign.into(),
            scheduled_time: a.scheduled_time(),
            predicted_time: a.predicted_time(),
            minutes_until: a.minutes_away(now),
            status: status(a),
        }
    }
}

/// The core's rules ([`Arrival::punctuality`]), as the apps see them.
fn status(a: &Arrival<'_>) -> ArrivalStatus {
    use oba_pocket_core::arrivals::Punctuality as P;
    let minutes = |m: i64| u32::try_from(m.unsigned_abs()).unwrap_or(u32::MAX);
    match a.punctuality() {
        P::Canceled => ArrivalStatus::Canceled,
        P::Skipped => ArrivalStatus::Skipped,
        P::Frequent { every_minutes } => ArrivalStatus::Frequent {
            every_minutes: minutes(every_minutes),
        },
        P::Scheduled => ArrivalStatus::Scheduled,
        P::OnTime => ArrivalStatus::OnTime,
        P::Late { minutes: m } => ArrivalStatus::Late {
            minutes: minutes(m),
        },
        P::Early { minutes: m } => ArrivalStatus::Early {
            minutes: minutes(m),
        },
    }
}

/// A service alert for a stop or the buses that call there: a detour, a
/// closed stop, a canceled trip.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AlertItem {
    /// The feed's ID for the alert: the same from one fetch to the next.
    pub id: String,
    /// The alert in a line: "Stop closed for construction".
    pub title: String,
    /// The rest of it, if the agency wrote more.
    pub body: Option<String>,
    /// A web page with more, if the agency gave one (`http` or `https`).
    pub url: Option<String>,
}

impl AlertItem {
    /// `alert` in the first of `languages` (BCP-47, most wanted first) the
    /// agency wrote it in, or `None` if it has no words to show.
    pub fn new(alert: &Alert, languages: &[String]) -> Option<AlertItem> {
        let languages: Vec<&str> = languages.iter().map(String::as_str).collect();
        let header = alert.header.pick(&languages);
        let description = alert.description.pick(&languages);
        // An alert with only a description: that's the line to show.
        let (title, body) = match (header, description) {
            (Some(header), description) => (header, description.filter(|d| *d != header)),
            (None, Some(description)) => (description, None),
            (None, None) => return None,
        };
        let is_web = |url: &&str| matches!(Source::parse(url), Ok(Source::Http(_)));
        Some(AlertItem {
            id: alert.id.clone(),
            title: title.into(),
            body: body.map(Into::into),
            url: alert.url.pick(&languages).filter(is_web).map(Into::into),
        })
    }
}

/// A stop's next buses.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StopArrivals {
    pub stop_id: String,
    pub stop_name: String,
    /// GTFS `stop_code`, the number on the sign: with `direction`, what
    /// shows under the name ("Southbound · Stop 431").
    pub stop_code: Option<String>,
    /// Which way buses go at the stop (`N`, `NE`, … `NW`), if known.
    pub direction: Option<String>,
    /// Soonest first.
    pub arrivals: Vec<ArrivalItem>,
    /// Whether these times include real-time predictions. When it's
    /// `Unavailable`, every time is from the schedule.
    pub realtime: RealtimeStatus,
    /// Service alerts for the stop and its buses, in effect now. Empty
    /// when there are none, or the agency's alerts can't be fetched.
    #[uniffi(default = [])]
    pub alerts: Vec<AlertItem>,
}

/// `item` with its minutes counted from `now` (unix seconds) instead of
/// when it was fetched, rounded as the core rounds them: the widget counts
/// each bus down itself, a minute at a time.
#[uniffi::export]
pub fn arrival_counted_from(item: ArrivalItem, now: i64) -> ArrivalItem {
    let at = item.predicted_time.unwrap_or(item.scheduled_time);
    ArrivalItem {
        minutes_until: minutes_between(at, now),
        ..item
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oba_pocket_core::arrivals::{ArrivalFrequency, TimeKind};

    fn arrival(predicted: Option<i64>) -> Arrival<'static> {
        Arrival {
            stop_id: "1000",
            trip_id: "t",
            route_id: "100",
            route_name: "7",
            route_color: Some("FDB71A"),
            route_text_color: None,
            headsign: "Rainier Beach",
            service_date: chrono::NaiveDate::default(),
            stop_sequence: 1,
            scheduled_arrival: 1000,
            scheduled_departure: 1000,
            predicted_arrival: predicted,
            predicted_departure: predicted,
            vehicle_id: None,
            stops_away: None,
            status: oba_pocket_core::ArrivalStatus::Scheduled,
            kind: TimeKind::Departure,
            frequency: None,
        }
    }

    #[test]
    fn statuses() {
        assert_eq!(status(&arrival(None)), ArrivalStatus::Scheduled);
        assert_eq!(status(&arrival(Some(1020))), ArrivalStatus::OnTime);
        assert_eq!(
            status(&arrival(Some(1180))),
            ArrivalStatus::Late { minutes: 3 }
        );
        assert_eq!(
            status(&arrival(Some(880))),
            ArrivalStatus::Early { minutes: 2 }
        );
        let canceled = Arrival {
            status: oba_pocket_core::ArrivalStatus::Canceled,
            ..arrival(Some(1180))
        };
        assert_eq!(status(&canceled), ArrivalStatus::Canceled);
        let skipped = Arrival {
            status: oba_pocket_core::ArrivalStatus::Skipped,
            ..arrival(None)
        };
        assert_eq!(status(&skipped), ArrivalStatus::Skipped);
        let frequent = Arrival {
            frequency: Some(ArrivalFrequency {
                headway_secs: 600,
                exact_times: false,
                start_secs: 0,
            }),
            ..arrival(None)
        };
        assert_eq!(
            status(&frequent),
            ArrivalStatus::Frequent { every_minutes: 10 }
        );
    }

    #[test]
    fn alerts_show_in_the_riders_language_when_they_have_words() {
        use oba_pocket_core::alerts::{Text, Translation};
        let text = |t: &[(&str, &str)]| {
            Text(
                t.iter()
                    .map(|(language, text)| Translation {
                        language: Some((*language).into()),
                        text: (*text).into(),
                    })
                    .collect(),
            )
        };
        let alert = Alert {
            id: "a1".into(),
            header: text(&[("en", "Detour"), ("es", "Desvío")]),
            description: text(&[("en", "Buses use 4th Ave."), ("es", "Por la 4.ª Avenida.")]),
            url: text(&[
                ("en", "https://example.com/en"),
                ("es", "https://example.com/es"),
            ]),
            ..Default::default()
        };
        assert_eq!(
            AlertItem::new(&alert, &["es-MX".into()]),
            Some(AlertItem {
                id: "a1".into(),
                title: "Desvío".into(),
                body: Some("Por la 4.ª Avenida.".into()),
                url: Some("https://example.com/es".into()),
            })
        );
        // Only a description: it's the title. The same words twice: once.
        let only_description = Alert {
            header: Text::default(),
            ..alert.clone()
        };
        let item = AlertItem::new(&only_description, &[]).unwrap();
        assert_eq!(
            (item.title.as_str(), item.body),
            ("Buses use 4th Ave.", None)
        );
        let repeated = Alert {
            description: text(&[("en", "Detour")]),
            ..alert.clone()
        };
        assert_eq!(AlertItem::new(&repeated, &[]).unwrap().body, None);
        // A link the phone shouldn't open isn't offered.
        let odd_link = Alert {
            url: text(&[("en", "tel:5551234")]),
            ..alert
        };
        assert_eq!(AlertItem::new(&odd_link, &[]).unwrap().url, None);
        // No words: nothing to show.
        assert_eq!(AlertItem::new(&Alert::default(), &[]), None);
    }

    #[test]
    fn items_count_minutes_from_now() {
        let item = ArrivalItem::new(&arrival(Some(1180)), 1000);
        assert_eq!(item.minutes_until, 3);
        assert_eq!(item.scheduled_time, 1000);
        assert_eq!(item.predicted_time, Some(1180));
        assert_eq!(item.route_color.as_deref(), Some("FDB71A"));
        // A bus that just left.
        assert_eq!(ArrivalItem::new(&arrival(None), 1100).minutes_until, -2);
    }

    #[test]
    fn counting_from_later_rounds_as_the_core_does() {
        // The widget counts a fetched bus down itself: its minutes from any
        // later moment are what the core would have said then.
        for bus in [arrival(Some(1180)), arrival(None)] {
            let fetched = ArrivalItem::new(&bus, 1000);
            for now in [1000, 1029, 1030, 1090, 1150, 1180, 1209, 1210, 1300] {
                assert_eq!(
                    arrival_counted_from(fetched.clone(), now),
                    ArrivalItem::new(&bus, now),
                    "{now}"
                );
            }
        }
    }

    #[test]
    fn counting_from_extreme_timestamps_does_not_overflow() {
        for (at, now, expected) in [
            (i64::MAX, i64::MIN, i64::MAX / 60),
            (i64::MIN, i64::MAX, i64::MIN / 60),
            (10_000, i64::MIN, i64::MAX / 60),
            (-10_000, i64::MAX, i64::MIN / 60),
            (i64::MAX, i64::MAX - 90, 2),
            (i64::MIN, i64::MIN + 90, -2),
        ] {
            let item = ArrivalItem::new(&arrival(Some(at)), 1000);
            assert_eq!(
                arrival_counted_from(item, now).minutes_until,
                expected,
                "({at}, {now})"
            );
        }
    }
}
