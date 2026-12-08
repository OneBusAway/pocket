import Foundation
import OBAPocketCore
import Synchronization

/// A `PocketService` with made-up downtown Seattle stops and buses, for UI
/// tests and previews: launch with `-demo`. Nothing touches the network.
final class DemoPocketService: PocketService {
    private struct State {
        var setUp = false
        var canceled = false
    }

    private let state = Mutex(State())
    private let stepDelay: Duration

    init(setUp: Bool = false, stepDelay: Duration = .milliseconds(40)) {
        state.withLock { $0.setUp = setUp }
        self.stepDelay = stepDelay
    }

    private static let rapidRide = DemoSeattle.rapidRide
    private typealias Bus = DemoSeattle.Bus

    private static let stops: [(StopSummary, [Bus])] = [
        DemoSeattle.pike,
        (StopSummary(id: "575", code: "575", name: "3rd Ave & Pike St", lat: 47.6101, lon: -122.3377, direction: "N", routes: ["E Line"]), [
            ("E Line", rapidRide, "Aurora Village", 3, .onTime),
            ("E Line", rapidRide, "Aurora Village", 13, .late(minutes: 1)),
            ("E Line", rapidRide, "Aurora Village", 23, .scheduled),
        ]),
        (StopSummary(id: "1108", code: "1108", name: "Pike St & 4th Ave", lat: 47.6105, lon: -122.3368, direction: "E", routes: ["10", "11", "49"]), [
            ("10", nil, "Capitol Hill", 4, .onTime),
            ("11", nil, "Madison Park", 9, .late(minutes: 3)),
            ("49", nil, "University District", 16, .scheduled),
            ("10", nil, "Capitol Hill", 19, .early(minutes: 1)),
        ]),
        (StopSummary(id: "1086", code: "1086", name: "3rd Ave & Pine St", lat: 47.6113, lon: -122.3393, direction: "S", routes: ["E Line", "21"]), [
            ("E Line", rapidRide, "Downtown Seattle", 1, .early(minutes: 1)),
            ("21", nil, "Westwood Village via 35th Ave SW", 14, .late(minutes: 4)),
        ]),
        (StopSummary(id: "1110", code: "1110", name: "Pine St & 4th Ave", lat: 47.6119, lon: -122.3381, direction: "W", routes: ["10", "11"]), [
            ("10", nil, "Downtown Seattle", 7, .onTime),
            ("11", nil, "Downtown Seattle", 12, .onTime),
        ]),
        (StopSummary(id: "1053", code: "1053", name: "2nd Ave & Pike St", lat: 47.6090, lon: -122.3399, direction: "N", routes: ["13"]), [
            ("13", nil, "Seattle Pacific University", 6, .late(minutes: 2)),
        ]),
        (StopSummary(id: "1140", code: "1140", name: "3rd Ave & Union St", lat: 47.6086, lon: -122.3366, direction: "S", routes: ["C Line", "21"]), [
            ("C Line", rapidRide, "West Seattle Alaska Junction", 6, .late(minutes: 2)),
            ("21", nil, "Westwood Village via 35th Ave SW", 16, .late(minutes: 5)),
        ]),
    ]

    /// A made-up detour at Pike St & 4th Ave, in the agency's words.
    private static let alerts: [String: [AlertItem]] = [
        "1108": [AlertItem(
            id: "demo",
            title: "Route 11 is on detour near E Madison St",
            body: "Until further notice, Route 11 buses toward Madison Park use E Union St between 12th Ave and 14th Ave. Board at the stop on E Union St & 13th Ave.",
            url: "https://onebusaway.org"
        )],
    ]

    /// Two months from today, so the made-up schedule never runs out.
    private static func demoLastServiceDate() -> Int64 {
        ScheduleAge.dateKey(.now.addingTimeInterval(60 * 86_400), in: Calendar(identifier: .gregorian))
    }

