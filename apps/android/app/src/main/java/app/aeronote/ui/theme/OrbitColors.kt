package app.aeronote.ui.theme

import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.pow
import kotlin.math.roundToInt
import kotlin.math.sin

// Cobalt-led Light Tokens (rooted in Folio #3D4DE5 cobalt, #FF7754 coral, #FFC243 marigold on warm paper)
val OrbitLightSurface = Color(0xFFFAF9F6)
val OrbitLightPanel = Color(0xFFF1EFEA)
val OrbitLightSoft = Color(0xFFE7E4DC)
val OrbitLightCode = Color(0xFFF2F0EB)
val OrbitLightSelect = Color(0xFFDCE3FF)
val OrbitLightInk = Color(0xFF18191D)
val OrbitLightMuted = Color(0xFF60626B)
val OrbitLightLine = Color(0xFFDFDCD4)
val OrbitLightAccent = Color(0xFF3D4DE5)
val OrbitLightOnAccent = Color(0xFFFFFFFF)
val OrbitLightGood = Color(0xFF146951)
val OrbitLightLeaf = Color(0xFFDAF2E7)
val OrbitLightForest = Color(0xFF1D5448)
val OrbitLightWarn = Color(0xFF9A5B00)
val OrbitLightWarnBg = Color(0xFFFFF4D9)
val OrbitLightDanger = Color(0xFFC42B2B)
val OrbitLightDangerBg = Color(0xFFFDE8E8)
val OrbitLightVaultStrip = Color(0xFFFFE6DE)

// Cobalt-led Dark Tokens (rooted in Folio #7A90FF cobalt, #FF7754 coral, #FFC243 marigold on neutral charcoal)
val OrbitDarkSurface = Color(0xFF141518)
val OrbitDarkPanel = Color(0xFF1C1D22)
val OrbitDarkSoft = Color(0xFF25272E)
val OrbitDarkCode = Color(0xFF1A1C21)
val OrbitDarkSelect = Color(0xFF232D5C)
val OrbitDarkInk = Color(0xFFF3F2EE)
val OrbitDarkMuted = Color(0xFFA0A3AE)
val OrbitDarkLine = Color(0xFF2D2F38)
val OrbitDarkAccent = Color(0xFF7A90FF)
val OrbitDarkOnAccent = Color(0xFF0B102E)
val OrbitDarkGood = Color(0xFF7ED9B8)
val OrbitDarkLeaf = Color(0xFF1A3D33)
val OrbitDarkForest = Color(0xFFA8F0D5)
val OrbitDarkWarn = Color(0xFFFFC95C)
val OrbitDarkWarnBg = Color(0xFF362A14)
val OrbitDarkDanger = Color(0xFFFF8E8E)
val OrbitDarkDangerBg = Color(0xFF451F24)
val OrbitDarkVaultStrip = Color(0xFF331D18)

private const val LIGHT_TILE_L = 0.905
private const val LIGHT_TILE_C = 0.058
private const val DARK_TILE_L = 0.335
private const val DARK_TILE_C = 0.055

private fun oklchToLinearRgb(l: Double, c: Double, hueRad: Double): Triple<Double, Double, Double> {
    val a = c * cos(hueRad)
    val b = c * sin(hueRad)
    val lHat = l + 0.3963377774 * a + 0.2158037573 * b
    val mHat = l - 0.1055613458 * a - 0.0638541728 * b
    val sHat = l - 0.0894841775 * a - 1.2914855480 * b
    val lc = lHat * lHat * lHat
    val mc = mHat * mHat * mHat
    val sc = sHat * sHat * sHat
    return Triple(
        4.0767416621 * lc - 3.3077115913 * mc + 0.2309699292 * sc,
        -1.2684380046 * lc + 2.6097574011 * mc - 0.3413193965 * sc,
        -0.0041960863 * lc - 0.7034186147 * mc + 1.7076147010 * sc,
    )
}

