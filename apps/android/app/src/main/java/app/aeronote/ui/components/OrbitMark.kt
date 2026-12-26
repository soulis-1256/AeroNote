package app.aeronote.ui.components

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlin.math.hypot

/**
 * Canonical AeroNote "Free flight" brand mark with rounded even-odd ink cutouts.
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

        fun Path.addCapsuleCutout(x1: Float, y1: Float, x2: Float, y2: Float, r: Float) {
            val dx = x2 - x1
            val dy = y2 - y1
            val len = hypot(dx, dy)
            val tx = dx / len
            val ty = dy / len
            // Right-hand unit normal
            val nx = -ty
            val ny = tx
            val k = 0.5522848f * r

            val a1x = x1 - nx * r
            val a1y = y1 - ny * r
            val a2x = x2 - nx * r
            val a2y = y2 - ny * r
            val b2x = x2 + nx * r
            val b2y = y2 + ny * r
            val b1x = x1 + nx * r
            val b1y = y1 + ny * r

            val cap2x = x2 + tx * r
            val cap2y = y2 + ty * r
            val cap1x = x1 - tx * r
            val cap1y = y1 - ty * r

            moveTo(x(a1x), y(a1y))
            lineTo(x(a2x), y(a2y))
            // Semicircle around (x2, y2)
            cubicTo(
                x(a2x + tx * k), y(a2y + ty * k),
                x(cap2x - nx * k), y(cap2y - ny * k),
                x(cap2x), y(cap2y),
            )
            cubicTo(
                x(cap2x + nx * k), y(cap2y + ny * k),
                x(b2x + tx * k), y(b2y + ty * k),
                x(b2x), y(b2y),
            )
            lineTo(x(b1x), y(b1y))
            // Semicircle around (x1, y1)
            cubicTo(
                x(b1x - tx * k), y(b1y - ty * k),
                x(cap1x + nx * k), y(cap1y + ny * k),
                x(cap1x), y(cap1y),
            )
            cubicTo(
                x(cap1x - nx * k), y(cap1y - ny * k),
                x(a1x - tx * k), y(a1y - ty * k),
                x(a1x), y(a1y),
            )
            close()
        }

        val path = Path().apply {
            fillType = PathFillType.EvenOdd
            // Flowing sheet silhouette: M8 111 C39 88 17 42 47 23 L119 11 C89 30 111 76 80 99 Z
            moveTo(x(8f), y(111f))
            cubicTo(x(39f), y(88f), x(17f), y(42f), x(47f), y(23f))
            lineTo(x(119f), y(11f))
            cubicTo(x(89f), y(30f), x(111f), y(76f), x(80f), y(99f))
            close()
            // Two rounded ink line cutouts matching hero 26A strokes
            addCapsuleCutout(49f, 47f, 88f, 40.5f, 4.25f)
            addCapsuleCutout(46f, 66f, 73f, 61.5f, 4.25f)
        }
        drawPath(path = path, color = color)
    }
}
