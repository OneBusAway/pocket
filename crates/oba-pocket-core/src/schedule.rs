//! Whole-trip schedules, compressed.
//!
//! The arrivals engine needs every stop of a kept trip, not just ours: a
//! real-time update elsewhere on the trip that gives only an absolute time
//! becomes a delay by subtracting that stop's scheduled time.
//!
//! A trip's stops are stored as a *pattern*: the stop sequences and running
//! times relative to the trip's first arrival, delta-encoded as varints
//! (about 3 bytes per stop). Trips of a route with the same running times
//! share one pattern, so a trip usually costs only its [`TripSchedule`].

use alloc::vec::Vec;

use crate::table::Table;

/// Where a trip's schedule lives. 8 bytes, parallel to [`Index::trips`].
///
/// [`Index::trips`]: crate::Index::trips
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TripSchedule {
    /// Seconds since the start of the service day of the first stop's arrival.
    pub start_secs: u32,
    /// Index into [`Index::patterns`](crate::Index::patterns).
    pub pattern: u32,
}

/// One scheduled stop of a trip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledStop {
    pub stop_sequence: u32,
    /// Seconds since the start of the service day.
    pub arrival_secs: u32,
    pub departure_secs: u32,
}

/// Append-only table of encoded patterns, stored back to back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Patterns(Table<Vec<u8>>);

impl Patterns {
    /// The encoded bytes of pattern `i`.
    pub fn get(&self, i: u32) -> &[u8] {
        self.0.get(i as usize)
    }

    /// Number of patterns.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// True when the table holds no patterns.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Heap bytes held, for memory accounting.
    pub fn heap_bytes(&self) -> usize {
        self.0.heap_bytes()
    }

    /// The raw table: all patterns back to back, and each one's end offset.
    pub fn raw_parts(&self) -> (&[u8], &[u32]) {
        self.0.raw_parts()
    }

    /// Rebuilds a table from [`raw_parts`](Self::raw_parts), or `None` if the
    /// offsets don't describe `bytes`.
    pub fn from_raw_parts(bytes: Vec<u8>, ends: Vec<u32>) -> Option<Self> {
        Table::from_raw_parts(bytes, ends).map(Patterns)
    }

    fn push(&mut self, pattern: &[u8]) -> u32 {
        // Grow by 25% rather than doubling, like the index's other tables.
        if self.0.bytes.capacity() - self.0.bytes.len() < pattern.len() {
            self.0
                .bytes
                .reserve_exact((self.0.bytes.capacity() / 4).max(pattern.len()).max(256));
        }
        if self.0.ends.len() == self.0.ends.capacity() {
            self.0
                .ends
                .reserve_exact((self.0.ends.capacity() / 4).max(16));
        }
        self.0.bytes.extend_from_slice(pattern);
        self.0.ends.push(self.0.bytes.len() as u32);
        self.0.ends.len() as u32 - 1
    }

    pub(crate) fn shrink_to_fit(&mut self) {
        self.0.bytes.shrink_to_fit();
        self.0.ends.shrink_to_fit();
    }

    /// Removes patterns whose `keep` entry is false and returns, for each old
    /// index, its new one (`u32::MAX` for removed patterns).
    pub(crate) fn retain(&mut self, keep: &[bool]) -> Vec<u32> {
        let mut new_ids = alloc::vec![u32::MAX; self.0.ends.len()];
        let (mut write, mut start, mut kept) = (0usize, 0usize, 0usize);
        for i in 0..self.0.ends.len() {
            let end = self.0.ends[i] as usize;
            if keep[i] {
                self.0.bytes.copy_within(start..end, write);
                write += end - start;
                self.0.ends[kept] = write as u32;
                new_ids[i] = kept as u32;
                kept += 1;
            }
            start = end;
        }
        self.0.bytes.truncate(write);
        self.0.ends.truncate(kept);
        new_ids
    }
}

/// Deduplicating builder for [`Patterns`].
#[derive(Debug, Default)]
pub(crate) struct PatternInterner {
    pub(crate) patterns: Patterns,
    /// Pattern ids sorted by content, for binary search.
    sorted: Vec<u32>,
    scratch: Vec<u8>,
}

