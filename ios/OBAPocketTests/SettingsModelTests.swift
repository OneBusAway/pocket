import Foundation
import OBAPocketCore
import Synchronization
import Testing
@testable import OBAPocket

@MainActor
struct SettingsModelTests {
    let service = FakePocketService(setUp: true)

    func settings() -> SettingsModel {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = seattle
        return SettingsModel(service: service, now: { Date(unixTime: evening) }, locale: us, calendar: calendar)
    }

    @Test func showsTheFeed() async {
        let settings = settings()
        await settings.load()
        #expect(settings.agencyName == "King County Metro")
        #expect(settings.realtimeLine == "Real-time working · fetched 12 seconds ago")
        let updated = ArrivalFormatter(timeZone: seattle, locale: us).time(evening - 3600)
        #expect(settings.scheduleLine == "Updated today, \(updated)")
        #expect(settings.storage == "51.3 MB")
    }

    @Test func realtimeLines() async {
        let settings = settings()
        service.state.withLock { $0.feedStatus.lastRealtime = RealtimeCheck(checkedAt: evening - 120, status: .unavailable(reason: .serverError(status: 503))) }
        await settings.load()
        // Two sentences: the problem is one already.
        #expect(settings.realtimeLine == "The server answered with an error (HTTP 503). Check the link and try again. Checked 2 minutes ago.")
        service.state.withLock { $0.feedStatus.lastRealtime = RealtimeCheck(checkedAt: evening, status: .notConfigured) }
        await settings.load()
        #expect(settings.realtimeLine == "No real-time: times come from the schedule")
        service.state.withLock { $0.feedStatus.lastRealtime = nil }
        await settings.load()
        #expect(settings.realtimeLine == "Real-time not checked yet")
    }

    @Test func theFetchTimeKeepsCountingWhileSettingsIsOpen() async {
        var clock = Date(unixTime: evening)
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = seattle
        let settings = SettingsModel(service: service, now: { clock }, locale: us, calendar: calendar)
        await settings.load()
        #expect(settings.realtimeLine == "Real-time working · fetched 12 seconds ago")
        clock += 60
        #expect(settings.realtimeLine == "Real-time working · fetched 1 minute ago")
    }

    @Test func aFetchThisMomentIsJustNow() async {
        let settings = settings()
        // Even a moment ahead of the phone's clock.
        service.state.withLock { $0.feedStatus.lastRealtime = RealtimeCheck(checkedAt: evening + 1, status: .available) }
        await settings.load()
        #expect(settings.realtimeLine == "Real-time working · fetched just now")
    }

    @Test func olderSchedulesShowTheirDate() async {
        service.state.withLock { $0.feedStatus.importedAt = evening - 86_400 }
        let settings = settings()
        await settings.load()
        #expect(settings.scheduleLine.hasPrefix("Updated yesterday, "))
        service.state.withLock { $0.feedStatus.importedAt = evening - 10 * 86_400 }
        await settings.load()
        #expect(settings.scheduleLine.hasPrefix("Updated Nov 21"))
    }

    @Test func agencyWithoutANameFallsBackToTheFeedsHost() async {
        service.state.withLock { $0.feedStatus.agencyName = nil }
        let settings = settings()
        await settings.load()
        #expect(settings.agencyName == "metro.kingcounty.gov")
    }

    @Test func updateNowRunsSetupWithTheSavedLinksAndShowsProgress() async {
        service.state.withLock { $0.savedConfig = seattlePreset() }
        let settings = settings()
        await settings.load()
        await settings.updateNow()
        #expect(service.state.withLock { $0.setupConfigs } == [seattlePreset()])
        #expect(settings.updateStatus == nil)
        #expect(!settings.isUpdating)
    }

    // MARK: Real-Time

    static let schedule = FeedConfig(staticUrl: "https://metro.example.org/gtfs.zip", tripUpdatesUrl: nil, headers: [])
    static let keyedLinks = RealtimeFeeds(
        tripUpdatesUrl: "https://metro.example.org/tu.pb", alertsUrl: "https://metro.example.org/alerts.pb",
        key: FeedKey(placement: .query, name: "api_key", value: "secret")
    )

