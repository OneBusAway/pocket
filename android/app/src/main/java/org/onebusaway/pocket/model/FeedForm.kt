package org.onebusaway.pocket.model

import java.net.URI
import org.onebusaway.pocket.R
import org.onebusaway.pocket.core.CatalogFeed
import org.onebusaway.pocket.core.FeedConfig
import org.onebusaway.pocket.core.FeedKey
import org.onebusaway.pocket.core.KeyPlacement
import org.onebusaway.pocket.core.RealtimeFeeds
import org.onebusaway.pocket.core.configWithRealtime
import org.onebusaway.pocket.core.swiftlyAgency
import org.onebusaway.pocket.core.swiftlyRealtime

/** The fields of "Your Agency's Feeds" and Settings' "Real-Time", in the order they're shown. */
enum class FeedField { StaticUrl, TripUpdatesUrl, AlertsUrl, SwiftlyAgency, Key, KeyName }

/**
 * An agency's real-time: its links and the key they need, or its name at
 * Swiftly and a key. Part of "Your Agency's Feeds", and all of Settings'
 * "Real-Time".
 */
data class RealtimeForm(
    val source: Source = Source.Links,
    val tripUpdatesUrl: String = "",
    val alertsUrl: String = "",
    /** Swiftly's name for the agency: "nctd". */
    val swiftlyAgency: String = "",
    /** Whichever [source] is chosen: switching keeps a key already pasted. */
    val key: String = "",
    val keyName: String = "",
    val keyPlacement: KeyPlacement = KeyPlacement.HEADER,
) {
    enum class Source {
        /** The rider pastes the links. */
        Links,

        /** Swiftly hosts the feeds: its name for the agency says where. */
        Swiftly,
    }

    /** The fields [source] shows, in order. */
    val fields: List<FeedField>
        get() = when (source) {
            Source.Links -> listOf(FeedField.TripUpdatesUrl, FeedField.AlertsUrl, FeedField.Key, FeedField.KeyName)
            Source.Swiftly -> listOf(FeedField.SwiftlyAgency, FeedField.Key)
        }

    /** Each problem, by field, as a string resource. Only the chosen [source]'s fields count. */
    val errors: Map<FeedField, Int>
        get() {
            val errors = mutableMapOf<FeedField, Int>()
            val hasKey = key.isNotBlank()
            when (source) {
                Source.Links -> {
                    val hasLink = tripUpdatesUrl.isNotBlank() || alertsUrl.isNotBlank()
                    if (tripUpdatesUrl.isNotBlank() && !isWebAddress(tripUpdatesUrl)) {
                        errors[FeedField.TripUpdatesUrl] = R.string.feed_error_not_a_link
                    }
                    if (alertsUrl.isNotBlank() && !isWebAddress(alertsUrl)) {
                        errors[FeedField.AlertsUrl] = R.string.feed_error_not_a_link
                    }
                    val hasName = keyName.isNotBlank()
                    if (hasName && !hasKey) errors[FeedField.Key] = R.string.feed_error_key_missing
                    if (!hasName && hasKey) errors[FeedField.KeyName] = R.string.feed_error_key_name_missing
                    // A key is only ever sent to real-time links.
                    if (hasKey && !hasLink) errors[FeedField.TripUpdatesUrl] = R.string.feed_error_key_needs_link
                }
                Source.Swiftly -> {
                    val hasAgency = swiftlyAgency.isNotBlank()
                    if (hasKey && !hasAgency) errors[FeedField.SwiftlyAgency] = R.string.feed_error_swiftly_agency_missing
                    if (hasAgency && !hasKey) errors[FeedField.Key] = R.string.feed_error_swiftly_key_missing
                }
            }
            return errors
        }

    /** The real-time to set up (none, with everything empty), once the form has no errors. */
    val feeds: RealtimeFeeds?
        get() {
            if (errors.isNotEmpty()) return null
            return when (source) {
                Source.Links -> RealtimeFeeds(
                    optional(tripUpdatesUrl),
                    optional(alertsUrl),
                    if (key.isBlank()) null else FeedKey(keyPlacement, keyName.trim(), key.trim()),
                )
                Source.Swiftly ->
                    if (swiftlyAgency.isBlank()) RealtimeFeeds(null, null, null) else swiftlyRealtime(swiftlyAgency, key)
            }
        }

    companion object {
        /**
         * The form for [config], an agency already set up: its links and key,
         * or its name at Swiftly if its real-time is exactly Swiftly's. With
         * no Trip Updates yet, [catalog]'s (the agency's entry in the list that
         * comes with the app, when its real-time needs a key) is filled in,
         * all but the key.
         */
        fun of(config: FeedConfig, catalog: CatalogFeed? = null): RealtimeForm {
            val key = config.realtimeKey
            val keyed = catalog?.keyedRealtime
            // Service Alerts that need no key may be set up already.
            if (config.tripUpdatesUrl == null && key == null && keyed != null) {
                return RealtimeForm(
                    tripUpdatesUrl = keyed.tripUpdatesUrl,
                    alertsUrl = (config.alertsUrl ?: keyed.alertsUrl).orEmpty(),
                    keyName = keyed.name,
                    keyPlacement = keyed.placement,
                )
            }
            val links = RealtimeForm(
                tripUpdatesUrl = config.tripUpdatesUrl.orEmpty(),
                alertsUrl = config.alertsUrl.orEmpty(),
                key = key?.value.orEmpty(),
                keyName = key?.name.orEmpty(),
                keyPlacement = key?.placement ?: KeyPlacement.HEADER,
            )
            // Shown as Swiftly only if saving it unchanged would keep these
            // very links: an agency may have Swiftly's Trip Updates and its
            // own Service Alerts.
            val agency = config.tripUpdatesUrl?.let(::swiftlyAgency) ?: return links
            val swiftly = swiftlyRealtime(agency, key?.value.orEmpty())
            val sameKey = key != null && key.placement == swiftly.key?.placement &&
                key.name.equals(swiftly.key?.name, ignoreCase = true)
            val sameLinks = swiftly.tripUpdatesUrl == config.tripUpdatesUrl && swiftly.alertsUrl == config.alertsUrl
            return if (sameKey && sameLinks) links.copy(source = Source.Swiftly, swiftlyAgency = agency) else links
        }
    }
}

