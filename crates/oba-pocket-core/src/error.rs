//! Core error type.

use alloc::string::String;
use core::fmt;

/// Everything that can go wrong inside the core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The platform's byte source failed. The message comes from the platform.
    Source(String),
    /// A required GTFS file is missing from the bundle.
    MissingFile(&'static str),
    /// A required column is missing from a GTFS file.
    MissingColumn {
        file: &'static str,
        column: &'static str,
    },
    /// A GTFS file names the same column more than once.
    DuplicateColumn { file: &'static str, column: String },
    /// A GTFS file contains bytes that are not UTF-8.
    InvalidUtf8 { file: &'static str, line: u64 },
    /// A field could not be parsed.
    InvalidField {
        file: &'static str,
        line: u64,
        column: &'static str,
    },
    /// A configured stop ID does not exist in `stops.txt`.
    UnknownStop(String),
    /// `stops.txt` lists a stop ID more than once.
    DuplicateStop(String),
    /// `agency.txt` names a timezone we don't know.
    UnknownTimezone(String),
    /// The agencies in `agency.txt` don't all share one timezone.
    MixedTimezones(String, String),
    /// A GTFS-RT payload is not valid protobuf.
    Protobuf(&'static str),
    /// More of something than the compact index can address.
    TooLarge(&'static str),
    /// A saved index is truncated or corrupt.
    InvalidIndex(&'static str),
    /// A saved index uses another format version; rebuild it.
    IndexVersion(u16),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Source(msg) => write!(f, "read error: {msg}"),
            Error::MissingFile(file) => write!(f, "GTFS bundle is missing {file}"),
            Error::MissingColumn { file, column } => {
                write!(f, "{file} is missing required column {column}")
            }
            Error::DuplicateColumn { file, column } => {
                write!(f, "{file} has duplicate column {column}")
            }
            Error::InvalidUtf8 { file, line } => write!(f, "{file} line {line} is not UTF-8"),
            Error::InvalidField { file, line, column } => {
                write!(f, "{file} line {line}: invalid {column}")
            }
            Error::UnknownStop(id) => write!(f, "stop {id} is not in stops.txt"),
            Error::DuplicateStop(id) => write!(f, "stop {id} appears more than once in stops.txt"),
            Error::UnknownTimezone(tz) => write!(f, "unknown agency timezone {tz}"),
            Error::MixedTimezones(first, other) => write!(
                f,
                "agency.txt uses more than one timezone: {first} and {other}"
            ),
            Error::Protobuf(msg) => write!(f, "invalid GTFS-RT protobuf: {msg}"),
            Error::TooLarge(what) => write!(f, "too many {what} for the index"),
            Error::InvalidIndex(what) => write!(f, "saved index is corrupt: {what}"),
            Error::IndexVersion(v) => write!(f, "saved index has format version {v}"),
        }
    }
}

impl core::error::Error for Error {}
