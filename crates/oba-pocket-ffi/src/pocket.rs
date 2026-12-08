//! [`Pocket`]: the app's one object, owning its data.
//!
//! The data lives in two directories, which may be the same one. The
//! shared directory (on iOS, in the App Group container the widget reads)
//! holds only finished files, each replaced whole by a rename, and is never
//! locked:
//!
//! - `feed-<id>.sqlite`: the imported feed (`oba-pocket-db`), for the map,
//!   search, and arrivals. Opened immutable, so reading takes no locks.
//!   Each setup imports to a new one; earlier versions used `feed.sqlite`.
//! - `state.json`: the feed links, setup's real-time check, and which
//!   database is theirs. Written once setup succeeds: with the database, it
//!   means the app is set up. Saving it switches to a new schedule, whose
//!   predecessor is then deleted.
//!
//! The work directory (the app's own) holds setup's files:
//!
//! - `schedule.zip.part`: the schedule while it downloads; deleted once
//!   imported.
//! - `feed-<id>.sqlite.importing`: the database while it's built; renamed
//!   to `feed-<id>.sqlite` once complete, then moved into the shared
//!   directory.
//! - `setup.lock`: locked for the whole of a setup, so a `Pocket` opening
//!   the directory leaves its files alone. iOS kills a suspended app that
//!   holds a lock in a shared container, hence keeping it here.
//!
//! A [`Pocket::reader`] (the widget) opens only the shared directory and
//! never writes to it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use oba_pocket_core::alerts::Place;
use oba_pocket_core::arrivals::Query;
use oba_pocket_core::{Index, Realtime, StopFilter};
use oba_pocket_db::{Bounds, FeedDb, StopLabel};

use crate::config::{FeedKey, KeyPlacement};
use crate::config::{NoState, State, is_db_file};
use crate::net::{self, Source, Validators};
use crate::provider::RealtimeFeeds;
use crate::secret::SecretStore;
use crate::view::{AlertItem, ArrivalItem, StopArrivals, StopList, StopSummary};
use crate::{FeedConfig, Header, PocketError, RealtimeCheck, RealtimeStatus, realtime, setup};

/// The Service Alerts feed, if it downloaded, and the cache generation its
/// link was read in.
type AlertsFeed = Option<(Arc<[u8]>, u64)>;

/// A Service Alerts feed that could be read, the cache generation it was
/// fetched in, and when.
type LastAlerts = (u64, Instant, Arc<[u8]>);

/// How long a board waits for Service Alerts once it has everything else.
/// Longer than a working feed takes; far less than a stalled one's time
/// limit, which the arrivals shouldn't wait out.
const WAIT_FOR_ALERTS: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 3 });

/// The wait when the last board's alerts were late: long enough for a feed
/// that's cached by now, not for the stalled download to be waited on again.
const WAIT_FOR_LATE_ALERTS: Duration = Duration::from_millis(100);

/// How long the last readable Service Alerts feed stands in for one that
/// can't be fetched.
const KEEP_LAST_ALERTS_FOR: Duration = Duration::from_secs(30 * 60);

const DOWNLOAD_FILE: &str = "schedule.zip.part";
/// What `oba_pocket_db::import` adds to a database's name while building
/// it.
const IMPORTING: &str = ".importing";
const LOCK_FILE: &str = "setup.lock";
/// Where `move_file` copies a schedule database into the shared directory
/// when it can't rename it there (a different volume).
const COPYING_FILE: &str = "feed.sqlite.copying";

/// Where setup's schedule comes from.
enum Schedule {
    /// A zip to import: the link's file, or a download (deleted once
    /// imported), with what identifies the download.
    Zip {
        path: PathBuf,
        downloaded: bool,
        validators: Validators,
    },
    /// The server said the installed schedule hasn't changed.
    Unchanged {
        validators: Validators,
        db: Box<FeedDb>,
        /// Its file's name.
        name: String,
    },
}

/// Told how setup is going. Called on the thread running `setup`.
#[uniffi::export(with_foreign)]
pub trait SetupListener: Send + Sync {
    fn on_progress(&self, progress: SetupProgress);
}

/// One step of setup ("Building your map").
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum SetupProgress {
    /// Downloading the schedule: `bytes` so far, of `total_bytes` if the
    /// server said.
    Downloading {
        bytes: u64,
        total_bytes: Option<u64>,
    },
    /// Building the stop map: `fraction` from 0.0 to 1.0.
    Building { fraction: f64 },
    /// The stop map is built, with this many stops.
    Built { stops: u64 },
    /// Checking the real-time feed.
    CheckingRealtime,
    /// The real-time check is done.
    RealtimeChecked { status: RealtimeStatus },
}

/// Whether the app is set up, as [`Pocket::setup_state`] says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SetupState {
    /// Set up: the map and arrivals are ready.
    Ready,
    /// Never set up, or started over.
    NotSetUp,
    /// Set up, but the links or the schedule can't be read yet (the phone
    /// not yet unlocked since a restart): try again soon.
    Unreadable,
    /// The links and the schedule don't match (a schedule from an older
    /// version, or a crash between saving the two): not set up until the
    /// app sets up again.
    Mismatched,
}

impl From<NoState> for SetupState {
    fn from(why: NoState) -> Self {
        match why {
            NoState::Missing => SetupState::NotSetUp,
            NoState::Unreadable => SetupState::Unreadable,
            NoState::Mismatched => SetupState::Mismatched,
        }
    }
}

/// Settings' feed status.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FeedStatus {
    pub config: FeedConfig,
    /// The agency, as it names itself: `Metro Transit`.
    pub agency_name: Option<String>,
    /// The agency's timezone, e.g. `America/Los_Angeles`: show times in it.
    pub timezone: String,
    /// Unix time the schedule was last imported ("Schedule updated").
    pub imported_at: i64,
    /// The schedule's last day of service, as `YYYYMMDD` (`20261231`), if
    /// it says. After it the schedule has no trips: update it.
    pub last_service_date: Option<i64>,
    pub stop_count: u64,
    pub route_count: u64,
    /// Bytes used by the data directory ("Storage used").
    pub storage_bytes: u64,
    /// The last real-time fetch: the latest since launch, else setup's.
    pub last_realtime: Option<RealtimeCheck>,
}

