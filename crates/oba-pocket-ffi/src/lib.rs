//! OneBusAway Pocket for phones: the stop map, arrivals, and setup, behind
//! a [UniFFI](https://mozilla.github.io/uniffi-rs/) interface for Swift
//! and Kotlin.
//!
//! The app holds one [`Pocket`] for its data directory. Setup downloads the
//! agency's static GTFS zip and imports it with `oba-pocket-db`; arrivals
//! build a compact index for the tapped stop and run the core's engine on
//! it, with GTFS-Realtime Trip Updates when the agency publishes them.
//!
//! Everything here is plain Rust, tested without UniFFI; the `uniffi`
//! attributes only describe it to the bindings generator.
// UniFFI's generated scaffolding is `extern "C"` glue built on unsafe code.
#![allow(unsafe_code)]

uniffi::setup_scaffolding!();

mod catalog;
mod config;
mod error;
mod net;
mod pocket;
mod provider;
mod realtime;
mod secret;
mod setup;
#[cfg(test)]
mod testutil;
mod transport;
mod view;

pub use catalog::{
    CatalogFeed, KeyedRealtime, catalog_feed_for, config_with_realtime, find_feeds, keyed_feeds,
};
pub use config::{
    FeedConfig, FeedKey, Header, KeyPlacement, RealtimeCheck, RealtimeProblem, RealtimeStatus,
    seattle_preset,
};
pub use error::{PocketError, realtime_problem_message, rider_message};
pub use pocket::{FeedStatus, MapRegion, Pocket, SetupListener, SetupProgress, SetupState};
pub use provider::{RealtimeFeeds, swiftly_agency, swiftly_realtime};
pub use secret::{SecretError, SecretStore};
pub use transport::{HttpRequest, HttpResponse, HttpTransport, TransportError, set_http_transport};
pub use view::{
    AlertItem, ArrivalItem, ArrivalStatus, StopArrivals, StopList, StopSummary,
    arrival_counted_from,
};
