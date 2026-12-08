import OBAPocketCore
import SwiftUI

/// "Your Agency's Feeds": paste the agency's GTFS links.
struct FeedFormView: View {
    @Bindable var app: AppModel
    @FocusState private var focus: FeedForm.Field?

    private var errors: [FeedForm.Field: String] {
        app.showsFeedErrors ? app.feedForm.errors : [:]
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Text("Paste the links from your agency’s developer page. Search “GTFS” with your agency’s name, or look it up on Transitland or the Mobility Database.",
                         comment: "Feed form introduction. Keep “GTFS”, “Transitland” and “Mobility Database” as is.")
                        .font(.subheadline)
                        .foregroundStyle(Color.secondaryText)
                        .listRowBackground(Color.clear)
                        .listRowInsets(EdgeInsets(top: 0, leading: 20, bottom: 0, trailing: 20))
                }
                Section {
                    LinkField(Text("Static GTFS (.zip)", comment: "Feed form field: the link to the schedule’s zip file. Keep “GTFS” as is."),
                              text: $app.feedForm.staticURL, prompt: "https://…/gtfs.zip", error: errors[.staticURL]) { advance(from: .staticURL) }
                        .focused($focus, equals: .staticURL)
                } header: {
                    Text("Schedule (required)", comment: "Feed form section header.")
                        .foregroundStyle(Color.secondaryText)
                }
                RealtimeFields(form: $app.feedForm.realtime, errors: errors, focus: $focus) { advance(from: $0) }
                // In the form rather than pinned below it, where it would
                // cover the fields at large text sizes.
                Section {
                    Button(action: submit) {
                        Text("Download and Build the Map", comment: "Feed form’s button: start setup with these links.")
                            .multilineTextAlignment(.center)
                            .frame(maxWidth: .infinity)
                    }
                    .primaryButton()
                    .listRowBackground(Color.clear)
                    .listRowInsets(EdgeInsets())
                }
            }
            .navigationTitle(Text("Your Agency’s Feeds", comment: "Feed form’s title."))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(action: app.showAgencies) {
                        Text("Cancel", comment: "Button: leave the feed form, or the list of agencies.")
                        .foregroundStyle(Color.primary)
                    }
                    .accessibilityIdentifier("feeds-cancel")
                }
            }
        }
    }

    /// Return in a field: the next one, or, after the last, the keyboard
    /// closes.
    private func advance(from field: FeedForm.Field) {
        let fields = app.feedForm.fields
        guard let index = fields.firstIndex(of: field), index + 1 < fields.count else {
            focus = nil
            return
        }
        focus = fields[index + 1]
    }

    /// Submits, or moves to the first field with a problem and says it.
    private func submit() {
        app.submitFeeds()
        guard let first = app.feedForm.fields.first(where: { errors[$0] != nil }), let message = errors[first] else { return }
        focus = first
        // High priority: VoiceOver reading the newly focused field would
        // otherwise cut the problem off.
        Announcement(message, priority: .high).post()
    }
}

/// An agency's real-time, as sections of a form: its links and their key,
/// or its name at Swiftly. In "Your Agency's Feeds" and Settings'
/// "Real-Time".
struct RealtimeFields: View {
    @Binding var form: RealtimeForm
    let errors: [FeedField: String]
    var focus: FocusState<FeedField?>.Binding
    /// Return in a field: on to the next.
    let advance: (FeedField) -> Void

