import Foundation
import OBAPocketCore

/// A field of "Your Agency's Feeds" or of Settings' "Real-Time", in the
/// order they're shown.
enum FeedField: CaseIterable {
    case staticURL, tripUpdatesURL, alertsURL, swiftlyAgency, key, keyName
}

/// "Your Agency's Feeds": the links a rider pastes, and what's wrong with
/// them.
struct FeedForm: Equatable {
    typealias Field = FeedField

    var staticURL = ""
    var realtime = RealtimeForm()
    /// The language its problems are in.
    var locale: Locale = .current {
        didSet { realtime.locale = locale }
    }

    init(locale: Locale = .current) {
        self.locale = locale
        realtime.locale = locale
    }

    /// The fields showing, in the form's order.
    var fields: [Field] { [.staticURL] + realtime.fields }

    /// Each problem, by field, in words for riders.
    var errors: [Field: String] {
        var errors = realtime.errors
        if trimmed(staticURL).isEmpty {
            errors[.staticURL] = locale.text(Words("Paste the link to your agency’s GTFS .zip file.", comment: "Feed form: the schedule link, which is required, was left empty."))
        } else if !isWebAddress(staticURL) {
            errors[.staticURL] = notALink(locale)
        }
        return errors
    }

    /// The feeds to set up, once the form has no errors. Its key goes with
    /// real-time only: never `headers`, which the schedule's link gets too.
    var config: FeedConfig? {
        guard errors.isEmpty, let feeds = realtime.feeds else { return nil }
        return configWithRealtime(
            config: FeedConfig(staticUrl: trimmed(staticURL), tripUpdatesUrl: nil, headers: []),
            feeds: feeds
        )
    }
}

/// An agency's real-time: its links and their key, or its name at Swiftly.
/// Part of "Your Agency's Feeds", and all of Settings' "Real-Time".
struct RealtimeForm: Equatable {
    enum Source: Equatable {
        /// The agency's own links.
        case links
        /// Swiftly's links, from its name for the agency.
        case swiftly
    }

    var source = Source.links
    var tripUpdatesURL = ""
    var alertsURL = ""
    /// Swiftly's name for the agency: "nctd".
    var swiftlyAgency = ""
    /// The key itself, whichever the source.
    var key = ""
    var keyName = ""
    var keyPlacement = KeyPlacement.header
    /// The language its problems are in.
    var locale: Locale = .current

    init(locale: Locale = .current) {
        self.locale = locale
    }

    /// As saved in `config`, to change it. An agency whose links are just
    /// what Swiftly's name for it gives shows as that name; any other
    /// (Swiftly's times with alerts from elsewhere) keeps its links.
    init(config: FeedConfig, locale: Locale = .current) {
        self.locale = locale
        tripUpdatesURL = config.tripUpdatesUrl ?? ""
        alertsURL = config.alertsUrl ?? ""
        if let saved = config.realtimeKey {
            key = saved.value
            keyName = saved.name
            keyPlacement = saved.placement
        }
        guard let agency = config.tripUpdatesUrl.flatMap({ OBAPocketCore.swiftlyAgency(link: $0) }) else { return }
        let swiftly = swiftlyRealtime(agencyId: agency, key: key)
        let sameKey = config.realtimeKey.map {
            $0.placement == swiftly.key?.placement && $0.name.caseInsensitiveCompare(swiftly.key?.name ?? "") == .orderedSame
        } ?? true
        if config.tripUpdatesUrl == swiftly.tripUpdatesUrl, config.alertsUrl == swiftly.alertsUrl, sameKey {
            source = .swiftly
            swiftlyAgency = agency
        }
    }

    /// An agency's real-time that needs a key, ready for the key.
    init(keyed: KeyedRealtime, locale: Locale = .current) {
        self.locale = locale
        tripUpdatesURL = keyed.tripUpdatesUrl
        alertsURL = keyed.alertsUrl ?? ""
        keyName = keyed.name
        keyPlacement = keyed.placement
    }

    /// The fields showing, in the form's order.
    var fields: [FeedField] {
        switch source {
        case .links: [.tripUpdatesURL, .alertsURL, .key, .keyName]
        case .swiftly: [.swiftlyAgency, .key]
        }
    }

    /// Whether a key was entered.
    var hasKey: Bool { !trimmed(key).isEmpty }

    /// Each problem, by field, in words for riders.
    var errors: [FeedField: String] {
        var errors: [FeedField: String] = [:]
        switch source {
        case .links:
            let noLinks = trimmed(tripUpdatesURL).isEmpty && trimmed(alertsURL).isEmpty
            if !trimmed(tripUpdatesURL).isEmpty && !isWebAddress(tripUpdatesURL) {
                errors[.tripUpdatesURL] = notALink(locale)
            } else if hasKey && noLinks {
                // The key goes only to these: without one it's never sent.
                errors[.tripUpdatesURL] = locale.text(Words("Add a real-time link for this key, or clear the key.", comment: "Feed form: an API key was entered, but no real-time link to send it to."))
            }
            if !trimmed(alertsURL).isEmpty && !isWebAddress(alertsURL) {
                errors[.alertsURL] = notALink(locale)
            }
            switch (trimmed(keyName).isEmpty, hasKey) {
            case (false, false):
                errors[.key] = locale.text(Words("Add the key, or clear its name.", comment: "Feed form: an API key’s name was entered without the key itself."))
            case (true, true):
                errors[.keyName] = locale.text(Words("Add the key’s name, such as x-api-key.", comment: "Feed form: an API key was entered without its name. Keep “x-api-key” as is."))
            default: break
            }
        case .swiftly:
            switch (trimmed(swiftlyAgency).isEmpty, hasKey) {
            case (true, true):
                errors[.swiftlyAgency] = locale.text(Words("Add your agency’s name at Swiftly.", comment: "Feed form: a Swiftly key was entered without the agency’s name. Keep “Swiftly” as is."))
            case (false, false):
                errors[.key] = locale.text(Words("Add your Swiftly key.", comment: "Feed form: the agency’s name at Swiftly was entered without a key. Keep “Swiftly” as is."))
            default: break
            }
        }
        return errors
    }

    /// The real-time to set up (none, with everything left empty), once
    /// there are no errors.
    var feeds: RealtimeFeeds? {
        guard errors.isEmpty else { return nil }
        let optional = { (link: String) in trimmed(link).isEmpty ? nil : trimmed(link) }
        switch source {
        case .links:
            let key = hasKey ? FeedKey(placement: keyPlacement, name: trimmed(keyName), value: trimmed(key)) : nil
            return RealtimeFeeds(tripUpdatesUrl: optional(tripUpdatesURL), alertsUrl: optional(alertsURL), key: key)
        case .swiftly:
            guard hasKey else { return RealtimeFeeds(tripUpdatesUrl: nil, alertsUrl: nil, key: nil) }
            return swiftlyRealtime(agencyId: swiftlyAgency, key: key)
        }
    }
}

private func notALink(_ locale: Locale) -> String {
    locale.text(Words("Links start with https:// or http://.", comment: "Feed form: what was entered isn’t a web link."))
}

private func trimmed(_ text: String) -> String {
    text.trimmingCharacters(in: .whitespacesAndNewlines)
}

private func isWebAddress(_ text: String) -> Bool {
    guard let url = URL(string: trimmed(text)), let scheme = url.scheme?.lowercased() else { return false }
    return (scheme == "https" || scheme == "http") && url.host() != nil
}
