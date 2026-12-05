import Foundation
import Observation
import OBAPocketCore

/// A point the map should move to (a search result the rider chose).
struct MapFocus: Equatable {
    let latitude: Double
    let longitude: Double
    /// Distinguishes two requests for the same point.
    let request: Int
}

/// A saved stop and its next buses, for My Stops.
struct BoardStop: Identifiable, Equatable {
    let id: String
    let title: String
    let subtitle: String
    let rows: [ArrivalRow]
}

/// A stop on the map with its VoiceOver and Voice Control text ready.
struct MapPin: Identifiable, Equatable {
    let stop: StopSummary
    /// "Southbound · Stop 431".
    let meta: String
    /// "Stop 431", for Voice Control.
    let numberLabel: String

    var id: String { stop.id }
}

/// A stop matching the search, with its detail line ready.
struct SearchResult: Identifiable, Equatable {
    let stop: StopSummary
    /// "Southbound · Stop 431 · E Line, D Line, 21".
    let detail: String

    var id: String { stop.id }
}

/// The home screen: the stop map, search, the selected stop, and My Stops.
@MainActor
@Observable
final class MapModel {
    /// The most pins drawn at once.
    static let maxPins: UInt32 = 150

    private(set) var initialRegion: MapRegion?
    /// Stops in the viewport.
    private(set) var stops: [StopSummary] = []
    private var stopPins: [MapPin] = []
    /// More stops are in view than are drawn: zoom in to see them all.
    private(set) var showsZoomHint = false

    var query = "" {
        didSet { if query != oldValue { scheduleSearch() } }
    }
    private(set) var searchResults: [SearchResult] = []
    /// Shown when a search returned nothing.
    private(set) var noResultsMessage: String?
    var noResults: Bool { noResultsMessage != nil }
    /// Why the search failed.
    private(set) var searchProblem: String?
    private(set) var focus: MapFocus?

    private(set) var selected: StopSummary?
    private var selectedPin: MapPin?
    /// Every bus at the selected stop in the arrival window; nil until
    /// they load.
    private(set) var selectedRows: [ArrivalRow]?
    /// Why the selected stop's buses couldn't load.
    private(set) var selectionProblem: String?
    /// Why the selected stop has no live times, when real-time failed.
    private(set) var selectedRealtimeNote: String?
    /// The selected stop's route shown, or `nil` for all.
    var selectedFilter: String?

    private(set) var board: [BoardStop] = []
    private(set) var boardStatus: String
    /// The schedule has run out: say so above the stops (set by AppModel).
    var scheduleNote: String?
    /// How far up the panel under the map is pulled.
    var sheetDetent: SheetDetent = .medium
    /// Pulled all the way up.
    var sheetExpanded: Bool {
        get { sheetDetent == .large }
        set { sheetDetent = newValue ? .large : .medium }
    }

    @ObservationIgnored private(set) var pendingViewport: Task<Void, Never>?
    @ObservationIgnored private(set) var pendingSearch: Task<Void, Never>?
    @ObservationIgnored private(set) var pendingSelection: Task<Void, Never>?

    @ObservationIgnored private let service: any PocketService
    @ObservationIgnored private let savedStops: SavedStops
    @ObservationIgnored private let formatter: ArrivalFormatter
    /// Stop names and directions don't change between refreshes.
    @ObservationIgnored private var knownStops: [String: StopSummary] = [:]
    @ObservationIgnored private let sleep: Sleep
    @ObservationIgnored private let now: () -> Date
    @ObservationIgnored private var focusRequests = 0
    /// The viewport last asked for, to reload its pins after Update Now.
    @ObservationIgnored private var lastBounds: Bounds?
    /// When the shown My Stops times were asked for: an older refresh that
    /// finishes late mustn't replace them.
    @ObservationIgnored private var boardAsOf = Date.distantPast
    /// When the selected stop's shown times were asked for, likewise.
    @ObservationIgnored private var selectionAsOf = Date.distantPast

    init(
        service: any PocketService,
        savedStops: SavedStops,
        formatter: ArrivalFormatter = ArrivalFormatter(),
        sleep: @escaping Sleep = realSleep,
        now: @escaping () -> Date = Date.init
    ) {
        self.service = service
        self.savedStops = savedStops
        self.formatter = formatter
        self.sleep = sleep
        self.now = now
        boardStatus = formatter.locale.text(Self.noneSaved)
    }

