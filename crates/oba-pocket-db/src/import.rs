//! Importing a GTFS zip into a fresh database.
//!
//! Every file is streamed through the core's CSV reader, so a 65 MB
//! `stop_times.txt` is never held in memory. Rows keep exactly what
//! [`build_index`](oba_pocket_core::build_index) reads, parsed the way it
//! parses them, so [`FeedDb::index_for_stops`](crate::FeedDb::index_for_stops)
//! can hand the core the same data it would read from the zip.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use oba_pocket_core::csv::{CsvReader, Record};
use oba_pocket_core::time::{parse_gtfs_date, parse_gtfs_time};
use oba_pocket_core::{ByteSource, Error as CoreError};
use rusqlite::{Connection, Transaction, params};
use zip::ZipArchive;
use zip::read::ZipFile;

use crate::{Error, FeedDb, FeedMeta, SCHEMA_VERSION, date_key};

/// What an import is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportStage {
    /// Reading this GTFS file.
    Reading { file: &'static str },
    /// Building indexes, once every file is read.
    Indexing,
}

/// Progress of an [`import`], reported every megabyte or so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportProgress {
    pub stage: ImportStage,
    /// Uncompressed bytes read so far, across every file the import reads.
    pub bytes_read: u64,
    /// Uncompressed size of every file the import reads.
    pub total_bytes: u64,
}

impl ImportProgress {
    /// How far along reading is, from 0.0 to 1.0.
    pub fn fraction(&self) -> f64 {
        if self.total_bytes == 0 {
            1.0
        } else {
            self.bytes_read as f64 / self.total_bytes as f64
        }
    }
}

/// The files an import reads, in the order it reads them.
const FILES: [&str; 8] = [
    "agency.txt",
    "stops.txt",
    "routes.txt",
    "trips.txt",
    "stop_times.txt",
    "calendar.txt",
    "calendar_dates.txt",
    "frequencies.txt",
];

/// Tables, filled by the import. Indexes come after, in [`INDEXES`]: building
/// them once is much faster than updating them on every insert.
const SCHEMA: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value) WITHOUT ROWID;
CREATE TABLE agency (agency_id TEXT, name TEXT NOT NULL, timezone TEXT NOT NULL);
-- name is NULL for a stop that stop_times.txt mentions but stops.txt lacks:
-- its visits still belong to their trips' schedules. sample_key orders the
-- stable sample of a crowded map area.
CREATE TABLE stops (
    id INTEGER PRIMARY KEY,
    stop_id TEXT NOT NULL UNIQUE,
    sample_key INTEGER NOT NULL,
    code TEXT,
    name TEXT,
    lat REAL,
    lon REAL,
    location_type INTEGER,
    parent_station TEXT,
    direction TEXT
);
CREATE TABLE routes (
    id INTEGER PRIMARY KEY,
    route_id TEXT NOT NULL UNIQUE,
    agency_id TEXT,
    short_name TEXT NOT NULL,
    long_name TEXT NOT NULL,
    route_type INTEGER NOT NULL,
    color TEXT,
    text_color TEXT
);
-- first_row and last_row bound the rowids of the trip's stop_times: feeds
-- list a trip's stops together, so that range finds them without an index.
CREATE TABLE trips (
    id INTEGER PRIMARY KEY,
    trip_id TEXT NOT NULL UNIQUE,
    route_id TEXT NOT NULL,
    service_id TEXT NOT NULL,
    headsign TEXT NOT NULL,
    direction_id INTEGER,
    first_row INTEGER,
    last_row INTEGER
);
-- Times are seconds since the start of the service day, both NULL when
-- untimed. departure is NULL when it equals arrival, as the core reads a
-- blank departure. dist (shape_dist_traveled) is kept only for trips with
-- untimed stops: the core reads it only to interpolate them.
CREATE TABLE stop_times (
    trip INTEGER NOT NULL,
    stop INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    arrival INTEGER,
    departure INTEGER,
    headsign TEXT NOT NULL,
    no_pickup INTEGER NOT NULL,
    no_drop_off INTEGER NOT NULL,
    dist REAL
);
-- days: bit 0 is Monday. Dates are YYYYMMDD integers.
CREATE TABLE calendar (
    service_id TEXT PRIMARY KEY,
    days INTEGER NOT NULL,
    start_date INTEGER NOT NULL,
    end_date INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE calendar_dates (
    service_id TEXT NOT NULL,
    date INTEGER NOT NULL,
    exception_type INTEGER NOT NULL
);
CREATE TABLE frequencies (
    trip INTEGER NOT NULL,
    start INTEGER NOT NULL,
    end INTEGER NOT NULL,
    headway INTEGER NOT NULL,
    exact INTEGER NOT NULL
);
-- The routes at each stop, and the services they run on there.
CREATE TABLE stop_routes (
    stop INTEGER NOT NULL,
    route INTEGER NOT NULL,
    service_id TEXT NOT NULL,
    PRIMARY KEY (stop, route, service_id)
) WITHOUT ROWID;
";

/// Indexes for the queries, and the routes (and services) at each stop.
const INDEXES: &str = "
CREATE INDEX stop_times_by_stop ON stop_times (stop, trip);
CREATE INDEX stops_by_lat ON stops (lat);
CREATE INDEX frequencies_by_trip ON frequencies (trip);
";

/// Imports the GTFS zip `zip` into a new database at `db_path`, replacing
/// any database already there. Reports progress to `progress`.
///
/// The database is written next to `db_path` and renamed into place only
/// once complete, so a failed import leaves the previous database (or none)
/// rather than a broken one. A [`FeedDb`] already open on the previous one
/// keeps reading it; open `db_path` again to see the new feed. (On Windows,
/// replacing a file that is open can fail: drop any open [`FeedDb`] for
/// `db_path` before importing there.) Run one
/// import at a time for a given `db_path`: they share the temp file.
///
/// The import is stricter than [`build_index`](oba_pocket_core::build_index):
/// a malformed time, stop sequence, or calendar row anywhere in the feed
/// fails it, where the core only notices the rows its stops use.
pub fn import<R: Read + Seek>(
    zip: R,
    db_path: &Path,
    mut progress: impl FnMut(ImportProgress),
) -> Result<FeedMeta, Error> {
    let mut archive = ZipArchive::new(zip)?;
    let source_hash = source_hash(&mut archive)?;
    let mut entries = Vec::new();
    let mut total_bytes = 0;
    let folder = feed_folder(&archive);
    for file in FILES {
        if let Some(i) = entry_index(&archive, folder.as_deref(), file) {
            // stop_times.txt is read twice.
            let reads = if file == "stop_times.txt" { 2 } else { 1 };
            total_bytes += reads * archive.by_index_raw(i)?.size();
            entries.push((file, i));
        }
    }

    let tmp = temp_path(db_path);
    if let Some(dir) = db_path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    remove_if_present(&tmp)?;
    let mut feed = Feed {
        archive: &mut archive,
        entries: &entries,
        progress: Progress {
            report: &mut progress,
            read: 0,
            total: total_bytes,
            next: 0,
        },
    };
    let written = write_db(&mut feed, &tmp, &source_hash).and_then(|()| {
        // Durable before it replaces the old one. Opened for writing:
        // Windows can't flush a read-only handle.
        std::fs::OpenOptions::new()
            .write(true)
            .open(&tmp)?
            .sync_all()?;
        std::fs::rename(&tmp, db_path)?;
        Ok(())
    });
    if let Err(e) = written {
        // Best effort: the error that stopped the import matters more.
        let _ = remove_if_present(&tmp);
        return Err(e);
    }
    Ok(FeedDb::open(db_path)?.meta)
}

/// `<db_path>.importing`.
fn temp_path(db_path: &Path) -> PathBuf {
    let mut name = OsString::from(db_path.as_os_str());
    name.push(".importing");
    PathBuf::from(name)
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The folder holding the feed: `None` when `stops.txt` is at the root,
/// else the one folder (one level deep) whose `stops.txt` comes first, so
/// every file comes from the same copy of the feed.
fn feed_folder<R: Read + Seek>(archive: &ZipArchive<R>) -> Option<String> {
    let names = || (0..archive.len()).filter_map(|i| archive.name_for_index(i)?.ok());
    if names().any(|n| n == "stops.txt") {
        return None;
    }
    names().find_map(|n| {
        let (dir, rest) = n.split_once('/')?;
        (!dir.is_empty() && rest == "stops.txt").then(|| dir.to_owned())
    })
}

/// The zip entry for `file`, at the root or in `folder`.
fn entry_index<R: Read + Seek>(
    archive: &ZipArchive<R>,
    folder: Option<&str>,
    file: &str,
) -> Option<usize> {
    let want = match folder {
        Some(dir) => format!("{dir}/{file}"),
        None => file.to_owned(),
    };
    (0..archive.len()).find(|&i| {
        archive
            .name_for_index(i)
            .and_then(Result::ok)
            .is_some_and(|n| n == want)
    })
}

/// FNV-1a over every entry's name, size, and CRC, from the zip's directory:
/// changes with the contents, without reading them.
fn source_hash<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Result<String, Error> {
    let mut entries: Vec<(String, u64, u32)> = Vec::new();
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i)?;
        entries.push((entry.name()?.into_owned(), entry.size(), entry.crc32()));
    }
    entries.sort_unstable();
    let h = entries.iter().fold(FNV_INIT, |h, (name, size, crc)| {
        let h = fnv(fnv(h, name.as_bytes()), &[0]);
        fnv(fnv(h, &size.to_le_bytes()), &crc.to_le_bytes())
    });
    Ok(format!("{h:016x}"))
}

