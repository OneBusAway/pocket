use std::time::Duration;

use super::*;
use crate::config::{LEGACY_DB_FILE, is_db_file};
use crate::secret::MemStore;
use crate::testutil::{
    MONDAY_2PM, Reply, Server, alerts_feed, gtfs_zip, gtfs_zip_file, trip_updates,
};
use crate::{ArrivalStatus, Header, RealtimeProblem};

/// Records every progress report.
#[derive(Debug, Default)]
struct Recorder {
    seen: Mutex<Vec<SetupProgress>>,
}

impl SetupListener for Recorder {
    fn on_progress(&self, progress: SetupProgress) {
        lock(&self.seen).push(progress);
    }
}

impl Recorder {
    fn seen(&self) -> Vec<SetupProgress> {
        lock(&self.seen).clone()
    }
}

/// Calls a closure on each report.
struct OnProgress<F>(F);

impl<F: Fn(&SetupProgress) + Send + Sync> SetupListener for OnProgress<F> {
    fn on_progress(&self, progress: SetupProgress) {
        (self.0)(&progress)
    }
}

impl<F> std::fmt::Debug for OnProgress<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OnProgress")
    }
}

fn open(dir: &tempfile::TempDir) -> Arc<Pocket> {
    Pocket::new(dir.path().join("data").to_str().unwrap().into()).unwrap()
}

fn file_config(dir: &tempfile::TempDir) -> FeedConfig {
    FeedConfig {
        static_url: format!("file://{}", gtfs_zip_file(dir.path()).display()),
        trip_updates_url: None,
        alerts_url: None,
        realtime_key: None,
        headers: Vec::new(),
    }
}

/// A server with the fixture feed and its trip updates.
fn feed_server() -> (Server, FeedConfig) {
    let server = Server::start();
    server.reply("/gtfs.zip", Reply::ok(gtfs_zip()));
    server.reply("/tu.pb", Reply::ok(trip_updates()));
    let config = FeedConfig {
        static_url: server.url("/gtfs.zip"),
        trip_updates_url: Some(server.url("/tu.pb")),
        alerts_url: None,
        realtime_key: None,
        headers: vec![crate::Header {
            name: "X-Api-Key".into(),
            value: "k".into(),
        }],
    };
    (server, config)
}

fn quiet() -> Arc<dyn SetupListener> {
    Arc::new(Recorder::default())
}

#[test]
fn starts_not_set_up() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    assert!(!pocket.is_set_up());
    assert_eq!(pocket.saved_config(), None);
    assert!(matches!(pocket.feed_status(), Err(PocketError::NotSetUp)));
    assert!(matches!(
        pocket.arrivals("1000".into(), MONDAY_2PM, 35),
        Err(PocketError::NotSetUp)
    ));
    assert!(matches!(
        pocket.stops_in_bounds(47.0, 48.0, -123.0, -122.0, 10),
        Err(PocketError::NotSetUp)
    ));
}

#[test]
fn sets_up_from_a_file_reporting_each_step() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let recorder = Arc::new(Recorder::default());
    let status = pocket.setup(file_config(&dir), recorder.clone()).unwrap();
    assert!(pocket.is_set_up());
    assert_eq!(status.agency_name.as_deref(), Some("Metro Transit"));
    assert_eq!(status.last_service_date, Some(20261231));
    assert_eq!(status.timezone, "America/Los_Angeles");
    assert!(status.stop_count > 0);
    assert!(status.storage_bytes > 0);
    assert_eq!(
        status.last_realtime.map(|c| c.status),
        Some(RealtimeStatus::NotConfigured)
    );

    let seen = recorder.seen();
    assert!(
        matches!(seen[0], SetupProgress::Downloading { bytes, total_bytes: Some(t) } if bytes == t)
    );
    assert!(matches!(seen[1], SetupProgress::Building { .. }));
    let tail = &seen[seen.len() - 3..];
    assert_eq!(
        tail,
        [
            SetupProgress::Built {
                stops: status.stop_count
            },
            SetupProgress::CheckingRealtime,
            SetupProgress::RealtimeChecked {
                status: RealtimeStatus::NotConfigured
            },
        ]
    );
}

