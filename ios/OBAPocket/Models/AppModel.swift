import Foundation
import Observation
import OBAPocketCore

/// The app: which screen is showing, and the models behind each.
@MainActor
@Observable
final class AppModel {
    enum Screen: Equatable {
        /// Checking whether the app is set up.
        case launching
        case welcome
        /// "Find Your Agency".
        case agencies
        /// An agency from the list whose real-time needs a key: asks for it.
        case agencyKey(CatalogFeed)
        /// "Your Agency's Feeds".
        case feeds
        /// "Building your map".
        case building
        /// The home screen.
        case map
    }

    private(set) var screen: Screen = .launching
    var feedForm: FeedForm
    /// The form was submitted with problems: show them.
    private(set) var showsFeedErrors = false
    /// The key the rider has for the agency on `agencyKey`'s screen.
    var agencyKey = ""
    /// Why that key can't be used: it's empty.
    private(set) var agencyKeyError: String?
    private(set) var setup: SetupModel?
    private(set) var map: MapModel?
    /// Settings, while it's open.
    var settings: SettingsModel?
    /// The last Settings opened: reopened as is while its Update Now runs.
    @ObservationIgnored private var lastSettings: SettingsModel?
    /// The "Want more?" sheet.
    var showsWantMore = false
    private(set) var problem: String?
    /// `problem`, said each time the rider's Change Agency fails: high
    /// priority, as VoiceOver reading the button its dialog gave focus back
    /// to would otherwise cut it off.
    private(set) var problemAnnouncement: Announcement?
    /// Change Agency is deleting the schedule: don't start an update.
    private(set) var isChangingAgency = false

    @ObservationIgnored private(set) var setupTask: Task<Void, Never>?
    /// Undoes a canceled setup that finished anyway.
    @ObservationIgnored private(set) var cleanupTask: Task<Void, Never>?
    /// `showMap` is under way (a double tap on Show the Map).
    @ObservationIgnored private var showingMap = false
    @ObservationIgnored private let service: any PocketService
    @ObservationIgnored private let savedStops: SavedStops
    @ObservationIgnored private let sleep: Sleep
    @ObservationIgnored private let now: () -> Date
    /// Times in the agency's time zone; set when the map shows.
    @ObservationIgnored private(set) var formatter: ArrivalFormatter
    @ObservationIgnored private let locale: Locale
    /// Where Cancel on "Building your map" goes back to.
    @ObservationIgnored private var setupOrigin: Screen = .welcome
    @ObservationIgnored private var feedConfig: FeedConfig?
    /// Tells the widget the schedule changed (`WidgetCenter` in the app).
    @ObservationIgnored private let reloadWidgets: () -> Void
    /// A stop a link asked for before the map showed.
    @ObservationIgnored private var linkedStopID: String?
    @ObservationIgnored private let backgroundTime: BackgroundTime
    /// Where `lastAutomaticUpdate` and the map's last place are kept
    /// between launches (`nil` in tests: only in memory).
    @ObservationIgnored private let updateDefaults: UserDefaults?
    /// When the schedule last started updating by itself. Kept between
    /// launches, so a feed that's down (or won't import) isn't downloaded
    /// again each time iOS relaunches the app.
    @ObservationIgnored private var lastAutomaticUpdate: Date? {
        didSet { updateDefaults?.set(lastAutomaticUpdate, forKey: Self.lastAutomaticUpdateKey) }
    }
    private static let lastAutomaticUpdateKey = "lastAutomaticUpdate"
    /// The schedule on the map, read when the map shows and after each
    /// update: how old it is, without asking the core each time.
    @ObservationIgnored private var feedStatus: FeedStatus?

    init(
        service: any PocketService,
        savedStops: SavedStops,
        sleep: @escaping Sleep = realSleep,
        now: @escaping () -> Date = Date.init,
        locale: Locale = .current,
        reloadWidgets: @escaping () -> Void = {},
        backgroundTime: @escaping BackgroundTime = noBackgroundTime,
        updateDefaults: UserDefaults? = nil
    ) {
        self.service = service
        self.savedStops = savedStops
        self.sleep = sleep
        self.now = now
        self.locale = locale
        feedForm = FeedForm(locale: locale)
        self.reloadWidgets = reloadWidgets
        self.backgroundTime = backgroundTime
        self.updateDefaults = updateDefaults
        lastAutomaticUpdate = updateDefaults?.object(forKey: Self.lastAutomaticUpdateKey) as? Date
        formatter = ArrivalFormatter(locale: locale)
    }

