//! `pocket.toml`: which feeds to read and which stops to show.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub feeds: Feeds,
    #[serde(default)]
    pub window: Window,
    pub stops: Vec<StopConfig>,
    /// What `oba-pocket parity` compares these stops with.
    pub parity: Option<Parity>,
}

/// The OneBusAway server that serves these feeds, for `oba-pocket parity`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parity {
    /// The server; Puget Sound's if left out.
    pub server: Option<String>,
    /// The server's agency ID, which prefixes its stop and trip IDs.
    pub agency_id: String,
}

/// Feed locations. Each is an `http(s)://` URL or a local file path.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feeds {
    /// The static GTFS zip.
    #[serde(rename = "static")]
    pub static_gtfs: String,
    pub trip_updates: Option<String>,
    pub vehicle_positions: Option<String>,
    /// Extra HTTP headers sent with every request, the schedule's
    /// included: for an agency whose schedule itself needs a key.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Extra HTTP headers (API keys) sent only with requests for the
    /// real-time feeds, never to the schedule's server.
    #[serde(default)]
    pub realtime_headers: BTreeMap<String, String>,
}

impl Feeds {
    /// What a request for a real-time feed carries: `headers`, and
    /// `realtime_headers` over them.
    pub fn headers_for_realtime(&self) -> BTreeMap<String, String> {
        let mut all = self.headers.clone();
        // One header whatever its case, as HTTP reads it.
        for (name, value) in &self.realtime_headers {
            all.retain(|n, _| !n.eq_ignore_ascii_case(name));
            all.insert(name.clone(), value.clone());
        }
        all
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub minutes_before: u32,
    pub minutes_after: u32,
}

impl Default for Window {
    fn default() -> Self {
        Window {
            minutes_before: 5,
            minutes_after: 35,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopConfig {
    pub stop_id: String,
    #[serde(default)]
    pub routes: Vec<String>,
    /// Shown instead of the stop's GTFS name, e.g. to tell apart the stops
    /// on either side of a street.
    pub title: Option<String>,
}

impl Config {
    pub fn parse(text: &str) -> Result<Config> {
        let config: Config = toml::from_str(text)?;
        if config.stops.is_empty() {
            bail!("add at least one [[stops]] entry");
        }
        Ok(config)
    }

    pub fn load(path: &Path) -> Result<Config> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("couldn't read config file {}", path.display()))?;
        Config::parse(&text).with_context(|| format!("invalid config file {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_full_config() {
        let c = Config::parse(
            r#"
            [feeds]
            static = "https://example.com/gtfs.zip"
            trip_updates = "https://example.com/tu.pb"
            vehicle_positions = "https://example.com/vp.pb"
            headers = { "x-api-key" = "secret" }
            realtime_headers = { "Authorization" = "realtime", "X-Api-Key" = "other" }

            [window]
            minutes_before = 2
            minutes_after = 60

            [[stops]]
            stop_id = "1000"
            routes = ["100", "200"]

            [[stops]]
            stop_id = "1001"
            title = "Main St (northbound)"
            "#,
        )
        .unwrap();
        assert_eq!(c.feeds.static_gtfs, "https://example.com/gtfs.zip");
        assert_eq!(
            c.feeds.trip_updates.as_deref(),
            Some("https://example.com/tu.pb")
        );
        assert_eq!(c.feeds.headers["x-api-key"], "secret");
        // The schedule gets `headers` alone; real-time, its own on top.
        assert_eq!(c.feeds.headers.len(), 1);
        assert_eq!(
            c.feeds.headers_for_realtime(),
            BTreeMap::from([
                ("Authorization".to_string(), "realtime".to_string()),
                ("X-Api-Key".to_string(), "other".to_string()),
            ])
        );
        assert_eq!(
            c.window,
            Window {
                minutes_before: 2,
                minutes_after: 60
            }
        );
        assert_eq!(c.stops[0].routes, ["100", "200"]);
        assert!(c.stops[1].routes.is_empty());
        assert_eq!(c.stops[0].title, None);
        assert_eq!(c.stops[1].title.as_deref(), Some("Main St (northbound)"));
    }

    #[test]
    fn names_the_onebusaway_server_to_check_against() {
        let stops = "[feeds]\nstatic = \"g.zip\"\n[[stops]]\nstop_id = \"1\"\n";
        assert_eq!(Config::parse(stops).unwrap().parity, None);
        let c = Config::parse(&format!("{stops}[parity]\nagency_id = \"29\"\n")).unwrap();
        assert_eq!(
            c.parity,
            Some(Parity {
                server: None,
                agency_id: "29".into()
            })
        );
        let c = Config::parse(&format!(
            "{stops}[parity]\nagency_id = \"1\"\nserver = \"https://oba.example\"\n"
        ))
        .unwrap();
        assert_eq!(
            c.parity.unwrap().server.as_deref(),
            Some("https://oba.example")
        );
        // A server without its agency ID can't be asked about a stop.
        assert!(
            Config::parse(&format!(
                "{stops}[parity]\nserver = \"https://oba.example\"\n"
            ))
            .is_err()
        );
    }

    #[test]
    fn real_time_and_window_are_optional() {
        let c = Config::parse("[feeds]\nstatic = \"g.zip\"\n[[stops]]\nstop_id = \"1\"\n").unwrap();
        assert_eq!(c.feeds.trip_updates, None);
        assert_eq!(c.window, Window::default());
    }

    #[test]
    fn needs_at_least_one_stop() {
        let err = Config::parse("stops = []\n[feeds]\nstatic = \"g.zip\"\n").unwrap_err();
        assert!(err.to_string().contains("[[stops]]"), "{err}");
    }

    #[test]
    fn rejects_typos() {
        assert!(
            Config::parse("[feeds]\nstatik = \"g.zip\"\n[[stops]]\nstop_id = \"1\"\n").is_err()
        );
    }

    #[test]
    fn the_example_config_parses() {
        let text = include_str!("../../../pocket.example.toml");
        let c = Config::parse(text).unwrap();
        assert!(c.feeds.static_gtfs.starts_with("https://"));
    }
}
