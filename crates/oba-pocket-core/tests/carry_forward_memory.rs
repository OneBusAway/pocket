//! Memory budget for carry-forward: decoding a poll while the last one is
//! kept for carry-forward mustn't hold both in full. On a classic ESP32
//! without PSRAM, that doubling ran out of memory (#21). Its own test binary
//! with a single test, so nothing else allocates concurrently.

use oba_pocket_core::Realtime;

mod common;
use common::{Counting, len_field, measure, varint_field};

#[global_allocator]
static ALLOC: Counting = Counting;

/// A TripUpdates feed for trips `0..trips`, each with `stops` stop time
/// updates, timestamped `ts`.
fn feed(trips: usize, stops: u32, ts: u64) -> Vec<u8> {
    let mut msg = Vec::new();
    let mut header = Vec::new();
    len_field(&mut header, 1, b"2.0");
    varint_field(&mut header, 3, ts);
    len_field(&mut msg, 1, &header);
    for t in 0..trips {
        let mut trip = Vec::new();
        len_field(&mut trip, 1, format!("{}", 600_000_000 + t).as_bytes());
        len_field(&mut trip, 3, b"20261130");
        let mut tu = Vec::new();
        len_field(&mut tu, 1, &trip);
        for s in 1..=stops {
            let mut ev = Vec::new();
            varint_field(&mut ev, 1, 120);
            let mut stu = Vec::new();
            varint_field(&mut stu, 1, u64::from(s));
            len_field(&mut stu, 2, &ev);
            len_field(&mut stu, 4, format!("{}", 10_000 + s).as_bytes());
            len_field(&mut tu, 2, &stu);
        }
        let mut entity = Vec::new();
        len_field(&mut entity, 1, format!("e{t}").as_bytes());
        len_field(&mut entity, 3, &tu);
        len_field(&mut msg, 2, &entity);
    }
    msg
}

#[test]
fn a_poll_drops_the_last_polls_records_as_it_replaces_them() {
    let now = 1_796_100_000;
    let wanted = |_: &str| true;
    let decode = |buf: &[u8]| {
        let mut rt = Realtime::default();
        rt.decode_feed(buf, wanted).unwrap();
        rt
    };
    let then = feed(200, 20, now as u64 - 30);
    let fresh = feed(200, 20, now as u64);
    let (_, _, one_poll) = measure(|| decode(&fresh));

    // Decoding the new poll beside the last one, then merging: both held.
    let prev = decode(&then);
    let (_, held_both, _) = measure(|| {
        let mut rt = decode(&fresh);
        rt.merge_previous(prev, now);
        rt
    });

    // Handing the last poll to the decode: each trip's old record goes as
    // its new one arrives.
    let mut prev = decode(&then);
    let (rt, peak, _) = measure(|| {
        let mut rt = Realtime::default();
        rt.decode_feed_superseding(
            &fresh[..],
            |t| t.trip_id.is_some_and(wanted),
            |_| true,
            &mut prev,
        )
        .unwrap();
        rt.merge_previous(core::mem::take(&mut prev), now);
        rt
    });
    println!(
        "a poll is {one_poll} B: holding both peaked at {held_both} B, superseding at {peak} B"
    );
    assert_eq!(rt.trip_updates.len(), 200);
    assert!(held_both >= one_poll, "{held_both} B < {one_poll} B");
    // Less than half a poll above the last one: the old records are freed
    // as the new arrive.
    assert!(
        peak <= one_poll / 2,
        "superseding peaked at {peak} B, holding both at {held_both} B"
    );
}
