//! Drives the app's API from the terminal, as the iPhone app would, against
//! a real agency (King County Metro by default):
//!
//! ```sh
//! cargo run --release -p oba-pocket-ffi --example drive -- <data-dir> [static-zip-url | --edge-cases] [--stop=<id>]
//! ```
//!
//! Sets up (unless already set up), then lists stops in downtown Seattle,
//! searches for "pike", and shows arrivals (and service alerts) at stop 431,
//! or at `--stop`'s.
//!
//! With `--edge-cases` instead of a URL, tries what can go wrong: a link
//! that isn't one, a missing zip, a real-time feed that's down, and
//! canceling partway through the download.

use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use oba_pocket_ffi::{FeedConfig, Pocket, SetupListener, SetupProgress, seattle_preset};

#[derive(Debug)]
struct Print {
    started: Instant,
}

impl SetupListener for Print {
    fn on_progress(&self, progress: SetupProgress) {
        let t = self.started.elapsed().as_secs_f64();
        match progress {
            SetupProgress::Downloading { bytes, total_bytes } => {
                let total = total_bytes.map_or("?".into(), |t| format!("{:.1}", t as f64 / 1e6));
                eprint!(
                    "\r[{t:5.1}s] Downloading the schedule: {:.1} of {total} MB   ",
                    bytes as f64 / 1e6
                );
            }
            SetupProgress::Building { fraction } => {
                eprint!(
                    "\r[{t:5.1}s] Building the stop map: {:.0}%                 ",
                    fraction * 100.0
                );
            }
            other => eprintln!("\n[{t:5.1}s] {other:?}"),
        }
    }
}

/// Cancels setup once a megabyte has downloaded.
#[derive(Debug)]
struct CancelAfterAMegabyte(Arc<Pocket>);

impl SetupListener for CancelAfterAMegabyte {
    fn on_progress(&self, progress: SetupProgress) {
        if let SetupProgress::Downloading { bytes, .. } = progress
            && bytes > 1_000_000
        {
            eprintln!("Canceling at {bytes} bytes");
            self.0.cancel_setup();
        }
    }
}

fn edge_cases(dir: String) -> Result<(), Box<dyn std::error::Error>> {
    let pocket = Pocket::new(dir)?;
    pocket.reset()?;
    let attempt = |label: &str, config: FeedConfig| {
        let started = Instant::now();
        let result = pocket.setup(config, Arc::new(Print { started }));
        let t = started.elapsed();
        match result {
            Ok(status) => println!(
                "\n{label}: set up in {t:?}, real-time {:?}",
                status.last_realtime
            ),
            Err(e) => println!("\n{label}: {e:?} in {t:?}\n  rider sees: {e}"),
        }
    };
    let preset = seattle_preset();
    for (label, url) in [
        ("Not a link", "metro.kingcounty.gov/GTFS"),
        (
            "Missing zip",
            "https://metro.kingcounty.gov/GTFS/no-such-feed.zip",
        ),
        ("A web page, not a zip", "https://metro.kingcounty.gov/"),
        ("No such host", "https://gtfs.invalid/google_transit.zip"),
    ] {
        let config = FeedConfig {
            static_url: url.into(),
            ..preset.clone()
        };
        attempt(label, config);
    }
    let started = Instant::now();
    let result = pocket.setup(
        preset.clone(),
        Arc::new(CancelAfterAMegabyte(Arc::clone(&pocket))),
    );
    println!(
        "\nCanceled download: {result:?} after {:?}; set up: {}",
        started.elapsed(),
        pocket.is_set_up()
    );
    let down = FeedConfig {
        trip_updates_url: Some(
            "https://s3.amazonaws.com/kcm-alerts-realtime-prod/no-such-feed.pb".into(),
        ),
        ..preset
    };
    attempt("Real-time down", down);
    let board = pocket.arrivals("431".into(), unix_now(), 35)?;
    println!(
        "Arrivals at 431 with real-time down: {} buses, real-time {:?}, first {:?}",
        board.arrivals.len(),
        board.realtime,
        board.arrivals.first().map(|a| a.status)
    );
    Ok(())
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (stops, rest): (Vec<String>, Vec<String>) = std::env::args()
        .skip(1)
        .partition(|arg| arg.starts_with("--stop="));
    let stop = stops.first().map_or("431", |arg| &arg["--stop=".len()..]);
    let mut args = rest.into_iter();
    let dir = args
        .next()
        .ok_or("usage: drive <data-dir> [static-zip-url | --edge-cases] [--stop=<id>]")?;
    let mut config = seattle_preset();
    match args.next() {
        Some(flag) if flag == "--edge-cases" => return edge_cases(dir),
        Some(url) => config.static_url = url,
        None => {}
    }
    let pocket = Pocket::new(dir)?;
    if !pocket.is_set_up() {
        let listener = Arc::new(Print {
            started: Instant::now(),
        });
        pocket.setup(config, listener)?;
    }
    println!("{:#?}", pocket.feed_status()?);
    println!("Map starts at {:?}", pocket.map_region()?);

    let started = Instant::now();
    let downtown = pocket.stops_in_bounds(47.6047, 47.6147, -122.3428, -122.3328, 50)?;
    println!(
        "\n{} stops around 47.6097,-122.3378 (limit exceeded: {}) in {:?}",
        downtown.stops.len(),
        downtown.limit_exceeded,
        started.elapsed()
    );
    for s in downtown.stops.iter().take(5) {
        println!("  {} {} [{}]", s.id, s.name, s.routes.join(", "));
    }

    let found = pocket.search_stops("pike".into(), 5)?;
    println!("\nSearch \"pike\" (more: {}):", found.limit_exceeded);
    for s in &found.stops {
        println!("  {} {:?} {}", s.id, s.code, s.name);
    }

    let now = unix_now();
    for round in 1..=2 {
        let started = Instant::now();
        let board = pocket.arrivals(stop.into(), now, 35)?;
        println!(
            "\nArrivals at {} {} (round {round}, {:?}; real-time: {:?}):",
            board.stop_id,
            board.stop_name,
            started.elapsed(),
            board.realtime
        );
        if round == 1 {
            for alert in &board.alerts {
                println!("  ! {} ({:?})", alert.title, alert.url);
                if let Some(body) = &alert.body {
                    println!("      {}", body.replace('\n', "\n      "));
                }
            }
            for a in &board.arrivals {
                println!(
                    "  {:>6} {:<28} {:>3} min  {:?}",
                    a.route_name, a.headsign, a.minutes_until, a.status
                );
            }
        }
    }
    Ok(())
}
