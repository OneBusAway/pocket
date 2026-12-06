# Standalone OneBusAway-Style Arrivals Display on ESP32

**Status:** Draft design, from discussion on 2026-11-30
**Author:** Aaron Brethorst (with Claude)

---

## 1. Summary

A small, self-contained ESP32 device (desk gadget, or attached to the wall by the front door) that shows a OneBusAway-quality arrivals list for one or a few stops: routes, headsigns, scheduled times, and real-time "minutes away." It needs no OneBusAway server. The device downloads and processes the agency's static GTFS and GTFS-RT feeds itself.

### Why

There are relatively few OneBusAway servers in the world. A device that delivers the core OBA stop experience straight from public feeds, with no server to deploy, is empowering for riders and could be an entry point for OBA into regions that will never run their own deployment.

### The framing

The mobile apps' stop UI and the **`arrivals-and-departures-for-stop`** endpoint that underlie it are the conceptual anchor. We are not reproducing its wire format or every field. We are reproducing the **business logic** that turns raw GTFS + GTFS-RT into the arrivals list every OBA app shows, from ingestion all the way to display. If a rider looked at this device and an OBA app side by side for the same stop, they should see the same arrivals and the same predictions.

---

## 2. Goals and non-goals

### Goals

- All-in-one: Wi-Fi in, pixels out. No companion server.
- Match OBA's arrivals-for-stop experience for the configured stops: vehicle, route, headsign, scheduled arrival/departure, predicted arrival/departure, minutes away, real-time vs. scheduled indicator.
- Work with large agencies' full feeds (e.g., King County Metro) given an SD card.
- Survive power loss mid-update without corrupting data.

### Non-goals (for now)

- Literal API compatibility with OBA (JSON shape, references section, every field).
- `distanceFromStop` (requires shapes.txt and projecting vehicles onto shapes). `numberOfStopsAway` is the cheap substitute.
- Trip planning, multi-agency feeds, or arbitrary stop browsing on-device.
- Reusing Maglev directly. Maglev's Go runtime, heap expectations, and database don't fit a 520 KB microcontroller, and TinyGo's ESP32 Wi-Fi support isn't there.

---

## 3. Hardware assumptions

| Resource | Assumption |
|---|---|
| MCU | ESP32 family (classic or S3), dual core up to 240 MHz |
| Internal RAM | ~520 KB SRAM |
| PSRAM | Optional but strongly preferred (4–8 MB), used for large buffers and RT decoding |
| Flash | 4 MB (firmware, config, small state) |
| Storage | microSD card (e.g., 32 GB), SDMMC mode preferred over SPI for throughput |
| Display | Built: Adafruit's 2.13" tricolor e-ink FeatherWing (250×122, SSD1680), on the SPI bus it shares with the microSD card (§10.1); and a 16×2 I²C character LCD on a Freenove ESP32-WROVER (§10.2) |
| Network | Wi-Fi |

Storage capacity is not a constraint with the SD card. The constraints are RAM and processing time.

---

## 4. Technology choices

| Concern | Choice | Notes |
|---|---|---|
| Language | **Rust** | Officially supported by Espressif via esp-rs |
| Runtime | **std mode on ESP-IDF** (`esp-idf-svc`) | Gives Wi-Fi, HTTPS, threads, `std::fs` on the SD card, NTP/SNTP. no_std (esp-hal + Embassy) is a later optimization, not a starting point |
| Unzip | `miniz_oxide` (streaming inflate) + a small ZIP central-directory reader | ~32 KB window; stream entries straight to SD |
| CSV | `csv-core` (or `csv` in std mode) | Line-at-a-time, handles quoted fields |
| Static GTFS | **Custom streaming parser + indexer** | `gtfs-structures` loads the whole feed into hash maps; unusable here. Its types are a useful reference |
| GTFS-RT types | `gtfs-rt` crate (prost-generated) | For message types |
| Protobuf decode | `prost` for small messages; **custom streaming/skipping decoder** for large feeds | See §7 |
| Timezones | `chrono-tz` or equivalent compiled-in tz rules for the agency's zone | DST correctness matters |

### 4.1 Crate structure: platform-neutral core

