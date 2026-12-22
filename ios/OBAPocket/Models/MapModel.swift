import Foundation
import MapKit
import Observation
import OBAPocketCore
import SwiftUI

/// A saved stop and its next buses, for My Stops.
struct BoardStop: Identifiable, Equatable {
    let id: String
    let title: String
    let subtitle: String
    let rows: [ArrivalRow]
    /// A service alert for the stop or its buses, in a line (the first, if
    /// there are several): opening the stop shows them all.
    var alert: String?
    /// Saved, but no longer in the schedule: the card says so, with a
    /// button that removes it.
    var isGone = false
}

/// Shown in full one at a time, by its feed ID.
extension AlertItem: @retroactive Identifiable {}

/// The home screen: the stop map, search, the selected stop, and My Stops.
@MainActor
@Observable
final class MapModel {
    /// The most pins drawn at once.
    static let maxPins: UInt32 = 150

    /// The map's camera, which the map view binds to: placed when the map
    /// first loads, then moved to a chosen stop or the rider, and by the
    /// rider's own gestures.
    var position: MapCameraPosition = .automatic
    /// Moves without animating (Reduce Motion): the view keeps it current,
    /// and it starts as the system's so a move before the view sets it
    /// (a widget link on launch) still respects it.
    @ObservationIgnored var reduceMotion = UIAccessibility.isReduceMotionEnabled
    /// Stops in the viewport.
    private(set) var stops: [StopListing] = []
    /// The map's heading when `stops` loaded: which way is up for them.
    private var stopsHeading: Double = 0
    /// More stops are in view than are drawn: zoom in to see them all.
    private(set) var showsZoomHint = false

    var query = "" {
        didSet { if query != oldValue { scheduleSearch() } }
    }
    private(set) var searchResults: [StopListing] = []
    private(set) var noResults = false
    /// Why the search failed.
    private(set) var searchProblem: String?
    /// That no stops match, or why the search failed: said when it's news,
    /// not again for each letter typed while it stays so.
    private(set) var searchAnnouncement: Announcement?
    /// What a finished search came to, if not stops.
    private enum SearchOutcome: Equatable {
        case noStops
        case problem(String)
    }
    @ObservationIgnored private var lastSearchOutcome: SearchOutcome?

    private(set) var selected: StopListing?
    /// Every bus at the selected stop in the arrival window; nil until
    /// they load.
    private(set) var selectedRows: [ArrivalRow]?
    /// Why the selected stop's buses couldn't load.
    private(set) var selectionProblem: String?
    /// The selected stop's problem, said once when it starts (quietly if a
    /// refresh found it), and again each time the rider asks.
    private(set) var selectionAnnouncement: Announcement?
    /// Why the selected stop has no live times, when real-time failed.
    private(set) var selectedRealtimeNote: String?
    /// The selected stop's picked routes; none shows them all.
    private(set) var selectedFilter: Set<String> = []
    /// Service alerts for the selected stop and its buses.
    private(set) var selectedAlerts: [AlertItem] = []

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
    /// Adding a just-saved stop's card.
    @ObservationIgnored private(set) var pendingBoard: Task<Void, Never>?

    @ObservationIgnored private let service: any PocketService
    @ObservationIgnored private let savedStops: SavedStops
    @ObservationIgnored private let formatter: ArrivalFormatter
    @ObservationIgnored private let sleep: Sleep
    @ObservationIgnored private let now: () -> Date
    /// The saved stops as My Stops last loaded them or the map itself
    /// changed them: anything else that changes them refreshes My Stops.
    @ObservationIgnored private var knownSavedIDs: [String]
    /// The viewport last asked for, to reload its pins after Update Now.
    @ObservationIgnored private var lastBounds: Bounds?
    /// When the shown My Stops times were asked for: an older refresh that
    /// finishes late mustn't replace them.
    @ObservationIgnored private var boardAsOf = Date.distantPast
    /// The last My Stops refresh failed ("Couldn’t get times"): the cards
    /// still showing are stale, so a save reloads them all.
    @ObservationIgnored private var boardFailed = false
    /// When the selected stop's shown times were asked for, likewise.
    @ObservationIgnored private var selectionAsOf = Date.distantPast

