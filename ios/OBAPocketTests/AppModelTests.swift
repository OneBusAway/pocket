import Foundation
import OBAPocketCore
import Synchronization
import Testing
@testable import OBAPocket

@MainActor
struct AppModelTests {
    let service = FakePocketService(stops: [pike, fourth])
    let saved = SavedStops(defaults: .ephemeral())

    func app() -> AppModel {
        AppModel(service: service, savedStops: saved, sleep: noSleep, now: { Date(unixTime: evening) }, locale: us)
    }

    // MARK: Keeping the schedule current

    func appOnTheMap(importedDaysAgo days: Int64, lastServiceDate: Int64? = 20270301) async -> AppModel {
        service.state.withLock {
            $0.setUp = true
            $0.savedConfig = seattlePreset()
            $0.feedStatus.importedAt = evening - days * 86_400
            $0.feedStatus.lastServiceDate = lastServiceDate
        }
        let app = app()
        await app.start()
        return app
    }

    @Test func aWeekOldScheduleUpdatesByItselfAtMostHourly() async {
        let app = await appOnTheMap(importedDaysAgo: 8)
        await app.updateScheduleIfOld()
        #expect(service.state.withLock { $0.setupConfigs } == [seattlePreset()])
        // Still old (the fake doesn't change it): not again within the hour.
        await app.updateScheduleIfOld()
        #expect(service.state.withLock { $0.setupConfigs.count } == 1)
    }

    @Test func theHourlyWaitOutlastsARelaunch() async {
        let defaults = UserDefaults.ephemeral()
        service.state.withLock {
            $0.setUp = true
            $0.savedConfig = seattlePreset()
            $0.feedStatus.importedAt = evening - 8 * 86_400
        }
        for _ in 0..<2 {
            let app = AppModel(service: service, savedStops: saved, sleep: noSleep, now: { Date(unixTime: evening) }, locale: us, updateDefaults: defaults)
            await app.start()
            await app.updateScheduleIfOld()
        }
        #expect(service.state.withLock { $0.setupConfigs.count } == 1)
    }

    @Test func aFreshScheduleIsLeftAlone() async {
        let app = await appOnTheMap(importedDaysAgo: 1)
        await app.updateScheduleIfOld()
        #expect(service.state.withLock { $0.setupConfigs }.isEmpty)
        #expect(app.map?.scheduleNote == nil)
    }

    @Test func settingsShowsTheUpdateItStartedByItself() async {
        let app = await appOnTheMap(importedDaysAgo: 8)
        let gate = AsyncStream<Void>.makeStream()
        service.setupScript.withLock { $0 = { _, _ in
            for await _ in gate.stream { break }
            return FakePocketService.status()
        } }
        let update = Task { await app.updateScheduleIfOld() }
        while service.state.withLock({ $0.setupConfigs.isEmpty }) { await Task.yield() }
        app.openSettings()
        #expect(app.settings?.isUpdating == true)
        gate.continuation.yield()
        await update.value
    }

    @Test func aScheduleThatRanOutSaysSoUntilItsUpdated() async {
        let app = await appOnTheMap(importedDaysAgo: 1, lastServiceDate: 20261130)
        #expect(app.map?.scheduleNote == "This schedule ran out on Nov 30, so times may be wrong. Update it in Settings.")
        service.setupScript.withLock { $0 = { [service] _, _ in
            service.state.withLock { $0.feedStatus.lastServiceDate = 20270301 }
            return FakePocketService.status()
        } }
        await app.updateScheduleIfOld()
        #expect(service.state.withLock { $0.setupConfigs.count } == 1)
        #expect(app.map?.scheduleNote == nil)
    }

    @Test func aNewInstallStartsOnWelcome() async {
        let app = app()
        #expect(app.screen == .launching)
        await app.start()
        #expect(app.screen == .welcome)
    }

    @Test func aSetUpAppOpensOnTheMap() async {
        service.state.withLock { $0.setUp = true }
        let app = app()
        await app.start()
        #expect(app.screen == .map)
        #expect(app.map != nil)
        #expect(app.formatter.timeZone.identifier == "America/Los_Angeles")
    }

    @Test func tryingSeattleBuildsTheMap() async {
        let app = app()
        await app.start()
        app.trySeattle()
        #expect(app.screen == .building)
        #expect(app.setup?.config == seattlePreset())
        await app.setupTask?.value
        #expect(app.setup?.phase == .finished)
        await app.showMap()
        #expect(app.screen == .map)
        #expect(app.setup == nil)
    }

    @Test func anAgencyFromTheListSetsTheAppUpWithItsFeeds() async throws {
        service.setupScript.withLock {
            $0 = { [service] _, _ in
                while service.cancels == 0 { await Task.yield() }
                throw PocketError.Canceled
            }
        }
        let app = AppModel(service: service, savedStops: saved, sleep: noSleep, now: { Date(unixTime: evening) }, locale: Locale(identifier: "en_CA"))
        await app.start()
        app.showAgencies()
        #expect(app.screen == .agencies)
        // The list that comes with the app: the phone's country first.
        #expect(app.agencies(matching: "").first?.country == "CA")
        #expect(app.agencies(matching: "zzzz no such agency").isEmpty)
        let agency = try #require(app.agencies(matching: "king county metro seattle").first)
        #expect(agency.hasRealtime)
        app.choose(agency)
        #expect(app.screen == .building)
        #expect(app.setup?.config == agency.config)
        // Cancel goes back to the list.
        app.cancelSetup()
        #expect(app.screen == .agencies)
        await app.setupTask?.value
    }

