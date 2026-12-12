//! GTFS-RT decoding.
//!
//! A small hand-written protobuf reader streams the `FeedMessage`, buffering
//! one entity at a time. It peeks at each entity's trip ID without allocating
//! and fully decodes only the entities whose trip serves one of our stops, so
//! a multi-megabyte feed costs a few KB of RAM to filter.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use chrono::NaiveDate;

use crate::time::{parse_gtfs_date, parse_gtfs_time};
use crate::{ByteSource, Error};

/// `TripDescriptor.schedule_relationship`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TripRelationship {
    #[default]
    Scheduled,
    Added,
    Unscheduled,
    Canceled,
    Replacement,
    Duplicated,
    Deleted,
    New,
    Unknown(i32),
}

impl TripRelationship {
    /// A trip the agency runs on top of its schedule (`NEW`, or the older
    /// `ADDED`): it has no `trips.txt` entry to be matched with.
    pub fn is_extra(self) -> bool {
        matches!(self, TripRelationship::Added | TripRelationship::New)
    }
}

/// What an extra trip's update says about the trip, there being no schedule
/// to look it up in.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExtraTrip {
    pub route_id: String,
    pub direction_id: Option<u8>,
    /// `trip_properties.trip_headsign`.
    pub headsign: Option<String>,
}

/// `StopTimeUpdate.schedule_relationship`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StopRelationship {
    #[default]
    Scheduled,
    Skipped,
    NoData,
    Unscheduled,
    Unknown(i32),
}

/// `StopTimeEvent`: a delay, an absolute time, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StopTimeEvent {
    pub delay: Option<i32>,
    pub time: Option<i64>,
}

/// One `StopTimeUpdate`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StopTimeUpdate {
    pub stop_sequence: Option<u32>,
    pub stop_id: Option<String>,
    pub arrival: Option<StopTimeEvent>,
    pub departure: Option<StopTimeEvent>,
    pub relationship: StopRelationship,
}

/// A `TripUpdate` for a trip serving one of our stops.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TripUpdate {
    pub trip_id: String,
    pub start_date: Option<NaiveDate>,
    /// `start_time` in seconds since the start of the service day: which
    /// instance of a frequency-based trip this is.
    pub start_time: Option<u32>,
    pub relationship: TripRelationship,
    pub vehicle_id: Option<String>,
    /// The update's own timestamp, else the feed header's.
    pub timestamp: Option<i64>,
    pub delay: Option<i32>,
    pub stop_time_updates: Vec<StopTimeUpdate>,
    /// For a trip run on top of the schedule ([`TripRelationship::is_extra`])
    /// that names its route: the arrivals engine lists such a trip from the
    /// feed alone. Boxed: nearly every update is for a scheduled trip and
    /// has none.
    pub extra: Option<Box<ExtraTrip>>,
}

/// A `VehiclePosition` for a trip serving one of our stops.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VehiclePosition {
    pub trip_id: String,
    pub start_date: Option<NaiveDate>,
    /// `start_time` in seconds since the start of the service day.
    pub start_time: Option<u32>,
    pub vehicle_id: Option<String>,
    pub current_stop_sequence: Option<u32>,
    pub stop_id: Option<String>,
    /// The position's own timestamp, else the feed header's.
    pub timestamp: Option<i64>,
}

/// Real-time state for the trips we care about, merged from one or more feeds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Realtime {
    pub trip_updates: Vec<TripUpdate>,
    pub vehicles: Vec<VehiclePosition>,
}

/// How long a trip's last real-time record keeps applying after the trip drops
/// out of the feed, like OneBusAway's `_predictionCacheMaxOffset` in
/// `BlockLocationServiceImpl`.
pub const CARRY_FORWARD_SECS: i64 = 5 * 60;

impl Realtime {
    /// Carries records from the previous poll forward for trip instances
    /// missing from this one, if they are at most [`CARRY_FORWARD_SECS`] old
    /// at `now`.
    ///
    /// Feeds drop trips briefly (OneBusAway keeps predicting them from the
    /// vehicle's last known deviation). The core holds no state, so
    /// long-running platforms keep the previous snapshot and call this after
    /// decoding the new one. Records without a timestamp aren't carried,
    /// since their age is unknown. Nor are trips run on top of the schedule
    /// ([`TripUpdate::extra`]): the feed is all that's known of one, so when
    /// it stops listing the trip (or the stop), so do we.
    pub fn merge_previous(&mut self, mut prev: Realtime, now: i64) {
        prev.trip_updates.retain(|t| t.extra.is_none());
        carry_forward(&mut self.trip_updates, prev.trip_updates, now, |t| {
            (t.instance(), t.timestamp)
        });
        carry_forward(&mut self.vehicles, prev.vehicles, now, |v| {
            (v.instance(), v.timestamp)
        });
    }
}

/// A trip instance: a trip on one service day, and for a frequency-based
/// trip, at one start time.
pub(crate) type Instance<'a> = (&'a str, Option<NaiveDate>, Option<u32>);

impl TripUpdate {
    pub(crate) fn instance(&self) -> Instance<'_> {
        (&self.trip_id, self.start_date, self.start_time)
    }
}

impl VehiclePosition {
    fn instance(&self) -> Instance<'_> {
        (&self.trip_id, self.start_date, self.start_time)
    }
}

/// Appends the records of `prev` whose trip instance isn't in `current` and
/// that are recent at `now`. `key` gives a record's trip instance and timestamp.
fn carry_forward<T>(
    current: &mut Vec<T>,
    prev: Vec<T>,
    now: i64,
    key: impl Fn(&T) -> (Instance<'_>, Option<i64>),
) {
    fn instance<'t, T>(key: &impl Fn(&T) -> (Instance<'_>, Option<i64>), t: &'t T) -> Instance<'t> {
        key(t).0
    }
    let mut have: Vec<usize> = (0..current.len()).collect();
    have.sort_unstable_by(|&a, &b| instance(&key, &current[a]).cmp(&instance(&key, &current[b])));
    let carried: Vec<T> = prev
        .into_iter()
        .filter(|t| {
            // Both ways: a timestamp from the future (a clock behind the
            // feed's) mustn't keep a record alive indefinitely.
            let recent = key(t).1.is_some_and(|ts| {
                u64::try_from(CARRY_FORWARD_SECS).is_ok_and(|max| now.abs_diff(ts) <= max)
            });
            recent
                && have
                    .binary_search_by(|&i| instance(&key, &current[i]).cmp(&instance(&key, t)))
                    .is_err()
        })
        .collect();
    current.extend(carried);
}

/// Largest feed entity the streaming decoder will buffer. Real trip updates
/// and vehicle positions are a few KB, and alerts not much more; bigger
/// entities are skipped without being read into memory.
pub const MAX_ENTITY_BYTES: usize = 256 * 1024;