const FNV_INIT: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a, 64-bit, continuing from `h`: stable across runs and Rust versions.
fn fnv(h: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(h, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Reports progress as bytes are read.
struct Progress<'p> {
    report: &'p mut dyn FnMut(ImportProgress),
    read: u64,
    total: u64,
    /// Report again once `read` reaches this.
    next: u64,
}

impl Progress<'_> {
    const EVERY: u64 = 1 << 20;

    fn report(&mut self, stage: ImportStage) {
        (self.report)(ImportProgress {
            stage,
            bytes_read: self.read,
            total_bytes: self.total,
        });
        self.next = self.read + Self::EVERY;
    }
}

/// A zip entry as the core's CSV reader reads it, counting bytes.
struct Entry<'a, 'p, R: Read> {
    inner: ZipFile<'a, R>,
    file: &'static str,
    progress: &'a mut Progress<'p>,
}

impl<R: Read> ByteSource for Entry<'_, '_, R> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, CoreError> {
        let n = loop {
            match self.inner.read(buf) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                r => break r.map_err(|e| CoreError::Source(format!("{}: {e}", self.file)))?,
            }
        };
        self.progress.read += n as u64;
        if self.progress.read >= self.progress.next {
            self.progress
                .report(ImportStage::Reading { file: self.file });
        }
        Ok(n)
    }
}

struct Feed<'f, 'p, R> {
    archive: &'f mut ZipArchive<R>,
    entries: &'f [(&'static str, usize)],
    progress: Progress<'p>,
}

impl<'p, R: Read + Seek> Feed<'_, 'p, R> {
    /// Opens `file` as CSV, or `None` if the zip lacks it.
    fn open(&mut self, file: &'static str) -> Result<Option<CsvReader<Entry<'_, 'p, R>>>, Error> {
        let Some(&(_, i)) = self.entries.iter().find(|(f, _)| *f == file) else {
            return Ok(None);
        };
        self.progress.report(ImportStage::Reading { file });
        let entry = Entry {
            inner: self.archive.by_index(i)?,
            file,
            progress: &mut self.progress,
        };
        Ok(Some(CsvReader::new(entry, file)?))
    }

    fn require(&mut self, file: &'static str) -> Result<CsvReader<Entry<'_, 'p, R>>, Error> {
        self.open(file)?
            .ok_or(Error::Gtfs(CoreError::MissingFile(file)))
    }
}

/// A trimmed field, or `""` when the column is absent (as the core reads it).
fn field(rec: &Record, col: Option<usize>) -> &str {
    col.map_or("", |c| rec.get(c).trim())
}

/// `Some` non-empty trimmed field.
fn opt(rec: &Record, col: Option<usize>) -> Option<&str> {
    Some(field(rec, col)).filter(|s| !s.is_empty())
}

fn invalid(file: &'static str, line: u64, column: &'static str) -> Error {
    Error::Gtfs(CoreError::InvalidField { file, line, column })
}

/// A GTFS date as stored: a `YYYYMMDD` integer.
fn date_int(file: &'static str, line: u64, column: &'static str, s: &str) -> Result<i64, Error> {
    Ok(date_key(
        parse_gtfs_date(s).ok_or(invalid(file, line, column))?,
    ))
}