    init(
        service: any PocketService,
        savedStops: SavedStops,
        formatter: ArrivalFormatter = ArrivalFormatter(),
        sleep: @escaping Sleep = realSleep,
        now: @escaping () -> Date = Date.init,
        defaults: UserDefaults? = nil
    ) {
        self.service = service
        self.savedStops = savedStops
        self.formatter = formatter
        self.sleep = sleep
        self.now = now
        self.defaults = defaults
        knownSavedIDs = savedStops.ids
        leftAt = Self.place(in: defaults)
        boardStatus = formatter.locale.text(Self.noneSaved)
    }

    /// Where the map was last left, kept between launches (`nil` in tests:
    /// not kept).
    @ObservationIgnored private var defaults: UserDefaults?
    static let lastPlaceKey = "lastMapPlace"

    /// Change Agency: forgets where the map was left, and stops keeping it,
    /// so this map's last moves as it goes away aren't kept for the next
    /// agency.
    func forgetPlace() {
        defaults?.removeObject(forKey: Self.lastPlaceKey)
        defaults = nil
    }

    /// Where the map was left, read before the map shows: its first move (to
    /// wherever it starts before it's placed) would otherwise replace it.
    @ObservationIgnored private let leftAt: MapPlace?

    /// Whether the map has had somewhere to start. Stays set when a later
    /// `load()` can't read the agency's area, so the map keeps being kept.
    @ObservationIgnored private var placed = false

    private static func place(in defaults: UserDefaults?) -> MapPlace? {
        guard let v = defaults?.array(forKey: lastPlaceKey) as? [Double], v.count == 3 || v.count == 4,
              v.allSatisfy(\.isFinite), v[2] > 0 else { return nil }
        return MapPlace(lat: v[0], lon: v[1], distance: v[2], heading: v.count == 4 ? v[3] : 0)
    }

    private static let noneSaved = Words("None saved yet", comment: "My Stops, before the rider saves a stop.")

    private var locale: Locale { formatter.locale }

    /// Where the map starts (where it was left, if that's in the agency's
    /// area, else the whole area), and My Stops.
    func load() async {
        let agency = try? await service.mapRegion()
        // Only before it's placed: Update Now leaves the map where it is.
        if position == .automatic, !position.positionedByUser, let agency {
            let place = leftAt.flatMap { agency.contains(lat: $0.lat, lon: $0.lon) ? $0 : nil }
            position = Self.start(at: place, or: agency)
        }
        if agency != nil { placed = true }
        // The pins and the selected stop may be from the old schedule.
        if let lastBounds { viewportChanged(lastBounds) }
        await refreshBoard()
        await refreshSelection()
    }

    // MARK: The viewport

    /// The pins to draw: the viewport's stops, plus the selected stop.
    var pins: [StopListing] {
        guard let selected, !stops.contains(where: { $0.id == selected.id }) else { return stops }
        return stops + [selected]
    }

    /// The stops in view from the top of the map down (left to right across
    /// it, allowing for a turned map): VoiceOver's Stops rotor goes through
    /// them in this order. Sorted once, as they load.
    private(set) var stopsInReadingOrder: [StopListing] = []

    private static func readingOrder(_ stops: [StopListing], heading: Double) -> [StopListing] {
        guard let first = stops.first else { return [] }
        let h = heading * .pi / 180
        let lonScale = cos(first.stop.lat * .pi / 180)
        // Up and right on the screen, in (east, north) terms.
        func place(_ s: StopSummary) -> (up: Double, right: Double) {
            let east = s.lon * lonScale, north = s.lat
            return (east * sin(h) + north * cos(h), east * cos(h) - north * sin(h))
        }
        return stops.map { ($0, place($0.stop)) }
            .sorted { a, b in
                if a.1.up != b.1.up { return a.1.up > b.1.up }
                if a.1.right != b.1.right { return a.1.right < b.1.right }
                return a.0.id < b.0.id
            }
            .map(\.0)
    }