#[test]
fn sets_up_over_http_with_realtime() {
    let dir = tempfile::tempdir().unwrap();
    let (server, config) = feed_server();
    let pocket = open(&dir);
    let recorder = Arc::new(Recorder::default());
    let status = pocket.setup(config, recorder.clone()).unwrap();
    assert_eq!(
        status.last_realtime.map(|c| c.status),
        Some(RealtimeStatus::Available)
    );
    let size = gtfs_zip().len() as u64;
    assert!(recorder.seen().contains(&SetupProgress::Downloading {
        bytes: size,
        total_bytes: Some(size)
    }));
    // The API key went with every request.
    let requests = lock(&server.requests);
    assert!(
        requests
            .iter()
            .all(|(_, h)| h.contains(&"x-api-key: k".into()))
    );
    drop(requests);
    // The download is gone once imported.
    let left: Vec<_> = std::fs::read_dir(dir.path().join("data"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(!left.iter().any(|n| n.contains("zip")), "{left:?}");
}

#[test]
fn arrivals_use_realtime_and_cache_it() {
    let dir = tempfile::tempdir().unwrap();
    let (server, config) = feed_server();
    let pocket = open(&dir);
    pocket.setup(config, quiet()).unwrap();
    let hits_after_setup = server.hits("/tu.pb");

    let board = pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert_eq!(board.stop_name, "3rd Ave & Pike St");
    assert_eq!(board.realtime, RealtimeStatus::Available);
    let e1 = board.arrivals.iter().find(|a| a.trip_id == "E-1").unwrap();
    assert_eq!(e1.route_name, "E Line");
    assert_eq!(e1.route_color.as_deref(), Some("BE0000"));
    assert_eq!(e1.status, ArrivalStatus::Late { minutes: 3 });
    assert_eq!(e1.predicted_time, Some(e1.scheduled_time + 180));
    assert_eq!(e1.minutes_until, 11);
    let r7 = board.arrivals.iter().find(|a| a.trip_id == "7-1").unwrap();
    assert_eq!(r7.status, ArrivalStatus::Canceled);
    // Soonest first.
    let times: Vec<i64> = board.arrivals.iter().map(|a| a.minutes_until).collect();
    assert!(times.windows(2).all(|w| w[0] <= w[1]), "{times:?}");

    // Setup's check is reused, and within 30 seconds the feed isn't fetched
    // again.
    pocket.arrivals("1001".into(), MONDAY_2PM, 35).unwrap();
    pocket
        .arrivals_for_stops(vec!["1000".into(), "1001".into()], MONDAY_2PM, 35)
        .unwrap();
    assert_eq!(server.hits("/tu.pb"), hits_after_setup);
    // Once the cached copy expires, it is.
    pocket.realtime.clear();
    pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert_eq!(server.hits("/tu.pb"), hits_after_setup + 1);
}

/// [`feed_server`], with the fixture's alerts too.
fn alerts_server() -> (Server, FeedConfig) {
    let (server, config) = feed_server();
    server.reply("/alerts.pb", Reply::ok(alerts_feed()));
    let config = FeedConfig {
        alerts_url: Some(server.url("/alerts.pb")),
        ..config
    };
    (server, config)
}

fn titles(board: &StopArrivals) -> Vec<&str> {
    board.alerts.iter().map(|a| a.title.as_str()).collect()
}

#[test]
fn a_stop_shows_the_alerts_for_it_and_its_buses() {
    let dir = tempfile::tempdir().unwrap();
    let (server, config) = alerts_server();
    let pocket = open(&dir);
    pocket.setup(config, quiet()).unwrap();

    // Stop 1000 is in Westlake Station (1003); routes 7 and E Line call.
    let board = pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert_eq!(
        titles(&board),
        [
            "E Line detour",
            "Stop closed",
            "Elevator out",
            "Snow routes"
        ]
    );
    let detour = &board.alerts[0];
    assert_eq!(detour.id, "detour");
    assert_eq!(detour.body.as_deref(), Some("Buses use 4th Ave."));
    assert_eq!(detour.url.as_deref(), Some("https://example.com/detour"));
    // The alerts feed got the API key too.
    let requests = lock(&server.requests);
    let (_, headers) = requests.iter().find(|(p, _)| p == "/alerts.pb").unwrap();
    assert!(headers.contains(&"x-api-key: k".into()));
    drop(requests);

    // Each of My Stops gets its own: 1001 isn't closed, nor in the station.
    let boards = pocket
        .arrivals_for_stops(vec!["1001".into(), "1000".into()], MONDAY_2PM, 35)
        .unwrap();
    assert_eq!(titles(&boards[0]), ["E Line detour", "Snow routes"]);
    assert_eq!(boards[1].alerts, board.alerts);
    // Rainier Beach, where the E Line doesn't go.
    let south = pocket.arrivals("3000".into(), MONDAY_2PM, 35).unwrap();
    assert_eq!(titles(&south), ["Snow routes"]);

    // One download served them all, and serves the next two minutes.
    assert_eq!(server.hits("/alerts.pb"), 1);

    // A widget shows no alerts, so it doesn't download them.
    let widget = Pocket::reader(dir.path().join("data").to_str().unwrap().into(), None).unwrap();
    let widget = widget.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert_eq!(widget.arrivals, board.arrivals);
    assert_eq!(titles(&widget), [""; 0]);
    assert_eq!(server.hits("/alerts.pb"), 1);

    // In the rider's language, when the agency wrote it.
    pocket.set_languages(vec!["es-MX".into(), "en".into()]);
    let board = pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert_eq!(board.alerts[0].title, "Desvío de la línea E");
    assert_eq!(board.alerts[1].title, "Stop closed");

    // Once it's over, the closure's alert goes.
    let later = pocket
        .arrivals("1000".into(), MONDAY_2PM + 7200, 35)
        .unwrap();
    assert!(!titles(&later).contains(&"Stop closed"), "{later:?}");
}

#[test]
fn a_board_doesnt_wait_for_slow_alerts() {
    let dir = tempfile::tempdir().unwrap();
    let (server, config) = alerts_server();
    // The alerts feed starts, then stalls for longer than a board waits.
    server.reply(
        "/alerts.pb",
        Reply {
            pieces: 2,
            pause: Duration::from_secs(3),
            ..Reply::ok(alerts_feed())
        },
    );
    let pocket = open(&dir);
    pocket.setup(config, quiet()).unwrap();
    let asked = Instant::now();
    let board = pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "{:?}",
        asked.elapsed()
    );
    assert_eq!(board.realtime, RealtimeStatus::Available);
    assert!(!board.arrivals.is_empty());
    assert_eq!(titles(&board), [""; 0]);
    // The download carries on, for the next board.
    std::thread::sleep(Duration::from_secs(3));
    let next = pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert_eq!(titles(&next).len(), 4);
    assert_eq!(server.hits("/alerts.pb"), 1);
}

#[test]
fn alerts_that_cant_be_fetched_are_just_missing() {
    let dir = tempfile::tempdir().unwrap();
    let (server, config) = alerts_server();
    let pocket = open(&dir);
    for broken in [Reply::status(503), Reply::ok(b"<html>".to_vec())] {
        server.reply("/alerts.pb", broken);
        pocket.setup(config.clone(), quiet()).unwrap();
        let board = pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
        assert_eq!(board.alerts, []);
        // The buses and their predictions are as they'd be without.
        assert_eq!(board.realtime, RealtimeStatus::Available);
        assert!(!board.arrivals.is_empty());
    }
    // Alerts already showing stay through a fetch that fails.
    server.reply("/alerts.pb", Reply::ok(alerts_feed()));
    pocket.setup(config.clone(), quiet()).unwrap();
    let board = pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert_eq!(titles(&board).len(), 4);
    server.reply("/alerts.pb", Reply::status(503));
    pocket.alerts.expire();
    let next = pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert_eq!(next.alerts, board.alerts);
    assert_eq!(server.hits("/alerts.pb"), 4);
    // Though not the ones that have ended since.
    let later = pocket
        .arrivals("1000".into(), MONDAY_2PM + 2 * 3600, 35)
        .unwrap();
    assert!(
        !titles(&later).contains(&"Stop closed"),
        "{:?}",
        titles(&later)
    );

    // An agency without alerts never asks for them.
    let (server, config) = feed_server();
    pocket.setup(config, quiet()).unwrap();
    let board = pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert_eq!(board.alerts, []);
    assert_eq!(server.hits("/alerts.pb"), 0);
}

#[test]
fn changing_agency_forgets_the_last_agencys_alerts() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, config) = alerts_server();
    let pocket = open(&dir);
    pocket.setup(config.clone(), quiet()).unwrap();
    let board = pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert!(!board.alerts.is_empty());
    // The same schedule, set up again without an alerts link.
    let without = FeedConfig {
        alerts_url: Some("  ".into()),
        ..config
    };
    let status = pocket.setup(without, quiet()).unwrap();
    assert_eq!(status.config.alerts_url, None);
    let board = pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert_eq!(board.alerts, []);
}

#[test]
fn an_alerts_link_that_isnt_one_fails_setup() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let config = FeedConfig {
        alerts_url: Some("alerts.pb".into()),
        ..file_config(&dir)
    };
    assert!(matches!(
        pocket.setup(config, quiet()),
        Err(PocketError::InvalidUrl { .. })
    ));
    assert!(!pocket.is_set_up());
}

#[test]
fn a_realtime_failure_falls_back_to_the_schedule() {
    let dir = tempfile::tempdir().unwrap();
    let (server, config) = feed_server();
    let pocket = open(&dir);
    pocket.setup(config, quiet()).unwrap();
    server.reply("/tu.pb", Reply::status(503));
    // As if setup's fetch were over 30 seconds old.
    pocket.realtime.clear();

    let board = pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    // Why, as data the apps put in the rider's language.
    assert_eq!(
        board.realtime,
        RealtimeStatus::Unavailable {
            reason: RealtimeProblem::ServerError { status: 503 }
        }
    );
    let e1 = board.arrivals.iter().find(|a| a.trip_id == "E-1").unwrap();
    assert_eq!(e1.status, ArrivalStatus::Scheduled);
    assert_eq!(e1.predicted_time, None);
    // Settings shows the failed fetch.
    let last = pocket.feed_status().unwrap().last_realtime.unwrap();
    assert!(matches!(last.status, RealtimeStatus::Unavailable { .. }));
}

#[test]
fn setup_succeeds_when_realtime_is_down() {
    let dir = tempfile::tempdir().unwrap();
    let (server, config) = feed_server();
    server.reply("/tu.pb", Reply::status(500));
    let pocket = open(&dir);
    let status = pocket.setup(config, quiet()).unwrap();
    assert!(matches!(
        status.last_realtime.unwrap().status,
        RealtimeStatus::Unavailable { .. }
    ));
    assert!(pocket.is_set_up());
}

#[test]
fn setup_is_remembered_across_launches() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, config) = feed_server();
    open(&dir).setup(config.clone(), quiet()).unwrap();

    let pocket = open(&dir);
    assert!(pocket.is_set_up());
    assert_eq!(pocket.saved_config(), Some(config));
    assert_eq!(
        pocket.feed_status().unwrap().last_realtime.unwrap().status,
        RealtimeStatus::Available
    );
    assert!(
        !pocket
            .search_stops("pike".into(), 5)
            .unwrap()
            .stops
            .is_empty()
    );
}

