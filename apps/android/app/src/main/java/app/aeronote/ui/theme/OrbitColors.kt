package app.aeronote.ui.theme

import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color

// Canonical Orbit Light Tokens
val OrbitLightSurface = Color(0xFFFDFDFF)
val OrbitLightPanel = Color(0xFFEDF0FB)
val OrbitLightSoft = Color(0xFFE6E9F8)
val OrbitLightCode = Color(0xFFECEDF6)
val OrbitLightSelect = Color(0xFFDBE0FF)
val OrbitLightInk = Color(0xFF171B36)
val OrbitLightMuted = Color(0xFF686E8A)
val OrbitLightLine = Color(0xFFDCE0EF)
val OrbitLightAccent = Color(0xFF3545D8)
val OrbitLightOnAccent = Color(0xFFFFFFFF)
val OrbitLightGood = Color(0xFF146951)
val OrbitLightLeaf = Color(0xFFDAF2E7)
val OrbitLightForest = Color(0xFF20554A)
val OrbitLightWarn = Color(0xFF884506)
val OrbitLightWarnBg = Color(0xFFFFF1E0)
val OrbitLightDanger = Color(0xFFB3261E)
val OrbitLightDangerBg = Color(0xFFFCE8E6)
val OrbitLightVaultStrip = Color(0xFFD3D9FF)

val OrbitLightTiles = listOf(
    Color(0xFFD9DEFE), // --tile0 periwinkle
    Color(0xFFFFDF8A), // --tile1 butter yellow
    Color(0xFFC1EDD3), // --tile2 mint
    Color(0xFFFFC3B5), // --tile3 coral peach
    Color(0xFFE6D2FB), // --tile4 lavender
)

// Canonical Orbit Dark Tokens
val OrbitDarkSurface = Color(0xFF181A2B)
val OrbitDarkPanel = Color(0xFF202338)
val OrbitDarkSoft = Color(0xFF2B304B)
val OrbitDarkCode = Color(0xFF22263A)
val OrbitDarkSelect = Color(0xFF363D76)
val OrbitDarkInk = Color(0xFFEFF1FF)
val OrbitDarkMuted = Color(0xFFB1B8D5)
val OrbitDarkLine = Color(0xFF353956)
val OrbitDarkAccent = Color(0xFFA9B3FF)
val OrbitDarkOnAccent = Color(0xFF14193E)
val OrbitDarkGood = Color(0xFF86DCBE)
val OrbitDarkLeaf = Color(0xFF22493F)
val OrbitDarkForest = Color(0xFFAFF5DC)
val OrbitDarkWarn = Color(0xFFF3BE80)
val OrbitDarkWarnBg = Color(0xFF3B2D1F)
val OrbitDarkDanger = Color(0xFFFFB4AB)
val OrbitDarkDangerBg = Color(0xFF472529)
val OrbitDarkVaultStrip = Color(0xFF2C3366)

val OrbitDarkTiles = listOf(
    Color(0xFF373B65), // --tile0
    Color(0xFF635130), // --tile1
    Color(0xFF244C42), // --tile2
    Color(0xFF683E42), // --tile3
    Color(0xFF513960), // --tile4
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
    tertiary = Color(0xFF7A2C74),
    onTertiary = Color.White,
    tertiaryContainer = Color(0xFFFCEAFF),
    onTertiaryContainer = Color(0xFF4A1546),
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
    tertiary = Color(0xFFEDB8CE),
    onTertiary = Color(0xFF482536),
    tertiaryContainer = Color(0xFF603B4D),
    onTertiaryContainer = Color(0xFFFFD8E7),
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
    onError = Color(0xFF690005),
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
                Color(0xFFEDB8CE),
                Color(0xFF93C5FC),
            )
        } else {
            listOf(
                OrbitLightAccent,
                OrbitLightGood,
                OrbitLightWarn,
                Color(0xFF7A2C74),
                Color(0xFF18539A),
            )
        }
        return palette[Math.floorMod(h.toInt(), palette.size)]
    }
}

val LightOrbitExtended = OrbitExtendedColors(
    isDark = false,
    tiles = OrbitLightTiles,
    vaultStrip = OrbitLightVaultStrip,
    cardTagBg = Color(0x66FDFDFF),
    tileInk = OrbitLightInk,
    tileMuted = Color(0xFF4F5570),
    positive = OrbitLightGood,
    positiveContainer = OrbitLightLeaf,
    onPositiveContainer = OrbitLightForest,
    warn = OrbitLightWarn,
    warnContainer = OrbitLightWarnBg,
    codeBg = OrbitLightCode,
    codeKey = Color(0xFF6E35AC),
    codeValue = Color(0xFF974105),
    codeCommand = Color(0xFF07655B),
    codeIdentifier = Color(0xFF18539A),
)

val DarkOrbitExtended = OrbitExtendedColors(
    isDark = true,
    tiles = OrbitDarkTiles,
    vaultStrip = OrbitDarkVaultStrip,
    cardTagBg = Color(0x47181A2B),
    tileInk = OrbitDarkInk,
    tileMuted = Color(0xFFC4CAE6),
    positive = OrbitDarkGood,
    positiveContainer = OrbitDarkLeaf,
    onPositiveContainer = OrbitDarkForest,
    warn = OrbitDarkWarn,
    warnContainer = OrbitDarkWarnBg,
    codeBg = OrbitDarkCode,
    codeKey = Color(0xFFC8A9FF),
    codeValue = Color(0xFFF8BC83),
    codeCommand = Color(0xFF8DDCCC),
    codeIdentifier = Color(0xFF93C5FC),
)

val LocalOrbitColors = staticCompositionLocalOf { LightOrbitExtended }