The ESP32 is the first target of a broader effort, **OBA Pocket** (see `oba-pocket-vision.md`). The arrivals logic must therefore live in a core crate that knows nothing about the ESP32, so the same code later runs on phones and desktops.

```text
oba-pocket-core    no_std + alloc. Pure logic, no I/O.
                   - streaming GTFS CSV parsing + filtering
                   - index build / load (format in §6.3)
                   - GTFS-RT skipping reader + trip matching
                   - arrivals-and-departures engine (§8)
                   - service-day / timezone math
oba-pocket-esp32   ESP-IDF std binary. Wi-Fi, HTTPS, SD card, SNTP,
                   display, task scheduling. Implements the core's traits.
oba-pocket-cli     Desktop harness (used in milestone 1 and parity tests).
```

The core takes bytes in and returns arrivals. Each platform supplies its environment through small traits, roughly:

```rust
trait ByteSource  { fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error>; }
trait IndexStore  { fn write_temp(..); fn commit(..); fn open(..) -> Option<impl ByteSource>; }
trait Clock       { fn now_unix(&self) -> i64; }
```

Rules for the core:

- No networking, filesystem, threads, or system clock calls inside the core.
- No `std` dependency (allocation is fine). Feature-gate anything heavier.
- Everything streaming. The core must never assume it can hold a whole file in memory, even though desktops could.
- Parity tests run against the core directly, so they cover every platform at once.

---

## 5. Configuration and the filter model

This is the core design decision that makes the project feasible.

```text
stops:
  - stop_id: "1_75403"
    routes: ["1_100275"]        # optional; empty = all routes at this stop
  - stop_id: "1_75405"
    routes: []
static_gtfs_url: https://...
realtime:
  trip_updates_url: https://...
  vehicle_positions_url: https://...   # optional
  alerts_url: https://...              # optional
window:
  minutes_before: 5                    # OBA defaults
  minutes_after: 35
```

The user names a stop (or a few) and optionally a set of routes at each. Everything not related to those (stop, route) pairs is discarded during ingestion and ignored during real-time processing. Realistically, a person with a gadget by the door cares about one or two buses or trains.

**What the filter does and does not save:**

- It shrinks **what we keep** to tens of kilobytes.
- It does **not** shrink **what we process**: the full static bundle still has to be downloaded, unzipped, and scanned on every refresh. The RT feed still has to be downloaded and walked every poll.

---

## 6. Static GTFS ingestion pipeline

### 6.1 Schedule

Check for a new bundle nightly or weekly (HTTP `ETag` / `Last-Modified`, or hash compare). Rebuild only when it changed. Expect a full rebuild for a large agency to take on the order of minutes to tens of minutes, which is fine off-hours.

### 6.2 Steps

All work happens in a temp directory on the SD card. The live index is only replaced at the end by an atomic rename, so a power cut leaves the previous index intact.

1. **Download** the zip, streaming to SD in small chunks.
2. **Unzip** each needed entry to SD, streaming (inflate with ~32 KB window).
   Needed files: `agency.txt`, `stops.txt`, `routes.txt`, `trips.txt`, `stop_times.txt`, `calendar.txt`, `calendar_dates.txt`, `frequencies.txt` (if present).
3. **Pass 1: `stops.txt`.** Validate configured stop IDs; capture stop names. Optionally capture child stops if a configured ID is a parent station.
4. **Pass 2: `stop_times.txt`** (the big one, hundreds of MB for large agencies). For each row whose `stop_id` is configured, record:
   `trip_id`, `stop_sequence`, `arrival_time`, `departure_time`, `stop_headsign`, `pickup_type`, `drop_off_type`.
   Also track, per trip, the **min and max stop_sequence seen across the whole trip** so we know whether our stop is the trip's first or last stop. (Requires keeping a running min/max for trip IDs of interest; since we don't know which trips are of interest until we see them, either do a second pass over stop_times restricted to the matching trip set, or track min/max for all trips in a compact hash in PSRAM. The two-pass approach is safer on RAM.)