#[test]
fn bad_links_fail_with_rider_messages_and_keep_the_previous_setup() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let good = file_config(&dir);
    pocket.setup(good.clone(), quiet()).unwrap();

    let server = Server::start();
    server.reply("/page", Reply::ok(b"<html>Hello</html>".to_vec()));
    let try_link = |link: String| {
        let config = FeedConfig {
            static_url: link,
            ..good.clone()
        };
        pocket.setup(config, quiet()).unwrap_err()
    };
    assert!(matches!(
        try_link("metro.example.com/gtfs.zip".into()),
        PocketError::InvalidUrl { .. }
    ));
    assert!(matches!(
        try_link(server.url("/missing")),
        PocketError::ServerError { status: 404 }
    ));
    assert!(matches!(
        try_link(server.url("/page")),
        PocketError::NotAGtfsZip
    ));
    assert!(matches!(
        try_link("http://127.0.0.1:9/gtfs.zip".into()),
        PocketError::Offline { .. }
    ));
    let bad_realtime = FeedConfig {
        trip_updates_url: Some("not a link".into()),
        ..good.clone()
    };
    assert!(matches!(
        pocket.setup(bad_realtime, quiet()),
        Err(PocketError::InvalidUrl { .. })
    ));

    assert!(pocket.is_set_up());
    assert_eq!(pocket.saved_config(), Some(good));
    assert!(pocket.arrivals("1000".into(), MONDAY_2PM, 35).is_ok());
}

#[test]
fn cancel_stops_a_download() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start();
    // 40 pieces, 50 ms apart: two seconds, if not canceled.
    let mut big = gtfs_zip();
    big.resize(4 * 1024 * 1024, 0);
    server.reply("/gtfs.zip", Reply::slow(big, 40, Duration::from_millis(50)));
    let pocket = open(&dir);
    let canceler = Arc::clone(&pocket);
    let listener = Arc::new(OnProgress(move |p: &SetupProgress| {
        if matches!(p, SetupProgress::Downloading { bytes, .. } if *bytes > 0) {
            canceler.cancel_setup();
        }
    }));
    let config = FeedConfig {
        static_url: server.url("/gtfs.zip"),
        ..file_config(&dir)
    };
    let started = Instant::now();
    let result = pocket.setup(config, listener);
    assert!(matches!(result, Err(PocketError::Canceled)), "{result:?}");
    assert!(started.elapsed() < Duration::from_millis(1500));
    assert!(!pocket.is_set_up());
    assert!(!dir.path().join("data").join(DOWNLOAD_FILE).exists());

    // Canceling doesn't stick: the next setup runs.
    pocket.setup(file_config(&dir), quiet()).unwrap();
    assert!(pocket.is_set_up());
}

#[test]
fn cancel_from_another_thread_stops_building_the_map() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let canceler = Arc::clone(&pocket);
    let listener = Arc::new(OnProgress(move |p: &SetupProgress| {
        if matches!(p, SetupProgress::Building { .. }) {
            let c = Arc::clone(&canceler);
            std::thread::spawn(move || c.cancel_setup()).join().unwrap();
        }
    }));
    let result = pocket.setup(file_config(&dir), listener);
    assert!(matches!(result, Err(PocketError::Canceled)), "{result:?}");
    assert!(!pocket.is_set_up());
}

#[test]
fn reset_forgets_everything() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    pocket.setup(file_config(&dir), quiet()).unwrap();
    pocket.reset().unwrap();
    assert!(!pocket.is_set_up());
    assert_eq!(pocket.saved_config(), None);
    // Only the (unlocked) lock file is left.
    assert_eq!(names(&dir.path().join("data")), [LOCK_FILE]);
    assert!(!open(&dir).is_set_up());
}

#[test]
fn finds_stops_on_the_map_and_by_search() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    pocket.setup(file_config(&dir), quiet()).unwrap();

    let region = pocket.map_region().unwrap().unwrap();
    assert!(region.lat_span > 0.0 && region.lon_span > 0.0);
    assert!((47.0..48.0).contains(&region.center_lat));

    // Downtown: Pike, Pine, and Union.
    let downtown = pocket
        .stops_in_bounds(47.605, 47.615, -122.345, -122.33, 100)
        .unwrap();
    let ids: Vec<&str> = downtown.stops.iter().map(|s| s.id.as_str()).collect();
    assert!(ids.contains(&"1000") && ids.contains(&"1001"), "{ids:?}");
    assert!(!downtown.limit_exceeded);
    let pike = downtown.stops.iter().find(|s| s.id == "1000").unwrap();
    assert_eq!(pike.direction.as_deref(), Some("N"));
    assert!(!pike.routes.is_empty());
    let capped = pocket
        .stops_in_bounds(47.605, 47.615, -122.345, -122.33, 1)
        .unwrap();
    assert_eq!(capped.stops.len(), 1);
    assert!(capped.limit_exceeded);

    let found = pocket.search_stops("3rd ave".into(), 1).unwrap();
    assert_eq!(found.stops.len(), 1);
    assert!(found.limit_exceeded);
    let exact = pocket.search_stops("1001".into(), 5).unwrap();
    assert_eq!(exact.stops[0].id, "1001");

    assert_eq!(pocket.stop("1000".into()).unwrap().unwrap().name, pike.name);
    assert_eq!(pocket.stop("nope".into()).unwrap(), None);
}

#[test]
fn unknown_stops() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    pocket.setup(file_config(&dir), quiet()).unwrap();
    assert!(matches!(
        pocket.arrivals("nope".into(), MONDAY_2PM, 35),
        Err(PocketError::UnknownStop { stop_id }) if stop_id == "nope"
    ));
    // My Stops: a stop gone from the schedule is left out.
    let boards = pocket
        .arrivals_for_stops(
            vec!["nope".into(), "1001".into(), "1000".into(), "1001".into()],
            MONDAY_2PM,
            35,
        )
        .unwrap();
    // In the order asked, each once.
    let ids: Vec<&str> = boards.iter().map(|b| b.stop_id.as_str()).collect();
    assert_eq!(ids, ["1001", "1000"]);
    assert_eq!(boards[1].stop_name, "3rd Ave & Pike St");
    // What My Stops shows under the name, without asking for the stop too.
    assert_eq!(boards[1].stop_code.as_deref(), Some("1000"));
    assert_eq!(boards[1].direction.as_deref(), Some("N"));
    assert_eq!(boards[0].realtime, RealtimeStatus::NotConfigured);
    // The same buses as asking for the stop alone.
    let alone = pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert_eq!(boards[1], alone);
    assert!(
        pocket
            .arrivals_for_stops(vec!["nope".into()], MONDAY_2PM, 35)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn my_stops_keeps_a_stop_without_coordinates() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("no-coordinates.zip");
    std::fs::write(
        &zip,
        crate::testutil::gtfs_zip_with(|name, body| match name {
            "stops.txt" => body.replace("47.6110,-122.3390", ","),
            _ => body.to_owned(),
        }),
    )
    .unwrap();
    let pocket = open(&dir);
    let config = FeedConfig {
        static_url: format!("file://{}", zip.display()),
        ..file_config(&dir)
    };
    pocket.setup(config, quiet()).unwrap();
    // Not on the map, so `stop` doesn't find it.
    assert_eq!(pocket.stop("1001".into()).unwrap(), None);
    let alone = pocket.arrivals("1001".into(), MONDAY_2PM, 35).unwrap();
    assert!(!alone.arrivals.is_empty());
    let boards = pocket
        .arrivals_for_stops(vec!["1001".into()], MONDAY_2PM, 35)
        .unwrap();
    assert_eq!(boards, [alone]);
}