/// `INSERT … RETURNING id` into `table` with `columns`, the first being its
/// GTFS ID. A repeated ID replaces the earlier row's columns but keeps its
/// row ID, as the core keeps the last row with an ID.
fn upsert(table: &str, columns: &[&str]) -> String {
    let values = (1..=columns.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let set = columns[1..]
        .iter()
        .map(|c| format!("{c} = excluded.{c}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "INSERT INTO {table} ({}) VALUES ({values}) \
         ON CONFLICT ({}) DO UPDATE SET {set} RETURNING id",
        columns.join(", "),
        columns[0]
    )
}

fn write_db<R: Read + Seek>(
    feed: &mut Feed<'_, '_, R>,
    path: &Path,
    hash: &str,
) -> Result<(), Error> {
    let mut conn = Connection::open(path)?;
    // Nothing reads the file until it is renamed into place, and a crash
    // leaves only a temp file to throw away, so skip the journal and syncs.
    conn.execute_batch(
        "PRAGMA journal_mode = OFF;
         PRAGMA synchronous = OFF;
         PRAGMA locking_mode = EXCLUSIVE;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -32768;",
    )?;
    conn.execute_batch(SCHEMA)?;
    let tx = conn.transaction()?;
    let timezone = import_agency(feed, &tx)?;
    let mut stops = import_stops(feed, &tx)?;
    let routes = import_routes(feed, &tx)?;
    let trips = import_trips(feed, &tx, &routes)?;
    let untimed = trips_with_untimed_stops(feed, &trips)?;
    let grouped = import_stop_times(feed, &tx, &trips, &untimed, &mut stops)?;
    import_calendars(feed, &tx)?;
    import_frequencies(feed, &tx, &trips.ids)?;
    feed.progress.report(ImportStage::Indexing);
    tx.execute_batch(INDEXES)?;
    if !grouped {
        // The trips' row ranges overlap too much to be worth scanning.
        tx.execute_batch("CREATE INDEX stop_times_by_trip ON stop_times (trip)")?;
    }
    infer_directions(&tx, grouped)?;

    let imported_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let one = |sql: &str| tx.query_row(sql, [], |r| r.get::<_, rusqlite::types::Value>(0));
    let served = "FROM stops WHERE id IN (SELECT stop FROM stop_routes)";
    let meta: [(&str, rusqlite::types::Value); 12] = [
        ("imported_at", imported_at.into()),
        ("import_version", crate::IMPORT_VERSION.into()),
        ("source_hash", hash.to_owned().into()),
        ("timezone", timezone.into()),
        (
            "stops",
            one("SELECT count(*) FROM stops WHERE name IS NOT NULL")?,
        ),
        ("routes", one("SELECT count(*) FROM routes")?),
        ("trips", one("SELECT count(*) FROM trips")?),
        ("stop_times", one("SELECT count(*) FROM stop_times")?),
        ("min_lat", one(&format!("SELECT min(lat) {served}"))?),
        ("max_lat", one(&format!("SELECT max(lat) {served}"))?),
        ("min_lon", one(&format!("SELECT min(lon) {served}"))?),
        ("max_lon", one(&format!("SELECT max(lon) {served}"))?),
    ];
    for (key, value) in meta {
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
    }
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    conn.close().map_err(|(_, e)| e)?;
    Ok(())
}

/// Stores `agency.txt` and returns the agencies' shared timezone, which the
/// core uses for the whole feed.
fn import_agency<R: Read + Seek>(
    feed: &mut Feed<'_, '_, R>,
    tx: &Transaction<'_>,
) -> Result<String, Error> {
    const F: &str = "agency.txt";
    let mut csv = feed.require(F)?;
    let tz_col = csv.require("agency_timezone")?;
    let (id_col, name_col) = (csv.column("agency_id"), csv.column("agency_name"));
    let mut insert =
        tx.prepare("INSERT INTO agency (agency_id, name, timezone) VALUES (?1, ?2, ?3)")?;
    let mut rec = Record::default();
    let mut first: Option<String> = None;
    while csv.next_record(&mut rec)? {
        let tz = rec.get(tz_col).trim();
        match &first {
            None => first = Some(tz.to_owned()),
            Some(prev) if prev != tz => {
                return Err(Error::Gtfs(CoreError::MixedTimezones(
                    prev.clone(),
                    tz.to_owned(),
                )));
            }
            Some(_) => {}
        }
        insert.execute(params![opt(&rec, id_col), field(&rec, name_col), tz])?;
    }
    let tz = first.ok_or(invalid(F, 2, "agency_timezone"))?;
    if tz.parse::<chrono_tz::Tz>().is_err() {
        return Err(Error::Gtfs(CoreError::UnknownTimezone(tz)));
    }
    Ok(tz)
}

/// `stop_id` → row ID.
type Ids = HashMap<String, i64>;

fn import_stops<R: Read + Seek>(
    feed: &mut Feed<'_, '_, R>,
    tx: &Transaction<'_>,
) -> Result<Ids, Error> {
    let mut csv = feed.require("stops.txt")?;
    let id_col = csv.require("stop_id")?;
    let [code, name, lat, lon, kind, parent, direction] = [
        "stop_code",
        "stop_name",
        "stop_lat",
        "stop_lon",
        "location_type",
        "parent_station",
        "direction",
    ]
    .map(|c| csv.column(c));
    let mut insert = tx.prepare(&upsert(
        "stops",
        &[
            "stop_id",
            "sample_key",
            "code",
            "name",
            "lat",
            "lon",
            "location_type",
            "parent_station",
            "direction",
        ],
    ))?;
    let mut ids = Ids::new();
    let mut rec = Record::default();
    while csv.next_record(&mut rec)? {
        let id = rec.get(id_col).trim();
        if ids.contains_key(id) {
            return Err(Error::Gtfs(CoreError::DuplicateStop(id.to_owned())));
        }
        let coord = |col, range: core::ops::RangeInclusive<f64>| {
            field(&rec, col)
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && range.contains(v))
        };
        let row = insert.query_row(
            params![
                id,
                sample_key(id),
                opt(&rec, code),
                field(&rec, name),
                coord(lat, -90.0..=90.0),
                coord(lon, -180.0..=180.0),
                field(&rec, kind).parse::<i64>().ok(),
                opt(&rec, parent),
                opt(&rec, direction).and_then(compass_point),
            ],
            |r| r.get(0),
        )?;
        ids.insert(id.to_owned(), row);
    }
    Ok(ids)
}

/// A stop's place in the stable sample of a crowded area: a hash of its ID,
/// so the same ones are kept every time. FNV mixes similar IDs poorly
/// (consecutive IDs sort together), so map viewports also spread the
/// sample by area (see `FeedDb::stops_in_bounds`).
fn sample_key(stop_id: &str) -> i64 {
    fnv(FNV_INIT, stop_id.as_bytes()) as i64
}

/// A stop's `direction` (an OneBusAway extension to `stops.txt`) as a compass
/// point, like OneBusAway's `translateGtfsDirection`: a name (`north`), an
/// abbreviation (`N`), or a bearing in degrees.
fn compass_point(direction: &str) -> Option<&'static str> {
    const NAMES: [&str; 8] = [
        "north",
        "northeast",
        "east",
        "southeast",
        "south",
        "southwest",
        "west",
        "northwest",
    ];
    let d = direction.trim();
    if let Some(i) = NAMES
        .iter()
        .zip(POINTS)
        .position(|(name, point)| d.eq_ignore_ascii_case(name) || d.eq_ignore_ascii_case(point))
    {
        return Some(POINTS[i]);
    }
    let degrees: f64 = d.parse().ok().filter(|v: &f64| v.is_finite())?;
    Some(nearest_point(degrees))
}

