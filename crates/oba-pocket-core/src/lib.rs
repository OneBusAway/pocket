//! Platform-neutral OneBusAway Pocket core: GTFS + GTFS-RT in, arrivals out.
//!
//! `no_std` + `alloc`. No networking, threads, or system clock, and no
//! filesystem without the `std` feature; platforms supply bytes and the
//! current time.
#![no_std]
#![forbid(unsafe_code)]
extern crate alloc;
#[cfg(any(test, feature = "std"))]
extern crate std;

pub mod alerts;
pub mod arrivals;
pub mod csv;
pub mod display;
mod error;
#[cfg(any(test, feature = "std"))]
pub mod file;
pub mod index;
mod io;
pub mod lcd;
pub mod realtime;
pub mod redirect;
pub mod render;
pub mod schedule;
#[cfg(feature = "screen")]
pub mod screen;
pub mod store;
mod table;
#[cfg(test)]
mod testutil;
pub mod text;
pub mod time;

pub use arrivals::{
    Arrival, ArrivalFrequency, ArrivalStatus, Punctuality, Query, TimeKind, Window, arrivals,
};
pub use error::Error;
pub use index::{GtfsSource, Index, StopFilter, build_index};
pub use io::ByteSource;
pub use realtime::Realtime;
pub use store::{
    IndexHeader, IndexStore, Loaded, install_and_load, load_index, load_index_if, save_index,
};
