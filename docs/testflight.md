# OneBusAway Pocket on TestFlight

What App Store Connect asks for before a public (external) TestFlight beta
of the iPhone app. Building and uploading are in
[`ios/README.md`](../ios/README.md#releasing-to-testflight).

## Test information

**Beta app description**

> OneBusAway Pocket shows every bus stop in your city on a map, with
> real-time arrivals read straight from your transit agency's public feeds.
> No account, no server. Try it with Seattle's King County Metro, already
> set up, or enter your own agency's GTFS links.

**What to test**

> - Set up with "Try It with Seattle", or your own agency's feeds.
> - Tap stops on the map and check the arrival times, and any service
>   alerts, against the stop's signs or your agency's own app.
> - Save stops, and add the widget to your Home Screen or Lock Screen.
> - Tell us about anything confusing, wrong, or hard to read, including
>   with VoiceOver or large text, and in your language.
>
> Known gaps: trips the agency adds outside its schedule don't show. Translations other than English are
> machine-made.

**Feedback email**: an address the team reads. Testers can also send
feedback with screenshots from TestFlight, or open an issue on GitHub
(Settings → Report a Problem).

**Privacy policy URL**: <https://github.com/OneBusAway/pocket/blob/main/PRIVACY.md>

**Marketing URL** (optional): <https://github.com/OneBusAway/pocket>

## Beta App Review

**Sign-in required**: no.

**Review notes**

> No account is needed. On the first screen, tap "Try It with Seattle": the
> app downloads King County Metro’s public schedule and builds a map of its
> stops, which takes a little while. Tap any stop for its next
> buses. Location is optional; without it, the map shows the whole
> agency’s area. The app talks only to the agency’s own servers.

## Export compliance

The app uses only Apple's HTTPS, so it declares
`ITSAppUsesNonExemptEncryption = NO` (the app target's `INFOPLIST_KEY_ITSAppUsesNonExemptEncryption`
build setting, in `ios/OBAPocket.xcodeproj`) and App Store
Connect doesn't ask for each build.
