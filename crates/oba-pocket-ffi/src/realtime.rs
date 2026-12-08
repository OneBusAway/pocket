//! Trip Updates, fetched at most every [`CACHE_FOR`] across calls, and
//! Service Alerts, at most every [`CACHE_ALERTS_FOR`].
//!
//! The raw feed is cached, not a decoded [`Realtime`]: decoding keeps only
//! the trips serving the stops asked about, so each call decodes the bytes
//! for its own stops (a few milliseconds even for a large agency).

use std::io::Read;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use oba_pocket_core::alerts::{Alert, Place, decode_alerts};
use oba_pocket_core::{Index, Realtime};

use crate::net::{self, Source, Timeout};
use crate::{Header, PocketError, RealtimeProblem, RealtimeStatus};

/// How long one Trip Updates fetch (or failure) serves later calls.
pub const CACHE_FOR: Duration = Duration::from_secs(30);

/// How long one Service Alerts fetch (or failure) serves later calls:
/// alerts change far less often than predictions.
pub const CACHE_ALERTS_FOR: Duration = Duration::from_secs(120);

/// The largest real-time feed accepted (King County Metro's is ~2 MB).
const MAX_FEED_BYTES: u64 = 64 * 1024 * 1024;

/// A fetched feed, or why there isn't one.
pub type Fetched = Result<Arc<[u8]>, RealtimeProblem>;

/// The last fetch, shared by every arrivals call, and the fetches under
/// way. A fetch runs outside the lock, so Start Over and setup, which put
/// or clear the cache, never wait for one.
///
/// Every put or clear starts a new generation. A caller reads the
/// generation before reading the agency's links, and passes it to
/// [`get`](Self::get): a fetch begun on links from an older generation
/// isn't kept, and a caller still holding one is told to read the links
/// again.
#[derive(Debug)]
pub struct Cache {
    state: Mutex<CacheState>,
    /// Signalled when a fetch lands, and on every put or clear.
    changed: Condvar,
    /// How long a fetch serves later calls.
    keep_for: Duration,
}

impl Default for Cache {
    fn default() -> Self {
        Cache::keeping_for(CACHE_FOR)
    }
}

#[derive(Debug, Default)]
struct CacheState {
    generation: u64,
    last: Option<(Instant, String, Fetched)>,
    /// The fetches under way: link and generation.
    flights: Vec<(String, u64)>,
}

impl CacheState {
    /// The cached feed at `link`, if under `keep_for` old at `now`.
    fn fresh(&self, link: &str, now: Instant, keep_for: Duration) -> Option<Fetched> {
        let (at, cached_link, fetched) = self.last.as_ref()?;
        (cached_link == link && now.saturating_duration_since(*at) < keep_for)
            .then(|| fetched.clone())
    }

    fn store(&mut self, link: &str, now: Instant, fetched: Fetched) {
        self.last = Some((now, link.to_owned(), fetched));
    }
}

impl Cache {
    /// A cache whose fetches each serve later calls for `keep_for`.
    pub fn keeping_for(keep_for: Duration) -> Cache {
        Cache {
            state: Mutex::default(),
            changed: Condvar::new(),
            keep_for,
        }
    }

