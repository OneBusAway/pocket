package org.onebusaway.pocket.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Error
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.error
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.runtime.CompositionLocalProvider
import org.onebusaway.pocket.R
import org.onebusaway.pocket.model.AppModel
import org.onebusaway.pocket.model.FeedForm
import org.onebusaway.pocket.model.FeedForm.Field
import org.onebusaway.pocket.ui.theme.pocketColors

/** "Your Agency's Feeds": paste the agency's GTFS links. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FeedFormScreen(app: AppModel, form: FeedForm, showsErrors: Boolean) {
    BackHandler(onBack = app::backToWelcome)
    val errors = if (showsErrors) form.errors else emptyMap()
    val focus = remember { Field.entries.associateWith { FocusRequester() } }
    val focusManager = LocalFocusManager.current
    // Bumped on each failed submit, to move to the first problem again.
    var failedSubmits by remember { mutableIntStateOf(0) }
    LaunchedEffect(failedSubmits) {
        if (failedSubmits == 0) return@LaunchedEffect
        Field.entries.firstOrNull { it in form.errors }?.let { focus.getValue(it).requestFocus() }
    }

    fun submit() {
        if (!app.submitFeeds()) failedSubmits += 1
    }

    @Composable
    fun field(field: Field, label: Int, value: String, placeholder: String, isUrl: Boolean = true, update: (String) -> FeedForm) {
        val last = field == Field.entries.last()
        LinkField(
            label = stringResource(label),
            value = value,
            onValueChange = { app.updateFeedForm(update(it)) },
            placeholder = placeholder,
            error = errors[field]?.let { stringResource(it) },
            isUrl = isUrl,
            imeAction = if (last) ImeAction.Done else ImeAction.Next,
            onImeAction = {
                if (last) focusManager.clearFocus() else focus.getValue(Field.entries[field.ordinal + 1]).requestFocus()
            },
            modifier = Modifier.focusRequester(focus.getValue(field)).testTag("field-${field.name}"),
        )
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.feeds_title), modifier = Modifier.semantics { heading() }) },
                navigationIcon = {
                    IconButton(onClick = app::backToWelcome) {
                        Icon(Icons.Default.Close, contentDescription = stringResource(R.string.cancel))
                    }
                },
            )
        },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                stringResource(R.string.feeds_intro),
                style = MaterialTheme.typography.bodyMedium,
                color = pocketColors.secondaryText,
            )
            SectionHeader(R.string.feeds_schedule_header)
            field(Field.StaticUrl, R.string.feeds_static_label, form.staticUrl, "https://…/gtfs.zip") { form.copy(staticUrl = it) }
            SectionHeader(R.string.feeds_realtime_header)
            field(Field.TripUpdatesUrl, R.string.feeds_trip_updates, form.tripUpdatesUrl, "https://…/tripupdates.pb") { form.copy(tripUpdatesUrl = it) }
            field(Field.AlertsUrl, R.string.feeds_alerts, form.alertsUrl, "https://…/alerts.pb") { form.copy(alertsUrl = it) }
            Footnote(R.string.feeds_realtime_footer)
            SectionHeader(R.string.feeds_key_header)
            field(Field.HeaderName, R.string.feeds_key_name, form.headerName, "x-api-key", isUrl = false) { form.copy(headerName = it) }
            field(Field.HeaderValue, R.string.feeds_key, form.headerValue, stringResource(R.string.feeds_key_placeholder), isUrl = false) {
                form.copy(headerValue = it)
            }
            Footnote(R.string.feeds_key_footer)
            // In the form rather than pinned below it, where it would cover
            // the fields at large text sizes.
            PrimaryButton(onClick = ::submit, modifier = Modifier.padding(vertical = 16.dp).testTag("submit-feeds")) {
                Text(stringResource(R.string.feeds_submit), textAlign = TextAlign.Center)
            }
        }
    }
}

@Composable
private fun SectionHeader(text: Int) {
    Text(
        stringResource(text),
        style = MaterialTheme.typography.titleSmall,
        color = pocketColors.secondaryText,
        modifier = Modifier.padding(top = 16.dp).semantics { heading() },
    )
}

@Composable
private fun Footnote(text: Int) {
    Text(stringResource(text), style = MaterialTheme.typography.bodySmall, color = pocketColors.secondaryText)
}

/** A labelled link (or key) field, with its problem below it. */
@Composable
private fun LinkField(
    label: String,
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    error: String?,
    isUrl: Boolean,
    imeAction: ImeAction,
    onImeAction: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val outerDirection = LocalLayoutDirection.current
    Column(Modifier.fillMaxWidth()) {
        OutlinedTextField(
            value = value,
            // Return moves on rather than ending up inside a link or key.
            onValueChange = { text -> onValueChange(text.filterNot { it == '\n' || it == '\r' }) },
            label = { Text(label) },
            placeholder = {
                // Links and keys read left to right in every language.
                CompositionLocalProvider(LocalLayoutDirection provides LayoutDirection.Ltr) { Text(placeholder) }
            },
            isError = error != null,
            maxLines = 4,
            textStyle = MaterialTheme.typography.bodyLarge.copy(textDirection = TextDirection.Ltr),
            keyboardOptions = KeyboardOptions(
                keyboardType = if (isUrl) KeyboardType.Uri else KeyboardType.Ascii,
                capitalization = KeyboardCapitalization.None,
                autoCorrectEnabled = false,
                imeAction = imeAction,
            ),
            keyboardActions = KeyboardActions(onAny = { onImeAction() }),
            modifier = modifier.fillMaxWidth().semantics { if (error != null) error(error) },
        )
        if (error != null) {
            CompositionLocalProvider(LocalLayoutDirection provides outerDirection) {
                androidx.compose.foundation.layout.Row(Modifier.padding(top = 4.dp)) {
                    Icon(
                        Icons.Default.Error,
                        contentDescription = null,
                        tint = pocketColors.early,
                        modifier = Modifier.padding(end = 6.dp),
                    )
                    Text(
                        error,
                        style = MaterialTheme.typography.bodySmall,
                        color = pocketColors.early,
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    )
                }
            }
        }
    }
}