const POINTS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];

/// The compass point nearest a bearing in degrees.
fn nearest_point(degrees: f64) -> &'static str {
    POINTS[(degrees.rem_euclid(360.0) / 45.0).round() as usize % 8]
}

/// How closely a stop's buses must agree on their heading for it to get a
/// direction: the length of their average unit heading (1 when they all go
/// the same way; 0.75 is two equal headings about 80° apart, each about 40°
/// from their average). A terminal or a corner where routes turn gets none,
/// rather than a misleading one.
const MIN_AGREEMENT: f64 = 0.75;

/// Gives each named stop without a `direction` the way its buses go, as
/// OneBusAway does for feeds without one: the average heading of the trips'
/// legs into and out of it, as a compass point.
///
/// Reads `stop_times` once, sorting only one trip's rows at a time (a trip
/// is done at its `last_row`), rather than sorting the whole table, which on
/// a big feed takes more memory than a phone may give. Rows `grouped` by
/// trip are read in row order; otherwise through `stop_times_by_trip`, so
/// that only one trip is ever held at once.
fn infer_directions(tx: &Transaction<'_>, grouped: bool) -> Result<(), Error> {
    // Where each stop is. (0, 0) is a placeholder some feeds give for a
    // stop they can't place, not a real place, and a latitude past a pole
    // would turn east into west.
    let mut coords: HashMap<i64, (f64, f64)> = HashMap::new();
    {
        let mut q = tx.prepare(
            "SELECT id, lat, lon FROM stops
             WHERE lat BETWEEN -90 AND 90 AND lon BETWEEN -180 AND 180
               AND NOT (lat = 0 AND lon = 0)",
        )?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            coords.insert(r.get(0)?, (r.get(1)?, r.get(2)?));
        }
    }
    let mut last_rows: HashMap<i64, i64> = HashMap::new();
    {
        let mut q = tx.prepare("SELECT id, last_row FROM trips WHERE last_row IS NOT NULL")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            last_rows.insert(r.get(0)?, r.get(1)?);
        }
    }
    // Each leg between consecutive placed stops of a trip, and how many
    // trips run it. Ordered, so the sums below come out the same every
    // import.
    let mut legs: BTreeMap<(i64, i64), f64> = BTreeMap::new();
    let mut add_legs = |mut visits: Vec<(u32, i64)>| {
        // Stable, so a repeated stop_sequence keeps the feed's order.
        visits.sort_by_key(|&(seq, _)| seq);
        // A stop with no place is passed over, joining its neighbours.
        visits.retain(|(_, stop)| coords.contains_key(stop));
        for w in visits.windows(2) {
            if w[0].1 != w[1].1 {
                *legs.entry((w[0].1, w[1].1)).or_default() += 1.0;
            }
        }
    };
    {
        let mut open: HashMap<i64, Vec<(u32, i64)>> = HashMap::new();
        let mut q = tx.prepare(if grouped {
            "SELECT rowid, trip, seq, stop FROM stop_times ORDER BY rowid"
        } else {
            "SELECT rowid, trip, seq, stop FROM stop_times INDEXED BY stop_times_by_trip
             ORDER BY trip, rowid"
        })?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let (row, trip, seq, stop): (i64, i64, u32, i64) =
                (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
            open.entry(trip).or_default().push((seq, stop));
            if last_rows.get(&trip) == Some(&row) {
                add_legs(open.remove(&trip).unwrap_or_default());
            }
        }
        for (_, visits) in open {
            add_legs(visits);
        }
    }
    // Per stop: the sum of its legs' unit headings (east, north), and their count.
    let mut headings: HashMap<i64, (f64, f64, f64)> = HashMap::new();
    for ((a, b), trips) in legs {
        let ((a_lat, a_lon), (b_lat, b_lon)) = (coords[&a], coords[&b]);
        // The short way round, across the antimeridian if need be.
        let d_lon = (b_lon - a_lon + 540.0).rem_euclid(360.0) - 180.0;
        let east = d_lon * ((a_lat + b_lat) / 2.0).to_radians().cos();
        let north = b_lat - a_lat;
        let length = east.hypot(north);
        if length == 0.0 || !length.is_finite() {
            continue;
        }
        for stop in [a, b] {
            let h = headings.entry(stop).or_default();
            h.0 += trips * east / length;
            h.1 += trips * north / length;
            h.2 += trips;
        }
    }
    let mut update = tx.prepare(
        "UPDATE stops SET direction = ?2 WHERE id = ?1 AND direction IS NULL AND name IS NOT NULL",
    )?;
    for (stop, (east, north, trips)) in headings {
        if east.hypot(north) >= MIN_AGREEMENT * trips {
            update.execute(params![stop, nearest_point(east.atan2(north).to_degrees())])?;
        }
    }
    Ok(())
}

fn import_routes<R: Read + Seek>(
    feed: &mut Feed<'_, '_, R>,
    tx: &Transaction<'_>,
) -> Result<Ids, Error> {
    let mut csv = feed.require("routes.txt")?;
    let id_col = csv.require("route_id")?;
    let [agency, short, long, kind, color, text] = [
        "agency_id",
        "route_short_name",
        "route_long_name",
        "route_type",
        "route_color",
        "route_text_color",
    ]
    .map(|c| csv.column(c));
    let mut insert = tx.prepare(&upsert(
        "routes",
        &[
            "route_id",
            "agency_id",
            "short_name",
            "long_name",
            "route_type",
            "color",
            "text_color",
        ],
    ))?;
    let mut ids = Ids::new();
    let mut rec = Record::default();
    while csv.next_record(&mut rec)? {
        let id = rec.get(id_col).trim();
        let row = insert.query_row(
            params![
                id,
                opt(&rec, agency),
                field(&rec, short),
                field(&rec, long),
                field(&rec, kind).parse::<u16>().unwrap_or(3),
                opt(&rec, color),
                opt(&rec, text),
            ],
            |r| r.get(0),
        )?;
        ids.insert(id.to_owned(), row);
    }
    Ok(ids)
}

