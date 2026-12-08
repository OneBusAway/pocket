//! The rider's feed choice, and what the app remembers between launches.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::PocketError;
use crate::net::Validators;
use crate::realtime::Access;
use crate::secret::SecretStore;

/// The secret store's name for the headers' values: a [`SavedValues`], in
/// JSON.
const HEADER_VALUES: &str = "feed-headers";

/// What the store keeps as [`HEADER_VALUES`]: the values, and the links
/// they belong to.
#[derive(Serialize, Deserialize)]
struct SavedValues {
    owner: String,
    values: Vec<String>,
}

/// An extra HTTP header sent with every feed request, such as an API key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Header {
    pub name: String,
    pub value: String,
}

/// Where in a request a key goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum KeyPlacement {
    /// An HTTP header: `Authorization: <key>`.
    Header,
    /// A parameter added to the link: `?api_key=<key>`.
    Query,
}

/// A key for an agency's real-time feeds, sent only with requests for
/// them: the schedule is often on another server, which mustn't see it.
/// It is Trip Updates' key. Service Alerts get it too only from the same
/// server (or when there are no Trip Updates for it to belong to).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct FeedKey {
    pub placement: KeyPlacement,
    /// The header's or parameter's name: `Authorization`, `api_key`.
    pub name: String,
    /// The key itself.
    pub value: String,
}

/// Where an agency publishes its feeds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct FeedConfig {
    /// The static GTFS zip: an `https://` link (or, for testing, a
    /// `file://` URL or absolute path).
    pub static_url: String,
    /// GTFS-Realtime Trip Updates, for predicted times.
    pub trip_updates_url: Option<String>,
    /// Sent with every request to these feeds.
    pub headers: Vec<Header>,
    /// GTFS-Realtime Service Alerts: detours, closed stops, and the like.
    /// Last, and optional to give, so code written before it existed still
    /// builds a `FeedConfig`.
    #[serde(default)]
    #[uniffi(default = None)]
    pub alerts_url: Option<String>,
    /// Sent with requests for Trip Updates and Service Alerts, and never
    /// for the schedule. Optional to give, like `alerts_url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[uniffi(default = None)]
    pub realtime_key: Option<FeedKey>,
}

/// King County Metro (Seattle), the preset on the Welcome screen.
#[uniffi::export]
pub fn seattle_preset() -> FeedConfig {
    FeedConfig {
        static_url: "https://metro.kingcounty.gov/GTFS/google_transit.zip".into(),
        trip_updates_url: Some(
            "https://s3.amazonaws.com/kcm-alerts-realtime-prod/tripupdates.pb".into(),
        ),
        alerts_url: Some("https://s3.amazonaws.com/kcm-alerts-realtime-prod/alerts.pb".into()),
        headers: Vec::new(),
        realtime_key: None,
    }
}

impl FeedConfig {
    /// Whether these links carry anything to keep in the secret store.
    pub fn has_secrets(&self) -> bool {
        !self.headers.is_empty() || self.realtime_key.is_some()
    }

    /// What a request for `link`, one of the real-time feeds, carries: the
    /// headers every feed gets, and the real-time key where it goes, if
    /// `link` is on the server the key is for (Trip Updates', when there
    /// are any). The key wins over a header of the same name.
    pub fn realtime_access(&self, link: &str) -> Access {
        let mut access = Access {
            headers: self.headers.clone(),
            query: None,
        };
        let for_this_server = self.trip_updates_url.as_deref().is_none_or(|trip_updates| {
            oba_pocket_core::redirect::keeps_headers(trip_updates.trim(), link.trim())
        });
        match self.realtime_key.as_ref().filter(|_| for_this_server) {
            Some(key) if key.placement == KeyPlacement::Header => {
                access
                    .headers
                    .retain(|h| !h.name.eq_ignore_ascii_case(&key.name));
                access.headers.push(Header {
                    name: key.name.clone(),
                    value: key.value.clone(),
                });
            }
            Some(key) => access.query = Some((key.name.clone(), key.value.clone())),
            None => {}
        }
        access
    }

