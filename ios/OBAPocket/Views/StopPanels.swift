import FloatingPanel
import OBAPocketCore
import SwiftUI

/// The panel under the map with no stop selected: the rider's saved stops.
struct MyStopsPanel: View {
    @Bindable var map: MapModel
    let located: Bool
    let proxy: FloatingPanelProxy
    @Binding var headerHeight: CGFloat
    let locate: () -> Void
    let openSettings: () -> Void
    let wantMore: () -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        MapSheet(proxy: proxy, headerHeight: $headerHeight) {
            Button(action: step) {
                let layout = typeSize.layout(horizontal: HStackLayout(alignment: .firstTextBaseline), stacked: VStackLayout(alignment: .leading, spacing: 2))
                layout {
                    Text("My Stops", comment: "Title of the panel of saved stops under the map.")
                        .font(.title2.bold())
                        .foregroundStyle(.primary)
                    if !typeSize.isAccessibilitySize { Spacer() }
                    Text(map.boardStatus)
                        .font(.footnote)
                        // Not grey: on the glass, over a bright map, grey
                        // falls short of readable contrast.
                        .foregroundStyle(Color(.label))
                        .accessibilityIdentifier("panel-subtitle")
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16)
                .padding(.bottom, 10)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(Text("My Stops, \(map.boardStatus)", comment: "VoiceOver name for the My Stops panel’s header. The variable is its status, such as “Live · 8:52 PM”."))
            .accessibilityHint(map.sheetExpanded
                ? Text("Shows the map", comment: "VoiceOver hint: shrinks My Stops so the map shows.")
                : Text("Shows more of My Stops", comment: "VoiceOver hint: expands My Stops."))
            .accessibilityAddTraits(.isHeader)
            .accessibilityIdentifier("my-stops")
        } content: {
            content
                .padding(.horizontal, 16)
                .padding(.top, 4)
                // The scroll view adds the home indicator's room below.
                .padding(.bottom, 16)
        }
    }

    /// Up a step, or back to half from all the way up.
    private func step() {
        withAnimation(reduceMotion ? nil : .snappy) {
            map.sheetDetent = map.sheetExpanded ? .medium : map.sheetDetent.larger
        }
    }

    @ViewBuilder private var content: some View {
        VStack(spacing: 12) {
            if let note = map.scheduleNote {
                ScheduleNote(text: note, openSettings: openSettings)
            }
            if map.board.isEmpty {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Tap any stop on the map to see when its next bus comes. Save the ones you ride, and they’ll wait for you here.",
                         comment: "My Stops, before the rider saves a stop.")
                        .font(.subheadline)
                        .foregroundStyle(Color.secondaryText)
                    if !located {
                        Button(action: locate) {
                            Text("Show Stops Near Me", comment: "Button: centre the map on the rider’s location.").frame(maxWidth: .infinity)
                        }
                        .primaryButton()
                    }
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(.systemBackground), in: .rect(cornerRadius: 12))
            }
            ForEach(map.board) { stop in
                if stop.isGone {
                    GoneStopCard(stop: stop) { map.unsave(stop.id) }
                } else {
                    BoardCard(stop: stop, rows: map.rows(for: stop)) {
                        Task { await map.open(stop.id) }
                    }
                }
            }
            if map.sheetExpanded {
                VStack(alignment: .leading, spacing: 12) {
                    // Not if the widget's stop (the first) left the schedule.
                    if map.board.first?.isGone == false {
                        Label {
                            Text("Your first stop is also a Home Screen widget.",
                                 comment: "My Stops: the first saved stop can be added to the Home Screen as a widget.")
                        } icon: {
                            Image(systemName: "apps.iphone")
                                .accessibilityHidden(true)
                        }
                        .font(.footnote)
                        .foregroundStyle(Color.secondaryText)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    WantMoreLink(action: wantMore) {
                        Text("Want trip planning, live bus maps and alerts? \(WantMoreLink.link)",
                             comment: "My Stops: an invitation to the full app. The variable is the link, “Get the full OneBusAway”.")
                    }
                    .font(.footnote)
                }
                .footerCard()
            }
        }
    }
}

