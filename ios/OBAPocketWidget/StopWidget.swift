import AppIntents
import OBAPocketCore
import SwiftUI
import WidgetKit

@main
struct OBAPocketWidgets: WidgetBundle {
    var body: some Widget {
        StopWidget()
    }
}

/// A saved stop's next buses: the first saved stop, or the one the rider
/// chooses when editing the widget.
struct StopWidget: Widget {
    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: "StopWidget", intent: ChooseStopIntent.self, provider: StopWidgetProvider()) { entry in
            StopWidgetEntryView(entry: entry)
        }
        .configurationDisplayName(Text("Next Buses", comment: "The widget’s name in the widget gallery."))
        .description(Text("Your saved stop’s next buses, from OBA Pocket.", comment: "The widget’s description in the widget gallery. Keep “OBA Pocket” (the app’s name) as is."))
        .supportedFamilies([.systemSmall, .systemMedium, .accessoryRectangular, .accessoryInline])
    }
}

struct StopWidgetEntryView: View {
    let entry: StopWidgetEntry
    @Environment(\.widgetFamily) private var family

    var body: some View {
        StopWidgetView(entry: entry, family: family)
            .containerBackground(for: .widget) {
                switch family {
                case .systemSmall, .systemMedium: Color(.systemBackground)
                default: Color.clear
                }
            }
    }
}

struct StopWidgetProvider: AppIntentTimelineProvider {
    func placeholder(in context: Context) -> StopWidgetEntry {
        .placeholder(now: .now)
    }

    func snapshot(for configuration: ChooseStopIntent, in context: Context) async -> StopWidgetEntry {
        // The gallery: made-up buses, rather than wait on the schedule.
        if context.isPreview { return .placeholder(now: .now) }
        return await entries(for: configuration).first ?? .placeholder(now: .now)
    }

    func timeline(for configuration: ChooseStopIntent, in context: Context) async -> Timeline<StopWidgetEntry> {
        let entries = await entries(for: configuration)
        let next = StopWidgetTimeline.refresh(after: entries)
        return Timeline(entries: entries, policy: .after(next))
    }

    private func entries(for configuration: ChooseStopIntent) async -> [StopWidgetEntry] {
        await WidgetData.timeline().entries(stopID: configuration.stop?.id, now: .now)
    }
}

/// The app's data as the widget sees it: read-only.
enum WidgetData {
    /// A new reader each time, so it sees the schedule as it is now (the
    /// app may have updated or reset it).
    static func service() -> (any PocketService)? {
        StorageLocation.sharedPocketDirectory.flatMap { try? LivePocketService(readingFrom: $0) }
    }

    static var savedStopIDs: [String] {
        SavedStops.ids(in: StorageLocation.sharedDefaults)
    }

    static func timeline() -> StopWidgetTimeline {
        StopWidgetTimeline(
            service: service(), savedStopIDs: savedStopIDs,
            savedRoutes: SavedStops.routes(in: StorageLocation.sharedDefaults)
        )
    }
}

// MARK: Choosing the stop

struct ChooseStopIntent: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = LocalizedStringResource("Choose Stop", comment: "Editing the widget: the title of its settings.")
    static let description = IntentDescription(LocalizedStringResource("Choose which saved stop the widget shows.", comment: "Editing the widget: what its setting does."))

    /// None chosen: the first saved stop.
    @Parameter(title: LocalizedStringResource("Stop", comment: "Editing the widget: the setting for which saved stop it shows."))
    var stop: SavedStopEntity?
}

/// A stop in My Stops, as the widget's setting offers it.
struct SavedStopEntity: AppEntity {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(
        name: LocalizedStringResource("Saved Stop", comment: "Editing the widget: what its setting chooses, a stop the rider saved.")
    )
    static let defaultQuery = SavedStopQuery()

    /// The stop's ID in the agency's schedule.
    let id: String
    let name: String
    /// "Southbound · Stop 431".
    let meta: String

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(name)", subtitle: "\(meta)")
    }
}

struct SavedStopQuery: EntityQuery {
    /// A widget's chosen stop. One no longer in the schedule stays while
    /// it's saved, so the widget keeps it and says it's gone (rather than
    /// quietly showing another stop); once unsaved, it goes, as the widget
    /// then shows the first saved stop.
    func entities(for identifiers: [SavedStopEntity.ID]) async throws -> [SavedStopEntity] {
        await Self.lookUp(identifiers, keepingGone: Set(WidgetData.savedStopIDs))
    }

    /// My Stops, in order, but for stops no longer in the schedule (nothing
    /// to show).
    func suggestedEntities() async throws -> [SavedStopEntity] {
        await Self.lookUp(WidgetData.savedStopIDs, keepingGone: [])
    }

    /// The stops `ids`, named as in the app. One no longer in the schedule
    /// is left out unless it's in `keep`, then named by its number.
    private static func lookUp(_ ids: [String], keepingGone keep: Set<String>) async -> [SavedStopEntity] {
        guard let service = WidgetData.service() else { return [] }
        var found: [SavedStopEntity] = []
        for id in ids {
            let looked: StopSummary?
            do { looked = try await service.stop(id: id) } catch { continue }
            if let stop = looked {
                found.append(SavedStopEntity(id: id, name: stop.name, meta: stopMeta(stop)))
            } else if keep.contains(id) {
                let gone = StopWidgetContent.gone(stopID: id)
                found.append(SavedStopEntity(id: id, name: stopNumber(id), meta: gone.message()))
            }
        }
        return found
    }
}
