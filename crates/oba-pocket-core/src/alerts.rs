//! GTFS-RT service alerts: decoding them, and deciding which ones a stop's
//! riders should see.
//!
//! Like [`crate::realtime`], the feed is streamed one entity at a time and
//! only the alerts the caller keeps are held, so a feed of every alert in
//! the region costs little for a board of two stops.

use alloc::string::String;
use alloc::vec::Vec;

use crate::realtime::{LEN, Pb, StreamPb, VARINT, expect};
use crate::{ByteSource, Error, Index};

/// One translation of a `TranslatedString`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Translation {
    /// BCP-47 code (`en`, `es-MX`); `None` when the feed doesn't say.
    pub language: Option<String>,
    pub text: String,
}

/// A `TranslatedString`: the same text in one or more languages.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Text(pub Vec<Translation>);

impl Text {
    /// The text in the first of `languages` (BCP-47, most wanted first) the
    /// feed has: an exact match, else one in the same language (`es` for
    /// `es-MX`, or the reverse), ignoring a region mismatch between two
    /// explicit regions. Failing those, the text with no language (the
    /// feed's own), else whichever comes first. `None` if there's no text at
    /// all.
    pub fn pick(&self, languages: &[&str]) -> Option<&str> {
        let with_text = || self.0.iter().filter(|t| !t.text.trim().is_empty());
        let tag = |t: &Translation| t.language.as_deref().and_then(normalize_language);
        let exact = |want: &str| {
            let want = normalize_language(want)?;
            with_text().find(|t| tag(t).as_deref() == Some(want.as_str()))
        };
        let same_language = |want: &str| {
            let want = normalize_language(want)?;
            with_text().find(|t| tag(t).is_some_and(|l| same_language(&l, &want)))
        };
        languages
            .iter()
            .find_map(|want| exact(want).or_else(|| same_language(want)))
            .or_else(|| with_text().find(|t| tag(t).is_none()))
            .or_else(|| with_text().next())
            .map(|t| t.text.trim())
    }
}

/// A BCP-47 tag normalized for comparison: trimmed, `_` as `-`, lowercase.
fn normalize_language(tag: &str) -> Option<String> {
    let tag = tag.trim();
    if tag.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(tag.len());
    for c in tag.chars() {
        if c == '_' {
            out.push('-');
        } else {
            out.extend(c.to_lowercase());
        }
    }
    Some(out)
}

/// Whether two normalized tags are the same language without conflicting
/// explicit regions: `es` matches `es-MX`, but `pt-BR` does not match `pt-PT`.
fn same_language(a: &str, b: &str) -> bool {
    let mut a_parts = a.split('-');
    let mut b_parts = b.split('-');
    if a_parts.next() != b_parts.next() {
        return false;
    }
    match (region(a), region(b)) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

fn region(tag: &str) -> Option<&str> {
    tag.split('-').skip(1).find(|part| {
        (part.len() == 2 && part.bytes().all(|c| c.is_ascii_alphabetic()))
            || (part.len() == 3 && part.bytes().all(|c| c.is_ascii_digit()))
    })
}

/// An `EntitySelector`: what an alert is about. Every field given must
/// match.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Selector {
    pub agency_id: Option<String>,
    pub route_id: Option<String>,
    pub route_type: Option<i32>,
    pub direction_id: Option<u32>,
    pub trip_id: Option<String>,
    pub stop_id: Option<String>,
}

/// A stop, as alerts see it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Place {
    /// GTFS `stop_id`.
    pub stop_id: String,
    /// The station the stop is part of (`parent_station`): an alert for the
    /// station is one for each of its stops.
    pub station: Option<String>,
    /// The agencies running routes at the stop. An alert for a whole agency
    /// shows there only if it's one of them, or if none are known (as when
    /// the feed has a single agency).
    pub agencies: Vec<String>,
}

impl Place {
    /// The stop `stop_id`, with nothing known about its station or agencies.
    pub fn stop(stop_id: &str) -> Place {
        Place {
            stop_id: stop_id.into(),
            ..Place::default()
        }
    }
}

