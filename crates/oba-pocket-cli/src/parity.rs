//! `oba-pocket parity`: compare our arrivals with a OneBusAway server's.
//!
//! The core principle is that if OBA Pocket and OneBusAway disagree about a
//! bus, that's a bug. This fetches the same real-time feeds the server uses,
//! asks the server's `arrivals-and-departures-for-stop` for the same time and
//! window, and diffs the two lists by (trip, service date).
//!
//! Both sides change by the minute, and neither is ours: the agency
//! publishes a new schedule before the server loads it, the server is busy,
//! a download times out. So a check that gates a change compares a frozen
//! one instead: `--record DIR` saves everything a live check compared (the
//! schedule's index for the configured stops, the real-time feeds, the
//! server's answers and the time), and `--frozen DIR` compares that again,
//! asking no one. A live check still finds new disagreements; a frozen one
//! finds the ones a change to our code makes.
//!
//! Expected differences to keep in mind when reading a report:
//! - OneBusAway keeps a vehicle's last prediction for a few minutes after the
//!   trip leaves the feed; a single run of ours only sees the current feed.
//! - OneBusAway sometimes lists one trip twice under two vehicles; those
//!   duplicates are counted and reported, not treated as mismatches.
//! - OneBusAway lists an `exact_times = 1` frequency window once; we list
//!   each instance.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use chrono_tz::Tz;
use clap::Args;
use oba_pocket_core::time::local_date;
use oba_pocket_core::{Arrival, Index, StopFilter, TimeKind};
use serde::{Deserialize, Serialize};

use oba_pocket_core::render::clock;

#[derive(Debug, Clone, Args)]
pub struct ParityArgs {
    /// OneBusAway server to compare with. Defaults to the config file's
    /// `[parity]` server, then Puget Sound's.
    #[arg(long)]
    pub server: Option<String>,
    /// The server's agency ID, which prefixes its stop and trip IDs (`1` for
    /// King County Metro on Puget Sound's server). Defaults to the config
    /// file's `[parity]` agency ID.
    #[arg(long)]
    pub agency_id: Option<String>,
    /// API key. Defaults to $OBA_API_KEY, then `TEST`.
    #[arg(long)]
    pub key: Option<String>,
    /// Predicted times further apart than this count as a mismatch.
    #[arg(long, default_value_t = 60, value_name = "SECONDS")]
    pub threshold_secs: i64,
    /// Exit non-zero when more than this share of arrivals mismatch.
    #[arg(long, default_value_t = 10.0, value_name = "PERCENT")]
    pub max_mismatch_percent: f64,
    /// Exit non-zero when fewer arrivals than this were compared: a check
    /// that compared nothing (a feed that moved, stops that were renumbered)
    /// hasn't passed.
    #[arg(long, default_value_t = 0, value_name = "ARRIVALS")]
    pub min_compared: usize,
    /// Also save everything this check compares in DIR (the schedule's
    /// index for the configured stops, the real-time feeds, the server's
    /// answers and the time), for `--frozen`.
    #[arg(long, value_name = "DIR", conflicts_with = "frozen")]
    pub record: Option<PathBuf>,
    /// Compare what `--record` saved in DIR, asking no server: the same
    /// answer every time, until our own code changes it.
    #[arg(long, value_name = "DIR")]
    pub frozen: Option<PathBuf>,
}

/// A check's two sides as `--record` saved them, in a directory.
#[derive(Debug, Clone)]
pub struct Frozen {
    dir: PathBuf,
}

/// `when.toml`: the moment a frozen check was recorded.
#[derive(Debug, Serialize, Deserialize)]
struct When {
    /// Unix seconds: the "now" both sides were asked about.
    now: i64,
}