/// A saved stop in My Stops, with its next buses.
private struct BoardCard: View {
    let stop: BoardStop
    let rows: [ArrivalRow]
    let open: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            Button(action: open) {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(stop.title)
                            .font(.headline)
                            .foregroundStyle(.primary)
                        Text(stop.subtitle)
                            .font(.footnote)
                            .foregroundStyle(Color.secondaryText)
                        if let alert = stop.alert {
                            AlertLine(title: alert)
                                .lineLimit(2)
                                .padding(.top, 2)
                        }
                    }
                    Spacer()
                    Image(systemName: "chevron.forward")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(Color.secondaryText)
                        .accessibilityHidden(true)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityHint(Text("Shows this stop on the map", comment: "VoiceOver hint for a saved stop in My Stops."))
            .accessibilityIdentifier("saved-stop-\(stop.id)")

            if rows.isEmpty {
                Divider()
                Text(ArrivalWindow.noBuses)
                    .font(.subheadline)
                    .foregroundStyle(Color.secondaryText)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(16)
            }
            ForEach(rows) { row in
                Divider()
                ArrivalRowView(row: row)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 2)
            }
        }
        .background(Color(.systemBackground), in: .rect(cornerRadius: 12))
    }
}

/// A saved stop the schedule no longer has: nothing to open, only removed.
private struct GoneStopCard: View {
    let stop: BoardStop
    let remove: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(stop.title)
                    .font(.headline)
                Text(stop.subtitle)
                    .font(.footnote)
                    .foregroundStyle(Color.secondaryText)
            }
            .accessibilityElement(children: .combine)
            Button(action: remove) {
                Text("Remove from My Stops", comment: "Button on a saved stop that’s no longer in the schedule: unsave it.")
            }
            .accessibilityIdentifier("remove-stop-\(stop.id)")
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(.systemBackground), in: .rect(cornerRadius: 12))
    }
}

/// The panel under the map for the stop the rider tapped.
struct SelectedStopPanel: View {
    @Bindable var map: MapModel
    let stop: StopSummary
    let proxy: FloatingPanelProxy
    @Binding var headerHeight: CGFloat
    let openSettings: () -> Void
    let wantMore: () -> Void
    /// The alert being read in full.
    @State private var readingAlert: AlertItem?

    var body: some View {
        MapSheet(proxy: proxy, headerHeight: $headerHeight) {
            header
        } content: {
            content
        }
        .sheet(item: $readingAlert) { alert in
            AlertDetail(alert: alert)
        }
    }

    private var header: some View {
        HStack(alignment: .top, spacing: 4) {
            VStack(alignment: .leading, spacing: 2) {
                Text(stop.name)
                    .font(.title3.bold())
                    .accessibilityAddTraits(.isHeader)
                Text(map.selected?.meta ?? "")
                    .font(.subheadline)
                    // Not grey: on the glass, over a bright map, grey falls
                    // short of readable contrast.
                    .foregroundStyle(Color(.label))
                    .accessibilityIdentifier("panel-subtitle")
            }
            Spacer()
            SaveStopButton(isSaved: map.isSaved(stop.id)) { map.toggleSave(stop.id) }
            Button(action: map.closeSelection) {
                Image(systemName: "xmark.circle.fill")
                    .font(.title)
                    .symbolRenderingMode(.hierarchical)
                    .foregroundStyle(Color.secondaryText)
                    .frame(minWidth: 44, minHeight: 44)
            }
            .accessibilityLabel(Text("Close", comment: "VoiceOver name for the button that closes the selected stop."))
            .accessibilityIdentifier("close-stop")
            .accessibilityHint(Text("Shows My Stops", comment: "VoiceOver hint for closing the selected stop."))
        }
        .padding(.leading, 16)
        .padding(.trailing, 8)
        .padding(.top, -8)
        .padding(.bottom, 8)
    }