    private static let noneSaved = Words("None saved yet", comment: "My Stops, before the rider saves a stop.")

    private var locale: Locale { formatter.locale }

    /// Where the map starts, and My Stops.
    func load() async {
        // After Update Now, stop names and directions may have changed.
        knownStops = [:]
        initialRegion = try? await service.mapRegion()
        // The pins and the selected stop may be from the old schedule.
        if let lastBounds { viewportChanged(lastBounds) }
        await refreshBoard()
        await refreshSelection()
    }

    // MARK: The viewport

    /// The pins to draw: the viewport's stops, plus the selected stop.
    var pins: [MapPin] {
        guard let selectedPin, !stopPins.contains(where: { $0.id == selectedPin.id }) else { return stopPins }
        return stopPins + [selectedPin]
    }

    /// Call as the map moves; loads its stops once it rests a moment.
    func viewportChanged(_ bounds: Bounds) {
        lastBounds = bounds
        pendingViewport?.cancel()
        pendingViewport = Task {
            do {
                try await sleep(.milliseconds(300))
                let found = try await service.stops(in: bounds, maxCount: Self.maxPins)
                try Task.checkCancellation()
                stops = found.stops
                stopPins = found.stops.map(makePin)
                showsZoomHint = found.limitExceeded
            } catch {
                // Canceled, or failed: keep the pins already drawn.
            }
        }
    }

    // MARK: Search

    var isSearching: Bool { !trimmedQuery.isEmpty }

