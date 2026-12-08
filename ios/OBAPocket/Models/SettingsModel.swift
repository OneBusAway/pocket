import Foundation
import Observation
import OBAPocketCore

/// Settings: the feed's status, Update Now, and storage.
@MainActor
@Observable
final class SettingsModel {
    private(set) var agencyName = ""
    /// The last real-time fetch, as of load.
    private var lastRealtime: RealtimeCheck?
    private var loaded = false
    /// The saved feeds have a real-time link.
    private var hasRealtimeLinks = false
    private(set) var scheduleLine = ""
    private(set) var storage = ""
    private(set) var problem: String?
    /// `problem`, said quietly when it starts: it can come from the reload
    /// after Update Now, which mustn't cut off "Your map is ready."
    private(set) var problemAnnouncement: Announcement?
    /// The update in progress, if any.
    private(set) var update: SetupModel?
    /// Why the last update failed.
    private(set) var updateFailure: String?
    /// The finished update's last announcement (the map ready, or why it
    /// failed), kept after `update` is cleared so VoiceOver still says it.
    private var finishedAnnouncement: Announcement?
    /// Settings' "Real-Time", while it's open.
    var realtimeEdit: RealtimeEdit?
    /// Called after Update Now succeeds or the real-time links change, so
    /// the map reloads; the update ends once it returns.
    @ObservationIgnored var onUpdated: () async -> Void = {}

    @ObservationIgnored private let service: any PocketService
    @ObservationIgnored private let now: () -> Date
    @ObservationIgnored private let locale: Locale
    @ObservationIgnored private let calendar: Calendar
    @ObservationIgnored private let backgroundTime: BackgroundTime

    init(
        service: any PocketService,
        now: @escaping () -> Date = Date.init,
        locale: Locale = .current,
        calendar: Calendar = .current,
        backgroundTime: @escaping BackgroundTime = noBackgroundTime
    ) {
        self.service = service
        self.now = now
        self.locale = locale
        self.calendar = calendar
        self.backgroundTime = backgroundTime
    }

    var isUpdating: Bool { update != nil }

    /// "Real-Time" is saving: checking the links it was given.
    var isSavingRealtime: Bool { realtimeEdit?.isSaving == true }

    /// The agency has no real-time yet, so the button adds some ("Add
    /// Real-Time…") rather than changing it.
    var addsRealtime: Bool {
        guard let lastRealtime else { return !hasRealtimeLinks }
        return lastRealtime.status == .notConfigured
    }

    /// The feed is showing, so its real-time can be changed.
    var canEditRealtime: Bool { loaded && !isUpdating }

    /// "Real-time working · fetched 2 minutes ago", as of now: read it again
    /// as time passes (the view does, each second) to keep it current.
    var realtimeLine: String { loaded ? realtimeText(lastRealtime) : "" }

    /// Update Now's progress, or why it failed.
    var updateStatus: String? { update?.statusLine ?? updateFailure }

    /// What VoiceOver should say about Update Now: each step, then how it
    /// ended.
    var announcement: Announcement? { update?.announcement ?? finishedAnnouncement }

    func load() async {
        do {
            show(try await service.feedStatus())
        } catch {
            let message = riderMessage(for: error, locale: locale)
            // Not twice: a failed Update Now has just said these words.
            if message != problem, message != updateFailure {
                problemAnnouncement = Announcement(message, priority: .low)
            }
            problem = message
        }
    }

    private func show(_ status: FeedStatus) {
        agencyName = status.agencyName
            ?? URL(string: status.config.staticUrl)?.host()
            ?? locale.text(Words("Your agency", comment: "Settings: stands in for the agency’s name when the feed doesn’t give one."))
        lastRealtime = status.lastRealtime
        hasRealtimeLinks = status.config.tripUpdatesUrl != nil || status.config.alertsUrl != nil
        loaded = true
        scheduleLine = updatedText(status.importedAt)
        storage = locale.fileSize(status.storageBytes)
        problem = nil
    }

    // MARK: Real-time

    /// Opens "Real-Time" on the saved links and key. An agency from the
    /// list with none, whose real-time needs a key, starts with its links:
    /// only the key is missing.
    func editRealtime() async {
        // Checked again after the await: a second tap, or an update.
        guard canEditRealtime, realtimeEdit == nil, let config = await service.savedConfig(),
              canEditRealtime, realtimeEdit == nil else { return }
        let keyed = catalogFeedFor(staticUrl: config.staticUrl)?.keyedRealtime
        var form = RealtimeForm(config: config, locale: locale)
        if config.tripUpdatesUrl == nil, let keyed {
            form = RealtimeForm(keyed: keyed, locale: locale)
            if keyed.alertsUrl == nil { form.alertsURL = config.alertsUrl ?? "" }
        }
        realtimeEdit = RealtimeEdit(form: form, infoURL: keyed?.infoUrl.flatMap(RealtimeEdit.securePage))
    }

    /// Saves "Real-Time" and checks it. Working (or none): closes it and
    /// shows the new real-time everywhere. Not working: stays, saying why.
    func saveRealtime() async {
        guard let edit = realtimeEdit, !edit.isSaving, !isUpdating else { return }
        guard let feeds = edit.form.feeds else {
            edit.showsErrors = true
            return
        }
        edit.showsErrors = false
        edit.problem = nil
        edit.isSaving = true
        defer { edit.isSaving = false }
        let status: FeedStatus
        do {
            status = try await service.setRealtime(feeds: feeds)
        } catch {
            edit.fail(riderMessage(for: error, locale: locale))
            return
        }
        // Saved, working or not.
        show(status)
        if case let .unavailable(reason) = status.lastRealtime?.status {
            let refused = [401, 403].contains(reason.problem.serverStatus) && feeds.key != nil
            edit.fail(refused
                ? locale.text(Words("The server didn’t accept this key. Check it and try again.", comment: "Settings, Real-Time: the agency’s server refused the API key the rider entered."))
                : realtimeProblem(reason, locale: locale))
        } else {
            realtimeEdit = nil
            finishedAnnouncement = Announcement(realtimeLine)
        }
        await onUpdated()
    }