    /// Call as the map moves, with its camera; loads its stops once it rests
    /// a moment, and remembers the camera for the next launch.
    func viewportChanged(_ bounds: Bounds, camera: MapPlace? = nil) {
        lastBounds = bounds
        // Not before the map has somewhere to start: until then it's
        // wherever the map view begins, not where the rider left it.
        if placed, let camera {
            defaults?.set([camera.lat, camera.lon, camera.distance, camera.heading], forKey: Self.lastPlaceKey)
        }
        pendingViewport?.cancel()
        pendingViewport = Task {
            do {
                try await sleep(.milliseconds(300))
                let found = try await service.stops(in: bounds, maxCount: Self.maxPins)
                try Task.checkCancellation()
                stopsHeading = camera?.heading ?? stopsHeading
                stops = found.stops.map { StopListing($0, locale: locale) }
                stopsInReadingOrder = Self.readingOrder(stops, heading: stopsHeading)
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
        noResults = false
        searchProblem = nil
        let text = trimmedQuery
        guard !text.isEmpty else {
            searchResults = []
            lastSearchOutcome = nil
            return
        }
        pendingSearch = Task {
            do {
                try await sleep(.milliseconds(250))
                let found = try await service.searchStops(query: text, limit: 5)
                try Task.checkCancellation()
                searchResults = found.stops.map { StopListing($0, locale: locale) }
                noResults = found.stops.isEmpty
                searchFinished(noResults ? .noStops : nil)
            } catch {
                // Failed, not replaced by newer text: don't leave the old
                // text's results showing (and tappable) under this text, and
                // say why there are none.
                if !Task.isCancelled {
                    searchResults = []
                    let problem = riderMessage(for: error, locale: locale)
                    searchProblem = problem
                    searchFinished(.problem(problem))
                }
            }
        }
    }

    /// "No stops match “zebra”."
    var noResultsText: String {
        locale.text(Words("No stops match “\(trimmedQuery)”.", comment: "Search found nothing. The variable is what the rider typed."))
    }

    /// Says `outcome` (no stops, or a problem) unless the last search came to
    /// the same: typing on past "No stops match" says nothing new.
    private func searchFinished(_ outcome: SearchOutcome?) {
        defer { lastSearchOutcome = outcome }
        guard let outcome, outcome != lastSearchOutcome else { return }
        switch outcome {
        case .noStops: searchAnnouncement = Announcement(noResultsText)
        case let .problem(problem): searchAnnouncement = Announcement(problem)
        }
    }

    /// The rider tapped a search result: centre on it and select it.
    func choose(_ stop: StopSummary) {
        query = ""
        move(to: CLLocationCoordinate2D(latitude: stop.lat, longitude: stop.lon), metres: 500)
        select(stop)
    }

    /// Centres on the rider, found by the locate button.
    func centre(on rider: CLLocationCoordinate2D) {
        move(to: rider, metres: 800)
    }

    private func move(to centre: CLLocationCoordinate2D, metres: CLLocationDistance) {
        withAnimation(reduceMotion ? nil : .default) {
            position = .region(MKCoordinateRegion(center: centre, latitudinalMeters: metres, longitudinalMeters: metres))
        }
    }

    /// Where the map starts: where it was left, else the agency's whole area.
    private static func start(at place: MapPlace?, or agency: MapRegion) -> MapCameraPosition {
        if let place {
            return .camera(MapCamera(
                centerCoordinate: CLLocationCoordinate2D(latitude: place.lat, longitude: place.lon),
                distance: place.distance,
                heading: place.heading
            ))
        }
        return .region(MKCoordinateRegion(
            center: CLLocationCoordinate2D(latitude: agency.centerLat, longitude: agency.centerLon),
            span: MKCoordinateSpan(latitudeDelta: agency.latSpan, longitudeDelta: agency.lonSpan)
        ))
    }

    // MARK: Selection

    func select(_ stop: StopSummary) {
        if selected?.id != stop.id {
            forgetSelectionsTimes()
            selectionAsOf = .distantPast
            selectedFilter = savedStops.routes[stop.id] ?? []
        }
        selected = StopListing(stop, locale: locale)
        sheetExpanded = false
        pendingSelection?.cancel()
        pendingSelection = Task { await refreshSelection(byRider: true) }
    }

    func closeSelection() {
        // Back to My Stops with the map in sight.
        if sheetExpanded { sheetExpanded = false }
        pendingSelection?.cancel()
        selected = nil
        forgetSelectionsTimes()
    }

    private func forgetSelectionsTimes() {
        selectedRows = nil
        selectionProblem = nil
        selectedRealtimeNote = nil
        selectedFilter = []
        selectedAlerts = []
    }

    /// A saved stop tapped in My Stops: centre on it and select it.
    func open(_ id: String) async {
        guard let stop = try? await service.stop(id: id) else { return }
        choose(stop)
    }

    /// Each route at the selected stop, in the order its next bus comes.
    var selectedRoutes: [String] {
        Self.firstOfEachRoute(selectedRows ?? []).map(\.route)
    }

    /// The route filter's choices: the routes with a bus on the list, then
    /// any picked one without, so it can still be unpicked.
    var filterRoutes: [String] {
        let running = selectedRoutes
        return running + selectedFilter.subtracting(running).sorted()
    }

    /// Picks or unpicks `route` at the selected stop; nil shows every route.
    /// A saved stop remembers it.
    func toggleRoute(_ route: String?) {
        if let route {
            selectedFilter.formSymmetricDifference([route])
        } else {
            selectedFilter = []
        }
        guard let id = selected?.id else { return }
        savedStops.setRoutes(selectedFilter, at: id)
    }

    /// The next bus of each route on the selected stop's list, in the order
    /// they come: VoiceOver's Routes rotor jumps between them.
    var nextBusOfEachRoute: [ArrivalRow] {
        Self.firstOfEachRoute(filteredSelectedRows)
    }

    private static func firstOfEachRoute(_ rows: [ArrivalRow]) -> [ArrivalRow] {
        var seen = Set<String>()
        return rows.filter { seen.insert($0.route).inserted }
    }

    /// The selected stop's buses on the picked routes, or all of them.
    var filteredSelectedRows: [ArrivalRow] {
        Self.rows(selectedRows ?? [], on: selectedFilter)
    }

    private static func rows(_ rows: [ArrivalRow], on routes: Set<String>) -> [ArrivalRow] {
        routes.isEmpty ? rows : rows.filter { routes.contains($0.route) }
    }

    /// `byRider`: the rider asked (tapped the stop), so a problem is said
    /// even if it was said before.
    private func refreshSelection(byRider: Bool = false) async {
        guard let stop = selected else { return }
        let asOf = now()
        do {
            let board = try await service.arrivals(stopID: stop.id, now: asOf, windowMinutes: ArrivalWindow.minutes)
            show(board, forSelected: stop.id, asOf: asOf)
        } catch {
            // Replaced by a newer tap (or the map went away): that one says
            // how it went, not this.
            guard !Task.isCancelled else { return }
            showSelectionProblem(error, forSelected: stop.id, asOf: asOf, byRider: byRider)
        }
    }

    /// Shows `board`'s times for the selected stop, `id`.
    private func show(_ board: StopArrivals, forSelected id: String, asOf: Date) {
        // An older refresh (a tap racing the timer) mustn't replace newer
        // times, nor times for another stop.
        guard selected?.id == id, asOf >= selectionAsOf else { return }
        selectionAsOf = asOf
        selectedRows = board.arrivals.map(formatter.row)
        selectedAlerts = board.alerts
        // A saved stop's routes are kept while they have no bus; a passing
        // pick at another stop goes with its last one.
        if !savedStops.contains(id) { selectedFilter.formIntersection(selectedRoutes) }
        if case let .unavailable(reason) = board.realtime {
            selectedRealtimeNote = realtimeProblem(reason, locale: locale)
        } else {
            selectedRealtimeNote = nil
        }
        selectionProblem = nil
    }

    private func showSelectionProblem(_ error: any Error, forSelected id: String, asOf: Date, byRider: Bool = false) {
        guard selected?.id == id, asOf >= selectionAsOf else { return }
        let problem = riderMessage(for: error, locale: locale)
        if byRider || problem != selectionProblem {
            selectionAnnouncement = Announcement(problem, priority: byRider ? .normal : .low)
        }
        selectionProblem = problem
    }

    // MARK: My Stops

    func isSaved(_ id: String) -> Bool { savedStops.contains(id) }

    /// Saves or unsaves `id`. Unsaving drops its card; saving fetches only
    /// its times, not every saved stop's again.
    func toggleSave(_ id: String) {
        let wasKnown = savedStops.ids == knownSavedIDs
        savedStops.toggle(id, picked: selected?.id == id ? selectedFilter : [])
        // Not if something else changed them first: My Stops still needs
        // to follow that change.
        if wasKnown { knownSavedIDs = savedStops.ids }
        guard savedStops.contains(id) else { return removeFromBoard(id) }
        pendingBoard = Task { await addToBoard(id) }
    }

    /// Unsaves `id` (Remove, on a stop the schedule no longer has): its card
    /// goes at once, and a second tap can't save it again as a toggle would.
    func unsave(_ id: String) {
        guard savedStops.contains(id) else { return }
        let wasKnown = savedStops.ids == knownSavedIDs
        savedStops.toggle(id)
        if wasKnown { knownSavedIDs = savedStops.ids }
        removeFromBoard(id)
    }

    /// Refreshes My Stops when stops are saved or unsaved other than on the
    /// map (anything else in the app holding the same `SavedStops`; the
    /// widget runs apart and can't save), until canceled (the view's `.task`
    /// does that).
    func followSavedStops() async {
        for await _ in Observations({ self.savedStops.ids }) {
            await savedStopsChanged()
        }
    }

    /// The saved stops may have changed: refreshes My Stops if something
    /// other than the map changed them (its own saves update it already).
    func savedStopsChanged() async {
        guard savedStops.ids != knownSavedIDs else { return }
        await refreshBoard()
    }

    private func removeFromBoard(_ id: String) {
        board.removeAll { $0.id == id }
        if savedStops.ids.isEmpty { boardStatus = locale.text(Self.noneSaved) }
    }

    /// Adds the just-saved stop `id`'s card, in its place among the others.
    private func addToBoard(_ id: String) async {
        let others = savedStops.ids.filter { $0 != id }
        // The others' times aren't showing (not loaded yet, or they failed):
        // load them all, this one with them.
        guard !others.isEmpty, !boardFailed, board.map(\.id) == others else { return await refreshBoard() }
        let asOf = now()
        guard let found = try? await service.arrivals(stopIDs: [id], now: asOf, windowMinutes: ArrivalWindow.minutes)
        else { return await refreshBoard() }
        // Unsaved again, or My Stops changed while loading (a refresh that
        // started since includes it).
        let ids = savedStops.ids
        guard let place = ids.firstIndex(of: id), !boardFailed, board.map(\.id) == ids.filter({ $0 != id }) else { return }
        board.insert(entry(id, found.first { $0.stopId == id }), at: place)
    }

    /// Two buses per stop, or four with the sheet expanded.
    func rows(for stop: BoardStop) -> [ArrivalRow] {
        let picked = savedStops.routes[stop.id] ?? []
        return Array(Self.rows(stop.rows, on: picked).prefix(sheetExpanded ? 4 : 2))
    }

    func refreshBoard() async {
        await refreshBoard(alsoFetching: nil)
    }

    /// Refreshes My Stops, fetching `extra`'s times (the selected stop) in
    /// the same call: every call to the core waits its turn. Returns what
    /// came back and when it was asked, if anything was.
    @discardableResult
    private func refreshBoard(alsoFetching extra: String?) async -> (Result<[StopArrivals], any Error>, Date)? {
        let ids = savedStops.ids
        knownSavedIDs = ids
        if ids.isEmpty {
            board = []
            boardStatus = locale.text(Self.noneSaved)
        }
        let asked = ids + [extra].compactMap { $0 }.filter { !ids.contains($0) }
        guard !asked.isEmpty else { return nil }
        let asOf = now()
        let result: Result<[StopArrivals], any Error>
        do {
            result = .success(try await service.arrivals(stopIDs: asked, now: asOf, windowMinutes: ArrivalWindow.minutes))
        } catch {
            result = .failure(error)
        }
        if !ids.isEmpty { showBoard(result, for: ids, asOf: asOf) }
        return (result, asOf)
    }

    private func showBoard(_ result: Result<[StopArrivals], any Error>, for ids: [String], asOf: Date) {
        guard case let .success(boards) = result else {
            // Not "None saved yet": there are saved stops, their times failed.
            // Nor if a newer refresh already showed times.
            if savedStops.ids == ids, asOf >= boardAsOf {
                boardFailed = true
                boardStatus = MyStopsText.failed(locale: locale)
                // Don't keep showing a stop the rider just unsaved.
                board.removeAll { !ids.contains($0.id) }
            }
            return
        }
        let found = Dictionary(boards.map { ($0.stopId, $0) }, uniquingKeysWith: { first, _ in first })
        // The list may have changed while loading.
        guard savedStops.ids == ids, asOf >= boardAsOf else { return }
        boardAsOf = asOf
        boardFailed = false
        board = ids.map { entry($0, found[$0]) }
        let live = ids.contains { found[$0]?.realtime == .available }
        let time = formatter.time(asOf.unixTime)
        boardStatus = live
            ? locale.text(Words("Live · \(time)", comment: "My Stops: times include real-time data, as of the time shown (8:52 PM)."))
            : MyStopsText.scheduled(at: time, locale: locale)
    }

    /// Saved stop `id`'s card. A stop the schedule no longer has gets no
    /// times (`arrivals` is nil): it stays listed, in the order saved, so the
    /// rider can remove it.
    private func entry(_ id: String, _ arrivals: StopArrivals?) -> BoardStop {
        guard let arrivals else {
            return BoardStop(
                id: id, title: stopNumber(id, locale: locale),
                subtitle: MyStopsText.gone(locale: locale),
                rows: [], isGone: true
            )
        }
        return BoardStop(
            id: id,
            title: arrivals.stopName,
            subtitle: stopMeta(number: arrivals.stopCode ?? id, direction: arrivals.direction, locale: locale),
            rows: arrivals.arrivals.map(formatter.row),
            alert: arrivals.alerts.first?.title
        )
    }

    /// Refreshes My Stops and the selected stop, in one call to the core.
    func refresh() async {
        let selectedID = selected?.id
        guard let (result, asOf) = await refreshBoard(alsoFetching: selectedID), let selectedID else { return }
        switch result {
        case let .success(boards):
            if let board = boards.first(where: { $0.stopId == selectedID }) {
                show(board, forSelected: selectedID, asOf: asOf)
            } else {
                // Left out as gone from the schedule: asked alone, the core
                // says why.
                await refreshSelection()
            }
        case let .failure(error):
            // The map went away mid-refresh: nothing to say.
            guard !Task.isCancelled else { return }
            showSelectionProblem(error, forSelected: selectedID, asOf: asOf)
        }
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

/// A map camera: the point under the centre, and how far above it.
struct MapPlace: Equatable {
    let lat: Double
    let lon: Double
    /// Metres from the ground.
    let distance: Double
    /// Degrees clockwise from north at the top of the map.
    var heading: Double = 0
}

extension MapRegion {
    /// Whether the point is inside the region.
    func contains(lat: Double, lon: Double) -> Bool {
        abs(lat - centerLat) <= latSpan / 2 && abs(lon - centerLon) <= lonSpan / 2
    }
}