    /// Settings loaded on an agency with these feeds saved.
    func settings(saved config: FeedConfig, checked: RealtimeStatus) async -> SettingsModel {
        service.state.withLock {
            $0.savedConfig = config
            $0.feedStatus.config = config
            $0.feedStatus.lastRealtime = RealtimeCheck(checkedAt: evening - 12, status: checked)
        }
        let settings = settings()
        await settings.load()
        return settings
    }

    @Test func theButtonAddsRealTimeOrChangesIt() async {
        let settings = settings()
        // Nothing to change until the feed shows.
        #expect(!settings.canEditRealtime)
        await settings.load()
        #expect(settings.canEditRealtime)
        #expect(!settings.addsRealtime)
        service.state.withLock { $0.feedStatus.lastRealtime = RealtimeCheck(checkedAt: evening, status: .notConfigured) }
        await settings.load()
        #expect(settings.addsRealtime)
        // Not working is still there to change.
        service.state.withLock { $0.feedStatus.lastRealtime = RealtimeCheck(checkedAt: evening, status: .unavailable(reason: .offline)) }
        await settings.load()
        #expect(!settings.addsRealtime)
    }

    @Test func realTimeOpensOnTheSavedLinksAndKey() async throws {
        let settings = await settings(saved: configWithRealtime(config: Self.schedule, feeds: Self.keyedLinks), checked: .available)
        await settings.editRealtime()
        let edit = try #require(settings.realtimeEdit)
        #expect(edit.form.source == .links)
        #expect(edit.form.tripUpdatesURL == "https://metro.example.org/tu.pb")
        #expect(edit.form.alertsURL == "https://metro.example.org/alerts.pb")
        #expect(edit.form.keyName == "api_key")
        #expect(edit.form.keyPlacement == .query)
        #expect(edit.form.key == "secret")
        // Not in the list that comes with the app: nowhere to send for a key.
        #expect(edit.infoURL == nil)
        #expect(edit.problem == nil)
    }

    @Test func realTimeOpensOnSwiftlyForSwiftlysLinks() async throws {
        let swiftly = swiftlyRealtime(agencyId: "nctd", key: "k3y")
        let settings = await settings(saved: configWithRealtime(config: Self.schedule, feeds: swiftly), checked: .available)
        await settings.editRealtime()
        let edit = try #require(settings.realtimeEdit)
        #expect(edit.form.source == .swiftly)
        #expect(edit.form.swiftlyAgency == "nctd")
        #expect(edit.form.key == "k3y")
    }

    @Test func anAgencyFromTheListWithoutItsKeyOpensReadyForOne() async throws {
        let agency = try #require(findFeeds(query: "abq ride albuquerque", country: nil, limit: 1).first)
        let keyed = try #require(agency.keyedRealtime)
        let settings = await settings(saved: agency.config, checked: .notConfigured)
        #expect(settings.addsRealtime)
        await settings.editRealtime()
        let edit = try #require(settings.realtimeEdit)
        #expect(edit.form.source == .links)
        #expect(edit.form.tripUpdatesURL == keyed.tripUpdatesUrl)
        #expect(edit.form.keyName == keyed.name)
        #expect(edit.form.keyPlacement == keyed.placement)
        #expect(edit.form.key.isEmpty)
        #expect(edit.infoURL?.absoluteString == keyed.infoUrl)

        // Only the key is missing: Save says so, and saves nothing.
        await settings.saveRealtime()
        #expect(edit.errors == [.key: "Add the key, or clear its name."])
        #expect(service.state.withLock { $0.realtimeFeeds }.isEmpty)
        edit.form.key = " s3cr3t "
        await settings.saveRealtime()
        #expect(service.state.withLock { $0.realtimeFeeds } == [keyedFeeds(keyed: keyed, key: "s3cr3t")])
        #expect(settings.realtimeEdit == nil)
    }