impl Realtime {
    /// Decodes a GTFS-RT `FeedMessage` and keeps entities whose trip ID
    /// satisfies `wanted`. Call once per feed (trip updates, vehicle
    /// positions) to merge them.
    ///
    /// The feed is streamed: only one entity is held in memory at a time, so
    /// `src` can be an HTTP body far larger than the available RAM.
    pub fn decode_feed(
        &mut self,
        src: impl ByteSource,
        wanted: impl Fn(&str) -> bool,
    ) -> Result<(), Error> {
        self.decode_feed_with(src, |t| t.trip_id.is_some_and(&wanted), |_| true)
    }

    /// Like [`decode_feed`](Self::decode_feed), with `wanted` told more of
    /// each entity's trip than its ID, and `refine` called on each wanted
    /// trip update as soon as it is decoded (to prune it before the next
    /// one): the update is kept if `refine` says so.
    ///
    /// The header's timestamp is the fallback for records without their own.
    /// Encoders write the header first, so `refine` normally sees it; if the
    /// header comes later on the wire, it is filled in once it arrives.
    pub fn decode_feed_with(
        &mut self,
        src: impl ByteSource,
        wanted: impl Fn(&TripRef<'_>) -> bool,
        refine: impl Fn(&mut TripUpdate) -> bool,
    ) -> Result<(), Error> {
        let (first_tu, first_vp) = (self.trip_updates.len(), self.vehicles.len());
        // A feed that fails partway contributes nothing, not a partial set
        // of trips.
        let header_ts = match self.decode_stream(src, &wanted, &refine, None) {
            Ok(ts) => ts,
            Err(e) => {
                self.trip_updates.truncate(first_tu);
                self.vehicles.truncate(first_vp);
                return Err(e);
            }
        };
        self.fill_timestamps(first_tu, first_vp, header_ts);
        Ok(())
    }

    /// Like [`decode_feed_with`](Self::decode_feed_with), for a platform
    /// that keeps the last poll for [`merge_previous`](Self::merge_previous):
    /// each record decoded drops `prev`'s records for the same trip
    /// instance at once, so the two polls' records are never both held in
    /// full (only the old `Vec`s' spare capacity lingers until the merge).
    /// A trip update `refine` turns down drops `prev`'s too: the feed has
    /// newer word of that trip, and it is that there's nothing to keep.
    /// Call `merge_previous` with what's left of `prev` afterwards.
    ///
    /// A feed that fails partway keeps the records decoded before the
    /// failure, since `prev`'s records for those trips are gone; `prev`
    /// still has the rest.
    pub fn decode_feed_superseding(
        &mut self,
        src: impl ByteSource,
        wanted: impl Fn(&TripRef<'_>) -> bool,
        refine: impl Fn(&mut TripUpdate) -> bool,
        prev: &mut Realtime,
    ) -> Result<(), Error> {
        let (first_tu, first_vp) = (self.trip_updates.len(), self.vehicles.len());
        let header_ts = self.decode_stream(src, &wanted, &refine, Some(prev))?;
        self.fill_timestamps(first_tu, first_vp, header_ts);
        Ok(())
    }

    /// Gives the records decoded since `first_tu` and `first_vp` without a
    /// timestamp of their own the header's, `header_ts`.
    fn fill_timestamps(&mut self, first_tu: usize, first_vp: usize, header_ts: Option<i64>) {
        if let Some(ts) = header_ts {
            for tu in &mut self.trip_updates[first_tu..] {
                tu.timestamp.get_or_insert(ts);
            }
            for vp in &mut self.vehicles[first_vp..] {
                vp.timestamp.get_or_insert(ts);
            }
        }
    }

    /// Decodes the feed's entities onto `self` and returns the header's
    /// timestamp.
    fn decode_stream(
        &mut self,
        src: impl ByteSource,
        wanted: &impl Fn(&TripRef<'_>) -> bool,
        refine: &impl Fn(&mut TripUpdate) -> bool,
        mut prev: Option<&mut Realtime>,
    ) -> Result<Option<i64>, Error> {
        let mut header_ts = None;
        let mut r = StreamPb::new(src);
        let mut entity = Vec::new();
        while let Some((field, wire)) = r.key()? {
            match (field, wire) {
                (1, LEN) => {
                    if r.message(&mut entity)? {
                        header_ts = decode_header(&entity)?;
                    }
                }
                (2, LEN) => {
                    if r.message(&mut entity)? {
                        self.decode_entity(
                            &entity,
                            header_ts,
                            wanted,
                            refine,
                            prev.as_deref_mut(),
                        )?;
                    }
                }
                _ => r.skip(wire)?,
            }
        }
        Ok(header_ts)
    }

    fn decode_entity(
        &mut self,
        buf: &[u8],
        header_ts: Option<i64>,
        wanted: &impl Fn(&TripRef<'_>) -> bool,
        refine: &impl Fn(&mut TripUpdate) -> bool,
        mut prev: Option<&mut Realtime>,
    ) -> Result<(), Error> {
        let mut r = Pb::new(buf);
        let mut deleted = false;
        let (mut tu_body, mut vp_body) = (None, None);
        while let Some((field, wire)) = r.key()? {
            match (field, wire) {
                (2, VARINT) => deleted = r.varint()? != 0,
                (3, LEN) => tu_body = Some(r.bytes()?),
                (4, LEN) => vp_body = Some(r.bytes()?),
                _ => r.skip(wire)?,
            }
        }
        if deleted {
            return Ok(());
        }
        if let Some(body) = tu_body
            && wanted(&peek_trip(body)?)
        {
            let mut tu = decode_trip_update(body)?;
            tu.timestamp = tu.timestamp.or(header_ts);
            let keep = refine(&mut tu);
            if let Some(prev) = prev.as_deref_mut() {
                let key = tu.instance();
                prev.trip_updates.retain(|p| p.instance() != key);
            }
            if keep {
                self.trip_updates.push(tu);
            }
        }
        if let Some(body) = vp_body {
            let trip = TripRef {
                vehicle: true,
                ..peek_trip(body)?
            };
            if wanted(&trip) {
                let mut vp = decode_vehicle(body)?;
                vp.timestamp = vp.timestamp.or(header_ts);
                if let Some(prev) = prev {
                    let key = vp.instance();
                    prev.vehicles.retain(|p| p.instance() != key);
                }
                self.vehicles.push(vp);
            }
        }
        Ok(())
    }
}

/// Protobuf reader for the top level of a `FeedMessage`, pulling bytes from a
/// [`ByteSource`] through a small buffer.
pub(crate) struct StreamPb<S> {
    src: S,
    buf: Vec<u8>,
    pos: usize,
    len: usize,
}

impl<S: ByteSource> StreamPb<S> {
    const BUF: usize = 2048;

    pub(crate) fn new(src: S) -> Self {
        StreamPb {
            src,
            buf: alloc::vec![0; Self::BUF],
            pos: 0,
            len: 0,
        }
    }

    /// Makes at least one byte available. Returns `false` at end of input.
    fn fill(&mut self) -> Result<bool, Error> {
        if self.pos == self.len {
            self.pos = 0;
            self.len = self.src.read(&mut self.buf)?;
        }
        Ok(self.len > 0)
    }

    fn byte(&mut self) -> Result<u8, Error> {
        if !self.fill()? {
            return Err(Error::Protobuf("truncated varint"));
        }
        self.pos += 1;
        Ok(self.buf[self.pos - 1])
    }

    fn varint(&mut self) -> Result<u64, Error> {
        let mut v: u64 = 0;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            v |= u64::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(Error::Protobuf("varint too long"))
    }

    /// Next field key, or `None` at the end of the input.
    pub(crate) fn key(&mut self) -> Result<Option<(u32, u8)>, Error> {
        if !self.fill()? {
            return Ok(None);
        }
        split_key(self.varint()?).map(Some)
    }

    fn len_prefix(&mut self) -> Result<usize, Error> {
        usize::try_from(self.varint()?).map_err(|_| Error::Protobuf("length too large"))
    }

    /// Reads a length-delimited field into `out`, replacing its contents.
    /// A field longer than [`MAX_ENTITY_BYTES`] is skipped instead, returning
    /// `false`; a corrupt length still fails once the input runs out.
    pub(crate) fn message(&mut self, out: &mut Vec<u8>) -> Result<bool, Error> {
        let mut n = self.len_prefix()?;
        if n > MAX_ENTITY_BYTES {
            self.discard(n as u64)?;
            return Ok(false);
        }
        out.clear();
        out.reserve(n);
        while n > 0 {
            if !self.fill()? {
                return Err(Error::Protobuf("truncated field"));
            }
            let take = n.min(self.len - self.pos);
            out.extend_from_slice(&self.buf[self.pos..self.pos + take]);
            self.pos += take;
            n -= take;
        }
        Ok(true)
    }

    /// Discards `n` bytes without buffering them.
    fn discard(&mut self, mut n: u64) -> Result<(), Error> {
        while n > 0 {
            if !self.fill()? {
                return Err(Error::Protobuf("truncated field"));
            }
            let take = (self.len - self.pos).min(usize::try_from(n).unwrap_or(usize::MAX));
            self.pos += take;
            n -= take as u64;
        }
        Ok(())
    }

    pub(crate) fn skip(&mut self, wire: u8) -> Result<(), Error> {
        match wire {
            VARINT => self.varint().map(drop),
            I64 => self.discard(8),
            LEN => {
                let n = self.varint()?;
                self.discard(n)
            }
            I32 => self.discard(4),
            _ => Err(Error::Protobuf("unsupported wire type")),
        }
    }
}

/// Splits a field key into (field number, wire type).
fn split_key(k: u64) -> Result<(u32, u8), Error> {
    let field = u32::try_from(k >> 3).map_err(|_| Error::Protobuf("field number too large"))?;
    if field == 0 {
        return Err(Error::Protobuf("field number 0"));
    }
    Ok((field, (k & 7) as u8))
}

pub(crate) const VARINT: u8 = 0;
const I64: u8 = 1;
pub(crate) const LEN: u8 = 2;
const I32: u8 = 5;

/// Minimal protobuf wire-format reader over a byte slice.
pub(crate) struct Pb<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Pb<'a> {
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Pb { buf, pos: 0 }
    }

    fn varint(&mut self) -> Result<u64, Error> {
        let mut v: u64 = 0;
        for shift in (0..64).step_by(7) {
            let b = *self
                .buf
                .get(self.pos)
                .ok_or(Error::Protobuf("truncated varint"))?;
            self.pos += 1;
            v |= u64::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(Error::Protobuf("varint too long"))
    }

    /// Next field key, or `None` at the end of the message.
    pub(crate) fn key(&mut self) -> Result<Option<(u32, u8)>, Error> {
        if self.pos >= self.buf.len() {
            return Ok(None);
        }
        split_key(self.varint()?).map(Some)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.buf.len());
        let end = end.ok_or(Error::Protobuf("truncated field"))?;
        let out = &self.buf[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    pub(crate) fn bytes(&mut self) -> Result<&'a [u8], Error> {
        let n = usize::try_from(self.varint()?).map_err(|_| Error::Protobuf("length too large"))?;
        self.take(n)
    }

    pub(crate) fn str(&mut self) -> Result<&'a str, Error> {
        core::str::from_utf8(self.bytes()?).map_err(|_| Error::Protobuf("string is not UTF-8"))
    }

    pub(crate) fn string(&mut self) -> Result<String, Error> {
        self.str().map(String::from)
    }

    /// `int32`/`enum` (negative values are sign-extended to 64 bits on the wire).
    pub(crate) fn int32(&mut self) -> Result<i32, Error> {
        Ok(self.varint()? as i64 as i32)
    }

    pub(crate) fn int64(&mut self) -> Result<i64, Error> {
        Ok(self.varint()? as i64)
    }

    pub(crate) fn uint32(&mut self) -> Result<u32, Error> {
        Ok(self.varint()? as u32)
    }

    pub(crate) fn skip(&mut self, wire: u8) -> Result<(), Error> {
        match wire {
            VARINT => self.varint().map(drop),
            I64 => self.take(8).map(drop),
            LEN => self.bytes().map(drop),
            I32 => self.take(4).map(drop),
            _ => Err(Error::Protobuf("unsupported wire type")),
        }
    }
}

/// Decodes `wire` as the expected type or fails, so a field with the right
/// number but wrong type can't be misread.
pub(crate) fn expect(wire: u8, want: u8) -> Result<(), Error> {
    if wire == want {
        Ok(())
    } else {
        Err(Error::Protobuf("unexpected wire type"))
    }
}

fn decode_header(buf: &[u8]) -> Result<Option<i64>, Error> {
    let mut r = Pb::new(buf);
    let mut ts = None;
    while let Some((field, wire)) = r.key()? {
        match field {
            3 => {
                expect(wire, VARINT)?;
                ts = Some(r.int64()?);
            }
            _ => r.skip(wire)?,
        }
    }
    Ok(ts)
}

/// What a TripUpdate or VehiclePosition says of its trip, for deciding
/// whether to decode it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TripRef<'a> {
    pub trip_id: Option<&'a str>,
    pub relationship: TripRelationship,
    pub route_id: Option<&'a str>,
    /// True of a VehiclePosition's trip, false of a TripUpdate's.
    pub vehicle: bool,
}

/// The trip of a TripUpdate or VehiclePosition (both keep the
/// TripDescriptor in field 1), without allocating.
fn peek_trip(buf: &[u8]) -> Result<TripRef<'_>, Error> {
    let mut r = Pb::new(buf);
    while let Some((field, wire)) = r.key()? {
        if (field, wire) == (1, LEN) {
            let mut t = Pb::new(r.bytes()?);
            let mut trip = TripRef::default();
            while let Some((f, w)) = t.key()? {
                match (f, w) {
                    (1, LEN) => trip.trip_id = Some(t.str()?),
                    (4, VARINT) => trip.relationship = trip_relationship(t.int32()?),
                    // Only a hint for filtering: a route ID that isn't
                    // UTF-8 doesn't fail the feed.
                    (5, LEN) => trip.route_id = core::str::from_utf8(t.bytes()?).ok(),
                    _ => t.skip(w)?,
                }
            }
            return Ok(trip);
        }
        r.skip(wire)?;
    }
    Ok(TripRef::default())
}

