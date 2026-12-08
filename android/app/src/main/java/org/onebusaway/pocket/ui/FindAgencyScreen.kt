package org.onebusaway.pocket.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import java.util.Locale
import org.onebusaway.pocket.R
import org.onebusaway.pocket.core.CatalogFeed
import org.onebusaway.pocket.model.AppModel
import org.onebusaway.pocket.ui.theme.pocketColors

/**
 * "Find Your Agency": pick from the list of agencies' public feeds that
 * comes with the app, or go on to paste links.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FindAgencyScreen(app: AppModel) {
    BackHandler(onBack = app::backToWelcome)
    var query by rememberSaveable { mutableStateOf("") }
    val locale = LocalConfiguration.current.locales[0]
    val focusManager = LocalFocusManager.current
    val agencies = remember(query, locale) { app.agencies(query, locale.country.ifEmpty { null }) }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.agencies_title), modifier = Modifier.semantics { heading() }) },
                navigationIcon = {
                    IconButton(onClick = app::backToWelcome, modifier = Modifier.testTag("agencies-cancel")) {
                        Icon(Icons.Default.Close, contentDescription = stringResource(R.string.cancel))
                    }
                },
            )
        },
    ) { padding ->
        LazyColumn(Modifier.fillMaxSize().padding(padding).imePadding()) {
            item(key = "search") {
                OutlinedTextField(
                    value = query,
                    onValueChange = { query = it },
                    label = { Text(stringResource(R.string.agencies_search)) },
                    leadingIcon = { Icon(Icons.Default.Search, contentDescription = null) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(
                        capitalization = KeyboardCapitalization.Words,
                        autoCorrectEnabled = false,
                        imeAction = ImeAction.Search,
                    ),
                    // The list is already narrowed: Search puts the keyboard away.
                    keyboardActions = KeyboardActions(onSearch = { focusManager.clearFocus() }),
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp).testTag("agency-search"),
                )
            }
            items(agencies, key = { it.id }) { agency ->
                AgencyRow(agency, locale, onClick = { app.choose(agency) })
                HorizontalDivider(Modifier.padding(start = 20.dp))
            }
            if (agencies.isEmpty()) {
                item(key = "none") {
                    Text(
                        stringResource(R.string.agencies_none, query.trim()),
                        style = MaterialTheme.typography.bodyMedium,
                        color = pocketColors.secondaryText,
                        modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp).testTag("agencies-none"),
                    )
                }
            }
            item(key = "enter-links") {
                Column(Modifier.padding(horizontal = 20.dp, vertical = 16.dp)) {
                    Text(
                        stringResource(R.string.agencies_missing_header),
                        style = MaterialTheme.typography.titleSmall,
                        color = pocketColors.secondaryText,
                        modifier = Modifier.padding(bottom = 8.dp).semantics { heading() },
                    )
                    SecondaryButton(onClick = app::showFeedForm, modifier = Modifier.testTag("enter-links")) {
                        Text(stringResource(R.string.agencies_enter_links))
                    }
                    Text(
                        stringResource(R.string.agencies_footer),
                        style = MaterialTheme.typography.bodySmall,
                        color = pocketColors.secondaryText,
                        modifier = Modifier.padding(top = 8.dp),
                    )
                }
            }
        }
    }
}

/** An agency, where it is, and whether it only has a schedule, or real-time for a key. */
@Composable
private fun AgencyRow(agency: CatalogFeed, locale: Locale, onClick: () -> Unit) {
    // "Boston, Massachusetts, United States".
    val country = Locale("", agency.country).getDisplayCountry(locale).ifEmpty { agency.country }
    val place = listOf(agency.place, country).filter { it.isNotEmpty() }.joinToString(", ")
    Column(
        Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button, onClick = onClick)
            .heightIn(min = 56.dp)
            .padding(horizontal = 20.dp, vertical = 10.dp)
            .semantics(mergeDescendants = true) {}
            .testTag("agency-${agency.id}"),
    ) {
        Text(agency.name, style = MaterialTheme.typography.bodyLarge)
        Text(place, style = MaterialTheme.typography.bodySmall, color = pocketColors.secondaryText)
        if (!agency.hasRealtime) {
            Text(
                stringResource(if (agency.keyedRealtime != null) R.string.agencies_keyed else R.string.agencies_schedule_only),
                style = MaterialTheme.typography.bodySmall,
                color = pocketColors.secondaryText,
            )
        }
    }
}