    @Test func savingRealTimeThatWorksClosesAndShowsItEverywhere() async throws {
        let settings = await settings(saved: Self.schedule, checked: .notConfigured)
        #expect(settings.realtimeLine == "No real-time: times come from the schedule")
        let reloads = Mutex(0)
        settings.onUpdated = { reloads.withLock { $0 += 1 } }
        await settings.editRealtime()
        let edit = try #require(settings.realtimeEdit)
        #expect(edit.form == RealtimeForm(locale: us))
        edit.form.tripUpdatesURL = "https://metro.example.org/tu.pb"
        edit.form.keyName = "x-api-key"
        edit.form.key = "secret"
        await settings.saveRealtime()
        #expect(service.state.withLock { $0.realtimeFeeds } == [RealtimeFeeds(
            tripUpdatesUrl: "https://metro.example.org/tu.pb", alertsUrl: nil,
            key: FeedKey(placement: .header, name: "x-api-key", value: "secret")
        )])
        // The schedule isn't downloaded again.
        #expect(service.state.withLock { $0.setupConfigs }.isEmpty)
        #expect(settings.realtimeEdit == nil)
        #expect(!edit.isSaving)
        #expect(settings.realtimeLine == "Real-time working · fetched just now")
        #expect(settings.announcement?.text == "Real-time working · fetched just now")
        #expect(!settings.addsRealtime)
        #expect(reloads.withLock { $0 } == 1)
    }

    @Test func clearingRealTimeGoesBackToTheSchedule() async throws {
        let settings = await settings(saved: configWithRealtime(config: Self.schedule, feeds: Self.keyedLinks), checked: .available)
        await settings.editRealtime()
        let edit = try #require(settings.realtimeEdit)
        edit.form.tripUpdatesURL = ""
        edit.form.alertsURL = ""
        edit.form.keyName = ""
        edit.form.key = ""
        await settings.saveRealtime()
        #expect(service.state.withLock { $0.realtimeFeeds } == [RealtimeFeeds(tripUpdatesUrl: nil, alertsUrl: nil, key: nil)])
        #expect(settings.realtimeEdit == nil)
        #expect(settings.realtimeLine == "No real-time: times come from the schedule")
        #expect(settings.addsRealtime)
    }

    @Test func aKeyTheServerRefusesStaysOpenAndSaysSo() async throws {
        let settings = await settings(saved: Self.schedule, checked: .notConfigured)
        let reloads = Mutex(0)
        settings.onUpdated = { reloads.withLock { $0 += 1 } }
        await settings.editRealtime()
        let edit = try #require(settings.realtimeEdit)
        edit.form.source = .swiftly
        edit.form.swiftlyAgency = "nctd"
        edit.form.key = "wrong"
        for status: UInt16 in [401, 403] {
            service.state.withLock { $0.realtimeCheck = .unavailable(reason: .serverError(status: status)) }
            await settings.saveRealtime()
            #expect(settings.realtimeEdit === edit)
            #expect(edit.problem == "The server didn’t accept this key. Check it and try again.")
            #expect(edit.problemAnnouncement?.text == edit.problem)
            #expect(edit.problemAnnouncement?.priority == .high)
            #expect(!edit.isSaving)
        }
        // Saved even so, to correct: Settings and the map show it.
        #expect(service.state.withLock { $0.realtimeFeeds }.count == 2)
        #expect(settings.realtimeLine.hasPrefix("The server answered with an error (HTTP 403)."))
        #expect(reloads.withLock { $0 } == 2)

        // Any other trouble, in the usual words.
        service.state.withLock { $0.realtimeCheck = .unavailable(reason: .serverError(status: 503)) }
        await settings.saveRealtime()
        #expect(edit.problem == "The server answered with an error (HTTP 503). Check the link and try again.")
        service.state.withLock { $0.realtimeCheck = .unavailable(reason: .offline) }
        await settings.saveRealtime()
        #expect(edit.problem == "Couldn’t connect. Check your internet connection and try again.")

        // Corrected: it closes.
        service.state.withLock { $0.realtimeCheck = .available }
        await settings.saveRealtime()
        #expect(settings.realtimeEdit == nil)
    }

    @Test func aRefusalWithNoKeyGivenIsTheServersError() async throws {
        let settings = await settings(saved: Self.schedule, checked: .notConfigured)
        await settings.editRealtime()
        let edit = try #require(settings.realtimeEdit)
        edit.form.tripUpdatesURL = "https://metro.example.org/tu.pb"
        service.state.withLock { $0.realtimeCheck = .unavailable(reason: .serverError(status: 401)) }
        await settings.saveRealtime()
        #expect(edit.problem == "The server answered with an error (HTTP 401). Check the link and try again.")
    }

    @Test func realTimeThatCantBeSavedSaysWhy() async throws {
        let settings = await settings(saved: Self.schedule, checked: .notConfigured)
        let reloads = Mutex(0)
        settings.onUpdated = { reloads.withLock { $0 += 1 } }
        await settings.editRealtime()
        let edit = try #require(settings.realtimeEdit)
        edit.form.tripUpdatesURL = "https://metro.example.org/tu.pb"
        edit.form.keyName = "bad name"
        edit.form.key = "secret"
        service.state.withLock { $0.realtimeFailure = .InvalidHeader(name: "bad name") }
        await settings.saveRealtime()
        #expect(settings.realtimeEdit === edit)
        #expect(edit.problem == "The header “bad name” can’t be sent. Check its name and value for spaces or line breaks.")
        #expect(edit.problemAnnouncement?.priority == .high)
        #expect(!edit.isSaving)
        // Nothing changed.
        #expect(settings.realtimeLine == "No real-time: times come from the schedule")
        #expect(reloads.withLock { $0 } == 0)
    }

    @Test func aFormWithProblemsIsntSaved() async throws {
        let settings = await settings(saved: Self.schedule, checked: .notConfigured)
        await settings.editRealtime()
        let edit = try #require(settings.realtimeEdit)
        #expect(edit.errors.isEmpty)
        edit.form.tripUpdatesURL = "tu.pb"
        // Not shown until Save.
        #expect(edit.errors.isEmpty)
        await settings.saveRealtime()
        #expect(edit.errors == [.tripUpdatesURL: "Links start with https:// or http://."])
        #expect(service.state.withLock { $0.realtimeFeeds }.isEmpty)
        #expect(settings.realtimeEdit === edit)
    }

    @Test func realTimeAndUpdateNowDontRunTogether() async throws {
        let settings = await settings(saved: Self.schedule, checked: .notConfigured)
        // While Update Now downloads: Real-Time doesn't open.
        service.setupScript.withLock {
            $0 = { [settings] _, _ in
                await settings.editRealtime()
                return FakePocketService.status()
            }
        }
        await settings.updateNow()
        #expect(settings.realtimeEdit == nil)
        #expect(service.state.withLock { $0.setupConfigs }.count == 1)
    }

    @Test func updateProgressReadsLikeTheSetupSteps() {
        let setup = SetupModel(config: seattlePreset(), service: service, locale: us)
        #expect(setup.statusLine == "Starting…")
        setup.apply(.downloading(bytes: 4_200_000, totalBytes: 10_800_000))
        #expect(setup.statusLine == "Downloading the schedule · 4.2 MB of 10.8 MB")
        setup.apply(.building(fraction: 0.4))
        #expect(setup.statusLine == "Building the stop map · 40%")
    }

    @Test func aFailedUpdateSaysWhy() async {
        service.state.withLock { $0.savedConfig = seattlePreset() }
        service.setupScript.withLock { $0 = { _, _ in throw PocketError.Offline(detail: "Couldn't connect.") } }
        let settings = settings()
        await settings.updateNow()
        #expect(settings.updateStatus == "Couldn’t connect. Check your internet connection and try again.")
    }

    @Test func aReloadThatFailsLikeTheUpdateIsntSaidTwice() async {
        service.state.withLock { $0.savedConfig = seattlePreset() }
        service.setupScript.withLock { [service] in
            $0 = { _, _ in
                service.state.withLock { $0.failure = .Offline(detail: "down") }
                throw PocketError.Offline(detail: "down")
            }
        }
        let settings = settings()
        await settings.updateNow()
        #expect(settings.announcement?.text == "Couldn’t connect. Check your internet connection and try again.")
        #expect(settings.problem == settings.updateFailure)
        #expect(settings.problemAnnouncement == nil)
    }

    @Test func aReloadThatFailsAfterTheMapIsReadyDoesntCutItOff() async {
        service.state.withLock { $0.savedConfig = seattlePreset() }
        let settings = settings()
        settings.onUpdated = { [service] in service.state.withLock { $0.failure = .Offline(detail: "down") } }
        await settings.updateNow()
        #expect(settings.announcement?.text == "Your map is ready.")
        #expect(settings.problemAnnouncement?.priority == .low)
    }
}
