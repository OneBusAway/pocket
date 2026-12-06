package org.onebusaway.pocket.ui

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.widget.Toast
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.dp
import androidx.core.net.toUri
import org.onebusaway.pocket.R
import org.onebusaway.pocket.ui.theme.pocketColors

/**
 * The text is very large (the largest font sizes): stack what sits side by
 * side, and scroll buttons with the content rather than pinning them.
 */
@Composable
fun isLargeText(): Boolean = LocalDensity.current.fontScale >= 1.5f

/**
 * A scrolling screen with its buttons pinned below it, or, at the largest
 * text sizes (where pinned buttons would cover the screen), after its
 * content.
 */
@Composable
fun ScrollingScreen(
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
    actions: @Composable ColumnScope.() -> Unit,
) {
    if (isLargeText()) {
        Column(modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
            content()
            Column(Modifier.padding(top = 32.dp), content = actions)
        }
    } else {
        Column(modifier.fillMaxSize()) {
            Column(Modifier.weight(1f).verticalScroll(rememberScrollState()), content = content)
            Column(content = actions)
        }
    }
}

/** The big green button: "Try It with Seattle", "Show the Map". */
@Composable
fun PrimaryButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    content: @Composable () -> Unit,
) {
    Button(
        onClick = onClick,
        enabled = enabled,
        modifier = modifier.fillMaxWidth().heightIn(min = 52.dp),
        shape = RoundedCornerShape(14.dp),
        colors = ButtonDefaults.buttonColors(
            containerColor = pocketColors.brandFill,
            contentColor = pocketColors.onBrandFill,
        ),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 12.dp),
    ) { content() }
}

/** The lighter button beside or below it: "Find My Agency", "Cancel". */
@Composable
fun SecondaryButton(onClick: () -> Unit, modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    OutlinedButton(
        onClick = onClick,
        modifier = modifier.fillMaxWidth().heightIn(min = 52.dp),
        shape = RoundedCornerShape(14.dp),
        colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.onSurface),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 12.dp),
    ) { content() }
}

/** A card on the panel under the map: solid, so text over a bright map stays readable. */
@Composable
fun PanelCard(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Surface(
        modifier = modifier.fillMaxWidth(),
        color = pocketColors.card,
        shape = RoundedCornerShape(12.dp),
    ) {
        Column(verticalArrangement = Arrangement.Top, content = content)
    }
}

/** The bus from the app icon, on a 24-unit grid, as a path to stroke (with its two headlights to fill). */
fun busGlyph(size: Float): Pair<Path, Path> {
    val scale = size / 24f
    fun p(x: Float, y: Float) = Offset(x * scale, y * scale)
    val body = Path().apply {
        addRoundRect(RoundRect(Rect(p(4f, 3f), Size(16 * scale, 15 * scale)), CornerRadius(3 * scale)))
        moveTo(p(4f, 11f).x, p(4f, 11f).y); lineTo(p(20f, 11f).x, p(20f, 11f).y)
        moveTo(p(8f, 21f).x, p(8f, 21f).y); lineTo(p(9f, 18f).x, p(9f, 18f).y)
        moveTo(p(16f, 21f).x, p(16f, 21f).y); lineTo(p(15f, 18f).x, p(15f, 18f).y)
    }
    val lights = Path().apply {
        for (x in listOf(8.5f, 15.5f)) {
            addOval(Rect(center = p(x, 14.5f), radius = 0.9f * scale))
        }
    }
    return body to lights
}

/** Draws the bus glyph in a square of [size] at [topLeft]. */
fun DrawScope.drawBusGlyph(color: Color, size: Float, strokeWidth: Float, topLeft: Offset = Offset.Zero) {
    val (body, lights) = busGlyph(size)
    body.translate(topLeft)
    lights.translate(topLeft)
    drawPath(body, color, style = Stroke(width = strokeWidth, cap = StrokeCap.Round, join = StrokeJoin.Round))
    drawPath(lights, color)
}

/** The app icon, drawn: the bus on OBA green. Decorative. */
@Composable
fun AppIconTile(modifier: Modifier = Modifier) {
    val fill = pocketColors.brandFill
    Box(
        modifier
            .size(72.dp)
            .background(fill, RoundedCornerShape(18.dp))
            .clearAndSetSemantics {},
        contentAlignment = Alignment.Center,
    ) {
        Canvas(Modifier.size(40.dp)) {
            drawBusGlyph(Color.White, this.size.minDimension, 2.6.dp.toPx())
        }
    }
}

/** Opens [url] in the browser, or says no app can. */
fun Context.openLink(url: String) {
    try {
        startActivity(Intent(Intent.ACTION_VIEW, url.toUri()).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    } catch (e: ActivityNotFoundException) {
        Toast.makeText(this, R.string.no_browser, Toast.LENGTH_LONG).show()
    }
}

object Links {
    const val SOURCE = "https://github.com/OneBusAway/pocket"
    const val ISSUES = "https://github.com/OneBusAway/pocket/issues"
    const val PRIVACY = "https://github.com/OneBusAway/pocket/blob/main/PRIVACY.md"
    const val ONEBUSAWAY = "https://onebusaway.org"
    const val OSM_COPYRIGHT = "https://www.openstreetmap.org/copyright"
}
