package app.aeronote

import app.aeronote.ui.screens.formatRetentionDays
import app.aeronote.ui.screens.formatTrashRemaining
import org.junit.Assert.assertEquals
import org.junit.Test

class TrashCountdownTest {
    @Test
    fun formatTrashRemaining_handlesNeverDaysHoursAndSoon() {
        val now = 1_700_000_000_000L
        val hour = 3_600_000L
        val day = 24L * hour

        assertEquals(null, formatTrashRemaining(now, 0u, now))
        assertEquals("29 days left", formatTrashRemaining(now - day, 30u, now))
        assertEquals("1 day left", formatTrashRemaining(now - (29L * day) + (2L * hour), 30u, now))
        assertEquals("5 hours left", formatTrashRemaining(now - (30L * day) + (5L * hour) + 60_000L, 30u, now))
        assertEquals("1 hour left", formatTrashRemaining(now - (30L * day) + hour + 60_000L, 30u, now))
        assertEquals("< 1 hour left", formatTrashRemaining(now - (30L * day) + 10_000L, 30u, now))
        assertEquals("< 1 hour left", formatTrashRemaining(now - (31L * day), 30u, now))
    }

    @Test
    fun formatRetentionDays_handlesNeverSingularAndPlural() {
        assertEquals("Never", formatRetentionDays(0u))
        assertEquals("1 day", formatRetentionDays(1u))
        assertEquals("30 days", formatRetentionDays(30u))
    }
}
