package app.aeronote.ui.components

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.material3.LinearWavyProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp

/**
 * Native Material 3 Expressive (`material3 1.5.0`) wavy indeterminate sync progress indicator.
 */
@Composable
fun WavySyncBar(
    modifier: Modifier = Modifier,
    color: Color = MaterialTheme.colorScheme.primary,
    trackColor: Color = color.copy(alpha = 0.22f),
) {
    LinearWavyProgressIndicator(
        modifier = modifier
            .fillMaxWidth()
            .height(12.dp),
        color = color,
        trackColor = trackColor,
        wavelength = 24.dp,
    )
}