/** "Your Agency's Feeds": the links a rider pastes, and what's wrong with them. */
data class FeedForm(
    val staticUrl: String = "",
    val realtime: RealtimeForm = RealtimeForm(),
) {
    /** The fields shown, in the form's order. */
    val fields: List<FeedField> get() = listOf(FeedField.StaticUrl) + realtime.fields

    /** Each problem, by field, as a string resource. */
    val errors: Map<FeedField, Int>
        get() {
            val errors = mutableMapOf<FeedField, Int>()
            if (staticUrl.isBlank()) {
                errors[FeedField.StaticUrl] = R.string.feed_error_static_missing
            } else if (!isWebAddress(staticUrl)) {
                errors[FeedField.StaticUrl] = R.string.feed_error_not_a_link
            }
            return errors + realtime.errors
        }

    /**
     * The feeds to set up, once the form has no errors. The key goes with
     * the real-time links only: nothing here is sent to the schedule's.
     */
    val config: FeedConfig?
        get() {
            if (errors.isNotEmpty()) return null
            val feeds = realtime.feeds ?: return null
            return configWithRealtime(FeedConfig(staticUrl.trim(), null, emptyList()), feeds)
        }
}

private fun optional(text: String) = text.trim().ifEmpty { null }

private fun isWebAddress(text: String): Boolean {
    val uri = runCatching { URI(text.trim()) }.getOrNull() ?: return false
    val scheme = uri.scheme?.lowercase() ?: return false
    return (scheme == "https" || scheme == "http") && !uri.host.isNullOrEmpty()
}