    fn lock(&self) -> MutexGuard<'_, CacheState> {
        crate::pocket::lock(&self.state)
    }

    /// Read before the links whose feed is then asked for with
    /// [`get`](Self::get).
    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    /// Caches `fetched` for `link` as of `now`, e.g. setup's check, in
    /// place of any fetch still under way.
    pub fn put(&self, link: &str, now: Instant, fetched: Fetched) {
        let mut state = self.lock();
        state.generation += 1;
        state.store(link, now, fetched);
        self.changed.notify_all();
    }

    /// As if the cached feed had been kept its whole time: the next call
    /// fetches.
    #[cfg(test)]
    pub fn expire(&self) {
        self.lock().last = None;
    }

    /// Forgets the cached feed, e.g. after the agency changes; a fetch
    /// still under way then isn't kept when it lands.
    pub fn clear(&self) {
        let mut state = self.lock();
        state.generation += 1;
        state.last = None;
        self.changed.notify_all();
    }

    /// The feed at `link`, read from the links of `generation` (read first,
    /// with [`generation`](Self::generation)): the cached copy if it's
    /// been kept less than this cache keeps its fetches at `now`, else
    /// fetched with `fetch`, outside the lock. One fetch per link and
    /// generation at a time: another call for it waits for that fetch, but
    /// not for another link's (or one begun before a put or clear). The
    /// bool says whether this call fetched (and so should record the
    /// outcome).
    ///
    /// `None` if the cache was put or cleared since `generation`: the
    /// links may have changed, so read them (and the generation) again.
    pub fn get(
        &self,
        generation: u64,
        link: &str,
        now: Instant,
        fetch: impl FnOnce() -> Fetched,
    ) -> Option<(Fetched, bool)> {
        let mut state = self.lock();
        loop {
            if state.generation != generation {
                return None;
            }
            if let Some(fetched) = state.fresh(link, now, self.keep_for) {
                return Some((fetched, false));
            }
            let flight = (link.to_owned(), generation);
            if !state.flights.contains(&flight) {
                state.flights.push(flight);
                drop(state);
                let _landing = Landing {
                    cache: self,
                    link,
                    generation,
                };
                let fetched = fetch();
                let mut state = self.lock();
                if state.generation == generation {
                    state.store(link, now, fetched.clone());
                }
                return Some((fetched, true));
            }
            // Then look again: cached, or the links changed meanwhile.
            state = self.changed.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// Takes a fetch off the list when it ends, even by panicking (so calls
/// waiting on it don't wait forever), and wakes them.
struct Landing<'a> {
    cache: &'a Cache,
    link: &'a str,
    generation: u64,
}

impl Drop for Landing<'_> {
    fn drop(&mut self) {
        let mut state = self.cache.lock();
        if let Some(i) = state
            .flights
            .iter()
            .position(|(l, g)| l == self.link && *g == self.generation)
        {
            state.flights.remove(i);
        }
        self.cache.changed.notify_all();
    }
}

/// What a request for a real-time feed carries besides its link: see
/// [`FeedConfig::realtime_access`](crate::FeedConfig::realtime_access).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Access {
    pub headers: Vec<Header>,
    /// A key that goes in the link, as the parameter named.
    pub query: Option<(String, String)>,
}

/// Downloads the feed at `link` whole, or says why not (for riders).
pub fn fetch(link: &str, access: &Access) -> Fetched {
    fetch_capped(link, access, MAX_FEED_BYTES)
}

/// [`fetch`], refusing a feed over `max` bytes.
fn fetch_capped(link: &str, access: &Access, max: u64) -> Fetched {
    let source = match (Source::parse(link)?, &access.query) {
        (Source::Http(url), Some((name, value))) => Source::Http(with_query(&url, name, value)),
        (source, _) => source,
    };
    let mut body = net::open(&source, &access.headers, &[], Timeout::Realtime).map_err(|e| {
        match e {
            // The link as the rider gave it: what's said about it is saved
            // and shown, and mustn't have the key in it.
            PocketError::InvalidUrl { .. } => PocketError::InvalidUrl {
                url: link.trim().to_owned(),
            },
            e => e,
        }
    })?;
    read_capped(&mut body.reader, max).map(Arc::from)
}

/// `url` with the parameter `name` set to `value`, in place of any it
/// already has (a link pasted with a sample key in it).
fn with_query(url: &str, name: &str, value: &str) -> String {
    let (url, fragment) = match url.split_once('#') {
        Some((url, fragment)) => (url, Some(fragment)),
        None => (url, None),
    };
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let name = percent_encode(name);
    let mut pairs: Vec<&str> = query
        .split('&')
        .filter(|pair| !pair.is_empty() && pair.split('=').next() != Some(name.as_str()))
        .collect();
    let key = format!("{name}={}", percent_encode(value));
    pairs.push(&key);
    let mut keyed = format!("{path}?{}", pairs.join("&"));
    if let Some(fragment) = fragment {
        keyed.push('#');
        keyed.push_str(fragment);
    }
    keyed
}