    /// Setup that waits to be canceled.
    private func setupWaitsForCancel() {
        service.setupScript.withLock {
            $0 = { [service] _, _ in
                while service.cancels == 0 { await Task.yield() }
                throw PocketError.Canceled
            }
        }
    }

    @Test func anAgencyWhoseRealTimeNeedsAKeyAsksForIt() async throws {
        setupWaitsForCancel()
        let app = app()
        await app.start()
        app.showAgencies()
        let agency = try #require(app.agencies(matching: "abq ride albuquerque").first)
        let keyed = try #require(agency.keyedRealtime)
        #expect(!agency.hasRealtime)
        app.choose(agency)
        // Nothing starts until the rider says which way to go.
        #expect(app.screen == .agencyKey(agency))
        #expect(app.setup == nil)

        // The big button needs a key.
        app.agencyKey = "  "
        app.useAgencyKey()
        #expect(app.screen == .agencyKey(agency))
        #expect(app.agencyKeyError == "Paste your key, or use scheduled times only.")

        app.agencyKey = " s3cr3t "
        app.useAgencyKey()
        #expect(app.agencyKeyError == nil)
        #expect(app.screen == .building)
        let config = try #require(app.setup?.config)
        #expect(config.staticUrl == agency.config.staticUrl)
        #expect(config.tripUpdatesUrl == keyed.tripUpdatesUrl)
        #expect(config.realtimeKey == FeedKey(placement: keyed.placement, name: keyed.name, value: "s3cr3t"))
        // The key is for real-time only: never the schedule's link.
        #expect(config.headers.isEmpty)

        // Cancel comes back to the key, still there.
        app.cancelSetup()
        #expect(app.screen == .agencyKey(agency))
        #expect(app.agencyKey == " s3cr3t ")
        await app.setupTask?.value
        // And Cancel there, to the list.
        app.showAgencies()
        #expect(app.screen == .agencies)
    }

    @Test func anAgencyWhoseRealTimeNeedsAKeyCanGoOnWithoutOne() async throws {
        setupWaitsForCancel()
        let app = app()
        await app.start()
        let agency = try #require(app.agencies(matching: "abq ride albuquerque").first)
        app.choose(agency)
        app.useAgencyKey()
        #expect(app.agencyKeyError != nil)
        app.useScheduleOnly()
        #expect(app.agencyKeyError == nil)
        #expect(app.screen == .building)
        #expect(app.setup?.config == agency.config)
        #expect(app.setup?.config.tripUpdatesUrl == nil)
        #expect(app.setup?.config.realtimeKey == nil)
        app.cancelSetup()
        #expect(app.screen == .agencyKey(agency))
        await app.setupTask?.value

        // Another agency starts with an empty key.
        app.agencyKey = "old"
        app.showAgencies()
        app.choose(agency)
        #expect(app.agencyKey.isEmpty)
    }

    @Test func theKeyScreensProblemIsInTheAppsLanguage() async throws {
        let app = AppModel(service: service, savedStops: saved, sleep: noSleep, now: { Date(unixTime: evening) }, locale: Locale(identifier: "es"))
        await app.start()
        let agency = try #require(app.agencies(matching: "abq ride albuquerque").first)
        app.choose(agency)
        app.useAgencyKey()
        #expect(app.agencyKeyError == "Pega tu clave o usa solo las horas programadas.")
    }

    @Test func myFeedsNeedAValidForm() async {
        let app = app()
        await app.start()
        app.showFeedForm()
        #expect(app.screen == .feeds)
        app.submitFeeds()
        #expect(app.screen == .feeds)
        #expect(app.showsFeedErrors)
        app.feedForm.staticURL = "https://example.org/gtfs.zip"
        app.submitFeeds()
        #expect(app.screen == .building)
        #expect(app.setup?.config.staticUrl == "https://example.org/gtfs.zip")
    }

    @Test func theFeedFormIsInTheAppsLanguage() async {
        service.state.withLock { $0.setUp = true }
        let app = AppModel(service: service, savedStops: saved, sleep: noSleep, now: { Date(unixTime: evening) }, locale: Locale(identifier: "es"))
        #expect(app.feedForm.errors[.staticURL] == "Pega el enlace al archivo GTFS .zip de tu agencia.")
        await app.start()
        await app.changeAgency()
        #expect(app.feedForm.errors[.staticURL] == "Pega el enlace al archivo GTFS .zip de tu agencia.")
    }

