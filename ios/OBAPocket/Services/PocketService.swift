import Foundation
import OBAPocketCore

/// A map viewport, in degrees.
struct Bounds: Equatable, Sendable {
    var minLat: Double
    var maxLat: Double
    var minLon: Double
    var maxLon: Double
}

/// Everything the app asks of OneBusAway Pocket's core. The app talks to
/// this, not to `Pocket`, so its models can be tested with a fake.
///
/// Every method may block on disk or network, so they're all `async`:
/// callers on the main actor stay responsive.
protocol PocketService: Sendable {
    func setupState() async -> SetupState
    func savedConfig() async -> FeedConfig?
    /// Sets up (or updates) `config`'s agency. `onProgress` is called in
    /// order, from a background thread.
    func setup(
        config: FeedConfig,
        onProgress: @escaping @Sendable (SetupProgress) -> Void
    ) async throws -> FeedStatus
    /// Stops a setup in progress, which then throws `PocketError.Canceled`
    /// (unless it has already built the map: then it finishes).
    func cancelSetup()
    func feedStatus() async throws -> FeedStatus
    func mapRegion() async throws -> MapRegion?
    func stops(in bounds: Bounds, maxCount: UInt32) async throws -> StopList
    func searchStops(query: String, limit: UInt32) async throws -> StopList
    func stop(id: String) async throws -> StopSummary?
    func arrivals(stopID: String, now: Date, windowMinutes: UInt32) async throws -> StopArrivals
    func arrivals(stopIDs: [String], now: Date, windowMinutes: UInt32) async throws -> [StopArrivals]
    func reset() async throws
    /// Replaces the real-time links and key of the agency set up, keeping
    /// its schedule, and checks Trip Updates once: the result's
    /// `lastRealtime` says whether they work. Saved even when they don't.
    func setRealtime(feeds: RealtimeFeeds) async throws -> FeedStatus
}

extension PocketService {
    /// The map and arrivals are ready.
    func isSetUp() async -> Bool { await setupState() == .ready }
}

/// `PocketService` backed by the Rust core. Each call runs off the main
/// actor (`@concurrent`), since `Pocket`'s methods block.
final class LivePocketService: PocketService {
    private let pocket: Pocket

    /// Feed API keys go in the Keychain, not `state.json`.
    private static let keychain = KeychainSecretStore(accessGroup: StorageLocation.keychainAccessGroup)

    /// The app's: setup works in `work`, and the finished schedule goes in
    /// `shared` (see `StorageLocation`).
    init(work: URL, shared: URL) throws {
        pocket = try Pocket.withDirectories(
            workDir: work.path(percentEncoded: false),
            sharedDir: shared.path(percentEncoded: false),
            secrets: Self.keychain
        )
        pocket.setLanguages(languages: Locale.preferredLanguages)
    }

    /// The widget's: reads the schedule in `shared`, never writing or
    /// locking anything there. Make a new one to see an update.
    init(readingFrom shared: URL) throws {
        pocket = try Pocket.reader(sharedDir: shared.path(percentEncoded: false), secrets: Self.keychain)
        pocket.setLanguages(languages: Locale.preferredLanguages)
    }

    @concurrent func setupState() async -> SetupState { pocket.setupState() }

    @concurrent func savedConfig() async -> FeedConfig? { pocket.savedConfig() }

    @concurrent func setup(
        config: FeedConfig,
        onProgress: @escaping @Sendable (SetupProgress) -> Void
    ) async throws -> FeedStatus {
        try pocket.setup(config: config, listener: ProgressListener(onProgress))
    }

    func cancelSetup() { pocket.cancelSetup() }

    @concurrent func feedStatus() async throws -> FeedStatus { try pocket.feedStatus() }

    @concurrent func mapRegion() async throws -> MapRegion? { try pocket.mapRegion() }

    @concurrent func stops(in bounds: Bounds, maxCount: UInt32) async throws -> StopList {
        try pocket.stopsInBounds(
            minLat: bounds.minLat, maxLat: bounds.maxLat,
            minLon: bounds.minLon, maxLon: bounds.maxLon,
            maxCount: maxCount
        )
    }

    @concurrent func searchStops(query: String, limit: UInt32) async throws -> StopList {
        try pocket.searchStops(query: query, limit: limit)
    }

    @concurrent func stop(id: String) async throws -> StopSummary? { try pocket.stop(stopId: id) }

    @concurrent func arrivals(stopID: String, now: Date, windowMinutes: UInt32) async throws -> StopArrivals {
        try pocket.arrivals(stopId: stopID, nowUnix: now.unixTime, windowMinutes: windowMinutes)
    }

    @concurrent func arrivals(stopIDs: [String], now: Date, windowMinutes: UInt32) async throws -> [StopArrivals] {
        try pocket.arrivalsForStops(stopIds: stopIDs, nowUnix: now.unixTime, windowMinutes: windowMinutes)
    }

    @concurrent func reset() async throws { try pocket.reset() }

    @concurrent func setRealtime(feeds: RealtimeFeeds) async throws -> FeedStatus {
        try pocket.setRealtime(feeds: feeds)
    }
}

/// Passes setup's progress reports to a closure.
private final class ProgressListener: SetupListener {
    private let handler: @Sendable (SetupProgress) -> Void

    init(_ handler: @escaping @Sendable (SetupProgress) -> Void) {
        self.handler = handler
    }

    func onProgress(progress: SetupProgress) { handler(progress) }
}

extension Date {
    var unixTime: Int64 { Int64(timeIntervalSince1970) }

    init(unixTime: Int64) {
        self.init(timeIntervalSince1970: TimeInterval(unixTime))
    }
}
