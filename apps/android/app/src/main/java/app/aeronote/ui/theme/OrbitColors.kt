package app.aeronote.ui.theme

import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color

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

val OrbitLightTiles = listOf(
    Color(0xFFD6E0FF), // --tile0 cobalt sky
    Color(0xFFFFE399), // --tile1 marigold
    Color(0xFFFFCEC0), // --tile2 coral
    Color(0xFFC7ECD9), // --tile3 sage mint
    Color(0xFFEAE4D7), // --tile4 warm linen
)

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

val OrbitDarkTiles = listOf(
    Color(0xFF242F5C), // --tile0 deep cobalt
    Color(0xFF4D3D1C), // --tile1 deep marigold
    Color(0xFF542B22), // --tile2 deep coral
    Color(0xFF1D4036), // --tile3 deep sage
    Color(0xFF38342D), // --tile4 warm espresso
)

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
    val tiles: List<Color>,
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
    fun tileColor(index: Int): Color = tiles[Math.floorMod(index, tiles.size)]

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
    tiles = OrbitLightTiles,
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
    tiles = OrbitDarkTiles,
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