    @Test func cancelingGoesBackWhereTheRiderCameFrom() async {
        service.setupScript.withLock {
            $0 = { [service] _, _ in
                while service.cancels == 0 { await Task.yield() }
                throw PocketError.Canceled
            }
        }
        let app = app()
        await app.start()
        app.showFeedForm()
        app.feedForm.staticURL = "https://example.org/gtfs.zip"
        app.submitFeeds()
        app.cancelSetup()
        #expect(app.screen == .feeds)
        #expect(app.feedForm.staticURL == "https://example.org/gtfs.zip")
        await app.setupTask?.value
        #expect(service.cancels == 1)

        app.backToWelcome()
        app.trySeattle()
        app.cancelSetup()
        #expect(app.screen == .welcome)
    }

    @Test func aSetupThatFinishesDespiteCancelIsUndone() async {
        // The core's final indexing can't be interrupted: it finishes.
        service.setupScript.withLock {
            $0 = { [service] _, _ in
                while service.cancels == 0 { await Task.yield() }
                return FakePocketService.status()
            }
        }
        let app = app()
        await app.start()
        app.trySeattle()
        let run = app.setupTask
        while service.state.withLock({ $0.setupConfigs.isEmpty }) { await Task.yield() }
        app.cancelSetup()
        await run?.value
        await app.cleanupTask?.value
        #expect(service.state.withLock { $0.resets } == 1)
        #expect(app.screen == .welcome)
    }

    @Test func aCanceledSetupIsUndoneEvenIfAnotherHasStarted() async {
        // The first setup finishes despite its cancel; the next one, started
        // straight away, fails. The first agency mustn't stay installed:
        // undone before the next one runs.
        let resetsBeforeTheNext = Mutex<Int?>(nil)
        service.setupScript.withLock {
            $0 = { [service] _, _ in
                if service.state.withLock({ $0.setupConfigs.count }) == 1 {
                    while service.cancels == 0 { await Task.yield() }
                    return FakePocketService.status()
                }
                resetsBeforeTheNext.withLock { $0 = service.state.withLock { $0.resets } }
                throw PocketError.Offline(detail: "Couldn't connect.")
            }
        }
        let app = app()
        await app.start()
        app.trySeattle()
        let first = app.setupTask
        while service.state.withLock({ $0.setupConfigs.isEmpty }) { await Task.yield() }
        app.cancelSetup()
        app.trySeattle()
        await first?.value
        await app.cleanupTask?.value
        await app.setupTask?.value
        #expect(resetsBeforeTheNext.withLock { $0 } == 1)
        #expect(service.state.withLock { $0.resets } == 1)
    }

    @Test func tryAgainAfterAFailure() async {
        service.setupScript.withLock { $0 = { _, _ in throw PocketError.Offline(detail: "Couldn't connect.") } }
        let app = app()
        await app.start()
        app.trySeattle()
        await app.setupTask?.value
        #expect(app.setup?.phase == .failed(message: "Couldn’t connect. Check your internet connection and try again."))
        service.setupScript.withLock { $0 = { _, _ in FakePocketService.status() } }
        app.retrySetup()
        await app.setupTask?.value
        #expect(app.setup?.phase == .finished)
        #expect(service.state.withLock { $0.setupConfigs.count } == 2)
    }

    @Test func eachFailedChangeAgencyIsSaid() async {
        service.state.withLock { $0.setUp = true }
        let app = app()
        await app.start()
        service.state.withLock { $0.failure = .Storage(detail: "disk full") }
        await app.changeAgency()
        let first = app.problemAnnouncement
        #expect(first != nil)
        #expect(first?.text == "Couldn’t save to this device: disk full.")
        #expect(first?.priority == .high)
        await app.changeAgency()
        // The same words, said again: the rider tried again.
        #expect(app.problemAnnouncement != first)
        #expect(app.problemAnnouncement?.text == first?.text)
    }

    @Test func changeAgencyStartsOver() async {
        service.state.withLock { $0.setUp = true }
        saved.toggle("431")
        let app = app()
        await app.start()
        app.openSettings()
        #expect(app.settings != nil)
        await app.changeAgency()
        #expect(service.state.withLock { $0.resets } == 1)
        #expect(saved.ids.isEmpty)
        #expect(app.screen == .welcome)
        #expect(app.map == nil)
        #expect(app.settings == nil)
    }

    @Test func changeAgencyForgetsWhereTheMapWasLeft() async {
        service.state.withLock { $0.setUp = true }
        let defaults = UserDefaults.ephemeral()
        defaults.set([47.606, -122.34, 900.0], forKey: MapModel.lastPlaceKey)
        let app = AppModel(service: service, savedStops: saved, sleep: noSleep, now: { Date(unixTime: evening) }, locale: us, updateDefaults: defaults)
        await app.start()
        await app.changeAgency()
        #expect(defaults.object(forKey: MapModel.lastPlaceKey) == nil)
    }

    @Test func wantMoreKnowsWhenTheAgencyIsSeattle() async {
        let app = app()
        await app.start()
        #expect(app.isSeattle) // Welcome offers Seattle.
        service.state.withLock {
            $0.setUp = true
            $0.feedStatus.config = FeedConfig(staticUrl: "https://example.org/gtfs.zip", tripUpdatesUrl: nil, headers: [])
        }
        let other = self.app()
        await other.start()
        #expect(!other.isSeattle)
    }
}