    var body: some View {
        Section {
            Picker(selection: $form.source) {
                Text("Links", comment: "Feed form, a choice for “Real-time from”: the rider pastes the agency’s real-time links.")
                    .tag(RealtimeForm.Source.links)
                Text(verbatim: "Swiftly").tag(RealtimeForm.Source.swiftly)
            } label: {
                Text("Real-time from", comment: "Feed form: label of the choice between “Links” and “Swiftly” (a company that runs real-time for agencies).")
            }
            .accessibilityIdentifier("realtime-source")
            switch form.source {
            case .links:
                LinkField(Text("Trip Updates", comment: "Feed form field: the GTFS-realtime trip updates link."),
                          text: $form.tripUpdatesURL, prompt: "https://…/tripupdates.pb", error: errors[.tripUpdatesURL]) { advance(.tripUpdatesURL) }
                    .focused(focus, equals: .tripUpdatesURL)
                LinkField(Text("Service Alerts", comment: "Feed form field: the GTFS-realtime service alerts link (detours, closed stops)."),
                          text: $form.alertsURL, prompt: "https://…/alerts.pb", error: errors[.alertsURL]) { advance(.alertsURL) }
                    .focused(focus, equals: .alertsURL)
            case .swiftly:
                LinkField(Text("Agency name at Swiftly", comment: "Feed form field: the short name Swiftly uses for the agency in its links, such as “nctd”. Keep “Swiftly” as is."),
                          text: $form.swiftlyAgency, prompt: "nctd", error: errors[.swiftlyAgency], isURL: false) { advance(.swiftlyAgency) }
                    .focused(focus, equals: .swiftlyAgency)
                keyField
            }
        } header: {
            Text("Real-time (recommended)", comment: "Feed form section header.")
                .foregroundStyle(Color.secondaryText)
        } footer: {
            switch form.source {
            case .links:
                Text("Without real-time, OBA Pocket shows scheduled times only.",
                     comment: "Feed form. Keep “OBA Pocket” (the app’s name) as is.")
                    .foregroundStyle(Color.secondaryText)
            case .swiftly:
                Text("Swiftly runs real-time for many agencies. Its name for yours is in your agency’s Swiftly links, after “real-time/”.",
                     comment: "Feed form, under “Agency name at Swiftly”. Keep “Swiftly” and “real-time/” (part of a web link) as is.")
                    .foregroundStyle(Color.secondaryText)
            }
        }
        if form.source == .links {
            Section {
                keyField
                LinkField(Text("Key name", comment: "Feed form field: the name the agency gives its API key, such as “x-api-key”."),
                          text: $form.keyName, prompt: "x-api-key", error: errors[.keyName], isURL: false) { advance(.keyName) }
                    .focused(focus, equals: .keyName)
                Picker(selection: $form.keyPlacement) {
                    Text("As a header", comment: "Feed form, a choice for “Send the key”: in an HTTP header.")
                        .tag(KeyPlacement.header)
                    Text("In the link", comment: "Feed form, a choice for “Send the key”: added to the end of the link.")
                        .tag(KeyPlacement.query)
                } label: {
                    Text("Send the key", comment: "Feed form: label of the choice of how the API key is sent, “As a header” or “In the link”.")
                }
                .accessibilityIdentifier("key-placement")
            } header: {
                Text("API key (optional)", comment: "Feed form section header.")
                    .foregroundStyle(Color.secondaryText)
            } footer: {
                Text("If your agency’s real-time needs an API key, add it here. It’s sent only with real-time requests, never to the schedule’s link.",
                     comment: "Feed form, under the API key fields.")
                    .foregroundStyle(Color.secondaryText)
            }
        }
    }

    private var keyField: some View {
        LinkField(Text("Key", comment: "Feed form field: the API key itself."),
                  text: $form.key,
                  prompt: String(localized: "Your key", comment: "Placeholder in the API key field."),
                  error: errors[.key], isURL: false) { advance(.key) }
            .focused(focus, equals: .key)
    }
}

/// A labelled link (or key) field, with its problem below it.
struct LinkField: View {
    let label: Text
    @Binding var text: String
    let prompt: String
    let error: String?
    var isURL = true
    /// Return: on to the next field.
    var onReturn: () -> Void = {}

    init(_ label: Text, text: Binding<String>, prompt: String, error: String?, isURL: Bool = true, onReturn: @escaping () -> Void = {}) {
        self.label = label
        _text = text
        self.prompt = prompt
        self.error = error
        self.isURL = isURL
        self.onReturn = onReturn
    }

    private var singleLine: Binding<String> {
        Binding {
            text
        } set: { [$text, onReturn] newValue in
            if newValue.contains(where: \.isNewline) {
                $text.wrappedValue = newValue.filter { !$0.isNewline }
                onReturn()
            } else {
                $text.wrappedValue = newValue
            }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            label
                .font(.footnote)
                .foregroundStyle(Color.secondaryText)
                .accessibilityHidden(true)
            // Long links wrap rather than run off the edge.
            // Return (a newline in a wrapping field) mustn't end up inside a
            // link or key, where trimming wouldn't remove it: it moves on.
            TextField(text: singleLine, prompt: Text(verbatim: prompt), axis: .vertical) { label }
                .lineLimit(1...4)
                .keyboardType(isURL ? .URL : .default)
                .textContentType(isURL ? .URL : nil)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                // Links and keys read left to right in every language.
                .environment(\.layoutDirection, .leftToRight)
            if let error {
                Label {
                    Text(error)
                } icon: {
                    Image(systemName: "exclamationmark.circle.fill")
                        .accessibilityHidden(true)
                }
                .font(.footnote)
                .foregroundStyle(Color.statusEarly)
                // Read by VoiceOver right after the field, hints on or off.
            }
        }
        .padding(.vertical, 2)
    }
}
