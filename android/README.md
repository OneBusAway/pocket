# OneBusAway Pocket for Android

The Android app: every stop in your city on a map, with real-time arrivals read straight from your transit agency's public GTFS and GTFS-Realtime feeds. No account and no server. It does what the [iPhone app](../ios) does, on the same Rust core ([`oba-pocket-ffi`](../crates/oba-pocket-ffi)), called from Kotlin through UniFFI.

## Try a CI build

Debug APKs are built on pushes to `main`, pull requests, and manual CI runs. They run on Android 8.0 (API 26) and newer on ARM64 (`arm64-v8a`) or `x86_64` devices.

1. Sign in to GitHub and open [Actions → CI](https://github.com/OneBusAway/pocket/actions/workflows/ci.yml).
2. Select the run for the branch and commit you want to test. Once the **Android app** job's **Upload Android debug APK** step succeeds, download **android-debug-apk** from the run's **Artifacts** section. Artifacts are kept for 14 days; the APK is uploaded even if the emulator tests fail, so check their result separately.
3. Extract `app-debug.apk` from the downloaded ZIP, copy it to your phone, and open it. If prompted, allow that browser or file manager to install unknown apps.

Alternatively, with Android Platform Tools installed, enable USB debugging, connect the phone, approve its debugging prompt, and run:

```sh
adb install -r app-debug.apk
```

These APKs use Gradle's debug signing key. CI runners can generate different keys between builds, so Android may refuse to install a newer CI APK over an existing CI or locally built app (`INSTALL_FAILED_UPDATE_INCOMPATIBLE`). If that happens, uninstall OBA Pocket and then install the new APK. **Uninstalling deletes the app's downloaded schedules, saved stops, and settings.** The `-r` flag only preserves app data when the signing keys match.

## Prerequisites

- **Android Studio**, or the Android SDK on its own, with:
  - SDK Platform 37 (the app compiles against API 37.2 and targets API 36; it runs on Android 8.0, API 26, and newer);
  - the **NDK** (SDK Manager → SDK Tools → NDK, or `sdkmanager "ndk;28.2.13676358"`).
- **Java 21.** Gradle uses it as the toolchain. Android Studio's bundled JDK works.
- **Rust**, pinned by the repository's `mise.toml` (`mise install`), plus **cargo-ndk**: `cargo install cargo-ndk`. `mise run android-core` adds the Android Rust targets itself.
- `ANDROID_HOME` set to the SDK, e.g. `export ANDROID_HOME=$HOME/Library/Android/sdk`. Opening `android/` in Android Studio writes `local.properties`, which works too.

## Building and testing

From the repository root:

```sh
mise run android-core   # the Rust core for phones (arm64), the emulator (x86_64, arm64) and this computer, plus the Kotlin bindings
mise run android-build  # the debug APK: android/app/build/outputs/apk/debug/app-debug.apk
mise run android-check  # what CI runs first: JVM unit tests, Android lint, and the debug build (no emulator)
mise run android-test   # JVM unit tests, then UI tests on a running emulator or a connected phone
```

`android-core` must run before Gradle can build. It writes the native libraries (`app/src/main/jniLibs`), the generated Kotlin bindings (`app/src/main/java/org/onebusaway/pocket/core/oba_pocket_ffi.kt`), and a library for this computer (`app/build/rust-host`) that the JVM tests load. All of it is gitignored. Run it again after changing the Rust crates.

After that, Gradle works directly from `android/`:

```sh
./gradlew :app:assembleDebug
./gradlew :app:testDebugUnitTest          # fast; no emulator
./gradlew :app:connectedDebugAndroidTest  # needs an emulator or a phone
```

### Made-up data

`adb shell am start -n org.onebusaway.pocket/.MainActivity --ez demo true` runs the app on a handful of made-up downtown Seattle stops, with a quick fake setup and saved stops kept only in memory. It's useful for screenshots and for trying the UI offline. The UI tests use the same data.

## How the code is organized

All of it is under `app/src/main/java/org/onebusaway/pocket/`.

| Package | What's in it |
|---|---|
| `core` | The generated UniFFI bindings to the Rust core: `Pocket`, its records, and `PocketException`. Not checked in. |
| `net` | `AndroidHttpTransport`: the core fetches feeds through Android's own HTTPS stack, installed once by `PocketApplication`. |
| `service` | `PocketService`, the app's interface to the core (`LivePocketService` runs each call off the main thread), and `DemoPocketService`. `Storage.kt` holds saved stops and the automatic-update throttle in SharedPreferences. `AppVisibility` tracks whether the app is on screen. |
| `model` | Plain Kotlin state holders, one per screen, each exposing a `StateFlow`. They're ported from the iPhone app's models, with the same rules: `AppModel` (which screen, first run, Change Agency, the automatic weekly update), `SetupModel` (building the map, with Cancel and Retry), `MapModel` (the viewport, search, the selected stop, My Stops, the 30-second refresh), `SettingsModel`, `FeedForm`, and `ScheduleAge`. Rider-facing text comes from `RiderText.kt`, `StopText.kt`, and `ArrivalRow.kt`. They take a `Strings` interface, so the JVM tests read the same `strings.xml`. |
| `ui` | Jetpack Compose screens: `RootScreen` switches between `WelcomeScreen`, `FeedFormScreen`, `BuildingScreen`, and `map/MapScreen`, with `SettingsScreen` and `WantMoreScreen` as full-screen dialogs. `ui/map` has the MapLibre map (`StopMap`, with OpenFreeMap's Liberty style, or its Dark style in dark mode, switched with the theme), the search field, the bottom-sheet panels (My Stops and the selected stop), arrival rows, and location. `ui/theme` has the colors. |
| `widget` | The home screen widget (Glance), matching the iPhone widget: see below. |

`PocketApplication` makes one `AppModel` per process, so setup and Update Now keep running across rotation. `MainActivity` only shows it.

### The home screen widget

`widget/StopWidget.kt` shows one saved stop's next buses in small and medium sizes (each with a taller variant), as the iPhone widget does. What it shows comes from `model/StopWidget.kt` (`StopWidgetTimeline`, unit tested), which reads the shared schedule through `Pocket.reader` and never writes. `ChooseStopActivity` is its configuration screen, where the rider picks which saved stop to show. Tapping the widget opens the app on that stop (`obapocket://stop?id=…`, handled by `MainActivity`).

Android redraws widgets only when asked, unlike iOS timelines. `WidgetRefresh` redraws every 15 minutes with WorkManager, and at once when a stop is saved or unsaved, when the schedule changes, or when the language changes. The minutes are counted at each redraw, and the widget always shows "As of" with the time.

### Strings and translations

The English strings are in `app/src/main/res/values/strings.xml`, using the iPhone app's English. The translations in `values-<language>/` (the iPhone app's 24 languages; `b+zh+Hans`, `b+zh+Hant` and `b+fil` for Chinese and Filipino) were generated from `ios/OBAPocket/Support/Localizable.xcstrings`, matching each Android string to its iOS key by the English text. When iOS strings change, update the Android ones to match.

Some strings exist only on Android: the TalkBack action labels (imperative, where iOS has third-person hints; "Show the whole alert" is one), the map credits, "No app on this phone can open the link" and Change Agency's message (which says "phone" where iOS says "iPhone"). These were translated for Android, not by the iPhone app's translators, and are worth a native speaker's review.

"2 minutes ago" and file sizes come from the phone's own formatters (ICU), as on iOS. Their English strings are only for the JVM tests and are marked `translatable="false"`. `res/xml/locales_config.xml` lists the languages for Android's per-app language setting (Settings > Apps > OBA Pocket > Language), so keep it in step with the `values-*` folders. To try a language: `adb shell cmd locale set-app-locales org.onebusaway.pocket --locales ar`.

`./gradlew :app:lintDebug` checks for missing or extra translations and mismatched format arguments. It must pass.

Tests:

- `app/src/test`: JVM unit tests for the models (and the widget's content) against a fake `PocketService`. `LiveCoreTest` also runs the real core on a small GTFS fixture.
- `app/src/androidTest`: Compose UI tests on the made-up data. They cover the first run through to a saved stop in My Stops, the feed form, Settings (Update Now and Change Agency), and an accessibility pass: every tappable element is at least 48 dp and labeled, every screen has a heading, and each bus is read as one sentence.

