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
        form.tripUpdatesURL = "ftp://example.org/tu.pb"
        form.alertsURL = "alerts.pb"
        #expect(form.errors[.staticURL] == "Links start with https:// or http://.")
        #expect(form.errors[.tripUpdatesURL] == "Links start with https:// or http://.")
        #expect(form.errors[.alertsURL] == "Links start with https:// or http://.")
        #expect(form.config == nil)
    }

    @Test func aGoodFormMakesAConfig() {
        var form = FeedForm()
        form.staticURL = "  https://metro.example.org/gtfs.zip "
        form.tripUpdatesURL = "https://metro.example.org/tu.pb"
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
        form.alertsURL = " https://metro.example.org/alerts.pb "
        #expect(form.errors.isEmpty)
        #expect(form.config?.alertsUrl == "https://metro.example.org/alerts.pb")
    }

    @Test func anAPIKeyNeedsBothItsNameAndValue() {
        var form = FeedForm()
        form.staticURL = "https://metro.example.org/gtfs.zip"
        form.headerName = "x-api-key"
        #expect(form.errors[.headerValue] == "Add the key, or clear its name.")
        form.headerValue = "secret"
        #expect(form.errors.isEmpty)
        #expect(form.config?.headers == [Header(name: "x-api-key", value: "secret")])
        form.headerName = ""
        #expect(form.errors[.headerName] == "Add the key’s name, such as x-api-key.")
    }

    @Test func plainHTTPIsAllowed() {
        var form = FeedForm()
        form.staticURL = "http://metro.example.org/gtfs.zip"
        #expect(form.errors.isEmpty)
    }
}