fn trip_relationship(n: i32) -> TripRelationship {
    match n {
        0 => TripRelationship::Scheduled,
        1 => TripRelationship::Added,
        2 => TripRelationship::Unscheduled,
        3 => TripRelationship::Canceled,
        5 => TripRelationship::Replacement,
        6 => TripRelationship::Duplicated,
        7 => TripRelationship::Deleted,
        8 => TripRelationship::New,
        n => TripRelationship::Unknown(n),
    }
}

#[derive(Default)]
struct TripDescriptor<'a> {
    trip_id: String,
    start_date: Option<NaiveDate>,
    start_time: Option<u32>,
    relationship: TripRelationship,
    route_id: Option<&'a str>,
    direction_id: Option<u8>,
}

fn decode_trip_descriptor(buf: &[u8]) -> Result<TripDescriptor<'_>, Error> {
    let mut r = Pb::new(buf);
    let mut t = TripDescriptor::default();
    while let Some((field, wire)) = r.key()? {
        match field {
            1 => {
                expect(wire, LEN)?;
                t.trip_id = r.string()?;
            }
            2 => {
                expect(wire, LEN)?;
                t.start_time = parse_gtfs_time(r.str()?);
            }
            3 => {
                expect(wire, LEN)?;
                t.start_date = parse_gtfs_date(r.str()?);
            }
            4 => {
                expect(wire, VARINT)?;
                t.relationship = trip_relationship(r.int32()?);
            }
            5 => {
                expect(wire, LEN)?;
                t.route_id = core::str::from_utf8(r.bytes()?)
                    .ok()
                    .filter(|id| !id.is_empty());
            }
            6 => {
                expect(wire, VARINT)?;
                t.direction_id = u8::try_from(r.int32()?).ok();
            }
            _ => r.skip(wire)?,
        }
    }
    Ok(t)
}