impl Selector {
    /// Whether this is about `place`, stop `stop` of `index`, or a bus that
    /// calls there.
    fn affects(&self, index: &Index, stop: u32, place: &Place) -> bool {
        let here = |id: &String| *id == place.stop_id || Some(id) == place.station.as_ref();
        if self.stop_id.as_ref().is_some_and(|id| !here(id)) {
            return false;
        }
        let about_a_bus = self.trip_id.is_some()
            || self.route_id.is_some()
            || self.route_type.is_some()
            || self.direction_id.is_some();
        if about_a_bus {
            // Most alerts are for trips and routes that aren't in the
            // index at all (it holds the rider's stops' buses): found out
            // here, rather than by looking through every bus at the stop.
            let trip_index = match &self.trip_id {
                Some(id) => match index.trip_index(id) {
                    Some(trip) => Some(trip),
                    None => return false,
                },
                None => None,
            };
            let route_index = match &self.route_id {
                Some(id) => match index.routes.binary_search_by(|r| r.id.cmp(id)) {
                    Ok(route) => Some(route),
                    Err(_) => return false,
                },
                None => None,
            };
            // A kind of bus (a route type, a direction) rather than a route
            // or trip: only the named agency's, where the stop's are known.
            if trip_index.is_none() && route_index.is_none() && !self.agency_runs_at(place) {
                return false;
            }
            return index.stop_times_for(stop).iter().any(|st| {
                let trip = &index.trips[st.trip as usize];
                let route = &index.routes[usize::from(trip.route)];
                let agency_matches = place.agencies.is_empty()
                    || trip_index.is_some()
                    || route_index.is_some()
                    || self.agency_id.as_ref().is_none_or(|agency| {
                        route
                            .agency_id
                            .as_deref()
                            .filter(|id| !id.is_empty())
                            .is_none_or(|id| id == agency)
                    });
                trip_index.is_none_or(|t| t == st.trip)
                    && route_index.is_none_or(|r| r == usize::from(trip.route))
                    && agency_matches
                    && self
                        .route_type
                        .is_none_or(|t| t == i32::from(route.route_type))
                    && self
                        .direction_id
                        .is_none_or(|d| trip.direction_id.map(u32::from) == Some(d))
            });
        }
        if self.stop_id.is_some() {
            return self.agency_runs_at(place);
        }
        // Nothing selected: the feed's mistake, not an alert for all.
        self.agency_id.is_some() && self.agency_runs_at(place)
    }

    /// Whether the selector's agency, if it names one, runs at `place`: one
    /// of the stop's agencies, or any when none are known.
    fn agency_runs_at(&self, place: &Place) -> bool {
        self.agency_id
            .as_ref()
            .is_none_or(|agency| place.agencies.is_empty() || place.agencies.contains(agency))
    }
}

/// A service alert.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Alert {
    /// The feed entity's ID: the same alert keeps it from poll to poll.
    pub id: String,
    /// When riders should see it, as (start, end) unix times, either side
    /// open. Empty means for as long as it's in the feed.
    pub active: Vec<(Option<i64>, Option<i64>)>,
    pub informed: Vec<Selector>,
    pub header: Text,
    pub description: Text,
    /// A web page with more.
    pub url: Text,
}

impl Alert {
    /// Whether riders should see the alert at `now` (unix seconds).
    pub fn active_at(&self, now: i64) -> bool {
        self.active.is_empty()
            || self
                .active
                .iter()
                // An end of 0 is how feeds without field presence say "open".
                .any(|&(start, end)| {
                    start.is_none_or(|s| s <= now) && end.is_none_or(|e| e == 0 || now < e)
                })
    }

    /// Whether the alert is about `place`, a stop of `index`, or about a
    /// route or trip that calls there (one the index keeps: an alert for a
    /// route filtered out of the stop isn't).
    pub fn affects(&self, index: &Index, place: &Place) -> bool {
        index
            .stop_index(&place.stop_id)
            .is_some_and(|stop| self.informed.iter().any(|s| s.affects(index, stop, place)))
    }
}