impl Frozen {
    /// The directory to record into, made if it isn't there, without what
    /// an earlier recording left (a stop since dropped from the config).
    pub fn create(dir: &Path) -> Result<Frozen> {
        let frozen = Frozen { dir: dir.into() };
        std::fs::create_dir_all(dir).with_context(|| format!("couldn't make {}", dir.display()))?;
        for entry in std::fs::read_dir(dir)?.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".json") || name.ends_with(".pb") {
                std::fs::remove_file(entry.path())?;
            }
        }
        Ok(frozen)
    }

    /// A directory `--record` filled.
    pub fn open(dir: &Path) -> Frozen {
        Frozen { dir: dir.into() }
    }

    /// The schedule's index for the configured stops (`export-index`'s format).
    pub fn index_path(&self) -> PathBuf {
        self.dir.join("schedule.obax")
    }

    /// The `n`th configured real-time feed, as downloaded.
    pub fn feed_path(&self, n: usize) -> PathBuf {
        self.dir.join(format!("realtime-{n}.pb"))
    }

    /// The server's answer for a stop. Stop IDs are the agency's to choose:
    /// anything but letters, digits, `-` and `_` is written as `%XX`.
    fn stop_path(&self, stop_id: &str) -> PathBuf {
        self.dir.join(format!(
            "stop-{}.json",
            encode(stop_id).replace('.', "%2E").replace('~', "%7E")
        ))
    }

    fn when_path(&self) -> PathBuf {
        self.dir.join("when.toml")
    }

    /// Saves `body` as the `n`th real-time feed, and returns it to read
    /// from there: what's compared is what's kept.
    pub fn keep_feed(&self, n: usize, mut body: impl Read) -> Result<Box<dyn Read>> {
        let path = self.feed_path(n);
        let mut file = std::fs::File::create(&path)
            .with_context(|| format!("couldn't write {}", path.display()))?;
        std::io::copy(&mut body, &mut file)
            .with_context(|| format!("saving {}", path.display()))?;
        drop(file);
        crate::fetch::open(&path.display().to_string(), &BTreeMap::new())
    }

    pub fn keep_now(&self, now: i64) -> Result<()> {
        let text = toml::to_string(&When { now }).context("writing the time")?;
        std::fs::write(self.when_path(), text)
            .with_context(|| format!("couldn't write {}", self.when_path().display()))
    }

    /// The time the check was recorded at.
    pub fn now(&self) -> Result<i64> {
        let path = self.when_path();
        let text = std::fs::read_to_string(&path).with_context(|| {
            format!(
                "couldn't read {}: record the check first, with --record",
                path.display()
            )
        })?;
        let when: When =
            toml::from_str(&text).with_context(|| format!("reading {}", path.display()))?;
        Ok(when.now)
    }

    fn keep_answer(&self, stop_id: &str, body: &[u8]) -> Result<()> {
        let path = self.stop_path(stop_id);
        std::fs::write(&path, body).with_context(|| format!("couldn't write {}", path.display()))
    }

    fn answer(&self, stop_id: &str) -> Result<Vec<ObaArrival>> {
        let path = self.stop_path(stop_id);
        let body = std::fs::read(&path).with_context(|| {
            format!(
                "couldn't read {}: the stops have changed since the check was recorded",
                path.display()
            )
        })?;
        let res: Response =
            serde_json::from_slice(&body).with_context(|| format!("reading {}", path.display()))?;
        Ok(res.arrivals())
    }
}

/// Where the server's side of a check comes from.
#[derive(Debug)]
pub enum Answers<'a> {
    /// The server, now; saved too, with `record`.
    Live {
        target: &'a Target,
        record: Option<&'a Frozen>,
    },
    /// What the server said when the check was recorded.
    Frozen(&'a Frozen),
}

const PUGET_SOUND: &str = "https://api.pugetsound.onebusaway.org";

/// The server and agency to compare with (the command line's, else the
/// config file's), and the server's API key.
#[derive(Debug)]
pub struct Target {
    server: String,
    agency_id: String,
    key: String,
}

impl Target {
    pub fn new(args: &ParityArgs, config: Option<&crate::config::Parity>) -> Result<Target> {
        let agency_id = args
            .agency_id
            .clone()
            .or_else(|| config.map(|c| c.agency_id.clone()))
            .context("which agency? Pass --agency-id, or add [parity] agency_id to the config")?;
        let server = args
            .server
            .clone()
            .or_else(|| config.and_then(|c| c.server.clone()))
            .unwrap_or_else(|| PUGET_SOUND.into());
        let key = args
            .key
            .clone()
            .filter(|k| !k.is_empty())
            .or_else(|| std::env::var("OBA_API_KEY").ok().filter(|k| !k.is_empty()))
            .unwrap_or_else(|| "TEST".into());
        Ok(Target {
            server,
            agency_id,
            key,
        })
    }
}