/// `text` as it goes in a link's query: everything but letters, digits and
/// `-._~` as `%XX`.
fn percent_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// All of `reader`, unless it has more than `max` bytes: then the feed
/// downloaded (the rider is online) but is no feed this app can use.
fn read_capped(reader: &mut dyn Read, max: u64) -> Result<Vec<u8>, RealtimeProblem> {
    let mut bytes = Vec::new();
    // One byte over the limit, to tell a feed that's too big from one that
    // just fits: a truncated feed must not pass as a whole one.
    reader
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| RealtimeProblem::Offline)?;
    if bytes.len() as u64 > max {
        return Err(RealtimeProblem::Unreadable);
    }
    Ok(bytes)
}

/// Checks that `bytes` is a GTFS-RT feed, keeping none of it.
pub fn validate(bytes: &[u8]) -> Result<(), RealtimeProblem> {
    // A feed always has a header, so an empty body (an empty file on the
    // server, say) isn't one, though it decodes as an empty message.
    if bytes.is_empty() {
        return Err(RealtimeProblem::Unreadable);
    }
    Realtime::default()
        .decode_feed(bytes, |_| false)
        .map_err(|_| RealtimeProblem::Unreadable)
}

/// The trip updates in `bytes` for the stops in `index`.
pub fn decode_for(bytes: &[u8], index: &Index) -> Result<Realtime, RealtimeProblem> {
    if bytes.is_empty() {
        return Err(RealtimeProblem::Unreadable);
    }
    let mut rt = Realtime::default();
    rt.decode_feed_for(bytes, index)
        .map_err(|_| RealtimeProblem::Unreadable)?;
    Ok(rt)
}

/// The alerts in `bytes` that riders at any of `places`, stops of `index`,
/// should see at `now`, or `None` for a feed that can't be read.
pub fn alerts_for<'a>(
    bytes: &[u8],
    index: &Index,
    places: impl Iterator<Item = &'a Place> + Clone,
    now: i64,
) -> Option<Vec<Alert>> {
    decode_alerts(bytes, |alert| {
        alert.active_at(now) && places.clone().any(|place| alert.affects(index, place))
    })
    .ok()
}