    /// Downloads the schedule again with the saved links.
    func updateNow() async {
        // Checked again after the await: a second tap may have started one.
        guard !isUpdating, !isSavingRealtime, let config = await service.savedConfig(), !isUpdating, !isSavingRealtime else { return }
        updateFailure = nil
        finishedAnnouncement = nil
        let setup = SetupModel(config: config, service: service, locale: locale, backgroundTime: backgroundTime)
        update = setup
        await setup.run()
        switch setup.phase {
        case let .failed(message): updateFailure = message
        case .finished: await onUpdated()
        case .running, .canceled: break
        }
        finishedAnnouncement = setup.announcement
        update = nil
        await load()
    }

    private func realtimeText(_ check: RealtimeCheck?) -> String {
        guard let check else {
            return locale.text(Words("Real-time not checked yet", comment: "Settings: the real-time feed hasn’t been fetched yet."))
        }
        let checked = Date(unixTime: check.checkedAt)
        // A fetch this second (or a moment ahead of the phone's clock).
        let justNow = checked.timeIntervalSince(now()) > -1
        let ago = RelativeDateTimeFormatter()
        ago.locale = locale
        ago.unitsStyle = .full
        let elapsed = ago.localizedString(for: checked, relativeTo: now())
        switch check.status {
        case .available:
            return justNow
                ? locale.text(Words("Real-time working · fetched just now", comment: "Settings: the real-time feed works, fetched a moment ago."))
                : locale.text(Words("Real-time working · fetched \(elapsed)", comment: "Settings: the real-time feed works. The variable says when it was fetched, such as “2 minutes ago”."))
        case let .unavailable(reason):
            let problem = realtimeProblem(reason, locale: locale)
            return justNow
                ? locale.text(Words("\(problem) Checked just now.", comment: "Settings: why real-time isn’t working (a sentence), then a second sentence: it was checked a moment ago."))
                : locale.text(Words("\(problem) Checked \(elapsed).", comment: "Settings: why real-time isn’t working (a sentence), then a second sentence saying when it was checked, such as “2 minutes ago”."))
        case .notConfigured:
            return locale.text(Words("No real-time: times come from the schedule", comment: "Settings: the agency has no real-time feed."))
        }
    }

    /// "Updated today, 3:12 AM", "Updated yesterday, 3:12 AM", "Updated Nov
    /// 21, 3:12 AM".
    private func updatedText(_ unix: Int64) -> String {
        let date = Date(unixTime: unix)
        var timeStyle = Date.FormatStyle(date: .omitted, time: .shortened, locale: locale, calendar: calendar)
        timeStyle.timeZone = calendar.timeZone
        let time = date.formatted(timeStyle)
        if calendar.isDate(date, inSameDayAs: now()) {
            return locale.text(Words("Updated today, \(time)", comment: "Settings: when the schedule was downloaded. The variable is a time, such as 3:12 AM."))
        }
        if let yesterday = calendar.date(byAdding: .day, value: -1, to: now()),
           calendar.isDate(date, inSameDayAs: yesterday) {
            return locale.text(Words("Updated yesterday, \(time)", comment: "Settings: when the schedule was downloaded. The variable is a time, such as 3:12 AM."))
        }
        let day = locale.shortDay(date, calendar: calendar)
        return locale.text(Words("Updated \(day), \(time)", comment: "Settings: when the schedule was downloaded. Variables: a date (Nov 21), then a time (3:12 AM)."))
    }
}

/// Identified by instance, for `.sheet(item:)`.
extension SettingsModel: Identifiable {}

/// Settings' "Real-Time": the agency's real-time links and key, being
/// changed without downloading its schedule again.
@MainActor
@Observable
final class RealtimeEdit: Identifiable {
    var form: RealtimeForm
    /// Where the agency gives out keys, if the list that comes with the
    /// app says.
    let infoURL: URL?
    /// Save was tapped with problems in the form: show them.
    fileprivate(set) var showsErrors = false
    /// Saving: the core is checking the links.
    fileprivate(set) var isSaving = false
    /// Why the save failed, or why the saved real-time isn't working.
    fileprivate(set) var problem: String?
    /// `problem`, said each time: high priority, as VoiceOver reading the
    /// Save button coming back would otherwise cut it off.
    fileprivate(set) var problemAnnouncement: Announcement?

    init(form: RealtimeForm, infoURL: URL? = nil) {
        self.form = form
        self.infoURL = infoURL
    }

    /// Each problem to show, by field.
    var errors: [FeedField: String] { showsErrors ? form.errors : [:] }

    fileprivate func fail(_ message: String) {
        problem = message
        problemAnnouncement = Announcement(message, priority: .high)
    }

    /// `link` if it's a secure web page: the list isn't the app's own.
    static func securePage(_ link: String) -> URL? {
        guard let url = URL(string: link), url.scheme?.lowercased() == "https", url.host() != nil else { return nil }
        return url
    }
}

private extension RiderProblem {
    /// The HTTP status a server answered with, if that's the problem.
    var serverStatus: Int? {
        if case let .serverError(status) = self { return status }
        return nil
    }
}
