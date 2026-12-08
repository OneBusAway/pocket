# OneBusAway Pocket for iPhone

- `OBAPocket/`: the iPhone app (SwiftUI and MapKit), target "OBA Pocket".
- `OBAPocketTests/`, `OBAPocketUITests/`: its unit tests (Swift Testing) and
  a UI walkthrough (XCTest).
- `OBAPocketCore/`: a local Swift package wrapping the Rust core
  (`crates/oba-pocket-ffi`): setup, the stop map, search, and arrivals. The
  app depends on it by path and does `import OBAPocketCore`.
- `OBAPocket.xcodeproj`: the Xcode project: the app, its widget, the tests,
  and the shared "OBA Pocket" scheme. Edit it in Xcode. The widget compiles
  a few of the app's files too (`OBAPocket/Widget`, and the models, services
  and views it needs); give a new file the widget uses both targets.

## Building

On a Mac with Xcode 26 or later:

```sh
mise run ios-xcframework   # build the package (the Rust core and its bindings)
open ios/OBAPocket.xcodeproj
mise run ios-test          # the package's Swift smoke tests, on the Mac
mise run ios-app-test      # the app's unit and UI tests, on an iOS simulator
```

`ios-app-test` builds the package first, then runs
`xcodebuild test` on the "iPhone 18 Pro" simulator; set `IOS_SIMULATOR` to
use another.

`ios-xcframework` (`scripts/build-xcframework.sh`) installs the Rust targets
it needs with `rustup`, then writes:

- `OBAPocketCore/OBAPocketCoreFFI.xcframework`: `liboba_pocket_ffi.a` for
  iPhone (`ios-arm64`), the simulator on Apple silicon
  (`ios-arm64-simulator`), and the Mac (`macos-arm64`, for `swift test`),
  with its C header.
- `OBAPocketCore/Sources/OBAPocketCore/Generated/OBAPocketCore.swift`: the
  Swift bindings, from UniFFI.

Both are gitignored. Run the task again after changing the Rust code. The
Rust code keeps its line tables, so the app's dSYM (and TestFlight's crash
reports) name its functions and lines.

## Releasing to TestFlight

The project signs automatically with the Open Transit Software Foundation's
team (`DEVELOPMENT_TEAM = 4ZQCMA634J`, which owns `org.onebusaway.pocket`).
For each build:

```sh
mise run ios-archive   # ios/build/OBAPocket.xcarchive, with a new build number
mise run ios-upload    # to App Store Connect, for TestFlight
```

The build number is the UTC date and time (`261202.2130`), so each upload's
is higher than the last; `BUILD_NUMBER=…` overrides it. Raise
`MARKETING_VERSION` (the app's and the widget's, which must match) in
Xcode for a new version. `ios-upload` needs
Xcode signed in to an account on the team; Xcode's Organizer works too.

App Store Connect's test information (what to test, review notes, the
privacy policy) is in [`docs/testflight.md`](../docs/testflight.md). Each
target has a privacy manifest (`PrivacyInfo.xcprivacy`) giving Apple's
reasons for the file, disk-space and `UserDefaults` APIs it uses; after
adding a dependency, check `nm -u` on a Release build for new ones.

## The app

The app opens on Welcome until an agency is set up, then on the stop map.

- `Models/AppModel.swift`: which screen is showing (Welcome, Your Agency's
  Feeds, Building your map, the map), Settings, and Change Agency.
- `Models/SetupModel.swift`: "Building your map", turning setup's progress
  into three steps. Settings' Update Now reuses it. It asks iOS for time to
  keep going when the rider leaves the app (`Services/BackgroundTime.swift`),
  keeps the screen on while the map builds, and starts again (twice at
  most) if it fails after iOS suspended it.
- `Models/ScheduleAge.swift`: when the schedule needs updating (a week old,
  or two days from its last day of service) and when it has run out.
  `AppModel` updates it by itself whenever the map shows or the app comes
  back, at most hourly, as Update Now would; once it has run out, the panel
  under the map says so.
- `Models/MapModel.swift`: the map's stops (loaded for the viewport once it
  rests), search, the selected stop (every bus in the next 35 minutes, and
  its route filter), and My Stops.