/// Whether a fetch (or decode) gave real-time data, and if not, why.
pub fn status<T>(result: &Result<T, RealtimeProblem>) -> RealtimeStatus {
    match result {
        Ok(_) => RealtimeStatus::Available,
        Err(reason) => RealtimeStatus::Unavailable {
            reason: reason.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Reply, Server, trip_updates};

    #[test]
    fn a_feed_over_the_limit_is_unreadable_not_offline() {
        let read = |n: usize| read_capped(&mut std::io::Cursor::new(vec![0u8; n]), 4);
        assert_eq!(read(4).unwrap().len(), 4);
        assert_eq!(read(5).unwrap_err(), RealtimeProblem::Unreadable);
        // A download over the limit tells riders the same, not Offline.
        let server = Server::start();
        server.reply("/big", Reply::ok(vec![0u8; 5]));
        let fetched = fetch_capped(&server.url("/big"), &Access::default(), 4);
        assert_eq!(
            status(&fetched),
            RealtimeStatus::Unavailable {
                reason: RealtimeProblem::Unreadable
            }
        );
    }

    /// `get` as a caller does it: the generation, then the feed.
    fn get_now(
        cache: &Cache,
        link: &str,
        now: Instant,
        fetch: impl FnOnce() -> Fetched,
    ) -> (Fetched, bool) {
        cache.get(cache.generation(), link, now, fetch).unwrap()
    }

    #[test]
    fn reuses_a_fetch_for_thirty_seconds() {
        let cache = Cache::default();
        let start = Instant::now();
        let mut fetches = 0;
        let mut fetch_at = |link: &str, at: Duration| {
            get_now(&cache, link, start + at, || {
                fetches += 1;
                Ok(Arc::from(vec![fetches]))
            })
            .0
            .unwrap()[0]
        };
        assert_eq!(fetch_at("a", Duration::ZERO), 1);
        assert_eq!(fetch_at("a", Duration::from_secs(29)), 1);
        assert_eq!(fetch_at("a", Duration::from_secs(30)), 2);
        // Another link (the agency changed) fetches again.
        assert_eq!(fetch_at("b", Duration::from_secs(31)), 3);
        cache.clear();
        assert_eq!(fetch_at("b", Duration::from_secs(32)), 4);
    }

    #[test]
    fn a_cache_keeps_its_fetches_as_long_as_its_told() {
        let cache = Cache::keeping_for(CACHE_ALERTS_FOR);
        let start = Instant::now();
        let fetch_at = |at: Duration, n: u8| {
            get_now(&cache, "a", start + at, || Ok(Arc::from(vec![n])))
                .0
                .unwrap()[0]
        };
        assert_eq!(fetch_at(Duration::ZERO, 1), 1);
        assert_eq!(fetch_at(Duration::from_secs(119), 2), 1);
        assert_eq!(fetch_at(Duration::from_secs(120), 3), 3);
    }

    #[test]
    fn caches_failures_too_so_a_dead_feed_is_not_hammered() {
        let cache = Cache::default();
        let now = Instant::now();
        let (err, fetched) = get_now(&cache, "a", now, || {
            Err(RealtimeProblem::ServerError { status: 503 })
        });
        assert_eq!(
            err.unwrap_err(),
            RealtimeProblem::ServerError { status: 503 }
        );
        assert!(fetched);
        let (again, fetched) = get_now(&cache, "a", now + Duration::from_secs(5), || {
            Ok(Arc::from(vec![1u8]))
        });
        assert!(again.is_err());
        assert!(!fetched, "only the call that fetched records it");
    }

    #[test]
    fn a_fetch_from_before_a_clear_or_put_isnt_kept() {
        let cache = Cache::default();
        let now = Instant::now();
        let old = cache.generation();
        // Start Over while the old agency's feed is arriving.
        let (fetched, _) = cache
            .get(old, "a", now, || {
                cache.clear();
                Ok(Arc::from(vec![1u8]))
            })
            .unwrap();
        assert_eq!(fetched.unwrap()[..], [1], "its caller still gets it");
        // Not kept, and a caller with the old generation reads the links
        // again rather than fetch with keys the app just forgot.
        assert!(cache.get(old, "a", now, || panic!("fetched")).is_none());
        // Setup's check, put while an older fetch arrives, stays.
        let before = cache.generation();
        cache.get(before, "a", now, || {
            cache.put("a", now, Ok(Arc::from(vec![2u8])));
            Ok(Arc::from(vec![3u8]))
        });
        assert_eq!(
            get_now(&cache, "a", now, || panic!("fetched")).0.unwrap()[..],
            [2]
        );
    }

    #[test]
    fn one_fetch_per_link_at_a_time_and_none_waits_for_another_links() {
        let cache = Arc::new(Cache::default());
        let now = Instant::now();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (started, has_started) = std::sync::mpsc::channel::<()>();
        let first = {
            let cache = cache.clone();
            std::thread::spawn(move || {
                get_now(&cache, "a", now, || {
                    started.send(()).unwrap();
                    held.recv().unwrap();
                    Ok(Arc::from(vec![1u8]))
                })
            })
        };
        has_started.recv().unwrap();
        // Another link doesn't wait for the stalled fetch.
        let (other, _) = get_now(&cache, "b", now, || Ok(Arc::from(vec![9u8])));
        assert_eq!(other.unwrap()[..], [9]);
        // A second call for the same link waits for it rather than fetch.
        let second = {
            let cache = cache.clone();
            std::thread::spawn(move || get_now(&cache, "a", now, || panic!("fetched twice")))
        };
        std::thread::sleep(Duration::from_millis(50));
        release.send(()).unwrap();
        assert_eq!(first.join().unwrap(), (Ok(Arc::from(vec![1u8])), true));
        let (got, fetched) = second.join().unwrap();
        assert_eq!(got.unwrap()[..], [1]);
        assert!(!fetched);
    }

    #[test]
    fn fetches_and_validates_a_feed() {
        let server = Server::start();
        server.reply("/tu.pb", Reply::ok(trip_updates()));
        server.reply("/junk", Reply::ok(b"<html>".to_vec()));
        let bytes = fetch(&server.url("/tu.pb"), &Access::default()).unwrap();
        assert_eq!(bytes[..], trip_updates()[..]);
        assert_eq!(validate(&bytes), Ok(()));
        let junk = fetch(&server.url("/junk"), &Access::default()).unwrap();
        assert!(validate(&junk).is_err());
        assert!(validate(&[]).is_err());
    }
}