fn decode_vehicle_id(buf: &[u8]) -> Result<Option<String>, Error> {
    let mut r = Pb::new(buf);
    let mut id = None;
    while let Some((field, wire)) = r.key()? {
        match field {
            1 => {
                expect(wire, LEN)?;
                id = Some(r.string()?);
            }
            _ => r.skip(wire)?,
        }
    }
    Ok(id)
}

fn decode_event(buf: &[u8]) -> Result<StopTimeEvent, Error> {
    let mut r = Pb::new(buf);
    let mut e = StopTimeEvent::default();
    while let Some((field, wire)) = r.key()? {
        match field {
            1 => {
                expect(wire, VARINT)?;
                e.delay = Some(r.int32()?);
            }
            2 => {
                expect(wire, VARINT)?;
                e.time = Some(r.int64()?);
            }
            _ => r.skip(wire)?,
        }
    }
    Ok(e)
}

fn decode_stop_time_update(buf: &[u8]) -> Result<StopTimeUpdate, Error> {
    let mut r = Pb::new(buf);
    let mut u = StopTimeUpdate::default();
    while let Some((field, wire)) = r.key()? {
        match field {
            1 => {
                expect(wire, VARINT)?;
                u.stop_sequence = Some(r.uint32()?);
            }
            2 => {
                expect(wire, LEN)?;
                u.arrival = Some(decode_event(r.bytes()?)?);
            }
            3 => {
                expect(wire, LEN)?;
                u.departure = Some(decode_event(r.bytes()?)?);
            }
            4 => {
                expect(wire, LEN)?;
                u.stop_id = Some(r.string()?);
            }
            5 => {
                expect(wire, VARINT)?;
                u.relationship = match r.int32()? {
                    0 => StopRelationship::Scheduled,
                    1 => StopRelationship::Skipped,
                    2 => StopRelationship::NoData,
                    3 => StopRelationship::Unscheduled,
                    n => StopRelationship::Unknown(n),
                };
            }
            _ => r.skip(wire)?,
        }
    }
    Ok(u)
}

/// `TripUpdate.trip_properties.trip_headsign`.
fn decode_trip_headsign(buf: &[u8]) -> Result<Option<String>, Error> {
    let mut r = Pb::new(buf);
    let mut headsign = None;
    while let Some((field, wire)) = r.key()? {
        match (field, wire) {
            // Only for show, and only of an extra trip: a headsign that
            // isn't UTF-8 doesn't fail the feed.
            (5, LEN) => {
                headsign = core::str::from_utf8(r.bytes()?)
                    .ok()
                    .filter(|h| !h.is_empty())
                    .map(String::from);
            }
            _ => r.skip(wire)?,
        }
    }
    Ok(headsign)
}

fn decode_trip_update(buf: &[u8]) -> Result<TripUpdate, Error> {
    let mut r = Pb::new(buf);
    let mut tu = TripUpdate::default();
    let mut headsign = None;
    while let Some((field, wire)) = r.key()? {
        match field {
            1 => {
                expect(wire, LEN)?;
                let t = decode_trip_descriptor(r.bytes()?)?;
                tu.trip_id = t.trip_id;
                tu.start_date = t.start_date;
                tu.start_time = t.start_time;
                tu.relationship = t.relationship;
                if let Some(route_id) = t.route_id.filter(|_| t.relationship.is_extra()) {
                    tu.extra = Some(Box::new(ExtraTrip {
                        route_id: route_id.into(),
                        direction_id: t.direction_id,
                        headsign: None,
                    }));
                }
            }
            2 => {
                expect(wire, LEN)?;
                tu.stop_time_updates
                    .push(decode_stop_time_update(r.bytes()?)?);
            }
            3 => {
                expect(wire, LEN)?;
                tu.vehicle_id = decode_vehicle_id(r.bytes()?)?;
            }
            4 => {
                expect(wire, VARINT)?;
                tu.timestamp = Some(r.int64()?);
            }
            5 => {
                expect(wire, VARINT)?;
                tu.delay = Some(r.int32()?);
            }
            6 => {
                expect(wire, LEN)?;
                headsign = decode_trip_headsign(r.bytes()?)?;
            }
            _ => r.skip(wire)?,
        }
    }
    if let Some(extra) = &mut tu.extra {
        extra.headsign = headsign;
    }
    Ok(tu)
}

