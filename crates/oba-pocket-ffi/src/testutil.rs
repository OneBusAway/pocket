//! Test fixtures: the GTFS fixture feed as a zip, and a tiny HTTP server.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The fixture feed's files (shared with `oba-pocket-db`).
const FILES: [(&str, &str); 8] = [
    (
        "agency.txt",
        include_str!("../../oba-pocket-db/tests/fixtures/gtfs/agency.txt"),
    ),
    (
        "stops.txt",
        include_str!("../../oba-pocket-db/tests/fixtures/gtfs/stops.txt"),
    ),
    (
        "routes.txt",
        include_str!("../../oba-pocket-db/tests/fixtures/gtfs/routes.txt"),
    ),
    (
        "trips.txt",
        include_str!("../../oba-pocket-db/tests/fixtures/gtfs/trips.txt"),
    ),
    (
        "stop_times.txt",
        include_str!("../../oba-pocket-db/tests/fixtures/gtfs/stop_times.txt"),
    ),
    (
        "calendar.txt",
        include_str!("../../oba-pocket-db/tests/fixtures/gtfs/calendar.txt"),
    ),
    (
        "calendar_dates.txt",
        include_str!("../../oba-pocket-db/tests/fixtures/gtfs/calendar_dates.txt"),
    ),
    (
        "frequencies.txt",
        include_str!("../../oba-pocket-db/tests/fixtures/gtfs/frequencies.txt"),
    ),
];

/// 2026-11-30 (a Monday) 14:00 PST, "now" in the fixture's GTFS-RT feed.
pub const MONDAY_2PM: i64 = 1_796_076_000;

/// The fixture feed's trip updates: E-1 3 minutes late at stop 1000, 7-1
/// canceled.
pub fn trip_updates() -> Vec<u8> {
    let mut feed = Vec::new();
    // Trip updates for the db fixture's trips, hand-encoded (see `pb`).
    feed.extend(pb::header(MONDAY_2PM - 30));
    feed.extend(pb::entity(
        "e1",
        &pb::trip_update("E-1", "20261130", None, &[(4, 180)]),
    ));
    feed.extend(pb::entity(
        "e2",
        &pb::trip_update("7-1", "20261130", Some(3), &[]),
    ));
    feed
}

/// The fixture feed's service alerts:
///
/// - `detour`: route 200 (the E Line), in English and Spanish, with a link;
/// - `closed`: stop 1000, from an hour before [`MONDAY_2PM`] to an hour after;
/// - `elevator`: Westlake Station (1003), stop 1000's station;
/// - `snow`: all of agency 1;
/// - `other-agency` and `elsewhere`: an agency and a route that don't run
///   at any stop;
/// - `over`: stop 1000, ended yesterday.
pub fn alerts_feed() -> Vec<u8> {
    use pb::Informed::{Agency, Route, Stop};
    let mut feed = pb::header(MONDAY_2PM - 30);
    let en = |text: &'static str| vec![("en", text)];
    let alert = |id, informed, header: Vec<(&'static str, &'static str)>| pb::Alert {
        id,
        informed,
        header,
        ..Default::default()
    };
    let alerts = [
        pb::Alert {
            description: en("Buses use 4th Ave."),
            url: en("https://example.com/detour"),
            ..alert(
                "detour",
                vec![Route("200")],
                vec![("en", "E Line detour"), ("es", "Desvío de la línea E")],
            )
        },
        pb::Alert {
            active: Some((MONDAY_2PM - 3600, MONDAY_2PM + 3600)),
            ..alert("closed", vec![Stop("1000")], en("Stop closed"))
        },
        alert("elevator", vec![Stop("1003")], en("Elevator out")),
        alert("snow", vec![Agency("1")], en("Snow routes")),
        alert("other-agency", vec![Agency("2")], en("Ferries delayed")),
        alert("elsewhere", vec![Route("999")], en("Route 999 canceled")),
        pb::Alert {
            active: Some((MONDAY_2PM - 2 * 86_400, MONDAY_2PM - 86_400)),
            ..alert("over", vec![Stop("1000")], en("Parade reroute"))
        },
    ];
    for alert in alerts {
        feed.extend(alert.entity());
    }
    feed
}

/// The fixture feed, zipped.
pub fn gtfs_zip() -> Vec<u8> {
    gtfs_zip_with(|_, body| body.to_owned())
}

