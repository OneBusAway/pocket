//! Saving and loading the index in the `OBAX` binary format.
//!
//! Building the index streams the whole GTFS bundle, which takes minutes on
//! an ESP32. Platforms build it once (say, nightly), save it, and load the
//! saved copy at boot (design doc §4.1, §6.3).
//!
//! Layout, little-endian:
//!
//! ```text
//! magic        "OBAX"
//! version      u16      FORMAT_VERSION; anything else is rejected
//! reserved     u16      0
//! feed_hash    [u8; 16] identifies what the index was built from
//! built_at     u32      unix time
//! payload_len  u32
//! checksum     u64      FNV-1a of the header fields above and the payload
//! payload      timezone, strings, stops, routes, services, trips,
//!              stop times, trip schedules, patterns, frequencies
//! ```
//!
//! Loading checks the checksum and every cross-reference, so a truncated or
//! corrupt file is an error, never a panic or a wrong board. It decodes as
//! it reads, so the file is never held in memory whole.

use alloc::string::String;
use alloc::vec::Vec;

use chrono::NaiveDate;

use crate::index::{Frequency, Index, Route, Service, Stop, StopTime, Str, Strings, Trip};
use crate::schedule::{Patterns, TripSchedule};
use crate::{ByteSource, Error};

/// First four bytes of every saved index.
pub const MAGIC: [u8; 4] = *b"OBAX";
/// Bumped whenever the layout changes.
pub const FORMAT_VERSION: u16 = 1;
const HEADER_LEN: usize = 4 + 2 + 2 + 16 + 4 + 4 + 8;

/// What a saved index says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexHeader {
    /// Identifies the feed and settings the index was built from, so a
    /// platform can tell whether it is still current. Chosen by the platform.
    pub feed_hash: [u8; 16],
    /// When the index was built (unix time).
    pub built_at: u32,
}

/// Where a platform keeps the saved index.
///
/// Saving is two steps so a power cut or failed write never corrupts the live
/// copy: write to a temporary location (and flush it to storage), then
/// atomically replace the live copy, e.g. with a rename.
pub trait IndexStore {
    /// Reads the live copy.
    type Reader: ByteSource;
    /// Writes `bytes` to a temporary location, durably.
    fn write_temp(&mut self, bytes: &[u8]) -> Result<(), Error>;
    /// Atomically makes the last [`write_temp`](Self::write_temp) the live copy.
    fn commit(&mut self) -> Result<(), Error>;
    /// Opens the live copy for reading, or `None` if nothing has been saved.
    fn open(&mut self) -> Result<Option<Self::Reader>, Error>;
}

/// Saves `index` to `store`: written to temp, then committed.
pub fn save_index(
    store: &mut impl IndexStore,
    index: &Index,
    header: IndexHeader,
) -> Result<(), Error> {
    store.write_temp(&index.to_bytes(header))?;
    store.commit()
}

/// Loads the live index from `store`, or `None` if nothing has been saved.
pub fn load_index(store: &mut impl IndexStore) -> Result<Option<(Index, IndexHeader)>, Error> {
    load_index_if(store, |_| true)
}

/// Like [`load_index`], but decodes the index only if `wanted` accepts its
/// header (say, its feed hash is current), returning `None` otherwise. A
/// stale index is still checked, not decoded: damage to its header can make
/// a corrupt index look stale, and that's an error, so the platform can say
/// so before it rebuilds.
pub fn load_index_if(
    store: &mut impl IndexStore,
    wanted: impl FnOnce(&IndexHeader) -> bool,
) -> Result<Option<(Index, IndexHeader)>, Error> {
    let Some(live) = store.open()? else {
        return Ok(None);
    };
    // Check the checksum (which covers the header, the payload length and
    // every count) first: before `wanted` judges the header, and before
    // decoding, so a corrupt count can't size a huge allocation. Then
    // decode from a second read.
    let header = Reader::open(live)?.verify()?;
    if !wanted(&header) {
        return Ok(None);
    }
    decode_verified(store, header).map(Some)
}

