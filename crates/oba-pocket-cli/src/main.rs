//! `oba-pocket`: OneBusAway-style arrivals for your stops, straight from an
//! agency's GTFS and GTFS-RT feeds. No OneBusAway server required.

mod alerts;
mod config;
mod feed_db;
mod fetch;
mod gtfs_zip;
mod index_cache;
mod json;
mod parity;
mod schedule;
mod screen_png;

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use oba_pocket_core::alerts::Place;
use oba_pocket_core::display::{KEEP_PER_ROUTE, Snapshot};
use oba_pocket_core::lcd::{self, Geometry};
use oba_pocket_core::screen::{AlertStyle, Board, Panel, TimeStyle};
use oba_pocket_core::{Index, Realtime, StopFilter, arrivals, render};

use crate::alerts::Notice;
use crate::config::Config;
use crate::schedule::Schedule;

#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Config file listing your feeds and stops.
    #[arg(short, long, default_value = "pocket.toml")]
    config: PathBuf,
    /// Where to cache the downloaded static GTFS zip.
    #[arg(long)]
    cache_dir: Option<PathBuf>,
    /// Re-download the static GTFS zip even if the cached copy is fresh.
    #[arg(long)]
    refresh: bool,
    /// Keep running, refreshing real-time data every N seconds (the board
    /// only, not with a subcommand).
    #[arg(long, value_name = "SECONDS", num_args = 0..=1, default_missing_value = "30")]
    watch: Option<u64>,
    /// Pretend it is this unix time (for testing and comparisons).
    #[arg(long, value_name = "UNIX_TIME", hide = true)]
    now: Option<i64>,
    /// Print arrivals as JSON instead of a board.
    #[arg(long)]
    json: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Compare arrivals with a OneBusAway server's, and fail above a
    /// mismatch rate.
    Parity(parity::ParityArgs),
    /// Write the schedule index for your stops to a file, e.g. to embed in
    /// the ESP32 firmware.
    ExportIndex {
        /// Where to write the index (`.obax`).
        path: PathBuf,
    },
    /// Draw the pixel board to a PNG: by default the ESP32's 250x122
    /// tricolor e-ink, or a display of any size.
    Screen {
        /// Where to write the PNG.
        path: PathBuf,
        /// Scale each panel pixel up by this much.
        #[arg(long, default_value = "3", value_parser = clap::value_parser!(u32).range(1..=32))]
        scale: u32,
        /// The display's size in pixels, e.g. 128x64 for a small OLED.
        #[arg(long, value_name = "WxH", value_parser = parse_size)]
        size: Option<(u32, u32)>,
        /// A two-colour display: alerts (late, canceled) are drawn inverted
        /// rather than in red.
        #[arg(long)]
        mono: bool,
        /// Count down minutes (`5 min`), as a display that redraws often
        /// would, instead of clock times (`2:07`).
        #[arg(long)]
        countdown: bool,
    },
    /// Print the screens a character LCD steps through.
    Lcd {
        /// Columns and rows (at least 2), e.g. 20x4.
        #[arg(long, value_name = "COLSxROWS", default_value = "16x2", value_parser = parse_lcd_size)]
        size: (u32, u32),
    },
    #[command(flatten)]
    Db(feed_db::DbCommand),
}

/// `COLSxROWS` with at least 2 rows: the layout always uses a row for the
/// stop's name and one for a route.
fn parse_lcd_size(s: &str) -> Result<(u32, u32), String> {
    let (cols, rows) = parse_size(s)?;
    if rows < 2 {
        return Err(format!("a character LCD needs at least 2 rows, not {rows}"));
    }
    Ok((cols, rows))
}

/// `WxH` (or `COLSxROWS`) as two positive numbers.
fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s
        .split_once(['x', 'X'])
        .ok_or("expected WxH (or COLSxROWS), e.g. 128x64 or 16x2")?;
    let n = |v: &str| match v.trim().parse::<u32>() {
        Ok(n) if (1..=4096).contains(&n) => Ok(n),
        _ => Err(format!("{v:?} isn't a size from 1 to 4096")),
    };
    Ok((n(w)?, n(h)?))
}

