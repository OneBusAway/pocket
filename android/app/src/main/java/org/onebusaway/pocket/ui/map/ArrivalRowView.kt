package org.onebusaway.pocket.ui.map

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import org.onebusaway.pocket.R
import org.onebusaway.pocket.model.ArrivalRow
import org.onebusaway.pocket.model.RouteBadgeColors
import org.onebusaway.pocket.ui.isLargeText
import org.onebusaway.pocket.ui.theme.pocketColors

/** A route's name in its colours: "E Line" on red. */
@Composable
fun RouteBadge(route: String, colors: RouteBadgeColors?, modifier: Modifier = Modifier, dimmed: Boolean = false) {
    val fontScale = LocalDensity.current.fontScale.coerceIn(1f, 2f)
    // Routes without a colour of their own: the reverse of the text.
    val background = colors?.let { Color(it.background.argb) } ?: MaterialTheme.colorScheme.onSurface
    val text = colors?.let { Color(it.text.argb) } ?: MaterialTheme.colorScheme.surface
    // A route name reads left to right even in Arabic and Persian.
    CompositionLocalProvider(LocalLayoutDirection provides LayoutDirection.Ltr) {
        Box(
            modifier
                .alpha(if (dimmed) 0.45f else 1f)
                // At most this wide (a long name wraps, then ends in "…"), so
                // the headsign beside it keeps room.
                .widthIn(min = 52.dp, max = 80.dp * fontScale)
                .heightIn(min = 28.dp * fontScale)
                .background(background, RoundedCornerShape(6.dp))
                .padding(horizontal = 6.dp, vertical = 2.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                route,
                color = text,
                style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.Bold),
                textAlign = TextAlign.Center,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/** "4 min" with the number large: the unit may come before or after it, so the number is found in the translated text. */
@Composable
fun MinutesText(row: ArrivalRow, modifier: Modifier = Modifier) {
    val number = row.minutesNumber
    val start = number?.let { row.minutes.indexOf(it) } ?: -1
    val big = MaterialTheme.typography.titleLarge.toSpanStyle().copy(fontWeight = FontWeight.SemiBold)
    val small = MaterialTheme.typography.labelMedium.toSpanStyle().copy(fontWeight = FontWeight.Medium)
    val text = buildAnnotatedString {
        if (number == null || start < 0) {
            withStyle(big) { append(row.minutes) }
        } else {
            withStyle(small) { append(row.minutes.substring(0, start)) }
            withStyle(big) { append(number) }
            withStyle(small) { append(row.minutes.substring(start + number.length)) }
        }
    }
    Text(
        text,
        color = pocketColors.tone(row.minutesTone),
        maxLines = 1,
        softWrap = false,
        style = MaterialTheme.typography.titleLarge.copy(fontFeatureSettings = "tnum"),
        modifier = modifier,
    )
}

/** One bus: badge, where it's going, when, and how it's running. TalkBack reads it as one sentence. */
@Composable
fun ArrivalRowView(row: ArrivalRow, modifier: Modifier = Modifier) {
    val semantics = modifier
        .fillMaxWidth()
        .padding(vertical = 6.dp)
        .clearAndSetSemantics { contentDescription = row.accessibilityLabel }
    if (isLargeText()) {
        // Too big for one line: badge and minutes, then the words.
        Column(semantics, verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                RouteBadge(row.route, row.badge, dimmed = row.isCanceled)
                Spacer(Modifier.weight(1f).width(4.dp))
                MinutesText(row)
            }
            Words(row, maxLines = Int.MAX_VALUE)
        }
    } else {
        Row(semantics, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            RouteBadge(row.route, row.badge, dimmed = row.isCanceled)
            Box(Modifier.weight(1f)) { Words(row, maxLines = 2) }
            MinutesText(row)
        }
    }
}

@Composable
private fun Words(row: ArrivalRow, maxLines: Int) {
    Column {
        Text(
            row.headsign,
            style = MaterialTheme.typography.bodyLarge,
            textDecoration = if (row.isCanceled) TextDecoration.LineThrough else null,
            color = if (row.isCanceled) pocketColors.secondaryText else MaterialTheme.colorScheme.onSurface,
            maxLines = maxLines,
            overflow = TextOverflow.Ellipsis,
        )
        Text(row.detail, style = MaterialTheme.typography.bodySmall, color = pocketColors.tone(row.tone))
    }
}

/** "All", then a chip per route; any number of routes can be on. */
@Composable
fun RouteFilter(routes: List<String>, picked: Set<String>, onToggle: (String?) -> Unit, modifier: Modifier = Modifier) {
    val label = stringResource(R.string.filter_by_route)
    val chips = @Composable {
        Chip(stringResource(R.string.route_all), stringResource(R.string.route_all_spoken), picked.isEmpty(), "route-all") { onToggle(null) }
        routes.forEach { route ->
            Chip(route, stringResource(R.string.route_spoken, route), route in picked, "route-$route") { onToggle(route) }
        }
    }
    val container = modifier.fillMaxWidth().semantics { contentDescription = label }
    // One scrolling row, or, when the text is very large, wrapped onto as many lines as it takes.
    if (isLargeText()) {
        FlowRow(container, horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) { chips() }
    } else {
        Row(container.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) { chips() }
    }
}

@Composable
private fun Chip(title: String, spoken: String, isOn: Boolean, tag: String, onClick: () -> Unit) {
    Box(
        Modifier
            .heightIn(min = 48.dp)
            .background(if (isOn) pocketColors.brandFill else pocketColors.card, CircleShape)
            .selectable(selected = isOn, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = spoken; testTagsAsResourceId = true }
            .testTag(tag)
            .padding(horizontal = 16.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            title,
            style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
            color = if (isOn) pocketColors.onBrandFill else MaterialTheme.colorScheme.onSurface,
        )
    }
}
