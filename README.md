# OneBusAway Pocket

A standalone version of OneBusAway that can run on ESP32 microcontrollers, mobile phones, or desktop computers without a OneBusAway server. Perfect for anyone who wants to know when their bus or train is coming, without the hassle of managing a server.

It reads an agency's public GTFS and GTFS-RT feeds directly and shows a OneBusAway-style arrivals board for the stops you care about. See [the vision](docs/oba-pocket-vision.md) and [the ESP32 design](docs/esp32-arrivals-design.md).

```text
$ oba-pocket --config pocket.toml
3rd Ave & Pike St (stop 431) · 8:52 PM
  E Line  Downtown Seattle                   8:52 PM         now  3 min early
  D Line  Downtown Seattle Uptown            8:57 PM       4 min  2 min early
  C Line  West Seattle Alaska Junction       8:57 PM       4 min  2 min late
  21      Westwood Village Via 35th Ave SW   9:07 PM      15 min  5 min late
  C Line  West Seattle Alaska Junction       9:10 PM      17 min  on time
```

## Quick start

```sh
mise install                       # Rust toolchain pinned in mise.toml
cp pocket.example.toml pocket.toml # King County Metro feeds, two downtown stops
cargo run --release -- --config pocket.toml
cargo run --release -- --watch     # refresh real-time data every 30 s, the schedule hourly
```

`--json` prints the same arrivals as JSON (unix-second times, OneBusAway-style field names) for scripts. `oba-pocket screen board.png` draws the board the ESP32's e-ink display shows (`--size 128x64 --mono --countdown` previews other displays), and `oba-pocket lcd --size 20x4` prints a character LCD's screens. To run it on other hardware, see [Adapting OneBusAway Pocket to your display](docs/adapting.md).

A stop in `pocket.toml` can set `title = "3rd & Pike (southbound)"` to replace its GTFS name everywhere, e.g. to tell apart the stops on either side of a street.

### The whole feed: finding stops, arrivals for any stop

```sh
cargo run --release -- import-db                                   # the feed into SQLite, about a second for King County Metro
cargo run --release -- stops-near --lat 47.6097 --lon -122.3378    # like OneBusAway's stops-for-location
cargo run --release -- search-stops pike                           # by name, or the start of a stop number
cargo run --release -- arrivals --stop 431 --stop 575              # any stops, configured or not
```

These use the feed database the phone app's stop map is built on (`oba-pocket-db`), kept in the cache directory (`--db` puts it elsewhere). `stops-near` takes `--radius` in meters or `--lat-span`/`--lon-span` in degrees, `--query` to look up a stop code, and `--max-count`.

### Checking parity with OneBusAway

```sh
cargo run --release -- parity --agency-id 1   # King County Metro on api.pugetsound.onebusaway.org
```

`parity` fetches the real-time feeds, asks a OneBusAway server's `arrivals-and-departures-for-stop` for each configured stop at the same time and window, and diffs the two lists by trip and service date: trips only one side lists, and predicted times more than `--threshold-secs` (60) apart. It exits non-zero above `--max-mismatch-percent` (10), or with fewer than `--min-compared` arrivals to compare (0). `--server` and `--key` (or `$OBA_API_KEY`) pick the server; the default is Puget Sound with the public `TEST` key, which is shared and rate limited, so the check waits and asks again when the server says it's busy. A `[parity]` section in the config can name the `agency_id` (and `server`) instead.

`mise run parity-live` runs it for every agency in [`parity/`](parity): King County Metro, Community Transit and Intercity Transit, whose real-time feeds come from different vendors. GitHub Actions does the same every weekday at the evening rush (`.github/workflows/parity.yml`), with each agency's report in the run's summary. To add an agency, add its `pocket.toml` there; its GTFS must use the stop and trip IDs the server does.

A live check can fail for reasons that aren't OBA Pocket's: the agency has published a schedule the server hasn't loaded yet, the server is busy, a download times out. So pull requests are checked against a frozen one instead. `parity --record DIR` saves everything a live check compared: the schedule's index for the configured stops, the real-time feeds as downloaded, the server's answers, and the time. `parity --frozen DIR` compares that again without the network, and gives the same report every time until a change to the code changes it.

- `mise run parity` runs the frozen check for every agency recorded in [`parity/frozen/`](parity/frozen), and allows no differences. This is the check on pull requests.
- `mise run parity-record` runs the live check and replaces an agency's recording when the two sides agree about every arrival. Run it at rush hour, when there's the most to compare, and commit the result. If a bus was reported between the two answers it won't agree; try again in a minute.

Record again after changing an agency's stops, or to capture a case worth keeping. A frozen check that fails after a change means the change moved an arrival the server and OBA Pocket used to agree about: fix the change, or, if the new answer is the right one, show why and record again.