fn main() {
    if let Err(e) = run(Cli::parse()) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    if cli.watch.is_some() && cli.command.is_some() {
        anyhow::bail!("--watch only refreshes the board: leave out the subcommand, or --watch");
    }
    let config = Config::load(&cli.config)?;
    let cache_dir = match &cli.cache_dir {
        Some(dir) => dir.clone(),
        None => dirs::cache_dir()
            .context("no cache directory on this system; pass --cache-dir")?
            .join("oba-pocket"),
    };
    // The feed database commands don't need the configured stops' index.
    if let Some(Command::Db(command)) = &cli.command {
        return run_db(command, &cli, &config, &cache_dir);
    }

    // Before the schedule is downloaded: a parity check that doesn't know
    // its agency shouldn't take a minute to say so.
    let parity_target = match &cli.command {
        Some(Command::Parity(args)) => Some(parity::Target::new(args, config.parity.as_ref())?),
        _ => None,
    };

    let filters: Vec<StopFilter> = config
        .stops
        .iter()
        .map(|s| StopFilter {
            stop_id: s.stop_id.clone(),
            routes: s.routes.clone(),
            title: s.title.clone(),
        })
        .collect();
    let window = (config.window.minutes_before, config.window.minutes_after);

    let started = Instant::now();
    let source = schedule::Source {
        static_gtfs: config.feeds.static_gtfs.clone(),
        headers: config.feeds.headers.clone(),
        cache_dir,
        filters: filters.clone(),
    };
    let mut schedule = Schedule::open(source, cli.refresh, SystemTime::now())?;
    if started.elapsed() > Duration::from_secs(2) {
        eprintln!(
            "Loaded the schedule in {:.1}s",
            started.elapsed().as_secs_f64()
        );
    }

    if let Some(Command::ExportIndex { path }) = &cli.command {
        let mut store = oba_pocket_core::file::FileStore::new(path.clone());
        oba_pocket_core::save_index(&mut store, &schedule.index, schedule.header())
            .with_context(|| format!("couldn't write {}", path.display()))?;
        eprintln!(
            "Wrote the index for {} stops to {}",
            schedule.index.stops.len(),
            path.display()
        );
        return Ok(());
    }

    // The one-shot commands work from a single snapshot of arrivals.
    if let Some(command) = &cli.command {
        let index = &schedule.index;
        let now = cli.now.unwrap_or_else(unix_now);
        let (realtime, failures) = realtime_feeds(&config, index);
        let per_stop = arrivals::for_stops(index, &realtime, now, window.0, window.1);
        if matches!(command, Command::Parity(_)) && !failures.is_empty() {
            // The schedule alone against the server's predictions would
            // read as a prediction bug, or pass without checking one.
            let why: Vec<String> = failures.iter().map(|f| format!("{f:#}")).collect();
            bail!("parity needs the real-time feeds: {}", why.join("; "));
        }
        failures.iter().for_each(warn_no_realtime);
        match command {
            Command::Parity(args) => {
                let target = parity_target.as_ref().expect("resolved above");
                return parity::run(args, target, index, &filters, &per_stop, now, window);
            }
            Command::Screen {
                path,
                scale,
                size,
                mono,
                countdown,
            } => {
                let mut panel = match size {
                    Some((w, h)) => Panel::new(
                        embedded_graphics_core::geometry::Size::new(*w, *h),
                        TimeStyle::Clock,
                    ),
                    None => Panel::FEATHERWING_213,
                };
                if *mono {
                    panel.layout.alert = AlertStyle::Inverse;
                }
                let board = if *countdown {
                    // As a display that redraws between polls would: from a
                    // snapshot of the poll's buses.
                    panel.time = TimeStyle::Countdown;
                    // One route can fill the board.
                    let keep = panel.rows_that_fit(1);
                    let snapshot = Snapshot::for_index(index, &per_stop, now, window.1, keep);
                    Board::for_snapshot(&snapshot, now, &panel)
                } else {
                    Board::for_index(index, &per_stop, now, window.1, &panel)
                };
                screen_png::write(&board, &panel, now, *scale, path)?;
                eprintln!("Wrote {}", path.display());
                return Ok(());
            }
            Command::Lcd { size: (cols, rows) } => {
                let geometry = Geometry {
                    cols: *cols as usize,
                    rows: *rows as usize,
                    ..Geometry::LCD_1602
                };
                let snapshot = Snapshot::for_index(index, &per_stop, now, window.1, KEEP_PER_ROUTE);
                let edge = format!("+{}+", "-".repeat(geometry.cols));
                let mut out = String::new();
                for screen in lcd::screens(&snapshot, now, geometry) {
                    out += &edge;
                    out.push('\n');
                    for row in screen {
                        out += &format!("|{row}|\n");
                    }
                }
                out += &edge;
                println!("{out}");
                return Ok(());
            }
            Command::ExportIndex { .. } | Command::Db(_) => unreachable!("handled above"),
        }
    }

    let places_of = |schedule: &Schedule| match config.feeds.alerts {
        Some(_) => alerts::places(&schedule.zip, &schedule.index),
        None => Vec::new(),
    };
    let mut places = places_of(&schedule);
    let mut previous = Realtime::default();
    loop {
        if cli.watch.is_some() {
            match schedule.refresh_if_due(SystemTime::now()) {
                Ok(true) => {
                    eprintln!("Loaded a new schedule.");
                    places = places_of(&schedule);
                }
                Ok(false) => {}
                Err(e) => eprintln!("warning: keeping the current schedule: {e:#}"),
            }
        }
        let index = &schedule.index;
        let now = cli.now.unwrap_or_else(unix_now);
        let mut realtime = fetch_realtime(&config, index);
        // Like OneBusAway, keep predicting a trip for a few minutes after it
        // drops out of the feed.
        realtime.merge_previous(std::mem::take(&mut previous), now);
        let per_stop = arrivals::for_stops(index, &realtime, now, window.0, window.1);
        let notices = alerts::for_stops(&config.feeds, index, &places, now);
        let mut out = String::new();
        if cli.watch.is_some() && !cli.json {
            out.push_str("\x1b[2J\x1b[H");
        }
        out += &board(index, &per_stop, &notices, now, window.1, cli.json)?;
        print!("{out}");
        std::io::stdout().flush()?;

        previous = realtime;
        match cli.watch {
            Some(secs) => std::thread::sleep(Duration::from_secs(secs.max(5))),
            None => return Ok(()),
        }
    }
}

