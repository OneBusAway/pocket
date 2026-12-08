import Foundation
import OBAPocketCore
import Testing
@testable import OBAPocket

struct FeedFormTests {
    @Test func theScheduleLinkIsRequired() {
        let form = FeedForm()
        #expect(form.errors == [.staticURL: "Paste the link to your agency’s GTFS .zip file."])
        #expect(form.config == nil)
    }

    @Test func problemsAreInTheFormsLanguage() {
        var form = FeedForm(locale: Locale(identifier: "es"))
        #expect(form.errors == [.staticURL: "Pega el enlace al archivo GTFS .zip de tu agencia."])
        form.staticURL = "example.org"
        #expect(form.errors[.staticURL] == "Los enlaces empiezan con https:// o http://.")
    }

    @Test func linksMustBeWebAddresses() {
        var form = FeedForm()
        form.staticURL = "metro.example.org/gtfs.zip"
        form.realtime.tripUpdatesURL = "ftp://example.org/tu.pb"
        form.realtime.alertsURL = "alerts.pb"
        #expect(form.errors[.staticURL] == "Links start with https:// or http://.")
        #expect(form.errors[.tripUpdatesURL] == "Links start with https:// or http://.")
        #expect(form.errors[.alertsURL] == "Links start with https:// or http://.")
        #expect(form.config == nil)
    }

