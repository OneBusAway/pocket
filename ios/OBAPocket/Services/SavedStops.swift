import Foundation
import Observation

/// The stops the rider saved ("My Stops"), in the order they saved them,
/// and the routes they picked at each.
///
/// Stored as stop IDs (and route names by stop ID) in `defaults`: the App
/// Group's, so the widget reads the same (`ids(in:)`, `routes(in:)`).
@MainActor
@Observable
final class SavedStops {
    nonisolated static let key = "savedStopIDs"
    nonisolated static let routesKey = "savedStopRoutes"

    private(set) var ids: [String]
    /// The routes picked at saved stops; a stop with none shows them all.
    private(set) var routes: [String: Set<String>]

    @ObservationIgnored private let defaults: UserDefaults
    /// Called after every change (not a removeAll with nothing to forget):
    /// the app reloads the widget, which costs it a real-time fetch.
    @ObservationIgnored private let onChange: () -> Void

    init(defaults: UserDefaults, onChange: @escaping () -> Void = {}) {
        self.defaults = defaults
        self.onChange = onChange
        ids = Self.ids(in: defaults)
        routes = Self.routes(in: defaults)
    }

    /// The saved stops in `defaults`, for the widget.
    nonisolated static func ids(in defaults: UserDefaults) -> [String] {
        defaults.stringArray(forKey: key) ?? []
    }

    /// The picked routes in `defaults`, for the widget.
    nonisolated static func routes(in defaults: UserDefaults) -> [String: Set<String>] {
        (defaults.dictionary(forKey: routesKey) as? [String: [String]] ?? [:]).mapValues(Set.init)
    }

    /// Moves the saved stops from `old` to `new`, unless `new` already has
    /// a list (then `old`'s is stale): once, when they moved to the App
    /// Group's defaults. True if it moved them (the widget should look).
    @discardableResult
    nonisolated static func migrate(from old: UserDefaults, to new: UserDefaults) -> Bool {
        guard let saved = old.stringArray(forKey: key) else { return false }
        defer { old.removeObject(forKey: key) }
        guard new.object(forKey: key) == nil else { return false }
        new.set(saved, forKey: key)
        return true
    }

    func contains(_ id: String) -> Bool { ids.contains(id) }

    /// Saves `id` at the end of the list, showing `picked` there, or
    /// unsaves it and forgets its routes.
    func toggle(_ id: String, picked: Set<String> = []) {
        if let index = ids.firstIndex(of: id) {
            ids.remove(at: index)
            store([], at: id)
        } else {
            // Even added after others, it may be a widget's chosen stop
            // saved again, or stand in for saved stops that left the
            // schedule: the app can't tell, so it always tells.
            ids.append(id)
            store(picked, at: id)
        }
        defaults.set(ids, forKey: Self.key)
        onChange()
    }

    /// The routes to show at the saved stop `id`: none means all.
    func setRoutes(_ picked: Set<String>, at id: String) {
        guard contains(id), routes[id] ?? [] != picked else { return }
        store(picked, at: id)
        onChange()
    }

    private func store(_ picked: Set<String>, at id: String) {
        routes[id] = picked.isEmpty ? nil : picked
        defaults.set(routes.mapValues { $0.sorted() }, forKey: Self.routesKey)
    }

    /// Forgets every stop (Change Agency: the old stops mean nothing now).
    /// True if it told `onChange` (there were stops to forget).
    @discardableResult
    func removeAll() -> Bool {
        let hadAny = !ids.isEmpty
        ids = []
        routes = [:]
        defaults.removeObject(forKey: Self.key)
        defaults.removeObject(forKey: Self.routesKey)
        if hadAny { onChange() }
        return hadAny
    }
}