/// What [`install_and_load`] loaded.
#[derive(Debug)]
pub struct Loaded {
    pub index: Index,
    pub header: IndexHeader,
    /// Whether `bytes` were written to the store first.
    pub installed: bool,
}

/// Installs an already-encoded index (say, one built on a desktop and shipped
/// in firmware) into `store`, unless the store already holds a valid copy
/// with the same header, then loads the live copy.
///
/// The live copy is read twice: the check that decides whether to install
/// is also the checksum check that must come before decoding. After an
/// install, what was written is checked before it's decoded.
///
/// An error if `bytes` are corrupt (they never replace a good copy), if
/// they can't be written, or if the live copy can't be loaded. A corrupt
/// live copy is replaced.
pub fn install_and_load(store: &mut impl IndexStore, bytes: &[u8]) -> Result<Loaded, Error> {
    let header = read_header(bytes)?;
    // A live copy that can't even be opened is no better than a corrupt one,
    // and one with another header is replaced without reading further.
    let current = store
        .open()
        .ok()
        .flatten()
        .and_then(|live| Reader::open(live).ok())
        .filter(|r| r.header == header)
        .and_then(|r| r.verify().ok());
    let installed = current != Some(header);
    if installed {
        store.write_temp(bytes)?;
        store.commit()?;
        let live = store
            .open()?
            .ok_or(corrupt("index vanished after installing"))?;
        if read_header(live)? != header {
            return Err(corrupt("index changed while installing"));
        }
    }
    let (index, header) = decode_verified(store, header)?;
    Ok(Loaded {
        index,
        header,
        installed,
    })
}

/// Decodes the live copy, whose checksum was just checked and found to
/// belong to `header`.
fn decode_verified(
    store: &mut impl IndexStore,
    header: IndexHeader,
) -> Result<(Index, IndexHeader), Error> {
    let live = store
        .open()?
        .ok_or(corrupt("index vanished while loading"))?;
    let r = Reader::open(live)?;
    if r.header != header {
        return Err(corrupt("index changed while loading"));
    }
    r.decode()
}

/// Bytes of the header before the checksum.
const CHECKED_HEADER_LEN: usize = HEADER_LEN - 8;

