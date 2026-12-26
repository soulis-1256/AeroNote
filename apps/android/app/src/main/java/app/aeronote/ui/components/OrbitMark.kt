package app.aeronote.ui.components

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

/**
 * Canonical AeroNote "Folio" brand mark (fanned note cards with front bookmark cutout).
 */
@Composable
fun OrbitMark(
    modifier: Modifier = Modifier,
    size: Dp = 28.dp,
    color: Color = MaterialTheme.colorScheme.primary,
) {
    Canvas(modifier = modifier.size(size)) {
        val s = minOf(this.size.width, this.size.height) / 128f
        val ox = (this.size.width - 128f * s) / 2f
        val oy = (this.size.height - 128f * s) / 2f

        fun x(v: Float) = ox + v * s
        fun y(v: Float) = oy + v * s

        val path = Path().apply {
            // Left fanned card: M6 48 Q4 40 12 38 L17 36 27 93 Z
            moveTo(x(6f), y(48f))
            quadraticTo(x(4f), y(40f), x(12f), y(38f))
            lineTo(x(17f), y(36f))
            lineTo(x(27f), y(93f))
            close()

            // Middle fanned card: M24 29 Q22 20 31 18 L42 16 32 81 Z
            moveTo(x(24f), y(29f))
            quadraticTo(x(22f), y(20f), x(31f), y(18f))
            lineTo(x(42f), y(16f))
            lineTo(x(32f), y(81f))
            close()

            // Front bookmarked card
            moveTo(x(52f), y(18f))
            quadraticTo(x(54f), y(7f), x(65f), y(9f))
            lineTo(x(91f), y(14f))
            lineTo(x(85f), y(45f))
            lineTo(x(96f), y(39f))
            lineTo(x(103f), y(48f))
            lineTo(x(109f), y(17f))
            lineTo(x(113f), y(18f))
            quadraticTo(x(124f), y(20f), x(122f), y(31f))
            lineTo(x(108f), y(110f))
            quadraticTo(x(106f), y(121f), x(95f), y(119f))
            lineTo(x(49f), y(111f))
            quadraticTo(x(38f), y(109f), x(40f), y(98f))
            close()
        }
        drawPath(path = path, color = color)
    }
}
