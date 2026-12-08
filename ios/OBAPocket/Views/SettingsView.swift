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

                    Button {
                        Task { await settings.editRealtime() }
                    } label: {
                        if settings.addsRealtime {
                            Text("Add Real-Time…", comment: "Settings button: add the agency’s real-time links and key.")
                        } else {
                            Text("Change Real-Time…", comment: "Settings button: change the agency’s real-time links and key.")
                        }
                    }
                    .accessibilityIdentifier("edit-realtime")
                    // Not while Update Now or Start Over is running.
                    .disabled(!settings.canEditRealtime || app.isChangingAgency)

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
                            .disabled(app.isChangingAgency || settings.isSavingRealtime)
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
            .sheet(item: Bindable(settings).realtimeEdit) { edit in
                RealtimeEditView(settings: settings, edit: edit)
            }
        }
    }
}

/// Settings' "Real-Time": change the agency's real-time links and key,
/// keeping its schedule.
private struct RealtimeEditView: View {
    let settings: SettingsModel
    @Bindable var edit: RealtimeEdit
    @FocusState private var focus: FeedField?

    var body: some View {
        NavigationStack {
            Form {
                RealtimeFields(form: $edit.form, errors: edit.errors, focus: $focus) { advance(from: $0) }
                if let infoURL = edit.infoURL {
                    Section {
                        Link(destination: infoURL) {
                            Text("Get a Key", comment: "Link to the web page where an agency gives out keys for its real-time arrival times.")
                        }
                        .accessibilityIdentifier("get-key")
                    }
                }
                if edit.isSaving {
                    Section {
                        HStack(spacing: 12) {
                            ProgressView()
                            Text("Checking real-time…", comment: "Settings, Real-Time: the new links are being tried, after Save.")
                                .foregroundStyle(Color.secondaryText)
                        }
                        .accessibilityElement(children: .combine)
                    }
                } else if let problem = edit.problem {
                    Section {
                        Text(problem).foregroundStyle(Color.statusEarly)
                    }
                }
            }
            .navigationTitle(Text("Real-Time", comment: "Title of the Settings screen for the agency’s real-time links and key."))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button {
                        settings.realtimeEdit = nil
                    } label: {
                        Text("Cancel", comment: "Button: leave the feed form, or the list of agencies.")
                            .foregroundStyle(Color.primary)
                    }
                    .accessibilityIdentifier("realtime-cancel")
                    .disabled(edit.isSaving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(action: save) {
                        Text("Save", comment: "Settings, Real-Time: button that saves the links and key, then tries them.")
                    }
                    .accessibilityIdentifier("realtime-save")
                    // Not while it's checking, or Update Now is downloading.
                    .disabled(edit.isSaving || settings.isUpdating)
                }
            }
            .announces(edit.problemAnnouncement)
            // The check finishes either way: stay to hear how it went.
            .interactiveDismissDisabled(edit.isSaving)
        }
    }

    /// Return in a field: the next one, or, after the last, the keyboard
    /// closes.
    private func advance(from field: FeedField) {
        let fields = edit.form.fields
        guard let index = fields.firstIndex(of: field), index + 1 < fields.count else {
            focus = nil
            return
        }
        focus = fields[index + 1]
    }

    /// Saves, or moves to the first field with a problem and says it.
    private func save() {
        Task { await settings.saveRealtime() }
        // The form's problems show at once: only the check waits.
        guard edit.form.feeds == nil else {
            focus = nil
            return
        }
        let problems = edit.form.errors
        guard let first = edit.form.fields.first(where: { problems[$0] != nil }), let message = problems[first] else { return }
        focus = first
        // High priority: VoiceOver reading the newly focused field would
        // otherwise cut the problem off.
        Announcement(message, priority: .high).post()
    }
}
