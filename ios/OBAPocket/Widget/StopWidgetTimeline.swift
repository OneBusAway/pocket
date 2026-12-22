import Foundation
import OBAPocketCore
import WidgetKit

/// What the Home Screen widget shows. Built here, in the app's module, so
/// the app's tests cover it; the widget extension compiles this file too.
enum StopWidgetContent: Equatable, Sendable {
    /// No agency set up yet (or not moved where the widget can read it:
    /// after an upgrade, the app moves it on its first launch).
    case notSetUp
    /// Set up, but the schedule can't be read yet (the phone not yet
    /// unlocked since a restart): soon it can.
    case unreadable
    /// "Save a stop in OBA Pocket to see it here".
    case noSavedStops
    /// The stop's times couldn't be read.
    case unavailable(stopID: String)
    /// The stop isn't in the schedule any more (dropped by an update).
    case gone(stopID: String)
    /// A stop and its next buses (none soon, if `rows` is empty).
    case board(StopWidgetBoard)

    /// Where a tap goes: the stop on the map, or just the app.
    var url: URL? {
        switch self {
        case let .board(board): PocketLink.stop(board.stopID)
        case let .unavailable(stopID): PocketLink.stop(stopID)
        // Just the app: the map can't show a stop that's gone (My Stops
        // lists it, with Unsave).
        case .notSetUp, .unreadable, .noSavedStops, .gone: nil
        }
    }

    /// What the widget names above its `message`, if anything.
    func messageTitle(locale: Locale = .current) -> String? {
        if case let .gone(stopID) = self { stopNumber(stopID, locale: locale) } else { nil }
    }

    /// What the widget says when it has no board to show.
    func message(locale: Locale = .current) -> String {
        switch self {
        case .notSetUp, .unreadable:
            // Not "set up your city": after an upgrade the rider may be set
            // up already, which the widget can't see until the app opens.
            locale.text(Words("Open OBA Pocket to show your stops here", comment: "Widget, before the app has set up an agency (or, after an update, before the app has been opened). Keep “OBA Pocket” (the app’s name) as is."))
        case .noSavedStops:
            locale.text(Words("Save a stop in OBA Pocket to see it here", comment: "Widget, before the rider saves a stop. Keep “OBA Pocket” (the app’s name) as is."))
        case .gone:
            MyStopsText.gone(locale: locale)
        case .unavailable, .board:
            MyStopsText.failed(locale: locale)
        }
    }
}

/// A stop's next buses, as of one timeline entry.
struct StopWidgetBoard: Equatable, Sendable {
    let stopID: String
    let title: String
    /// Buses not yet gone at the entry's time, soonest first.
    let rows: [ArrivalRow]
    /// The times include real-time predictions.
    let isLive: Bool
    /// When the times were fetched ("8:52 PM"): the widget refreshes only
    /// when iOS allows, so it always says.
    let asOf: String

    /// When the times were fetched, and whether they're live: without
    /// real-time they're the timetable's, which can be minutes off the
    /// app's, so it says so, as My Stops does.
    func status(locale: Locale = .current) -> String {
        isLive
            ? locale.text(Words("As of \(asOf)", comment: "Widget: when its bus times were fetched. The variable is a time, such as 8:52 PM."))
            : MyStopsText.scheduled(at: asOf, locale: locale)
    }

    /// The next bus that's coming (not canceled), and the buses after it:
    /// the small size's big bus and the lines under it. A canceled bus due
    /// before the next is left out: listed under it, it would read as
    /// coming after. Nil if every bus is canceled.
    var nextAndAfter: (next: ArrivalRow, after: [ArrivalRow])? {
        guard let index = rows.firstIndex(where: { !$0.isCanceled }) else { return nil }
        return (rows[index], Array(rows[(index + 1)...]))
    }
}

struct StopWidgetEntry: TimelineEntry, Equatable, Sendable {
    let date: Date
    let content: StopWidgetContent

    /// The demo's buses at 3rd Ave & Pike St, for the widget gallery and
    /// while the real ones load.
    static func placeholder(now: Date, locale: Locale = .current) -> StopWidgetEntry {
        let formatter = ArrivalFormatter(locale: locale)
        let (stop, buses) = DemoSeattle.pike
        return StopWidgetEntry(date: now, content: .board(StopWidgetBoard(
            stopID: stop.id, title: stop.name,
            rows: StopWidgetTimeline.rows(DemoSeattle.arrivals(buses, now: now), at: now, formatter),
            isLive: true, asOf: formatter.time(now.unixTime)
        )))
    }
}