    /// Every bus in the next 35 minutes, which the panel pulled up shows
    /// more of.
    private var content: some View {
        let routes = map.filterRoutes
        let rows = map.filteredSelectedRows
        return VStack(alignment: .leading, spacing: 12) {
            if let note = map.scheduleNote {
                ScheduleNote(text: note, openSettings: openSettings)
            }
            if !map.selectedAlerts.isEmpty {
                AlertsCard(alerts: map.selectedAlerts) { readingAlert = $0 }
            }
            // Once the buses are in, so the picked routes don't show alone first.
            if map.selectedRows != nil, routes.count > 1 || !map.selectedFilter.isEmpty {
                RouteFilter(routes: routes, picked: map.selectedFilter, toggle: map.toggleRoute)
            }

            VStack(spacing: 0) {
                if rows.isEmpty {
                    Group {
                        if let problem = map.selectionProblem {
                            Text(problem)
                        } else if map.selectedRows == nil {
                            Text("Finding the next buses…", comment: "The selected stop, while its arrivals load.")
                        } else {
                            Text(ArrivalWindow.noBuses)
                        }
                    }
                        .font(.subheadline)
                        .foregroundStyle(Color.secondaryText)
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                }
                ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
                    if index > 0 { Divider() }
                    ArrivalRowView(row: row)
                        .padding(.vertical, 6)
                }
            }
            // On a card, like My Stops: grey text on the glass, over a
            // bright map, falls short of readable contrast.
            .padding(.horizontal, 12)
            .padding(.vertical, 4)
            .background(Color(.systemBackground), in: .rect(cornerRadius: 12))

            VStack(alignment: .leading, spacing: 12) {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Buses from 5 minutes ago to \(Int(ArrivalWindow.minutes)) minutes from now.",
                         comment: "The selected stop’s panel: which buses the list covers. The variable is a number of minutes.")
                    if let note = map.selectedRealtimeNote {
                        Text(note)
                    }
                    // The last refresh failed: the rows above are from before.
                    if let problem = map.selectionProblem, !rows.isEmpty {
                        Text(problem)
                    }
                }
                .font(.footnote)
                .foregroundStyle(Color.secondaryText)
                .frame(maxWidth: .infinity, alignment: .leading)

                WantMoreLink(action: wantMore) {
                    Text("Want to see where these buses are right now? \(WantMoreLink.link)",
                         comment: "The selected stop’s panel: an invitation to the full app. The variable is the link, “Get the full OneBusAway”.")
                }
                .font(.subheadline)
            }
            .footerCard()
        }
        .padding(.horizontal, 16)
        // The scroll view adds the home indicator's room below.
        .padding(.bottom, 16)
        // VoiceOver, from anywhere below the header: the Routes rotor jumps
        // from one route's next bus to the next route's (each row found by
        // its ForEach id).
        .accessibilityElement(children: .contain)
        .accessibilityRotor(Words("Routes", comment: "VoiceOver rotor on a stop’s buses: jumps to each route’s next bus.")) {
            ForEach(map.nextBusOfEachRoute) { row in
                AccessibilityRotorEntry(Text(verbatim: row.accessibilityLabel), id: row.id)
            }
        }
    }
}

/// The schedule has run out: a warning above the buses that opens
/// Settings, where it's updating or Update Now gets a new one.
private struct ScheduleNote: View {
    let text: String
    let openSettings: () -> Void

    var body: some View {
        Button(action: openSettings) {
            Label {
                Text(text)
                    .multilineTextAlignment(.leading)
            } icon: {
                Image(systemName: "calendar.badge.exclamationmark")
                    .accessibilityHidden(true)
            }
            .font(.subheadline)
            .foregroundStyle(Color.statusEarly)
            .footerCard()
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("schedule-note")
    }
}

/// A service alert in a line: a warning sign and the agency's words.
private struct AlertLine: View {
    let title: String

    var body: some View {
        Label {
            // The agency's words, in whatever language it wrote them.
            Text(verbatim: title)
                .foregroundStyle(.primary)
                .multilineTextAlignment(.leading)
        } icon: {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(Color.statusEarly)
                .accessibilityHidden(true)
        }
        .font(.subheadline)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text("Service alert: \(title)", comment: "VoiceOver name for a service alert. The variable is the alert, in the transit agency’s words, such as “Stop closed for construction”."))
    }
}