private fun inSrgbGamut(rgb: Triple<Double, Double, Double>): Boolean =
    rgb.first in 0.0..1.0 && rgb.second in 0.0..1.0 && rgb.third in 0.0..1.0

private fun linearToSrgbByte(channel: Double): Int {
    val clamped = channel.coerceIn(0.0, 1.0)
    val encoded = if (clamped <= 0.0031308) {
        12.92 * clamped
    } else {
        1.055 * clamped.pow(1.0 / 2.4) - 0.055
    }
    return (encoded.coerceIn(0.0, 1.0) * 255.0).roundToInt().coerceIn(0, 255)
}

/**
 * Computes the gamut-fitted OKLCH note card ARGB color for an 8-bit hue slot (0..255).
 * Matches `aeronote_domain::note_tile_rgb` identically across Desktop and Android.
 */
fun noteTileArgb(hueIndex: Int, dark: Boolean): Int {
    val slot = hueIndex and 0xFF
    val l = if (dark) DARK_TILE_L else LIGHT_TILE_L
    val c = if (dark) DARK_TILE_C else LIGHT_TILE_C
    val hueRad = (slot.toDouble() / 256.0) * (2.0 * PI)
    var rgb = oklchToLinearRgb(l, c, hueRad)
    if (!inSrgbGamut(rgb)) {
        var lo = 0.0
        var hi = c
        repeat(10) {
            val mid = 0.5 * (lo + hi)
            val candidate = oklchToLinearRgb(l, mid, hueRad)
            if (inSrgbGamut(candidate)) {
                lo = mid
                rgb = candidate
            } else {
                hi = mid
            }
        }
    }
    val r = linearToSrgbByte(rgb.first)
    val g = linearToSrgbByte(rgb.second)
    val b = linearToSrgbByte(rgb.third)
    return (0xFF shl 24) or (r shl 16) or (g shl 8) or b
}

fun noteTileColor(hueIndex: Int, dark: Boolean): Color = Color(noteTileArgb(hueIndex, dark))

val OrbitLightColorScheme = lightColorScheme(
    primary = OrbitLightAccent,
    onPrimary = OrbitLightOnAccent,
    primaryContainer = OrbitLightSelect,
    onPrimaryContainer = OrbitLightInk,
    secondary = OrbitLightForest,
    onSecondary = Color.White,
    secondaryContainer = OrbitLightLeaf,
    onSecondaryContainer = OrbitLightForest,
    tertiary = Color(0xFFD44E2D),
    onTertiary = Color.White,
    tertiaryContainer = Color(0xFFFFE4DC),
    onTertiaryContainer = Color(0xFF6B1E0B),
    background = OrbitLightSurface,
    onBackground = OrbitLightInk,
    surface = OrbitLightSurface,
    onSurface = OrbitLightInk,
    surfaceVariant = OrbitLightPanel,
    onSurfaceVariant = OrbitLightMuted,
    surfaceContainerLowest = OrbitLightCode,
    surfaceContainerLow = OrbitLightPanel,
    surfaceContainer = OrbitLightPanel,
    surfaceContainerHigh = OrbitLightSoft,
    surfaceContainerHighest = OrbitLightSoft,
    outline = OrbitLightMuted,
    outlineVariant = OrbitLightLine,
    error = OrbitLightDanger,
    onError = Color.White,
    errorContainer = OrbitLightDangerBg,
    onErrorContainer = OrbitLightDanger,
)