/// Builds the widget's timeline: one entry a minute for half an hour from
/// one fetch, each with the minutes counted down from the buses' times.
struct StopWidgetTimeline: Sendable {
    /// Minutes of entries after the first.
    static let minutes = 30
    /// Enough buses that the last entry still looks as far ahead as the app.
    static let windowMinutes = ArrivalWindow.minutes + UInt32(minutes)

    /// The shared schedule, read-only; nil if there is none yet.
    let service: (any PocketService)?
    /// My Stops, in order.
    let savedStopIDs: [String]
    /// The routes picked at saved stops; a stop with none shows them all.
    var savedRoutes: [String: Set<String>] = [:]
    var locale: Locale = .current

    /// The entries from `now`: the chosen stop (`stopID`) while it's saved,
    /// else the first saved stop still in the schedule.
    func entries(stopID chosen: String?, now: Date) async -> [StopWidgetEntry] {
        func only(_ content: StopWidgetContent) -> [StopWidgetEntry] {
            [StopWidgetEntry(date: now, content: content)]
        }
        guard let service else { return only(.notSetUp) }
        switch await service.setupState() {
        case .ready: break
        case .unreadable: return only(.unreadable)
        // Links that don't match the schedule wait for the app to set up
        // again, as a new install waits for it to set up.
        case .notSetUp, .mismatched: return only(.notSetUp)
        }
        // The chosen stop while it's saved; else the first saved stop still
        // in the schedule (asked for only if the first has left it).
        let stopIDs = chosen.flatMap { savedStopIDs.contains($0) ? [$0] : nil } ?? savedStopIDs
        guard let first = stopIDs.first else { return only(.noSavedStops) }
        // Stops no longer in the schedule are left out.
        func firstBoard(_ ids: some Collection<String>) async throws -> StopArrivals? {
            if ids.isEmpty { return nil }
            return try await service.arrivals(stopIDs: Array(ids), now: now, windowMinutes: Self.windowMinutes).first
        }
        // The stop a failure is about: the first, or, once it's known to be
        // gone, the next (a tap opens it; the map can't show a gone stop).
        var asked = first
        let board: StopArrivals
        do {
            let shown: StopArrivals?
            if let board = try await firstBoard([first]) {
                shown = board
            } else {
                asked = stopIDs.dropFirst().first ?? first
                shown = try await firstBoard(stopIDs.dropFirst())
            }
            guard let shown else { return only(.gone(stopID: first)) }
            board = shown
        } catch {
            return only(.unavailable(stopID: asked))
        }
        let stopID = board.stopId

        let formatter = ArrivalFormatter(status: try? await service.feedStatus(), locale: locale)
        let asOf = formatter.time(now.unixTime)
        let minute = Date(unixTime: now.unixTime - now.unixTime % 60)
        let dates = [now] + (1...Self.minutes).map { minute.addingTimeInterval(TimeInterval($0 * 60)) }
        let picked = savedRoutes[stopID] ?? []
        // Before counting off the rows shown, so other routes don't use them up.
        let arrivals = picked.isEmpty ? board.arrivals : board.arrivals.filter { picked.contains($0.routeName) }
        return dates.map { date in
            return StopWidgetEntry(date: date, content: .board(StopWidgetBoard(
                stopID: stopID, title: board.stopName, rows: Self.rows(arrivals, at: date, formatter),
                isLive: board.realtime == .available, asOf: asOf
            )))
        }
    }
}

extension StopWidgetTimeline {
    /// When to make the next timeline after `entries`. A minute's entries
    /// run out after half an hour; a problem may pass sooner. The app
    /// reloads the widget whenever its data changes.
    static func refresh(after entries: [StopWidgetEntry], now: Date = .now) -> Date {
        let last = entries.last?.date ?? now
        return switch entries.first?.content {
        case .board: last.addingTimeInterval(60)
        case .unavailable, .unreadable: last.addingTimeInterval(5 * 60)
        default: last.addingTimeInterval(30 * 60)
        }
    }

    /// The most buses (not counting canceled ones) any size shows.
    static let shownBuses = 4

    /// The buses still to come at `date`, up to `shownBuses` of them.
    static func rows(_ arrivals: [ArrivalItem], at date: Date, _ formatter: ArrivalFormatter) -> [ArrivalRow] {
        var rows: [ArrivalRow] = []
        var buses = 0
        for item in arrivals {
            let counted = item.counted(from: date)
            guard counted.minutesUntil >= 0 else { continue }
            let row = formatter.row(counted)
            rows.append(row)
            if !row.isCanceled { buses += 1 }
            if buses == shownBuses { break }
        }
        return rows
    }
}

extension ArrivalItem {
    /// This arrival with its minutes counted from `date`, by the core.
    func counted(from date: Date) -> ArrivalItem {
        arrivalCountedFrom(item: self, now: date.unixTime)
    }
}
