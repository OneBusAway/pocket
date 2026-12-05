import Foundation
import OBAPocketCore
import Testing
@testable import OBAPocket

/// 2026-12-01 20:52 in Seattle.
let evening: Int64 = 1_796_187_120
let seattle = TimeZone(identifier: "America/Los_Angeles")!
let us = Locale(identifier: "en_US")

func item(
    route: String = "E Line",
    headsign: String = "Downtown Seattle",
    scheduled: Int64 = evening,
    predicted: Int64? = nil,
    minutes: Int64 = 0,
    status: ArrivalStatus = .scheduled,
    color: String? = nil,
    textColor: String? = nil,
    trip: String = UUID().uuidString
) -> ArrivalItem {
    ArrivalItem(
        tripId: trip, routeId: route, routeName: route,
        routeColor: color, routeTextColor: textColor, headsign: headsign,
        scheduledTime: scheduled, predictedTime: predicted,
        minutesUntil: minutes, status: status
    )
}

struct ArrivalRowTests {
    let formatter = ArrivalFormatter(timeZone: seattle, locale: us)

    /// "8:52 PM", spelled the way this locale does (iOS puts a narrow
    /// no-break space before PM).
    func time(_ unix: Int64) -> String { formatter.time(unix) }

    @Test func formatsTimesInTheAgencysZone() {
        #expect(time(evening).hasPrefix("8:52"))
        #expect(time(evening).hasSuffix("PM"))
    }

    @Test func aBusDueNowSaysNow() {
        let row = formatter.row(item(predicted: evening + 180, minutes: 0, status: .early(minutes: 3)))
        #expect(row.minutes == "now")
        #expect(row.minutesNumber == nil)
    }

    @Test func aBusThatJustLeftAlsoSaysNow() {
        #expect(formatter.row(item(minutes: -2)).minutes == "now")
    }

    @Test func minutesAway() {
        let row = formatter.row(item(minutes: 4, status: .onTime))
        #expect(row.minutes == "4 min")
        #expect(row.minutesNumber == "4")
        #expect(formatter.row(item(minutes: 1, status: .onTime)).minutes == "1 min")
    }

    @Test func earlyShowsThePredictedTimeAndHowEarly() {
        let predicted = evening + 60
        let row = formatter.row(item(scheduled: evening + 240, predicted: predicted, minutes: 1, status: .early(minutes: 3)))
        #expect(row.detail == "\(time(predicted)) · 3 min early")
        #expect(row.tone == .early)
        #expect(row.minutesTone == .early)
    }

    @Test func late() {
        let predicted = evening + 540
        let row = formatter.row(item(scheduled: evening + 360, predicted: predicted, minutes: 9, status: .late(minutes: 3)))
        #expect(row.detail == "\(time(predicted)) · 3 min late")
        #expect(row.tone == .late)
    }

    @Test func onTimeAndScheduled() {
        let onTime = formatter.row(item(predicted: evening, status: .onTime))
        #expect(onTime.detail == "\(time(evening)) · on time")
        #expect(onTime.tone == .onTime)
        let scheduled = formatter.row(item(status: .scheduled))
        #expect(scheduled.detail == "\(time(evening)) · scheduled")
        #expect(scheduled.tone == .scheduled)
    }

    @Test func frequentRoutesSayHowOften() {
        let row = formatter.row(item(status: .frequent(everyMinutes: 10)))
        #expect(row.detail == "\(time(evening)) · every 10 min")
        #expect(row.tone == .scheduled)
    }

    @Test func canceledIsStruckThroughWithNoMinutes() {
        let row = formatter.row(item(predicted: evening + 300, minutes: 20, status: .canceled))
        #expect(row.isCanceled)
        #expect(row.minutes == "—")
        #expect(row.minutesNumber == nil)
        #expect(row.detail == "Canceled · was \(time(evening))")
        #expect(row.tone == .early) // red
        #expect(row.minutesTone == .muted)
    }

    @Test func skippedStopsAreStruckThroughToo() {
        let row = formatter.row(item(minutes: 7, status: .skipped))
        #expect(row.isCanceled)
        #expect(row.detail == "Not stopping here · was \(time(evening))")
    }

