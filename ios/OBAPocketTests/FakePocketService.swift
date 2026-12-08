import Foundation
import OBAPocketCore
import Synchronization
@testable import OBAPocket

/// A `PocketService` the tests script and inspect.
final class FakePocketService: PocketService {
    struct State {
        var setUp = false
        /// What `setupState` says while not `setUp`.
        var whyNotSetUp: SetupState = .notSetUp
        var savedConfig: FeedConfig?
        var feedStatus = FakePocketService.status()
        var region: MapRegion? = MapRegion(centerLat: 47.6097, centerLon: -122.3378, latSpan: 0.02, lonSpan: 0.02)
        var stops: [StopSummary] = []
        var boundsLimitExceeded = false
        var boundsQueries: [Bounds] = []
        var searches: [String] = []
        var arrivals: [String: [ArrivalItem]] = [:]
        var realtime: RealtimeStatus = .available
        var alerts: [String: [AlertItem]] = [:]
        var arrivalCalls: [String] = []
        var multiArrivalCalls: [[String]] = []
        var stopLookups: [String] = []
        var setupConfigs: [FeedConfig] = []
        var cancels = 0
        var resets = 0
        var realtimeFeeds: [RealtimeFeeds] = []
        /// What the check `setRealtime` runs finds, for feeds with links.
        var realtimeCheck: RealtimeStatus = .available
        /// Thrown by `setRealtime`, which then saves nothing.
        var realtimeFailure: PocketError?
        var failure: PocketError?
        /// Stops whose times fail to load (asked for with others, they fail the lot).
        var failingStops: Set<String> = []
    }

    let state = Mutex(State())

    /// What `setup` does; by default, reports a normal setup and succeeds.
    let setupScript: Mutex<@Sendable (FeedConfig, @Sendable (SetupProgress) -> Void) async throws -> FeedStatus>

    init(stops: [StopSummary] = [], setUp: Bool = false) {
        state.withLock {
            $0.stops = stops
            $0.setUp = setUp
        }
        setupScript = Mutex({ _, report in
            report(.downloading(bytes: 0, totalBytes: 10_800_000))
            report(.downloading(bytes: 10_800_000, totalBytes: 10_800_000))
            report(.building(fraction: 0.5))
            report(.building(fraction: 1))
            report(.built(stops: 6268))
            report(.checkingRealtime)
            report(.realtimeChecked(status: .available))
            return FakePocketService.status()
        })
    }

    static func status(agency: String = "King County Metro") -> FeedStatus {
        FeedStatus(
            config: seattlePreset(), agencyName: agency, timezone: "America/Los_Angeles",
            importedAt: evening - 3600, lastServiceDate: 20271231, stopCount: 6268, routeCount: 150,
            storageBytes: 51_300_000,
            lastRealtime: RealtimeCheck(checkedAt: evening - 12, status: .available)
        )
    }

    var cancels: Int { state.withLock { $0.cancels } }

    private func failIfAsked() throws {
        if let failure = state.withLock({ $0.failure }) { throw failure }
    }

    func setupState() async -> SetupState { state.withLock { $0.setUp ? .ready : $0.whyNotSetUp } }

    func savedConfig() async -> FeedConfig? { state.withLock { $0.savedConfig } }

    func setup(
        config: FeedConfig,
        onProgress: @escaping @Sendable (SetupProgress) -> Void
    ) async throws -> FeedStatus {
        state.withLock { $0.setupConfigs.append(config) }
        let script = setupScript.withLock { $0 }
        let status = try await script(config, onProgress)
        state.withLock {
            $0.setUp = true
            $0.savedConfig = config
        }
        return status
    }

    func cancelSetup() { state.withLock { $0.cancels += 1 } }

    func feedStatus() async throws -> FeedStatus {
        try failIfAsked()
        return state.withLock { $0.feedStatus }
    }

    func mapRegion() async throws -> MapRegion? { state.withLock { $0.region } }

    func stops(in bounds: Bounds, maxCount: UInt32) async throws -> StopList {
        try failIfAsked()
        return state.withLock { s in
            s.boundsQueries.append(bounds)
            let inside = s.stops.filter {
                (bounds.minLat...bounds.maxLat).contains($0.lat)
                    && (bounds.minLon...bounds.maxLon).contains($0.lon)
            }
            return StopList(stops: Array(inside.prefix(Int(maxCount))), limitExceeded: s.boundsLimitExceeded)
        }
    }

    func searchStops(query: String, limit: UInt32) async throws -> StopList {
        try failIfAsked()
        return state.withLock { s in
            s.searches.append(query)
            let found = s.stops.filter { $0.name.localizedCaseInsensitiveContains(query) || ($0.code ?? $0.id).hasPrefix(query) }
            return StopList(stops: Array(found.prefix(Int(limit))), limitExceeded: found.count > limit)
        }
    }

    func stop(id: String) async throws -> StopSummary? {
        state.withLock { s in
            s.stopLookups.append(id)
            return s.stops.first { $0.id == id }
        }
    }

    func arrivals(stopID: String, now: Date, windowMinutes: UInt32) async throws -> StopArrivals {
        try failIfAsked()
        return state.withLock { s in
            s.arrivalCalls.append(stopID)
            let stop = s.stops.first { $0.id == stopID }
            return StopArrivals(
                stopId: stopID, stopName: stop?.name ?? stopID, stopCode: stop?.code, direction: stop?.direction,
                arrivals: s.arrivals[stopID] ?? [], realtime: s.realtime, alerts: s.alerts[stopID] ?? []
            )
        }
    }

    func arrivals(stopIDs: [String], now: Date, windowMinutes: UInt32) async throws -> [StopArrivals] {
        try failIfAsked()
        return try state.withLock { s in
            s.multiArrivalCalls.append(stopIDs)
            if stopIDs.contains(where: s.failingStops.contains) { throw PocketError.Offline(detail: "offline") }
            return stopIDs.compactMap { id in
                guard let stop = s.stops.first(where: { $0.id == id }) else { return nil }
                return StopArrivals(
                    stopId: id, stopName: stop.name, stopCode: stop.code, direction: stop.direction,
                    arrivals: s.arrivals[id] ?? [], realtime: s.realtime, alerts: s.alerts[id] ?? []
                )
            }
        }
    }

    func setRealtime(feeds: RealtimeFeeds) async throws -> FeedStatus {
        try state.withLock { s in
            if let failure = s.realtimeFailure { throw failure }
            s.realtimeFeeds.append(feeds)
            let config = configWithRealtime(config: s.savedConfig ?? s.feedStatus.config, feeds: feeds)
            s.savedConfig = config
            s.feedStatus.config = config
            s.feedStatus.lastRealtime = RealtimeCheck(
                checkedAt: evening,
                status: feeds.tripUpdatesUrl == nil ? .notConfigured : s.realtimeCheck
            )
            return s.feedStatus
        }
    }

    func reset() async throws {
        try failIfAsked()
        state.withLock {
            $0.resets += 1
            $0.setUp = false
            $0.savedConfig = nil
        }
    }
}

func stop(
    _ id: String, _ name: String, lat: Double = 47.6097, lon: Double = -122.3378,
    direction: String? = "S", code: String? = nil, routes: [String] = ["E Line"]
) -> StopSummary {
    StopSummary(id: id, code: code ?? id, name: name, lat: lat, lon: lon, direction: direction, routes: routes)
}

/// A sleep that returns at once, unless the task was canceled: debounces
/// and refresh loops run without waiting.
let noSleep: Sleep = { _ in try Task.checkCancellation() }