    /// The preset as it was saved before it had a Service Alerts link:
    /// those riders get the link without setting up again. Only for links
    /// saved before there was one to give: a rider who since left it blank
    /// meant to.
    fn with_the_presets_alerts(self) -> FeedConfig {
        let preset = seattle_preset();
        let saved_before_alerts = FeedConfig {
            alerts_url: None,
            ..preset.clone()
        };
        if self == saved_before_alerts {
            preset
        } else {
            self
        }
    }
}

/// How a real-time check went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum RealtimeStatus {
    /// The feed has no Trip Updates link: times are from the schedule.
    NotConfigured,
    /// Trip Updates downloaded and decoded.
    Available,
    /// Trip Updates failed; times fall back to the schedule.
    Unavailable {
        /// Missing from a check saved before reasons were data (it was a
        /// sentence then): read as the most general one.
        #[serde(default)]
        reason: RealtimeProblem,
    },
}

/// Why Trip Updates are unavailable, for the apps to tell riders in their
/// language (or in English, with [`realtime_problem_message`]).
///
/// [`realtime_problem_message`]: crate::error::realtime_problem_message
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum RealtimeProblem {
    /// The feed downloaded but is too big or isn't GTFS-realtime.
    #[default]
    Unreadable,
    /// The phone couldn't reach the server.
    Offline,
    /// The server answered with an error status.
    ServerError { status: u16 },
    /// The Trip Updates link isn't a web address.
    InvalidUrl { url: String },
    /// A custom header can't be sent.
    InvalidHeader { name: String },
}

/// The most recent real-time fetch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct RealtimeCheck {
    /// Unix time of the fetch.
    pub checked_at: i64,
    pub status: RealtimeStatus,
}

/// What the app keeps in `state.json`: written once setup succeeds, so its
/// presence (with the database) means the app is set up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub config: FeedConfig,
    #[serde(default)]
    pub last_realtime: Option<RealtimeCheck>,
    /// The `source_hash` of the schedule these links were saved with, so a
    /// database left by a setup that failed after the import (before the
    /// links could be saved) isn't paired with the previous agency's links.
    #[serde(default)]
    pub source_hash: Option<String>,
    /// The headers' values are in the app's [`SecretStore`], and blank here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret_headers: bool,
    /// What the server said identifies the schedule downloaded from
    /// `config.static_url`, so Update Now can ask whether it changed.
    #[serde(default, skip_serializing_if = "Validators::is_empty")]
    pub schedule_validators: Validators,
    /// The schedule's database, a file in the same directory. Each setup
    /// imports to a new one and switches to it by saving these links, so
    /// the previous schedule stays usable until they're saved. Links saved
    /// before that have none: their schedule is [`LEGACY_DB_FILE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_file: Option<String>,
}

/// Why there are no saved links to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoState {
    /// None saved: never set up, or started over.
    Missing,
    /// Saved, but they (or their keys) can't be read yet.
    Unreadable,
    /// Saved, but not usable (unparseable, or their keys are for other
    /// links): set up again.
    Mismatched,
}

/// The schedule database's name before each setup got its own.
pub const LEGACY_DB_FILE: &str = "feed.sqlite";

/// Whether `name` is a schedule database's: `feed.sqlite`, or
/// `feed-<something>.sqlite` with no path in it.
pub fn is_db_file(name: &str) -> bool {
    name == LEGACY_DB_FILE
        || name
            .strip_prefix("feed-")
            .and_then(|rest| rest.strip_suffix(".sqlite"))
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()))
}

impl State {
    /// The schedule database's name, if it's a valid one.
    pub fn db_file(&self) -> Option<&str> {
        Some(self.db_file.as_deref().unwrap_or(LEGACY_DB_FILE)).filter(|n| is_db_file(n))
    }

    pub fn path(dir: &Path) -> PathBuf {
        dir.join("state.json")
    }

    /// Where `save` writes before renaming over `path`.
    pub fn tmp_path(dir: &Path) -> PathBuf {
        dir.join("state.json.tmp")
    }

