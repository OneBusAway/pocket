import Foundation
import OBAPocketCore

/// A colour as 8-bit sRGB components.
struct RGB: Equatable, Hashable, Sendable {
    var red: UInt8
    var green: UInt8
    var blue: UInt8

    init(_ red: UInt8, _ green: UInt8, _ blue: UInt8) {
        self.red = red
        self.green = green
        self.blue = blue
    }

    /// Parses GTFS's `RRGGBB` (a leading `#` is tolerated).
    init?(hex: String) {
        var text = hex.trimmingCharacters(in: .whitespaces)
        if text.hasPrefix("#") { text.removeFirst() }
        guard text.count == 6, let value = UInt32(text, radix: 16) else { return nil }
        self.init(UInt8(value >> 16 & 0xFF), UInt8(value >> 8 & 0xFF), UInt8(value & 0xFF))
    }

    /// WCAG relative luminance, 0 (black) to 1 (white).
    var luminance: Double {
        func channel(_ c: UInt8) -> Double {
            let v = Double(c) / 255
            return v <= 0.03928 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * channel(red) + 0.7152 * channel(green) + 0.0722 * channel(blue)
    }

    /// WCAG contrast ratio with `other`, 1 to 21.
    func contrast(with other: RGB) -> Double {
        let (a, b) = (luminance, other.luminance)
        return (max(a, b) + 0.05) / (min(a, b) + 0.05)
    }

    static let white = RGB(0xFF, 0xFF, 0xFF)
    static let black = RGB(0, 0, 0)
}

/// A route badge's colours, from the agency's feed.
struct RouteBadgeColors: Equatable, Hashable, Sendable {
    var background: RGB
    var text: RGB
}

/// How a row's text is coloured: the status colours, plus muted grey.
enum ArrivalTone: Equatable, Sendable {
    case early, late, onTime, scheduled, muted
}

/// One arrival, ready to show: "E Line · Downtown Seattle · 8:52 PM · 3 min
/// early · now".
struct ArrivalRow: Identifiable, Equatable, Sendable {
    let id: String
    let route: String
    /// `nil`: the route has no colour of its own; use the default badge.
    let badge: RouteBadgeColors?
    let headsign: String
    /// "9:01 PM · 3 min late".
    let detail: String
    /// How it's running, without the time: "3 min late" (the widget's
    /// headline). For a canceled bus, the same as `detail`.
    let status: String
    let tone: ArrivalTone
    /// "now", "4 min", or "—" when canceled.
    let minutes: String
    /// The number in `minutes` ("4"), drawn large; nil for "now" and "—".
    let minutesNumber: String?
    let minutesTone: ArrivalTone
    /// Canceled, or not stopping here: drawn struck through.
    let isCanceled: Bool
    /// Backing data for `accessibilityLabel`, resolved lazily so formatting a
    /// list of arrivals doesn't eagerly look up VoiceOver strings.
    fileprivate let spoken: Spoken
    fileprivate let locale: Locale

    /// The whole row as one sentence: "E Line to Downtown Seattle, in 4
    /// minutes, 3 minutes late".
    var accessibilityLabel: String {
        switch spoken {
        case let .canceled(scheduled, skipped):
            return skipped
                ? locale.text(Words("\(route) to \(headsign), not stopping here, was due at \(scheduled)", comment: "VoiceOver, for a bus that skips this stop. Variables: route name (E Line), where it goes (Downtown Seattle), the time it was due."))
                : locale.text(Words("\(route) to \(headsign), canceled, was due at \(scheduled)", comment: "VoiceOver, for a canceled bus. Variables: route name (E Line), where it goes (Downtown Seattle), the time it was due."))
        case let .active(away, arrivalStatus):
            let spokenStatus: String = switch arrivalStatus {
            case let .early(m):
                locale.text(Words("\(Int(m)) minutes early", comment: "VoiceOver: how early a bus is running."))
            case let .late(m):
                locale.text(Words("\(Int(m)) minutes late", comment: "VoiceOver: how late a bus is running."))
            case let .frequent(every):
                locale.text(Words("every \(Int(every)) minutes", comment: "VoiceOver: a route that runs on a frequency rather than a timetable."))
            case .onTime, .scheduled, .canceled, .skipped:
                status
            }
            let spokenWhen = away <= 0
                ? minutes
                : locale.text(Words("in \(away) minutes", comment: "VoiceOver: how soon a bus comes."))
            return locale.text(Words(
                "\(route) to \(headsign), \(spokenWhen), \(spokenStatus)",
                comment: "VoiceOver, for one bus. Variables: route name (E Line), where it goes (Downtown Seattle), when (“in 4 minutes”), how it’s running (“3 minutes late”)."
            ))
        }
    }