/// What we need from OneBusAway's response.
#[derive(Debug, Deserialize)]
struct Response {
    code: i32,
    #[serde(default)]
    text: String,
    data: Option<Data>,
}

impl Response {
    fn arrivals(self) -> Vec<ObaArrival> {
        self.data
            .map(|d| d.entry.arrivals_and_departures)
            .unwrap_or_default()
    }
}

#[derive(Debug, Deserialize)]
struct Data {
    entry: Entry,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(default)]
    arrivals_and_departures: Vec<ObaArrival>,
}

/// One `ArrivalAndDepartureV2Bean`. Times are unix milliseconds; a missing
/// prediction is 0.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObaArrival {
    pub trip_id: String,
    #[serde(default)]
    pub route_id: String,
    pub service_date: i64,
    pub scheduled_arrival_time: i64,
    pub scheduled_departure_time: i64,
    #[serde(default)]
    pub predicted_arrival_time: i64,
    #[serde(default)]
    pub predicted_departure_time: i64,
    #[serde(default)]
    pub predicted: bool,
}

impl ObaArrival {
    /// The rider-facing time in unix seconds: predicted if known, else
    /// scheduled, of the arrival or departure.
    fn time(&self, kind: TimeKind) -> i64 {
        let (predicted, scheduled) = match kind {
            TimeKind::Arrival => (self.predicted_arrival_time, self.scheduled_arrival_time),
            TimeKind::Departure => (self.predicted_departure_time, self.scheduled_departure_time),
        };
        if self.predicted && predicted > 0 {
            predicted / 1000
        } else {
            scheduled / 1000
        }
    }
}

/// A trip instance: GTFS trip ID (without the server's agency prefix) and
/// service date.
type Key = (String, NaiveDate);

/// How one stop compares.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StopReport {
    /// Trips both list.
    pub matched: usize,
    /// (trip, time) only OneBusAway lists.
    pub only_oba: Vec<(Key, i64)>,
    /// (trip, time) only we list.
    pub only_ours: Vec<(Key, i64)>,
    /// (trip, our time, OneBusAway's time) more than the threshold apart.
    pub time_diffs: Vec<(Key, i64, i64)>,
    /// Extra copies of a trip in OneBusAway's list.
    pub duplicates: usize,
}

impl StopReport {
    fn mismatches(&self) -> usize {
        self.only_oba.len() + self.only_ours.len() + self.time_diffs.len()
    }

    fn total(&self) -> usize {
        self.matched + self.only_oba.len() + self.only_ours.len()
    }
}