The static GTFS zip is cached for 24 hours, and the schedule index built from it is cached next to it in the `OBAX` binary format (rebuilt only when the zip or your stops change) (`--refresh` forces a download; `--cache-dir` moves the cache). Stop and route IDs are raw GTFS IDs: OneBusAway's `1_431` is `stop_id = "431"`.

## Layout

| Crate | What it is |
|---|---|
| [`oba-pocket-core`](crates/oba-pocket-core) | `no_std` + `alloc`. Streaming GTFS CSV reader, filtered schedule index, GTFS-RT decoder (trip updates, vehicle positions, service alerts), arrivals engine, and display layouts (pixel boards of any size, character LCDs of any size). No I/O; platforms supply bytes and the time. |
| [`oba-pocket-db`](crates/oba-pocket-db) | `std`, for phones and desktops. Imports the whole feed into SQLite, finds stops (on a map, near a point, by name or number), and builds the core's index for any stop from it. |
| [`oba-pocket-ffi`](crates/oba-pocket-ffi) | The phone apps' interface (UniFFI): setup with progress, the stop map, search, and arrivals with real-time and service alerts. `mise run ios-xcframework` builds it into the Swift package in [`ios/`](ios); `mise run android-core` builds it for the Android app in [`android/`](android/README.md). |
| [`oba-pocket-cli`](crates/oba-pocket-cli) | The `oba-pocket` binary: config, HTTP + cache, reading GTFS from the zip, a text board. |
| [`oba-pocket-esp32`](crates/oba-pocket-esp32) | Firmware for an ESP32 Feather V2 with a tricolor e-ink FeatherWing, or a Freenove ESP32-WROVER with a 16×2 character LCD. Outside the workspace (Xtensa toolchain). |

The core's arrivals logic follows OneBusAway's `arrivals-and-departures-for-stop`: OneBusAway's 5/35-minute window, service days anchored at noon minus 12 h (so DST works), trips past 24:00, `calendar_dates` exceptions, matching trip updates by (trip ID, start date), predictions at the stop or carried forward from an earlier stop, untimed stops interpolated by distance, `frequencies.txt` trips (exact instances matched by `start_time`; headway-based windows listed once, "every N min", like OneBusAway), canceled trips, skipped stops, `NO_DATA`, and stale-prediction cutoffs. It is checked against the production Puget Sound OneBusAway server by `oba-pocket parity`.

## Development

```sh
mise run ci     # everything CI runs: fmt, clippy -D warnings, tests, no_std build
mise run test
mise run nostd  # builds the core for thumbv7em-none-eabihf to keep it std-free
mise run deny   # cargo-deny: dependency licenses must be Apache-2.0 compatible
mise run deny-firmware  # the same for the ESP32 firmware's crates
```

CI runs the same mise tasks in GitHub Actions on Linux and macOS, tests both phone apps (the iPhone app on a simulator; the Android app's unit tests, lint and build with `mise run android-check`, then its UI tests on an emulator), and builds the firmware for every board (`.github/workflows/firmware.yml`). Layout changes are checked against ASCII-art goldens in `crates/oba-pocket-core/tests/golden`; `UPDATE_GOLDEN=1 cargo test -p oba-pocket-core --features screen` rewrites them, so review their diff. The GTFS-RT test fixture in `crates/oba-pocket-cli/tests/fixtures` is committed as a binary; `regenerate.sh` rebuilds it from the textproto (needs `protoc`).

The phone apps' "Find Your Agency" list is `crates/oba-pocket-ffi/data/feed-catalog.json`: the agencies in the [Mobility Database](https://mobilitydatabase.org) catalog (CC0) whose feeds need no key. `scripts/feed-catalog.py` rebuilds it from the current catalog; review the diff, since it's a list of other people's links.

## MVP limitations

- A trip the agency runs on top of its schedule (`NEW`, or the older `ADDED`) is listed at a stop when the feed names its route, that route serves the stop, and the update gives a time for the stop. It has no scheduled time to be early or late against, and no vehicle position is matched to it.
- Service alerts show in the phone apps (for the stop, its station, its routes and trips, and its agency), not yet on the CLI's board or the ESP32.
- A single run (without `--watch`) only sees the current feed. With `--watch`, like OneBusAway, a trip that drops out of the feed keeps its last prediction for 5 minutes.

## License

Apache License 2.0, the same as the rest of OneBusAway. See [LICENSE](LICENSE). The e-ink board's bitmap fonts are Adobe/DEC X11 fonts under their own permissive license, whose notice must ship with anything that includes them: see [NOTICE](NOTICE).
