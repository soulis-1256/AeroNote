package app.aeronote

import app.aeronote.ui.theme.noteTileArgb
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Test

class NoteColorTest {
    @Test
    fun oklchColorsMatchRustCoreVectors() {
        assertEquals(0xFFFFD2DE.toInt(), noteTileArgb(0, dark = false))
        assertEquals(0xFFD4DFFF.toInt(), noteTileArgb(192, dark = false))
        assertEquals(0xFF4E2A35.toInt(), noteTileArgb(0, dark = true))
        assertEquals(0xFF2C3553.toInt(), noteTileArgb(192, dark = true))
        assertNotEquals(noteTileArgb(0, dark = false), noteTileArgb(64, dark = false))
        assertNotEquals(noteTileArgb(0, dark = true), noteTileArgb(64, dark = true))
    }
}