/// Runs a feed database command.
fn run_db(
    command: &feed_db::DbCommand,
    cli: &Cli,
    config: &Config,
    cache_dir: &std::path::Path,
) -> Result<()> {
    use feed_db::DbCommand;
    let db_path = |db: &feed_db::DbArg| db.path(cache_dir, &config.feeds.static_gtfs);
    let now = cli.now.unwrap_or_else(unix_now);
    match command {
        DbCommand::ImportDb { db } => feed_db::import(config, cache_dir, &db_path(db), cli.refresh),
        DbCommand::StopsNear(args) => {
            feed_db::stops_near(&feed_db::open(&db_path(&args.db))?, args, now, cli.json)
        }
        DbCommand::SearchStops { query, limit, db } => {
            feed_db::search(&feed_db::open(&db_path(db))?, query, *limit, cli.json)
        }
        DbCommand::Arrivals { stops, db } => {
            let filters: Vec<StopFilter> = stops
                .iter()
                .map(|id| StopFilter {
                    stop_id: id.clone(),
                    routes: Vec::new(),
                    title: None,
                })
                .collect();
            let db = feed_db::open(&db_path(db))?;
            let index = db.index_for_stops(&filters)?;
            let realtime = fetch_realtime(config, &index);
            let (before, after) = (config.window.minutes_before, config.window.minutes_after);
            let per_stop = arrivals::for_stops(&index, &realtime, now, before, after);
            let places: Vec<_> = index
                .stops
                .iter()
                .map(|s| db.alert_place(&s.id).unwrap_or_else(|_| Place::stop(&s.id)))
                .collect();
            let notices = alerts::for_stops(&config.feeds, &index, &places, now);
            print!(
                "{}",
                board(&index, &per_stop, &notices, now, after, cli.json)?
            );
            Ok(())
        }
    }
}

/// The arrivals board for every stop in `index`: text, or JSON.
fn board(
    index: &Index,
    per_stop: &[Vec<arrivals::Arrival<'_>>],
    notices: &[Vec<Notice>],
    now: i64,
    minutes_after: u32,
    as_json: bool,
) -> Result<String> {
    if as_json {
        return Ok(serde_json::to_string(&json::board(index, per_stop, notices, now))? + "\n");
    }
    let mut out = String::new();
    for (i, (stop, list)) in index.stops.iter().zip(per_stop).enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out += &render::board(
            &stop.name,
            &stop.id,
            list,
            now,
            index.timezone,
            minutes_after,
        );
        // Without an alerts feed there are no lists at all.
        for notice in notices.get(i).into_iter().flatten() {
            out += &notice.line();
        }
    }
    Ok(out)
}

/// Fetches and decodes the configured real-time feeds. Failures are reported
/// and the board falls back to the schedule.
fn fetch_realtime(config: &Config, index: &Index) -> Realtime {
    let (rt, failures) = realtime_feeds(config, index);
    failures.iter().for_each(warn_no_realtime);
    rt
}

fn warn_no_realtime(failure: &anyhow::Error) {
    eprintln!("warning: no real-time data, showing schedule: {failure:#}");
}

/// The configured real-time feeds, decoded, and why any of them couldn't be.
fn realtime_feeds(config: &Config, index: &Index) -> (Realtime, Vec<anyhow::Error>) {
    let mut rt = Realtime::default();
    let mut failures = Vec::new();
    let feeds = [&config.feeds.trip_updates, &config.feeds.vehicle_positions];
    for src in feeds.into_iter().flatten() {
        // Decode while downloading: the body is never held in memory whole.
        // A feed that fails partway (a dropped connection, a corrupt entity)
        // contributes nothing; the core rolls it back.
        let result = fetch::open(src, &config.feeds.headers).and_then(|body| {
            rt.decode_feed_for(oba_pocket_core::file::ReadSource(body), index)
                .with_context(|| format!("decoding {src}"))
        });
        failures.extend(result.err());
    }
    (rt, failures)
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