/// Diffs our arrivals for a stop with OneBusAway's. OneBusAway's list gets
/// the same route filter as ours. A trip only one
/// side lists is ignored if its time is within `threshold` of the window's
/// edges (`show`), where the two can legitimately disagree by a few seconds.
pub fn compare(
    ours: &[Arrival<'_>],
    oba: &[ObaArrival],
    filter: &StopFilter,
    tz: Tz,
    show: (i64, i64),
    threshold: i64,
) -> StopReport {
    // The server's IDs are "agency_id": not always the agency asked about.
    // It files a route one agency runs for another (Sound Transit's, in
    // King County Metro's feed) under the other.
    let bare = |id: &'_ str| -> String { id.split_once('_').map_or(id, |(_, id)| id).to_string() };
    let mut report = StopReport::default();
    let mut theirs: BTreeMap<Key, &ObaArrival> = BTreeMap::new();
    for a in oba {
        if !filter.allows(&bare(&a.route_id)) {
            continue;
        }
        let trip = bare(&a.trip_id);
        // OneBusAway's serviceDate is the service day's start; noon is
        // safely inside the right local date even across DST.
        let date = local_date(a.service_date / 1000 + 12 * 3600, tz);
        if theirs.insert((trip, date), a).is_some() {
            report.duplicates += 1;
        }
    }
    let inside = |t: i64| show.0 + threshold <= t && t <= show.1 - threshold;
    let key_of = |a: &Arrival<'_>| (a.trip_id.to_string(), a.service_date);
    // OneBusAway lists an exact_times frequency window once, and keeps one
    // entry per (trip, date) for a trip that visits the stop twice. Of our
    // entries for a trip it lists, compare the one closest to its time; the
    // others aren't mismatches.
    let mut best: BTreeMap<Key, usize> = BTreeMap::new();
    for (i, a) in ours.iter().enumerate() {
        let key = key_of(a);
        let Some(o) = theirs.get(&key) else {
            continue;
        };
        let gap = |a: &Arrival<'_>| (a.effective_time() - o.time(a.kind)).abs();
        match best.get_mut(&key) {
            Some(j) if gap(a) < gap(&ours[*j]) => *j = i,
            Some(_) => {}
            None => {
                best.insert(key, i);
            }
        }
    }
    for (i, a) in ours.iter().enumerate() {
        let key = key_of(a);
        match best.get(&key) {
            Some(&j) if j == i => {
                let o = theirs.remove(&key).expect("best keys come from theirs");
                report.matched += 1;
                let (mine, other) = (a.effective_time(), o.time(a.kind));
                if (mine - other).abs() > threshold {
                    report.time_diffs.push((key, mine, other));
                }
            }
            Some(_) => {}
            None if inside(a.effective_time()) => report.only_ours.push((key, a.effective_time())),
            None => {}
        }
    }
    for (key, o) in theirs {
        let t = o.time(TimeKind::Departure);
        if inside(t) {
            report.only_oba.push((key, t));
        }
    }
    report
}

/// Percent-encodes a query parameter value.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// How long to wait before asking again, each time the server says it's had
/// too many requests (the public `TEST` key is shared by everyone). For the
/// whole run, not each stop: our arrivals were worked out once, before the
/// first question, and a minute on they're no longer what the server's
/// answer should be compared with.
const WAITS_WHEN_BUSY: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
];

/// A breath between stops: asked back to back, the server answers one of a
/// handful of requests with 429, which would spend the waits above on every
/// run. Short beside the 60 s two times may differ by.
const BETWEEN_STOPS: Duration = Duration::from_secs(2);

/// `ask`'s answer, asking again after the next of `waits` (through `wait`)
/// while it's `None`: the server is too busy to say. Fails once `waits` has
/// run out.
fn patiently<T>(
    mut ask: impl FnMut() -> Result<Option<T>>,
    waits: &mut impl Iterator<Item = Duration>,
    mut wait: impl FnMut(Duration),
) -> Result<T> {
    loop {
        if let Some(answer) = ask()? {
            return Ok(answer);
        }
        let pause = waits
            .next()
            .context("the server kept answering 429 (too many requests)")?;
        wait(pause);
    }
}

/// OneBusAway's arrivals at a stop, or `None` if it has had too many
/// requests for now. Its answer is saved in `record`, if given.
fn fetch_oba(
    target: &Target,
    stop_id: &str,
    now: i64,
    window: (u32, u32),
    record: Option<&Frozen>,
) -> Result<Option<Vec<ObaArrival>>> {
    let path = format!(
        "{}/api/where/arrivals-and-departures-for-stop/{}_{}.json",
        target.server.trim_end_matches('/'),
        encode(&target.agency_id),
        encode(stop_id),
    );
    let url = format!(
        "{path}?key={}&time={}&minutesBefore={}&minutesAfter={}",
        encode(&target.key),
        now * 1000,
        window.0,
        window.1
    );
    // Name the endpoint, not the URL, in errors: the URL holds the key.
    let body = match crate::fetch::bytes(&url) {
        Ok(body) => body,
        Err(e) if crate::fetch::is_status(&e, 429) => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("asking {path}")),
    };
    let res: Response = serde_json::from_slice(&body)
        .context("unexpected response")
        .with_context(|| format!("asking {path}"))?;
    match res.code {
        200 => {
            if let Some(record) = record {
                record.keep_answer(stop_id, &body)?;
            }
            Ok(Some(res.arrivals()))
        }
        // Some servers say so in the body, with HTTP 200.
        429 => Ok(None),
        code => bail!("{path} answered {code}: {}", res.text),
    }
}