#[test]
fn update_now_skips_an_unchanged_schedule() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let server = Server::start();
    let tagged = |etag: &str| Reply {
        etag: Some(etag.into()),
        ..Reply::ok(gtfs_zip())
    };
    server.reply("/gtfs.zip", tagged("\"v1\""));
    let config = FeedConfig {
        static_url: server.url("/gtfs.zip"),
        trip_updates_url: None,
        alerts_url: None,
        realtime_key: None,
        headers: Vec::new(),
    };
    let first = pocket.setup(config.clone(), quiet()).unwrap();
    let sent = |n: usize| server.requests.lock().unwrap()[n].1.clone();
    assert!(!sent(0).iter().any(|h| h.starts_with("if-none-match")));

    // Unchanged: the server says so, and the schedule stays as it was.
    let progress = Arc::new(Recorder::default());
    let again = pocket.setup(config.clone(), progress.clone()).unwrap();
    assert!(sent(1).contains(&"if-none-match: \"v1\"".to_owned()));
    assert_eq!(again.imported_at, first.imported_at);
    let seen = progress.seen();
    assert!(
        !seen.iter().any(|p| matches!(
            p,
            SetupProgress::Downloading { .. } | SetupProgress::Building { .. }
        )),
        "{seen:?}"
    );
    assert!(
        seen.contains(&SetupProgress::Built {
            stops: first.stop_count
        }),
        "{seen:?}"
    );
    assert!(
        !pocket
            .arrivals("1000".into(), MONDAY_2PM, 35)
            .unwrap()
            .arrivals
            .is_empty()
    );

    // Changed: downloaded and imported again, and its tag kept, across a
    // relaunch.
    server.reply("/gtfs.zip", tagged("\"v2\""));
    std::thread::sleep(Duration::from_millis(1100));
    let changed = pocket.setup(config.clone(), quiet()).unwrap();
    assert!(changed.imported_at > first.imported_at);
    drop(pocket);
    open(&dir).setup(config.clone(), quiet()).unwrap();
    assert!(sent(3).contains(&"if-none-match: \"v2\"".to_owned()));

    // Another agency's link never sends the last one's tag.
    server.reply("/other.zip", tagged("\"v2\""));
    let other = FeedConfig {
        static_url: server.url("/other.zip"),
        ..config
    };
    open(&dir).setup(other.clone(), quiet()).unwrap();
    assert!(!sent(4).iter().any(|h| h.starts_with("if-none-match")));

    // A schedule imported by an older version's rules is downloaded and
    // imported again, so an app update's import fixes reach it.
    open(&dir).setup(other.clone(), quiet()).unwrap();
    assert!(sent(5).contains(&"if-none-match: \"v2\"".to_owned()));
    rusqlite::Connection::open(installed_db(&dir.path().join("data")))
        .unwrap()
        .execute("UPDATE meta SET value = 0 WHERE key = 'import_version'", [])
        .unwrap();
    open(&dir).setup(other, quiet()).unwrap();
    assert!(!sent(6).iter().any(|h| h.starts_with("if-none-match")));
}

#[test]
fn updating_the_schedule_swaps_in_the_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let config = file_config(&dir);
    let first = pocket.setup(config.clone(), quiet()).unwrap();
    std::thread::sleep(Duration::from_millis(1100));
    let second = pocket.setup(config, quiet()).unwrap();
    assert!(second.imported_at > first.imported_at);
    assert_eq!(
        pocket.feed_status().unwrap().imported_at,
        second.imported_at
    );
}

#[test]
fn cancel_stops_a_setup_still_waiting_for_another() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let config = file_config(&dir);
    // Another setup holds the lock.
    let held = lock(&pocket.setup_lock);
    let waiting = {
        let pocket = Arc::clone(&pocket);
        std::thread::spawn(move || pocket.setup(config, quiet()))
    };
    std::thread::sleep(Duration::from_millis(100));
    pocket.cancel_setup();
    drop(held);
    let result = waiting.join().unwrap();
    assert!(matches!(result, Err(PocketError::Canceled)), "{result:?}");
    assert!(!pocket.is_set_up());
}

#[test]
fn a_schedule_the_links_were_not_saved_with_is_set_up_again() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    pocket.setup(file_config(&dir), quiet()).unwrap();
    // As if a later setup imported its schedule but couldn't save its links.
    let mut state = State::load(&dir.path().join("data"), None).unwrap();
    state.source_hash = Some("another schedule".into());
    state.save(&dir.path().join("data"), None).unwrap();

    let relaunched = open(&dir);
    assert!(!relaunched.is_set_up());
    assert_eq!(relaunched.saved_config(), Some(state.config));
}

#[test]
fn blank_optional_links_mean_none() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let config = FeedConfig {
        trip_updates_url: Some(" ".into()),
        ..file_config(&dir)
    };
    let status = pocket.setup(config, quiet()).unwrap();
    assert_eq!(status.config.trip_updates_url, None);
    assert_eq!(
        status.last_realtime.unwrap().status,
        RealtimeStatus::NotConfigured
    );
}

#[test]
fn opening_leaves_a_running_setups_files_alone() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let _first = open(&dir);
    let download = data.join(DOWNLOAD_FILE);
    std::fs::write(&download, b"partial").unwrap();
    // A setup (here, or in the widget's process) holds the lock.
    let held = lock_file(&data).unwrap();
    held.lock().unwrap();
    let _second = open(&dir);
    assert!(download.exists());
    // Once no setup is running, a launch clears it.
    drop(held);
    let _third = open(&dir);
    assert!(!download.exists());
}

/// The fixture agency with a real-time key: the schedule, Trip Updates
/// and Service Alerts on one server, which records who was sent what.
fn keyed_server(placement: KeyPlacement) -> (Server, FeedConfig) {
    let server = Server::start();
    server.reply("/gtfs.zip", Reply::ok(gtfs_zip()));
    server.reply("/tu.pb", Reply::ok(trip_updates()));
    server.reply("/alerts.pb", Reply::ok(alerts_feed()));
    let config = FeedConfig {
        static_url: server.url("/gtfs.zip"),
        trip_updates_url: Some(server.url("/tu.pb")),
        alerts_url: Some(server.url("/alerts.pb")),
        headers: Vec::new(),
        realtime_key: Some(FeedKey {
            placement,
            name: "Authorization".into(),
            value: "s3cr3t k/y".into(),
        }),
    };
    (server, config)
}

#[test]
fn the_realtime_key_goes_to_the_realtime_feeds_and_not_the_schedule() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let (server, config) = keyed_server(KeyPlacement::Header);
    let status = pocket.setup(config.clone(), quiet()).unwrap();
    assert_eq!(
        status.last_realtime.map(|c| c.status),
        Some(RealtimeStatus::Available)
    );
    assert_eq!(pocket.saved_config(), Some(config));
    // A board, for the alerts feed.
    pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    let requests = lock(&server.requests);
    let key = "authorization: s3cr3t k/y".to_string();
    for (path, headers) in requests.iter() {
        assert_eq!(headers.contains(&key), path != "/gtfs.zip", "{path}");
    }
    for path in ["/gtfs.zip", "/tu.pb", "/alerts.pb"] {
        assert!(requests.iter().any(|(p, _)| p == path), "{path}");
    }
}