/// The trips, by `trip_id` and by row ID.
struct Trips {
    ids: Ids,
    /// For each row ID, the trip's route (its row ID, if `routes.txt` has
    /// it) and service (an index into `services`).
    by_row: Vec<Option<(Option<i64>, usize)>>,
    services: Vec<String>,
}

fn import_trips<R: Read + Seek>(
    feed: &mut Feed<'_, '_, R>,
    tx: &Transaction<'_>,
    routes: &Ids,
) -> Result<Trips, Error> {
    let mut csv = feed.require("trips.txt")?;
    let id_col = csv.require("trip_id")?;
    let route_col = csv.require("route_id")?;
    let service_col = csv.require("service_id")?;
    let (headsign, direction) = (csv.column("trip_headsign"), csv.column("direction_id"));
    let mut insert = tx.prepare(&upsert(
        "trips",
        &[
            "trip_id",
            "route_id",
            "service_id",
            "headsign",
            "direction_id",
        ],
    ))?;
    let mut trips = Trips {
        ids: Ids::new(),
        by_row: Vec::new(),
        services: Vec::new(),
    };
    let mut service_index: HashMap<String, usize> = HashMap::new();
    let mut rec = Record::default();
    while csv.next_record(&mut rec)? {
        let id = rec.get(id_col).trim();
        let (route, service) = (rec.get(route_col).trim(), rec.get(service_col).trim());
        let row: i64 = insert.query_row(
            params![
                id,
                route,
                service,
                field(&rec, headsign),
                field(&rec, direction).parse::<u8>().ok(),
            ],
            |r| r.get(0),
        )?;
        trips.ids.insert(id.to_owned(), row);
        let service = *service_index.entry(service.to_owned()).or_insert_with(|| {
            trips.services.push(service.to_owned());
            trips.services.len() - 1
        });
        let row = row as usize;
        if trips.by_row.len() <= row {
            trips.by_row.resize(row + 1, None);
        }
        trips.by_row[row] = Some((routes.get(route).copied(), service));
    }
    Ok(trips)
}

/// Trips (by row ID) with a stop that has neither an arrival nor a
/// departure time.
fn trips_with_untimed_stops<R: Read + Seek>(
    feed: &mut Feed<'_, '_, R>,
    trips: &Trips,
) -> Result<Vec<bool>, Error> {
    let mut csv = feed.require("stop_times.txt")?;
    let trip_col = csv.require("trip_id")?;
    let arr_col = csv.require("arrival_time")?;
    let dep_col = csv.require("departure_time")?;
    let mut out = vec![false; trips.by_row.len()];
    let mut rec = Record::default();
    while csv.next_record(&mut rec)? {
        if rec.get(arr_col).trim().is_empty()
            && rec.get(dep_col).trim().is_empty()
            && let Some(&trip) = trips.ids.get(rec.get(trip_col).trim())
        {
            out[trip as usize] = true;
        }
    }
    Ok(out)
}

/// Stores `stop_times.txt`, each trip's row range, and the routes at each
/// stop. Returns whether the rows are grouped by trip closely enough for
/// those ranges to find a trip's rows quickly.
fn import_stop_times<R: Read + Seek>(
    feed: &mut Feed<'_, '_, R>,
    tx: &Transaction<'_>,
    trips: &Trips,
    untimed: &[bool],
    stops: &mut Ids,
) -> Result<bool, Error> {
    const F: &str = "stop_times.txt";
    let mut csv = feed.require(F)?;
    let trip_col = csv.require("trip_id")?;
    let arr_col = csv.require("arrival_time")?;
    let dep_col = csv.require("departure_time")?;
    let stop_col = csv.require("stop_id")?;
    let seq_col = csv.require("stop_sequence")?;
    let [headsign, pickup, drop_off, dist] = [
        "stop_headsign",
        "pickup_type",
        "drop_off_type",
        "shape_dist_traveled",
    ]
    .map(|c| csv.column(c));
    let mut insert = tx.prepare(
        "INSERT INTO stop_times
             (trip, stop, seq, arrival, departure, headsign, no_pickup, no_drop_off, dist)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    let mut insert_unknown_stop =
        tx.prepare("INSERT INTO stops (stop_id, sample_key) VALUES (?1, ?2)")?;
    // Each trip's first and last rowid, and its row count, by trip row ID.
    let mut ranges: Vec<Option<(i64, i64, i64)>> = vec![None; trips.by_row.len()];
    // (stop, route, service) of every visit.
    let mut stop_routes: HashSet<(i64, i64, usize)> = HashSet::new();
    let mut rows = 0;
    let mut rec = Record::default();
    while csv.next_record(&mut rec)? {
        // The core drops visits of trips that aren't in trips.txt.
        let Some(&trip) = trips.ids.get(rec.get(trip_col).trim()) else {
            continue;
        };
        let line = csv.line();
        let time = |col: usize, name: &'static str| {
            let s = rec.get(col).trim();
            if s.is_empty() {
                Ok(None)
            } else {
                parse_gtfs_time(s).map(Some).ok_or(invalid(F, line, name))
            }
        };
        let arrival = time(arr_col, "arrival_time")?;
        let departure = time(dep_col, "departure_time")?.filter(|&d| Some(d) != arrival);
        let seq: u32 = rec
            .get(seq_col)
            .trim()
            .parse()
            .map_err(|_| invalid(F, line, "stop_sequence"))?;
        let stop_id = rec.get(stop_col).trim();
        let stop = match stops.get(stop_id) {
            Some(&id) => id,
            None => {
                insert_unknown_stop.execute(params![stop_id, sample_key(stop_id)])?;
                let id = tx.last_insert_rowid();
                stops.insert(stop_id.to_owned(), id);
                id
            }
        };
        let dist = if untimed[trip as usize] {
            field(&rec, dist).parse::<f64>().ok()
        } else {
            None
        };
        insert.execute(params![
            trip,
            stop,
            seq,
            arrival,
            departure,
            field(&rec, headsign),
            field(&rec, pickup) == "1",
            field(&rec, drop_off) == "1",
            dist,
        ])?;
        let row = tx.last_insert_rowid();
        rows += 1;
        let range = &mut ranges[trip as usize];
        *range = Some(range.map_or((row, row, 1), |(first, _, n)| (first, row, n + 1)));
        if let Some((Some(route), service)) = trips.by_row[trip as usize] {
            stop_routes.insert((stop, route, service));
        }
    }
    let mut update = tx.prepare("UPDATE trips SET first_row = ?2, last_row = ?3 WHERE id = ?1")?;
    let mut spanned = 0;
    // The most rows of other trips inside one trip's range: one stray row
    // far from the rest would make every look at that trip a long scan.
    let mut most_extra = 0;
    for (trip, range) in ranges.iter().enumerate() {
        if let Some((first, last, n)) = range {
            update.execute(params![trip as i64, first, last])?;
            spanned += last - first + 1;
            most_extra = most_extra.max(last - first + 1 - n);
        }
    }
    let mut insert_route =
        tx.prepare("INSERT INTO stop_routes (stop, route, service_id) VALUES (?1, ?2, ?3)")?;
    for (stop, route, service) in stop_routes {
        insert_route.execute(params![stop, route, trips.services[service]])?;
    }
    Ok(spanned <= 2 * rows && most_extra <= MAX_EXTRA_ROWS)
}

