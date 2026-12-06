import SwiftUI

/// Settings: the feed, Update Now, storage, and starting over.
struct SettingsView: View {
    let app: AppModel
    let settings: SettingsModel
    @Environment(\.dismiss) private var dismiss
    @State private var confirmsStartOver = false
    @State private var showsWantMore = false
    @Environment(\.dynamicTypeSize) private var typeSize

    private var canChangeAgency: Bool { !settings.isUpdating && !app.isChangingAgency }

    var body: some View {
        NavigationStack {
            List {
                Section {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(settings.agencyName)
                            .font(.headline)
                        // "Fetched 12 seconds ago" keeps counting while open.
                        // On the second, so "12 seconds" turns over when it should.
                        TimelineView(.periodic(from: Date(timeIntervalSinceReferenceDate: Date.now.timeIntervalSinceReferenceDate.rounded(.down)), by: 1)) { _ in
                            Text(settings.realtimeLine)
                                .font(.footnote)
                                .foregroundStyle(Color.secondaryText)
                        }
                    }
                    .accessibilityElement(children: .combine)

                    let layout = typeSize.layout(horizontal: HStackLayout(spacing: 12), stacked: VStackLayout(alignment: .leading, spacing: 8))
                    layout {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Schedule and map", comment: "Settings: the downloaded schedule and stop map.")
                            Text(settings.updateStatus ?? settings.scheduleLine)
                                .font(.footnote)
                                .foregroundStyle(settings.updateFailure != nil ? Color.statusEarly : Color.secondaryText)
                        }
                        .accessibilityElement(children: .combine)
                        if !typeSize.isAccessibilitySize { Spacer() }
                        if settings.isUpdating {
                            ProgressView()
                                .accessibilityLabel(Text("Updating", comment: "VoiceOver: the schedule is being downloaded again."))
                        } else {
                            Button {
                                Task { await settings.updateNow() }
                            } label: {
                                Text("Update Now", comment: "Settings button: download the latest schedule.")
                            }
                            .accessibilityHint(Text("Downloads the latest schedule and rebuilds the map", comment: "VoiceOver hint for Update Now."))
                            .buttonStyle(.bordered)
                            .buttonBorderShape(.capsule)
                            // Not while Start Over is deleting the schedule.
                            .disabled(app.isChangingAgency)
                        }
                    }

                    LabeledContent {
                        Text(settings.storage)
                            .foregroundStyle(Color.secondaryText)
                    } label: {
                        Text("Storage used", comment: "Settings: how much space the schedule and map take on the iPhone.")
                    }
                } header: {
                    Text("Feed", comment: "Settings section header: the agency’s data feeds.")
                        .foregroundStyle(Color.secondaryText)
                }

                Section {
                    Button {
                        showsWantMore = true
                    } label: {
                        Text("Get the Full OneBusAway", comment: "Settings button. Keep “OneBusAway” as is.")
                    }
                    Link(destination: URL(string: "https://github.com/OneBusAway/pocket")!) {
                        LabeledContent {
                            Text(verbatim: "Apache 2.0")
                                .foregroundStyle(Color.secondaryText)
                        } label: {
                            Text("Open Source on GitHub", comment: "Settings link to the app’s source code. Keep “GitHub” as is.")
                        }
                    }
                    Link(destination: URL(string: "https://github.com/OneBusAway/pocket/issues")!) {
                        Text("Report a Problem", comment: "Settings link to where riders tell the developers about a bug.")
                    }
                    Link(destination: URL(string: "https://github.com/OneBusAway/pocket/blob/main/PRIVACY.md")!) {
                        Text("Privacy Policy", comment: "Settings link to the app’s privacy policy.")
                    }
                    Button(role: .destructive) {
                        confirmsStartOver = true
                    } label: {
                        Text("Change Agency (Start Over)", comment: "Settings button: delete everything and choose another agency.")
                            // The system red is short of 4.5:1 on white. Grey
                            // while disabled, since a set colour hides that.
                            .foregroundStyle(canChangeAgency ? Color.statusEarly : Color.secondaryText)
                    }
                    // Not while Update Now is downloading.
                    .disabled(!canChangeAgency)
                    .confirmationDialog(
                        Text("Start over with a different agency?", comment: "Confirmation title for Change Agency."),
                        isPresented: $confirmsStartOver,
                        titleVisibility: .visible
                    ) {
                        Button(role: .destructive) {
                            Task { await app.changeAgency() }
                        } label: {
                            Text("Start Over", comment: "Confirmation button: delete everything and choose another agency.")
                        }
                    } message: {
                        Text("This removes the map, the schedule, and your saved stops from this iPhone.", comment: "Confirmation message for Change Agency.")
                    }
                } header: {
                    Text("About", comment: "Settings section header.")
                        .foregroundStyle(Color.secondaryText)
                }

                if let problem = settings.problem ?? app.problem {
                    Section {
                        Text(problem).foregroundStyle(Color.statusEarly)
                    }
                }
            }
            .navigationTitle(Text("Settings", comment: "Settings screen’s title."))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button {
                        dismiss()
                    } label: {
                        Text("Done", comment: "Button: close this screen (Settings, a service alert).")
                    }
                    .accessibilityIdentifier("settings-done")
                }
            }
            // Covers a failed update too: SetupModel announces its message,
            // so `updateFailure` isn't announced again.
            .announces(settings.announcement)
            .announces(settings.problemAnnouncement)
            .announces(app.problemAnnouncement)
            .task { await settings.load() }
            .sheet(isPresented: $showsWantMore) {
                WantMoreView(isSeattle: app.isSeattle)
            }
        }
    }
}