    private var trimmedQuery: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }

    private func scheduleSearch() {
        pendingSearch?.cancel()
        // "No stops match" (or its failure) was about the old text.
        noResultsMessage = nil
        searchProblem = nil
        let text = trimmedQuery
        guard !text.isEmpty else {
            searchResults = []
            return
        }
        pendingSearch = Task {
            do {
                try await sleep(.milliseconds(250))
                let found = try await service.searchStops(query: text, limit: 5)
                try Task.checkCancellation()
                searchResults = found.stops.map(makeSearchResult)
                noResultsMessage = found.stops.isEmpty
                    ? locale.text(Words("No stops match “\(text)”.", comment: "Search found nothing. The variable is what the rider typed."))
                    : nil
            } catch {
                // Failed, not replaced by newer text: don't leave the old
                // text's results showing (and tappable) under this text, and
                // say why there are none.
                if !Task.isCancelled {
                    searchResults = []
                    searchProblem = riderMessage(for: error, locale: locale)
                }
            }
        }
    }

    /// The rider tapped a search result: centre on it and select it.
    func choose(_ stop: StopSummary) {
        query = ""
        focusRequests += 1
        focus = MapFocus(latitude: stop.lat, longitude: stop.lon, request: focusRequests)
        select(stop)
    }

    // MARK: Selection

    func select(_ stop: StopSummary) {
        if selected?.id != stop.id {
            selectedRows = nil
            selectionProblem = nil
            selectedRealtimeNote = nil
            selectedFilter = nil
            selectionAsOf = .distantPast
        }
        selected = stop
        selectedPin = makePin(stop)
        sheetExpanded = false
        pendingSelection?.cancel()
        pendingSelection = Task { await refreshSelection() }
    }

    func closeSelection() {
        // Back to My Stops with the map in sight.
        if sheetExpanded { sheetExpanded = false }
        pendingSelection?.cancel()
        selected = nil
        selectedPin = nil
        selectedRows = nil
        selectionProblem = nil
        selectedRealtimeNote = nil
        selectedFilter = nil
    }

    /// A saved stop tapped in My Stops: centre on it and select it.
    func open(_ id: String) async {
        guard let stop = try? await service.stop(id: id) else { return }
        choose(stop)
    }

    var selectedMeta: String { selectedPin?.meta ?? "" }

    /// Each route at the selected stop, in the order its next bus comes.
    var selectedRoutes: [String] {
        var seen = Set<String>()
        return (selectedRows ?? []).map(\.route).filter { seen.insert($0).inserted }
    }

    /// The selected stop's buses on the filtered route, or all of them.
    var filteredSelectedRows: [ArrivalRow] {
        let rows = selectedRows ?? []
        guard let selectedFilter else { return rows }
        return rows.filter { $0.route == selectedFilter }
    }

    private func refreshSelection() async {
        guard let stop = selected else { return }
        let asOf = now()
        do {
            let board = try await service.arrivals(stopID: stop.id, now: asOf, windowMinutes: ArrivalWindow.minutes)
            // An older refresh (a tap racing the timer) mustn't replace newer times.
            guard selected?.id == stop.id, asOf >= selectionAsOf else { return }
            selectionAsOf = asOf
            selectedRows = board.arrivals.map(formatter.row)
            if let selectedFilter, !selectedRoutes.contains(selectedFilter) { self.selectedFilter = nil }
            if case let .unavailable(message) = board.realtime {
                selectedRealtimeNote = realtimeProblem(message, locale: locale)
            } else {
                selectedRealtimeNote = nil
            }
            selectionProblem = nil
        } catch {
            guard selected?.id == stop.id, asOf >= selectionAsOf else { return }
            selectionProblem = riderMessage(for: error, locale: locale)
        }
    }

    // MARK: My Stops

    func isSaved(_ id: String) -> Bool { savedStops.contains(id) }

    func toggleSave(_ id: String) {
        savedStops.toggle(id)
        Task { await refreshBoard() }
    }

    /// Two buses per stop, or four with the sheet expanded.
    func rows(for stop: BoardStop) -> [ArrivalRow] {
        Array(stop.rows.prefix(sheetExpanded ? 4 : 2))
    }

    func refreshBoard() async {
        let ids = savedStops.ids
        guard !ids.isEmpty else {
            board = []
            boardStatus = locale.text(Self.noneSaved)
            return
        }
        let asOf = now()
        guard let boards = try? await service.arrivals(stopIDs: ids, now: asOf, windowMinutes: ArrivalWindow.minutes)
        else {
            // Not "None saved yet": there are saved stops, their times failed.
            // Nor if a newer refresh already showed times.
            if savedStops.ids == ids, asOf >= boardAsOf {
                boardStatus = locale.text(Words("Couldn’t get times", comment: "My Stops: the saved stops’ arrival times failed to load."))
                // Don't keep showing a stop the rider just unsaved.
                board.removeAll { !ids.contains($0.id) }
            }
            return
        }
        var entries: [BoardStop] = []
        for arrivals in boards {
            let summary = await summary(of: arrivals.stopId)
            entries.append(BoardStop(
                id: arrivals.stopId,
                title: summary?.name ?? arrivals.stopName,
                subtitle: summary.map { stopMeta($0, locale: locale) } ?? stopNumber(arrivals.stopId, locale: locale),
                rows: arrivals.arrivals.map(formatter.row)
            ))
        }
        // The list may have changed while loading.
        guard savedStops.ids == ids, asOf >= boardAsOf else { return }
        boardAsOf = asOf
        board = entries
        let live = boards.contains { $0.realtime == .available }
        let time = formatter.time(asOf.unixTime)
        boardStatus = live
            ? locale.text(Words("Live · \(time)", comment: "My Stops: times include real-time data, as of the time shown (8:52 PM)."))
            : locale.text(Words("Scheduled times · \(time)", comment: "My Stops: times are from the timetable only, as of the time shown (8:52 PM)."))
    }

    private func makePin(_ stop: StopSummary) -> MapPin {
        MapPin(
            stop: stop,
            meta: stopMeta(stop, locale: locale),
            numberLabel: stopNumber(stop.code ?? stop.id, locale: locale)
        )
    }

    /// "Southbound · Stop 431 · E Line, D Line, 21".
    private func makeSearchResult(_ stop: StopSummary) -> SearchResult {
        let meta = stopMeta(stop, locale: locale)
        let detail: String
        if stop.routes.isEmpty {
            detail = meta
        } else {
            let routes = stop.routes.formatted(.list(type: .and, width: .narrow).locale(locale))
            detail = locale.text(Words("\(meta) · \(routes)", comment: "A search result: the stop’s direction and number, then the routes that stop there."))
        }
        return SearchResult(stop: stop, detail: detail)
    }

    private func summary(of id: String) async -> StopSummary? {
        if let known = knownStops[id] { return known }
        let found = try? await service.stop(id: id)
        knownStops[id] = found
        return found
    }

    /// Refreshes My Stops and the selected stop.
    func refresh() async {
        await refreshBoard()
        await refreshSelection()
    }

    /// Refreshes My Stops and the selected stop every 30 seconds until
    /// canceled (the view's `.task` does that when the map goes away).
    func autoRefresh() async {
        while true {
            do { try await sleep(.seconds(30)) } catch { return }
            await refresh()
        }
    }
}