5. **Pass 3: `trips.txt`.** For matching trip IDs: `route_id`, `service_id`, `trip_headsign`, `direction_id`, `block_id`, `shape_id` (reserved). Drop stop_time rows whose route isn't in the stop's route filter.
6. **Pass 4: `routes.txt`.** For matching routes: `route_short_name`, `route_long_name`, `route_type`, `route_color`, `route_text_color`.
7. **Pass 5: `calendar.txt` / `calendar_dates.txt`.** For matching service IDs: weekday bitmask, start/end date, added/removed exception dates.
8. **Pass 6: `frequencies.txt`.** For matching trips: `start_time`, `end_time`, `headway_secs`, `exact_times`.
9. **`agency.txt`.** Agency timezone (required for all time math).
10. **Write the index** (§6.3) to temp, fsync, rename over the live index. Delete unzipped CSVs to reclaim space (or keep for debugging).

### 6.3 Index file format

After filtering, a busy stop is a few thousand records per week. At ~24 bytes each, the index is tens of KB, so **the whole index is loaded into RAM at boot.** No on-disk lookup structures needed.

```text
Header
  magic            u32   "OBAX"
  version          u16
  feed_hash        [u8; 16]
  built_at         u32   (unix time)
  agency_tz        string ref

String table
  Deduplicated UTF-8 strings: trip IDs, route IDs, headsigns,
  route names, stop names. Referenced by u16/u32 index.
  (Real trip IDs must be kept to match GTFS-RT.)

Routes table
  route_id_ref, short_name_ref, long_name_ref, type, color, text_color

Services table
  service_id_ref, weekday_mask u8, start_date u32, end_date u32,
  exceptions: [(date u32, type u8)]

Frequencies table
  trip_ref, start_secs u32, end_secs u32, headway_secs u16, exact_times u8

Stop-times records (fixed size, sorted by stop, then departure time)
  stop_ref           u16
  trip_ref           u32   (string index of trip_id)
  route_ref          u16
  service_ref        u16
  headsign_ref       u32   (stop_headsign if present, else trip_headsign)
  arrival_secs       u32   (seconds from service-day start; may exceed 86400)
  departure_secs     u32
  stop_sequence      u16
  flags              u8    (first_stop, last_stop, no_pickup, no_dropoff, frequency_based)
```

**Times are stored as seconds since the start of the service day**, not clock time. GTFS allows times past 24:00:00 (e.g., 25:30:00), which belong to the previous service date. "Service day start" is noon minus 12 hours in the agency timezone, per the GTFS spec, which matters on DST transition days.

---

## 7. Real-time ingestion pipeline

### 7.1 Polling

Poll TripUpdates every ~30 seconds (configurable; respect agency rate limits). VehiclePositions and Alerts optional.

### 7.2 Memory strategy

A large agency's TripUpdates feed can be several MB. Decoding the whole `FeedMessage` with prost at once won't fit in internal RAM.

- **Phase 1 (with PSRAM):** download the whole body into PSRAM; walk it with a **streaming protobuf reader** that iterates top-level `entity` fields, peeks at `trip_update.trip.trip_id`, and only fully decodes (with prost) entities whose trip ID is in the index's trip set. Everything else is skipped by length prefix.
- **Phase 2 (no PSRAM / lower latency):** stream the HTTP body directly through the same skipping reader without buffering the whole feed.

The protobuf wire format (varints + length-delimited fields) makes a skipping reader small and straightforward.

### 7.3 What we keep per matching trip

```text
trip_id, start_date (service date), schedule_relationship,
vehicle_id, timestamp,
stop_time_updates: [(stop_sequence, stop_id, arrival delay/time,
                     departure delay/time, schedule_relationship)]
trip-level delay (if provided)
vehicle current_stop_sequence, current_status (from TripUpdate.vehicle or VehiclePositions)
```

Only a handful of trips will match, so this is tiny.

---

## 8. Arrivals-and-departures business logic

This is the heart of the design: the logic between raw feeds and the list on screen. It should mirror what OBA does for `arrivals-and-departures-for-stop`.

### 8.1 Inputs

- Stop ID (and route filter)
- Query time *t* (now)
- `minutesBefore` (default 5), `minutesAfter` (default 35)

### 8.2 Determine active service dates

For time *t* in the agency timezone, candidate service dates are **today and yesterday** (yesterday for trips with times past 24:00). If the index contains times beyond 48:00, extend accordingly.

A service is active on date *d* if:

- `calendar` says so (weekday bit set and *d* within start/end), **and** not removed by a `calendar_dates` exception, **or**
- `calendar_dates` adds it on *d*.

