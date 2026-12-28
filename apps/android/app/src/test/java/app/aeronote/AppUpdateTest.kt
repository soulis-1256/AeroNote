package app.aeronote

import app.aeronote.ui.state.matchesRelease
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AppUpdateTest {
    @Test
    fun rejectsMismatchedOrStaleApks() {
        val app = BuildConfig.APPLICATION_ID
        val current = BuildConfig.VERSION_CODE.toLong()
        val tag = "v1.2.3"
        assertTrue(matchesRelease(app, "1.2.3", current + 1, tag))
        assertFalse(matchesRelease("other.app", "1.2.3", current + 1, tag))
        assertFalse(matchesRelease(app, "1.2.4", current + 1, tag))
        assertFalse(matchesRelease(app, null, current + 1, tag))
        assertFalse(matchesRelease(app, "1.2.3", current, tag))
        assertFalse(matchesRelease(app, "1.2.3", current - 1, tag))
    }
}