/// FNV-1a, 64-bit, over the header fields and the payload: small and good
/// enough to catch corruption. Continues the hash `h` over `bytes`.
fn fnv(h: u64, bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(h, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

const FNV_INIT: u64 = 0xcbf2_9ce4_8422_2325;

fn corrupt(what: &'static str) -> Error {
    Error::InvalidIndex(what)
}

impl Index {
    /// The index in the `OBAX` format.
    pub fn to_bytes(&self, header: IndexHeader) -> Vec<u8> {
        let mut w = Writer(Vec::new());
        w.str(self.timezone.name());

        let (bytes, ends) = self.strings.raw_parts();
        w.str(bytes);
        w.u32s(ends);

        w.len(self.stops.len());
        for s in &self.stops {
            w.str(&s.id);
            w.str(&s.name);
        }
        w.len(self.routes.len());
        for r in &self.routes {
            w.str(&r.id);
            w.str(&r.short_name);
            w.str(&r.long_name);
            w.u16(r.route_type);
            w.opt_str(r.color.as_deref());
            w.opt_str(r.text_color.as_deref());
        }
        w.len(self.services.len());
        for s in &self.services {
            w.str(&s.id);
            w.u8(s.weekdays);
            w.opt_date(s.start_date);
            w.opt_date(s.end_date);
            w.dates(&s.added);
            w.dates(&s.removed);
        }
        w.len(self.trips.len());
        for t in &self.trips {
            w.u32(t.id.0);
            w.u32(t.headsign.0);
            w.u16(t.route);
            w.u16(t.service);
            w.u8(t.direction_id.unwrap_or(u8::MAX));
        }
        w.len(self.stop_times.len());
        for st in &self.stop_times {
            w.u32(st.trip);
            w.u32(st.stop_headsign.0);
            w.u32(st.arrival_secs);
            w.u32(st.departure_secs);
            w.u32(st.stop_sequence);
            w.u16(st.stop);
            w.u8(st.flags);
        }
        w.len(self.trip_schedules.len());
        for s in &self.trip_schedules {
            w.u32(s.start_secs);
            w.u32(s.pattern);
        }
        let (bytes, ends) = self.patterns.raw_parts();
        w.bytes(bytes);
        w.u32s(ends);
        w.len(self.frequencies.len());
        for f in &self.frequencies {
            w.u32(f.trip);
            w.u32(f.start_secs);
            w.u32(f.end_secs);
            w.u32(f.headway_secs);
            w.u8(u8::from(f.exact_times));
        }
        let payload = w.0;

        let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&header.feed_hash);
        out.extend_from_slice(&header.built_at.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        let sum = fnv(fnv(FNV_INIT, &out), &payload);
        out.extend_from_slice(&sum.to_le_bytes());
        out.extend_from_slice(&payload);
        out
    }

    /// Reads an index saved by [`to_bytes`](Self::to_bytes).
    /// The checksum is checked before decoding, so a corrupt count can't
    /// size a huge allocation.
    pub fn from_bytes(buf: &[u8]) -> Result<(Index, IndexHeader), Error> {
        read_header(buf)?;
        Self::read_from(buf)
    }

    /// Reads an index saved by [`to_bytes`](Self::to_bytes) from `src`,
    /// decoding as it goes. The checksum is only checked at the end, so
    /// callers must verify it first (as [`load_index_if`] does) when `src`
    /// may be corrupt.
    fn read_from(src: impl ByteSource) -> Result<(Index, IndexHeader), Error> {
        Reader::open(src)?.decode()
    }
}

impl<S: ByteSource> Reader<S> {
    fn decode(mut self) -> Result<(Index, IndexHeader), Error> {
        let r = &mut self;
        let tz_name = r.string()?;
        let timezone = tz_name
            .parse()
            .map_err(|_| Error::UnknownTimezone(tz_name.clone()))?;

        let bytes = r.string()?;
        let ends = r.u32s()?;
        let strings = Strings::from_raw_parts(bytes, ends).ok_or(corrupt("string table"))?;
        let string = |s: u32| {
            ((s as usize) < strings.len())
                .then_some(Str(s))
                .ok_or(corrupt("string reference"))
        };

        let stops = r.list(1, |r| {
            Ok(Stop {
                id: r.string()?,
                name: r.string()?,
            })
        })?;
        let routes = r.list(1, |r| {
            Ok(Route {
                id: r.string()?,
                short_name: r.string()?,
                long_name: r.string()?,
                route_type: r.u16()?,
                color: r.opt_string()?,
                text_color: r.opt_string()?,
            })
        })?;
        let services = r.list(1, |r| {
            Ok(Service {
                id: r.string()?,
                weekdays: r.u8()?,
                start_date: r.opt_date()?,
                end_date: r.opt_date()?,
                added: r.dates()?,
                removed: r.dates()?,
            })
        })?;
        let trips = r.list(1, |r| {
            let trip = Trip {
                id: string(r.u32()?)?,
                headsign: string(r.u32()?)?,
                route: r.u16()?,
                service: r.u16()?,
                direction_id: Some(r.u8()?).filter(|&d| d != u8::MAX),
            };
            let ok = usize::from(trip.route) < routes.len()
                && usize::from(trip.service) < services.len();
            ok.then_some(trip).ok_or(corrupt("trip reference"))
        })?;
        let stop_times = r.list(1, |r| {
            let st = StopTime {
                trip: r.u32()?,
                stop_headsign: string(r.u32()?)?,
                arrival_secs: r.u32()?,
                departure_secs: r.u32()?,
                stop_sequence: r.u32()?,
                stop: r.u16()?,
                flags: r.u8()?,
            };
            let ok = (st.trip as usize) < trips.len() && usize::from(st.stop) < stops.len();
            ok.then_some(st).ok_or(corrupt("stop time reference"))
        })?;
        let trip_schedules = r.list(1, |r| {
            Ok(TripSchedule {
                start_secs: r.u32()?,
                pattern: r.u32()?,
            })
        })?;
        let bytes = r.bytes()?;
        let ends = r.u32s()?;
        let patterns = Patterns::from_raw_parts(bytes, ends).ok_or(corrupt("pattern table"))?;
        let frequencies = r.list(1, |r| {
            let f = Frequency {
                trip: r.u32()?,
                start_secs: r.u32()?,
                end_secs: r.u32()?,
                headway_secs: r.u32()?,
                exact_times: r.u8()? != 0,
            };
            let ok =
                (f.trip as usize) < trips.len() && f.headway_secs > 0 && f.start_secs <= f.end_secs;
            ok.then_some(f).ok_or(corrupt("frequency"))
        })?;
        let header = self.finish()?;
        let schedules_ok = trip_schedules.len() == trips.len()
            && trip_schedules
                .iter()
                .all(|s| (s.pattern as usize) < patterns.len());
        if !schedules_ok {
            return Err(corrupt("trip schedules"));
        }
        // Lookups binary-search these tables; out of order, they would give
        // wrong answers or panic on a reversed slice.
        let sorted = routes.windows(2).all(|w| w[0].id < w[1].id)
            && trips
                .windows(2)
                .all(|w| strings.get(w[0].id) < strings.get(w[1].id))
            && stop_times.windows(2).all(|w| w[0].stop <= w[1].stop)
            && frequencies.windows(2).all(|w| w[0].trip <= w[1].trip);
        if !sorted {
            return Err(corrupt("table order"));
        }

        let index = Index {
            timezone,
            strings,
            stops,
            routes,
            services,
            trips,
            stop_times,
            trip_schedules,
            patterns,
            frequencies,
        };
        Ok((index, header))
    }
}

/// Checks the header and checksum of a saved index and returns the header,
/// without decoding the rest or holding it in memory.
pub fn read_header(src: impl ByteSource) -> Result<IndexHeader, Error> {
    Reader::open(src)?.verify()
}

/// Fills `out` from `src`; running out first is a truncated index.
fn read_exact(
    src: &mut impl ByteSource,
    mut out: &mut [u8],
    what: &'static str,
) -> Result<(), Error> {
    while !out.is_empty() {
        match src.read(out)? {
            0 => return Err(corrupt(what)),
            n => out = &mut out[n..],
        }
    }
    Ok(())
}

struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn len(&mut self, n: usize) {
        self.u32(n as u32);
    }
    fn bytes(&mut self, b: &[u8]) {
        self.len(b.len());
        self.0.extend_from_slice(b);
    }
    fn str(&mut self, s: impl AsRef<[u8]>) {
        self.bytes(s.as_ref());
    }
    fn opt_str(&mut self, s: Option<&str>) {
        self.u8(u8::from(s.is_some()));
        if let Some(s) = s {
            self.str(s);
        }
    }
    fn u32s(&mut self, v: &[u32]) {
        self.len(v.len());
        for &x in v {
            self.u32(x);
        }
    }
    fn date(&mut self, d: NaiveDate) {
        use chrono::Datelike;
        self.0
            .extend_from_slice(&d.num_days_from_ce().to_le_bytes());
    }
    fn opt_date(&mut self, d: Option<NaiveDate>) {
        self.u8(u8::from(d.is_some()));
        if let Some(d) = d {
            self.date(d);
        }
    }
    fn dates(&mut self, ds: &[NaiveDate]) {
        self.len(ds.len());
        for &d in ds {
            self.date(d);
        }
    }
}

/// Decodes a saved index as it reads it, hashing as it goes.
struct Reader<S> {
    src: S,
    header: IndexHeader,
    /// Payload bytes not yet read.
    left: usize,
    /// The checksum so far, and what the header says it should be.
    sum: u64,
    expected: u64,
}

impl<S: ByteSource> Reader<S> {
    /// Reads and checks the header.
    fn open(mut src: S) -> Result<Self, Error> {
        let mut head = [0; HEADER_LEN];
        read_exact(&mut src, &mut head, "truncated header")?;
        if head[0..4] != MAGIC {
            return Err(corrupt("not an OBAX index"));
        }
        let u32_at = |i: usize| u32::from_le_bytes(head[i..i + 4].try_into().expect("4 bytes"));
        let version = u16::from_le_bytes([head[4], head[5]]);
        if version != FORMAT_VERSION {
            return Err(Error::IndexVersion(version));
        }
        let mut feed_hash = [0; 16];
        feed_hash.copy_from_slice(&head[8..24]);
        Ok(Reader {
            src,
            header: IndexHeader {
                feed_hash,
                built_at: u32_at(24),
            },
            left: u32_at(28) as usize,
            sum: fnv(FNV_INIT, &head[..CHECKED_HEADER_LEN]),
            expected: u64::from_le_bytes(head[32..40].try_into().expect("8 bytes")),
        })
    }

    /// Reads the rest of the payload without decoding it and checks it.
    fn verify(mut self) -> Result<IndexHeader, Error> {
        let mut chunk = [0; 256];
        while self.left > 0 {
            let n = self.left.min(chunk.len());
            self.fill(&mut chunk[..n])?;
        }
        self.finish()
    }

    /// Checks that the payload was read exactly and matches its checksum.
    fn finish(mut self) -> Result<IndexHeader, Error> {
        if self.left != 0 {
            return Err(corrupt("trailing bytes"));
        }
        if self.src.read(&mut [0])? != 0 {
            return Err(corrupt("bytes after the payload"));
        }
        if self.sum != self.expected {
            return Err(corrupt("checksum mismatch"));
        }
        Ok(self.header)
    }

    fn fill(&mut self, out: &mut [u8]) -> Result<(), Error> {
        if out.len() > self.left {
            return Err(corrupt("truncated payload"));
        }
        read_exact(&mut self.src, out, "truncated payload")?;
        self.sum = fnv(self.sum, out);
        self.left -= out.len();
        Ok(())
    }
    fn arr<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let mut b = [0; N];
        self.fill(&mut b)?;
        Ok(b)
    }
    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.arr::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16, Error> {
        self.arr().map(u16::from_le_bytes)
    }
    fn u32(&mut self) -> Result<u32, Error> {
        self.arr().map(u32::from_le_bytes)
    }
    /// A count, checked against the bytes left (each item takes at least
    /// `min_item` bytes) so a corrupt count can't trigger a huge allocation.
    fn count(&mut self, min_item: usize) -> Result<usize, Error> {
        let n = self.u32()? as usize;
        if n.saturating_mul(min_item) > self.left {
            return Err(corrupt("truncated payload"));
        }
        Ok(n)
    }
    fn bytes(&mut self) -> Result<Vec<u8>, Error> {
        let n = self.count(1)?;
        let mut v = alloc::vec![0; n];
        self.fill(&mut v)?;
        Ok(v)
    }
    fn string(&mut self) -> Result<String, Error> {
        String::from_utf8(self.bytes()?).map_err(|_| corrupt("string is not UTF-8"))
    }
    fn opt_string(&mut self) -> Result<Option<String>, Error> {
        match self.u8()? {
            0 => Ok(None),
            1 => self.string().map(Some),
            _ => Err(corrupt("option tag")),
        }
    }
    fn u32s(&mut self) -> Result<Vec<u32>, Error> {
        self.list(4, Self::u32)
    }
    fn date(&mut self) -> Result<NaiveDate, Error> {
        let days = i32::from_le_bytes(self.arr()?);
        NaiveDate::from_num_days_from_ce_opt(days).ok_or(corrupt("date"))
    }
    fn opt_date(&mut self) -> Result<Option<NaiveDate>, Error> {
        match self.u8()? {
            0 => Ok(None),
            1 => self.date().map(Some),
            _ => Err(corrupt("option tag")),
        }
    }
    fn dates(&mut self) -> Result<Vec<NaiveDate>, Error> {
        self.list(4, Self::date)
    }
    /// A counted list of items, each at least `min_item` bytes long.
    fn list<T>(
        &mut self,
        min_item: usize,
        mut item: impl FnMut(&mut Self) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        let n = self.count(min_item)?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(item(self)?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build_index;
    use crate::testutil::{feed, stop};

    const HEADER: IndexHeader = IndexHeader {
        feed_hash: [7; 16],
        built_at: 1_796_025_600,
    };

    fn index() -> Index {
        let mut g = feed();
        g.0.insert(
            "frequencies.txt",
            b"trip_id,start_time,end_time,headway_secs,exact_times\nT2,09:00:00,10:00:00,1200,1\n",
        );
        build_index(&mut g, &[stop("S1", &[]), stop("S2", &["R1"])]).unwrap()
    }

    #[test]
    fn round_trips() {
        let ix = index();
        assert!(!ix.frequencies.is_empty() && !ix.patterns.is_empty());
        let bytes = ix.to_bytes(HEADER);
        assert_eq!(&bytes[..4], b"OBAX");
        let (back, header) = Index::from_bytes(&bytes).unwrap();
        assert_eq!(back, ix);
        assert_eq!(header, HEADER);
        assert_eq!(read_header(&bytes[..]).unwrap(), HEADER);
    }

    #[test]
    fn rejects_every_truncation() {
        let bytes = index().to_bytes(HEADER);
        for n in 0..bytes.len() {
            assert!(
                Index::from_bytes(&bytes[..n]).is_err(),
                "accepted {n} bytes"
            );
        }
    }

    #[test]
    fn rejects_corruption() {
        let bytes = index().to_bytes(HEADER);
        for i in [0, 9, 30, HEADER_LEN, bytes.len() / 2, bytes.len() - 1] {
            let mut bad = bytes.clone();
            bad[i] ^= 0x55;
            assert!(
                Index::from_bytes(&bad).is_err(),
                "accepted a flipped byte {i}"
            );
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(Index::from_bytes(&longer).is_err());
    }

    #[test]
    fn rejects_other_format_versions() {
        let mut bytes = index().to_bytes(HEADER);
        bytes[4..6].copy_from_slice(&(FORMAT_VERSION + 1).to_le_bytes());
        assert_eq!(
            Index::from_bytes(&bytes).unwrap_err(),
            Error::IndexVersion(FORMAT_VERSION + 1)
        );
    }

    #[test]
    fn rejects_dangling_references_even_with_a_valid_checksum() {
        let mut ix = index();
        ix.stop_times[0].trip = ix.trips.len() as u32;
        assert_eq!(
            Index::from_bytes(&ix.to_bytes(HEADER)).unwrap_err(),
            Error::InvalidIndex("stop time reference")
        );
        let mut ix = index();
        ix.trip_schedules[0].pattern = 999;
        assert!(Index::from_bytes(&ix.to_bytes(HEADER)).is_err());
        // A window ending before it starts would panic the arrivals engine.
        let mut ix = index();
        ix.frequencies[0].end_secs = ix.frequencies[0].start_secs - 1;
        assert!(Index::from_bytes(&ix.to_bytes(HEADER)).is_err());
        // Out-of-order tables would make lookups panic or miss.
        let mut ix = index();
        ix.stop_times.reverse();
        assert_eq!(
            Index::from_bytes(&ix.to_bytes(HEADER)).unwrap_err(),
            Error::InvalidIndex("table order")
        );
    }

    /// Temp and live slots in memory; can be told to fail writes.
    #[derive(Default)]
    struct MemStore {
        temp: Option<Vec<u8>>,
        live: Option<Vec<u8>>,
        fail_writes: bool,
        fail_open: bool,
        /// Bytes read from the live copy so far.
        read: alloc::rc::Rc<core::cell::Cell<usize>>,
    }

    impl IndexStore for MemStore {
        fn write_temp(&mut self, bytes: &[u8]) -> Result<(), Error> {
            if self.fail_writes {
                return Err(Error::Source("disk full".into()));
            }
            self.temp = Some(bytes.to_vec());
            Ok(())
        }
        fn commit(&mut self) -> Result<(), Error> {
            self.live = Some(
                self.temp
                    .take()
                    .ok_or(Error::Source("nothing to commit".into()))?,
            );
            Ok(())
        }
        type Reader = Counted;
        fn open(&mut self) -> Result<Option<Counted>, Error> {
            if self.fail_open {
                return Err(Error::Source("can't open".into()));
            }
            Ok(self.live.clone().map(|bytes| Counted {
                bytes,
                pos: 0,
                read: self.read.clone(),
            }))
        }
    }

    /// Reads a copy of the live bytes and tallies how many were read.
    struct Counted {
        bytes: Vec<u8>,
        pos: usize,
        read: alloc::rc::Rc<core::cell::Cell<usize>>,
    }

    impl ByteSource for Counted {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
            let n = buf.len().min(self.bytes.len() - self.pos).min(7);
            buf[..n].copy_from_slice(&self.bytes[self.pos..self.pos + n]);
            self.pos += n;
            self.read.set(self.read.get() + n);
            Ok(n)
        }
    }

    #[test]
    fn saves_and_loads_through_a_store() {
        let mut store = MemStore::default();
        assert_eq!(load_index(&mut store).unwrap(), None);
        let ix = index();
        save_index(&mut store, &ix, HEADER).unwrap();
        assert_eq!(load_index(&mut store).unwrap(), Some((ix, HEADER)));
    }

    #[test]
    fn a_failed_save_leaves_the_live_index_alone() {
        let mut store = MemStore::default();
        let old = index();
        save_index(&mut store, &old, HEADER).unwrap();
        store.fail_writes = true;
        let newer = build_index(&mut feed(), &[stop("S2", &[])]).unwrap();
        assert!(save_index(&mut store, &newer, HEADER).is_err());
        assert_eq!(load_index(&mut store).unwrap().unwrap().0, old);
    }

    #[test]
    fn decodes_from_a_source_that_trickles() {
        let ix = index();
        let bytes = ix.to_bytes(HEADER);
        let (back, header) = Index::read_from(crate::testutil::Trickle(&bytes)).unwrap();
        assert_eq!((back, header), (ix, HEADER));
        for n in [0, HEADER_LEN - 1, HEADER_LEN, bytes.len() - 1] {
            assert!(Index::read_from(crate::testutil::Trickle(&bytes[..n])).is_err());
        }
    }

    #[test]
    fn a_stale_index_is_checked_but_not_decoded() {
        let mut store = MemStore::default();
        save_index(&mut store, &index(), HEADER).unwrap();
        assert_eq!(load_index_if(&mut store, |_| false).unwrap(), None);
        // One read for the checksum, none to decode.
        assert_eq!(store.read.get(), store.live.as_ref().unwrap().len());
    }

    #[test]
    fn a_damaged_feed_hash_is_corrupt_not_stale() {
        // Damage in the hash makes the header look out of date; the
        // checksum shows it's corrupt, so the platform can say so.
        let mut bytes = index().to_bytes(HEADER);
        bytes[8] ^= 0xff;
        let mut store = MemStore {
            live: Some(bytes),
            ..Default::default()
        };
        assert!(matches!(
            load_index_if(&mut store, |h| h.feed_hash == HEADER.feed_hash),
            Err(Error::InvalidIndex(_))
        ));
    }

    #[test]
    fn install_and_load_reads_a_current_copy_twice_not_three_times() {
        let bytes = index().to_bytes(HEADER);
        let mut store = MemStore {
            live: Some(bytes.clone()),
            // Already installed: nothing is written.
            fail_writes: true,
            ..Default::default()
        };
        let loaded = install_and_load(&mut store, &bytes).unwrap();
        assert_eq!(
            (loaded.index, loaded.header, loaded.installed),
            (index(), HEADER, false)
        );
        // Once to check it, once to decode it; installing and then loading
        // separately read it three times.
        assert_eq!(store.read.get(), 2 * bytes.len());
    }

    #[test]
    fn install_and_load_replaces_a_missing_corrupt_or_different_copy() {
        let bytes = index().to_bytes(HEADER);
        let newer = index().to_bytes(IndexHeader {
            built_at: HEADER.built_at + 1,
            ..HEADER
        });
        for live in [None, Some(b"OBAX torn write".to_vec()), Some(newer)] {
            let mut store = MemStore {
                live,
                ..Default::default()
            };
            let loaded = install_and_load(&mut store, &bytes).unwrap();
            assert_eq!(
                (loaded.index, loaded.header, loaded.installed),
                (index(), HEADER, true)
            );
            assert_eq!(store.live.as_deref(), Some(&bytes[..]));
        }

        // A copy with another header costs only that header before it's
        // replaced, then a check of what was written and the decode.
        let mut store = MemStore {
            live: Some(index().to_bytes(IndexHeader {
                built_at: HEADER.built_at + 1,
                ..HEADER
            })),
            ..Default::default()
        };
        assert!(install_and_load(&mut store, &bytes).unwrap().installed);
        assert_eq!(store.read.get(), HEADER_LEN + 2 * bytes.len());
    }

    #[test]
    fn install_and_load_never_writes_corrupt_bytes_and_reports_failures() {
        let bytes = index().to_bytes(HEADER);
        let mut bad = bytes.clone();
        *bad.last_mut().unwrap() ^= 1;
        let mut store = MemStore {
            live: Some(bytes.clone()),
            ..Default::default()
        };
        assert!(install_and_load(&mut store, &bad).is_err());
        assert_eq!(store.live.as_deref(), Some(&bytes[..]));

        let mut store = MemStore {
            fail_writes: true,
            ..Default::default()
        };
        assert!(install_and_load(&mut store, &bytes).is_err());

        // A live copy that can't be opened is replaced, though it then can't
        // be loaded either.
        let mut store = MemStore {
            fail_open: true,
            ..Default::default()
        };
        assert!(install_and_load(&mut store, &bytes).is_err());
        assert_eq!(store.live.as_deref(), Some(&bytes[..]));
    }

    #[test]
    fn rejects_out_of_order_or_duplicate_routes_even_with_a_valid_checksum() {
        let mut ix = index();
        assert!(ix.routes.len() >= 2);
        let n = ix.routes.len();
        ix.routes.reverse();
        for t in &mut ix.trips {
            t.route = (n - 1 - usize::from(t.route)) as u16;
        }
        assert_eq!(
            Index::from_bytes(&ix.to_bytes(HEADER)).unwrap_err(),
            Error::InvalidIndex("table order")
        );

        let mut ix = index();
        ix.routes[1].id = ix.routes[0].id.clone();
        assert_eq!(
            Index::from_bytes(&ix.to_bytes(HEADER)).unwrap_err(),
            Error::InvalidIndex("table order")
        );
    }
}