    func start() async {
        if await service.isSetUp() {
            await showMap()
        } else {
            // A link (a widget showing a schedule since deleted) has no stop
            // to show, and mustn't open one in the agency set up next.
            linkedStopID = nil
            screen = .welcome
        }
    }

    /// Whether the agency is King County Metro, which already has a full
    /// OneBusAway (Want more? says so). Before setup, Welcome offers it; on
    /// the map with the agency's links unreadable, don't claim it's Seattle.
    var isSeattle: Bool {
        if let feedConfig { return feedConfig == seattlePreset() }
        return map == nil
    }

    // MARK: Setup

    func trySeattle() { startSetup(seattlePreset(), from: .welcome) }

    func showAgencies() { screen = .agencies }

    /// The agencies matching `query`, those in the phone's region first.
    func agencies(matching query: String) -> [CatalogFeed] {
        findFeeds(query: query, country: locale.region?.identifier, limit: 200)
    }

    /// Sets `agency` up, first asking for a key if its real-time needs one.
    func choose(_ agency: CatalogFeed) {
        guard agency.keyedRealtime != nil else {
            startSetup(agency.config, from: .agencies)
            return
        }
        agencyKey = ""
        agencyKeyError = nil
        screen = .agencyKey(agency)
    }

    /// Sets up the agency that's asking for a key with the key entered.
    func useAgencyKey() {
        guard case let .agencyKey(agency) = screen, let keyed = agency.keyedRealtime else { return }
        guard !agencyKey.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            agencyKeyError = locale.text(Words("Paste your key, or use scheduled times only.", comment: "An agency’s key screen: the key was left empty. “Use Scheduled Times Only” is the button below."))
            return
        }
        agencyKeyError = nil
        startSetup(configWithRealtime(config: agency.config, feeds: keyedFeeds(keyed: keyed, key: agencyKey)), from: screen)
    }

    /// Sets up the agency that's asking for a key without one: its
    /// schedule, and a key can be added in Settings.
    func useScheduleOnly() {
        guard case let .agencyKey(agency) = screen else { return }
        agencyKeyError = nil
        startSetup(agency.config, from: screen)
    }

    func showFeedForm() {
        showsFeedErrors = false
        screen = .feeds
    }

    func backToWelcome() { screen = .welcome }

    func submitFeeds() {
        guard let config = feedForm.config else {
            showsFeedErrors = true
            return
        }
        startSetup(config, from: .feeds)
    }

    func cancelSetup() {
        screen = setupOrigin
        guard let canceled = setup else { return }
        canceled.cancel()
        setup = nil
        // Cancel is hidden once the map is built, but progress reaches the
        // screen a moment late and the core's final indexing can't be
        // interrupted, so a cancel can still come too late. The rider asked
        // to stop: undo it, even if they've started another setup since,
        // which waits for this (that one may fail, and mustn't leave this
        // agency installed). A tap that lands just after the map is built
        // doesn't cancel at all, and finishes too.
        let running = setupTask
        cleanupTask = Task {
            await running?.value
            let finished = canceled.finishedDespiteCancel || canceled.phase == .finished
            guard finished, screen != .map else { return }
            try? await service.reset()
            reloadWidgets()
        }
    }

    func retrySetup() {
        guard let setup else { return }
        setupTask = Task { await run(setup) }
    }

    /// Runs `setup`, then tells the widget if it finished.
    private func run(_ setup: SetupModel) async {
        await setup.run()
        if setup.phase == .finished || setup.finishedDespiteCancel { reloadWidgets() }
    }

    private func startSetup(_ config: FeedConfig, from origin: Screen) {
        setupOrigin = origin
        let setup = SetupModel(config: config, service: service, locale: locale, backgroundTime: backgroundTime)
        self.setup = setup
        screen = .building
        // A canceled setup's undo may be resetting: let it finish first, or
        // the reset would cancel this setup.
        let cleanup = cleanupTask
        setupTask = Task {
            await cleanup?.value
            await run(setup)
        }
    }

    // MARK: The map

    /// Shows the map, in the agency's time zone.
    func showMap() async {
        guard !showingMap else { return }
        showingMap = true
        defer { showingMap = false }
        let status = try? await service.feedStatus()
        if let config = status?.config {
            feedConfig = config
        } else {
            feedConfig = await service.savedConfig()
        }
        formatter = ArrivalFormatter(status: status, locale: locale)
        feedStatus = status
        let map = MapModel(
            service: service, savedStops: savedStops,
            formatter: formatter,
            sleep: sleep, now: now,
            defaults: updateDefaults
        )
        self.map = map
        setup = nil
        screen = .map
        showScheduleAge()
        await map.load()
        if let linkedStopID {
            self.linkedStopID = nil
            await map.open(linkedStopID)
        }
    }

    // MARK: Keeping the schedule current

    /// Waits this long between updates the app starts by itself, so a feed
    /// that's down isn't downloaded on every visit.
    static let automaticUpdateInterval: TimeInterval = 3600

    /// Downloads a new schedule if the one on the map is a week old or
    /// about to run out, as Update Now would (Settings shows its progress).
    /// Run when the map shows and whenever the app comes back.
    func updateScheduleIfOld() async {
        guard screen == .map else { return }
        // Unreadable when the map showed: try again, or it'd never update.
        if feedStatus == nil, canUpdateAutomatically { feedStatus = try? await service.feedStatus() }
        // Its last day may have passed since the map showed: say so even
        // while an update is already under way.
        showScheduleAge()
        guard canUpdateAutomatically, let feedStatus else { return }
        guard ScheduleAge(status: feedStatus, now: now()).needsUpdate else { return }
        if let lastAutomaticUpdate, now().timeIntervalSince(lastAutomaticUpdate) < Self.automaticUpdateInterval {
            return
        }
        lastAutomaticUpdate = now()
        // Settings' model, so opening Settings shows the update under way.
        let settings = settings ?? lastSettings ?? makeSettings()
        lastSettings = settings
        await settings.updateNow()
    }

    /// On the map, with no update or Change Agency under way.
    private var canUpdateAutomatically: Bool {
        screen == .map && !isChangingAgency && lastSettings?.isUpdating != true
            && lastSettings?.isSavingRealtime != true
    }

    /// Warns on the map once the schedule has run out.
    private func showScheduleAge() {
        guard let feedStatus else { return }
        let age = ScheduleAge(status: feedStatus, now: now())
        guard age.hasEnded, let day = age.lastServiceDay else {
            map?.scheduleNote = nil
            return
        }
        let date = locale.shortDay(day, calendar: age.calendar)
        map?.scheduleNote = locale.text(Words(
            "This schedule ran out on \(date), so times may be wrong. Update it in Settings.",
            comment: "On the map, once the downloaded schedule’s last day has passed. The variable is a date, such as Nov 30. “Settings” is a screen’s name."
        ))
    }

    // MARK: Links

    /// Opens a link into the app (the widget's): selects its stop on the
    /// map, closing anything over it. A link that launched the app waits
    /// for the map; before setup there's no stop to show.
    func open(_ url: URL) async {
        guard let stopID = PocketLink.stopID(in: url) else { return }
        guard let map, screen == .map else {
            if screen == .launching { linkedStopID = stopID }
            return
        }
        settings = nil
        showsWantMore = false
        await map.open(stopID)
    }

    // MARK: Settings

    func openSettings() {
        problem = nil
        // Reopened as is while Update Now runs, or to show why it failed.
        if let lastSettings, lastSettings.isUpdating || lastSettings.updateFailure != nil {
            settings = lastSettings
            return
        }
        let settings = makeSettings()
        self.settings = settings
        lastSettings = settings
    }

    private func makeSettings() -> SettingsModel {
        let settings = SettingsModel(service: service, now: now, locale: locale, backgroundTime: backgroundTime)
        settings.onUpdated = { [weak self] in
            guard let self else { return }
            reloadWidgets()
            // Unreadable just now: keep the old one, so updates by itself
            // and the ran-out warning carry on.
            if let status = try? await service.feedStatus() { feedStatus = status }
            showScheduleAge()
            await map?.load()
        }
        return settings
    }

    /// "Change Agency (Start Over)": deletes the schedule and saved stops.
    func changeAgency() async {
        guard !isChangingAgency else { return }
        isChangingAgency = true
        defer { isChangingAgency = false }
        problem = nil
        do {
            try await service.reset()
        } catch {
            // Failed before anything was gone: still set up, so say why
            // and stay. Failed partway: the map can't work without its
            // files, so finish starting over (setup clears what's left).
            if await service.isSetUp() {
                // Its files may have changed even so.
                reloadWidgets()
                let message = riderMessage(for: error, locale: locale)
                problem = message
                problemAnnouncement = Announcement(message, priority: .high)
                return
            }
        }
        // The schedule is gone, saved stops or not: once.
        if !savedStops.removeAll() { reloadWidgets() }
        // Starting over: the next agency opens on its whole area.
        map?.forgetPlace()
        updateDefaults?.removeObject(forKey: MapModel.lastPlaceKey)
        settings = nil
        lastSettings = nil
        map = nil
        feedConfig = nil
        feedStatus = nil
        feedForm = FeedForm(locale: locale)
        agencyKey = ""
        agencyKeyError = nil
        screen = .welcome
    }
}