/// The selected stop's service alerts, above its buses: each opens in full.
private struct AlertsCard: View {
    let alerts: [AlertItem]
    let read: (AlertItem) -> Void

    var body: some View {
        VStack(spacing: 0) {
            // By place, not feed ID: a feed may give two alerts the same one.
            ForEach(Array(alerts.enumerated()), id: \.offset) { index, alert in
                if index > 0 { Divider() }
                Button {
                    read(alert)
                } label: {
                    HStack {
                        AlertLine(title: alert.title)
                            .lineLimit(3)
                        Spacer()
                        Image(systemName: "chevron.forward")
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(Color.secondaryText)
                            .accessibilityHidden(true)
                    }
                    .frame(minHeight: 44)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityHint(Text("Shows the whole alert", comment: "VoiceOver hint for a service alert in a stop’s panel."))
                .accessibilityIdentifier("alert-\(alert.id)")
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 4)
        .background(Color(.systemBackground), in: .rect(cornerRadius: 12))
    }
}

/// A service alert in full: the agency's words, and its link for more.
private struct AlertDetail: View {
    let alert: AlertItem
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text(verbatim: alert.title)
                        .font(.title3.bold())
                        .accessibilityAddTraits(.isHeader)
                    if let body = alert.body {
                        Text(verbatim: body)
                            .font(.body)
                    }
                    if let link = alert.url.flatMap(URL.init(string:)) {
                        Button {
                            openURL(link)
                        } label: {
                            Text("More Information", comment: "Button under a service alert: opens the transit agency’s web page about it.")
                                .frame(maxWidth: .infinity)
                        }
                        .secondaryButton()
                        .padding(.top, 8)
                        .accessibilityIdentifier("alert-link")
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(20)
                .textSelection(.enabled)
            }
            .navigationTitle(Text("Service Alert", comment: "Title of the screen showing one service alert (a detour, a closed stop) in full."))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(action: { dismiss() }) {
                        Text("Done", comment: "Button: close this screen (Settings, a service alert).")
                    }
                    .accessibilityIdentifier("alert-done")
                }
            }
        }
        .presentationDetents([.medium, .large])
        // Solid, not the half-height sheet's glass: the map shows through
        // that, and the agency's words must stay easy to read.
        .presentationBackground(Color(.systemBackground))
    }
}

/// Save beside Close: an outlined star, filled once the stop is in My Stops.
private struct SaveStopButton: View {
    let isSaved: Bool
    let action: () -> Void
    /// The circle grows with the text, as Close's does.
    @ScaledMetric(relativeTo: .title) private var size: CGFloat = 30

    var body: some View {
        Button(action: action) {
            Image(systemName: isSaved ? "star.fill" : "star")
                .font(.body.weight(.semibold))
                .foregroundStyle(isSaved ? Color.white : Color.brandFill)
                .frame(width: size, height: size)
                .background(isSaved ? Color.brandFill : Color(.systemGray5), in: .circle)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(isSaved
            ? Text("Saved", comment: "Button: the stop is in My Stops; tap to remove it.")
            : Text("Save Stop", comment: "Button: add the stop to My Stops."))
        .accessibilityAddTraits(isSaved ? .isSelected : [])
        .accessibilityHint(isSaved
            ? Text("Removes this stop from My Stops", comment: "VoiceOver hint for the Saved button.")
            : Text("Adds this stop to My Stops", comment: "VoiceOver hint for the Save Stop button."))
        .accessibilityIdentifier("save-stop")
        .sensoryFeedback(.selection, trigger: isSaved)
    }
}

private extension View {
    /// Notes and links under a panel's cards, on a card of their own: grey
    /// and green text straight on the glass, over a bright map, falls short
    /// of readable contrast.
    func footerCard() -> some View {
        padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(.systemBackground), in: .rect(cornerRadius: 12))
    }
}