#[test]
fn a_realtime_key_for_the_link_is_added_to_the_realtime_links_alone() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let (server, config) = keyed_server(KeyPlacement::Query);
    let status = pocket.setup(config, quiet()).unwrap();
    assert_eq!(
        status.last_realtime.map(|c| c.status),
        Some(RealtimeStatus::Available)
    );
    pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    let requests = lock(&server.requests);
    let paths: Vec<&str> = requests.iter().map(|(p, _)| p.as_str()).collect();
    assert!(paths.contains(&"/gtfs.zip"), "{paths:?}");
    assert!(
        paths.contains(&"/tu.pb?Authorization=s3cr3t%20k%2Fy"),
        "{paths:?}"
    );
    assert!(
        paths.contains(&"/alerts.pb?Authorization=s3cr3t%20k%2Fy"),
        "{paths:?}"
    );
    // The links as saved, and what's said about them, don't have the key.
    drop(requests);
    let saved = std::fs::read_to_string(dir.path().join("data/state.json")).unwrap();
    assert!(saved.contains("/tu.pb\""), "{saved}");
    assert!(!saved.contains("tu.pb?"), "{saved}");
}

#[test]
fn a_realtime_key_that_cant_be_sent_fails_setup_before_anything_downloads() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let (server, config) = keyed_server(KeyPlacement::Header);
    let key = |name: &str, value: &str| FeedConfig {
        realtime_key: Some(FeedKey {
            placement: KeyPlacement::Header,
            name: name.into(),
            value: value.into(),
        }),
        ..config.clone()
    };
    for bad in [
        key("Authorization", "key\n"),
        key("Authorization", " "),
        key("", "key"),
    ] {
        assert!(matches!(
            pocket.setup(bad, quiet()),
            Err(PocketError::InvalidHeader { .. })
        ));
    }
    assert!(!pocket.is_set_up());
    assert!(lock(&server.requests).is_empty());
}

#[test]
fn a_realtime_key_left_empty_or_with_no_realtime_feed_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let (_server, config) = keyed_server(KeyPlacement::Header);
    let empty = FeedConfig {
        realtime_key: Some(FeedKey {
            placement: KeyPlacement::Header,
            name: " ".into(),
            value: String::new(),
        }),
        ..config.clone()
    };
    pocket.setup(empty, quiet()).unwrap();
    assert_eq!(pocket.saved_config().unwrap().realtime_key, None);
    let schedule_only = FeedConfig {
        trip_updates_url: Some(" ".into()),
        alerts_url: None,
        ..config
    };
    pocket.setup(schedule_only, quiet()).unwrap();
    assert_eq!(pocket.saved_config().unwrap().realtime_key, None);
}

fn feeds_of(config: &FeedConfig) -> RealtimeFeeds {
    RealtimeFeeds {
        trip_updates_url: config.trip_updates_url.clone(),
        alerts_url: config.alerts_url.clone(),
        key: config.realtime_key.clone(),
    }
}

#[test]
fn realtime_is_added_to_an_agency_without_downloading_its_schedule_again() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let (server, config) = keyed_server(KeyPlacement::Header);
    let schedule_only = FeedConfig {
        trip_updates_url: None,
        alerts_url: None,
        realtime_key: None,
        ..config.clone()
    };
    let status = pocket.setup(schedule_only.clone(), quiet()).unwrap();
    assert_eq!(
        status.last_realtime.map(|c| c.status),
        Some(RealtimeStatus::NotConfigured)
    );

    let status = pocket.set_realtime(feeds_of(&config)).unwrap();
    assert_eq!(
        status.last_realtime.map(|c| c.status),
        Some(RealtimeStatus::Available)
    );
    assert_eq!(pocket.saved_config(), Some(config.clone()));
    assert_eq!(server.hits("/gtfs.zip"), 1);
    // The next board uses that check's fetch, and a relaunch has the feeds.
    pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert_eq!(server.hits("/tu.pb"), 1);
    assert_eq!(open(&dir).saved_config(), Some(config));
    let requests = lock(&server.requests);
    let key = "authorization: s3cr3t k/y".to_string();
    for (path, headers) in requests.iter() {
        assert_eq!(headers.contains(&key), path != "/gtfs.zip", "{path}");
    }
    drop(requests);

    // And taken away again, key and all.
    let status = pocket.set_realtime(feeds_of(&schedule_only)).unwrap();
    assert_eq!(
        status.last_realtime.map(|c| c.status),
        Some(RealtimeStatus::NotConfigured)
    );
    assert_eq!(pocket.saved_config(), Some(schedule_only));
}

#[test]
fn a_key_the_server_refuses_is_saved_and_said_to_be_refused() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let (server, config) = keyed_server(KeyPlacement::Query);
    pocket
        .setup(
            FeedConfig {
                trip_updates_url: None,
                alerts_url: None,
                realtime_key: None,
                ..config.clone()
            },
            quiet(),
        )
        .unwrap();
    server.reply("/tu.pb", Reply::status(401));
    let status = pocket.set_realtime(feeds_of(&config)).unwrap();
    assert_eq!(
        status.last_realtime.map(|c| c.status),
        Some(RealtimeStatus::Unavailable {
            reason: RealtimeProblem::ServerError { status: 401 }
        })
    );
    assert_eq!(pocket.saved_config(), Some(config));
}

#[test]
fn realtime_that_cant_be_used_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let (_server, config) = keyed_server(KeyPlacement::Header);
    assert!(matches!(
        pocket.set_realtime(feeds_of(&config)),
        Err(PocketError::NotSetUp)
    ));
    pocket.setup(config.clone(), quiet()).unwrap();
    let not_a_link = RealtimeFeeds {
        trip_updates_url: Some("tripupdates.pb".into()),
        ..feeds_of(&config)
    };
    assert!(matches!(
        pocket.set_realtime(not_a_link),
        Err(PocketError::InvalidUrl { .. })
    ));
    let no_key_value = RealtimeFeeds {
        key: Some(FeedKey {
            placement: KeyPlacement::Header,
            name: "Authorization".into(),
            value: " ".into(),
        }),
        ..feeds_of(&config)
    };
    assert!(matches!(
        pocket.set_realtime(no_key_value),
        Err(PocketError::InvalidHeader { .. })
    ));
    assert_eq!(pocket.saved_config(), Some(config));
}

#[test]
fn bad_headers_fail_setup_before_anything_downloads() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let config = FeedConfig {
        headers: vec![Header {
            name: "X-Api-Key".into(),
            value: "key\n".into(),
        }],
        ..file_config(&dir)
    };
    assert!(matches!(
        pocket.setup(config, quiet()),
        Err(PocketError::InvalidHeader { name }) if name == "X-Api-Key"
    ));
    assert!(!pocket.is_set_up());
}

#[test]
fn a_database_that_failed_to_open_at_launch_is_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    open(&dir).setup(file_config(&dir), quiet()).unwrap();
    // At launch the database can't be read (the phone not yet unlocked
    // since a restart, say)...
    let db = installed_db(&dir.path().join("data"));
    let aside = dir.path().join("aside.sqlite");
    std::fs::rename(&db, &aside).unwrap();
    let pocket = open(&dir);
    assert!(!pocket.is_set_up());
    // ...and later it can.
    std::fs::rename(&aside, &db).unwrap();
    assert!(pocket.is_set_up());
    assert!(
        !pocket
            .search_stops("pike".into(), 5)
            .unwrap()
            .stops
            .is_empty()
    );
}

#[test]
fn reset_leaves_the_app_not_set_up_while_queries_run() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    pocket.setup(file_config(&dir), quiet()).unwrap();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let querier = {
        let (pocket, stop) = (pocket.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let _ = pocket.search_stops("pike".into(), 5);
            }
        })
    };
    for _ in 0..100 {
        pocket.reset().unwrap();
        assert!(!pocket.is_set_up());
        pocket.setup(file_config(&dir), quiet()).unwrap();
    }
    stop.store(true, Ordering::Relaxed);
    querier.join().unwrap();
}