    @Test func aGoodFormMakesAConfig() {
        var form = FeedForm()
        form.staticURL = "  https://metro.example.org/gtfs.zip "
        form.realtime.tripUpdatesURL = "https://metro.example.org/tu.pb"
        #expect(form.errors.isEmpty)
        #expect(form.config == FeedConfig(
            staticUrl: "https://metro.example.org/gtfs.zip",
            tripUpdatesUrl: "https://metro.example.org/tu.pb",
            headers: []
        ))
    }

    @Test func theAlertsLinkIsOptional() {
        var form = FeedForm()
        form.staticURL = "https://metro.example.org/gtfs.zip"
        #expect(form.config?.alertsUrl == nil)
        form.realtime.alertsURL = " https://metro.example.org/alerts.pb "
        #expect(form.errors.isEmpty)
        #expect(form.config?.alertsUrl == "https://metro.example.org/alerts.pb")
    }

    @Test func anAPIKeyNeedsBothItsNameAndValue() {
        var form = FeedForm()
        form.staticURL = "https://metro.example.org/gtfs.zip"
        form.realtime.tripUpdatesURL = "https://metro.example.org/tu.pb"
        form.realtime.keyName = "x-api-key"
        #expect(form.errors == [.key: "Add the key, or clear its name."])
        form.realtime.key = " secret "
        #expect(form.errors.isEmpty)
        form.realtime.keyName = ""
        #expect(form.errors == [.keyName: "Add the key’s name, such as x-api-key."])
    }

    @Test func theKeyGoesWithRealTimeOnlyNeverTheSchedule() {
        var form = FeedForm()
        form.staticURL = "https://metro.example.org/gtfs.zip"
        form.realtime.tripUpdatesURL = "https://metro.example.org/tu.pb"
        form.realtime.keyName = " x-api-key "
        form.realtime.key = " secret\n"
        #expect(form.config == FeedConfig(
            staticUrl: "https://metro.example.org/gtfs.zip",
            tripUpdatesUrl: "https://metro.example.org/tu.pb",
            headers: [],
            realtimeKey: FeedKey(placement: .header, name: "x-api-key", value: "secret")
        ))
        form.realtime.keyPlacement = .query
        #expect(form.config?.realtimeKey == FeedKey(placement: .query, name: "x-api-key", value: "secret"))
        #expect(form.config?.headers == [])
    }

    @Test func aKeyNeedsARealTimeLinkToGoTo() {
        var form = FeedForm()
        form.staticURL = "https://metro.example.org/gtfs.zip"
        form.realtime.keyName = "x-api-key"
        form.realtime.key = "secret"
        #expect(form.errors == [.tripUpdatesURL: "Add a real-time link for this key, or clear the key."])
        #expect(form.config == nil)
        // Service Alerts alone will do.
        form.realtime.alertsURL = "https://metro.example.org/alerts.pb"
        #expect(form.errors.isEmpty)
        #expect(form.config?.realtimeKey?.value == "secret")
    }

    @Test func swiftlyNeedsOnlyTheAgencysNameAndAKey() {
        var form = FeedForm()
        form.staticURL = "https://metro.example.org/gtfs.zip"
        form.realtime.source = .swiftly
        // Left over from Links: not used.
        form.realtime.tripUpdatesURL = "not a link"
        form.realtime.keyName = "x-api-key"
        form.realtime.swiftlyAgency = " nctd "
        form.realtime.key = " k3y "
        #expect(form.errors.isEmpty)
        #expect(form.config == FeedConfig(
            staticUrl: "https://metro.example.org/gtfs.zip",
            tripUpdatesUrl: "https://api.goswift.ly/real-time/nctd/gtfs-rt-trip-updates",
            headers: [],
            alertsUrl: "https://api.goswift.ly/real-time/nctd/gtfs-rt-alerts/v2",
            realtimeKey: FeedKey(placement: .header, name: "Authorization", value: "k3y")
        ))
    }

    @Test func swiftlyNeedsBothOrNeither() {
        var form = FeedForm()
        form.staticURL = "https://metro.example.org/gtfs.zip"
        form.realtime.source = .swiftly
        // Neither: the schedule alone.
        #expect(form.config == FeedConfig(staticUrl: "https://metro.example.org/gtfs.zip", tripUpdatesUrl: nil, headers: []))
        form.realtime.swiftlyAgency = "nctd"
        #expect(form.errors == [.key: "Add your Swiftly key."])
        form.realtime.swiftlyAgency = " "
        form.realtime.key = "k3y"
        #expect(form.errors == [.swiftlyAgency: "Add your agency’s name at Swiftly."])
        #expect(form.config == nil)
    }

    @Test func theFieldsShowingFollowTheSource() {
        var form = FeedForm()
        #expect(form.fields == [.staticURL, .tripUpdatesURL, .alertsURL, .key, .keyName])
        form.realtime.source = .swiftly
        #expect(form.fields == [.staticURL, .swiftlyAgency, .key])
    }

    @Test func realTimeProblemsAreInTheFormsLanguage() {
        var form = FeedForm(locale: Locale(identifier: "es"))
        form.realtime.key = "secret"
        form.realtime.keyName = "x-api-key"
        #expect(form.errors[.tripUpdatesURL] == "Agrega un enlace de tiempo real para esta clave o borra la clave.")
    }

    @Test func savedLinksAndKeyFillTheForm() {
        let config = FeedConfig(
            staticUrl: "https://metro.example.org/gtfs.zip",
            tripUpdatesUrl: "https://metro.example.org/tu.pb",
            headers: [Header(name: "old", value: "one")],
            alertsUrl: "https://metro.example.org/alerts.pb",
            realtimeKey: FeedKey(placement: .query, name: "api_key", value: "secret")
        )
        let form = RealtimeForm(config: config)
        #expect(form.source == .links)
        #expect(form.tripUpdatesURL == "https://metro.example.org/tu.pb")
        #expect(form.alertsURL == "https://metro.example.org/alerts.pb")
        #expect(form.keyName == "api_key")
        #expect(form.key == "secret")
        #expect(form.keyPlacement == .query)
        // Saved again unchanged, it's the same real-time.
        #expect(form.feeds == RealtimeFeeds(tripUpdatesUrl: config.tripUpdatesUrl, alertsUrl: config.alertsUrl, key: config.realtimeKey))
        #expect(RealtimeForm(config: seattlePreset()).key.isEmpty)
    }

    @Test func savedSwiftlyLinksShowAsSwiftly() {
        let schedule = FeedConfig(staticUrl: "https://metro.example.org/gtfs.zip", tripUpdatesUrl: nil, headers: [])
        let swiftly = swiftlyRealtime(agencyId: "nctd", key: "k3y")
        let form = RealtimeForm(config: configWithRealtime(config: schedule, feeds: swiftly))
        #expect(form.source == .swiftly)
        #expect(form.swiftlyAgency == "nctd")
        #expect(form.key == "k3y")
        #expect(form.feeds == swiftly)

        // Swiftly's times with another server's alerts: kept as links, or
        // saving would swap the alerts.
        var mixed = swiftly
        mixed.alertsUrl = "https://alerts.example.org/alerts.pb"
        let links = RealtimeForm(config: configWithRealtime(config: schedule, feeds: mixed))
        #expect(links.source == .links)
        #expect(links.feeds == mixed)
    }

    @Test func plainHTTPIsAllowed() {
        var form = FeedForm()
        form.staticURL = "http://metro.example.org/gtfs.zip"
        #expect(form.errors.isEmpty)
    }
}