    fileprivate enum Spoken: Equatable, Sendable {
        case canceled(scheduled: String, skipped: Bool)
        case active(minutesUntil: Int, status: ArrivalStatus)
    }
}

/// Turns the core's arrivals into rows, in the agency's time zone and the
/// rider's language.
struct ArrivalFormatter: Sendable {
    let timeZone: TimeZone
    let locale: Locale
    private let timeStyle: Date.FormatStyle

    /// Times in the agency's time zone (`status`), else the iPhone's.
    init(status: FeedStatus?, locale: Locale) {
        self.init(timeZone: status?.timeZone ?? .current, locale: locale)
    }

    init(timeZone: TimeZone = .current, locale: Locale = .current) {
        self.timeZone = timeZone
        self.locale = locale
        var style = Date.FormatStyle(date: .omitted, time: .shortened)
        style.timeZone = timeZone
        style.locale = locale
        self.timeStyle = style
    }

    /// "8:52 PM", "20:52", "٨:٥٢ م".
    func time(_ unix: Int64) -> String {
        Date(unixTime: unix).formatted(timeStyle)
    }

    func row(_ item: ArrivalItem) -> ArrivalRow {
        let id = "\(item.tripId)@\(item.scheduledTime)"
        let route = item.routeName
        let headsign = item.headsign
        let due = item.minutesUntil <= 0
        let away = Int(item.minutesUntil)

        switch item.status {
        case .canceled, .skipped:
            let scheduled = time(item.scheduledTime)
            let skipped = item.status == .skipped
            let detail = skipped
                ? locale.text(Words("Not stopping here · was \(scheduled)", comment: "A bus that will skip this stop. The variable is the time it was due, such as 8:52 PM."))
                : locale.text(Words("Canceled · was \(scheduled)", comment: "An arrival that won’t come. The variable is the time it was due, such as 8:52 PM."))
            return ArrivalRow(
                id: id, route: route, badge: badge(item), headsign: headsign,
                detail: detail, status: detail,
                tone: .early,
                minutes: "—", minutesNumber: nil, minutesTone: .muted, isCanceled: true,
                spoken: .canceled(scheduled: scheduled, skipped: skipped),
                locale: locale
            )
        default:
            break
        }

        let shown = time(item.predictedTime ?? item.scheduledTime)
        let status: String
        let tone: ArrivalTone
        switch item.status {
        case let .early(m):
            status = locale.text(Words("\(Int(m)) min early", comment: "How early a bus is running, abbreviated."))
            tone = .early
        case let .late(m):
            status = locale.text(Words("\(Int(m)) min late", comment: "How late a bus is running, abbreviated."))
            tone = .late
        case .onTime:
            status = locale.text(Words("on time", comment: "A bus running on schedule, from real-time data."))
            tone = .onTime
        case let .frequent(every):
            status = locale.text(Words("every \(Int(every)) min", comment: "A route that runs on a frequency rather than a timetable, abbreviated."))
            tone = .scheduled
        case .scheduled, .canceled, .skipped:
            status = locale.text(Words("scheduled", comment: "An arrival time from the timetable, with no real-time data."))
            tone = .scheduled
        }
        return ArrivalRow(
            id: id, route: route, badge: badge(item), headsign: headsign,
            detail: locale.text(Words("\(shown) · \(status)", comment: "An arrival’s time, then how it’s running: “8:52 PM · 3 min late”.")),
            status: status,
            tone: tone,
            minutes: due
                ? locale.text(Words("now", comment: "A bus arriving now (or that just left)."))
                : locale.text(Words("\(away) min", comment: "Minutes until a bus comes, abbreviated.")),
            minutesNumber: due ? nil : away.formatted(.number.locale(locale)),
            minutesTone: tone, isCanceled: false,
            spoken: .active(minutesUntil: away, status: item.status),
            locale: locale
        )
    }

    private func badge(_ item: ArrivalItem) -> RouteBadgeColors? {
        guard let background = item.routeColor.flatMap(RGB.init(hex:)) else { return nil }
        // The agency's text colour if it's readable (WCAG AA), or whichever
        // of black and white reads better on the background.
        let readable: RGB = background.luminance > 0.179 ? .black : .white
        let text = item.routeTextColor.flatMap(RGB.init(hex:))
            .flatMap { $0.contrast(with: background) >= 4.5 ? $0 : nil }
            ?? readable
        return RouteBadgeColors(background: background, text: text)
    }
}

extension FeedStatus {
    /// The agency's time zone (the phone's, if the feed's is unknown): its
    /// times and service days are in it.
    var timeZone: TimeZone { TimeZone(identifier: timezone) ?? .current }
}