#[test]
fn links_that_failed_to_load_at_launch_are_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let config = file_config(&dir);
    open(&dir).setup(config.clone(), quiet()).unwrap();
    // At launch the links can't be read either (the phone not yet unlocked
    // since a restart)...
    let state = State::path(&dir.path().join("data"));
    let aside = dir.path().join("aside.json");
    std::fs::rename(&state, &aside).unwrap();
    let pocket = open(&dir);
    assert!(!pocket.is_set_up());
    // ...and later they can.
    std::fs::rename(&aside, &state).unwrap();
    assert!(pocket.is_set_up());
    assert_eq!(pocket.saved_config(), Some(config));
}

#[test]
fn empty_header_rows_are_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let config = FeedConfig {
        headers: vec![Header {
            name: " ".into(),
            value: String::new(),
        }],
        ..file_config(&dir)
    };
    let status = pocket.setup(config, quiet()).unwrap();
    assert!(status.config.headers.is_empty());
}

/// The app's two directories: its own (`work`) and the one shared with the
/// widget (`shared`, an App Group container on iOS).
fn open_split(dir: &tempfile::TempDir) -> Arc<Pocket> {
    Pocket::with_directories(
        dir.path().join("work").to_str().unwrap().into(),
        dir.path().join("shared").to_str().unwrap().into(),
        None,
    )
    .unwrap()
}

/// The widget's view of the shared directory.
fn reader(dir: &tempfile::TempDir) -> Arc<Pocket> {
    Pocket::reader(dir.path().join("shared").to_str().unwrap().into(), None).unwrap()
}

/// The names in `dir`, sorted; none if it's missing.
fn names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn setup_keeps_its_working_files_out_of_the_shared_directory() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, config) = feed_server();
    let pocket = open_split(&dir);
    let shared = dir.path().join("shared");
    // Whenever setup reports, the shared directory holds only finished
    // files: never the lock, the download, or a database being built.
    let seen = Arc::new(Mutex::new(Vec::new()));
    let listener = {
        let (shared, seen) = (shared.clone(), seen.clone());
        Arc::new(OnProgress(move |_: &SetupProgress| {
            lock(&seen).extend(names(&shared));
        }))
    };
    pocket.setup(config.clone(), listener).unwrap();
    let seen = lock(&seen).clone();
    assert!(
        seen.iter()
            .all(|n| is_db_file(n) || n.starts_with("state.json")),
        "{seen:?}"
    );
    assert_installed(&shared);
    assert_eq!(names(&dir.path().join("work")), [LOCK_FILE]);
    assert!(pocket.is_set_up());
    // An update swaps in the new schedule the same way.
    pocket.setup(config, quiet()).unwrap();
    assert_installed(&shared);
    assert!(
        !pocket
            .search_stops("pike".into(), 5)
            .unwrap()
            .stops
            .is_empty()
    );
}

#[test]
fn a_reader_shows_the_shared_schedule_with_realtime() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, config) = feed_server();
    open_split(&dir).setup(config.clone(), quiet()).unwrap();
    let widget = reader(&dir);
    assert!(widget.is_set_up());
    assert_eq!(widget.saved_config(), Some(config));
    let boards = widget
        .arrivals_for_stops(vec!["1000".into()], MONDAY_2PM, 60)
        .unwrap();
    assert_eq!(boards.len(), 1);
    assert_eq!(boards[0].realtime, RealtimeStatus::Available);
    assert!(widget.stop("1000".into()).unwrap().is_some());
}

#[test]
fn a_reader_catches_up_with_links_saved_after_the_schedule() {
    // Update Now moves the new schedule in, then saves its links: a widget
    // reading in between pairs the old links with the new schedule.
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared");
    let (_server, config) = feed_server();
    open_split(&dir).setup(config, quiet()).unwrap();
    let links = std::fs::read(State::path(&shared)).unwrap();
    let mut old = State::load(&shared, None).unwrap();
    old.source_hash = Some("the previous schedule".into());
    old.save(&shared, None).unwrap();

    let widget = reader(&dir);
    assert!(!widget.is_set_up());
    std::fs::write(State::path(&shared), links).unwrap();
    assert!(widget.is_set_up());
}

#[test]
fn a_reader_tells_links_it_cant_read_yet_from_ones_that_dont_match() {
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared");
    assert_eq!(reader(&dir).setup_state(), SetupState::NotSetUp);
    let (_server, config) = feed_server();
    let secrets = Arc::new(MemStore::default());
    Pocket::with_directories(
        dir.path().join("work").to_str().unwrap().into(),
        shared.to_str().unwrap().into(),
        Some(secrets.clone()),
    )
    .unwrap()
    .setup(config, quiet())
    .unwrap();
    let widget = || Pocket::reader(shared.to_str().unwrap().into(), Some(secrets.clone())).unwrap();
    assert_eq!(widget().setup_state(), SetupState::Ready);

    // The phone not yet unlocked since a restart: the key can't be read
    // yet, so try again soon.
    secrets.locked.store(true, Ordering::Relaxed);
    let locked = widget();
    assert_eq!(locked.setup_state(), SetupState::Unreadable);
    secrets.locked.store(false, Ordering::Relaxed);
    assert_eq!(locked.setup_state(), SetupState::Ready);

    // Links for another schedule (one from an older version, or a crash
    // between saving the two): not set up until the app sets up again.
    let saved = State::load(&shared, Some(&*secrets)).unwrap();
    let mut other = saved.clone();
    other.source_hash = Some("another schedule".into());
    other.save(&shared, Some(&*secrets)).unwrap();
    assert_eq!(widget().setup_state(), SetupState::Mismatched);

    // A schedule from an older version that isn't one this version reads.
    saved.save(&shared, Some(&*secrets)).unwrap();
    let links = std::fs::read(State::path(&shared)).unwrap();
    let db = installed_db(&shared);
    let schedule = std::fs::read(&db).unwrap();
    std::fs::write(&db, b"not a schedule").unwrap();
    let stale = widget();
    assert_eq!(stale.setup_state(), SetupState::Mismatched);
    // Remembered, not opened again on every call, until the links change.
    std::fs::write(&db, &schedule).unwrap();
    assert_eq!(stale.setup_state(), SetupState::Mismatched);
    assert!(!stale.is_set_up());
    std::fs::write(State::path(&shared), [&links[..], b"\n"].concat()).unwrap();
    assert_eq!(stale.setup_state(), SetupState::Ready);
}

#[test]
fn a_reader_never_writes() {
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared");
    // Nothing set up: the shared directory doesn't exist, and opening it
    // to read doesn't make it.
    let widget = reader(&dir);
    assert!(!widget.is_set_up());
    assert!(matches!(
        widget.setup(file_config(&dir), quiet()),
        Err(PocketError::Storage { .. })
    ));
    assert!(matches!(widget.reset(), Err(PocketError::Storage { .. })));
    assert!(!shared.exists());

    // Set up: reading changes nothing in it.
    open_split(&dir).setup(file_config(&dir), quiet()).unwrap();
    let before = names(&shared);
    let widget = reader(&dir);
    assert!(widget.is_set_up());
    assert!(widget.arrivals("1000".into(), MONDAY_2PM, 60).is_ok());
    assert!(widget.feed_status().is_ok());
    assert_eq!(names(&shared), before);
}

#[test]
fn a_reader_leaves_files_with_setups_names_alone() {
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join(DOWNLOAD_FILE), b"partial").unwrap();
    let _widget = reader(&dir);
    assert_eq!(names(&shared), [DOWNLOAD_FILE]);
}

#[test]
fn reset_deletes_the_shared_files_but_not_the_directory() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open_split(&dir);
    pocket.setup(file_config(&dir), quiet()).unwrap();
    let shared = dir.path().join("shared");
    // Something else in the shared directory (made mid-reset, say) neither
    // fails reset nor is deleted.
    std::fs::write(shared.join("other"), b"x").unwrap();
    pocket.reset().unwrap();
    assert!(!pocket.is_set_up());
    assert_eq!(names(&shared), ["other"]);
    assert!(!reader(&dir).is_set_up());
    assert!(!open_split(&dir).is_set_up());
    // And it sets up again.
    pocket.setup(file_config(&dir), quiet()).unwrap();
    assert!(reader(&dir).is_set_up());
}