fn decode_vehicle(buf: &[u8]) -> Result<VehiclePosition, Error> {
    let mut r = Pb::new(buf);
    let mut vp = VehiclePosition::default();
    while let Some((field, wire)) = r.key()? {
        match field {
            1 => {
                expect(wire, LEN)?;
                let t = decode_trip_descriptor(r.bytes()?)?;
                vp.trip_id = t.trip_id;
                vp.start_date = t.start_date;
                vp.start_time = t.start_time;
            }
            3 => {
                expect(wire, VARINT)?;
                vp.current_stop_sequence = Some(r.uint32()?);
            }
            5 => {
                expect(wire, VARINT)?;
                vp.timestamp = Some(r.int64()?);
            }
            7 => {
                expect(wire, LEN)?;
                vp.stop_id = Some(r.string()?);
            }
            8 => {
                expect(wire, LEN)?;
                vp.vehicle_id = decode_vehicle_id(r.bytes()?)?;
            }
            _ => r.skip(wire)?,
        }
    }
    Ok(vp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::rt;
    use alloc::vec;

    fn date(y: i32, m: u32, d: u32) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(y, m, d)
    }

    fn decode(buf: &[u8]) -> Realtime {
        let mut r = Realtime::default();
        r.decode_feed(buf, |t| t.starts_with('T')).unwrap();
        r
    }

    #[test]
    fn decodes_a_trip_update() {
        let buf = rt::encode(
            1_796_099_892,
            vec![rt::trip_update_entity(
                "e1",
                rt::TripUpdate {
                    trip: Some(rt::trip("T1", Some("20261130"))),
                    stop_time_update: vec![
                        rt::stu(16, "S3", Some(153), Some(1_796_099_861)),
                        rt::stu(17, "S1", Some(-140), None),
                    ],
                    vehicle: Some(rt::VehicleDescriptor {
                        id: Some("4326".into()),
                        label: None,
                    }),
                    timestamp: Some(1_796_099_860),
                    delay: Some(60),
                    trip_properties: None,
                },
            )],
        );
        let r = decode(&buf);
        assert_eq!(
            r.trip_updates,
            vec![TripUpdate {
                trip_id: "T1".into(),
                start_date: date(2026, 11, 30),
                start_time: None,
                relationship: TripRelationship::Scheduled,
                vehicle_id: Some("4326".into()),
                timestamp: Some(1_796_099_860),
                delay: Some(60),
                stop_time_updates: vec![
                    StopTimeUpdate {
                        stop_sequence: Some(16),
                        stop_id: Some("S3".into()),
                        arrival: Some(StopTimeEvent {
                            delay: Some(153),
                            time: Some(1_796_099_861)
                        }),
                        departure: Some(StopTimeEvent {
                            delay: Some(153),
                            time: Some(1_796_099_861)
                        }),
                        relationship: StopRelationship::Scheduled,
                    },
                    StopTimeUpdate {
                        stop_sequence: Some(17),
                        stop_id: Some("S1".into()),
                        arrival: Some(StopTimeEvent {
                            delay: Some(-140),
                            time: None
                        }),
                        departure: Some(StopTimeEvent {
                            delay: Some(-140),
                            time: None
                        }),
                        relationship: StopRelationship::Scheduled,
                    },
                ],
                extra: None,
            }]
        );
    }

    #[test]
    fn skips_unwanted_trips_and_other_entity_types() {
        let buf = rt::encode(
            100,
            vec![
                rt::trip_update_entity(
                    "a",
                    rt::TripUpdate {
                        trip: Some(rt::trip("X9", None)),
                        ..Default::default()
                    },
                ),
                rt::FeedEntity {
                    id: "alert".into(),
                    alert: Some(vec![1, 2, 3]),
                    ..Default::default()
                },
                rt::trip_update_entity(
                    "b",
                    rt::TripUpdate {
                        trip: Some(rt::trip("T2", None)),
                        ..Default::default()
                    },
                ),
            ],
        );
        let r = decode(&buf);
        assert_eq!(r.trip_updates.len(), 1);
        assert_eq!(r.trip_updates[0].trip_id, "T2");
    }

    #[test]
    fn skips_deleted_entities() {
        let mut deleted_tu = rt::trip_update_entity(
            "gone-tu",
            rt::TripUpdate {
                trip: Some(rt::trip("T1", None)),
                ..Default::default()
            },
        );
        deleted_tu.is_deleted = Some(true);

        let mut deleted_vp = rt::vehicle_entity(
            "gone-vp",
            rt::VehiclePosition {
                trip: Some(rt::trip("T1", None)),
                ..Default::default()
            },
        );
        deleted_vp.is_deleted = Some(true);

        let mut active_tu = rt::trip_update_entity(
            "keep-tu",
            rt::TripUpdate {
                trip: Some(rt::trip("T2", None)),
                ..Default::default()
            },
        );
        active_tu.is_deleted = Some(false);

        let mut active_vp = rt::vehicle_entity(
            "keep-vp",
            rt::VehiclePosition {
                trip: Some(rt::trip("T2", None)),
                ..Default::default()
            },
        );
        active_vp.is_deleted = Some(false);

        let buf = rt::encode(100, vec![deleted_tu, deleted_vp, active_tu, active_vp]);
        let r = decode(&buf);
        assert_eq!(r.trip_updates.len(), 1);
        assert_eq!(r.trip_updates[0].trip_id, "T2");
        assert_eq!(r.vehicles.len(), 1);
        assert_eq!(r.vehicles[0].trip_id, "T2");

        // Protobuf fields may arrive out of tag order: field 3 (trip_update)
        // before field 2 (is_deleted = true) must still be skipped, and must
        // not drop `prev` records in `decode_feed_superseding`.
        let raw_tu = prost::Message::encode_to_vec(&rt::TripUpdate {
            trip: Some(rt::trip("T2", None)),
            ..Default::default()
        });
        let mut out_of_order_entity = Vec::new();
        prost::encoding::bytes::encode(3, &raw_tu, &mut out_of_order_entity);
        prost::encoding::bool::encode(2, &true, &mut out_of_order_entity);
        let mut feed_bytes = Vec::new();
        prost::encoding::bytes::encode(2, &out_of_order_entity, &mut feed_bytes);

        let mut prev = decode(&buf);
        let mut fresh = Realtime::default();
        fresh
            .decode_feed_superseding(&feed_bytes[..], |_| true, |_| true, &mut prev)
            .unwrap();
        assert!(fresh.trip_updates.is_empty());
        assert_eq!(prev.trip_updates.len(), 1);
        assert_eq!(prev.trip_updates[0].trip_id, "T2");
    }

    #[test]
    fn decodes_trip_start_times() {
        let mut t = rt::trip("T1", Some("20261130"));
        t.start_time = Some("25:20:00".into());
        let buf = rt::encode(
            1,
            vec![
                rt::trip_update_entity(
                    "a",
                    rt::TripUpdate {
                        trip: Some(t.clone()),
                        ..Default::default()
                    },
                ),
                rt::vehicle_entity(
                    "v",
                    rt::VehiclePosition {
                        trip: Some(t),
                        ..Default::default()
                    },
                ),
            ],
        );
        let r = decode(&buf);
        assert_eq!(r.trip_updates[0].start_time, Some(25 * 3600 + 20 * 60));
        assert_eq!(r.vehicles[0].start_time, Some(25 * 3600 + 20 * 60));
    }

    #[test]
    fn falls_back_to_header_timestamp() {
        let buf = rt::encode(
            555,
            vec![rt::trip_update_entity(
                "a",
                rt::TripUpdate {
                    trip: Some(rt::trip("T1", None)),
                    ..Default::default()
                },
            )],
        );
        assert_eq!(decode(&buf).trip_updates[0].timestamp, Some(555));
    }

    #[test]
    fn decodes_what_an_added_trip_says_of_itself() {
        let entity = |relationship: i32, route: Option<&str>| rt::FeedEntity {
            id: "e".into(),
            trip_update: Some(rt::TripUpdate {
                trip: Some(rt::TripDescriptor {
                    trip_id: Some("X1".into()),
                    schedule_relationship: Some(relationship),
                    route_id: route.map(Into::into),
                    direction_id: Some(1),
                    ..Default::default()
                }),
                trip_properties: Some(rt::TripProperties {
                    trip_headsign: Some("Stadium".into()),
                }),
                stop_time_update: vec![rt::StopTimeUpdate::default()],
                ..Default::default()
            }),
            ..Default::default()
        };
        let decode = |entity: rt::FeedEntity, extras: bool| {
            let feed = rt::encode(1_796_099_892, vec![entity]);
            let mut r = Realtime::default();
            r.decode_feed_with(&feed[..], |t| extras && t.relationship.is_extra(), |_| true)
                .unwrap();
            r.trip_updates
        };
        for relationship in [1, 8] {
            let kept = decode(entity(relationship, Some("R1")), true);
            assert_eq!(
                kept[0].extra.as_deref(),
                Some(&ExtraTrip {
                    route_id: "R1".into(),
                    direction_id: Some(1),
                    headsign: Some("Stadium".into()),
                })
            );
        }
        // Without a route there's nothing to list it under.
        assert_eq!(decode(entity(8, None), true)[0].extra, None);
        // Only when asked for, and only trips that are extra.
        assert!(decode(entity(8, Some("R1")), false).is_empty());
        assert!(decode(entity(0, Some("R1")), true).is_empty());
    }

    #[test]
    fn decodes_relationships() {
        let mut canceled = rt::trip("T1", None);
        canceled.schedule_relationship = Some(3);
        let mut skipped = rt::stu(2, "S1", None, None);
        skipped.schedule_relationship = Some(1);
        let mut no_data = rt::stu(3, "S2", None, None);
        no_data.schedule_relationship = Some(2);
        let buf = rt::encode(
            1,
            vec![
                rt::trip_update_entity(
                    "a",
                    rt::TripUpdate {
                        trip: Some(canceled),
                        ..Default::default()
                    },
                ),
                rt::trip_update_entity(
                    "b",
                    rt::TripUpdate {
                        trip: Some(rt::trip("T2", None)),
                        stop_time_update: vec![skipped, no_data],
                        ..Default::default()
                    },
                ),
            ],
        );
        let r = decode(&buf);
        assert_eq!(r.trip_updates[0].relationship, TripRelationship::Canceled);
        let stus = &r.trip_updates[1].stop_time_updates;
        assert_eq!(stus[0].relationship, StopRelationship::Skipped);
        assert_eq!(stus[1].relationship, StopRelationship::NoData);
    }

    #[test]
    fn decodes_vehicle_positions_skipping_fixed_width_fields() {
        let buf = rt::encode(
            1_796_099_892,
            vec![rt::vehicle_entity(
                "v",
                rt::VehiclePosition {
                    trip: Some(rt::trip("T1", Some("20261130"))),
                    position: Some(rt::Position {
                        latitude: 47.6,
                        longitude: -122.3,
                        speed_like_double: Some(3.5),
                    }),
                    current_stop_sequence: Some(17),
                    current_status: Some(2),
                    timestamp: Some(1_796_099_860),
                    stop_id: Some("S1".into()),
                    vehicle: Some(rt::VehicleDescriptor {
                        id: Some("4326".into()),
                        label: Some("x".into()),
                    }),
                },
            )],
        );
        assert_eq!(
            decode(&buf).vehicles,
            vec![VehiclePosition {
                trip_id: "T1".into(),
                start_date: date(2026, 11, 30),
                start_time: None,
                vehicle_id: Some("4326".into()),
                current_stop_sequence: Some(17),
                stop_id: Some("S1".into()),
                timestamp: Some(1_796_099_860),
            }]
        );
    }

    #[test]
    fn merges_multiple_feeds() {
        let tu = rt::encode(
            1,
            vec![rt::trip_update_entity(
                "a",
                rt::TripUpdate {
                    trip: Some(rt::trip("T1", None)),
                    ..Default::default()
                },
            )],
        );
        let vp = rt::encode(
            1,
            vec![rt::vehicle_entity(
                "v",
                rt::VehiclePosition {
                    trip: Some(rt::trip("T1", None)),
                    ..Default::default()
                },
            )],
        );
        let mut r = Realtime::default();
        r.decode_feed(&tu[..], |_| true).unwrap();
        r.decode_feed(&vp[..], |_| true).unwrap();
        assert_eq!((r.trip_updates.len(), r.vehicles.len()), (1, 1));
    }

    fn sample_entities() -> Vec<rt::FeedEntity> {
        vec![
            rt::trip_update_entity(
                "a",
                rt::TripUpdate {
                    trip: Some(rt::trip("T1", Some("20261130"))),
                    stop_time_update: vec![rt::stu(2, "S1", Some(60), None)],
                    ..Default::default()
                },
            ),
            rt::FeedEntity {
                id: "alert".into(),
                alert: Some(vec![7; 300]),
                ..Default::default()
            },
            rt::trip_update_entity(
                "b",
                rt::TripUpdate {
                    trip: Some(rt::trip("X9", None)),
                    stop_time_update: vec![rt::stu(1, "S9", Some(5), None)],
                    ..Default::default()
                },
            ),
            rt::vehicle_entity(
                "v",
                rt::VehiclePosition {
                    trip: Some(rt::trip("T2", None)),
                    timestamp: Some(42),
                    ..Default::default()
                },
            ),
        ]
    }

    #[test]
    fn streams_a_feed_split_at_every_byte() {
        use crate::testutil::Trickle;
        let buf = rt::encode(555, sample_entities());
        let mut streamed = Realtime::default();
        streamed
            .decode_feed(Trickle(&buf), |t| t.starts_with('T'))
            .unwrap();
        assert_eq!(streamed, decode(&buf));
        assert_eq!(streamed.trip_updates.len(), 1);
        assert_eq!(streamed.vehicles.len(), 1);
    }

    #[test]
    fn header_after_the_entities_still_supplies_timestamps() {
        use crate::testutil::Trickle;
        let buf = rt::encode_header_last(555, sample_entities());
        let mut r = Realtime::default();
        r.decode_feed(Trickle(&buf), |t| t.starts_with('T'))
            .unwrap();
        assert_eq!(r.trip_updates[0].timestamp, Some(555));
        // A record's own timestamp still wins.
        assert_eq!(r.vehicles[0].timestamp, Some(42));
        assert_eq!(r, decode(&rt::encode(555, sample_entities())));
    }

    #[test]
    fn an_absurd_entity_length_is_an_error_not_an_allocation() {
        // Field 2 (entity), wire type LEN, length 2^40.
        let junk = [0x12, 0x80, 0x80, 0x80, 0x80, 0x80, 0x20];
        let mut r = Realtime::default();
        assert_eq!(
            r.decode_feed(&junk[..], |_| true),
            Err(Error::Protobuf("truncated field"))
        );
    }

    #[test]
    fn an_oversized_entity_is_skipped_not_fatal() {
        let mut entities = sample_entities();
        entities.insert(
            1,
            rt::FeedEntity {
                id: "huge alert".into(),
                alert: Some(vec![1; MAX_ENTITY_BYTES + 1]),
                ..Default::default()
            },
        );
        let r = decode(&rt::encode(555, entities));
        assert_eq!(r, decode(&rt::encode(555, sample_entities())));
    }

    fn tu_at(trip: &str, start_date: Option<NaiveDate>, timestamp: Option<i64>) -> TripUpdate {
        TripUpdate {
            trip_id: trip.into(),
            start_date,
            timestamp,
            delay: Some(540),
            ..Default::default()
        }
    }

    #[test]
    fn merge_previous_keeps_recent_updates_for_trips_that_dropped_out() {
        let now = 10_000;
        let prev = Realtime {
            trip_updates: vec![
                tu_at("E1", date(2026, 11, 30), Some(now - 120)), // dropped, recent
                tu_at("E2", date(2026, 11, 30), Some(now - 301)), // dropped, too old
                tu_at("E3", date(2026, 11, 30), Some(now - 60)),  // still in the feed
                tu_at("E4", None, None),                          // age unknown
                tu_at("E3", date(2026, 11, 29), Some(now - 60)),  // another day's E3
            ],
            vehicles: vec![
                VehiclePosition {
                    trip_id: "E1".into(),
                    timestamp: Some(now - 30),
                    ..Default::default()
                },
                VehiclePosition {
                    trip_id: "E5".into(),
                    timestamp: Some(now - 900),
                    ..Default::default()
                },
            ],
        };
        let mut fresh = Realtime {
            trip_updates: vec![TripUpdate {
                delay: Some(0),
                ..tu_at("E3", date(2026, 11, 30), Some(now))
            }],
            vehicles: vec![],
        };
        fresh.merge_previous(prev, now);
        let kept: Vec<_> = fresh
            .trip_updates
            .iter()
            .map(|t| (t.trip_id.as_str(), t.start_date, t.delay))
            .collect();
        assert_eq!(
            kept,
            vec![
                ("E3", date(2026, 11, 30), Some(0)),
                ("E1", date(2026, 11, 30), Some(540)),
                ("E3", date(2026, 11, 29), Some(540)),
            ]
        );
        let vehicles: Vec<_> = fresh.vehicles.iter().map(|v| v.trip_id.as_str()).collect();
        assert_eq!(vehicles, vec!["E1"]);
    }

    #[test]
    fn a_feed_that_fails_partway_adds_nothing() {
        let buf = rt::encode(555, sample_entities());
        let mut r = Realtime::default();
        assert!(
            r.decode_feed(&buf[..buf.len() - 1], |t| t.starts_with('T'))
                .is_err()
        );
        assert_eq!(r, Realtime::default());

        // Records from an earlier feed survive a later one failing.
        r.decode_feed(&buf[..], |t| t.starts_with('T')).unwrap();
        let first = r.clone();
        assert!(!first.trip_updates.is_empty());
        assert!(
            r.decode_feed(&buf[..buf.len() - 1], |t| t.starts_with('T'))
                .is_err()
        );
        assert_eq!(r, first);
    }

    #[test]
    fn a_feed_cut_between_entities_keeps_its_missing_trips_through_carry_forward() {
        // A body with no known end (no Content-Length, not chunked) that's
        // cut off between two entities still decodes, missing the trips
        // after the cut. GTFS-RT can't tell, so platforms that carry the
        // last poll forward recover those trips from it.
        let entity = |trip: &str| {
            rt::trip_update_entity(
                trip,
                rt::TripUpdate {
                    trip: Some(rt::trip(trip, Some("20261130"))),
                    delay: Some(60),
                    ..Default::default()
                },
            )
        };
        let now = 10_030;
        // The cut feed is a prefix of the whole one: what a dropped
        // connection leaves.
        let whole = rt::encode(now as u64, vec![entity("T1"), entity("T2")]);
        let cut = rt::encode(now as u64, vec![entity("T1")]);
        assert!(whole.starts_with(&cut));

        let prev = decode(&whole);
        let mut fresh = decode(&cut);
        let trips = |r: &Realtime| {
            r.trip_updates
                .iter()
                .map(|t| t.trip_id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(trips(&fresh), ["T1"]);
        fresh.merge_previous(prev, now);
        assert_eq!(trips(&fresh), ["T1", "T2"]);
    }

    #[test]
    fn decoding_superseding_drops_the_last_polls_records_for_the_new_trips() {
        let entity = |trip: &str, date: &str| {
            rt::trip_update_entity(
                trip,
                rt::TripUpdate {
                    trip: Some(rt::trip(trip, Some(date))),
                    ..Default::default()
                },
            )
        };
        let vehicle = |trip: &str| {
            rt::vehicle_entity(
                trip,
                rt::VehiclePosition {
                    trip: Some(rt::trip(trip, Some("20261130"))),
                    ..Default::default()
                },
            )
        };
        let now = 10_000;
        let mut prev = decode(&rt::encode(
            now as u64 - 60,
            vec![
                entity("T1", "20261130"),
                entity("T1", "20261130"), // a duplicate: both go
                entity("T1", "20261129"), // another day's T1: stays
                entity("T2", "20261130"),
                vehicle("T1"),
                vehicle("T2"),
            ],
        ));
        let feed = rt::encode(now as u64, vec![entity("T1", "20261130"), vehicle("T2")]);
        let mut fresh = Realtime::default();
        fresh
            .decode_feed_superseding(
                &feed[..],
                |t| t.trip_id.is_some_and(|id| id.starts_with('T')),
                |_| true,
                &mut prev,
            )
            .unwrap();
        let instances = |r: &Realtime| {
            r.trip_updates
                .iter()
                .map(|t| (t.trip_id.clone(), t.start_date))
                .collect::<Vec<_>>()
        };
        let vehicles = |r: &Realtime| {
            r.vehicles
                .iter()
                .map(|v| v.trip_id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(instances(&fresh), [("T1".into(), date(2026, 11, 30))]);
        assert_eq!(
            instances(&prev),
            [
                ("T1".into(), date(2026, 11, 29)),
                ("T2".into(), date(2026, 11, 30))
            ]
        );
        assert_eq!(vehicles(&fresh), ["T2"]);
        assert_eq!(vehicles(&prev), ["T1"]);

        // What's left carries forward as before.
        fresh.merge_previous(prev, now);
        assert_eq!(fresh.trip_updates.len(), 3);
        assert_eq!(vehicles(&fresh), ["T2", "T1"]);
    }

    #[test]
    fn a_superseding_feed_that_fails_partway_keeps_what_it_decoded() {
        // The last poll's records for the trips decoded so far are gone, so
        // those trips keep their new records; the rest still carry forward.
        let entity = |trip: &str| {
            rt::trip_update_entity(
                trip,
                rt::TripUpdate {
                    trip: Some(rt::trip(trip, None)),
                    ..Default::default()
                },
            )
        };
        let mut prev = decode(&rt::encode(1, vec![entity("T1"), entity("T2")]));
        let feed = rt::encode(2, vec![entity("T1"), entity("T2")]);
        let cut = rt::encode(2, vec![entity("T1")]).len() + 3;
        let mut fresh = Realtime::default();
        assert!(
            fresh
                .decode_feed_superseding(&feed[..cut], |_| true, |_| true, &mut prev)
                .is_err()
        );
        let trips = |r: &Realtime| {
            r.trip_updates
                .iter()
                .map(|t| t.trip_id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(trips(&fresh), ["T1"]);
        assert_eq!(fresh.trip_updates[0].timestamp, Some(2));
        assert_eq!(trips(&prev), ["T2"]);
    }

    #[test]
    fn merge_previous_does_not_carry_trips_only_the_feed_knows() {
        let now = 1_000_000;
        let prev = Realtime {
            trip_updates: vec![
                tu_at("T1", None, Some(now - 60)),
                TripUpdate {
                    relationship: TripRelationship::New,
                    extra: Some(Box::default()),
                    ..tu_at("X1", None, Some(now - 60))
                },
            ],
            vehicles: vec![],
        };
        let mut fresh = Realtime::default();
        fresh.merge_previous(prev, now);
        let kept: Vec<_> = fresh
            .trip_updates
            .iter()
            .map(|t| t.trip_id.as_str())
            .collect();
        assert_eq!(kept, ["T1"]);
    }

    #[test]
    fn merge_previous_does_not_keep_future_records_forever() {
        // A clock far behind the feed's: the record isn't "recent".
        let now = 10_000;
        let mut fresh = Realtime::default();
        fresh.merge_previous(
            Realtime {
                trip_updates: vec![tu_at("E1", date(2026, 11, 30), Some(now + 3600))],
                vehicles: vec![],
            },
            now,
        );
        assert!(fresh.trip_updates.is_empty());
    }

    #[test]
    fn merge_previous_handles_extreme_timestamps_without_overflow() {
        for (now, ts, keep) in [
            (10_000, i64::MIN, false),
            (10_000, i64::MIN + 10_000, false),
            (0, i64::MIN, false),
            (-10_000, i64::MAX, false),
            (i64::MIN, i64::MAX, false),
            (i64::MAX, i64::MIN, false),
            (i64::MAX, i64::MAX - CARRY_FORWARD_SECS, true),
            (i64::MIN, i64::MIN + CARRY_FORWARD_SECS, true),
        ] {
            let mut fresh = Realtime::default();
            fresh.merge_previous(
                Realtime {
                    trip_updates: vec![tu_at("E1", date(2026, 11, 30), Some(ts))],
                    vehicles: vec![VehiclePosition {
                        trip_id: "E1".into(),
                        timestamp: Some(ts),
                        ..Default::default()
                    }],
                },
                now,
            );
            assert_eq!(
                fresh.trip_updates.len(),
                usize::from(keep),
                "tu ({now}, {ts})"
            );
            assert_eq!(fresh.vehicles.len(), usize::from(keep), "vp ({now}, {ts})");
        }
    }

    #[test]
    fn merge_previous_tells_frequency_instances_apart() {
        let now = 10_000;
        let at = |start| TripUpdate {
            start_time: Some(start),
            ..tu_at("F", date(2026, 11, 30), Some(now - 10))
        };
        let mut fresh = Realtime {
            trip_updates: vec![at(32_400)],
            vehicles: vec![],
        };
        fresh.merge_previous(
            Realtime {
                trip_updates: vec![at(32_400), at(33_600)],
                vehicles: vec![],
            },
            now,
        );
        let starts: Vec<_> = fresh.trip_updates.iter().map(|t| t.start_time).collect();
        assert_eq!(starts, vec![Some(32_400), Some(33_600)]);
    }

    #[test]
    fn empty_feed_is_fine() {
        assert_eq!(decode(&[]), Realtime::default());
    }

    #[test]
    fn truncated_input_is_an_error() {
        let buf = rt::encode(
            1,
            vec![rt::trip_update_entity(
                "a",
                rt::TripUpdate {
                    trip: Some(rt::trip("T1", None)),
                    ..Default::default()
                },
            )],
        );
        let mut r = Realtime::default();
        assert!(matches!(
            r.decode_feed(&buf[..buf.len() - 3], |_| true),
            Err(Error::Protobuf(_))
        ));
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        let mut r = Realtime::default();
        for junk in [
            &[0xFFu8; 12][..],
            &[0x12, 0x7F, 0x00],
            &[0x0B, 0x01],
            b"<html>404</html>",
        ] {
            assert!(r.decode_feed(junk, |_| true).is_err(), "{junk:?}");
        }
    }
}