    /// The saved state, with its headers' values from `secrets`, or `None`
    /// if there is none or it can't be read ([`read`](Self::read) says why).
    pub fn load(dir: &Path, secrets: Option<&dyn SecretStore>) -> Option<State> {
        Self::parse(&std::fs::read(Self::path(dir)).ok()?, secrets).ok()
    }

    /// The saved links' file as it is, or why there isn't one to read.
    pub fn read(dir: &Path) -> Result<Vec<u8>, NoState> {
        std::fs::read(Self::path(dir)).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => NoState::Missing,
            // Protected until the phone is first unlocked, say.
            _ => NoState::Unreadable,
        })
    }

    /// The state in `text` (`state.json`'s bytes), with its headers'
    /// values from `secrets`.
    pub fn parse(text: &[u8], secrets: Option<&dyn SecretStore>) -> Result<State, NoState> {
        let saved: serde_json::Value =
            serde_json::from_slice(text).map_err(|_| NoState::Mismatched)?;
        let saved_before_alerts = saved
            .get("config")
            .is_some_and(|config| config.get("alerts_url").is_none());
        let mut state: State = serde_json::from_value(saved).map_err(|_| NoState::Mismatched)?;
        if state.secret_headers {
            // A locked phone's Keychain can't be read: try again later. With
            // no store at all, the keys never can be.
            let saved = secrets
                .ok_or(NoState::Mismatched)?
                .get(HEADER_VALUES.into())
                .map_err(|_| NoState::Unreadable)?
                .ok_or(NoState::Mismatched)?;
            let saved: SavedValues =
                serde_json::from_str(&saved).map_err(|_| NoState::Mismatched)?;
            // Values saved for other links (a crash, or a widget reading,
            // between a save's two writes) aren't these links' keys.
            let keys = usize::from(state.config.realtime_key.is_some());
            if Some(saved.owner) != state.owner()
                || saved.values.len() != state.config.headers.len() + keys
            {
                return Err(NoState::Mismatched);
            }
            // The headers' values in order, then the real-time key.
            let mut values = saved.values.into_iter();
            for (header, value) in state.config.headers.iter_mut().zip(&mut values) {
                header.value = value;
            }
            if let (Some(key), Some(value)) = (&mut state.config.realtime_key, values.next()) {
                key.value = value;
            }
        }
        if saved_before_alerts {
            state.config = state.config.with_the_presets_alerts();
        }
        Ok(state)
    }

    /// Removes the headers' values from `secrets`, as starting over does.
    pub fn forget_secrets(secrets: &dyn SecretStore) -> Result<(), PocketError> {
        Ok(secrets.remove(HEADER_VALUES.into())?)
    }

    /// Which saved links the store's values belong to: the feed links the
    /// headers are sent to, the headers' names, and their schedule. Named
    /// field by field, so adding to or dropping from `FeedConfig` doesn't
    /// orphan keys already saved. A new link that gets the headers belongs
    /// here too (which does orphan them: the store holds this exact string).
    /// The Service Alerts link, added later, is named only when there is
    /// one, so keys saved before it still belong to their links.
    fn owner(&self) -> Option<String> {
        let c = &self.config;
        let names: Vec<&str> = c.headers.iter().map(|h| h.name.as_str()).collect();
        let before_alerts = (&c.static_url, &c.trip_updates_url, names, &self.source_hash);
        let before_key = match &c.alerts_url {
            None => serde_json::to_value(&before_alerts),
            Some(alerts) => serde_json::to_value(&(before_alerts, alerts)),
        }
        .ok()?;
        // Likewise the real-time key, added later still: named (where it
        // goes, and as what) only when there is one.
        match &c.realtime_key {
            None => serde_json::to_string(&before_key),
            Some(key) => serde_json::to_string(&(
                before_key,
                serde_json::json!({ "realtime_key": (key.placement, &key.name) }),
            )),
        }
        .ok()
    }

    /// True if this state's headers were loaded from `state.json` but
    /// belong in `secrets`: saved before the app had a store.
    pub fn needs_moving_secrets(&self, secrets: Option<&dyn SecretStore>) -> bool {
        secrets.is_some() && !self.secret_headers && self.config.has_secrets()
    }

    /// Saves atomically: a crash mid-write leaves the previous state. The
    /// headers' values go in `secrets`, if given, first.
    pub fn save(&self, dir: &Path, secrets: Option<&dyn SecretStore>) -> Result<(), PocketError> {
        let path = Self::path(dir);
        let tmp = Self::tmp_path(dir);
        let mut on_disk = self.clone();
        on_disk.secret_headers = false;
        // What the store held, put back if the links can't be written: the
        // links left on disk must still find their keys.
        let before = secrets.and_then(|s| s.get(HEADER_VALUES.into()).ok());
        if let Some(secrets) = secrets {
            if !self.config.has_secrets() {
                // Best effort: with `secret_headers` false nothing reads a
                // stale value, and a feed without keys mustn't need the store.
                let _ = Self::forget_secrets(secrets);
            } else {
                let values = self
                    .config
                    .headers
                    .iter()
                    .map(|h| h.value.clone())
                    .chain(self.config.realtime_key.iter().map(|k| k.value.clone()))
                    .collect();
                for header in &mut on_disk.config.headers {
                    header.value.clear();
                }
                if let Some(key) = &mut on_disk.config.realtime_key {
                    key.value.clear();
                }
                on_disk.secret_headers = true;
                let saved = SavedValues {
                    owner: on_disk.owner().ok_or_else(|| PocketError::Storage {
                        detail: "couldn't describe the links".into(),
                    })?,
                    values,
                };
                let json = serde_json::to_string(&saved).map_err(|e| PocketError::Storage {
                    detail: e.to_string(),
                })?;
                secrets.set(HEADER_VALUES.into(), json)?;
            }
        }
        let written = (|| -> Result<(), PocketError> {
            let json = serde_json::to_vec_pretty(&on_disk).map_err(|e| PocketError::Storage {
                detail: e.to_string(),
            })?;
            // Synced before the rename, so a power loss can't leave an empty
            // state.json in place of the previous one.
            let mut file = std::fs::File::create(&tmp)?;
            std::io::Write::write_all(&mut file, &json)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, &path)?;
            Ok(())
        })();
        if written.is_err()
            && let (Some(secrets), Some(before)) = (secrets, before)
        {
            // Best effort: the error that stopped the save matters more.
            let _ = match before {
                Some(value) => secrets.set(HEADER_VALUES.into(), value),
                None => secrets.remove(HEADER_VALUES.into()),
            };
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::MemStore;
    use std::sync::atomic::Ordering::Relaxed;

    #[test]
    fn an_older_unavailable_check_still_loads() {
        // Saved as a sentence before the reason was data: kept, as the
        // most general reason, until the next fetch replaces it.
        let old: RealtimeStatus =
            serde_json::from_str(r#"{"Unavailable":{"message":"Couldn't connect."}}"#).unwrap();
        assert_eq!(
            old,
            RealtimeStatus::Unavailable {
                reason: RealtimeProblem::Unreadable
            }
        );
    }

    #[test]
    fn state_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(State::load(dir.path(), None), None);
        let state = State {
            config: FeedConfig {
                headers: vec![Header {
                    name: "x-api-key".into(),
                    value: "secret".into(),
                }],
                ..seattle_preset()
            },
            last_realtime: Some(RealtimeCheck {
                checked_at: 1_796_076_000,
                status: RealtimeStatus::Unavailable {
                    reason: RealtimeProblem::Offline,
                },
            }),
            source_hash: Some("abc".into()),
            secret_headers: false,
            schedule_validators: Validators::default(),
            db_file: None,
        };
        state.save(dir.path(), None).unwrap();
        assert_eq!(State::load(dir.path(), None), Some(state));
    }

    #[test]
    fn the_preset_saved_before_it_had_alerts_gets_them() {
        let dir = tempfile::tempdir().unwrap();
        let state = |config| State {
            config,
            last_realtime: None,
            source_hash: None,
            secret_headers: false,
            schedule_validators: Validators::default(),
            db_file: None,
        };
        let before = FeedConfig {
            alerts_url: None,
            ..seattle_preset()
        };
        // As the version before alerts wrote it: no such field.
        let save_as_before = |config: &FeedConfig| {
            state(config.clone()).save(dir.path(), None).unwrap();
            let path = State::path(dir.path());
            let mut file: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let had = file["config"].as_object_mut().unwrap().remove("alerts_url");
            assert_eq!(had, Some(serde_json::Value::Null));
            std::fs::write(&path, file.to_string()).unwrap();
        };
        save_as_before(&before);
        let loaded = State::load(dir.path(), None).unwrap();
        assert_eq!(loaded.config, seattle_preset());
        // Another agency's links without alerts stay without.
        let other = FeedConfig {
            static_url: "https://example.com/gtfs.zip".into(),
            ..before.clone()
        };
        save_as_before(&other);
        assert_eq!(State::load(dir.path(), None).unwrap().config, other);
        // And so do the preset's own, set up since by a rider who left
        // Service Alerts blank.
        state(before.clone()).save(dir.path(), None).unwrap();
        assert_eq!(State::load(dir.path(), None).unwrap().config, before);
    }

    #[test]
    fn keys_for_links_with_alerts_name_the_alerts_link_too() {
        // The alerts feed gets the keys, so they belong to that link as
        // well. Links without one keep the owner they had before it
        // existed: `keys_still_load_when_state_json_gains_or_loses_a_field`
        // pins that.
        let dir = tempfile::tempdir().unwrap();
        let store = MemStore::default();
        with_key().save(dir.path(), Some(&store)).unwrap();
        let saved: SavedValues =
            serde_json::from_str(&store.get(HEADER_VALUES.into()).unwrap().unwrap()).unwrap();
        assert_eq!(
            saved.owner,
            r#"[["https://metro.kingcounty.gov/GTFS/google_transit.zip","https://s3.amazonaws.com/kcm-alerts-realtime-prod/tripupdates.pb",["x-api-key"],"abc"],"https://s3.amazonaws.com/kcm-alerts-realtime-prod/alerts.pb"]"#
        );
        assert_eq!(
            State::load(dir.path(), Some(&store)).map(|s| s.config),
            Some(with_key().config)
        );
    }

    fn with_key() -> State {
        State {
            config: FeedConfig {
                headers: vec![Header {
                    name: "x-api-key".into(),
                    value: "s3cr3t-key".into(),
                }],
                ..seattle_preset()
            },
            last_realtime: None,
            source_hash: Some("abc".into()),
            secret_headers: false,
            schedule_validators: Validators::default(),
            db_file: None,
        }
    }

    fn with_realtime_key(placement: KeyPlacement) -> State {
        let mut state = with_key();
        state.config.realtime_key = Some(FeedKey {
            placement,
            name: "Authorization".into(),
            value: "r3alt1me-key".into(),
        });
        state
    }

    #[test]
    fn the_realtime_key_goes_in_the_secret_store_not_the_file() {
        for placement in [KeyPlacement::Header, KeyPlacement::Query] {
            let dir = tempfile::tempdir().unwrap();
            let store = MemStore::default();
            // With a header for every feed, and on its own.
            let mut alone = with_realtime_key(placement);
            alone.config.headers.clear();
            for state in [with_realtime_key(placement), alone] {
                state.save(dir.path(), Some(&store)).unwrap();
                let file = std::fs::read_to_string(State::path(dir.path())).unwrap();
                assert!(!file.contains("r3alt1me"), "{file}");
                assert!(!file.contains("s3cr3t"), "{file}");
                assert!(file.contains("Authorization"), "{file}");
                assert_eq!(
                    State::load(dir.path(), Some(&store)).map(|s| s.config),
                    Some(state.config)
                );
            }
            // Without a store, it's in the file like the headers.
            let state = with_realtime_key(placement);
            state.save(dir.path(), None).unwrap();
            assert_eq!(State::load(dir.path(), None), Some(state));
        }
    }

    #[test]
    fn a_realtime_key_is_not_paired_with_links_that_place_it_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemStore::default();
        with_realtime_key(KeyPlacement::Header)
            .save(dir.path(), Some(&store))
            .unwrap();
        let file = std::fs::read(State::path(dir.path())).unwrap();
        // The same links with the key in the link instead, then the app
        // killed before they were written.
        with_realtime_key(KeyPlacement::Query)
            .save(dir.path(), Some(&store))
            .unwrap();
        std::fs::write(State::path(dir.path()), file).unwrap();
        assert_eq!(State::load(dir.path(), Some(&store)), None);
    }

    #[test]
    fn the_realtime_key_goes_only_where_real_time_requests_carry_it() {
        let header = with_realtime_key(KeyPlacement::Header).config;
        let trip_updates = header.trip_updates_url.clone().unwrap();
        let access = header.realtime_access(&trip_updates);
        assert_eq!(access.query, None);
        assert_eq!(
            access.headers,
            [
                Header {
                    name: "x-api-key".into(),
                    value: "s3cr3t-key".into()
                },
                Header {
                    name: "Authorization".into(),
                    value: "r3alt1me-key".into()
                },
            ]
        );
        // The schedule's request gets `headers` alone.
        assert_eq!(header.headers.len(), 1);

        let query = with_realtime_key(KeyPlacement::Query).config;
        let access = query.realtime_access(&trip_updates);
        assert_eq!(access.headers, query.headers);
        assert_eq!(
            access.query,
            Some(("Authorization".into(), "r3alt1me-key".into()))
        );

        // A header of the key's name, in any case, gives way to the key.
        let mut both = header.clone();
        both.headers[0].name = "authorization".into();
        assert_eq!(
            both.realtime_access(&trip_updates).headers,
            [Header {
                name: "Authorization".into(),
                value: "r3alt1me-key".into()
            }]
        );

        // Alerts on Trip Updates' server get the key; on another, only
        // the headers every feed gets. With no Trip Updates, the key is
        // the alerts' own.
        for config in [&header, &query] {
            let same = "https://s3.amazonaws.com/other/alerts.pb";
            let other = "https://alerts.example.com/alerts.pb";
            assert_eq!(
                config.realtime_access(same),
                config.realtime_access(&trip_updates)
            );
            assert_eq!(
                config.realtime_access(other),
                Access {
                    headers: config.headers.clone(),
                    query: None
                }
            );
            let alerts_only = FeedConfig {
                trip_updates_url: None,
                ..config.clone()
            };
            assert_ne!(
                alerts_only.realtime_access(other),
                config.realtime_access(other)
            );
        }
    }

    #[test]
    fn header_values_go_in_the_secret_store_not_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemStore::default();
        let state = with_key();
        state.save(dir.path(), Some(&store)).unwrap();
        let file = std::fs::read_to_string(State::path(dir.path())).unwrap();
        assert!(!file.contains("s3cr3t"), "{file}");
        assert!(file.contains("x-api-key"), "{file}");
        assert_eq!(
            State::load(dir.path(), Some(&store)).map(|s| s.config),
            Some(state.config)
        );
    }

    #[test]
    fn links_that_cant_be_saved_leave_the_previous_ones_their_keys() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemStore::default();
        let before = with_key();
        before.save(dir.path(), Some(&store)).unwrap();
        // Another agency's links, with a key and without, that can't be
        // written (as on a full disk).
        std::fs::create_dir(State::tmp_path(dir.path())).unwrap();
        let keyed = State {
            source_hash: Some("def".into()),
            ..with_key()
        };
        let keyless = State {
            config: seattle_preset(),
            ..keyed.clone()
        };
        for other in [keyed, keyless] {
            assert!(other.save(dir.path(), Some(&store)).is_err());
            assert_eq!(
                State::load(dir.path(), Some(&store)).map(|s| s.config),
                Some(before.config.clone())
            );
        }
    }

    #[test]
    fn a_locked_or_emptied_store_means_not_readable_yet() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemStore::default();
        with_key().save(dir.path(), Some(&store)).unwrap();
        store.locked.store(true, Relaxed);
        assert_eq!(State::load(dir.path(), Some(&store)), None);
        store.locked.store(false, Relaxed);
        store.values.lock().unwrap().clear();
        assert_eq!(State::load(dir.path(), Some(&store)), None);
        // Nor without a store: the file alone has no keys.
        assert_eq!(State::load(dir.path(), None), None);
    }

    #[test]
    fn no_headers_means_nothing_in_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemStore::default();
        with_key().save(dir.path(), Some(&store)).unwrap();
        let state = State {
            config: seattle_preset(),
            ..with_key()
        };
        state.save(dir.path(), Some(&store)).unwrap();
        assert!(store.values.lock().unwrap().is_empty());
        assert_eq!(
            State::load(dir.path(), Some(&store)).map(|s| s.config),
            Some(seattle_preset())
        );
    }

    #[test]
    fn a_feed_without_keys_saves_with_the_store_locked() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemStore::default();
        store.locked.store(true, Relaxed);
        let state = State {
            config: seattle_preset(),
            ..with_key()
        };
        state.save(dir.path(), Some(&store)).unwrap();
        assert_eq!(State::load(dir.path(), Some(&store)), Some(state));
    }

    #[test]
    fn keys_saved_before_the_store_load_and_move_into_it() {
        let dir = tempfile::tempdir().unwrap();
        with_key().save(dir.path(), None).unwrap();
        let store = MemStore::default();
        let state = State::load(dir.path(), Some(&store)).unwrap();
        assert_eq!(state.config, with_key().config);
        assert!(state.needs_moving_secrets(Some(&store)));
        state.save(dir.path(), Some(&store)).unwrap();
        let file = std::fs::read_to_string(State::path(dir.path())).unwrap();
        assert!(!file.contains("s3cr3t"), "{file}");
    }

    #[test]
    fn keys_saved_for_other_links_are_not_paired_with_these() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemStore::default();
        with_key().save(dir.path(), Some(&store)).unwrap();
        let file = std::fs::read(State::path(dir.path())).unwrap();
        // Another agency's key saved, then the app killed before its links.
        let other = State {
            source_hash: Some("another schedule".into()),
            ..with_key()
        };
        other.save(dir.path(), Some(&store)).unwrap();
        std::fs::write(State::path(dir.path()), file).unwrap();
        assert_eq!(State::load(dir.path(), Some(&store)), None);
    }

    #[test]
    fn links_saved_with_a_vehicle_positions_link_still_load_without_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            State::path(dir.path()),
            r#"{"config": {"static_url": "https://a.example/gtfs.zip",
                "trip_updates_url": null,
                "vehicle_positions_url": "https://a.example/vp.pb",
                "headers": []}}"#,
        )
        .unwrap();
        let state = State::load(dir.path(), None).unwrap();
        assert_eq!(state.config.static_url, "https://a.example/gtfs.zip");
        state.save(dir.path(), None).unwrap();
        let file = std::fs::read_to_string(State::path(dir.path())).unwrap();
        assert!(!file.contains("vehicle_positions"), "{file}");
    }

    #[test]
    fn keys_still_load_when_state_json_gains_or_loses_a_field() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemStore::default();
        // Links from before there was a Service Alerts link.
        let mut state = with_key();
        state.config.alerts_url = None;
        state.save(dir.path(), Some(&store)).unwrap();
        // As if written by a version with another field in its links.
        let path = State::path(dir.path());
        let mut json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        json["config"]["vehicle_positions_url"] = "https://a.example/vp.pb".into();
        std::fs::write(&path, json.to_string()).unwrap();
        assert_eq!(
            State::load(dir.path(), Some(&store)).map(|s| s.config),
            Some(state.config)
        );
        // serde drops the unknown field before `owner` runs, so the load
        // above passes whatever `owner` serializes. Pin its format too:
        // a change here orphans every key already in the store.
        let saved: SavedValues =
            serde_json::from_str(&store.get(HEADER_VALUES.into()).unwrap().unwrap()).unwrap();
        assert_eq!(
            saved.owner,
            r#"["https://metro.kingcounty.gov/GTFS/google_transit.zip","https://s3.amazonaws.com/kcm-alerts-realtime-prod/tripupdates.pb",["x-api-key"],"abc"]"#
        );
    }

    #[test]
    fn unreadable_state_means_not_set_up() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(State::path(dir.path()), "{ not json").unwrap();
        assert_eq!(State::load(dir.path(), None), None);
    }
}