fn trip(key: &Key) -> String {
    format!("{} ({})", key.0, key.1.format("%Y-%m-%d"))
}

/// Compares every stop and prints a report. Fails as [`verdict`] says.
pub fn run(
    args: &ParityArgs,
    answers: &Answers<'_>,
    index: &Index,
    filters: &[StopFilter],
    per_stop: &[Vec<Arrival<'_>>],
    now: i64,
    window: (u32, u32),
) -> Result<()> {
    let show = (
        now - i64::from(window.0) * 60,
        now + i64::from(window.1) * 60,
    );
    let tz = index.timezone;
    let (mut mismatches, mut total) = (0, 0);
    let mut waits = WAITS_WHEN_BUSY.into_iter();
    let mut out = String::new();
    for (i, ((stop, ours), filter)) in index.stops.iter().zip(per_stop).zip(filters).enumerate() {
        let oba = match answers {
            Answers::Frozen(frozen) => frozen.answer(&stop.id),
            Answers::Live { target, record } => {
                if i > 0 {
                    std::thread::sleep(BETWEEN_STOPS);
                }
                patiently(
                    || fetch_oba(target, &stop.id, now, window, *record),
                    &mut waits,
                    |pause| {
                        eprintln!(
                            "The server is busy (429); asking again in {} s …",
                            pause.as_secs()
                        );
                        std::thread::sleep(pause);
                    },
                )
            }
        }
        .with_context(|| format!("stop {}", stop.id));
        let oba = match oba {
            Ok(oba) => oba,
            Err(e) => {
                // What the stops before this one showed is still worth reading.
                print!("{out}");
                return Err(e);
            }
        };
        let r = compare(ours, &oba, filter, tz, show, args.threshold_secs);
        let _ = write!(
            out,
            "Stop {} ({}): {} matched, {} only in OneBusAway, {} only in OBA Pocket, \
             {} time differences over {} s",
            stop.id,
            stop.name,
            r.matched,
            r.only_oba.len(),
            r.only_ours.len(),
            r.time_diffs.len(),
            args.threshold_secs
        );
        if r.duplicates > 0 {
            let _ = write!(out, ", {} duplicate(s) in OneBusAway", r.duplicates);
        }
        out.push('\n');
        for (key, t) in &r.only_oba {
            let _ = writeln!(
                out,
                "  only in OneBusAway: {} at {}",
                trip(key),
                clock(*t, tz)
            );
        }
        for (key, t) in &r.only_ours {
            let _ = writeln!(
                out,
                "  only in OBA Pocket: {} at {}",
                trip(key),
                clock(*t, tz)
            );
        }
        for (key, mine, theirs) in &r.time_diffs {
            let _ = writeln!(
                out,
                "  {}: OBA Pocket {}, OneBusAway {} ({:+} s)",
                trip(key),
                clock(*mine, tz),
                clock(*theirs, tz),
                theirs - mine
            );
        }
        mismatches += r.mismatches();
        total += r.total();
    }
    let rate = mismatch_rate(mismatches, total);
    let _ = writeln!(
        out,
        "Mismatch rate {rate:.1}% ({mismatches} of {total}); limit {:.1}%",
        args.max_mismatch_percent
    );
    print!("{out}");
    verdict(args, mismatches, total)
}

/// The share of `total` arrivals that mismatch, in percent.
fn mismatch_rate(mismatches: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        100.0 * mismatches as f64 / total as f64
    }
}