/// The fixture feed, zipped, with each file's text passed through `edit`
/// (given the file's name).
pub fn gtfs_zip_with(edit: impl Fn(&str, &str) -> String) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in FILES {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(edit(name, body).as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// The fixture zip written into `dir`.
pub fn gtfs_zip_file(dir: &Path) -> PathBuf {
    let path = dir.join("gtfs.zip");
    std::fs::write(&path, gtfs_zip()).unwrap();
    path
}

/// How the server answers one path.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    /// Send the body in this many pieces, pausing between them.
    pub pieces: usize,
    pub pause: Duration,
    /// Sent as `Location`, for a redirect.
    pub location: Option<String>,
    /// Sent as `ETag`; a request with `If-None-Match` naming it gets 304.
    pub etag: Option<String>,
}

impl Reply {
    pub fn ok(body: Vec<u8>) -> Reply {
        Reply {
            status: 200,
            body,
            pieces: 1,
            pause: Duration::ZERO,
            location: None,
            etag: None,
        }
    }

    /// A `status` redirect to `location`.
    pub fn redirect(status: u16, location: &str) -> Reply {
        Reply {
            location: Some(location.into()),
            ..Reply::status(status)
        }
    }

    pub fn status(status: u16) -> Reply {
        Reply {
            status,
            body: b"error".to_vec(),
            pieces: 1,
            pause: Duration::ZERO,
            location: None,
            etag: None,
        }
    }

    /// The body, trickled out over `pieces` pauses.
    pub fn slow(body: Vec<u8>, pieces: usize, pause: Duration) -> Reply {
        Reply {
            status: 200,
            body,
            pieces,
            pause,
            location: None,
            etag: None,
        }
    }
}

/// A request's path, and its headers as lowercase `name: value` lines.
pub type Request = (String, Vec<String>);

/// A one-thread-per-connection HTTP/1.1 server on localhost.
#[derive(Debug, Clone)]
pub struct Server {
    pub base: String,
    replies: Arc<Mutex<HashMap<String, Reply>>>,
    /// Paths requested, in order, with the headers sent.
    pub requests: Arc<Mutex<Vec<Request>>>,
}

impl Server {
    pub fn start() -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = Server {
            base,
            replies: Arc::default(),
            requests: Arc::default(),
        };
        let shared = server.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { return };
                let shared = shared.clone();
                std::thread::spawn(move || shared.serve(conn));
            }
        });
        server
    }

    pub fn reply(&self, path: &str, reply: Reply) {
        self.replies.lock().unwrap().insert(path.into(), reply);
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    pub fn hits(&self, path: &str) -> usize {
        let requests = self.requests.lock().unwrap();
        requests.iter().filter(|(p, _)| p == path).count()
    }

    fn serve(&self, conn: std::net::TcpStream) {
        let mut reader = BufReader::new(conn.try_clone().unwrap());
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() {
            return;
        }
        let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
        let mut headers = Vec::new();
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).is_err() || h.trim().is_empty() {
                break;
            }
            headers.push(h.trim().to_lowercase());
        }
        self.requests
            .lock()
            .unwrap()
            .push((path.clone(), headers.clone()));
        let reply = self
            .replies
            .lock()
            .unwrap()
            // Without its query: a key in the link doesn't change the feed.
            .get(path.split('?').next().unwrap_or(&path))
            .cloned()
            .unwrap_or(Reply::status(404));
        let reply = match &reply.etag {
            Some(etag) if headers.contains(&format!("if-none-match: {}", etag.to_lowercase())) => {
                Reply {
                    body: Vec::new(),
                    ..Reply::status(304)
                }
            }
            _ => reply,
        };
        let mut out = conn;
        let location = reply
            .location
            .as_deref()
            .map(|l| format!("Location: {l}\r\n"))
            .unwrap_or_default()
            + &reply
                .etag
                .as_deref()
                .map(|e| format!("ETag: {e}\r\n"))
                .unwrap_or_default();
        let head = format!(
            "HTTP/1.1 {} X\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n",
            reply.status,
            reply.body.len()
        );
        if out.write_all(head.as_bytes()).is_err() {
            return;
        }
        let size = reply.body.len().div_ceil(reply.pieces.max(1)).max(1);
        for piece in reply.body.chunks(size) {
            if out.write_all(piece).and_then(|()| out.flush()).is_err() {
                return;
            }
            std::thread::sleep(reply.pause);
        }
    }
}

