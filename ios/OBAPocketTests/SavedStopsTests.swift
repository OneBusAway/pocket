import Foundation
import Testing
@testable import OBAPocket

@MainActor
struct SavedStopsTests {
    @Test func pickedRoutesAreKeptUntilTheStopGoes() {
        let defaults = UserDefaults.ephemeral()
        var changes = 0
        let saved = SavedStops(defaults: defaults) { changes += 1 }
        // Not a saved stop: nothing to remember.
        saved.setRoutes(["10"], at: "431")
        #expect(changes == 0)
        saved.toggle("431")
        saved.setRoutes(["E Line", "10"], at: "431")
        #expect(changes == 2)
        #expect(SavedStops(defaults: defaults).routes == ["431": ["10", "E Line"]])
        saved.removeAll()
        #expect(SavedStops.routes(in: defaults).isEmpty)
    }

    let defaults = UserDefaults.ephemeral()

    @Test func startsEmpty() {
        let saved = SavedStops(defaults: defaults)
        #expect(saved.ids.isEmpty)
        #expect(!saved.contains("431"))
    }

    @Test func savesInTheOrderTapped() {
        let saved = SavedStops(defaults: defaults)
        saved.toggle("431")
        saved.toggle("575")
        saved.toggle("1108")
        #expect(saved.ids == ["431", "575", "1108"])
        #expect(saved.contains("575"))
    }

    @Test func unsavingKeepsTheOthersInOrder() {
        let saved = SavedStops(defaults: defaults)
        for id in ["431", "575", "1108"] { saved.toggle(id) }
        saved.toggle("575")
        #expect(saved.ids == ["431", "1108"])
        // Saving it again puts it last.
        saved.toggle("575")
        #expect(saved.ids == ["431", "1108", "575"])
    }

    @Test func persistsAcrossLaunches() {
        SavedStops(defaults: defaults).toggle("431")
        let relaunched = SavedStops(defaults: defaults)
        #expect(relaunched.ids == ["431"])
    }

    @Test func tellsTheWidgetWhenTheListChanges() {
        var changes = 0
        let saved = SavedStops(defaults: defaults) { changes += 1 }
        saved.toggle("431")
        // Even added last, it may be a widget's chosen stop saved again.
        saved.toggle("575")
        saved.toggle("431")
        #expect(changes == 3)
        saved.removeAll()
        #expect(changes == 4)
        saved.removeAll() // Nothing to forget.
        #expect(changes == 4)
        #expect(SavedStops.ids(in: defaults).isEmpty)
    }

    @Test func theWidgetReadsTheSameList() {
        let saved = SavedStops(defaults: defaults)
        saved.toggle("431")
        saved.toggle("575")
        #expect(SavedStops.ids(in: defaults) == ["431", "575"])
    }

    @Test func removeAllForgetsEverything() {
        let saved = SavedStops(defaults: defaults)
        saved.toggle("431")
        saved.removeAll()
        #expect(saved.ids.isEmpty)
        #expect(SavedStops(defaults: defaults).ids.isEmpty)
    }
}

extension UserDefaults {
    /// A fresh, empty suite for one test.
    static func ephemeral() -> UserDefaults {
        let name = "test-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        return defaults
    }
}
