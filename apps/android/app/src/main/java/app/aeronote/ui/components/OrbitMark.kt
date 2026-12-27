package app.aeronote.ui.components

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

private val FolioCoral = Color(0xFFFF7754)
private val FolioMarigold = Color(0xFFFFC243)
private val FolioCobalt = Color(0xFF3D4DE5)

/**
 * Canonical AeroNote "Folio" brand mark:
 * - Default Cobalt theme (`tint == null`): vanilla 3-color SVG (`#FF7754` coral, `#FFC243` marigold,
 *   `#3D4DE5` cobalt, and white bookmark notch) matching `assets/aeronote-logo.svg`.
 * - Material You (`tint != null`): monochrome Folio silhouette tinted to the active dynamic accent.
 */
@Composable
fun OrbitMark(
    modifier: Modifier = Modifier,
    size: Dp = 28.dp,
    tint: Color? = null,
) {
    Canvas(modifier = modifier.size(size)) {
        val s = minOf(this.size.width, this.size.height) / 128f
        val ox = (this.size.width - 128f * s) / 2f
        val oy = (this.size.height - 128f * s) / 2f

        if (tint != null) {
            fun x(v: Float) = ox + v * s
            fun y(v: Float) = oy + v * s

            val path = Path().apply {
                moveTo(x(6f), y(48f))
                quadraticTo(x(4f), y(40f), x(12f), y(38f))
                lineTo(x(17f), y(36f))
                lineTo(x(27f), y(93f))
                close()

                moveTo(x(24f), y(29f))
                quadraticTo(x(22f), y(20f), x(31f), y(18f))
                lineTo(x(42f), y(16f))
                lineTo(x(32f), y(81f))
                close()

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
            drawPath(path = path, color = tint)
            return@Canvas
        }

        withTransform({
            translate(left = ox, top = oy)
            scale(scaleX = s, scaleY = s, pivot = Offset.Zero)
            // Exact SVG outer transform: translate(64 64) scale(0.92) translate(-61.5 -67.4) translate(3 5)
            translate(left = 64f, top = 64f)
            scale(scaleX = 0.92f, scaleY = 0.92f, pivot = Offset.Zero)
            translate(left = -58.5f, top = -62.4f)
        }) {
            val pivot = Offset(64f, 84f)
            val cardTopLeft = Offset(34f, 12f)
            val cardSize = Size(70f, 96f)
            val cardRadius = CornerRadius(13f, 13f)

            withTransform({ rotate(degrees = -40f, pivot = pivot) }) {
                drawRoundRect(
                    color = FolioCoral,
                    topLeft = cardTopLeft,
                    size = cardSize,
                    cornerRadius = cardRadius,
                )
            }
            withTransform({ rotate(degrees = -12f, pivot = pivot) }) {
                drawRoundRect(
                    color = FolioMarigold,
                    topLeft = cardTopLeft,
                    size = cardSize,
                    cornerRadius = cardRadius,
                )
            }
            withTransform({ rotate(degrees = 16f, pivot = pivot) }) {
                drawRoundRect(
                    color = FolioCobalt,
                    topLeft = cardTopLeft,
                    size = cardSize,
                    cornerRadius = cardRadius,
                )
                val notch = Path().apply {
                    moveTo(75f, 12f)
                    lineTo(91f, 12f)
                    lineTo(91f, 44f)
                    lineTo(83f, 38f)
                    lineTo(75f, 44f)
                    close()
                }
                drawPath(path = notch, color = Color.White)
            }
        }
    }
}