### 8.3 Build the candidate set from a padded window

Pull scheduled stop-times whose scheduled time falls in a window **wider** than what we'll show, because real-time can move trips into or out of view:

- Display window: `[t − minutesBefore, t + minutesAfter]`
- Candidate window: `[t − minutesBefore − 30 min, t + minutesAfter + 10 min]`, OneBusAway's `runningLateWindow` and `runningEarlyWindow`. A bus scheduled up to 30 minutes before the display window can still be shown if it's running late, and one scheduled up to 10 minutes after it if it's running early. Trips outside the padding are never considered, however late or early they are, so OBA Pocket and OneBusAway show the same buses.

For each active (service date, record) pair, compute absolute scheduled times:
`scheduled = service_day_start(d) + arrival_secs / departure_secs`.

### 8.4 Expand frequency-based trips

For trips in `frequencies.txt`:

- `exact_times = 1`: generate concrete trip instances at each headway; treat like scheduled trips.
- `exact_times = 0`: these are headway-based. Display as "every N min" or as estimated times, and flag them so the UI doesn't present them as exact.

### 8.5 Match real-time

For each candidate, look up a trip update by **(trip_id, service date)**. GTFS-RT `start_date` disambiguates the same trip ID across days. If `start_date` is absent, assume the service date closest to now.

Then compute the prediction for *our stop*, in priority order:

1. **Direct update:** a StopTimeUpdate for our `stop_sequence` (or `stop_id` if sequence absent). Use its absolute time if given, else scheduled + delay.
2. **Propagated delay:** no update for our stop, but updates for earlier stops exist. Take the **latest earlier** StopTimeUpdate and carry its delay forward to our stop. (This is the standard GTFS-RT rule and what OBA does.) Never propagate a delay backward from a later stop.
3. **Trip-level delay:** use `TripUpdate.delay` if present.
4. **Vehicle position only:** if only a vehicle position exists, we know the vehicle is active but can't compute a precise delay without shape-based interpolation. Mark as "tracked" but show schedule (or omit prediction). Revisit if we add shapes.
5. **No real-time:** show scheduled time, `predicted = false`.

Prediction fields: `predictedArrivalTime`, `predictedDepartureTime`, `predicted` flag, `vehicleId`.

### 8.6 Schedule relationships and edge cases

| Case | Policy |
|---|---|
| Trip `CANCELED` | Show as canceled (struck through / "Canceled"), or hide; configurable. Default: show |
| Stop `SKIPPED` | Show as "Stop skipped" or hide; default: show |
| Trip `ADDED` / `NEW` (not in static schedule) | List it at the time the feed predicts, when the feed names its route and that route serves the stop; the route's name and a headsign come from the schedule |
| `NO_DATA` on a StopTimeUpdate | Treat as no prediction for that stop; fall back to schedule |
| Stale prediction | If update `timestamp` is older than a threshold (e.g., 10–15 min), drop the prediction and show schedule |
| Trip already passed our stop | If vehicle `current_stop_sequence` > our `stop_sequence`, drop the arrival even if inside the window |
| `pickup_type` / `drop_off_type` = 1 | If no pickup at our stop, it's an arrival-only (and vice versa); affects which time we show |

### 8.7 Final filter and sort

Keep entries whose **effective time** (predicted if present, else scheduled) falls in the display window `[t − minutesBefore, t + minutesAfter]`. Sort by effective time.

### 8.8 Display-level fields

