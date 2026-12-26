package app.aeronote.ui.components

import android.os.Build
import android.view.HapticFeedbackConstants
import android.view.View
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalView

/**
 * Tactile feedback helpers that respect Android's system touch-feedback setting
 * while falling back cleanly on devices without newer waveform constants.
 */
@Immutable
class OrbitHaptics(private val view: View) {
    fun tick() {
        view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
    }

    fun toggle(enabled: Boolean) {
        val performed = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            view.performHapticFeedback(
                if (enabled) HapticFeedbackConstants.TOGGLE_ON
                else HapticFeedbackConstants.TOGGLE_OFF,
            )
        } else {
            false
        }
        if (!performed) tick()
    }

    fun confirm() {
        val performed = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
            view.performHapticFeedback(HapticFeedbackConstants.CONFIRM)
        if (!performed) tick()
    }

    fun reject() {
        val performed = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
            view.performHapticFeedback(HapticFeedbackConstants.REJECT)
        if (!performed) view.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
    }
}

@Composable
fun rememberOrbitHaptics(): OrbitHaptics {
    val view = LocalView.current
    return remember(view) { OrbitHaptics(view) }
}