/// Decodes the alerts of a GTFS-RT `FeedMessage` that `keep` wants,
/// skipping its other entities. One entity is held at a time while the feed
/// streams.
pub fn decode_alerts(
    src: impl ByteSource,
    keep: impl Fn(&Alert) -> bool,
) -> Result<Vec<Alert>, Error> {
    let mut alerts = Vec::new();
    let mut r = StreamPb::new(src);
    let mut entity = Vec::new();
    while let Some((field, wire)) = r.key()? {
        match (field, wire) {
            (2, LEN) => {
                // An alert that can't be read is skipped: the rest of the
                // feed's are still worth showing.
                if r.message(&mut entity)?
                    && let Ok(Some(alert)) = decode_entity(&entity)
                    && keep(&alert)
                {
                    alerts.push(alert);
                }
            }
            _ => r.skip(wire)?,
        }
    }
    Ok(alerts)
}

/// The entity's alert, if it is one (and not deleted).
fn decode_entity(buf: &[u8]) -> Result<Option<Alert>, Error> {
    let mut r = Pb::new(buf);
    let (mut id, mut deleted, mut alert) = (String::new(), false, None);
    while let Some((field, wire)) = r.key()? {
        match (field, wire) {
            (1, LEN) => id = r.string()?,
            (2, VARINT) => deleted = r.int32()? != 0,
            (5, LEN) => alert = Some(decode_alert(r.bytes()?)?),
            _ => r.skip(wire)?,
        }
    }
    Ok(alert.filter(|_| !deleted).map(|a| Alert { id, ..a }))
}

fn decode_alert(buf: &[u8]) -> Result<Alert, Error> {
    let mut r = Pb::new(buf);
    let mut a = Alert::default();
    while let Some((field, wire)) = r.key()? {
        match field {
            1 => {
                expect(wire, LEN)?;
                a.active.push(decode_time_range(r.bytes()?)?);
            }
            5 => {
                expect(wire, LEN)?;
                a.informed.push(decode_selector(r.bytes()?)?);
            }
            8 => {
                expect(wire, LEN)?;
                a.url = decode_text(r.bytes()?)?;
            }
            10 => {
                expect(wire, LEN)?;
                a.header = decode_text(r.bytes()?)?;
            }
            11 => {
                expect(wire, LEN)?;
                a.description = decode_text(r.bytes()?)?;
            }
            _ => r.skip(wire)?,
        }
    }
    Ok(a)
}

fn decode_time_range(buf: &[u8]) -> Result<(Option<i64>, Option<i64>), Error> {
    let mut r = Pb::new(buf);
    let (mut start, mut end) = (None, None);
    while let Some((field, wire)) = r.key()? {
        match field {
            1 => {
                expect(wire, VARINT)?;
                start = Some(r.int64()?);
            }
            2 => {
                expect(wire, VARINT)?;
                end = Some(r.int64()?);
            }
            _ => r.skip(wire)?,
        }
    }
    Ok((start, end))
}

