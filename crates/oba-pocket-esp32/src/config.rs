//! `cfg.toml`, compiled into the firmware: Wi-Fi, real-time feeds, and the
//! arrivals window. The stops come from the embedded schedule index.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use oba_pocket_core::Window;
use serde::Deserialize;

const CFG: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/cfg.toml"));

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub wifi: Wifi,
    pub feeds: Feeds,
    #[serde(default)]
    pub window: Window,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wifi {
    pub ssid: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feeds {
    pub trip_updates: Option<String>,
    pub vehicle_positions: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

impl Config {
    pub fn load() -> Result<Config> {
        toml::from_str(CFG).context("cfg.toml")
    }
}