/// The most rows of other trips worth scanning past to find one trip's.
const MAX_EXTRA_ROWS: i64 = 10_000;

fn import_calendars<R: Read + Seek>(
    feed: &mut Feed<'_, '_, R>,
    tx: &Transaction<'_>,
) -> Result<(), Error> {
    let mut found_any = false;
    let mut rec = Record::default();
    if let Some(mut csv) = feed.open("calendar.txt")? {
        const F: &str = "calendar.txt";
        const DAYS: [&str; 7] = [
            "monday",
            "tuesday",
            "wednesday",
            "thursday",
            "friday",
            "saturday",
            "sunday",
        ];
        found_any = true;
        let id_col = csv.require("service_id")?;
        let mut day_cols = [0usize; 7];
        for (col, day) in day_cols.iter_mut().zip(DAYS) {
            *col = csv.require(day)?;
        }
        let start_col = csv.require("start_date")?;
        let end_col = csv.require("end_date")?;
        // A repeated service_id replaces the earlier row, as in the core.
        let mut insert = tx.prepare(
            "INSERT OR REPLACE INTO calendar (service_id, days, start_date, end_date)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        while csv.next_record(&mut rec)? {
            let line = csv.line();
            let mut days = 0u8;
            for (i, (&col, day)) in day_cols.iter().zip(DAYS).enumerate() {
                match rec.get(col).trim() {
                    "0" => {}
                    "1" => days |= 1 << i,
                    _ => return Err(invalid(F, line, day)),
                }
            }
            let start = date_int(F, line, "start_date", rec.get(start_col))?;
            let end = date_int(F, line, "end_date", rec.get(end_col))?;
            if end < start {
                return Err(invalid(F, line, "end_date"));
            }
            insert.execute(params![rec.get(id_col).trim(), days, start, end])?;
        }
    }
    if let Some(mut csv) = feed.open("calendar_dates.txt")? {
        const F: &str = "calendar_dates.txt";
        found_any = true;
        let id_col = csv.require("service_id")?;
        let date_col = csv.require("date")?;
        let type_col = csv.require("exception_type")?;
        let mut insert = tx.prepare(
            "INSERT INTO calendar_dates (service_id, date, exception_type) VALUES (?1, ?2, ?3)",
        )?;
        while csv.next_record(&mut rec)? {
            let line = csv.line();
            let kind: u8 = match rec.get(type_col).trim() {
                "1" => 1,
                "2" => 2,
                _ => return Err(invalid(F, line, "exception_type")),
            };
            insert.execute(params![
                rec.get(id_col).trim(),
                date_int(F, line, "date", rec.get(date_col))?,
                kind,
            ])?;
        }
    }
    if !found_any {
        return Err(Error::Gtfs(CoreError::MissingFile("calendar.txt")));
    }
    Ok(())
}