#[test]
fn launch_clears_a_schedule_left_between_directories() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    // Killed after building the map, before moving it to the shared
    // directory.
    std::fs::write(work.join(LEGACY_DB_FILE), b"built").unwrap();
    // And a save of the links cut short, from before the split.
    std::fs::write(State::tmp_path(&work), b"{").unwrap();
    let pocket = open_split(&dir);
    assert!(!work.join(LEGACY_DB_FILE).exists());
    assert!(!State::tmp_path(&work).exists());
    assert!(!pocket.is_set_up());
}

#[test]
#[cfg(unix)]
fn one_directory_by_two_names_keeps_its_schedule() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("data");
    let link = dir.path().join("link");
    let config = file_config(&dir);
    Pocket::new(real.to_str().unwrap().into())
        .unwrap()
        .setup(config, quiet())
        .unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let pocket = Pocket::with_directories(
        real.to_str().unwrap().into(),
        link.to_str().unwrap().into(),
        None,
    )
    .unwrap();
    assert!(pocket.is_set_up());
}

#[test]
fn storage_counts_both_directories() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open_split(&dir);
    pocket.setup(file_config(&dir), quiet()).unwrap();
    let db = std::fs::metadata(installed_db(&dir.path().join("shared")))
        .unwrap()
        .len();
    std::fs::write(dir.path().join("work").join("extra"), vec![0u8; 1000]).unwrap();
    let used = pocket.feed_status().unwrap().storage_bytes;
    assert!(used >= db + 1000, "{used} < {db} + 1000");
}

#[test]
fn keys_stay_out_of_the_shared_links_and_go_with_start_over() {
    let dir = tempfile::tempdir().unwrap();
    let (server, config) = feed_server();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let store: Arc<crate::secret::MemStore> = Arc::default();
    let secrets = || Some(Arc::clone(&store) as Arc<dyn SecretStore>);
    let pocket = Pocket::open(data.clone(), data.clone(), true, secrets());
    pocket.setup(config.clone(), quiet()).unwrap();
    let links = std::fs::read_to_string(State::path(&data)).unwrap();
    assert!(!links.contains("\"k\""), "{links}");

    // The widget, with the same store, sends the key.
    let widget = Pocket::open(data.clone(), data.clone(), false, secrets());
    assert_eq!(widget.saved_config(), Some(config));
    lock(&server.requests).clear();
    widget.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    let requests = lock(&server.requests).clone();
    assert!(!requests.is_empty());
    assert!(
        requests
            .iter()
            .all(|(_, h)| h.contains(&"x-api-key: k".into())),
        "{requests:?}"
    );

    pocket.reset().unwrap();
    assert!(store.values.lock().unwrap().is_empty());
}

#[test]
fn keys_saved_before_the_store_move_into_it_at_launch() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, config) = feed_server();
    let data = dir.path().join("data");
    open(&dir).setup(config.clone(), quiet()).unwrap();
    let links = std::fs::read_to_string(State::path(&data)).unwrap();
    assert!(links.contains("\"k\""));

    let store: Arc<crate::secret::MemStore> = Arc::default();
    let pocket = Pocket::open(data.clone(), data.clone(), true, Some(store.clone()));
    assert_eq!(pocket.saved_config(), Some(config));
    assert!(pocket.is_set_up());
    let links = std::fs::read_to_string(State::path(&data)).unwrap();
    assert!(!links.contains("\"k\""), "{links}");
    assert_eq!(store.values.lock().unwrap().len(), 1);
}

#[test]
fn start_over_with_the_store_locked_fails_and_keeps_the_setup() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, config) = feed_server();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let store: Arc<crate::secret::MemStore> = Arc::default();
    let pocket = Pocket::open(data.clone(), data.clone(), true, Some(store.clone()));
    pocket.setup(config.clone(), quiet()).unwrap();
    store
        .locked
        .store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(pocket.reset().is_err());
    assert!(pocket.is_set_up());
    assert_eq!(pocket.saved_config(), Some(config));
}

#[test]
fn start_over_without_keys_does_not_need_the_store() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, mut config) = feed_server();
    config.headers.clear();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let store: Arc<crate::secret::MemStore> = Arc::default();
    let pocket = Pocket::open(data.clone(), data.clone(), true, Some(store.clone()));
    pocket.setup(config, quiet()).unwrap();
    store
        .locked
        .store(true, std::sync::atomic::Ordering::Relaxed);
    pocket.reset().unwrap();
    assert!(!pocket.is_set_up());
}

/// Runs `setup` on another thread, cancels it after a moment, and returns
/// its result and how long it took to stop once canceled.
fn cancel_soon(
    pocket: &Arc<Pocket>,
    config: FeedConfig,
) -> (Result<FeedStatus, PocketError>, Duration) {
    let running = pocket.clone();
    let setup = std::thread::spawn(move || running.setup(config, quiet()));
    std::thread::sleep(Duration::from_millis(300));
    let canceled_at = Instant::now();
    pocket.cancel_setup();
    let result = setup.join().unwrap();
    (result, canceled_at.elapsed())
}

#[test]
fn cancel_stops_a_setup_waiting_for_another_process() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    // Another process's setup holds the lock.
    let held = lock_file(&dir.path().join("data")).unwrap();
    held.lock().unwrap();
    let (result, took) = cancel_soon(&pocket, file_config(&dir));
    assert!(matches!(result, Err(PocketError::Canceled)), "{result:?}");
    assert!(took < Duration::from_secs(2), "{took:?}");
}

#[test]
fn cancel_stops_a_setup_waiting_for_a_silent_server() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    // Accepts the connection, then never answers.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/gtfs.zip", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let _conns: Vec<_> = listener.incoming().collect();
    });
    let config = FeedConfig {
        static_url: url,
        ..file_config(&dir)
    };
    let (result, took) = cancel_soon(&pocket, config);
    assert!(matches!(result, Err(PocketError::Canceled)), "{result:?}");
    assert!(took < Duration::from_secs(2), "{took:?}");
}

#[test]
fn the_first_board_after_setup_uses_setups_realtime_fetch() {
    let dir = tempfile::tempdir().unwrap();
    let pocket = open(&dir);
    let (_old, old_config) = feed_server();
    pocket.setup(old_config, quiet()).unwrap();
    // Another agency. A board shown during setup's last step still has
    // the old links, so it asks the cache for the old feed.
    let (new, new_config) = feed_server();
    let during = pocket.clone();
    let listener = Arc::new(OnProgress(move |p: &SetupProgress| {
        if matches!(p, SetupProgress::RealtimeChecked { .. }) {
            during.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
        }
    }));
    pocket.setup(new_config, listener).unwrap();
    assert_eq!(new.hits("/tu.pb"), 1);
    pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert_eq!(
        new.hits("/tu.pb"),
        1,
        "fetched again instead of using setup's"
    );
}

/// A pocket set up with `config`, opened afresh (as at the next launch),
/// so its real-time cache is empty.
fn relaunched_after_setup(dir: &tempfile::TempDir, config: FeedConfig) -> Arc<Pocket> {
    open(dir).setup(config, quiet()).unwrap();
    open(dir)
}