/// Where the map starts: the area the agency's stops cover.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct MapRegion {
    pub center_lat: f64,
    pub center_lon: f64,
    /// Degrees of latitude the stops span.
    pub lat_span: f64,
    /// Degrees of longitude the stops span.
    pub lon_span: f64,
}

/// OneBusAway Pocket's data: the stop map, arrivals, and setup.
///
/// Thread-safe: share one per data directory. Every method blocks (on disk
/// or network) and should run off the main thread. Queries can run while
/// `setup` updates the schedule: they read the previous schedule until the
/// new one is ready.
#[derive(Debug, uniffi::Object)]
pub struct Pocket {
    /// Setup's files: the download, the database while it's built, the lock.
    work: PathBuf,
    /// The finished database and the links: what a reader opens.
    shared: PathBuf,
    /// False for a [`reader`](Self::reader): never writes, never locks.
    writable: bool,
    db: Mutex<Option<FeedDb>>,
    state: Mutex<Option<State>>,
    /// The links' file (`state.json`), as last found not to match its
    /// schedule. Locked after `db` and `state`.
    mismatched: Mutex<Option<Vec<u8>>>,
    /// Held for the whole of `setup` and `reset`: one at a time.
    setup_lock: Mutex<()>,
    /// Counts calls to `cancel_setup`: a setup stops once it changes from
    /// what it was when that setup was called.
    cancels: AtomicU64,
    realtime: realtime::Cache,
    /// The Service Alerts feed. Put or cleared whenever `realtime` is, under
    /// the same locks, so the two caches' generations move together.
    alerts: Arc<realtime::Cache>,
    /// The rider's languages, most wanted first, for alerts.
    languages: Mutex<Vec<String>>,
    /// The last Service Alerts feed that could be read, the alerts cache's
    /// generation it was fetched in, and when: shown while a later fetch
    /// fails or is slow, so a closed stop's notice doesn't come and go.
    last_alerts: Mutex<Option<LastAlerts>>,
    /// The last board gave up waiting for Service Alerts: the next doesn't
    /// wait long again for the same stalled download.
    alerts_late: AtomicBool,
    /// Where the headers' values are kept, if not in `state.json`.
    secrets: Option<Arc<dyn SecretStore>>,
}

/// Locks `m`, carrying on if another thread panicked holding it: every
/// value behind these locks is valid between statements.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Fetches `config`'s Trip Updates, if it has any: the fetch, to cache for
/// the next board, and how it went.
fn check_trip_updates(
    config: &FeedConfig,
) -> (Option<(String, Instant, realtime::Fetched)>, RealtimeStatus) {
    let check = config.trip_updates_url.as_ref().map(|link| {
        let fetched = realtime::fetch(link, &config.realtime_access(link)).and_then(|bytes| {
            realtime::validate(&bytes)?;
            Ok(bytes)
        });
        (link.clone(), Instant::now(), fetched)
    });
    let status = match &check {
        None => RealtimeStatus::NotConfigured,
        Some((_, _, fetched)) => realtime::status(fetched),
    };
    (check, status)
}

/// `config` as it's used: a blank optional link (an empty text field) is
/// none, and so is a header row or key left empty, or a key with no
/// real-time feed to send it to.
fn tidied(config: FeedConfig) -> FeedConfig {
    let blank_is_none = |link: Option<String>| link.filter(|l| !l.trim().is_empty());
    let trip_updates_url = blank_is_none(config.trip_updates_url);
    let alerts_url = blank_is_none(config.alerts_url);
    let has_realtime = trip_updates_url.is_some() || alerts_url.is_some();
    FeedConfig {
        headers: config
            .headers
            .into_iter()
            .filter(|h| !(h.name.trim().is_empty() && h.value.trim().is_empty()))
            .collect(),
        realtime_key: config
            .realtime_key
            .filter(|k| !(k.name.trim().is_empty() && k.value.trim().is_empty()))
            .filter(|_| has_realtime),
        trip_updates_url,
        alerts_url,
        ..config
    }
}

/// Fails if `config`'s real-time links aren't links, or its real-time key
/// can't be sent.
fn check_realtime(config: &FeedConfig) -> Result<(), PocketError> {
    for link in [&config.trip_updates_url, &config.alerts_url]
        .into_iter()
        .flatten()
    {
        Source::parse(link)?;
    }
    check_key(config.realtime_key.as_ref())
}