fn decode_selector(buf: &[u8]) -> Result<Selector, Error> {
    let mut r = Pb::new(buf);
    let mut s = Selector::default();
    // A trip can be named by its route and direction instead of its ID;
    // the selector's own fields win.
    let (mut trip_route, mut trip_direction) = (None, None);
    while let Some((field, wire)) = r.key()? {
        match field {
            1 => {
                expect(wire, LEN)?;
                s.agency_id = Some(r.string()?);
            }
            2 => {
                expect(wire, LEN)?;
                s.route_id = Some(r.string()?);
            }
            3 => {
                expect(wire, VARINT)?;
                s.route_type = Some(r.int32()?);
            }
            4 => {
                expect(wire, LEN)?;
                let mut t = Pb::new(r.bytes()?);
                while let Some((f, w)) = t.key()? {
                    match (f, w) {
                        (1, LEN) => s.trip_id = Some(t.string()?),
                        (5, LEN) => trip_route = Some(t.string()?),
                        (6, VARINT) => trip_direction = Some(t.uint32()?),
                        _ => t.skip(w)?,
                    }
                }
            }
            5 => {
                expect(wire, LEN)?;
                s.stop_id = Some(r.string()?);
            }
            6 => {
                expect(wire, VARINT)?;
                s.direction_id = Some(r.uint32()?);
            }
            _ => r.skip(wire)?,
        }
    }
    s.route_id = s.route_id.or(trip_route);
    s.direction_id = s.direction_id.or(trip_direction);
    // Feeds written by protobuf libraries without field presence send ""
    // for "not set".
    for id in [
        &mut s.agency_id,
        &mut s.route_id,
        &mut s.trip_id,
        &mut s.stop_id,
    ] {
        if id.as_ref().is_some_and(String::is_empty) {
            *id = None;
        }
    }
    Ok(s)
}