#[test]
fn start_over_doesnt_wait_for_a_stalled_realtime_fetch() {
    let dir = tempfile::tempdir().unwrap();
    let (server, config) = feed_server();
    let pocket = relaunched_after_setup(&dir, config);
    // About 6 s to send the feed.
    server.reply(
        "/tu.pb",
        Reply::slow(trip_updates(), 12, Duration::from_millis(500)),
    );
    let before = server.hits("/tu.pb");
    let board = pocket.clone();
    let shown = std::thread::spawn(move || board.arrivals("1000".into(), MONDAY_2PM, 35));
    while server.hits("/tu.pb") == before {
        std::thread::sleep(Duration::from_millis(10));
    }
    let started = Instant::now();
    pocket.reset().unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    // The board still gets an answer (from the schedule it opened).
    let _ = shown.join().unwrap();
}

#[test]
fn a_fetch_from_before_start_over_isnt_kept_or_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let (old, old_config) = feed_server();
    let pocket = relaunched_after_setup(&dir, old_config);
    old.reply(
        "/tu.pb",
        Reply::slow(trip_updates(), 6, Duration::from_millis(250)),
    );
    let before = old.hits("/tu.pb");
    let board = pocket.clone();
    let shown = std::thread::spawn(move || board.arrivals("1000".into(), MONDAY_2PM, 35));
    while old.hits("/tu.pb") == before {
        std::thread::sleep(Duration::from_millis(10));
    }
    // A new agency set up while the old feed is still arriving.
    pocket.reset().unwrap();
    let (new, new_config) = feed_server();
    new.reply("/tu.pb", Reply::status(503));
    pocket.setup(new_config, quiet()).unwrap();
    let _ = shown.join().unwrap();
    // The old agency's feed neither replaced the new check's result nor
    // its record.
    let status = pocket.feed_status().unwrap();
    assert!(
        matches!(
            status.last_realtime.as_ref().map(|c| &c.status),
            Some(RealtimeStatus::Unavailable { .. })
        ),
        "{status:?}"
    );
    let board = pocket.arrivals("1000".into(), MONDAY_2PM, 35).unwrap();
    assert!(
        matches!(board.realtime, RealtimeStatus::Unavailable { .. }),
        "{:?}",
        board.realtime
    );
    assert_eq!(new.hits("/tu.pb"), 1, "setup's check is reused");
}

/// The schedule databases in `dir`.
fn schedule_files(dir: &Path) -> Vec<String> {
    names(dir).into_iter().filter(|n| is_db_file(n)).collect()
}

#[test]
fn a_schedule_whose_links_couldnt_be_saved_leaves_the_previous_one() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let pocket = open(&dir);
    let before = pocket.setup(file_config(&dir), quiet()).unwrap();
    // Another schedule, whose links can't be saved (as on a full disk).
    let other = dir.path().join("other.zip");
    std::fs::write(
        &other,
        crate::testutil::gtfs_zip_with(|name, body| match name {
            "routes.txt" => body.replace("E Line", "E"),
            _ => body.to_owned(),
        }),
    )
    .unwrap();
    std::fs::create_dir(State::tmp_path(&data)).unwrap();
    let config = FeedConfig {
        static_url: format!("file://{}", other.display()),
        ..file_config(&dir)
    };
    assert!(pocket.setup(config, quiet()).is_err());
    std::fs::remove_dir(State::tmp_path(&data)).unwrap();
    // Still set up with the previous agency, now and after a relaunch, and
    // the unused schedule is cleared away.
    for pocket in [pocket, open(&dir)] {
        let status = pocket.feed_status().unwrap();
        assert_eq!(status.config, before.config);
        assert_eq!(status.imported_at, before.imported_at);
        assert!(
            !pocket
                .arrivals("1000".into(), MONDAY_2PM, 35)
                .unwrap()
                .arrivals
                .is_empty()
        );
    }
    assert_eq!(
        schedule_files(&data).len(),
        1,
        "{:?}",
        schedule_files(&data)
    );
}

/// The one schedule database in `shared`.
fn installed_db(shared: &Path) -> PathBuf {
    let files = schedule_files(shared);
    assert_eq!(files.len(), 1, "{files:?}");
    shared.join(&files[0])
}

/// `shared` holds just a schedule and its links.
fn assert_installed(shared: &Path) {
    let files = names(shared);
    assert!(
        files.len() == 2 && is_db_file(&files[0]) && files[1] == "state.json",
        "{files:?}"
    );
}

#[test]
fn a_schedule_installed_before_named_files_still_loads_and_updates() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    open(&dir).setup(file_config(&dir), quiet()).unwrap();
    // As an earlier version left it: `feed.sqlite`, links that don't name it.
    std::fs::rename(installed_db(&data), data.join(LEGACY_DB_FILE)).unwrap();
    let path = State::path(&data);
    let mut json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    json.as_object_mut().unwrap().remove("db_file");
    std::fs::write(&path, json.to_string()).unwrap();
    let pocket = open(&dir);
    assert!(pocket.is_set_up());
    assert_eq!(schedule_files(&data), [LEGACY_DB_FILE]);
    pocket.setup(file_config(&dir), quiet()).unwrap();
    let files = schedule_files(&data);
    assert!(files.len() == 1 && files[0] != LEGACY_DB_FILE, "{files:?}");
    assert!(
        !pocket
            .arrivals("1000".into(), MONDAY_2PM, 35)
            .unwrap()
            .arrivals
            .is_empty()
    );
}

/// Sets up real agencies from the catalog, then adds Swiftly's real-time
/// with a real key:
///
/// ```sh
/// SWIFTLY_KEYS=keys.toml cargo test -p oba-pocket-ffi -- --ignored swiftly
/// ```
///
/// where the file has `agencies="a,b"` (Swiftly's names for them) and
/// `key="…"`. Says nothing of the key or the agencies but how each went.
#[test]
#[ignore = "needs the network and a Swiftly key (SWIFTLY_KEYS=<file>)"]
fn swiftly_realtime_works_with_a_real_key() {
    let path = std::env::var("SWIFTLY_KEYS").expect("SWIFTLY_KEYS names the key file");
    let file = std::fs::read_to_string(path).expect("the key file is readable");
    let value = |name: &str| {
        file.lines()
            .filter_map(|line| line.split_once('='))
            .find(|(n, _)| n.trim() == name)
            .map(|(_, v)| v.trim().trim_matches('"').to_owned())
            .unwrap_or_else(|| panic!("the key file has no {name}"))
    };
    let (agencies, key) = (value("agencies"), value("key"));
    let catalog = crate::find_feeds(String::new(), None, u32::MAX);
    let mut checked = 0;
    for (i, agency) in agencies.split(',').map(str::trim).enumerate() {
        let feeds = crate::swiftly_realtime(agency.into(), key.clone());
        let listed = catalog.iter().find(|f| {
            f.keyed_realtime.as_ref().map(|k| &k.trip_updates_url)
                == feeds.trip_updates_url.as_ref()
        });
        let Some(listed) = listed else {
            println!("agency {i}: not in the catalog, skipped");
            continue;
        };
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(MemStore::default());
        let data = dir.path().join("data").to_str().unwrap().to_owned();
        let pocket = Pocket::with_directories(data.clone(), data, Some(store)).unwrap();
        let status = pocket.setup(listed.config.clone(), quiet());
        let Ok(status) = status else {
            println!("agency {i}: its schedule didn't set up, skipped");
            continue;
        };
        assert_ne!(
            status.last_realtime.map(|c| c.status),
            Some(RealtimeStatus::Available),
            "agency {i} has real-time without a key"
        );
        let status = pocket.set_realtime(feeds).unwrap();
        let realtime = status.last_realtime.map(|c| c.status);
        println!("agency {i}: {realtime:?}");
        assert_eq!(realtime, Some(RealtimeStatus::Available), "agency {i}");
        let saved = std::fs::read_to_string(dir.path().join("data/state.json")).unwrap();
        assert!(
            !saved.contains(&key),
            "agency {i}: the key is in state.json"
        );
        checked += 1;
    }
    assert!(checked > 0, "none of the agencies is in the catalog");
}