- `Views/MapPanel.swift`: the panel under the map
  ([FloatingPanel](https://github.com/scenee/FloatingPanel)): its three
  sizes, and its glass.
- `Design/AppIcon/*.svg`: the app icon (the bus from the OneBusAway mark),
  light, dark and tinted. `mise run ios-icon` renders them into the asset
  catalog; change the SVGs, not the PNGs.
- `Models/ArrivalRow.swift`: an arrival as a rider reads it: "9:01 PM · 3 min
  late", "now", route colours, and its VoiceOver label.
- `Services/PocketService.swift`: everything the models ask of the core, as
  a protocol. `LivePocketService` runs `Pocket`'s blocking calls off the main
  actor; the tests use a fake.
- `Services/SavedStops.swift`: My Stops, as ordered stop IDs in
  `UserDefaults`.
- `Services/StorageLocation.swift`: where both live, shared with the widget
  through the App Group `group.org.onebusaway.pocket`:
  - `Application Support/Pocket` (the app's own): setup's lock and its
    working files (the download, the half-built schedule).
  - `<App Group>/Pocket`: only the finished schedule (`feed-<id>.sqlite`)
    and `state.json`, which setup moves in when it's done. The widget opens
    them read-only and takes no locks, so iOS never kills the app for
    holding a lock in a shared container while suspended.
  - Saved stops: the App Group's `UserDefaults` suite.
  - Feed API keys (the real-time key, and header values saved by older
    versions): the Keychain, in the App Group's access
    group, through `KeychainSecretStore` (in OBAPocketCore), which
    `LivePocketService` passes to each `Pocket` it opens.
    `state.json` keeps their names with blank values; keys saved
    there by an older version move to the Keychain at the next launch.
    The real-time key goes with Trip Updates and Service Alerts requests
    only, never to the schedule's server.

  Installs from before the widget kept everything in
  `Application Support/Pocket` and the standard defaults; the first launch
  moves the schedule and saved stops across, once.

### The widget

`OBAPocketWidget` (a WidgetKit extension) shows a saved stop's next buses:
small and medium on the Home Screen, rectangular and inline on the Lock
Screen. It shows the first saved stop unless the rider picks another (Edit
Widget, `ChooseStopIntent`), and always says when its times are from.
Tapping it opens the app at that stop (`obapocket://stop?id=…`, in
`Widget/PocketLink.swift`).

Its timeline, views and link are in `OBAPocket/Widget`, compiled into both
targets so the app's tests cover them. Each timeline reads the shared
schedule with `Pocket.reader(sharedDir:secrets:)` and lays out a minute-by-minute
countdown for the next half hour; the app asks for new timelines whenever
saved stops change, setup finishes, Update Now runs or the agency is reset.

`WidgetScreenshotTests` renders every size and state, light and dark, at
the default and a large text size:

```sh
xcodebuild test -project OBAPocket.xcodeproj -scheme "OBA Pocket" \
  -destination "platform=iOS Simulator,name=iPhone 17" \
  -only-testing:OBAPocketTests/WidgetScreenshotTests \
  -testLanguage ar WIDGET_SCREENSHOTS=/tmp/widget
```

`WidgetUITests` puts the real widget on the simulator's Home Screen with the
King County Metro feed, then taps it (needs the network; see its comment).

Launch with `-demo` for made-up downtown Seattle stops and buses, with no
network (the UI test does this).

### Languages and accessibility

The app speaks OneBusAway's 24 languages besides English: Amharic, Arabic,
Chinese (Simplified and Traditional), Farsi, French, Haitian Creole, Hindi,
Japanese, Khmer, Korean, Lao, Oromo, Polish, Portuguese, Punjabi, Russian,
Samoan, Somali, Spanish, Tagalog (`fil`), Tigrinya, Ukrainian and
Vietnamese. Every string a rider sees or hears, VoiceOver's included, is in
`OBAPocket/Support/Localizable.xcstrings` (and `InfoPlist.xcstrings` for the
app's name and location prompt), with a comment for translators. The
translations are machine-made and marked "needs review": have a native
speaker check a language before relying on it.

After adding or changing a string, run `mise run ios-strings` to put it in
the catalog, then translate it. `LocalizationTests` fails while any language
is missing a string or has the wrong placeholders. The product name stays
"OneBusAway Pocket" or "OBA Pocket" in every language.

The core's errors (and why real-time is unavailable) reach Swift as data,
with their details; `RiderProblem` (in `OBAPocketCore`) maps each one so
the app can say it in the rider's language.

`WalkthroughUITests` runs Apple's accessibility audit on every screen in
English, in Arabic (right to left) and at the largest text size; the few
issues it skips are false positives, each explained there.
`ScreenshotUITests` saves screenshots of each screen for checking layouts by
eye; see the comment at its top.

## Using the package

Add `ios/OBAPocketCore` to an Xcode project as a local package and link the
`OBAPocketCore` product. Then:

```swift
import OBAPocketCore

let pocket = try Pocket(dataDir: dataDirectory.path())
// Or, to share the schedule with an extension:
// Pocket.withDirectories(workDir: appOnly.path(), sharedDir: appGroup.path(), secrets: keychain)
// and, in the extension, Pocket.reader(sharedDir: appGroup.path(), secrets: keychain),
// where keychain = KeychainSecretStore(accessGroup: appGroupID) keeps API keys
// out of the shared state.json.
if !pocket.isSetUp() {
    _ = try pocket.setup(config: seattlePreset(), listener: progress)
}
let board = try pocket.arrivals(stopId: "431", nowUnix: Int64(Date.now.timeIntervalSince1970), windowMinutes: 35)
```

Every `Pocket` method blocks on disk or network: call it off the main actor
(for example from a detached `Task`). `Pocket` is thread-safe; keep one per
data directory. `setup` reports progress on the thread running it, and
`cancelSetup()` stops it from any thread.

Give `Pocket` a directory of its own (`reset()` empties it), such as one in
Application Support. To share the schedule, give `withDirectories` the
app's own directory for setup's working files and lock, and an App Group
directory for the finished schedule; a `reader` on the App Group directory
sees each finished setup, never writes, and takes no file locks.
`PocketError` conforms to `LocalizedError`; its `message` is written for
riders.