val OrbitDarkColorScheme = darkColorScheme(
    primary = OrbitDarkAccent,
    onPrimary = OrbitDarkOnAccent,
    primaryContainer = OrbitDarkSelect,
    onPrimaryContainer = OrbitDarkInk,
    secondary = OrbitDarkGood,
    onSecondary = Color(0xFF0A2A20),
    secondaryContainer = OrbitDarkLeaf,
    onSecondaryContainer = OrbitDarkForest,
    tertiary = Color(0xFFFF9678),
    onTertiary = Color(0xFF471509),
    tertiaryContainer = Color(0xFF54281C),
    onTertiaryContainer = Color(0xFFFFDBD1),
    background = OrbitDarkSurface,
    onBackground = OrbitDarkInk,
    surface = OrbitDarkSurface,
    onSurface = OrbitDarkInk,
    surfaceVariant = OrbitDarkPanel,
    onSurfaceVariant = OrbitDarkMuted,
    surfaceContainerLowest = OrbitDarkCode,
    surfaceContainerLow = OrbitDarkPanel,
    surfaceContainer = OrbitDarkPanel,
    surfaceContainerHigh = OrbitDarkSoft,
    surfaceContainerHighest = OrbitDarkSoft,
    outline = OrbitDarkMuted,
    outlineVariant = OrbitDarkLine,
    error = OrbitDarkDanger,
    onError = Color(0xFF5C0A0A),
    errorContainer = OrbitDarkDangerBg,
    onErrorContainer = OrbitDarkDanger,
)

@Immutable
data class OrbitExtendedColors(
    val isDark: Boolean,
    val vaultStrip: Color,
    val cardTagBg: Color,
    val tileInk: Color,
    val tileMuted: Color,
    val positive: Color,
    val positiveContainer: Color,
    val onPositiveContainer: Color,
    val warn: Color,
    val warnContainer: Color,
    val codeBg: Color,
    val codeKey: Color,
    val codeValue: Color,
    val codeCommand: Color,
    val codeIdentifier: Color,
) {
    fun tileColor(index: Int): Color = noteTileColor(index, isDark)

    /** Deterministic semantic dot accent for a tag, matching Desktop `OrbitTheme::tag_fg`. */
    fun tagDotColor(tag: String): Color {
        var h = 2166136261L
        for (ch in tag.lowercase()) {
            h = (h xor ch.code.toLong()) * 16777619L
        }
        val palette = if (isDark) {
            listOf(
                OrbitDarkAccent,
                OrbitDarkGood,
                OrbitDarkWarn,
                Color(0xFFFF9678),
                Color(0xFF8AA2FF),
            )
        } else {
            listOf(
                OrbitLightAccent,
                OrbitLightGood,
                OrbitLightWarn,
                Color(0xFFC84424),
                Color(0xFF2C3FD1),
            )
        }
        return palette[Math.floorMod(h.toInt(), palette.size)]
    }
}

val LightOrbitExtended = OrbitExtendedColors(
    isDark = false,
    vaultStrip = OrbitLightVaultStrip,
    cardTagBg = Color(0x66FAF9F6),
    tileInk = OrbitLightInk,
    tileMuted = Color(0xFF4B4D56),
    positive = OrbitLightGood,
    positiveContainer = OrbitLightLeaf,
    onPositiveContainer = OrbitLightForest,
    warn = OrbitLightWarn,
    warnContainer = OrbitLightWarnBg,
    codeBg = OrbitLightCode,
    codeKey = Color(0xFFC84424),
    codeValue = Color(0xFF995C00),
    codeCommand = Color(0xFF0E6B5E),
    codeIdentifier = Color(0xFF2C3FD1),
)

val DarkOrbitExtended = OrbitExtendedColors(
    isDark = true,
    vaultStrip = OrbitDarkVaultStrip,
    cardTagBg = Color(0x47141518),
    tileInk = OrbitDarkInk,
    tileMuted = Color(0xFFC8CBD4),
    positive = OrbitDarkGood,
    positiveContainer = OrbitDarkLeaf,
    onPositiveContainer = OrbitDarkForest,
    warn = OrbitDarkWarn,
    warnContainer = OrbitDarkWarnBg,
    codeBg = OrbitDarkCode,
    codeKey = Color(0xFFFF9678),
    codeValue = Color(0xFFFFD06B),
    codeCommand = Color(0xFF7ED9B8),
    codeIdentifier = Color(0xFF8AA2FF),
)

val LocalOrbitColors = staticCompositionLocalOf { LightOrbitExtended }