/// Fails for a mismatch rate above the limit, or too few arrivals compared.
fn verdict(args: &ParityArgs, mismatches: usize, total: usize) -> Result<()> {
    let rate = mismatch_rate(mismatches, total);
    if rate > args.max_mismatch_percent {
        bail!(
            "mismatch rate {rate:.1}% is above the {:.1}% limit",
            args.max_mismatch_percent
        );
    }
    if total < args.min_compared {
        bail!(
            "only {total} arrivals to compare; expected at least {}",
            args.min_compared
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::America::Los_Angeles;

    fn args(max_mismatch_percent: f64, min_compared: usize) -> ParityArgs {
        ParityArgs {
            server: None,
            agency_id: None,
            key: None,
            threshold_secs: 60,
            max_mismatch_percent,
            min_compared,
            record: None,
            frozen: None,
        }
    }

    #[test]
    fn frozen_answers_are_filed_by_stop_whatever_its_id() {
        let dir = tempfile::tempdir().unwrap();
        let frozen = Frozen::create(dir.path()).unwrap();
        // An ID an agency might choose mustn't name a file somewhere else.
        let id = "../a b/1.2";
        let path = frozen.stop_path(id);
        assert_eq!(path.parent(), Some(dir.path()));
        assert_eq!(
            path.file_name().unwrap(),
            "stop-%2E%2E%2Fa%20b%2F1%2E2.json"
        );
        frozen
            .keep_answer(
                id,
                br#"{"code":200,"data":{"entry":{"arrivalsAndDepartures":[]}}}"#,
            )
            .unwrap();
        assert!(frozen.answer(id).unwrap().is_empty());
        assert!(frozen.answer("other").is_err());
        frozen.keep_now(1_796_076_000).unwrap();
        assert_eq!(frozen.now().unwrap(), 1_796_076_000);
    }

    #[test]
    fn fails_above_the_mismatch_limit_or_with_too_little_to_compare() {
        assert!(verdict(&args(10.0, 0), 1, 10).is_ok());
        assert!(verdict(&args(10.0, 0), 2, 10).is_err());
        // Nothing compared passes only if nothing was asked for.
        assert!(verdict(&args(10.0, 0), 0, 0).is_ok());
        let too_few = verdict(&args(10.0, 5), 0, 4).unwrap_err();
        assert_eq!(
            too_few.to_string(),
            "only 4 arrivals to compare; expected at least 5"
        );
        assert!(verdict(&args(10.0, 5), 0, 5).is_ok());
    }

    #[test]
    fn the_command_line_names_the_server_before_the_config_does() {
        use crate::config::Parity;
        let config = Parity {
            server: Some("https://oba.example".into()),
            agency_id: "29".into(),
        };
        let target = |args: &ParityArgs, config| Target::new(args, config).unwrap();
        let from_config = target(&args(10.0, 0), Some(&config));
        assert_eq!(
            (from_config.server.as_str(), from_config.agency_id.as_str()),
            ("https://oba.example", "29")
        );
        let asked = ParityArgs {
            server: Some("https://other.example".into()),
            agency_id: Some("1".into()),
            ..args(10.0, 0)
        };
        let from_args = target(&asked, Some(&config));
        assert_eq!(
            (from_args.server.as_str(), from_args.agency_id.as_str()),
            ("https://other.example", "1")
        );
        // Puget Sound's server unless told otherwise; no guessing the agency.
        assert_eq!(target(&asked, None).server, "https://other.example");
        let only_agency = Parity {
            server: None,
            ..config.clone()
        };
        assert_eq!(
            target(&args(10.0, 0), Some(&only_agency)).server,
            PUGET_SOUND
        );
        assert!(Target::new(&args(10.0, 0), None).is_err());
    }

    #[test]
    fn asks_again_while_the_server_is_too_busy() {
        // Busy twice, then an answer: two waits, growing.
        let mut waits = WAITS_WHEN_BUSY.into_iter();
        let mut answers = vec![Some(7), None, None];
        let mut waited = Vec::new();
        let got = patiently(
            || Ok(answers.pop().unwrap()),
            &mut waits,
            |pause| waited.push(pause),
        );
        assert_eq!(got.unwrap(), 7);
        assert_eq!(waited, WAITS_WHEN_BUSY[..2]);
        // The next stop has only what's left of the run's waits, then the
        // check gives up, and says why.
        let mut asked = 0;
        let gave_up = patiently::<()>(
            || {
                asked += 1;
                Ok(None)
            },
            &mut waits,
            |pause| waited.push(pause),
        );
        assert_eq!(asked, 2);
        assert_eq!(waited, WAITS_WHEN_BUSY);
        assert!(gave_up.unwrap_err().to_string().contains("429"));
        // Any other failure isn't retried.
        let mut asked = 0;
        let failed = patiently::<()>(
            || {
                asked += 1;
                bail!("no such stop")
            },
            &mut WAITS_WHEN_BUSY.into_iter(),
            |_| panic!("waited"),
        );
        assert_eq!(
            (asked, failed.unwrap_err().to_string().as_str()),
            (1, "no such stop")
        );
    }

    #[test]
    fn encodes_query_values() {
        assert_eq!(encode("abc-123_.~"), "abc-123_.~");
        assert_eq!(encode("a b&c=d"), "a%20b%26c%3Dd");
    }

    #[test]
    fn oba_times_prefer_predictions_of_the_right_kind() {
        let a = ObaArrival {
            trip_id: "1_x".into(),
            route_id: "1_r".into(),
            service_date: 0,
            scheduled_arrival_time: 1_000_000,
            scheduled_departure_time: 1_060_000,
            predicted_arrival_time: 1_120_000,
            predicted_departure_time: 0,
            predicted: true,
        };
        assert_eq!(a.time(TimeKind::Arrival), 1120);
        // Predicted, but no departure prediction: scheduled.
        assert_eq!(a.time(TimeKind::Departure), 1060);
    }

    fn all() -> StopFilter {
        StopFilter {
            stop_id: "575".into(),
            routes: vec![],
            title: None,
        }
    }

    fn oba(trip: &str, route: &str) -> ObaArrival {
        ObaArrival {
            trip_id: format!("1_{trip}"),
            route_id: format!("1_{route}"),
            service_date: 1_796_025_600_000,
            scheduled_arrival_time: 1_796_076_600_000,
            scheduled_departure_time: 1_796_076_600_000,
            predicted_arrival_time: 0,
            predicted_departure_time: 0,
            predicted: false,
        }
    }

    #[test]
    fn oba_arrivals_get_the_same_route_filter_as_ours() {
        // The config shows only route 102615 at this stop; OneBusAway lists
        // every route there.
        let list = [oba("t1", "102615"), oba("t2", "100340")];
        let only = StopFilter {
            stop_id: "575".into(),
            routes: vec!["102615".into()],
            title: None,
        };
        let r = compare(&[], &list, &only, Los_Angeles, (0, i64::MAX), 0);
        let trips: Vec<&str> = r.only_oba.iter().map(|(k, _)| k.0.as_str()).collect();
        assert_eq!(trips, vec!["t1"]);
        let r = compare(&[], &list, &all(), Los_Angeles, (0, i64::MAX), 0);
        assert_eq!(r.only_oba.len(), 2);
    }

    #[test]
    fn a_trip_the_server_files_under_another_agency_is_the_same_trip() {
        // Sound Transit's 542, run by King County Metro and in its feed:
        // the server lists it as agency 40's.
        let mut a = oba("t1", "100511");
        a.trip_id = "40_t1".into();
        a.route_id = "40_100511".into();
        let only = StopFilter {
            stop_id: "71355".into(),
            routes: vec!["100511".into()],
            title: None,
        };
        let r = compare(&[], &[a], &only, Los_Angeles, (0, i64::MAX), 0);
        let trips: Vec<&str> = r.only_oba.iter().map(|(k, _)| k.0.as_str()).collect();
        assert_eq!(trips, vec!["t1"]);
    }

    #[test]
    fn service_dates_are_read_in_the_agency_timezone() {
        // 2026-11-01, the fall-back day, starts at 01:00 PDT (08:00 UTC).
        let a = ObaArrival {
            service_date: 1_793_520_000_000,
            ..oba("x", "r")
        };
        let r = compare(&[], &[a], &all(), Los_Angeles, (0, i64::MAX), 0);
        assert_eq!(
            r.only_oba[0].0.1,
            NaiveDate::from_ymd_opt(2026, 11, 1).unwrap()
        );
    }
}