/// Fails with [`PocketError::InvalidHeader`] for a real-time key that
/// can't be sent: one without a name or a value, or, as a header, one HTTP
/// can't carry.
fn check_key(key: Option<&FeedKey>) -> Result<(), PocketError> {
    let Some(key) = key else { return Ok(()) };
    if key.name.trim().is_empty() || key.value.trim().is_empty() {
        return Err(PocketError::InvalidHeader {
            name: key.name.clone(),
        });
    }
    match key.placement {
        KeyPlacement::Header => net::check_headers(&[Header {
            name: key.name.clone(),
            value: key.value.clone(),
        }]),
        // Encoded into the link, whatever it is.
        KeyPlacement::Query => Ok(()),
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[uniffi::export]
impl Pocket {
    /// Opens the app's data in `data_dir` (a directory of its own, created
    /// if missing), picking up a previous setup. The same as
    /// [`with_directories`](Self::with_directories) with one directory for
    /// both.
    #[uniffi::constructor]
    pub fn new(data_dir: String) -> Result<Arc<Pocket>, PocketError> {
        Self::with_directories(data_dir.clone(), data_dir, None)
    }

    /// Opens the app's data, picking up a previous setup: setup works in
    /// `work_dir` (the app's own), and the finished schedule and links go
    /// in `shared_dir` (an App Group container, for the widget's
    /// [`reader`](Self::reader)). Each is a directory of its own, created if
    /// missing. With `secrets`, the feed headers' values (API keys) are kept
    /// there instead of in `shared_dir`'s `state.json`, and any saved there
    /// by an older version move into it; the reader needs the same store.
    #[uniffi::constructor(default(secrets))]
    pub fn with_directories(
        work_dir: String,
        shared_dir: String,
        secrets: Option<Arc<dyn SecretStore>>,
    ) -> Result<Arc<Pocket>, PocketError> {
        let (work, mut shared) = (PathBuf::from(work_dir), PathBuf::from(shared_dir));
        std::fs::create_dir_all(&work)?;
        std::fs::create_dir_all(&shared)?;
        // One directory spelled two ways (a symlink, `..`) is one directory:
        // otherwise its installed schedule would count as setup's leftover.
        if work != shared
            && let (Ok(a), Ok(b)) = (work.canonicalize(), shared.canonicalize())
            && a == b
        {
            shared = work.clone();
        }
        // Left by a setup the app was killed during: only taking up space.
        // Skipped while a setup (in this process or another) holds the lock:
        // these are its files.
        // The lock is held until they're gone, so a setup can't start
        // between the check and the deletion.
        if let Ok(file) = lock_file(&work)
            && file.try_lock().is_ok()
        {
            // Schedules the links don't name (left by a setup whose links
            // couldn't be saved) only if the links could be read.
            let state = State::load(&shared, secrets.as_deref());
            let keep = match state.as_ref().map(State::db_file) {
                Some(Some(name)) => Keep::Only(name),
                Some(None) | None => Keep::All,
            };
            // The links' temp file too: only setup saves them.
            for leftover in leftovers(&work, &shared, keep)
                .into_iter()
                .chain([State::tmp_path(&shared)])
            {
                let _ = std::fs::remove_file(leftover);
            }
            drop(file);
        }
        Ok(Self::open(work, shared, true, secrets))
    }

    /// Opens the schedule in `shared_dir` to read, as the widget does,
    /// while the app's [`with_directories`](Self::with_directories) may be
    /// updating it. Never writes there, creates nothing, and takes no
    /// locks; [`setup`](Self::setup) and [`reset`](Self::reset) fail with
    /// [`PocketError::Storage`]. It keeps reading the schedule it opened:
    /// open a new one to see an update. `secrets` is the app's.
    #[uniffi::constructor(default(secrets))]
    pub fn reader(
        shared_dir: String,
        secrets: Option<Arc<dyn SecretStore>>,
    ) -> Result<Arc<Pocket>, PocketError> {
        let shared = PathBuf::from(shared_dir);
        Ok(Self::open(shared.clone(), shared, false, secrets))
    }

    /// True once setup has succeeded: the map and arrivals are ready.
    pub fn is_set_up(&self) -> bool {
        self.setup_state() == SetupState::Ready
    }

    /// Whether setup has succeeded, and if not, whether that may pass.
    pub fn setup_state(&self) -> SetupState {
        self.open_if_closed(&mut lock(&self.db))
    }

    /// The feed links last set up, even if the schedule must be built again
    /// (after an app update changed its format, say).
    pub fn saved_config(&self) -> Option<FeedConfig> {
        let mut state = lock(&self.state);
        self.reload_state(&mut state);
        state.as_ref().map(|s| s.config.clone())
    }

    /// Sets up `config`'s agency: downloads the schedule, builds the stop
    /// map, and checks real-time, telling `listener` how it's going. Also
    /// how to update the schedule ("Update Now"), with the saved config.
    ///
    /// Blocks until done; one setup runs at a time (a second call waits).
    /// [`cancel_setup`](Self::cancel_setup) stops it with
    /// [`PocketError::Canceled`]. A failed or canceled setup, or one the
    /// app is killed during before the new links are saved, leaves the
    /// previous agency and schedule as they were, with one exception: with
    /// a secret store, if the app is killed in the moment between the new
    /// keys being stored and the new links being saved, the previous links
    /// no longer find their keys, and the next launch isn't set up.
    pub fn setup(
        &self,
        config: FeedConfig,
        listener: Arc<dyn SetupListener>,
    ) -> Result<FeedStatus, PocketError> {
        // Read before waiting for another setup, so a cancel made while
        // this one waits stops it too.
        let cancels = self.cancels.load(Ordering::SeqCst);
        let canceled = || self.cancels.load(Ordering::SeqCst) != cancels;
        let _one_at_a_time = lock(&self.setup_lock);
        // Canceled while waiting: don't start a download that can't be
        // interrupted until the server answers.
        if canceled() {
            return Err(PocketError::Canceled);
        }
        let config = tidied(config);
        let source = Source::parse(&config.static_url)?;
        net::check_headers(&config.headers)?;
        check_realtime(&config)?;
        self.check_writable()?;
        std::fs::create_dir_all(&self.work)?;
        std::fs::create_dir_all(&self.shared)?;
        // Held until setup returns: keeps another process's `Pocket::new`
        // from deleting this setup's download and database as leftovers.
        let setup_file = lock_file(&self.work)?;
        // Polled, so a cancel stops a setup waiting for another process's.
        loop {
            match setup_file.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if canceled() => {
                    return Err(PocketError::Canceled);
                }
                Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(setup::CANCEL_POLL),
                Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
            }
        }

        // The schedule now in use, kept until the new one's links are saved.
        let previous = {
            let mut state = lock(&self.state);
            self.reload_state(&mut state);
            state.as_ref().and_then(|s| s.db_file().map(str::to_owned))
        };
        let schedule = match source {
            Source::File(path) => {
                let size = std::fs::metadata(&path)
                    .map_err(|e| PocketError::Storage {
                        detail: format!("{}: {e}", path.display()),
                    })?
                    .len();
                listener.on_progress(SetupProgress::Downloading {
                    bytes: size,
                    total_bytes: Some(size),
                });
                Schedule::Zip {
                    path,
                    downloaded: false,
                    validators: Validators::default(),
                }
            }
            Source::Http(_) => {
                // Update Now: ask the server whether the schedule changed
                // since it was downloaded.
                let saved = self.saved_schedule(&config.static_url);
                let conditional = saved
                    .as_ref()
                    .map(|(validators, ..)| validators.conditional_headers())
                    .unwrap_or_default()
                    .into_iter()
                    // A header the feed itself sets (its own If-None-Match)
                    // wins, rather than being sent twice.
                    .filter(|c| {
                        !config
                            .headers
                            .iter()
                            .any(|h| h.name.eq_ignore_ascii_case(&c.name))
                    })
                    .collect::<Vec<_>>();
                match (
                    setup::open(&source, &config.headers, &conditional, &canceled),
                    saved,
                ) {
                    (
                        Err(PocketError::ServerError { status: 304 }),
                        Some((validators, db, name)),
                    ) => {
                        // Canceled while the server answered: stop, as a
                        // download would have.
                        if canceled() {
                            return Err(PocketError::Canceled);
                        }
                        Schedule::Unchanged {
                            validators,
                            db: Box::new(db),
                            name,
                        }
                    }
                    (body, saved) => {
                        // Not held open through the download.
                        drop(saved);
                        let body = body?;
                        let validators = body.validators.clone();
                        let path = self.work.join(DOWNLOAD_FILE);
                        setup::download(body, &path, &canceled, |bytes, total_bytes| {
                            listener.on_progress(SetupProgress::Downloading { bytes, total_bytes });
                        })?;
                        Schedule::Zip {
                            path,
                            downloaded: true,
                            validators,
                        }
                    }
                }
            }
        };
        let (db, schedule_validators, db_file) = match schedule {
            Schedule::Zip {
                path,
                downloaded,
                validators,
            } => {
                // Built in the work directory under a name of its own, then
                // moved whole into the shared one, beside the schedule in use.
                let name = new_db_file(&self.work, &self.shared);
                let built = self.work.join(&name);
                let installed = self.shared.join(&name);
                let imported = setup::import(&path, &built, &canceled, |fraction| {
                    listener.on_progress(SetupProgress::Building { fraction });
                });
                if downloaded {
                    let _ = std::fs::remove_file(&path);
                }
                // A database built but then unreadable is in place under
                // its new name: nothing will use it.
                if imported.is_err() {
                    let _ = std::fs::remove_file(&built);
                }
                imported?;
                if built != installed {
                    move_file(&built, &installed)?;
                }
                let db = FeedDb::open(&installed).inspect_err(|_| {
                    let _ = std::fs::remove_file(&installed);
                })?;
                (db, validators, name)
            }
            Schedule::Unchanged {
                validators,
                db,
                name,
            } => (*db, validators, name),
        };
        listener.on_progress(SetupProgress::Built {
            stops: db.meta().stops,
        });
        // Saving the new links switches to the new schedule: until then the
        // previous links and schedule stay in use, on disk and in memory
        // (swapped below). Saved before the real-time check (up to 20 s), so
        // an app killed during it relaunches with the new agency. From here,
        // setup finishes even if canceled.
        let source_hash = Some(db.meta().source_hash.clone());
        let mut state = State {
            config,
            last_realtime: None,
            source_hash,
            secret_headers: false,
            schedule_validators,
            db_file: Some(db_file.clone()),
        };
        let saved = state.save(&self.shared, self.secrets.as_deref());
        if let Err(e) = saved {
            if previous.as_deref() != Some(db_file.as_str()) {
                drop(db);
                let _ = std::fs::remove_file(self.shared.join(&db_file));
            }
            return Err(e);
        }

        listener.on_progress(SetupProgress::CheckingRealtime);
        // The first arrivals after setup use this fetch.
        let (check, status) = check_trip_updates(&state.config);
        listener.on_progress(SetupProgress::RealtimeChecked {
            status: status.clone(),
        });
        state.last_realtime = Some(RealtimeCheck {
            checked_at: unix_now(),
            status,
        });
        // The new links are already saved; failing to add the real-time
        // check to them mustn't leave the previous schedule in memory and
        // the new one on disk.
        let _ = state.save(&self.shared, self.secrets.as_deref());
        {
            let mut db_slot = lock(&self.db);
            let mut state_slot = lock(&self.state);
            *db_slot = Some(db);
            *state_slot = Some(state);
            // With the new links, under their lock: a board fetch begun on
            // the previous ones (shown during setup's last step) is then of
            // an older generation, so it can't replace this or be recorded.
            match check {
                Some((link, at, fetched)) => self.realtime.put(&link, at, fetched),
                None => self.realtime.clear(),
            }
            self.alerts.clear();
        }
        // The previous schedule, no longer in use here. A widget reading it
        // keeps its open copy; one opening it now reads the new links.
        if let Some(previous) = previous.filter(|p| *p != db_file) {
            let _ = std::fs::remove_file(self.shared.join(previous));
        }
        self.feed_status()
    }

    /// Gives the agency already set up these real-time feeds (or none) in
    /// place of its own, keeping its schedule: nothing is downloaded but
    /// Trip Updates, once, to say whether they work (`last_realtime` of
    /// what's returned). The feeds are saved either way, as setup saves
    /// them, so a key the server refuses is there to correct.
    ///
    /// Blocks until checked (up to 20 s), waiting for any setup running.
    /// Fails, changing nothing, with [`PocketError::NotSetUp`], or for a
    /// link or key that can't be used.
    pub fn set_realtime(&self, feeds: RealtimeFeeds) -> Result<FeedStatus, PocketError> {
        self.check_writable()?;
        let _one_at_a_time = lock(&self.setup_lock);
        let mut state = {
            let mut state = lock(&self.state);
            self.reload_state(&mut state);
            state.clone().ok_or(PocketError::NotSetUp)?
        };
        state.config = tidied(FeedConfig {
            trip_updates_url: feeds.trip_updates_url,
            alerts_url: feeds.alerts_url,
            realtime_key: feeds.key,
            ..state.config
        });
        check_realtime(&state.config)?;
        state.last_realtime = None;
        state.save(&self.shared, self.secrets.as_deref())?;
        let (check, status) = check_trip_updates(&state.config);
        state.last_realtime = Some(RealtimeCheck {
            checked_at: unix_now(),
            status,
        });
        // As in setup: the feeds are saved; failing to add the check to
        // them mustn't leave the previous ones in memory.
        let _ = state.save(&self.shared, self.secrets.as_deref());
        {
            let mut state_slot = lock(&self.state);
            *state_slot = Some(state);
            // Under the links' lock, as in setup, so a board fetch begun
            // on the previous feeds is of an older generation.
            match check {
                Some((link, at, fetched)) => self.realtime.put(&link, at, fetched),
                None => self.realtime.clear(),
            }
            self.alerts.clear();
        }
        self.feed_status()
    }

    /// Stops every setup running or waiting to run (each returns
    /// [`PocketError::Canceled`]); setups called afterwards run as usual.
    /// A setup already past building the map finishes.
    pub fn cancel_setup(&self) {
        self.cancels.fetch_add(1, Ordering::SeqCst);
    }

    /// The agency and schedule, for Settings.
    pub fn feed_status(&self) -> Result<FeedStatus, PocketError> {
        let State {
            config,
            last_realtime,
            ..
        } = {
            let mut state = lock(&self.state);
            self.reload_state(&mut state);
            state.clone().ok_or(PocketError::NotSetUp)?
        };
        // The name is only a label: failing to read it mustn't fail setup,
        // which returns this once the new schedule is saved.
        let (meta, agency_name, last_service_date) = self.with_db(|db| {
            Ok((
                db.meta().clone(),
                db.agency_name().unwrap_or(None),
                db.last_service_date().unwrap_or(None),
            ))
        })?;
        Ok(FeedStatus {
            config,
            agency_name,
            timezone: meta.timezone,
            imported_at: meta.imported_at,
            last_service_date,
            stop_count: meta.stops,
            route_count: meta.routes,
            storage_bytes: if self.work == self.shared {
                dir_size(&self.shared)
            } else {
                dir_size(&self.shared) + dir_size(&self.work)
            },
            last_realtime,
        })
    }

    /// Where to start the map, or `None` if no stop has coordinates.
    pub fn map_region(&self) -> Result<Option<MapRegion>, PocketError> {
        self.with_db(|db| {
            Ok(db.meta().bounds.map(|b| MapRegion {
                center_lat: (b.min_lat + b.max_lat) / 2.0,
                center_lon: (b.min_lon + b.max_lon) / 2.0,
                lat_span: b.max_lat - b.min_lat,
                lon_span: b.max_lon - b.min_lon,
            }))
        })
    }

    /// Up to `max_count` stops in the map's viewport. When more are in it,
    /// a stable sample spread across it is returned (so panning doesn't
    /// reshuffle pins) and `limit_exceeded` is set.
    pub fn stops_in_bounds(
        &self,
        min_lat: f64,
        max_lat: f64,
        min_lon: f64,
        max_lon: f64,
        max_count: u32,
    ) -> Result<StopList, PocketError> {
        let bounds = Bounds {
            min_lat,
            max_lat,
            min_lon,
            max_lon,
        };
        let found = self.with_db(|db| Ok(db.stops_in_bounds(bounds, max_count as usize)?))?;
        Ok(StopList {
            stops: found.stops.into_iter().map(Into::into).collect(),
            limit_exceeded: found.limit_exceeded,
        })
    }

    /// Stops whose name contains `query`, or whose number starts with it:
    /// exact numbers first. At most `limit`.
    pub fn search_stops(&self, query: String, limit: u32) -> Result<StopList, PocketError> {
        let limit = limit as usize;
        // One more than asked, to know whether there are more.
        let mut stops = self.with_db(|db| Ok(db.search_stops(&query, limit.saturating_add(1))?))?;
        let limit_exceeded = stops.len() > limit;
        stops.truncate(limit);
        Ok(StopList {
            stops: stops.into_iter().map(Into::into).collect(),
            limit_exceeded,
        })
    }

    /// One stop, or `None` if it's not in the schedule (any more).
    pub fn stop(&self, stop_id: String) -> Result<Option<StopSummary>, PocketError> {
        Ok(self.with_db(|db| Ok(db.stop(&stop_id)?))?.map(Into::into))
    }

    /// The buses at `stop_id` from 5 minutes before `now_unix` (as
    /// OneBusAway shows buses that just left) to `window_minutes` after, soonest first, with real-time
    /// predictions when the feed has them. A real-time failure never fails
    /// this: the times fall back to the schedule and `realtime` says why.
    pub fn arrivals(
        &self,
        stop_id: String,
        now_unix: i64,
        window_minutes: u32,
    ) -> Result<StopArrivals, PocketError> {
        // Before the schedule: see `boards`.
        let generations = self.generations();
        let (index, stop) = self.with_db(|db| {
            let index = db.index_for_stop(&stop_id)?;
            let label = db.stop_label(&stop_id)?.unwrap_or_default();
            Ok((index, BoardStop::new(db, stop_id, label)))
        })?;
        let mut boards = self.boards(generations, &index, &[stop], now_unix, window_minutes);
        Ok(boards.remove(0))
    }

    /// [`arrivals`](Self::arrivals) for several stops (My Stops, the
    /// widget), fetching real-time once. Stops no longer in the schedule
    /// are left out.
    pub fn arrivals_for_stops(
        &self,
        stop_ids: Vec<String>,
        now_unix: i64,
        window_minutes: u32,
    ) -> Result<Vec<StopArrivals>, PocketError> {
        // Before the schedule: see `boards`.
        let generations = self.generations();
        // One index for every stop still in the schedule, each once.
        let mut known: Vec<BoardStop> = Vec::new();
        let index = self.with_db(|db| {
            for id in stop_ids {
                if known.iter().any(|k| k.id == id) {
                    continue;
                }
                if let Some(label) = db.stop_label(&id)? {
                    known.push(BoardStop::new(db, id, label));
                }
            }
            let filters: Vec<StopFilter> = known
                .iter()
                .map(|stop| StopFilter {
                    stop_id: stop.id.clone(),
                    routes: Vec::new(),
                    title: None,
                })
                .collect();
            Ok((!filters.is_empty())
                .then(|| db.index_for_stops(&filters))
                .transpose()?)
        })?;
        Ok(match index {
            Some(index) => self.boards(generations, &index, &known, now_unix, window_minutes),
            None => Vec::new(),
        })
    }

    /// The rider's languages as BCP-47 codes (`es-MX`, `en`), most wanted
    /// first: service alerts show in the first one the agency wrote them
    /// in. Call at launch, and when the phone's languages change.
    pub fn set_languages(&self, languages: Vec<String>) {
        *lock(&self.languages) = languages;
    }

    /// Deletes everything (Change Agency): cancels any setup, then deletes
    /// the schedule, the links, and setup's files. Afterwards the app isn't
    /// set up. The directories stay, as does anything else in them (another
    /// process's files mustn't fail it).
    pub fn reset(&self) -> Result<(), PocketError> {
        self.check_writable()?;
        self.cancel_setup();
        let _one_at_a_time = lock(&self.setup_lock);
        // The keys first, before anything else is gone: a store that can't
        // be written fails Start Over with the app still set up, rather
        // than half done. Links left without their keys aren't loaded.
        // Links without keys (loaded, so none in the store) mustn't need
        // the store, as in `State::save`.
        if let Some(secrets) = &self.secrets {
            let has_keys = {
                let mut state = lock(&self.state);
                self.reload_state(&mut state);
                state.as_ref().is_none_or(|s| s.config.has_secrets())
            };
            let forgot = State::forget_secrets(secrets.as_ref());
            if has_keys {
                forgot?;
            }
        }
        // Both at once (db before state, as everywhere), and held until the
        // files are gone: with the database cleared but the links (or the
        // links' file) not yet, a query would open the database again.
        let mut db = lock(&self.db);
        let mut state = lock(&self.state);
        *state = None;
        *db = None;
        self.realtime.clear();
        self.alerts.clear();
        // The links first: without them, a reader isn't set up.
        let shared = [State::tmp_path(&self.shared), State::path(&self.shared)];
        for file in shared
            .into_iter()
            .chain(leftovers(&self.work, &self.shared, Keep::None))
        {
            match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }
}

/// A stop to show a board for.
struct BoardStop {
    id: String,
    label: StopLabel,
    /// The stop as alerts see it.
    place: Place,
}

impl BoardStop {
    fn new(db: &FeedDb, id: String, label: StopLabel) -> BoardStop {
        // Alerts are extra: failing to read the stop's station and agencies
        // mustn't fail its arrivals.
        let place = db.alert_place(&id).unwrap_or_else(|_| Place::stop(&id));
        BoardStop { id, label, place }
    }
}

/// The generations of the Trip Updates and Service Alerts caches.
type Generations = (u64, u64);

impl Pocket {
    /// Both caches' generations: read before the schedule a board is built
    /// from (see [`boards`](Self::boards)).
    fn generations(&self) -> Generations {
        (self.realtime.generation(), self.alerts.generation())
    }

    /// A `Pocket` on these directories, with the schedule and links in
    /// `shared` if set up.
    fn open(
        work: PathBuf,
        shared: PathBuf,
        writable: bool,
        secrets: Option<Arc<dyn SecretStore>>,
    ) -> Arc<Pocket> {
        let state = State::load(&shared, secrets.as_deref());
        // Keys saved before the app had a store: out of the shared file.
        // Tried again at the next launch if it fails.
        if writable
            && let Some(state) = &state
            && state.needs_moving_secrets(secrets.as_deref())
        {
            let _ = state.save(&shared, secrets.as_deref());
        }
        let db = state.as_ref().and_then(|s| open_db(&shared, s).ok());
        Arc::new(Pocket {
            work,
            shared,
            writable,
            db: Mutex::new(db),
            state: Mutex::new(state),
            mismatched: Mutex::default(),
            setup_lock: Mutex::new(()),
            cancels: AtomicU64::new(0),
            realtime: realtime::Cache::default(),
            alerts: Arc::new(realtime::Cache::keeping_for(realtime::CACHE_ALERTS_FOR)),
            languages: Mutex::default(),
            last_alerts: Mutex::default(),
            alerts_late: AtomicBool::new(false),
            secrets,
        })
    }

    /// Fails for a [`reader`](Self::reader).
    fn check_writable(&self) -> Result<(), PocketError> {
        if self.writable {
            Ok(())
        } else {
            Err(PocketError::Storage {
                detail: "this copy of the schedule is read-only".into(),
            })
        }
    }

    /// Runs `f` on the open database, or fails with
    /// [`PocketError::NotSetUp`].
    fn with_db<T>(
        &self,
        f: impl FnOnce(&FeedDb) -> Result<T, PocketError>,
    ) -> Result<T, PocketError> {
        let mut db = lock(&self.db);
        self.open_if_closed(&mut db);
        f(db.as_ref().ok_or(PocketError::NotSetUp)?)
    }

    /// Opens the database into `db` (locked by the caller) if it isn't
    /// open, and says whether it is.
    fn open_if_closed(&self, db: &mut Option<FeedDb>) -> SetupState {
        if db.is_none() {
            match self.open_saved() {
                Ok(opened) => *db = Some(opened),
                Err(why) => return why,
            }
        }
        SetupState::Ready
    }

    /// The database the saved links name, read from disk again, or why it
    /// can't be opened. Opening may have failed at launch for a passing
    /// reason (the phone not yet unlocked since a restart, with the files
    /// protected): try again rather than stay not set up until the next
    /// launch. And a reader may have read the links and the database either
    /// side of the app's setup replacing them (setup saves the links right
    /// after the database). Links that don't match their schedule are
    /// remembered, not opened again, until they change.
    fn open_saved(&self) -> Result<FeedDb, SetupState> {
        let mut state = lock(&self.state);
        let mut mismatched = lock(&self.mismatched);
        // Links that no longer load mustn't stay in use from before.
        let text = State::read(&self.shared).map_err(|why| {
            *state = None;
            SetupState::from(why)
        })?;
        if mismatched.as_ref() == Some(&text) {
            return Err(SetupState::Mismatched);
        }
        *state = None;
        let saved = State::parse(&text, self.secrets.as_deref()).map_err(SetupState::from)?;
        let opened = open_db(&self.shared, &saved);
        *state = Some(saved);
        if let Err(SetupState::Mismatched) = opened {
            *mismatched = Some(text);
        }
        opened
    }

    /// What identifies the schedule last downloaded from `link`, with that
    /// schedule open, if the saved links are for `link` and the installed
    /// database is that download, built by this version's import rules (a
    /// schedule left by a setup that failed after its import isn't, nor
    /// one an app update would import differently).
    fn saved_schedule(&self, link: &str) -> Option<(Validators, FeedDb, String)> {
        let saved = {
            let mut state = lock(&self.state);
            self.reload_state(&mut state);
            state.clone()?
        };
        let name = saved.db_file()?.to_owned();
        let validators = saved.schedule_validators;
        if saved.config.static_url != link || validators.is_empty() {
            return None;
        }
        let db = FeedDb::open(&self.shared.join(&name)).ok()?;
        let meta = db.meta();
        let current = saved.source_hash.as_deref() == Some(meta.source_hash.as_str())
            && meta.import_version == oba_pocket_db::IMPORT_VERSION;
        current.then_some((validators, db, name))
    }

    /// Reads `state.json` again if `state` is empty: it may have been
    /// unreadable at launch (protected until the phone is first unlocked).
    fn reload_state(&self, state: &mut Option<State>) {
        if state.is_none() {
            *state = State::load(&self.shared, self.secrets.as_deref());
        }
    }

    /// The Trip Updates feed (cached for 30 s), or why there isn't one;
    /// whether this call actually fetched it; and the cache generation its
    /// links were read in, and its link. `None` if the agency has none.
    /// Fetching doesn't hold the cache's lock, so Start Over and setup never
    /// wait for it.
    fn trip_updates(&self) -> Option<(realtime::Fetched, bool, u64, String)> {
        loop {
            // The generation first: links read after a Start Over or setup
            // then belong to a newer one, so their feed can't be kept as an
            // older agency's, or the reverse.
            let generation = self.realtime.generation();
            let (link, access) = lock(&self.state).as_ref().and_then(|s| {
                let link = s.config.trip_updates_url.clone()?;
                let access = s.config.realtime_access(&link);
                Some((link, access))
            })?;
            let got = self.realtime.get(generation, &link, Instant::now(), || {
                realtime::fetch(&link, &access)
            });
            if let Some((feed, fetched)) = got {
                return Some((feed, fetched, generation, link));
            }
            // The agency changed meanwhile: its links again.
        }
    }

    /// Starts getting the Service Alerts feed (cached for two minutes) on
    /// a thread of its own, so a board never waits long for it: what comes
    /// is the feed, if it downloads, and the cache generation its link was
    /// read in. A download slower than the board will wait still finishes,
    /// for the next board. Unlike [`trip_updates`](Self::trip_updates), a
    /// failure isn't told to anyone: the board just has no alerts. `None`
    /// if the agency has no Service Alerts link, or for a reader (a widget,
    /// which shows no alerts, and starts each refresh with nothing cached).
    fn alerts_soon(&self) -> Option<mpsc::Receiver<AlertsFeed>> {
        if !self.writable {
            return None;
        }
        // The generation first, as for Trip Updates.
        let generation = self.alerts.generation();
        let (link, access) = lock(&self.state).as_ref().and_then(|s| {
            let link = s.config.alerts_url.clone()?;
            let access = s.config.realtime_access(&link);
            Some((link, access))
        })?;
        let cache = Arc::clone(&self.alerts);
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("alerts".into())
            .spawn(move || {
                // `None`: the agency changed meanwhile, so no alerts yet.
                let got = cache.get(generation, &link, Instant::now(), || {
                    realtime::fetch(&link, &access)
                });
                let feed = got.and_then(|(feed, _)| feed.ok());
                // Nobody listening: the board went ahead without them.
                let _ = tx.send(feed.map(|bytes| (bytes, generation)));
            })
            .ok()?;
        Some(rx)
    }

    /// Records `status`, the outcome of an actual fetch (and decode) on the
    /// links of cache generation `generation`, for
    /// [`feed_status`](Self::feed_status). Skipped if a Start Over or setup
    /// has since replaced them, or the links loaded since aren't for `link`
    /// (reloading them from disk doesn't start a generation).
    fn record_realtime(&self, generation: u64, link: &str, status: &RealtimeStatus) {
        let mut state = lock(&self.state);
        // Under the state lock, which setup and Start Over hold to change
        // the generation (state before realtime, as everywhere).
        if self.realtime.generation() != generation {
            return;
        }
        if let Some(state) = state
            .as_mut()
            .filter(|s| s.config.trip_updates_url.as_deref() == Some(link))
        {
            state.last_realtime = Some(RealtimeCheck {
                checked_at: unix_now(),
                status: status.clone(),
            });
        }
    }

    /// Arrivals at each of `stops`, all in `index`, decoding real-time
    /// once for them all. `opened_in` is the caches' generations read
    /// before `index`: a feed of a newer one (a setup finished meanwhile) is
    /// another agency's, so how it decodes against `index` isn't recorded,
    /// and its alerts aren't shown.
    fn boards(
        &self,
        opened_in: Generations,
        index: &Index,
        stops: &[BoardStop],
        now: i64,
        window: u32,
    ) -> Vec<StopArrivals> {
        // The two feeds at once. Arrivals are what the rider came for, so
        // once Trip Updates are in, alerts get only a little longer.
        let alerts_feed = self.alerts_soon();
        let trip_updates = self.trip_updates();
        let alerts_feed = alerts_feed.and_then(|feed| {
            let wait = if self.alerts_late.load(Ordering::Relaxed) {
                WAIT_FOR_LATE_ALERTS
            } else {
                WAIT_FOR_ALERTS
            };
            let feed = feed.recv_timeout(wait);
            self.alerts_late.store(feed.is_err(), Ordering::Relaxed);
            feed.ok().flatten()
        });
        let (rt, status) = match trip_updates {
            None => (Realtime::default(), RealtimeStatus::NotConfigured),
            Some((feed, fetched, generation, link)) => {
                let decoded = feed.and_then(|bytes| realtime::decode_for(&bytes, index));
                let status = realtime::status(&decoded);
                // A feed that downloads but can't be read is unavailable
                // too, as setup's check says.
                if fetched && generation == opened_in.0 {
                    self.record_realtime(generation, &link, &status);
                }
                (decoded.unwrap_or_default(), status)
            }
        };
        let alerts_in =
            |bytes: &[u8]| realtime::alerts_for(bytes, index, stops.iter().map(|s| &s.place), now);
        let alerts = alerts_feed
            .filter(|(_, generation)| *generation == opened_in.1)
            .and_then(|(bytes, generation)| {
                let alerts = alerts_in(&bytes)?;
                *lock(&self.last_alerts) = Some((generation, Instant::now(), bytes));
                Some(alerts)
            })
            // Late, or it can't be fetched or read: the last that could,
            // if it's this agency's and recent. (Alerts since ended still
            // aren't shown.)
            .or_else(|| {
                let (generation, at, bytes) = lock(&self.last_alerts).clone()?;
                (generation == opened_in.1 && at.elapsed() < KEEP_LAST_ALERTS_FOR)
                    .then(|| alerts_in(&bytes))?
            })
            .unwrap_or_default();
        let languages = lock(&self.languages).clone();
        stops
            .iter()
            .map(|stop| {
                let query = Query {
                    minutes_after: window,
                    ..Query::new(&stop.id, now)
                };
                StopArrivals {
                    stop_id: stop.id.clone(),
                    stop_name: index
                        .stops
                        .iter()
                        .find(|s| s.id == stop.id)
                        .map(|s| s.name.clone())
                        .unwrap_or_default(),
                    stop_code: stop.label.code.clone(),
                    direction: stop.label.direction.clone(),
                    arrivals: oba_pocket_core::arrivals(index, &rt, &query)
                        .iter()
                        .map(|a| ArrivalItem::new(a, now))
                        .collect(),
                    realtime: status.clone(),
                    alerts: alerts
                        .iter()
                        .filter(|a| a.affects(index, &stop.place))
                        .filter_map(|a| AlertItem::new(a, &languages))
                        .collect(),
                }
            })
            .collect()
    }
}

/// The database in `dir` that `state` names, if it's one this version reads
/// and the schedule the links were saved with, or why not. A database from
/// an older app version can't be read, and one left by a setup that failed
/// after its import doesn't match the links: either way, set up again.
fn open_db(dir: &std::path::Path, state: &State) -> Result<FeedDb, SetupState> {
    let name = state.db_file().ok_or(SetupState::Mismatched)?;
    let db = FeedDb::open(&dir.join(name)).map_err(|e| match e {
        // One from an older version, which reads it differently.
        oba_pocket_db::Error::NotAFeedDb => SetupState::Mismatched,
        // Protected (or not there): it may be readable later.
        _ => SetupState::Unreadable,
    })?;
    let matches = state
        .source_hash
        .as_ref()
        .is_none_or(|hash| *hash == db.meta().source_hash);
    if matches {
        Ok(db)
    } else {
        Err(SetupState::Mismatched)
    }
}

/// Which schedule databases [`leftovers`] leaves alone.
#[derive(Debug, Clone, Copy)]
enum Keep<'a> {
    /// Every finished one (the links naming one couldn't be read).
    All,
    /// This one, named by the links.
    Only(&'a str),
    /// None (Start Over).
    None,
}

/// Setup's files, all gone once a setup finishes (the download, a database
/// being built, a copy into `shared` under way, and in a split install the
/// built database not yet moved), and the schedule databases in `shared`
/// that `keep` doesn't.
fn leftovers(work: &Path, shared: &Path, keep: Keep<'_>) -> Vec<PathBuf> {
    let mut files = vec![work.join(DOWNLOAD_FILE), shared.join(COPYING_FILE)];
    if work != shared {
        // Left by an install from before the directories were split.
        files.push(State::tmp_path(work));
    }
    let names = |dir: &Path| -> Vec<String> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect()
    };
    for name in names(work) {
        let building = name.strip_suffix(IMPORTING).is_some_and(is_db_file);
        // In a split install, any finished database in `work` is one not
        // yet moved.
        if building || (work != shared && is_db_file(&name)) {
            files.push(work.join(name));
        }
    }
    for name in names(shared) {
        let kept = match keep {
            Keep::All => true,
            Keep::Only(kept) => name == kept,
            Keep::None => false,
        };
        if is_db_file(&name) && !kept {
            files.push(shared.join(name));
        }
    }
    files.sort();
    files.dedup();
    files
}

/// A name for a new schedule database, unused in `work` and `shared`.
fn new_db_file(work: &Path, shared: &Path) -> String {
    let start = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    (start..)
        .map(|n| format!("feed-{n:x}.sqlite"))
        .find(|name| !work.join(name).exists() && !shared.join(name).exists())
        .expect("an unused name: the range is unbounded")
}

/// Moves `from` over `to` whole: a rename, or if they're on different
/// volumes, a synced copy renamed into place.
fn move_file(from: &Path, to: &Path) -> Result<(), PocketError> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    let tmp = to.with_file_name(COPYING_FILE);
    let copied = (|| {
        std::fs::copy(from, &tmp)?;
        std::fs::File::open(&tmp)?.sync_all()?;
        std::fs::rename(&tmp, to)
    })();
    if copied.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    let _ = std::fs::remove_file(from);
    Ok(copied?)
}

/// `dir`'s setup lock file, created if missing.
fn lock_file(dir: &std::path::Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))
}

/// Bytes used by the files under `dir`.
fn dir_size(dir: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            _ => e.metadata().map_or(0, |m| m.len()),
        })
        .sum()
}

#[cfg(test)]
#[path = "pocket_tests.rs"]
mod tests;