fn decode_text(buf: &[u8]) -> Result<Text, Error> {
    let mut r = Pb::new(buf);
    let mut text = Text::default();
    while let Some((field, wire)) = r.key()? {
        match (field, wire) {
            (1, LEN) => {
                let mut t = Pb::new(r.bytes()?);
                let mut translation = Translation::default();
                while let Some((f, w)) = t.key()? {
                    match (f, w) {
                        (1, LEN) => translation.text = t.string()?,
                        (2, LEN) => {
                            translation.language = Some(t.string()?).filter(|l| !l.is_empty());
                        }
                        _ => t.skip(w)?,
                    }
                }
                text.0.push(translation);
            }
            _ => r.skip(wire)?,
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build_index;
    use crate::testutil::rt::{self as pb, EntitySelector};
    use crate::testutil::{Trickle, feed, stop};
    use alloc::vec;

    fn selectors(informed: Vec<EntitySelector>) -> pb::Alert {
        pb::Alert {
            informed_entity: informed,
            header_text: pb::text(&[("", "Stop closed")]),
            ..Default::default()
        }
    }

    fn decode(entities: Vec<pb::FeedEntity>) -> Vec<Alert> {
        decode_alerts(&pb::encode(1, entities)[..], |_| true).unwrap()
    }

    #[test]
    fn decodes_an_alert_among_other_entities() {
        let alert = pb::Alert {
            active_period: vec![
                pb::TimeRange {
                    start: Some(100),
                    end: Some(200),
                },
                pb::TimeRange {
                    start: Some(300),
                    end: None,
                },
            ],
            informed_entity: vec![
                EntitySelector {
                    agency_id: Some("1".into()),
                    route_id: Some("R1".into()),
                    route_type: Some(3),
                    direction_id: Some(1),
                    stop_id: Some("S1".into()),
                    trip: Some(pb::trip("T1", None)),
                },
                // A trip named by route and direction.
                EntitySelector {
                    trip: Some(pb::TripDescriptor {
                        route_id: Some("R2".into()),
                        direction_id: Some(0),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ],
            cause: Some(1),
            effect: Some(4),
            url: pb::text(&[("en", "https://example.com/detour")]),
            header_text: pb::text(&[("en", "Detour"), ("es", "Desvío")]),
            description_text: pb::text(&[("", "Buses use 4th Ave.")]),
        };
        let buf = pb::encode(
            1,
            vec![
                pb::trip_update_entity("tu", pb::TripUpdate::default()),
                pb::alert_entity("a1", alert),
            ],
        );
        // Fed a byte at a time, as a slow download would.
        let alerts = decode_alerts(Trickle(&buf), |_| true).unwrap();
        assert_eq!(alerts.len(), 1);
        let a = &alerts[0];
        assert_eq!(a.id, "a1");
        assert_eq!(a.active, vec![(Some(100), Some(200)), (Some(300), None)]);
        assert_eq!(
            a.informed,
            vec![
                Selector {
                    agency_id: Some("1".into()),
                    route_id: Some("R1".into()),
                    route_type: Some(3),
                    direction_id: Some(1),
                    trip_id: Some("T1".into()),
                    stop_id: Some("S1".into()),
                },
                Selector {
                    route_id: Some("R2".into()),
                    direction_id: Some(0),
                    ..Default::default()
                },
            ]
        );
        assert_eq!(a.header.pick(&["es"]), Some("Desvío"));
        assert_eq!(a.description.pick(&[]), Some("Buses use 4th Ave."));
        assert_eq!(a.url.pick(&[]), Some("https://example.com/detour"));
    }

    #[test]
    fn keeps_only_what_the_caller_wants_and_drops_deleted_alerts() {
        let mut gone = pb::alert_entity("gone", selectors(vec![]));
        gone.is_deleted = Some(true);
        let buf = pb::encode(
            1,
            vec![
                pb::alert_entity("a", selectors(vec![])),
                pb::alert_entity("b", selectors(vec![])),
                gone,
            ],
        );
        let kept = decode_alerts(&buf[..], |a| a.id != "a").unwrap();
        assert_eq!(
            kept.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["b"]
        );
    }

    #[test]
    fn an_alert_that_cant_be_read_doesnt_hide_the_others() {
        let mut broken = pb::alert_entity("broken", selectors(vec![]));
        // A header (field 10) said to be longer than the alert.
        broken.alert = Some(vec![0x52, 0x7f, 0x01]);
        let buf = pb::encode(1, vec![broken, pb::alert_entity("fine", selectors(vec![]))]);
        let kept = decode_alerts(&buf[..], |_| true).unwrap();
        assert_eq!(
            kept.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["fine"]
        );
    }

    #[test]
    fn a_truncated_feed_is_an_error() {
        let buf = pb::encode(1, vec![pb::alert_entity("a", selectors(vec![]))]);
        assert!(decode_alerts(&buf[..buf.len() - 3], |_| true).is_err());
    }

    #[test]
    fn empty_ids_mean_not_set() {
        let alerts = decode(vec![pb::alert_entity(
            "a",
            selectors(vec![EntitySelector {
                agency_id: Some(String::new()),
                route_id: Some("R1".into()),
                stop_id: Some(String::new()),
                ..Default::default()
            }]),
        )]);
        assert_eq!(
            alerts[0].informed,
            vec![Selector {
                route_id: Some("R1".into()),
                ..Default::default()
            }]
        );
    }

    #[test]
    fn active_periods() {
        let alert = |active| Alert {
            active,
            ..Default::default()
        };
        // No period: for as long as it's in the feed.
        assert!(alert(vec![]).active_at(0));
        let window = alert(vec![(Some(100), Some(200))]);
        assert!(!window.active_at(99));
        assert!(window.active_at(100));
        assert!(window.active_at(199));
        assert!(!window.active_at(200));
        let open = alert(vec![(None, Some(50)), (Some(300), None)]);
        assert!(open.active_at(0));
        assert!(!open.active_at(50));
        assert!(open.active_at(1_000_000));
        // An end of 0 is no end.
        let unended = alert(vec![(Some(100), Some(0))]);
        assert!(!unended.active_at(99));
        assert!(unended.active_at(1_000_000));
    }

    #[test]
    fn picks_the_riders_language() {
        let text = |t: &[(&str, &str)]| {
            Text(
                t.iter()
                    .map(|(language, text)| Translation {
                        language: (!language.is_empty()).then(|| (*language).into()),
                        text: (*text).into(),
                    })
                    .collect(),
            )
        };
        let t = text(&[("en", "Detour"), ("es-MX", "Desvío"), ("", "Umleitung")]);
        assert_eq!(t.pick(&["es-MX", "en"]), Some("Desvío"));
        assert_eq!(t.pick(&["EN-us"]), Some("Detour"));
        // The same language from another region beats the next choice.
        assert_eq!(t.pick(&["es", "en"]), Some("Desvío"));
        // None of the rider's: the feed's own, then whatever is first.
        assert_eq!(t.pick(&["fr"]), Some("Umleitung"));
        assert_eq!(text(&[("en", "Detour")]).pick(&["fr"]), Some("Detour"));
        // Blank text isn't text.
        assert_eq!(
            text(&[("fr", "  "), ("en", " Detour ")]).pick(&["fr"]),
            Some("Detour")
        );
        assert_eq!(text(&[]).pick(&["en"]), None);
        // Underscores and surrounding whitespace in either tag are ignored.
        assert_eq!(
            text(&[("pt-BR", "Desvio")]).pick(&[" pt_BR "]),
            Some("Desvio")
        );
        assert_eq!(
            text(&[(" es-MX ", "Desvio")]).pick(&[" ES "]),
            Some("Desvio")
        );
        // Two explicit regions that differ are different choices; the
        // untagged text is better than a region mismatch.
        let regional = text(&[("pt-PT", "Portugal"), ("", "Fallback")]);
        assert_eq!(regional.pick(&["pt-BR"]), Some("Fallback"));
    }

    /// S1, part of station `ST`, where agency 1 runs.
    fn s1() -> Place {
        Place {
            stop_id: "S1".into(),
            station: Some("ST".into()),
            agencies: vec!["1".into()],
        }
    }

    fn about(selector: Selector) -> Alert {
        Alert {
            informed: vec![selector],
            ..Default::default()
        }
    }

    /// Whether an alert with this one selector shows at S1, where routes R1
    /// (direction 0), R2 (direction 1) and R3 call.
    fn at_s1(selector: Selector) -> bool {
        let index = build_index(&mut feed(), &[stop("S1", &[])]).unwrap();
        about(selector).affects(&index, &s1())
    }

    fn some(s: &str) -> Option<String> {
        Some(s.into())
    }

    #[test]
    fn an_alert_shows_at_its_stop_and_where_its_route_or_trip_calls() {
        let sel = Selector::default;
        assert!(at_s1(Selector {
            stop_id: some("S1"),
            ..sel()
        }));
        assert!(!at_s1(Selector {
            stop_id: some("S2"),
            ..sel()
        }));
        assert!(at_s1(Selector {
            route_id: some("R1"),
            ..sel()
        }));
        assert!(!at_s1(Selector {
            route_id: some("R9"),
            ..sel()
        }));
        assert!(at_s1(Selector {
            trip_id: some("T3"),
            ..sel()
        }));
        assert!(!at_s1(Selector {
            trip_id: some("T9"),
            ..sel()
        }));
        assert!(at_s1(Selector {
            route_type: Some(3),
            ..sel()
        }));
        assert!(!at_s1(Selector {
            route_type: Some(1),
            ..sel()
        }));
    }

    #[test]
    fn every_part_of_a_selector_must_match() {
        let sel = Selector::default;
        // R1 runs direction 0 here; R2 direction 1.
        assert!(at_s1(Selector {
            route_id: some("R1"),
            direction_id: Some(0),
            ..sel()
        }));
        assert!(!at_s1(Selector {
            route_id: some("R1"),
            direction_id: Some(1),
            ..sel()
        }));
        assert!(at_s1(Selector {
            route_id: some("R2"),
            direction_id: Some(1),
            ..sel()
        }));
        // Route R1 at another stop isn't this stop's news.
        assert!(!at_s1(Selector {
            route_id: some("R1"),
            stop_id: some("S2"),
            ..sel()
        }));
        assert!(at_s1(Selector {
            route_id: some("R1"),
            stop_id: some("S1"),
            ..sel()
        }));
        assert!(!at_s1(Selector {
            route_id: some("R9"),
            stop_id: some("S1"),
            ..sel()
        }));
        // T3 is an R2 trip.
        assert!(!at_s1(Selector {
            trip_id: some("T3"),
            route_id: some("R1"),
            ..sel()
        }));
    }

    #[test]
    fn a_stop_only_alert_still_honors_its_agency() {
        let sel = Selector::default;
        assert!(at_s1(Selector {
            stop_id: some("S1"),
            agency_id: some("1"),
            ..sel()
        }));
        assert!(!at_s1(Selector {
            stop_id: some("S1"),
            agency_id: some("2"),
            ..sel()
        }));
    }

    #[test]
    fn a_route_type_from_another_agency_does_not_match_a_shared_stop() {
        let mut g = feed();
        g.0.insert(
            "routes.txt",
            b"route_id,agency_id,route_short_name,route_long_name,route_type,route_color,route_text_color\n\
R1,1,1,,3,FDB71A,000000\n\
R2,1,,Galaxy Express,2,,\n\
R3,2,3,,3,,\n",
        );
        let index = build_index(&mut g, &[stop("S1", &[])]).unwrap();
        let place = Place {
            stop_id: "S1".into(),
            station: None,
            agencies: vec!["1".into(), "2".into()],
        };
        let sel = Selector::default;
        // T3 (route R2) is a type 2 bus of agency 1, not agency 2.
        let other_agency_type = about(Selector {
            agency_id: some("2"),
            route_type: Some(2),
            ..sel()
        });
        assert!(!other_agency_type.affects(&index, &place));
        // R3 is agency 2's type 3 route.
        let own_type = about(Selector {
            agency_id: some("2"),
            route_type: Some(3),
            ..sel()
        });
        assert!(own_type.affects(&index, &place));
        // Naming the route still lets the route decide.
        let named = about(Selector {
            agency_id: some("2"),
            route_id: some("R2"),
            ..sel()
        });
        assert!(named.affects(&index, &place));
    }

    #[test]
    fn an_agency_wide_alert_shows_for_the_stops_agencies() {
        let sel = Selector::default;
        assert!(at_s1(Selector {
            agency_id: some("1"),
            ..sel()
        }));
        assert!(!at_s1(Selector {
            agency_id: some("2"),
            ..sel()
        }));
        // An agency and a route: the route decides.
        assert!(at_s1(Selector {
            agency_id: some("2"),
            route_id: some("R1"),
            ..sel()
        }));
        // A kind of bus, of another agency's or this one's.
        assert!(!at_s1(Selector {
            agency_id: some("2"),
            route_type: Some(3),
            ..sel()
        }));
        assert!(at_s1(Selector {
            agency_id: some("1"),
            route_type: Some(3),
            ..sel()
        }));
        // Nothing selected is no alert for everyone.
        assert!(!at_s1(sel()));
        // With no agencies known (a one-agency feed), every agency's.
        let index = build_index(&mut feed(), &[stop("S1", &[])]).unwrap();
        let alert = about(Selector {
            agency_id: some("2"),
            ..sel()
        });
        assert!(alert.affects(&index, &Place::stop("S1")));
        assert!(!alert.affects(&index, &Place::stop("nowhere")));
    }

    #[test]
    fn a_stations_alert_shows_at_its_stops() {
        let sel = Selector::default;
        assert!(at_s1(Selector {
            stop_id: some("ST"),
            ..sel()
        }));
        // With a route too: the route must call at the stop.
        assert!(at_s1(Selector {
            stop_id: some("ST"),
            route_id: some("R1"),
            ..sel()
        }));
        assert!(!at_s1(Selector {
            stop_id: some("ST"),
            route_id: some("R9"),
            ..sel()
        }));
    }

    #[test]
    fn a_route_filtered_out_of_the_stop_brings_no_alerts() {
        let index = build_index(&mut feed(), &[stop("S1", &["R1"])]).unwrap();
        let about = |route: &str| {
            about(Selector {
                route_id: some(route),
                ..Default::default()
            })
        };
        assert!(about("R1").affects(&index, &Place::stop("S1")));
        assert!(!about("R2").affects(&index, &Place::stop("S1")));
    }
}
