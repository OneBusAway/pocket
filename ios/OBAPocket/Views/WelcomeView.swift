import OBAPocketCore
import SwiftUI

/// The first screen: try Seattle, or find your agency.
struct WelcomeView: View {
    let app: AppModel
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        ScrollingScreen {
            VStack(alignment: .leading, spacing: 0) {
                AppIconTile()
                    .padding(.bottom, 20)
                Text(verbatim: "OneBusAway Pocket")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(Color.accentColor)
                Text("Where’s my bus?\nStraight from the source.", comment: "Welcome screen headline, on two lines.")
                    .font(.largeTitle.bold())
                    .padding(.top, 4)
                    .accessibilityAddTraits(.isHeader)
                Text("Every stop in your city on a map, with real-time arrivals read directly from your transit agency’s public feeds. No account. No server.",
                     comment: "Welcome screen: what the app does.")
                    .font(.body)
                    .foregroundStyle(Color.secondaryText)
                    .padding(.top, 16)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 24)
            .padding(.top, 48)
        } actions: {
            VStack(spacing: 12) {
                Button(action: app.trySeattle) {
                    VStack(spacing: 2) {
                        Text("Try It with Seattle", comment: "Welcome button: set up the app with Seattle’s buses.")
                            .font(.headline)
                        Text("King County Metro, set up for you", comment: "Under “Try It with Seattle”. Use the usual name for King County Metro in your language, if it has one.")
                            .font(.footnote)
                            .opacity(0.9)
                    }
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 4)
                }
                .primaryButton()
                .accessibilityIdentifier("try-seattle")

                Button(action: app.showAgencies) {
                    Text("Find My Agency", comment: "Welcome button: pick your transit agency from a list.")
                        .frame(maxWidth: .infinity)
                }
                .secondaryButton()
                .accessibilityIdentifier("find-agency")

                // Side by side, or stacked when the text is large.
                let layout = typeSize >= .xLarge
                    ? AnyLayout(VStackLayout(spacing: 0))
                    : AnyLayout(HStackLayout(spacing: 4))
                layout { alreadyHave }
                .font(.footnote)
                .multilineTextAlignment(.center)
                .padding(.top, 6)
            }
            .padding(.horizontal, 24)
            .padding(.bottom, 16)
            .background(.background)
        }
    }

    @ViewBuilder private var alreadyHave: some View {
        Text("Already have OneBusAway where you live?", comment: "Welcome screen, before the “It does more.” link.")
            .foregroundStyle(Color.secondaryText)
            .fixedSize(horizontal: false, vertical: true)
        Button {
            app.showsWantMore = true
        } label: {
            Text("It does more.", comment: "Welcome screen link to what the full OneBusAway app adds.")
                .fontWeight(.semibold)
                .frame(minHeight: 44)
        }
        .accessibilityHint(Text("Shows what the full OneBusAway adds", comment: "VoiceOver hint for “It does more.”"))
        .accessibilityIdentifier("want-more")
    }
}

/// "Find Your Agency": pick from the list of agencies' public feeds that
/// comes with the app, or go on to paste links.
struct FindAgencyView: View {
    let app: AppModel
    @State private var query = ""
    @Environment(\.locale) private var locale

    var body: some View {
        let agencies = app.agencies(matching: query)
        NavigationStack {
            List {
                Section {
                    ForEach(agencies, id: \.id) { agency in
                        Button {
                            app.choose(agency)
                        } label: {
                            AgencyRow(agency: agency, locale: locale)
                        }
                        .accessibilityIdentifier("agency-\(agency.id)")
                    }
                } footer: {
                    if agencies.isEmpty {
                        Text("No agency matches “\(query.trimmingCharacters(in: .whitespaces))”.", comment: "Find Your Agency: the search found nothing. %@ is what the rider typed.")
                            .foregroundStyle(Color.secondaryText)
                    }
                }
                Section {
                    Button(action: app.showFeedForm) {
                        Text("Enter Links Yourself", comment: "Find Your Agency button: go on to paste an agency’s GTFS links.")
                    }
                    .accessibilityIdentifier("enter-links")
                } header: {
                    Text("Don’t see yours?", comment: "Find Your Agency section header, above “Enter Links Yourself”.")
                        .foregroundStyle(Color.secondaryText)
                } footer: {
                    Text("This list comes from the Mobility Database, a public catalog of transit feeds. Agencies that ask for an API key aren’t in it.",
                         comment: "Find Your Agency, under “Enter Links Yourself”. Keep “Mobility Database” as is.")
                        .foregroundStyle(Color.secondaryText)
                }
            }
            .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always),
                        prompt: Text("Agency or city", comment: "Find Your Agency: the search field’s placeholder."))
            .autocorrectionDisabled()
            .navigationTitle(Text("Find Your Agency", comment: "Title of the screen for picking a transit agency."))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(action: app.backToWelcome) {
                        Text("Cancel", comment: "Button: leave the feed form, or the list of agencies.")
                            .foregroundStyle(Color.primary)
                    }
                    .accessibilityIdentifier("agencies-cancel")
                }
            }
        }
    }
}

/// An agency, where it is, and whether it only has a schedule.
private struct AgencyRow: View {
    let agency: CatalogFeed
    let locale: Locale

    /// "Boston, Massachusetts, United States".
    private var place: String {
        [agency.place, locale.localizedString(forRegionCode: agency.country) ?? agency.country]
            .filter { !$0.isEmpty }
            // Not a sentence's list ("…, and Egypt"): an address's.
            .joined(separator: ", ")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: agency.name)
                .font(.body)
                .foregroundStyle(Color.primary)
            Text(verbatim: place)
                .font(.footnote)
                .foregroundStyle(Color.secondaryText)
            if !agency.hasRealtime {
                Text("Schedule only", comment: "Find Your Agency: this agency has no real-time arrivals, only scheduled times.")
                    .font(.footnote)
                    .foregroundStyle(Color.secondaryText)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}
