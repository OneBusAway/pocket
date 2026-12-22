//! The live schedule index, and keeping it current while `--watch` runs.
//!
//! A desk display may run for weeks, and agencies publish new schedules
//! several times a year. When trip IDs change, real-time updates stop
//! matching the old index and the board quietly falls back to scheduled
//! times. So the watch loop re-checks the static feed every
//! [`CHECK_INTERVAL`] and swaps in a new index once it has built
//! successfully (design doc §6.2: a bad download keeps the current schedule).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use anyhow::Result;
use oba_pocket_core::{Index, IndexHeader, StopFilter};

use crate::{fetch, index_cache};

/// How often a long-running board re-checks the static feed. A URL is only
/// re-downloaded once the cached zip is older than [`fetch::STATIC_MAX_AGE`]
/// (and then with a conditional GET); a local file is picked up as soon as
/// it changes.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Where the static feed comes from and which stops to keep.
#[derive(Debug, Clone)]
pub struct Source {
    pub static_gtfs: String,
    pub headers: BTreeMap<String, String>,
    pub cache_dir: PathBuf,
    pub filters: Vec<StopFilter>,
}

/// The current index and when the feed was last checked.
#[derive(Debug)]
pub struct Schedule {
    pub index: Index,
    /// The static zip the index is from.
    pub zip: PathBuf,
    header: IndexHeader,
    source: Source,
    checked_at: SystemTime,
}

impl Schedule {
    /// Fetches (or reuses) the static zip and loads or builds its index.
    pub fn open(source: Source, refresh: bool, now: SystemTime) -> Result<Self> {
        let zip = fetch::static_zip(
            &source.static_gtfs,
            &source.headers,
            &source.cache_dir,
            refresh,
            now,
        )?;
        let index_path = index_cache::index_path(&source.cache_dir, &source.static_gtfs);
        let (index, header, _) = index_cache::load_or_build(&zip, &source.filters, &index_path)?;
        Ok(Schedule {
            index,
            zip,
            header,
            source,
            checked_at: now,
        })
    }

    /// The current index's header.
    pub fn header(&self) -> IndexHeader {
        self.header
    }

    /// Re-checks the static feed if [`CHECK_INTERVAL`] has passed since the
    /// last check, and replaces the index if the feed changed. Returns
    /// whether it did. On error the current index stays, and the next check
    /// is a full interval later.
    pub fn refresh_if_due(&mut self, now: SystemTime) -> Result<bool> {
        let due = now
            .duration_since(self.checked_at)
            .is_ok_and(|age| age >= CHECK_INTERVAL);
        if !due {
            return Ok(false);
        }
        self.checked_at = now;
        let s = &self.source;
        let zip = fetch::static_zip(&s.static_gtfs, &s.headers, &s.cache_dir, false, now)?;
        if index_cache::fingerprint(&zip, &s.filters)? == self.header.feed_hash {
            return Ok(false);
        }
        let index_path = index_cache::index_path(&s.cache_dir, &s.static_gtfs);
        let (index, header, _) = index_cache::load_or_build(&zip, &s.filters, &index_path)?;
        self.index = index;
        self.header = header;
        self.zip = zip;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index_cache::tests::write_fixture_zip;

    fn source(dir: &std::path::Path) -> Source {
        Source {
            static_gtfs: dir.join("gtfs.zip").display().to_string(),
            headers: BTreeMap::new(),
            cache_dir: dir.join("cache"),
            filters: vec![StopFilter {
                stop_id: "1000".into(),
                routes: vec![],
                title: None,
            }],
        }
    }

    const RENAMED: &str = "stop_id,stop_name\n1000,New Name\n1001,x\n999,y\n";

    #[test]
    fn picks_up_a_new_schedule_only_once_a_check_is_due() {
        let dir = tempfile::tempdir().unwrap();
        write_fixture_zip(&dir.path().join("gtfs.zip"), None);
        let t0 = SystemTime::now();
        let mut s = Schedule::open(source(dir.path()), false, t0).unwrap();
        assert_eq!(s.index.stops[0].name, "3rd Ave & Pike St");

        write_fixture_zip(&dir.path().join("gtfs.zip"), Some(RENAMED));
        let soon = t0 + CHECK_INTERVAL / 2;
        assert!(!s.refresh_if_due(soon).unwrap());
        assert_eq!(s.index.stops[0].name, "3rd Ave & Pike St");

        let later = t0 + CHECK_INTERVAL;
        assert!(s.refresh_if_due(later).unwrap());
        assert_eq!(s.index.stops[0].name, "New Name");
        // Nothing changed since: the next check keeps the index.
        assert!(!s.refresh_if_due(later + CHECK_INTERVAL).unwrap());
    }

    #[test]
    fn a_bad_new_schedule_keeps_the_current_one() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("gtfs.zip");
        write_fixture_zip(&zip, None);
        let t0 = SystemTime::now();
        let mut s = Schedule::open(source(dir.path()), false, t0).unwrap();

        std::fs::write(&zip, "<html>503 Service Unavailable</html>").unwrap();
        assert!(s.refresh_if_due(t0 + CHECK_INTERVAL).is_err());
        assert_eq!(s.index.stops[0].name, "3rd Ave & Pike St");
        // Not retried until the next interval.
        assert!(
            !s.refresh_if_due(t0 + CHECK_INTERVAL + CHECK_INTERVAL / 2)
                .unwrap()
        );

        write_fixture_zip(&zip, Some(RENAMED));
        assert!(s.refresh_if_due(t0 + 2 * CHECK_INTERVAL).unwrap());
        assert_eq!(s.index.stops[0].name, "New Name");
    }
}
