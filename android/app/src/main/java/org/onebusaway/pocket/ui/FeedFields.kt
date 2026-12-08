package org.onebusaway.pocket.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material.icons.filled.Error
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalContext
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
import org.onebusaway.pocket.R
import org.onebusaway.pocket.core.KeyPlacement
import org.onebusaway.pocket.model.FeedField
import org.onebusaway.pocket.model.RealtimeForm
import org.onebusaway.pocket.ui.theme.pocketColors

/**
 * A form's fields, as the keyboard and a failed submit move between them:
 * [shown] in order, with the [errors] to show.
 */
class FormFields(
    val shown: List<FeedField>,
    val errors: Map<FeedField, Int>,
    val enabled: Boolean,
    private val focus: Map<FeedField, FocusRequester>,
) {
    fun focus(field: FeedField) = focus.getValue(field)
}

/**
 * The fields of a form showing [shown], whose [problems] show once
 * [showsErrors]. After each failed submit ([failedSubmits] counts them) the
 * first field with a problem takes focus.
 */
@Composable
fun rememberFormFields(
    shown: List<FeedField>,
    problems: Map<FeedField, Int>,
    showsErrors: Boolean,
    failedSubmits: Int,
    enabled: Boolean = true,
): FormFields {
    val focus = remember { FeedField.entries.associateWith { FocusRequester() } }
    LaunchedEffect(failedSubmits) {
        if (failedSubmits == 0) return@LaunchedEffect
        shown.firstOrNull { it in problems }?.let { focus.getValue(it).requestFocus() }
    }
    return FormFields(shown, if (showsErrors) problems else emptyMap(), enabled, focus)
}

/** One of a form's fields: Next on the keyboard goes to the one after it. */
@Composable
fun FormField(
    fields: FormFields,
    field: FeedField,
    label: Int,
    value: String,
    placeholder: String,
    isUrl: Boolean = true,
    onValueChange: (String) -> Unit,
) {
    val focusManager = LocalFocusManager.current
    val next = fields.shown.getOrNull(fields.shown.indexOf(field) + 1)
    LinkField(
        label = stringResource(label),
        value = value,
        onValueChange = onValueChange,
        placeholder = placeholder,
        error = fields.errors[field]?.let { stringResource(it) },
        isUrl = isUrl,
        enabled = fields.enabled,
        imeAction = if (next == null) ImeAction.Done else ImeAction.Next,
        onImeAction = { if (next == null) focusManager.clearFocus() else fields.focus(next).requestFocus() },
        modifier = Modifier.focusRequester(fields.focus(field)).testTag("field-${field.name}"),
    )
}

/**
 * An agency's real-time: links and the key they need, or its name at
 * Swiftly and a key. In "Your Agency's Feeds", and all of Settings'
 * "Real-Time". [keyInfoUrl] is where the agency gives out keys, if known.
 */
@Composable
fun ColumnScope.RealtimeFields(
    form: RealtimeForm,
    fields: FormFields,
    keyInfoUrl: String? = null,
    onChange: (RealtimeForm) -> Unit,
) {
    Choice(
        label = R.string.feeds_realtime_source,
        options = listOf(
            RealtimeForm.Source.Links to R.string.feeds_source_links,
            RealtimeForm.Source.Swiftly to R.string.feeds_source_swiftly,
        ),
        selected = form.source,
        enabled = fields.enabled,
        tag = "realtime-source",
    ) { onChange(form.copy(source = it)) }
    val key = @Composable {
        FormField(fields, FeedField.Key, R.string.feeds_key, form.key, stringResource(R.string.feeds_key_placeholder), isUrl = false) {
            onChange(form.copy(key = it))
        }
    }
    when (form.source) {
        RealtimeForm.Source.Links -> {
            FormField(fields, FeedField.TripUpdatesUrl, R.string.feeds_trip_updates, form.tripUpdatesUrl, "https://…/tripupdates.pb") {
                onChange(form.copy(tripUpdatesUrl = it))
            }
            FormField(fields, FeedField.AlertsUrl, R.string.feeds_alerts, form.alertsUrl, "https://…/alerts.pb") {
                onChange(form.copy(alertsUrl = it))
            }
            Footnote(R.string.feeds_realtime_footer)
            SectionHeader(R.string.feeds_key_header)
            key()
            FormField(fields, FeedField.KeyName, R.string.feeds_key_name, form.keyName, "x-api-key", isUrl = false) {
                onChange(form.copy(keyName = it))
            }
            Choice(
                label = R.string.feeds_key_placement,
                options = listOf(
                    KeyPlacement.HEADER to R.string.feeds_key_as_header,
                    KeyPlacement.QUERY to R.string.feeds_key_in_link,
                ),
                selected = form.keyPlacement,
                enabled = fields.enabled,
                tag = "key-placement",
            ) { onChange(form.copy(keyPlacement = it)) }
            Footnote(R.string.feeds_key_footer)
        }
        RealtimeForm.Source.Swiftly -> {
            FormField(fields, FeedField.SwiftlyAgency, R.string.feeds_swiftly_agency, form.swiftlyAgency, "", isUrl = false) {
                onChange(form.copy(swiftlyAgency = it))
            }
            key()
            Footnote(R.string.feeds_swiftly_footer)
            Footnote(R.string.feeds_realtime_footer)
        }
    }
    if (keyInfoUrl != null) GetAKeyLink(keyInfoUrl)
}

/** "Get a Key": opens the page where the agency gives out keys. */
@Composable
fun GetAKeyLink(url: String, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    TextButton(onClick = { context.openLink(url) }, modifier = modifier.heightIn(min = 48.dp).testTag("get-a-key")) {
        Text(stringResource(R.string.get_a_key))
        Icon(
            Icons.AutoMirrored.Filled.OpenInNew,
            contentDescription = null,
            modifier = Modifier.padding(start = 8.dp).size(18.dp),
        )
    }
}

/** One of a few [options], side by side under its [label]. */
@Composable
private fun <T> Choice(
    label: Int,
    options: List<Pair<T, Int>>,
    selected: T,
    enabled: Boolean,
    tag: String,
    onSelect: (T) -> Unit,
) {
    Column(Modifier.fillMaxWidth().padding(top = 4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(stringResource(label), style = MaterialTheme.typography.bodyMedium)
        SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
            options.forEachIndexed { index, (option, name) ->
                SegmentedButton(
                    selected = option == selected,
                    onClick = { onSelect(option) },
                    shape = SegmentedButtonDefaults.itemShape(index, options.size),
                    enabled = enabled,
                    modifier = Modifier.heightIn(min = 48.dp).testTag("$tag-$option"),
                ) { Text(stringResource(name), textAlign = TextAlign.Center) }
            }
        }
    }
}

@Composable
fun SectionHeader(text: Int) {
    Text(
        stringResource(text),
        style = MaterialTheme.typography.titleSmall,
        color = pocketColors.secondaryText,
        modifier = Modifier.padding(top = 16.dp).semantics { heading() },
    )
}

@Composable
fun Footnote(text: Int) {
    Text(stringResource(text), style = MaterialTheme.typography.bodySmall, color = pocketColors.secondaryText)
}

/** A labelled link (or key) field, with its problem below it. */
@Composable
fun LinkField(
    label: String,
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    error: String?,
    isUrl: Boolean,
    imeAction: ImeAction,
    onImeAction: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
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
            enabled = enabled,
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
                Row(Modifier.padding(top = 4.dp)) {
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