| Field | Rule |
|---|---|
| Headsign | `stop_headsign` overrides `trip_headsign` |
| Which time to show | First stop of trip → departure. Last stop of trip → arrival. Otherwise → departure (rider-facing default) |
| Minutes away | `effective_time − now`, rounded; "Now"/"Due" under ~1 min |
| Real-time indicator | Distinguish predicted vs. scheduled (OBA's green/blue vs. gray convention, or an icon) |
| Early/late | `predicted − scheduled` → "On time", "N min late", "N min early" |
| Stops away | `our_stop_sequence − vehicle.current_stop_sequence`, when vehicle info exists |
| Route | `route_short_name` (fall back to long name) with route color |
| Alerts (later) | Service alerts whose informed entities match our stop, routes, or trips |

---

## 9. Time correctness

Time math is where this project will most often be wrong if we're careless.

- Sync the clock via SNTP on boot and periodically; don't show predictions until time is synced.
- Do all service-day math in the **agency timezone** from `agency.txt`, with compiled-in tz rules (DST).
- "Service day start" is noon minus 12h local, so on DST transition days the day is 23 or 25 hours long.
- Handle 24:00+ times by checking yesterday's services.

---

## 10. Device runtime architecture

Tasks (ESP-IDF FreeRTOS threads from std Rust):

1. **Network/time task:** Wi-Fi connection management, SNTP.
2. **Static updater task:** nightly/weekly bundle check and rebuild (§6). Low priority; must not starve the UI.
3. **RT poller task:** fetch and filter TripUpdates every ~30 s (§7), publish a small snapshot.
4. **Arrivals engine:** on each RT snapshot or every N seconds, run §8 against the in-RAM index and latest RT snapshot.
5. **Display task:** render the arrivals list; refresh minutes-away each ~15–30 s even without new RT data.

Shared state between tasks is small (index in RAM, latest RT snapshot), so a `Mutex`/`Arc` swap per update is fine.

The firmware so far runs this as one loop: poll, compute arrivals, print the text board to serial, and redraw the display when due.

### 10.1 The e-ink display (milestone 3)

The first display is Adafruit's 2.13" HD tricolor eInk FeatherWing on an ESP32 Feather V2. E-ink changes the display rules above:

- **A refresh is slow and visible.** A tricolor refresh takes ~15 s and flashes the panel. So the device shows **clock times** (`2:07`) instead of minutes away, which stay correct between refreshes. It redraws only when the board's content changes, and at most every 3 minutes.
- **Color carries the status.** Bold means a real-time prediction, regular means the schedule. Red means 2+ minutes late, canceled, or skipped. `~` marks a headway estimate. Early buses aren't flagged; the time already reflects it.
- **Departed buses are dropped** from the board, since a clock time already past is useless on a screen that may not redraw for minutes.
- **Space is shared.** The rows that fit under the stop title bars are dealt out to the stops in turn. A stop with nothing coming gets a "No buses in the next N min" line when there's room.
- **Same drawing everywhere.** `oba-pocket-core`'s `screen` feature (no_std; embedded-graphics + u8g2 bitmap fonts) draws the board on any `DrawTarget` in terms of roles (paper, ink, alert). For this panel the target is `screen::Frame`, the SSD1680's two RAM planes, which the firmware sends as they are; `oba-pocket screen out.png` renders the same board on a desktop for previews.
- **Stop titles.** Stops on opposite sides of a street often share a GTFS name, so a stop's config can set a `title`, which replaces the name in the index.

### 10.2 The 16×2 character LCD

The second display is a 1602 character LCD (HD44780 behind a PCF8574 I²C expander) on a Freenove ESP32-WROVER, picked with the firmware's `wrover-lcd` feature. Its rules differ from e-ink's:

- **It redraws instantly,** so it counts down **minutes** (`3m`, `now`) like the OneBusAway apps, recomputed each time a screen is shown, not only when a poll lands.
- **A route per screen.** The top row holds the stop's name (or `title`), cut to 16 characters. The bottom row holds one route and as many of its next times as fit: `C  6m 14m 24m`. Screens step every 3 s through each stop's routes (in order of their next bus), then the next stop. Destinations don't fit; at most stops a route goes one way, and a `title` like "SLU northbound" carries the direction. Long route names shorten to their first word (`C Line` → `C`). `~` marks a headway estimate; `canc` and `skip` mark canceled and skipped stops. No color, so lateness isn't flagged; the minutes already reflect it.
- **Its own thread.** A poll can spend ~20 s downloading, so the LCD rotates on a separate thread that reads the latest arrivals from a mutex. Before the first poll it shows what the board is doing (joining Wi-Fi, setting the clock).
- **ASCII only.** The LCD's ROM is ASCII plus Japanese katakana. `core::text::fold` turns typographic punctuation into ASCII and strips accents (the e-ink board folds to its fonts' Latin-1 the same way); what's left outside ASCII shows as `?`, and a stop name with nothing left shows as `Stop <id>`. `~` (an arrow in ROM) is a custom glyph.
- **5 V.** The module needs 5 V and pulls SDA and SCL up to it, while the ESP32's pins are 3.3 V. A BSS138 level shifter between them is the safe wiring.