fn import_frequencies<R: Read + Seek>(
    feed: &mut Feed<'_, '_, R>,
    tx: &Transaction<'_>,
    trips: &Ids,
) -> Result<(), Error> {
    let Some(mut csv) = feed.open("frequencies.txt")? else {
        return Ok(());
    };
    let trip_col = csv.require("trip_id")?;
    let start_col = csv.require("start_time")?;
    let end_col = csv.require("end_time")?;
    let headway_col = csv.require("headway_secs")?;
    let exact_col = csv.column("exact_times");
    let mut insert = tx.prepare(
        "INSERT INTO frequencies (trip, start, end, headway, exact) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    let mut rec = Record::default();
    while csv.next_record(&mut rec)? {
        let Some(&trip) = trips.get(rec.get(trip_col).trim()) else {
            continue;
        };
        // Malformed rows are skipped, as the core skips them.
        let headway = rec
            .get(headway_col)
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|&h| h > 0);
        let start = parse_gtfs_time(rec.get(start_col));
        let end = parse_gtfs_time(rec.get(end_col));
        let (Some(headway), Some(start), Some(end)) = (headway, start, end) else {
            continue;
        };
        if end < start {
            continue;
        }
        insert.execute(params![
            trip,
            start,
            end,
            headway,
            field(&rec, exact_col) == "1"
        ])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FeedDb;
    use crate::testutil::{FILES, db_of, fixture_db, with_stop_times_reordered, zip_of};
    use oba_pocket_core::Error as CoreError;

    fn replace(file: &str, body: &'static str) -> Vec<(&'static str, &'static str)> {
        FILES
            .iter()
            .map(|&(name, old)| (name, if name == file { body } else { old }))
            .collect()
    }

    fn without(file: &str) -> Vec<(&'static str, &'static str)> {
        FILES.iter().copied().filter(|&(n, _)| n != file).collect()
    }

    /// A feed without `direction`: stops on a north–south street, a
    /// terminal served both ways, and a stop that says its own direction.
    fn feed_without_directions() -> Vec<(&'static str, &'static str)> {
        let mut files = replace(
            "stops.txt",
            "stop_id,stop_name,stop_lat,stop_lon,direction\n\
             A,1st & A,47.600,-122.330,\n\
             B,1st & B,47.610,-122.330,\n\
             C,1st & C,47.620,-122.330,\n\
             T,Loop Terminal,47.600,-122.340,\n\
             W,Westbound Only,47.600,-122.350,E\n",
        );
        for (name, body) in &mut files {
            match *name {
                "trips.txt" => {
                    *body = "route_id,service_id,trip_id,trip_headsign\n\
                             100,WK,north,North\n\
                             100,WK,out,Out\n\
                             100,WK,back,Back\n"
                }
                "stop_times.txt" => {
                    *body = "trip_id,arrival_time,departure_time,stop_id,stop_sequence\n\
                             north,10:00:00,10:00:00,A,1\n\
                             north,10:05:00,10:05:00,B,2\n\
                             north,10:10:00,10:10:00,C,3\n\
                             out,10:00:00,10:00:00,A,1\n\
                             out,10:05:00,10:05:00,T,2\n\
                             back,11:00:00,11:00:00,T,1\n\
                             back,11:05:00,11:05:00,A,2\n\
                             back,11:10:00,11:10:00,W,3\n"
                }
                "frequencies.txt" => *body = "trip_id,start_time,end_time,headway_secs\n",
                _ => {}
            }
        }
        files
    }

    #[test]
    fn stops_without_a_direction_get_the_way_their_buses_go() {
        let (_dir, db) = db_of(&feed_without_directions());
        let direction = |id: &str| db.stop(id).unwrap().unwrap().direction;
        // Toward the next stop, and from the last one for a trip's end.
        assert_eq!(direction("B").as_deref(), Some("N"));
        assert_eq!(direction("C").as_deref(), Some("N"));
        // Buses leave it both ways: no one direction.
        assert_eq!(direction("T"), None);
        // The feed's own direction wins.
        assert_eq!(direction("W").as_deref(), Some("E"));
    }

    #[test]
    fn inferred_directions_cross_the_antimeridian_and_skip_unplaced_stops() {
        let mut files = replace(
            "stops.txt",
            "stop_id,stop_name,stop_lat,stop_lon\n\
             A,West of the line,-16.800,179.990\n\
             Z,Nowhere,0,0\n\
             B,East of the line,-16.800,-179.990\n\
             C,Further east,-16.800,-179.970\n",
        );
        for (name, body) in &mut files {
            match *name {
                "trips.txt" => {
                    *body = "route_id,service_id,trip_id,trip_headsign\n\
                             100,WK,east,East\n"
                }
                // U is in no stops.txt row; A and Z share a stop_sequence.
                "stop_times.txt" => {
                    *body = "trip_id,arrival_time,departure_time,stop_id,stop_sequence\n\
                             east,10:00:00,10:00:00,A,1\n\
                             east,10:01:00,10:01:00,Z,1\n\
                             east,10:02:00,10:02:00,U,2\n\
                             east,10:05:00,10:05:00,B,3\n\
                             east,10:10:00,10:10:00,C,4\n"
                }
                "frequencies.txt" => *body = "trip_id,start_time,end_time,headway_secs\n",
                _ => {}
            }
        }
        let (_dir, db) = db_of(&files);
        let direction = |id: &str| db.stop(id).unwrap().unwrap().direction;
        assert_eq!(direction("A").as_deref(), Some("E"));
        assert_eq!(direction("B").as_deref(), Some("E"));
        assert_eq!(direction("C").as_deref(), Some("E"));
    }

    #[test]
    fn records_counts_and_timezone() {
        let (_dir, db) = fixture_db();
        let meta = db.meta();
        assert_eq!(meta.timezone, "America/Los_Angeles");
        // 9999 is in stop_times.txt but not stops.txt: not a stop.
        assert_eq!(
            (meta.stops, meta.routes, meta.trips, meta.stop_times),
            (8, 4, 8, 28)
        );
        assert!(meta.imported_at > 1_700_000_000);
        let b = meta.bounds.unwrap();
        // Served stops only: the station has no stop times.
        assert_eq!((b.min_lat, b.max_lat), (47.5220, 47.7245));
        assert_eq!((b.min_lon, b.max_lon), (-122.3497, -122.2690));
    }

    #[test]
    fn indexes_stop_times_by_trip_only_when_trips_are_scattered() {
        let has_index = |db: &FeedDb| -> bool {
            db.conn
                .query_row(
                    "SELECT count(*) FROM sqlite_schema WHERE name = 'stop_times_by_trip'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap()
                == 1
        };
        assert!(!has_index(&fixture_db().1));
        let scattered = with_stop_times_reordered(|rows| {
            rows.sort_by_key(|r| r.split(',').nth(3).unwrap_or(""));
        });
        assert!(has_index(&db_of(&scattered).1));
    }

    #[test]
    fn keeps_only_what_the_core_reads() {
        let (_dir, db) = fixture_db();
        type Row = (String, Option<u32>, Option<u32>, Option<f64>);
        let rows: Vec<Row> = db
            .conn
            .prepare(
                "SELECT t.trip_id, st.arrival, st.departure, st.dist FROM stop_times st \
                 JOIN trips t ON t.id = st.trip ORDER BY st.rowid",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        // A departure equal to the arrival is left blank.
        assert_eq!(rows[0], ("7-1".into(), Some(14 * 3600), None, None));
        assert_eq!(rows[3].2, Some(14 * 3600 + 23 * 60));
        // Distances only on E-1, the trip with an untimed stop and distances.
        let with_dist: Vec<&str> = rows
            .iter()
            .filter(|r| r.3.is_some())
            .map(|r| r.0.as_str())
            .collect();
        assert_eq!(with_dist, ["E-1"; 4]);
    }

    #[test]
    fn the_source_hash_follows_the_zip_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("feed.sqlite");
        let a = import(zip_of(&FILES), &path, |_| {}).unwrap();
        let b = import(zip_of(&FILES), &path, |_| {}).unwrap();
        assert_eq!(a.source_hash, b.source_hash);
        assert!(!a.source_hash.is_empty());
        let renamed = replace(
            "routes.txt",
            "route_id,route_short_name\n100,7X\n200,E\n300,G\n400,40\n",
        );
        let c = import(zip_of(&renamed), &path, |_| {}).unwrap();
        assert_ne!(a.source_hash, c.source_hash);
    }

    #[test]
    fn reports_progress_through_every_byte_then_indexing() {
        let dir = tempfile::tempdir().unwrap();
        let mut seen = Vec::new();
        import(zip_of(&FILES), &dir.path().join("f.sqlite"), |p| {
            seen.push(p)
        })
        .unwrap();
        // stop_times.txt is read twice.
        let total: u64 = FILES
            .iter()
            .filter(|(n, _)| *n != "feed_info.txt")
            .map(|(n, b)| b.len() as u64 * if *n == "stop_times.txt" { 2 } else { 1 })
            .sum();
        assert!(seen.iter().all(|p| p.total_bytes == total), "{seen:?}");
        assert!(seen.windows(2).all(|w| w[0].bytes_read <= w[1].bytes_read));
        assert!(seen.iter().any(|p| p.stage
            == ImportStage::Reading {
                file: "stop_times.txt"
            }));
        let last = seen.last().unwrap();
        assert_eq!(last.stage, ImportStage::Indexing);
        assert_eq!(last.bytes_read, total);
        assert_eq!(last.fraction(), 1.0);
    }

    #[test]
    fn files_inside_one_folder_are_found() {
        let nested: Vec<(String, &str)> = FILES
            .iter()
            .map(|&(n, b)| (format!("feed/{n}"), b))
            .collect();
        let nested: Vec<(&str, &str)> = nested.iter().map(|(n, b)| (n.as_str(), *b)).collect();
        let dir = tempfile::tempdir().unwrap();
        let meta = import(zip_of(&nested), &dir.path().join("f.sqlite"), |_| {}).unwrap();
        assert_eq!(meta.stops, 8);
    }

    #[test]
    fn prefers_files_at_the_root_and_looks_only_one_folder_deep() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.sqlite");
        let mut files = vec![("old/stops.txt", "stop_id,stop_name\nX,Old\n")];
        files.extend(FILES);
        assert_eq!(import(zip_of(&files), &path, |_| {}).unwrap().stops, 8);

        let mut deep: Vec<(&str, &str)> = without("stops.txt");
        deep.push(("a/b/stops.txt", "stop_id,stop_name\nX,Deep\n"));
        assert!(matches!(
            import(zip_of(&deep), &path, |_| {}),
            Err(Error::Gtfs(CoreError::MissingFile("stops.txt")))
        ));
    }

    #[test]
    fn every_file_comes_from_the_same_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = import(zip_of(&FILES), &dir.path().join("root.sqlite"), |_| {}).unwrap();
        let stops = FILES.iter().find(|(n, _)| *n == "stops.txt").unwrap().1;
        let mut files: Vec<(String, &str)> = vec![
            ("a/stops.txt".into(), stops),
            ("b/stops.txt".into(), stops),
            (
                "b/trips.txt".into(),
                "route_id,service_id,trip_id\n100,WK,ZZZ\n",
            ),
        ];
        files.extend(
            FILES
                .iter()
                .filter(|(n, _)| *n != "stops.txt")
                .map(|&(n, b)| (format!("a/{n}"), b)),
        );
        let files: Vec<(&str, &str)> = files.iter().map(|(n, b)| (n.as_str(), *b)).collect();
        let meta = import(zip_of(&files), &dir.path().join("f.sqlite"), |_| {}).unwrap();
        assert_eq!(meta.trips, root.trips);
    }

    #[test]
    fn a_failed_import_keeps_the_previous_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("feed.sqlite");
        let first = import(zip_of(&FILES), &path, |_| {}).unwrap();

        let not_a_zip = std::io::Cursor::new(b"<html>503</html>".to_vec());
        assert!(matches!(
            import(not_a_zip, &path, |_| {}),
            Err(Error::Zip(_))
        ));
        let bad_time = replace(
            "stop_times.txt",
            "trip_id,arrival_time,departure_time,stop_id,stop_sequence\n7-1,2pm,2pm,1000,1\n",
        );
        assert!(matches!(
            import(zip_of(&bad_time), &path, |_| {}),
            Err(Error::Gtfs(CoreError::InvalidField {
                file: "stop_times.txt",
                line: 2,
                column: "arrival_time"
            }))
        ));

        let db = FeedDb::open(&path).unwrap();
        assert_eq!(db.meta(), &FeedDb::open(&path).unwrap().meta().clone());
        assert_eq!(db.meta().source_hash, first.source_hash);
        // Nothing left behind but the database.
        let files: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(files.len(), 1, "{files:?}");
    }

    #[test]
    fn requires_the_files_and_columns_the_core_does() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("feed.sqlite");
        let err = |files: &[(&str, &str)]| import(zip_of(files), &path, |_| {}).unwrap_err();
        assert!(matches!(
            err(&without("stop_times.txt")),
            Error::Gtfs(CoreError::MissingFile("stop_times.txt"))
        ));
        let no_calendars: Vec<_> = without("calendar.txt")
            .into_iter()
            .filter(|(n, _)| *n != "calendar_dates.txt")
            .collect();
        assert!(matches!(
            err(&no_calendars),
            Error::Gtfs(CoreError::MissingFile("calendar.txt"))
        ));
        assert!(matches!(
            err(&replace("stops.txt", "stop_name\nNowhere\n")),
            Error::Gtfs(CoreError::MissingColumn {
                file: "stops.txt",
                column: "stop_id"
            })
        ));
        assert!(matches!(
            err(&replace(
                "agency.txt",
                "agency_timezone\nMars/Olympus_Mons\n"
            )),
            Error::Gtfs(CoreError::UnknownTimezone(_))
        ));
        assert!(matches!(
            err(&replace(
                "agency.txt",
                "agency_timezone\nAmerica/Los_Angeles\nAmerica/New_York\n"
            )),
            Error::Gtfs(CoreError::MixedTimezones(first, other))
                if first == "America/Los_Angeles" && other == "America/New_York"
        ));
        assert!(matches!(
            err(&replace(
                "stops.txt",
                "stop_id,stop_name\n1000,First\n1000,Second\n"
            )),
            Error::Gtfs(CoreError::DuplicateStop(id)) if id == "1000"
        ));
        assert!(matches!(
            err(&replace(
                "calendar.txt",
                "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\n\
                 WK,2,1,1,1,1,0,0,20260101,20261231\n"
            )),
            Error::Gtfs(CoreError::InvalidField {
                file: "calendar.txt",
                line: 2,
                column: "monday"
            })
        ));
        assert!(matches!(
            err(&replace(
                "calendar.txt",
                "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\n\
                 WK,1,1,1,1,1,0,0,20261231,20260101\n"
            )),
            Error::Gtfs(CoreError::InvalidField {
                file: "calendar.txt",
                line: 2,
                column: "end_date"
            })
        ));
        assert!(!path.exists());
    }

    #[test]
    fn calendar_dates_alone_are_enough() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("feed.sqlite");
        assert!(import(zip_of(&without("calendar.txt")), &path, |_| {}).is_ok());
    }

    #[test]
    fn opening_something_else_fails_clearly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("other.sqlite");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE t (x)")
            .unwrap();
        assert!(matches!(FeedDb::open(&path), Err(Error::NotAFeedDb)));
        let junk = dir.path().join("junk.sqlite");
        std::fs::write(&junk, vec![b'x'; 4096]).unwrap();
        assert!(matches!(FeedDb::open(&junk), Err(Error::NotAFeedDb)));
        assert!(matches!(
            FeedDb::open(&dir.path().join("missing.sqlite")),
            Err(Error::Sqlite(_))
        ));
    }
}
