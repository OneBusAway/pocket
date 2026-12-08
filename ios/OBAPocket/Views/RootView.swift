import SwiftUI

/// Shows the screen the app model is on.
struct RootView: View {
    @Bindable var app: AppModel

    var body: some View {
        Group {
            switch app.screen {
            case .launching:
                ProgressView()
                    .accessibilityLabel(Text("Loading", comment: "VoiceOver: the app is starting."))
            case .welcome:
                WelcomeView(app: app)
            case .agencies:
                FindAgencyView(app: app)
            case let .agencyKey(agency):
                AgencyKeyView(app: app, agency: agency)
            case .feeds:
                FeedFormView(app: app)
            case .building:
                if let setup = app.setup {
                    BuildingView(setup: setup, app: app)
                }
            case .map:
                if let map = app.map {
                    MapScreen(app: app, map: map)
                }
            }
        }
        .sheet(isPresented: $app.showsWantMore) {
            WantMoreView(isSeattle: app.isSeattle)
        }
    }
}
