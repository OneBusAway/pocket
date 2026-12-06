package org.onebusaway.pocket.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import org.onebusaway.pocket.R
import org.onebusaway.pocket.model.AppModel
import org.onebusaway.pocket.ui.theme.pocketColors

/** The first screen: try Seattle, or find your agency. */
@Composable
fun WelcomeScreen(app: AppModel) {
    ScrollingScreen(
        modifier = Modifier.safeDrawingPadding(),
        content = {
            Column(Modifier.fillMaxWidth().padding(start = 24.dp, end = 24.dp, top = 48.dp)) {
                AppIconTile(Modifier.padding(bottom = 20.dp))
                Text(
                    stringResource(R.string.app_full_name),
                    style = MaterialTheme.typography.titleSmall,
                    color = MaterialTheme.colorScheme.primary,
                )
                Text(
                    stringResource(R.string.welcome_headline),
                    style = MaterialTheme.typography.headlineLarge.copy(fontWeight = FontWeight.Bold),
                    modifier = Modifier.padding(top = 4.dp).semantics { heading() },
                )
                Text(
                    stringResource(R.string.welcome_body),
                    style = MaterialTheme.typography.bodyLarge,
                    color = pocketColors.secondaryText,
                    modifier = Modifier.padding(top = 16.dp),
                )
            }
        },
        actions = {
            Column(
                Modifier.padding(start = 24.dp, end = 24.dp, bottom = 16.dp, top = 8.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                PrimaryButton(onClick = app::trySeattle, modifier = Modifier.testTag("try-seattle")) {
                    Column(horizontalAlignment = Alignment.CenterHorizontally) {
                        Text(
                            stringResource(R.string.welcome_try_seattle),
                            style = MaterialTheme.typography.titleMedium,
                            textAlign = TextAlign.Center,
                        )
                        Text(
                            stringResource(R.string.welcome_try_seattle_detail),
                            style = MaterialTheme.typography.bodySmall,
                            textAlign = TextAlign.Center,
                        )
                    }
                }
                SecondaryButton(onClick = app::showAgencies, modifier = Modifier.testTag("find-agency")) {
                    Text(stringResource(R.string.welcome_find_agency), textAlign = TextAlign.Center)
                }
                FlowRow(
                    modifier = Modifier.fillMaxWidth().padding(top = 4.dp),
                    horizontalArrangement = Arrangement.Center,
                    itemVerticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        stringResource(R.string.welcome_already_have),
                        style = MaterialTheme.typography.bodySmall,
                        color = pocketColors.secondaryText,
                        textAlign = TextAlign.Center,
                    )
                    val action = stringResource(R.string.welcome_it_does_more_action)
                    TextButton(
                        onClick = { app.setWantMore(true) },
                        modifier = Modifier
                            .heightIn(min = 48.dp)
                            .testTag("want-more")
                            .semantics { onClick(label = action) { app.setWantMore(true); true } },
                    ) {
                        Text(stringResource(R.string.welcome_it_does_more), fontWeight = FontWeight.SemiBold)
                    }
                }
            }
        },
    )
}