`oba-pocket-core`'s `lcd` module lays out the screens for any `Geometry` (no_std, no feature needed); the firmware only sends characters.

### 10.3 Other displays

The two displays above are references, not the limit. The pieces between the arrivals and a display are shared and display-neutral:

- `core::display::Snapshot` is a poll's buses, owned, so a display can keep them past the poll and recompute countdowns between polls. Route and headsign are stored once per pair. `Departure` is a bus as a layout sees it, implemented by both `Arrival` and snapshot buses.
- `screen::Panel` describes a pixel display: its size, a `Layout` (fonts and metrics; `SMALL` for ~128×64, `DEFAULT` for the FeatherWing), and a `TimeStyle` (clock times for slow refresh, countdowns for fast). `Mapped` adapts any driver's colours; two-colour displays draw alerts inverted (`AlertStyle::Inverse`).
- The firmware's `Display` trait (`status` / `prepare` / `show`, with an associated `Pending` type) is all `main.rs` sees. `prepare` runs while the poll's arrivals are alive and `show` after they're freed, so a display's own data never stacks on top of the poll's; the e-ink returns `None` during its cooldown and builds nothing.

[Adapting OneBusAway Pocket to your display](adapting.md) walks through adding one. A fast-refresh pixel display (OLED or TFT) is the next reference.

---

## 11. Performance expectations

| Operation | Rough expectation |
|---|---|
| Download static bundle (tens of MB over Wi-Fi) | tens of seconds to a few minutes |
| Unzip on-device | ~1–2 MB/s; minutes for a large agency |
| stop_times scan (hundreds of MB from SD) | minutes per pass; SDMMC mode helps |
| Full rebuild, large agency | ~5–20+ minutes; run off-hours |
| RT poll + filter | well under a few seconds |
| Arrivals computation | milliseconds |

These are estimates to validate early with a real King County Metro bundle.

---

## 12. Setup and operations (later)

- Captive-portal Wi-Fi setup.
- Configuring stops: initial version via a config file on the SD card. Later: a captive-portal page, or pick stops on a phone and push config.
- OTA firmware updates.
- On-screen status for "updating schedule," "no real-time," "clock not synced," "feed error."

---

## 13. Risks and open questions

1. **Rebuild time on very large feeds.** Validate the multi-pass stop_times approach against King County Metro early; consider a single pass that captures both matching rows and per-trip min/max sequence if RAM allows.
2. **Trip ID stability.** Some agencies' RT trip IDs don't exactly match static IDs, or vary across feed versions. Need a fallback or at least a clear error.
3. **`ADDED` trips.** Listed when the feed gives a route and a time for the stop; an update with only stop sequences or delays can't be placed.
4. **Vehicle-position-only agencies.** Agencies that publish positions but not trip updates would need shape-based interpolation to produce predictions. Out of scope for v1, but a real gap for some regions.
5. **Distance from stop.** Deferred; would need filtered shape segments in the index.
6. **Parent stations / multi-platform stops.** Decide whether a configured parent station expands to its children.
7. **Feed discovery.** How does a non-technical user find their agency's feed URLs? (Mobility Database / Transitland lookups are a possible companion feature.)
8. **Behavior parity with OBA.** Build a test harness that compares this engine's output to a real OBA server's `arrivals-and-departures-for-stop` for the same stop and time. This is the best way to prove the "same experience" goal.

---

## 14. Suggested milestones

1. **`oba-pocket-core` + `oba-pocket-cli` on a laptop:** streaming GTFS indexer + arrivals engine + RT matching, validated against a live OBA server for a Seattle stop. Build the core as no_std + alloc from day one.
2. **Port to ESP32 std mode:** SD card, Wi-Fi, SNTP, index load, RT polling; print arrivals to serial.
3. **Display:** render the arrivals list. *Done for the tricolor e-ink FeatherWing (§10.1) and a 16×2 character LCD (§10.2).*
4. **On-device static rebuild:** download/unzip/index a full King County Metro bundle on the device; measure time.
5. **Polish:** captive portal, OTA, error states, enclosure.
6. **Parity harness:** automated comparison against OBA across several stops and times of day.