    private static func status() -> FeedStatus {
        FeedStatus(
            config: seattlePreset(), agencyName: "King County Metro", timezone: "America/Los_Angeles",
            importedAt: Date.now.unixTime - 3600, lastServiceDate: demoLastServiceDate(), stopCount: UInt64(stops.count), routeCount: 9,
            storageBytes: 51_300_000,
            lastRealtime: RealtimeCheck(checkedAt: Date.now.unixTime - 12, status: .available)
        )
    }

    func setupState() async -> SetupState { state.withLock { $0.setUp ? .ready : .notSetUp } }

    func savedConfig() async -> FeedConfig? { state.withLock { $0.setUp } ? seattlePreset() : nil }

    func setup(
        config: FeedConfig,
        onProgress: @escaping @Sendable (SetupProgress) -> Void
    ) async throws -> FeedStatus {
        state.withLock { $0.canceled = false }
        let total: UInt64 = 10_800_000
        for step in 0...10 {
            try await pause()
            onProgress(.downloading(bytes: total * UInt64(step) / 10, totalBytes: total))
        }
        for step in 0...10 {
            try await pause()
            onProgress(.building(fraction: Double(step) / 10))
        }
        onProgress(.built(stops: UInt64(Self.stops.count)))
        onProgress(.checkingRealtime)
        // Past building the map, setup finishes even if canceled.
        try await Task.sleep(for: stepDelay)
        onProgress(.realtimeChecked(status: .available))
        state.withLock { $0.setUp = true }
        return Self.status()
    }

    private func pause() async throws {
        try await Task.sleep(for: stepDelay)
        if state.withLock({ $0.canceled }) {
            throw PocketError.Canceled
        }
    }

    func cancelSetup() { state.withLock { $0.canceled = true } }

    func feedStatus() async throws -> FeedStatus { Self.status() }

    /// Nothing is saved: the made-up real-time carries on.
    func setRealtime(feeds: RealtimeFeeds) async throws -> FeedStatus { Self.status() }

    func mapRegion() async throws -> MapRegion? {
        MapRegion(centerLat: 47.6100, centerLon: -122.3380, latSpan: 0.006, lonSpan: 0.006)
    }

    func stops(in bounds: Bounds, maxCount: UInt32) async throws -> StopList {
        let inside = Self.stops.map(\.0).filter {
            (bounds.minLat...bounds.maxLat).contains($0.lat) && (bounds.minLon...bounds.maxLon).contains($0.lon)
        }
        return StopList(stops: Array(inside.prefix(Int(maxCount))), limitExceeded: inside.count > maxCount)
    }

    func searchStops(query: String, limit: UInt32) async throws -> StopList {
        let found = Self.stops.map(\.0).filter {
            $0.name.localizedCaseInsensitiveContains(query) || $0.id.hasPrefix(query)
        }
        return StopList(stops: Array(found.prefix(Int(limit))), limitExceeded: found.count > limit)
    }

    func stop(id: String) async throws -> StopSummary? {
        Self.stops.first { $0.0.id == id }?.0
    }

    func arrivals(stopID: String, now: Date, windowMinutes: UInt32) async throws -> StopArrivals {
        guard let (stop, buses) = Self.stops.first(where: { $0.0.id == stopID }) else {
            throw PocketError.UnknownStop(stopId: stopID)
        }
        return StopArrivals(
            stopId: stop.id, stopName: stop.name, stopCode: stop.code, direction: stop.direction,
            arrivals: DemoSeattle.arrivals(buses, now: now),
            realtime: .available,
            alerts: Self.alerts[stop.id] ?? []
        )
    }

    func arrivals(stopIDs: [String], now: Date, windowMinutes: UInt32) async throws -> [StopArrivals] {
        var boards: [StopArrivals] = []
        for id in stopIDs {
            if let board = try? await arrivals(stopID: id, now: now, windowMinutes: windowMinutes) {
                boards.append(board)
            }
        }
        return boards
    }

    func reset() async throws { state.withLock { $0.setUp = false } }
}