impl PatternInterner {
    /// Encodes `stops` (sorted by stop_sequence) and returns its schedule.
    pub(crate) fn intern(&mut self, stops: &[ScheduledStop]) -> TripSchedule {
        let start_secs = stops.first().map_or(0, |s| s.arrival_secs);
        let mut buf = core::mem::take(&mut self.scratch);
        encode(stops, start_secs, &mut buf);
        let pattern = match self
            .sorted
            .binary_search_by(|&id| self.patterns.get(id).cmp(&buf))
        {
            Ok(i) => self.sorted[i],
            Err(i) => {
                let id = self.patterns.push(&buf);
                self.sorted.insert(i, id);
                id
            }
        };
        self.scratch = buf;
        TripSchedule {
            start_secs,
            pattern,
        }
    }
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn get_varint(buf: &mut &[u8]) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let (&b, rest) = buf.split_first()?;
        *buf = rest;
        v |= u64::from(b & 0x7F) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// Signed values as varints: 0, -1, 1, -2, … become 0, 1, 2, 3, …. Running
/// times are almost always positive, but bad feeds go backwards.
fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

fn unzigzag(v: u64) -> i64 {
    (v >> 1) as i64 ^ -((v & 1) as i64)
}

/// Each stop as (sequence delta, arrival − previous departure, dwell).
fn encode(stops: &[ScheduledStop], start_secs: u32, out: &mut Vec<u8>) {
    out.clear();
    let (mut prev_seq, mut prev_dep) = (0u32, i64::from(start_secs));
    for s in stops {
        put_varint(out, u64::from(s.stop_sequence.wrapping_sub(prev_seq)));
        put_varint(out, zigzag(i64::from(s.arrival_secs) - prev_dep));
        put_varint(
            out,
            zigzag(i64::from(s.departure_secs) - i64::from(s.arrival_secs)),
        );
        prev_seq = s.stop_sequence;
        prev_dep = i64::from(s.departure_secs);
    }
}

/// The stops of an encoded pattern starting at `start_secs`. Stops early if
/// the bytes are malformed.
pub fn decode(pattern: &[u8], start_secs: u32) -> impl Iterator<Item = ScheduledStop> + '_ {
    let mut buf = pattern;
    let (mut seq, mut dep) = (0u32, i64::from(start_secs));
    core::iter::from_fn(move || {
        if buf.is_empty() {
            return None;
        }
        seq = seq.wrapping_add(u32::try_from(get_varint(&mut buf)?).ok()?);
        let arr = dep.checked_add(unzigzag(get_varint(&mut buf)?))?;
        dep = arr.checked_add(unzigzag(get_varint(&mut buf)?))?;
        Some(ScheduledStop {
            stop_sequence: seq,
            arrival_secs: u32::try_from(arr).ok()?,
            departure_secs: u32::try_from(dep).ok()?,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn s(seq: u32, arr: u32, dep: u32) -> ScheduledStop {
        ScheduledStop {
            stop_sequence: seq,
            arrival_secs: arr,
            departure_secs: dep,
        }
    }

    #[test]
    fn round_trips_and_stays_small() {
        let stops = vec![
            s(1, 28_800, 28_800),
            s(2, 28_890, 28_920),
            s(5, 29_010, 29_010),
        ];
        let mut buf = Vec::new();
        encode(&stops, 28_800, &mut buf);
        assert!(buf.len() <= 3 * 4, "{} bytes", buf.len());
        assert_eq!(decode(&buf, 28_800).collect::<Vec<_>>(), stops);
        // The same running times at another hour decode from the same bytes.
        let later: Vec<_> = decode(&buf, 32_400).map(|x| x.arrival_secs).collect();
        assert_eq!(later, vec![32_400, 32_490, 32_610]);
    }

    #[test]
    fn tolerates_times_that_go_backwards() {
        let stops = vec![s(1, 1000, 1000), s(2, 990, 980)];
        let mut buf = Vec::new();
        encode(&stops, 1000, &mut buf);
        assert_eq!(decode(&buf, 1000).collect::<Vec<_>>(), stops);
    }

    #[test]
    fn interner_shares_identical_running_times() {
        let mut i = PatternInterner::default();
        let a = i.intern(&[s(1, 100, 100), s(2, 190, 190)]);
        let b = i.intern(&[s(1, 500, 500), s(2, 590, 590)]);
        let c = i.intern(&[s(1, 500, 500), s(2, 600, 600)]);
        assert_eq!(a.pattern, b.pattern);
        assert_ne!(a.pattern, c.pattern);
        assert_eq!((a.start_secs, b.start_secs), (100, 500));
        assert_eq!(i.patterns.len(), 2);
    }

    #[test]
    fn malformed_bytes_end_the_iterator() {
        assert_eq!(decode(&[0x80], 0).count(), 0);
        assert_eq!(decode(&[1, 0], 0).count(), 0);
    }
}