/// Just enough protobuf encoding for GTFS-RT test feeds.
mod pb {
    fn varint(mut n: u64, out: &mut Vec<u8>) {
        loop {
            let byte = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }

    fn field_varint(field: u64, n: u64, out: &mut Vec<u8>) {
        varint(field << 3, out);
        varint(n, out);
    }

    fn field_bytes(field: u64, bytes: &[u8], out: &mut Vec<u8>) {
        varint((field << 3) | 2, out);
        varint(bytes.len() as u64, out);
        out.extend_from_slice(bytes);
    }

    /// `FeedMessage.header` (field 1).
    pub fn header(timestamp: i64) -> Vec<u8> {
        let mut h = Vec::new();
        field_bytes(1, b"2.0", &mut h);
        field_varint(3, timestamp as u64, &mut h);
        let mut out = Vec::new();
        field_bytes(1, &h, &mut out);
        out
    }

    /// `FeedMessage.entity` (field 2) holding a trip update (field 3).
    pub fn entity(id: &str, trip_update: &[u8]) -> Vec<u8> {
        let mut e = Vec::new();
        field_bytes(1, id.as_bytes(), &mut e);
        field_bytes(3, trip_update, &mut e);
        let mut out = Vec::new();
        field_bytes(2, &e, &mut out);
        out
    }

    /// What an alert is about: one field of an `EntitySelector`.
    #[derive(Debug, Clone, Copy)]
    pub enum Informed {
        Agency(&'static str),
        Route(&'static str),
        Stop(&'static str),
    }

    /// An `Alert`, with its texts as (language, text) pairs.
    #[derive(Debug, Default)]
    pub struct Alert {
        pub id: &'static str,
        /// One `active_period`: (start, end).
        pub active: Option<(i64, i64)>,
        pub informed: Vec<Informed>,
        pub header: Vec<(&'static str, &'static str)>,
        pub description: Vec<(&'static str, &'static str)>,
        pub url: Vec<(&'static str, &'static str)>,
    }

    impl Alert {
        /// `FeedMessage.entity` (field 2) holding this alert (field 5).
        pub fn entity(&self) -> Vec<u8> {
            let mut alert = Vec::new();
            if let Some((start, end)) = self.active {
                let mut range = Vec::new();
                field_varint(1, start as u64, &mut range);
                field_varint(2, end as u64, &mut range);
                field_bytes(1, &range, &mut alert);
            }
            for informed in &self.informed {
                let (field, id) = match informed {
                    Informed::Agency(id) => (1, id),
                    Informed::Route(id) => (2, id),
                    Informed::Stop(id) => (5, id),
                };
                let mut selector = Vec::new();
                field_bytes(field, id.as_bytes(), &mut selector);
                field_bytes(5, &selector, &mut alert);
            }
            for (field, text) in [(8, &self.url), (10, &self.header), (11, &self.description)] {
                if text.is_empty() {
                    continue;
                }
                let mut translated = Vec::new();
                for (language, words) in text {
                    let mut translation = Vec::new();
                    field_bytes(1, words.as_bytes(), &mut translation);
                    field_bytes(2, language.as_bytes(), &mut translation);
                    field_bytes(1, &translation, &mut translated);
                }
                field_bytes(field, &translated, &mut alert);
            }
            let mut e = Vec::new();
            field_bytes(1, self.id.as_bytes(), &mut e);
            field_bytes(5, &alert, &mut e);
            let mut out = Vec::new();
            field_bytes(2, &e, &mut out);
            out
        }
    }

    /// A `TripUpdate` with a schedule relationship (3 = canceled) and
    /// `(stop_sequence, delay)` stop time updates.
    pub fn trip_update(
        trip_id: &str,
        start_date: &str,
        relationship: Option<u64>,
        updates: &[(u32, i32)],
    ) -> Vec<u8> {
        let mut trip = Vec::new();
        field_bytes(1, trip_id.as_bytes(), &mut trip);
        field_bytes(3, start_date.as_bytes(), &mut trip);
        if let Some(r) = relationship {
            field_varint(4, r, &mut trip);
        }
        let mut tu = Vec::new();
        field_bytes(1, &trip, &mut tu);
        for &(seq, delay) in updates {
            let mut event = Vec::new();
            // int32 delay: negative values are sign-extended to 64 bits.
            field_varint(1, i64::from(delay) as u64, &mut event);
            let mut stu = Vec::new();
            field_varint(1, u64::from(seq), &mut stu);
            field_bytes(2, &event, &mut stu);
            field_bytes(3, &event, &mut stu);
            field_bytes(2, &stu, &mut tu);
        }
        tu
    }
}