    @Test func voiceOverReadsTheWholeRow() {
        let early = formatter.row(item(predicted: evening, minutes: 0, status: .early(minutes: 3)))
        #expect(early.accessibilityLabel == "E Line to Downtown Seattle, now, 3 minutes early")
        let one = formatter.row(item(route: "21", headsign: "Westwood Village", predicted: evening, minutes: 1, status: .late(minutes: 1)))
        #expect(one.accessibilityLabel == "21 to Westwood Village, in 1 minute, 1 minute late")
        let scheduled = formatter.row(item(route: "10", headsign: "Capitol Hill", minutes: 16))
        #expect(scheduled.accessibilityLabel == "10 to Capitol Hill, in 16 minutes, scheduled")
        let canceled = formatter.row(item(route: "D Line", headsign: "Uptown", minutes: 20, status: .canceled))
        #expect(canceled.accessibilityLabel == "D Line to Uptown, canceled, was due at \(time(evening))")
        let skipped = formatter.row(item(route: "C Line", headsign: "West Seattle", minutes: 7, status: .skipped))
        #expect(skipped.accessibilityLabel == "C Line to West Seattle, not stopping here, was due at \(time(evening))")
        let frequent = formatter.row(item(route: "Link", headsign: "Northgate", minutes: 5, status: .frequent(everyMinutes: 10)))
        #expect(frequent.accessibilityLabel == "Link to Northgate, in 5 minutes, every 10 minutes")
    }

    @Test func routeBadgeUsesTheAgencysColors() {
        let row = formatter.row(item(color: "B21E28", textColor: "FFFFFF"))
        #expect(row.badge == RouteBadgeColors(background: RGB(0xB2, 0x1E, 0x28), text: RGB(0xFF, 0xFF, 0xFF)))
    }

    @Test func routeBadgePicksReadableTextWhenTheAgencyGivesNone() {
        let dark = formatter.row(item(color: "1C1C1E")).badge
        #expect(dark?.text == RGB(0xFF, 0xFF, 0xFF))
        let yellow = formatter.row(item(color: "FDB71A")).badge
        #expect(yellow?.text == RGB(0, 0, 0))
    }

    @Test func routeBadgeReplacesAnUnreadableAgencyTextColor() {
        // White on yellow is about 1.5:1: use black instead.
        #expect(formatter.row(item(color: "FDB71A", textColor: "FFFFFF")).badge?.text == RGB(0, 0, 0))
        // Readable enough: the agency's choice stands.
        #expect(formatter.row(item(color: "B21E28", textColor: "FFFFEE")).badge?.text == RGB(0xFF, 0xFF, 0xEE))
    }

    @Test func routeBadgeFallsBackToTheDefaultForMissingOrBadColors() {
        #expect(formatter.row(item()).badge == nil)
        #expect(formatter.row(item(color: "zz")).badge == nil)
        #expect(formatter.row(item(color: "#B21E28")).badge?.background == RGB(0xB2, 0x1E, 0x28))
    }

    @Test func timesFollowTheRidersLocale() {
        #expect(ArrivalFormatter(timeZone: seattle, locale: Locale(identifier: "ja_JP")).time(evening) == "20:52")
        let arabic = ArrivalFormatter(timeZone: seattle, locale: Locale(identifier: "ar_EG")).time(evening)
        #expect(arabic.contains("٨:٥٢"))
        #expect(!arabic.contains("PM"))
    }

    @Test func rowsAreInTheRidersLanguage() {
        let arabic = ArrivalFormatter(timeZone: seattle, locale: Locale(identifier: "ar_EG"))
        let row = arabic.row(item(minutes: 4, status: .late(minutes: 3)))
        #expect(row.minutesNumber == "٤")
        #expect(row.minutes.contains("٤"))
        #expect(!row.minutes.contains("min"))
        #expect(row.accessibilityLabel.contains("E Line"))
        #expect(row.accessibilityLabel.contains("Downtown Seattle"))
        #expect(!row.accessibilityLabel.contains("minutes"))
        #expect(arabic.row(item(minutes: 0)).minutes != "now")

        let japanese = ArrivalFormatter(timeZone: seattle, locale: Locale(identifier: "ja_JP"))
        let ja = japanese.row(item(minutes: 4, status: .early(minutes: 2)))
        #expect(ja.detail.hasPrefix("20:52"))
        #expect(!ja.detail.contains("early"))
        #expect(!ja.accessibilityLabel.contains(" to "))
    }

    @Test func pluralsFollowTheLanguagesRules() {
        let russian = ArrivalFormatter(timeZone: seattle, locale: Locale(identifier: "ru_RU"))
        let spoken = [1, 3, 5].map { russian.row(item(minutes: Int64($0), status: .onTime)).accessibilityLabel }
        // 1 минуту, 3 минуты, 5 минут: three forms, not just three numbers.
        #expect(Set(spoken.map { $0.filter { !$0.isNumber } }).count == 3)
    }

    @Test func rowsHaveStableDistinctIDs() {
        let a = formatter.row(item(trip: "t1"))
        let b = formatter.row(item(scheduled: evening + 3600, trip: "t1"))
        #expect(a.id != b.id)
        #expect(a.id == formatter.row(item(trip: "t1")).id)
    }
}
